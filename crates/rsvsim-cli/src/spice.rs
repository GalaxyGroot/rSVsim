//! `rsvsim spice`: run an ngspice circuit in batch mode, then plot the raw
//! file or open it in rsvsim-vision. ngspice comes from `tools.ngspice` in
//! .rsvsimrc, else from PATH (plus `env.path_prepend`).

use std::{
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use rsvsim_toolchain::{os, rc::Config};
use serde_json::json;

use crate::{
    cli::Window,
    output::{CmdResult, print_json},
    setup::resolve,
    sim::{Global, load_config},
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

pub struct SpiceOpts<'a> {
    pub circuit: &'a Path,
    pub raw: Option<&'a Path>,
    pub ascii: bool,
    pub plot: &'a [String],
    pub output: &'a Path,
    pub vision: bool,
}

pub fn run(g: Global, o: SpiceOpts) -> CmdResult {
    if !o.circuit.is_file() {
        return Err(format!("{} is not a file", o.circuit.display()));
    }
    let config = load_config()?;
    let ngspice = find_ngspice(&config).ok_or(
        "ngspice not found: install it (macOS `brew install ngspice`, Linux \
         `sudo apt install ngspice`, Windows: ngspice.sourceforge.io), or save its path \
         with `rsvsim config set tools.ngspice <path>`",
    )?;
    let raw = o
        .raw
        .map(Path::to_path_buf)
        .unwrap_or_else(|| o.circuit.with_extension("raw"));
    let log = raw.with_extension("log");
    // a stale raw file must not pass for this run's result
    let _ = std::fs::remove_file(&raw);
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
    if !g.json {
        eprintln!("running {} on {}", ngspice.display(), o.circuit.display());
    }
    // ngspice prints a banner; keep it out of the way unless something fails
    let out = cmd
        .output()
        .map_err(|e| format!("can't run {}: {e}", ngspice.display()))?;
    let status = out.status;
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
            },
        );
    }
    Ok(ExitCode::SUCCESS)
}
