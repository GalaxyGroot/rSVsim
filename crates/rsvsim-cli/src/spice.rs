//! `rsvsim spice`: run an ngspice circuit in batch mode, then plot the raw
//! file or open it in rsvsim-vision. ngspice comes from `tools.ngspice` in
//! .rsvsimrc, else from PATH (plus `env.path_prepend`); with
//! `spice.backend = docker` (or `--backend docker`) it runs in the Docker image.

use std::{
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use rsvsim_toolchain::{
    docker::{self, DockerRun},
    os,
    rc::Config,
};
use serde_json::json;

use crate::{
    cli::{Backend, Window},
    output::{CmdResult, print_json},
    setup::resolve,
    sim::{Global, docker_ready, load_config},
    toolchain, wave,
};

/// `tools.ngspice`, else `ngspice` on the search path.
pub fn find_ngspice(config: &Config) -> Option<PathBuf> {
    let extra = toolchain::extra_dirs(config);
    if let Some(p) = config.get_str("tools.ngspice") {
        return Some(resolve(p, &extra));
    }
    os::find_in("ngspice", &os::search_dirs(&extra))
}

/// `ngspice-45` or `ngspice revision 30`: the version line, if it runs.
pub fn version(ngspice: &Path) -> Option<String> {
    let out = Command::new(ngspice).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|l| l.contains("ngspice") && !l.trim().starts_with('*'))
        .map(|l| l.trim().trim_start_matches("** ").to_string())
}

/// `--backend`, else `spice.backend` in `.rsvsimrc` (default native).
pub fn use_docker(config: &Config, flag: Option<Backend>) -> bool {
    match flag {
        Some(b) => b == Backend::Docker,
        None => config.get_str("spice.backend") == Some("docker"),
    }
}

/// The folder the container sees: the current folder if the files are in it
/// (but not a whole drive), else the circuit's own.
fn shared_folder(cwd: &Path, circuit: &Path, raw: &Path) -> PathBuf {
    let whole_drive = cwd.parent().is_none();
    if !whole_drive && circuit.starts_with(cwd) && raw.starts_with(cwd) {
        return cwd.to_path_buf();
    }
    circuit.parent().unwrap_or(cwd).to_path_buf()
}

/// The folder `docker.pdk`, if set.
fn pdk_folder(config: &Config) -> Result<Option<String>, String> {
    let Some(p) = config.get_str("docker.pdk") else {
        return Ok(None);
    };
    let p = std::path::absolute(p).map_err(|e| format!("{p}: {e}"))?;
    if !p.is_dir() {
        return Err(format!(
            "docker.pdk: there is no folder {0}. To get SKY130 and IHP PDKs:\n  \
             docker run --rm -v \"{0}:/out\" ghcr.io/galaxygroot/open-pdks",
            p.display()
        ));
    }
    Ok(Some(p.to_string_lossy().into_owned()))
}

/// A copy of the circuit beside it, for one run.
struct TempCircuit(PathBuf);

impl Drop for TempCircuit {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The circuit with the PDK's paths as the container sees them, or `None` if
/// it can be used as it is.
fn translated(
    circuit: &Path,
    pdk: Option<&str>,
) -> Result<Option<TempCircuit>, String> {
    let Some(pdk) = pdk.filter(|p| docker::pdk_root(p) != *p) else {
        return Ok(None);
    };
    let bytes = std::fs::read(circuit)
        .map_err(|e| format!("{}: {e}", circuit.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let new = docker::replace_root(&text, pdk, docker::pdk_root(pdk));
    if new == text {
        return Ok(None);
    }
    let copy = TempCircuit(
        circuit
            .with_extension(format!("rsvsim-{}.tmp.cir", std::process::id())),
    );
    std::fs::write(&copy.0, new)
        .map_err(|e| format!("{}: {e}", copy.0.display()))?;
    Ok(Some(copy))
}

/// The `docker run` of ngspice on `circuit`.
fn docker_command(
    config: &Config,
    json: bool,
    ascii: bool,
    pdk: Option<&str>,
    (raw, log, circuit): (&Path, &Path, &Path),
) -> Result<(Command, String), String> {
    let full = |p: &Path| {
        std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()))
    };
    let (raw, log, circuit) = (full(raw)?, full(log)?, full(circuit)?);
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let root = shared_folder(&cwd, &circuit, &raw);
    if !raw.starts_with(&root) {
        return Err(format!(
            "with Docker the raw file must be in the circuit's folder ({}) or \
             below it",
            root.display()
        ));
    }
    let (docker, image) = docker_ready(config, json)?;
    let run = DockerRun {
        image: image.clone(),
        host_root: root.to_string_lossy().into_owned(),
        workdir: String::new(),
        user: docker::host_user(),
        network: false,
        entrypoint: None,
        name: None,
    };
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let mut args = run.tool(
        "ngspice",
        &[
            "-b".into(),
            "-r".into(),
            text(&raw),
            "-o".into(),
            text(&log),
            text(&circuit),
        ],
    );
    if ascii {
        // after `run --rm`
        args.splice(
            2..2,
            ["--env".to_string(), "SPICE_ASCIIRAWFILE=1".to_string()],
        );
    }
    if let Some(host) = pdk {
        let root = docker::pdk_root(host);
        let mut more = vec![
            "-v".to_string(),
            format!("{host}:{root}:ro"),
            "--env".to_string(),
            format!("PDK_ROOT={root}"),
        ];
        // the PDK's own .spiceinit uses both
        if let Ok(name) = std::env::var("PDK") {
            more.extend(["--env".to_string(), format!("PDK={name}")]);
        }
        args.splice(2..2, more);
    }
    let mut cmd = Command::new(docker);
    cmd.args(args);
    Ok((cmd, image))
}

pub struct SpiceOpts<'a> {
    pub circuit: &'a Path,
    pub raw: Option<&'a Path>,
    pub ascii: bool,
    pub backend: Option<Backend>,
    pub plot: &'a [String],
    pub output: &'a Path,
    pub vision: bool,
}

pub fn run(g: Global, o: SpiceOpts) -> CmdResult {
    if !o.circuit.is_file() {
        return Err(format!("{} is not a file", o.circuit.display()));
    }
    let config = load_config()?;
    let raw = o
        .raw
        .map(Path::to_path_buf)
        .unwrap_or_else(|| o.circuit.with_extension("raw"));
    let log = raw.with_extension("log");
    // a stale raw file must not pass for this run's result
    let _ = std::fs::remove_file(&raw);
    let in_docker = use_docker(&config, o.backend);
    let mut _copy = None; // removed when this function returns
    let (mut cmd, ngspice) = if in_docker {
        let pdk = pdk_folder(&config)?;
        _copy = translated(o.circuit, pdk.as_deref())?;
        let circuit = _copy.as_ref().map_or(o.circuit, |c| c.0.as_path());
        let files = (raw.as_path(), log.as_path(), circuit);
        let (cmd, image) =
            docker_command(&config, g.json, o.ascii, pdk.as_deref(), files)?;
        (cmd, format!("ngspice in Docker ({image})"))
    } else {
        let ngspice = find_ngspice(&config).ok_or(
            "ngspice not found: install it (macOS `brew install ngspice`, Linux \
             `sudo apt install ngspice`, Windows: ngspice.sourceforge.io), save its path \
             with `rsvsim config set tools.ngspice <path>`, or use one in Docker with \
             `--backend docker`",
        )?;
        let mut cmd = Command::new(&ngspice);
        cmd.arg("-b")
            .arg("-r")
            .arg(&raw)
            .arg("-o")
            .arg(&log)
            .arg(o.circuit);
        if o.ascii {
            cmd.env("SPICE_ASCIIRAWFILE", "1");
        }
        (cmd, ngspice.display().to_string())
    };
    if !g.json {
        eprintln!("running {ngspice} on {}", o.circuit.display());
    }
    // ngspice prints a banner; keep it out of the way unless something fails
    let out = cmd
        .output()
        .map_err(|e| format!("can't run {ngspice}: {e}"))?;
    let status = out.status;
    if in_docker && status.code() == Some(127) {
        return Err(format!(
            "there is no ngspice in the Docker image {}: choose one that has it \
             with `rsvsim config set docker.image <image>`, or use --backend native",
            crate::sim::docker_image(&config)
        ));
    }
    let log_text = format!(
        "{}\n{}\n{}",
        std::fs::read_to_string(&log).unwrap_or_default(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let mut seen = std::collections::HashSet::new();
    let problems: Vec<&str> = log_text
        .lines()
        .filter(|l| seen.insert(l.trim()))
        .filter(|l| {
            !l.contains("go to log-file") && !l.contains("goes to rawfile")
        })
        .filter(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("error")
                || l.contains("fatal")
                || l.contains("aborted")
                || l.contains("warning")
                || l.contains("unknown")
        })
        .take(10)
        .collect();
    if !status.success() || !raw.is_file() {
        let mut msg = format!(
            "ngspice failed{} and wrote no raw file; log: {}",
            status
                .code()
                .map_or(String::new(), |c| format!(" (exit {c})")),
            log.display()
        );
        for p in &problems {
            msg.push_str(&format!("\n  {}", p.trim()));
        }
        if problems.is_empty() {
            msg.push_str("\n  does the circuit have an analysis line (.tran, .dc, .ac, .op)?");
        }
        if in_docker && log_text.to_ascii_lowercase().contains("could not find")
        {
            msg.push_str(
                "\n  the container sees only the circuit's folder and the PDK folder: \
                 set it with `rsvsim config set docker.pdk <folder>`",
            );
        }
        return Err(msg);
    }
    if g.json && o.plot.is_empty() && !o.vision {
        print_json(
            &json!({ "ok": true, "raw": raw, "log": log, "ngspice": ngspice }),
        );
    } else if !g.json {
        eprintln!("wrote {} (log {})", raw.display(), log.display());
        for p in &problems {
            eprintln!("  ngspice: {}", p.trim());
        }
    }
    let raw_text = raw.to_string_lossy().into_owned();
    if !o.plot.is_empty() {
        let window = Window::default();
        let code = wave::plot(
            g,
            wave::PlotOpts {
                signals: o.plot,
                file: Some(&raw_text),
                output: o.output,
                width: 1200,
                title: None,
                time_unit: "ns",
                analysis: None,
                exprs: &[],
                open: false,
                window: &window,
            },
        )?;
        if code != ExitCode::SUCCESS || !o.vision {
            return Ok(code);
        }
    }
    if o.vision {
        return wave::vision(
            g,
            wave::VisionOpts {
                file: Some(&raw_text),
                add: o.plot,
                session: None,
                cursors: None,
                time_unit: "ns",
                screenshot: None,
                exprs: &[],
                compare: None,
                log: None,
                analysis: None,
                mcp_serve: None,
            },
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_container_sees_the_folder_with_the_files() {
        let f = |cwd: &str, circuit: &str, raw: &str| {
            shared_folder(Path::new(cwd), Path::new(circuit), Path::new(raw))
        };
        // both below the current folder: `.include ../models` works
        assert_eq!(f("/p", "/p/tb/a.cir", "/p/out/a.raw"), Path::new("/p"));
        // elsewhere: the circuit's folder
        assert_eq!(f("/q", "/p/tb/a.cir", "/p/tb/a.raw"), Path::new("/p/tb"));
        // never a whole drive
        assert_eq!(f("/", "/p/a.cir", "/p/a.raw"), Path::new("/p"));
    }
}
