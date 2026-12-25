//! `rsvsim setup --install`: install Verilator and a C++ compiler with the
//! system's own tools (or, with `--docker`, set up the Docker backend), then
//! run a tiny simulation. Every command is shown first and nothing runs
//! before the user agrees. What to run is decided by the pure functions
//! [`plan`] and [`docker_plan`], so it is unit-tested for every system.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use rsvsim_toolchain::{
    cxx, docker, os,
    rc::{self, Config, LoadContext, Value},
    verilator::{self, MINIMUM_VERSION},
};

use crate::{
    output::{CmdResult, ask, interactive, show_command},
    setup, sim,
};

/// The Verilator built from source where the system's own is too old: the
/// version of the Docker image, which the tests use.
const SOURCE_TAG: &str = "v5.054";
const SOURCE_URL: &str = "https://github.com/verilator/verilator";

/// What a Debian or Ubuntu needs to build Verilator.
const BUILD_PACKAGES: &[&str] = &[
    "git",
    "ca-certificates",
    "make",
    "autoconf",
    "g++",
    "flex",
    "bison",
    "libfl-dev",
    "help2man",
    "perl",
    "python3",
    "zlib1g-dev",
    "liblz4-dev",
];

const MSYS: &str = r"C:\msys64";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Family {
    Debian,
    Fedora,
    Arch,
    OtherLinux,
    MacOs,
    Windows,
}

/// What [`plan`] needs to know about this computer.
#[derive(Clone, Debug)]
struct System {
    family: Family,
    /// `sudo` in front of package commands (not when already root).
    sudo: bool,
    have_cxx: bool,
    have_verilator: bool,
    /// The Verilator the package manager offers.
    packaged: Option<(u32, u32)>,
    /// Homebrew's `brew`, or `winget` on Windows.
    installer: Option<PathBuf>,
    /// MSYS2 is in `C:\msys64`.
    msys: bool,
    /// Where Verilator is built and installed.
    source: PathBuf,
    prefix: PathBuf,
    jobs: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct Step {
    command: Vec<String>,
    /// The folder to run it in.
    dir: Option<PathBuf>,
    /// Takes minutes and prints a lot: the output goes to a log file.
    logged: bool,
}

fn step(command: &[&str]) -> Step {
    Step {
        command: command.iter().map(|s| s.to_string()).collect(),
        dir: None,
        logged: false,
    }
}

/// `sudo` + `command` + `packages`.
fn admin(sudo: bool, command: &[&str], packages: &[&str]) -> Step {
    let first: &[&str] = if sudo { &["sudo"] } else { &[] };
    step(&[first, command, packages].concat())
}

/// The commands that install what is missing, in order. An error says what
/// the user has to do.
fn plan(s: &System) -> Result<Vec<Step>, String> {
    if s.have_cxx && s.have_verilator {
        return Ok(Vec::new());
    }
    let packaged_ok = s.packaged.is_some_and(|v| v >= MINIMUM_VERSION);
    match s.family {
        Family::Debian => {
            let mut steps = vec![admin(s.sudo, &["apt-get", "update"], &[])];
            let install = ["apt-get", "install", "-y"];
            if s.have_verilator {
                steps.push(admin(s.sudo, &install, &["g++"]));
            } else if packaged_ok {
                steps.push(admin(
                    s.sudo,
                    &install,
                    &["verilator", "g++", "zlib1g-dev", "liblz4-dev"],
                ));
            } else {
                steps.push(admin(s.sudo, &install, BUILD_PACKAGES));
                steps.extend(from_source(s));
            }
            Ok(steps)
        }
        Family::Fedora if s.have_verilator || packaged_ok => {
            let mut p = vec!["gcc-c++"];
            if !s.have_verilator {
                p.extend(["verilator", "zlib-devel", "lz4-devel"]);
            }
            Ok(vec![admin(s.sudo, &["dnf", "install", "-y"], &p)])
        }
        Family::Arch => Ok(vec![admin(
            s.sudo,
            &["pacman", "-S", "--needed", "--noconfirm"],
            &["verilator", "gcc", "zlib", "lz4"],
        )]),
        Family::Fedora | Family::OtherLinux => Err(format!(
            "this Linux has no package of Verilator {}.{:03} or newer that rSVsim knows. \
             Build Verilator (https://verilator.org/guide/latest/install.html) and run \
             `rsvsim setup`, or use Docker: `rsvsim setup --install --docker`",
            MINIMUM_VERSION.0, MINIMUM_VERSION.1
        )),
        Family::MacOs => {
            let mut steps = Vec::new();
            if !s.have_cxx {
                steps.push(step(&["xcode-select", "--install"]));
            }
            if !s.have_verilator {
                let brew = s.installer.as_ref().ok_or(
                    "Homebrew is needed to install Verilator: install it from https://brew.sh, \
                     then run `rsvsim setup --install` again",
                )?;
                steps.push(step(&[
                    &brew.to_string_lossy(),
                    "install",
                    "verilator",
                ]));
            }
            Ok(steps)
        }
        Family::Windows => {
            let mut steps = Vec::new();
            if !s.msys {
                let winget = s.installer.as_ref().ok_or(
                    "MSYS2 is needed: install it from https://www.msys2.org in C:\\msys64, \
                     then run `rsvsim setup --install` again",
                )?;
                steps.push(step(&[
                    &winget.to_string_lossy(),
                    "install",
                    "--exact",
                    "--id",
                    "MSYS2.MSYS2",
                ]));
            }
            steps.push(step(&[
                &format!(r"{MSYS}\usr\bin\bash.exe"),
                "-lc",
                "pacman -Sy --needed --noconfirm mingw-w64-ucrt-x86_64-verilator \
                 mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-lz4",
            ]));
            Ok(steps)
        }
    }
}

/// Verilator's documented build (verilator.org, "Git Quick Install"), of a
/// fixed release and into the user's own folder, so it needs no sudo and
/// leaves the system's packages alone.
fn from_source(s: &System) -> Vec<Step> {
    let source = s.source.to_string_lossy();
    let inside = |command: &[&str]| Step {
        dir: Some(s.source.clone()),
        logged: true,
        ..step(command)
    };
    vec![
        step(&[
            "git",
            "clone",
            "--quiet",
            "-c",
            "advice.detachedHead=false",
            "--depth",
            "1",
            "--branch",
            SOURCE_TAG,
            SOURCE_URL,
            &source,
        ]),
        inside(&["autoconf"]),
        inside(&["./configure", &format!("--prefix={}", s.prefix.display())]),
        inside(&["make", "-j", &s.jobs.to_string()]),
        inside(&["make", "install"]),
    ]
}

/// The commands that install Docker itself.
fn docker_plan(s: &System, user: &str) -> Result<Vec<Step>, String> {
    let sudo = s.sudo;
    let mut steps = match s.family {
        Family::Debian => vec![
            admin(sudo, &["apt-get", "update"], &[]),
            admin(sudo, &["apt-get", "install", "-y"], &["docker.io"]),
        ],
        Family::Fedora => vec![
            admin(sudo, &["dnf", "install", "-y"], &["moby-engine"]),
            admin(sudo, &["systemctl", "enable", "--now"], &["docker"]),
        ],
        Family::Arch => vec![
            admin(
                sudo,
                &["pacman", "-S", "--needed", "--noconfirm"],
                &["docker"],
            ),
            admin(sudo, &["systemctl", "enable", "--now"], &["docker"]),
        ],
        Family::MacOs | Family::Windows => {
            let program = s.installer.as_ref().ok_or(
                "install Docker Desktop from https://www.docker.com/products/docker-desktop/, \
                 start it, then run `rsvsim setup --install --docker` again",
            )?;
            let program = program.to_string_lossy();
            return Ok(vec![if s.family == Family::MacOs {
                step(&[&program, "install", "--cask", "docker-desktop"])
            } else {
                step(&[
                    &program,
                    "install",
                    "--exact",
                    "--id",
                    "Docker.DockerDesktop",
                ])
            }]);
        }
        Family::OtherLinux => {
            return Err(
                "install Docker (https://docs.docker.com/engine/install/), \
                 then run `rsvsim setup --install --docker` again"
                    .into(),
            );
        }
    };
    if sudo {
        steps.push(admin(true, &["usermod", "-aG", "docker"], &[user]));
    }
    Ok(steps)
}

pub fn run(yes: bool, cxx_arg: Option<&str>, use_docker: bool) -> CmdResult {
    let env = rc::process_env;
    let ctx = LoadContext::from_process(&env);
    let config = Config::load(&ctx).map_err(|e| e.to_string())?;
    if use_docker {
        set_up_docker(&ctx, &config, yes)?;
    } else {
        let system = look(&config, cxx_arg)?;
        let steps = plan(&system)?;
        if steps.is_empty() {
            println!("Verilator and a C++ compiler are already installed.\n");
        } else {
            let builds = steps.iter().any(|s| s.logged);
            if builds {
                println!(
                    "Your system's own Verilator is too old or missing, so {SOURCE_TAG} is built \
                     from source.\nThis happens once: about 5 to 20 minutes and 300 MB, in {}.\n",
                    system.prefix.display()
                );
                // left over from a run that was stopped
                remove(&system.source)?;
                if let Some(up) = system.source.parent() {
                    fs::create_dir_all(up)
                        .map_err(|e| format!("{}: {e}", up.display()))?;
                }
            }
            agree(&steps, yes)?;
            execute(&steps, &system.source.with_extension("log"))?;
            if builds {
                remove(&system.source)?;
            }
            println!();
        }
        // `xcode-select --install` only opens a window
        if cfg!(target_os = "macos") && !look(&config, cxx_arg)?.have_cxx {
            return Err("finish installing Apple's command line tools in the window that \
                 opened, then run `rsvsim setup --install` again"
                .into());
        }
        let _ = setup::run(false, true, cxx_arg)?;
        if !look(&config, None)?.have_verilator {
            return Err("Verilator is still missing (see above)".into());
        }
        if sim::use_docker(&config, None) {
            save(&ctx, "native")?;
        }
    }
    try_it()
}

fn set_up_docker(
    ctx: &LoadContext,
    config: &Config,
    yes: bool,
) -> Result<(), String> {
    let program = sim::docker_program(config);
    let answers = || {
        Command::new(&program)
            .args(["version", "--format", "{{.Server.Version}}"])
            .output()
            .map(|o| o.status.success())
    };
    let start = if cfg!(target_os = "linux") {
        "start Docker (`sudo systemctl start docker`). If your user was just added to the \
         `docker` group, log out and in again"
    } else {
        "start Docker Desktop"
    };
    let again = "then run `rsvsim setup --install --docker` again";
    match answers() {
        Ok(true) => {}
        Ok(false) => {
            return Err(format!(
                "Docker is installed but doesn't answer: {start}, {again}"
            ));
        }
        Err(_) => {
            let user = std::env::var("USER").unwrap_or_default();
            let steps = docker_plan(&look(config, None)?, &user)?;
            if steps.iter().any(|s| s.command.contains(&"usermod".into())) {
                println!(
                    "The last command lets {user} use Docker without sudo. Members of the \
                     `docker` group have root access to this computer.\n"
                );
            }
            agree(&steps, yes)?;
            execute(&steps, Path::new(""))?;
            if !answers().unwrap_or(false) {
                return Err(format!(
                    "Docker is installed. Now {start}, {again}"
                ));
            }
        }
    }
    let image = sim::docker_image(config);
    if !docker::image_present(&program, &image)? {
        let pull =
            [&*program.to_string_lossy(), "pull", &image].map(String::from);
        execute(
            &[Step {
                command: pull.to_vec(),
                dir: None,
                logged: false,
            }],
            Path::new(""),
        )?;
    }
    save(ctx, "docker")
}

fn save(ctx: &LoadContext, backend: &str) -> Result<(), String> {
    let target = rc::write_target(ctx).map_err(|e| e.to_string())?;
    rc::update_file(&target, &[("build.backend", Value::Str(backend.into()))])
        .map_err(|e| e.to_string())?;
    println!("Saved build.backend = {backend} to {}", target.display());
    Ok(())
}

/// Show the commands and ask; an error if the user doesn't agree.
fn agree(steps: &[Step], yes: bool) -> Result<(), String> {
    println!("These commands will run:");
    for s in steps {
        println!("  {}", show_command(&s.command));
    }
    if yes {
        return Ok(());
    }
    if !interactive() {
        return Err(
            "nothing was installed: run this in a terminal, or add --yes"
                .into(),
        );
    }
    match ask("\nContinue? [y/N] ").as_deref() {
        Some("y" | "Y" | "yes") => Ok(()),
        _ => Err("nothing was installed".into()),
    }
}

fn execute(steps: &[Step], log: &Path) -> Result<(), String> {
    for s in steps {
        let shown = show_command(&s.command);
        println!("\n> {shown}");
        let mut c = Command::new(&s.command[0]);
        c.args(&s.command[1..]).env_remove("VERILATOR_ROOT");
        if let Some(d) = &s.dir {
            c.current_dir(d);
        }
        if s.logged {
            let file = fs::File::create(log)
                .map_err(|e| format!("{}: {e}", log.display()))?;
            let copy = file.try_clone().map_err(|e| e.to_string())?;
            c.stdin(Stdio::null()).stdout(file).stderr(copy);
        }
        let status = c
            .status()
            .map_err(|e| format!("can't run `{shown}`: {e}"))?;
        if !status.success() {
            if s.logged {
                let text = fs::read(log).unwrap_or_default();
                let text = String::from_utf8_lossy(&text);
                let lines: Vec<&str> = text.lines().collect();
                for l in &lines[lines.len().saturating_sub(25)..] {
                    eprintln!("  {l}");
                }
                return Err(format!(
                    "`{shown}` failed ({status}); all its output is in {}",
                    log.display()
                ));
            }
            return Err(format!("`{shown}` failed ({status})"));
        }
    }
    Ok(())
}

/// Run a one-line testbench the way the user will.
fn try_it() -> CmdResult {
    let dir = cache_dir()?.join("setup-check");
    remove(&dir)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let source = "module check;\n  initial begin\n    #1 $display(\"check done\");\n    $finish;\n  end\nendmodule\n";
    fs::write(dir.join("check.sv"), source).map_err(|e| e.to_string())?;
    println!("\nTrying a small simulation ...");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = Command::new(me)
        .args(["run", "check.sv"])
        .current_dir(&dir)
        .output()
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || !stdout.contains("check done") {
        eprint!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
        return Err(format!(
            "the simulation failed; its files are in {}",
            dir.display()
        ));
    }
    remove(&dir)?;
    println!("Ready. Run `rsvsim run` in a folder with your .sv files.");
    Ok(ExitCode::SUCCESS)
}

fn remove(dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("can't remove {}: {e}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// `~/.cache/rsvsim`: in the home folder because Docker Desktop and Docker
/// from a snap can't mount every temporary folder.
fn cache_dir() -> Result<PathBuf, String> {
    Ok(os::home_dir()
        .ok_or("no home folder (HOME is not set)")?
        .join(".cache")
        .join("rsvsim"))
}

/// Look at this computer.
fn look(config: &Config, cxx_arg: Option<&str>) -> Result<System, String> {
    let dirs = crate::toolchain::extra_dirs(config);
    let family = if cfg!(target_os = "macos") {
        Family::MacOs
    } else if cfg!(windows) {
        Family::Windows
    } else {
        family_of(&os::linux_distro_ids())
    };
    let path = os::search_dirs(&dirs);
    let have_verilator = verilator::find_candidates(
        config.get_str("tools.verilator").map(Path::new),
        &dirs,
        config.get_str("tools.verilator_root").map(Path::new),
    )
    .iter()
    .any(|p| verilator::check(p).usable());
    let have_cxx = setup::detect(config, &dirs, cxx_arg)?
        .iter()
        .any(|c| c.usable() && c.kind != cxx::CxxKind::Msvc);
    let packaged = match family {
        Family::Debian => os::output_of("apt-cache", &["policy", "verilator"])
            .and_then(|t| candidate_version(&t)),
        Family::Fedora => os::output_of(
            "dnf",
            &["-q", "repoquery", "--qf", "%{version}\\n", "verilator"],
        )
        .and_then(|t| t.lines().filter_map(version).max()),
        _ => None,
    };
    let installer = match family {
        Family::MacOs => {
            let mut d = path;
            d.extend(
                ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from),
            );
            os::find_in("brew", &d)
        }
        // an "app execution alias": it can be run, but not looked at
        Family::Windows => os::output_of("winget", &["--version"])
            .map(|_| PathBuf::from("winget")),
        _ => None,
    };
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    Ok(System {
        family,
        sudo: cfg!(target_os = "linux")
            && os::output_of("id", &["-u"]).as_deref() != Some("0"),
        have_cxx,
        have_verilator,
        packaged,
        installer,
        msys: Path::new(MSYS).join(r"usr\bin\bash.exe").is_file(),
        source: cache_dir()?.join("verilator"),
        prefix: verilator::own_prefix().ok_or("no home folder")?,
        jobs: jobs(
            cores,
            &fs::read_to_string("/proc/meminfo").unwrap_or_default(),
        ),
    })
}

fn family_of(ids: &[String]) -> Family {
    let has = |names: &[&str]| ids.iter().any(|i| names.contains(&i.as_str()));
    if has(&["debian", "ubuntu"]) {
        Family::Debian
    } else if has(&["fedora", "rhel", "centos"]) {
        Family::Fedora
    } else if has(&["arch"]) {
        Family::Arch
    } else {
        Family::OtherLinux
    }
}

/// `5.032` from `5.032-1`.
fn version(text: &str) -> Option<(u32, u32)> {
    let (major, rest) = text.trim().split_once('.')?;
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// The `Candidate:` line of `apt-cache policy`.
fn candidate_version(policy: &str) -> Option<(u32, u32)> {
    policy
        .lines()
        .find_map(|l| l.trim().strip_prefix("Candidate:"))
        .and_then(version)
}

/// Compilers to run at once: one per core, but each needs up to about 1 GB.
fn jobs(cores: usize, meminfo: &str) -> usize {
    let gb = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<usize>().ok())
        .map(|kb| kb / 1_000_000);
    gb.map_or(cores, |g| cores.min(g)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(family: Family) -> System {
        System {
            family,
            sudo: true,
            have_cxx: false,
            have_verilator: false,
            packaged: None,
            installer: Some("tool".into()),
            msys: false,
            source: "/h/.cache/rsvsim/verilator".into(),
            prefix: "/h/.local/opt/verilator".into(),
            jobs: 4,
        }
    }

    fn lines(steps: &[Step]) -> Vec<String> {
        steps.iter().map(|s| s.command.join(" ")).collect()
    }

    #[test]
    fn nothing_to_install() {
        for f in [
            Family::Debian,
            Family::MacOs,
            Family::Windows,
            Family::OtherLinux,
        ] {
            let s = System {
                have_cxx: true,
                have_verilator: true,
                ..system(f)
            };
            assert_eq!(plan(&s), Ok(vec![]));
        }
    }

    #[test]
    fn an_old_ubuntu_builds_verilator() {
        for packaged in [None, Some((4, 38)), Some((5, 32))] {
            let s = System {
                packaged,
                ..system(Family::Debian)
            };
            let l = lines(&plan(&s).unwrap());
            assert_eq!(l[0], "sudo apt-get update");
            assert!(l[1].starts_with("sudo apt-get install -y git "));
            assert!(l[2].contains("--branch v5.054"), "{}", l[2]);
            assert_eq!(l[4], "./configure --prefix=/h/.local/opt/verilator");
            assert_eq!(l[5], "make -j 4");
            assert_eq!(l[6], "make install");
        }
    }

    #[test]
    fn packages_where_they_are_new_enough() {
        let mut s = System {
            packaged: Some((5, 48)),
            sudo: false,
            ..system(Family::Debian)
        };
        let l = lines(&plan(&s).unwrap());
        assert_eq!(l.len(), 2);
        assert!(l[1].starts_with("apt-get install -y verilator g++"));
        // only the compiler is missing
        s.have_verilator = true;
        assert_eq!(lines(&plan(&s).unwrap())[1], "apt-get install -y g++");
        s.family = Family::Fedora;
        s.have_verilator = false;
        assert!(lines(&plan(&s).unwrap())[0].contains("verilator"));
        s.packaged = None;
        assert!(plan(&s).unwrap_err().contains("--docker"));
    }

    #[test]
    fn macos_and_windows() {
        let mut s = system(Family::MacOs);
        assert_eq!(
            lines(&plan(&s).unwrap()),
            ["xcode-select --install", "tool install verilator"]
        );
        s.installer = None;
        assert!(plan(&s).unwrap_err().contains("brew.sh"));

        let mut s = system(Family::Windows);
        let l = lines(&plan(&s).unwrap());
        assert_eq!(l[0], "tool install --exact --id MSYS2.MSYS2");
        assert!(l[1].contains("mingw-w64-ucrt-x86_64-verilator"));
        s.msys = true;
        s.installer = None;
        assert_eq!(plan(&s).unwrap().len(), 1);
    }

    #[test]
    fn docker_itself() {
        let mut s = system(Family::Debian);
        let l = lines(&docker_plan(&s, "ann").unwrap());
        assert_eq!(l[1], "sudo apt-get install -y docker.io");
        assert_eq!(l[2], "sudo usermod -aG docker ann");
        // root needs no group
        s.sudo = false;
        assert_eq!(docker_plan(&s, "root").unwrap().len(), 2);
        s.family = Family::OtherLinux;
        assert!(docker_plan(&s, "ann").is_err());
    }

    #[test]
    fn versions_and_jobs() {
        let policy = "verilator:\n  Installed: (none)\n  Candidate: 5.020-1\n";
        assert_eq!(candidate_version(policy), Some((5, 20)));
        assert_eq!(candidate_version("  Candidate: (none)\n"), None);
        assert_eq!(candidate_version(""), None);
        let mem = "MemTotal: 9 kB\nMemAvailable:    3900000 kB\n";
        assert_eq!(jobs(16, mem), 3);
        assert_eq!(jobs(2, mem), 2);
        assert_eq!(jobs(8, "MemAvailable: 100 kB\n"), 1);
        assert_eq!(jobs(8, ""), 8);
    }
}
