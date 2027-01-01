//! `rsvsim spice`: run an ngspice circuit in batch mode, then plot the raw
//! file or open it in rsvsim-vision. ngspice comes from `tools.ngspice` in
//! .rsvsimrc, else from PATH (plus `env.path_prepend`); with
//! `spice.backend = docker` (or `--backend docker`) it runs in the Docker image.

use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use rsvsim_toolchain::{
    docker::{self, DockerRun},
    os,
    rc::Config,
};
use rsvsim_wave::{
    raw,
    spice_meas::{Kind, Netlist},
    xy::{XyPlot, si6},
};
use serde_json::json;

use crate::{
    cli::{Backend, Window},
    compat::{self, Changed, Compat},
    output::{CmdResult, print_json},
    setup::resolve,
    sim::{Global, docker_ready, load_config},
    toolchain, wave,
};

/// `tools.ngspice`, else `ngspice` on the search path. On Windows its console
/// program, when both are there.
pub fn find_ngspice(config: &Config) -> Option<PathBuf> {
    match config.get_str("tools.ngspice") {
        Some(p) => {
            Some(for_console(resolve(p, &toolchain::extra_dirs(config))))
        }
        None => detect_ngspice(config),
    }
}

/// The `ngspice` on the search path.
pub fn detect_ngspice(config: &Config) -> Option<PathBuf> {
    let dirs = os::search_dirs(&toolchain::extra_dirs(config));
    os::find_in("ngspice", &dirs).map(for_console)
}

fn for_console(ngspice: PathBuf) -> PathBuf {
    if cfg!(windows) {
        console_program(ngspice)
    } else {
        ngspice
    }
}

/// ngspice for Windows has a program with a window, `ngspice.exe`, and one
/// for the console, `ngspice_con.exe`. The first shows message boxes and
/// prints nothing.
fn console_program(ngspice: PathBuf) -> PathBuf {
    let named = |n: &str| {
        ngspice
            .file_name()
            .is_some_and(|f| f.eq_ignore_ascii_case(n))
    };
    let console = ngspice.with_file_name("ngspice_con.exe");
    if (named("ngspice.exe") || named("ngspice")) && console.is_file() {
        return console;
    }
    ngspice
}

/// Is this a Windows program with a window (not a console program)?
fn has_window(program: &Path) -> bool {
    let read = || -> Option<u16> {
        let mut f = std::fs::File::open(program).ok()?;
        let mut at = |pos: u64, buf: &mut [u8]| {
            f.seek(SeekFrom::Start(pos)).ok()?;
            f.read_exact(buf).ok()
        };
        let mut pe = [0; 4];
        at(0x3c, &mut pe)?;
        let mut subsystem = [0; 2];
        // the PE signature, the file header, then 68 bytes in
        at(u64::from(u32::from_le_bytes(pe)) + 24 + 68, &mut subsystem)?;
        Some(u16::from_le_bytes(subsystem))
    };
    read() == Some(2) // IMAGE_SUBSYSTEM_WINDOWS_GUI
}

/// `ngspice-45` or `ngspice revision 30`: the version line, if it runs.
pub fn version(ngspice: &Path) -> Option<String> {
    if cfg!(windows) && has_window(ngspice) {
        return None; // it would wait for a click on a message box
    }
    let out = Command::new(ngspice).arg("--version").output().ok()?;
    version_line(&String::from_utf8_lossy(&out.stdout))
}

pub fn version_line(text: &str) -> Option<String> {
    text.lines()
        .map(|l| l.trim_start_matches(['*', ' ']).trim_end())
        .find(|l| l.starts_with("ngspice"))
        .map(|l| l.split(" : ").next().unwrap_or(l).to_string())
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
    compat: Option<Compat>,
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
    let mut of_ngspice = vec!["-b".to_string()];
    of_ngspice.extend(mode(compat));
    of_ngspice.extend([
        "-r".into(),
        text(&raw),
        "-o".into(),
        text(&log),
        text(&circuit),
    ]);
    let mut args = run.tool("ngspice", &of_ngspice);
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

/// ngspice's options for `compat`.
fn mode(compat: Option<Compat>) -> Vec<String> {
    compat.map_or_else(Vec::new, |c| {
        vec!["-D".into(), format!("ngbehavior={}", c.mode())]
    })
}

pub struct SpiceOpts<'a> {
    pub circuit: &'a Path,
    pub raw: Option<&'a Path>,
    pub ascii: bool,
    pub backend: Option<Backend>,
    pub compat: Option<Compat>,
    pub save: &'a [String],
    pub plot: &'a [String],
    pub output: &'a Path,
    pub vision: bool,
}

/// A finished ngspice run.
pub struct Done {
    pub log: PathBuf,
    pub ngspice: String,
    /// Warnings of its log.
    problems: Vec<String>,
}

/// Run ngspice on `circuit`, writing `raw`. `shown`: the
/// circuit's name for the message; without one nothing is printed.
pub fn simulate(
    config: &Config,
    circuit: &Path,
    raw: &Path,
    backend: Option<Backend>,
    compat: Option<Compat>,
    ascii: bool,
    shown: Option<&str>,
) -> Result<Done, String> {
    let log = raw.with_extension("log");
    // a stale raw file must not pass for this run's result
    let _ = std::fs::remove_file(raw);
    let in_docker = use_docker(config, backend);
    let mut _copy = None; // removed when this function returns
    let (mut cmd, ngspice) = if in_docker {
        let pdk = pdk_folder(config)?;
        _copy = translated(circuit, pdk.as_deref())?;
        let circuit = _copy.as_ref().map_or(circuit, |c| c.0.as_path());
        let files = (raw, log.as_path(), circuit);
        let (cmd, image) = docker_command(
            config,
            shown.is_none(),
            ascii,
            compat,
            pdk.as_deref(),
            files,
        )?;
        (cmd, format!("ngspice in Docker ({image})"))
    } else {
        let ngspice = find_ngspice(config).ok_or(
            "ngspice not found: install it (macOS `brew install ngspice`, Linux \
             `sudo apt install ngspice`, Windows: ngspice.sourceforge.io), save its path \
             with `rsvsim config set tools.ngspice <path>`, or use one in Docker with \
             `--backend docker`",
        )?;
        let mut cmd = Command::new(&ngspice);
        cmd.arg("-b")
            .args(mode(compat))
            .arg("-r")
            .arg(raw)
            .arg("-o")
            .arg(&log)
            .arg(circuit);
        if ascii {
            cmd.env("SPICE_ASCIIRAWFILE", "1");
        }
        (cmd, ngspice.display().to_string())
    };
    if let Some(name) = shown {
        eprintln!("running {ngspice} on {name}");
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
            crate::sim::docker_image(config)
        ));
    }
    let log_text = format!(
        "{}\n{}\n{}",
        std::fs::read_to_string(&log).unwrap_or_default(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let mut seen = std::collections::HashSet::new();
    let other = compat.and_then(|c| compat::other_mode(&log_text, c));
    let mut problems: Vec<String> = log_text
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
        .map(|l| l.trim().to_string())
        .collect();
    problems.extend(other);
    if !status.success() || !raw.is_file() {
        let mut msg = format!(
            "ngspice failed{} and wrote no raw file; log: {}",
            status
                .code()
                .map_or(String::new(), |c| format!(" (exit {c})")),
            log.display()
        );
        for p in &problems {
            msg.push_str(&format!("\n  {}", p));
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
    Ok(Done {
        log,
        ngspice,
        problems,
    })
}

pub fn show_changes(notes: &[String]) {
    if !notes.is_empty() {
        eprintln!("changed for ngspice, in a copy:");
    }
    for n in notes {
        eprintln!("  {n}");
    }
}

/// The circuit as ngspice gets it: a copy beside it, since its `.include`
/// lines are relative to that folder; `None` if it can be used as it is.
fn prepared(
    circuit: &Path,
    text: &str,
    o: &SpiceOpts,
) -> Result<(Option<TempCircuit>, Vec<String>), String> {
    if o.compat.is_none() && o.save.is_empty() {
        return Ok((None, Vec::new()));
    }
    let mut c = match o.compat {
        Some(c) => compat::translate(text, c),
        None => Changed {
            text: text.to_string(),
            notes: Vec::new(),
        },
    };
    if !o.save.is_empty() {
        c.text = compat::save(&c.text, &saved(o)).text;
    }
    let copy = TempCircuit(
        circuit
            .with_extension(format!("rsvsim-{}.tmp.cir", std::process::id())),
    );
    std::fs::write(&copy.0, &c.text)
        .map_err(|e| format!("{}: {e}", copy.0.display()))?;
    Ok((Some(copy), c.notes))
}

/// The signals of `--save`, and those that `--plot` needs.
fn saved(o: &SpiceOpts) -> Vec<String> {
    let mut names: Vec<String> = o
        .save
        .iter()
        .flat_map(|s| s.split_whitespace())
        .map(String::from)
        .collect();
    for v in o.plot.iter().flat_map(|p| compat::vectors(p)) {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&v)) {
            names.push(v);
        }
    }
    names
}

/// What a run tells besides its curves.
#[derive(Default)]
struct Results {
    meas: Vec<wave::MeasRow>,
    /// Analyses with one value for each name, and how many more there are.
    values: Vec<(String, Vec<Value>, usize)>,
    notes: Vec<String>,
}

struct Value {
    name: String,
    re: f64,
    im: f64,
    unit: &'static str,
}

/// So many values of an analysis are shown; the file has all.
const SHOWN: usize = 30;

/// Read the results that need no plot. Only when the circuit asks for some:
/// the file can be large.
fn results(text: &str, raw: &Path, o: &SpiceOpts) -> Results {
    let mut out = Results::default();
    let net = Netlist::parse(text).unwrap_or_else(|e| {
        out.notes.push(e);
        Netlist::default()
    });
    let has = |word: &str| {
        text.lines().any(|l| {
            l.split_whitespace()
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case(word))
        })
    };
    if has(".four") {
        out.notes.push(format!(
            "ngspice runs no .four line when it writes a raw file; use \
             `rsvsim calc {} \"thd(v(out), 1k)\"`",
            raw.display()
        ));
    }
    let values = [".op", ".tf", ".pz", ".sens", ".noise"];
    if net.statements.is_empty()
        && o.save.is_empty()
        && !values.iter().any(|w| has(w))
    {
        return out;
    }
    let plots = std::fs::read(raw)
        .map_err(|e| e.to_string())
        .and_then(|b| raw::parse(&b));
    let plots = match plots {
        Ok(p) => p,
        Err(e) => {
            out.notes.push(format!("{}: {e}", raw.display()));
            return out;
        }
    };
    let none =
        |k: Kind, _: &str| Err(format!("the run has no {} analysis", k.name()));
    out.meas = wave::meas_rows(&net, &|k| wave::raw_plot(&plots, k), &none);
    for p in plots.iter().filter(|p| p.is_values()) {
        let xy = XyPlot::from_raw(p);
        let mut v: Vec<Value> = xy
            .first_values()
            .map(|(name, re, im, unit)| Value {
                name: name.into(),
                re,
                im,
                unit,
            })
            .collect();
        // hundreds of parameters, most of no influence
        if p.name.to_lowercase().starts_with("sens") {
            v.retain(|v| v.re != 0.0);
            v.sort_by(|a, b| b.re.abs().total_cmp(&a.re.abs()));
        }
        let more = v.len().saturating_sub(SHOWN);
        out.values.push((p.name.clone(), v, more));
    }
    // ngspice leaves out a name it does not know without a word
    let known = |name: &str| {
        let n = name.to_lowercase();
        plots.iter().flat_map(|p| &p.vars).any(|(v, _)| {
            let v = raw::display_name(v).to_lowercase();
            v == n || v == format!("v({n})") || v == format!("i({n})")
        })
    };
    if !o.save.is_empty() {
        for n in saved(o) {
            if n != "all" && !known(&raw::display_name(&n)) {
                let hint = if n.starts_with(['i', 'I']) {
                    "; the current of a part is `@r1[i]`"
                } else {
                    ""
                };
                out.notes
                    .push(format!("ngspice has no `{n}` to save{hint}"));
            }
        }
    }
    out
}

impl Results {
    fn print(&self, circuit: &str) {
        for (analysis, values, more) in &self.values {
            println!("{analysis}:");
            for v in values.iter().take(SHOWN) {
                let text = if v.im == 0.0 && v.re.abs() >= 1e15 {
                    format!("{:e} {}", v.re, v.unit).trim_end().to_string()
                } else if v.im == 0.0 && v.unit.is_empty() {
                    format!("{:.6e}", v.re)
                } else if v.im == 0.0 {
                    si6(v.re, v.unit)
                } else {
                    let sign = if v.im < 0.0 { '-' } else { '+' };
                    let text =
                        format!("{:.6e} {sign} {:.6e}j", v.re, v.im.abs());
                    format!("{text} {}", v.unit).trim_end().to_string()
                };
                println!("  {:<28}= {text}", v.name);
            }
            if *more > 0 {
                println!("  and {more} more in the raw file");
            }
        }
        wave::print_meas(&self.meas, circuit);
    }

    fn values_json(&self) -> Vec<serde_json::Value> {
        let rows = self.values.iter().flat_map(|(a, values, _)| {
            values.iter().map(move |v| {
                json!({
                    "analysis": a, "name": v.name, "value": v.re,
                    "imag": v.im, "unit": v.unit,
                })
            })
        });
        rows.collect()
    }
}

pub fn run(g: Global, o: SpiceOpts) -> CmdResult {
    if !o.circuit.is_file() {
        return Err(format!("{} is not a file", o.circuit.display()));
    }
    let name = o.circuit.display().to_string();
    let bytes = std::fs::read(o.circuit).map_err(|e| format!("{name}: {e}"))?;
    let text = compat::decode(&bytes);
    if let Some(n) = compat::spectre(&text) {
        return Err(format!(
            "{name}:{n}: this is a Spectre circuit, and ngspice reads only \
             SPICE. Write the netlist again as HSPICE or SPICE from your \
             schematic, then use `--compat hspice`"
        ));
    }
    let config = load_config()?;
    let raw = o
        .raw
        .map(Path::to_path_buf)
        .unwrap_or_else(|| o.circuit.with_extension("raw"));
    let (copy, notes) = prepared(o.circuit, &text, &o)?;
    if !g.json {
        show_changes(&notes);
    }
    let circuit = copy.as_ref().map_or(o.circuit, |c| c.0.as_path());
    let done = {
        let shown = (!g.json).then_some(name.as_str());
        simulate(&config, circuit, &raw, o.backend, o.compat, o.ascii, shown)
    };
    let text = match &copy {
        Some(c) => std::fs::read_to_string(&c.0).unwrap_or(text),
        None => text,
    };
    drop(copy);
    let Done {
        log,
        ngspice,
        problems,
    } = done.map_err(|mut e| {
        for h in compat::hints(&text, o.compat) {
            e.push_str(&format!("\n  {h}"));
        }
        e
    })?;
    let found = results(&text, &raw, &o);
    if g.json && o.plot.is_empty() && !o.vision {
        let all = [problems, found.notes.clone()].concat();
        print_json(&json!({
            "ok": true, "raw": raw, "log": log, "ngspice": ngspice,
            "changed": notes, "notes": all,
            "measures": wave::meas_json(&found.meas),
            "values": found.values_json(),
        }));
    } else if !g.json {
        eprintln!("wrote {} (log {})", raw.display(), log.display());
        for p in &problems {
            eprintln!("  ngspice: {p}");
        }
        for n in &found.notes {
            eprintln!("  {n}");
        }
        found.print(&name);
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
                versus: None,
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
                tol: "",
                time_tol: "",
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
    fn the_console_ngspice_is_used() {
        let dir = std::env::temp_dir()
            .join(format!("rsvsim-ngspice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let window = dir.join("ngspice.exe");
        // alone, as MSYS2's
        assert_eq!(console_program(window.clone()), window);
        let console = dir.join("ngspice_con.exe");
        std::fs::write(&console, "").unwrap();
        assert_eq!(console_program(window), console);
        let other = dir.join("myspice.exe");
        assert_eq!(console_program(other.clone()), other);
        // a file that is no program
        assert!(!has_window(&console));
        std::fs::remove_dir_all(&dir).unwrap();
        #[cfg(windows)]
        {
            let system = PathBuf::from(std::env::var_os("WINDIR").unwrap());
            assert!(has_window(&system.join("explorer.exe")));
            assert!(!has_window(&system.join("System32/cmd.exe")));
        }
    }

    #[test]
    fn the_version_line() {
        let new = "******\n** ngspice-47 : Circuit level simulation program\n";
        assert_eq!(version_line(new).as_deref(), Some("ngspice-47"));
        let old = "ngspice compiled from ngspice revision 30\n";
        assert_eq!(version_line(old).as_deref(), Some(old.trim()));
        assert_eq!(version_line("** The team\n"), None);
    }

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
