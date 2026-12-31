//! The Docker backend (plan section 2a, P4a): Verilator, the C++ build and
//! the simulation run in Verilator's own image, with the project folder
//! mounted at `/work` and no network. Inside the container Verilator builds
//! with its own `--binary` (make and g++ are in the image; the host needs
//! only Docker). The command lines and path mapping are pure functions, so
//! they are unit-tested on any OS, including Windows-style paths.

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use crate::driver::{BuildError, BuildReport, Event, Seconds};

/// The folder the project is mounted at inside the container.
pub const CONTAINER_ROOT: &str = "/work";

/// The default image (pinned, not `latest`).
pub const DEFAULT_IMAGE: &str = "verilator/verilator:v5.054";

/// One `docker run`.
#[derive(Clone, Debug)]
pub struct DockerRun {
    pub image: String,
    /// The project folder on the host, mounted at `/work`.
    pub host_root: String,
    /// The working folder relative to the project root (`""` for the root).
    pub workdir: String,
    /// `--user uid:gid` (Linux, so files aren't owned by root).
    pub user: Option<(u32, u32)>,
    /// Network access; off for build and run.
    pub network: bool,
    /// The program to run instead of the image's entrypoint.
    pub entrypoint: Option<String>,
    /// `--name`, so a timed-out run can be stopped with `docker kill`.
    pub name: Option<String>,
}

impl DockerRun {
    /// The arguments after `docker`.
    pub fn args(&self, command: &[String]) -> Vec<String> {
        let mut a = vec!["run".to_string(), "--rm".to_string()];
        if !self.network {
            a.push("--network".into());
            a.push("none".into());
        }
        if let Some((uid, gid)) = self.user {
            a.push("--user".into());
            a.push(format!("{uid}:{gid}"));
        }
        a.push("-v".into());
        a.push(format!("{}:{CONTAINER_ROOT}", self.host_root));
        a.push("-w".into());
        let wd = self.workdir.trim_matches(['/', '\\']).replace('\\', "/");
        a.push(if wd.is_empty() {
            CONTAINER_ROOT.to_string()
        } else {
            format!("{CONTAINER_ROOT}/{wd}")
        });
        if let Some(n) = &self.name {
            a.push("--name".into());
            a.push(n.clone());
        }
        if let Some(e) = &self.entrypoint {
            a.push("--entrypoint".into());
            a.push(e.clone());
        }
        a.push(self.image.clone());
        a.extend(command.iter().cloned());
        a
    }
}

impl DockerRun {
    /// A run of the image's Verilator (not its `verilator-wrap.sh`
    /// entrypoint, which copies Verilator's include folder into the build
    /// folder after every run). `sources` must be inside the project.
    pub fn verilator(
        &self,
        flags: &[String],
        sources: &[PathBuf],
    ) -> Result<Vec<String>, String> {
        let mut a = map_args(&self.host_root, flags);
        a.extend(map_sources(&self.host_root, sources)?);
        let mut r = self.clone();
        r.entrypoint = Some("verilator".into());
        let mut args = r.args(&a);
        // No ccache: its cache would go with the container, and it fails
        // with "Permission denied" for a --user without a home folder.
        // (After "run --rm"; an empty value also stops verilated.mk's `?=`.)
        args.splice(2..2, ["--env".to_string(), "OBJCACHE=".to_string()]);
        Ok(args)
    }

    /// A run of another tool in the image (`verilator_coverage`), with
    /// host paths in `args` mapped.
    pub fn tool(&self, program: &str, args: &[String]) -> Vec<String> {
        let mut r = self.clone();
        r.entrypoint = Some(program.into());
        r.args(&map_args(&self.host_root, args))
    }

    /// A run of a program built in the container (it is in the project).
    pub fn program(
        &self,
        exe: &Path,
        args: &[String],
    ) -> Result<Vec<String>, String> {
        let exe_c = to_container(&self.host_root, &exe.to_string_lossy())
            .ok_or_else(|| {
                format!("{} is outside the project folder", exe.display())
            })?;
        let mut r = self.clone();
        r.entrypoint = Some(exe_c);
        Ok(r.args(args))
    }

    /// `program`, with its stdin connected.
    pub fn interactive(
        &self,
        exe: &Path,
        args: &[String],
    ) -> Result<Vec<String>, String> {
        let mut a = self.program(exe, args)?;
        a.insert(2, "--interactive".into()); // after "run --rm"
        Ok(a)
    }
}

/// Host paths in Verilator options become container paths: a whole
/// argument, or the path after `-I` / `+incdir+`. Others stay as given.
pub fn map_args(host_root: &str, args: &[String]) -> Vec<String> {
    args.iter()
        .map(|a| {
            if let Some(c) = to_container(host_root, a) {
                return c;
            }
            for prefix in ["-I", "+incdir+"] {
                if let Some(rest) = a.strip_prefix(prefix)
                    && let Some(c) = to_container(host_root, rest)
                {
                    return format!("{prefix}{c}");
                }
            }
            a.clone()
        })
        .collect()
}

/// Where a container sees a folder that isn't part of the project: at its own
/// path if Linux can have it, so files that name it work as they are, else
/// (Windows) at `/pdk`.
pub fn pdk_root(host: &str) -> &str {
    if host.starts_with('/') { host } else { "/pdk" }
}

/// `text` with the paths below the Windows folder `host` changed to paths
/// below `container`. Either slash and any letter case match.
pub fn replace_root(text: &str, host: &str, container: &str) -> String {
    let same = |a: u8, b: u8| {
        let slash = |c| if c == b'\\' { b'/' } else { c };
        slash(a).eq_ignore_ascii_case(&slash(b))
    };
    let host = host.trim_end_matches(['/', '\\']).as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut before = ' ';
    while let Some(c) = rest.chars().next() {
        let b = rest.as_bytes();
        let found = !host.is_empty()
            && !before.is_alphanumeric()
            && b.len() > host.len()
            && matches!(b[host.len()], b'/' | b'\\')
            && b.iter().zip(host).all(|(a, h)| same(*a, *h));
        if found && let Some(tail) = rest.get(host.len()..) {
            let end = tail
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .unwrap_or(tail.len());
            out.push_str(container);
            out.push_str(&tail[..end].replace('\\', "/"));
            rest = &tail[end..];
            before = ' ';
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            before = c;
        }
    }
    out
}

/// Source files as container paths; files outside the project aren't
/// mounted, so they are an error.
pub fn map_sources(
    host_root: &str,
    sources: &[PathBuf],
) -> Result<Vec<String>, String> {
    sources
        .iter()
        .map(|s| {
            to_container(host_root, &s.to_string_lossy()).ok_or_else(|| {
                format!(
                    "{} is outside the project folder {host_root}; the docker backend \
                     mounts only the project folder",
                    s.display()
                )
            })
        })
        .collect()
}

/// A build of a program in the container.
#[derive(Clone, Debug)]
pub struct DockerBuild {
    pub docker: PathBuf,
    pub run: DockerRun,
    pub sources: Vec<PathBuf>,
    pub top: Option<String>,
    pub verilator_args: Vec<String>,
    /// Verilator's output folder (on the host, inside the project).
    pub mdir: PathBuf,
    /// `V<name>`: the program's name.
    pub prefix: String,
    /// The C++ file with the program's own `main` (inside the project); `None`
    /// takes Verilator's.
    pub main: Option<PathBuf>,
    pub timing: bool,
    /// Parallel C++ jobs (0: all cores).
    pub jobs: usize,
}

impl DockerBuild {
    /// The program on the host.
    pub fn exe(&self) -> PathBuf {
        self.mdir.join(&self.prefix)
    }

    /// The arguments after `docker`.
    pub fn args(&self) -> Result<Vec<String>, String> {
        let mdir =
            to_container(&self.run.host_root, &self.mdir.to_string_lossy())
                .ok_or_else(|| {
                    format!(
                        "the build folder {} is outside the project folder",
                        self.mdir.display()
                    )
                })?;
        let mut flags: Vec<String> = match self.main {
            None => vec!["--binary".into()],
            Some(_) => ["--cc", "--exe", "--build"].map(String::from).into(),
        };
        flags.extend([
            "-j".into(),
            self.jobs.to_string(),
            "--Mdir".into(),
            mdir,
            "--prefix".into(),
            self.prefix.clone(),
            if self.timing {
                "--timing"
            } else {
                "--no-timing"
            }
            .into(),
        ]);
        if let Some(t) = &self.top {
            flags.extend(["--top-module".into(), t.clone()]);
        }
        flags.extend(self.verilator_args.iter().cloned());
        let sources: Vec<PathBuf> =
            self.sources.iter().chain(&self.main).cloned().collect();
        self.run.verilator(&flags, &sources)
    }
}

/// Did `docker` fail to reach its daemon (rather than the job failing)?
fn daemon_problem(text: &str) -> bool {
    text.contains("Cannot connect to the Docker daemon")
        || text
            .contains("permission denied while trying to connect to the docker")
        || text.contains("error during connect")
}

/// True if Verilator reported errors in the design. When only the C++ build
/// failed, its one error is "'make ...' exited with 2" and the reason is in
/// make's output.
fn has_verilator_errors(text: &str) -> bool {
    crate::diag::parse_verilator(text).iter().any(|d| {
        d.severity == crate::diag::Severity::Error
            && !d.message.starts_with("'make ")
    })
}

/// Run the build; container paths in the output are mapped back to the host.
pub fn build(
    b: &DockerBuild,
    on_event: &(dyn Fn(&Event) + Sync),
) -> Result<BuildReport, BuildError> {
    let args = b.args().map_err(BuildError::Setup)?;
    let command = crate::driver::show_command(&b.docker, &args);
    on_event(&Event::Verilating {
        command: command.clone(),
    });
    let start = Instant::now();
    // Verilator creates only the last folder of --Mdir, not its parents
    std::fs::create_dir_all(&b.mdir).map_err(|e| {
        BuildError::Setup(format!("can't create {}: {e}", b.mdir.display()))
    })?;
    let out = Command::new(&b.docker).args(&args).output().map_err(|e| {
        BuildError::Setup(format!("can't run {}: {e}", b.docker.display()))
    })?;
    let text = to_host_text(
        &b.run.host_root,
        &format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    );
    if daemon_problem(&text) {
        return Err(BuildError::Setup(format!(
            "Docker isn't reachable (start Docker Desktop or the Docker service):\n{}",
            text.trim_end()
        )));
    }
    if !out.status.success() {
        return Err(if has_verilator_errors(&text) {
            BuildError::Verilator {
                command,
                status: out.status.code(),
                output: text,
            }
        } else {
            BuildError::Compile {
                source: b.mdir.clone(),
                command,
                output: text,
                more_failures: 0,
            }
        });
    }
    Ok(BuildReport {
        json: Default::default(),
        json_path: PathBuf::new(),
        // with --binary this also holds make's output; only Verilator's
        // `%Warning` lines are parsed from it
        verilator_output: text,
        compiled: 0,
        up_to_date: 0,
        linked: true,
        output: b.exe(),
        seconds: Seconds {
            verilate: start.elapsed().as_secs_f64(),
            compile: 0.0,
            link: 0.0,
        },
    })
}

/// Is `image` present locally? (`Err` when Docker can't be reached.)
pub fn image_present(docker: &Path, image: &str) -> Result<bool, String> {
    let out = Command::new(docker)
        .args(["image", "inspect", "--format", ".", image])
        .output()
        .map_err(|e| format!("can't run {}: {e}", docker.display()))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if daemon_problem(&err) {
        return Err(format!(
            "Docker isn't reachable (start Docker Desktop or the Docker service): {}",
            err.trim()
        ));
    }
    Ok(out.status.success())
}

/// `--user uid:gid` for Linux hosts, so build files aren't owned by root.
/// (Docker Desktop on macOS and Windows maps ownership itself.)
pub fn host_user() -> Option<(u32, u32)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let id = |flag: &str| -> Option<u32> {
        let o = Command::new("id").arg(flag).output().ok()?;
        String::from_utf8_lossy(&o.stdout).trim().parse().ok()
    };
    Some((id("-u")?, id("-g")?))
}

/// Normalize a host path for comparison: `/` separators, no trailing `/`,
/// and a lowercase drive letter for Windows paths.
fn normalize(p: &str) -> String {
    let mut s = p.replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') && !s.ends_with(":/") {
        s.pop();
    }
    if s.len() >= 2 && s.as_bytes()[1] == b':' {
        s = s[..1].to_ascii_lowercase() + &s[1..];
    }
    s
}

fn is_windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Map a host path inside the project to its path in the container.
/// Returns `None` for paths outside the project (they aren't mounted).
pub fn to_container(host_root: &str, host_path: &str) -> Option<String> {
    let root = normalize(host_root);
    let path = normalize(host_path);
    let (r, p) = if is_windows_path(&root) {
        (root.to_ascii_lowercase(), path.to_ascii_lowercase())
    } else {
        (root.clone(), path.clone())
    };
    if p == r {
        return Some(CONTAINER_ROOT.to_string());
    }
    let prefix = if r.ends_with('/') {
        r.clone()
    } else {
        format!("{r}/")
    };
    p.starts_with(&prefix)
        .then(|| format!("{CONTAINER_ROOT}/{}", &path[prefix.len()..]))
}

/// Replace container paths in tool output (error messages) with host paths.
pub fn to_host_text(host_root: &str, text: &str) -> String {
    let root = host_root.trim_end_matches(['/', '\\']);
    let sep = if is_windows_path(root) { "\\" } else { "/" };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(CONTAINER_ROOT) {
        let after = &rest[i + CONTAINER_ROOT.len()..];
        let boundary_before =
            i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric();
        let boundary_after = after.is_empty()
            || after.starts_with('/')
            || after.starts_with([' ', ':', '\n', '"', '\'']);
        out.push_str(&rest[..i]);
        if boundary_before && boundary_after {
            out.push_str(root);
            // convert the separators of the path that follows
            let end = after
                .find([' ', ':', '\n', '"', '\''])
                .unwrap_or(after.len());
            out.push_str(&after[..end].replace('/', sep));
            rest = &after[end..];
        } else {
            out.push_str(CONTAINER_ROOT);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(user: Option<(u32, u32)>) -> DockerRun {
        DockerRun {
            image: DEFAULT_IMAGE.into(),
            host_root: "/home/u/proj".into(),
            workdir: "sim/".into(),
            user,
            network: false,
            entrypoint: None,
            name: None,
        }
    }

    #[test]
    fn pdk_paths_as_the_container_sees_them() {
        assert_eq!(pdk_root("/opt/pdks"), "/opt/pdks");
        assert_eq!(pdk_root("D:\\pdks"), "/pdk");
        let f = |text| replace_root(text, "D:\\my pdks\\", "/pdk");
        assert_eq!(
            f(".lib \"d:/my pdks/sky130A/x.lib\" tt\n* µ\n.end\n"),
            ".lib \"/pdk/sky130A/x.lib\" tt\n* µ\n.end\n"
        );
        assert_eq!(f("a='D:\\My PDKs\\b\\c' \\d"), "a='/pdk/b/c' \\d");
        for same in ["D:/my pdks2/x", "XD:/my pdks/x", "E:/my pdks/x", "D:"] {
            assert_eq!(f(same), same);
        }
    }

    #[test]
    fn build_command() {
        let b = DockerBuild {
            docker: "docker".into(),
            run: DockerRun {
                workdir: String::new(),
                ..run(None)
            },
            sources: vec![
                "/home/u/proj/rtl/a.sv".into(),
                "/home/u/proj/tb.sv".into(),
            ],
            top: Some("tb".into()),
            verilator_args: vec![
                "-I/home/u/proj/inc".into(),
                "+incdir+/home/u/proj/inc2".into(),
                "-Wno-fatal".into(),
                "-I/opt/elsewhere".into(),
            ],
            mdir: "/home/u/proj/build/tb/docker".into(),
            prefix: "Vtb".into(),
            main: None,
            timing: true,
            jobs: 4,
        };
        let a = b.args().unwrap().join(" ");
        assert_eq!(
            a,
            "run --rm --env OBJCACHE= --network none -v /home/u/proj:/work -w /work --entrypoint verilator \
             verilator/verilator:v5.054 --binary -j 4 --Mdir /work/build/tb/docker --prefix Vtb \
             --timing --top-module tb -I/work/inc +incdir+/work/inc2 -Wno-fatal \
             -I/opt/elsewhere /work/rtl/a.sv /work/tb.sv"
        );
        assert_eq!(b.exe(), PathBuf::from("/home/u/proj/build/tb/docker/Vtb"));
        let run_args = b
            .run
            .program(&b.exe(), &["+verilator+quiet".into()])
            .unwrap()
            .join(" ");
        assert!(
            run_args.ends_with(
                "--entrypoint /work/build/tb/docker/Vtb verilator/verilator:v5.054 +verilator+quiet"
            ),
            "{run_args}"
        );
        let own = DockerBuild {
            main: Some("/home/u/proj/build/main.cpp".into()),
            ..b.clone()
        };
        let a = own.args().unwrap().join(" ");
        assert!(a.contains(" --cc --exe --build -j 4 "), "{a}");
        assert!(a.ends_with(" /work/tb.sv /work/build/main.cpp"), "{a}");
        let live = b.run.interactive(&b.exe(), &[]).unwrap().join(" ");
        assert!(live.starts_with("run --rm --interactive "), "{live}");
        let outside = DockerBuild {
            sources: vec!["/tmp/x.sv".into()],
            ..b
        };
        assert!(outside.args().unwrap_err().contains("outside the project"));
    }

    #[test]
    fn build_creates_the_nested_build_folder() {
        let d = tempfile::tempdir().unwrap();
        let mdir = d.path().join("build/tb/docker");
        let b = DockerBuild {
            docker: d.path().join("no-docker-here"),
            run: DockerRun {
                host_root: d.path().to_string_lossy().into_owned(),
                ..run(None)
            },
            sources: vec![d.path().join("tb.sv")],
            top: None,
            verilator_args: vec![],
            mdir: mdir.clone(),
            prefix: "Vtb".into(),
            main: None,
            timing: true,
            jobs: 1,
        };
        assert!(build(&b, &|_| {}).is_err());
        assert!(mdir.is_dir());
    }

    #[test]
    fn a_failed_make_is_not_a_verilator_error() {
        assert!(!has_verilator_errors(
            "ccache: error: Permission denied\n\
             %Error: 'make -C /work/build -f Vtb.mk -j 2' exited with 2\n\
             %Error: Command Failed ulimit -s unlimited\n"
        ));
        assert!(has_verilator_errors("%Error: tb.sv:3:1: syntax error\n"));
    }

    #[test]
    fn daemon_errors_are_recognised() {
        assert!(daemon_problem(
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock."
        ));
        assert!(!daemon_problem("%Error: tb.sv:3:1: syntax error"));
    }

    #[test]
    fn docker_args() {
        let a =
            run(Some((1000, 1000))).args(&["--binary".into(), "tb.sv".into()]);
        assert_eq!(
            a,
            [
                "run",
                "--rm",
                "--network",
                "none",
                "--user",
                "1000:1000",
                "-v",
                "/home/u/proj:/work",
                "-w",
                "/work/sim",
                "verilator/verilator:v5.054",
                "--binary",
                "tb.sv"
            ]
        );
        let a = run(None).args(&[]);
        assert!(!a.contains(&"--user".to_string()));
    }

    #[test]
    fn unix_paths() {
        assert_eq!(
            to_container("/home/u/proj", "/home/u/proj/src/a.sv").as_deref(),
            Some("/work/src/a.sv")
        );
        assert_eq!(
            to_container("/home/u/proj/", "/home/u/proj").as_deref(),
            Some("/work")
        );
        assert_eq!(to_container("/home/u/proj", "/home/u/project/a.sv"), None);
        assert_eq!(to_container("/home/u/proj", "/etc/passwd"), None);
    }

    #[test]
    fn windows_paths() {
        assert_eq!(
            to_container(r"C:\Users\me\proj", r"c:\Users\Me\proj\src\a.sv")
                .as_deref(),
            Some("/work/src/a.sv")
        );
        assert_eq!(to_container(r"C:\Users\me\proj", r"D:\other\a.sv"), None);
        assert_eq!(
            to_host_text(
                r"C:\Users\me\proj",
                "%Error: /work/src/a.sv:3:5: syntax error"
            ),
            r"%Error: C:\Users\me\proj\src\a.sv:3:5: syntax error"
        );
    }

    #[test]
    fn host_text() {
        assert_eq!(
            to_host_text(
                "/home/u/proj",
                "%Warning-WIDTH: /work/tb.sv:10:3: x\n/workshop stays"
            ),
            "%Warning-WIDTH: /home/u/proj/tb.sv:10:3: x\n/workshop stays"
        );
    }
}
