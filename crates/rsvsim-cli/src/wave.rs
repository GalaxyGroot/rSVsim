//! `rsvsim wave [open] [file]` (P5): open the newest trace in a viewer.
//! `wave query` and `wave diff` (P5b) read traces through `wavedata`.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::SystemTime,
};

use rsvsim_toolchain::os;
use rsvsim_wave::vector::Sheet;
use serde_json::json;

use crate::{
    cli::Window,
    output::{CmdResult, print_json},
    setup::resolve,
    sim::{Global, load_config},
    toolchain,
    wavedata::{self, Sig, Trace, Zs, format_time, parse_time, plot},
};

/// The newest `.vcd` / `.fst` under `root` (hidden folders, `build` and
/// `target` are skipped, as for `sources`).
pub fn latest_trace(root: &Path) -> Option<PathBuf> {
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    for pattern in ["**/*.vcd", "**/*.fst"] {
        for p in rsvsim_project::expand(root, pattern).unwrap_or_default() {
            if let Ok(t) = fs::metadata(&p).and_then(|m| m.modified()) {
                found.push((t, p));
            }
        }
    }
    found
        .into_iter()
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, p)| p)
}

/// The viewer: `tools.wave_viewer`, else Surfer or GTKWave on PATH, else
/// (macOS) their apps in /Applications or ~/Applications.
pub fn find_viewer(config: &rsvsim_toolchain::rc::Config) -> Option<PathBuf> {
    let extra = toolchain::extra_dirs(config);
    if let Some(v) = config.get_str("tools.wave_viewer") {
        return Some(resolve(v, &extra));
    }
    let dirs = os::search_dirs(&extra);
    for name in ["surfer", "gtkwave"] {
        if let Some(p) = os::find_in(name, &dirs) {
            return Some(p);
        }
    }
    if cfg!(target_os = "macos") {
        let mut app_dirs = vec![PathBuf::from("/Applications")];
        app_dirs.extend(os::home_dir().map(|h| h.join("Applications")));
        for d in app_dirs {
            for app in ["Surfer.app", "gtkwave.app", "GTKWave.app"] {
                let p = d.join(app);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
    }
    find_vision(&dirs)
}

/// rsvsim's own viewer: `rsvsim-vision` next to this program, else on PATH;
/// on macOS also inside `rsvsim-vision.app` (the release archive's) next to
/// this program, in /Applications or in ~/Applications.
pub fn find_vision(dirs: &[PathBuf]) -> Option<PathBuf> {
    let name = format!("rsvsim-vision{}", std::env::consts::EXE_SUFFIX);
    let here = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    here.as_ref()
        .map(|d| d.join(&name))
        .filter(|p| p.is_file())
        .or_else(|| os::find_in("rsvsim-vision", dirs))
        .or_else(|| {
            if !cfg!(target_os = "macos") {
                return None;
            }
            let mut places: Vec<PathBuf> = here.into_iter().collect();
            places.push(PathBuf::from("/Applications"));
            places.extend(os::home_dir().map(|h| h.join("Applications")));
            places
                .into_iter()
                .map(|d| {
                    d.join(VISION_APP).join("Contents/MacOS/rsvsim-vision")
                })
                .find(|p| p.is_file())
        })
}

/// The macOS app bundle of rsvsim-vision in the release archive.
pub const VISION_APP: &str = "rsvsim-vision.app";

/// Where to tell people to find rsvsim-vision when it is missing.
pub const VISION_MISSING: &str = "rsvsim-vision not found: it ships next to rsvsim in the release \
     archive (on macOS as rsvsim-vision.app, next to rsvsim or in Applications); from a source \
     tree run `cargo build --release -p rsvsim-vision`";

/// How to start `viewer` on `trace`: a macOS `.app` goes through `open -a`.
pub fn viewer_command(viewer: &Path, trace: &Path) -> (PathBuf, Vec<String>) {
    let file = trace.to_string_lossy().into_owned();
    if viewer.extension().is_some_and(|e| e == "app") {
        (
            PathBuf::from("open"),
            vec!["-a".into(), viewer.to_string_lossy().into_owned(), file],
        )
    } else {
        (viewer.to_path_buf(), vec![file])
    }
}

const NO_VIEWER: &str = "no waveform viewer found. Install Surfer (https://surfer-project.org) \
     or GTKWave (Linux: `sudo apt install gtkwave`), or put rsvsim-vision next to rsvsim; \
     if it isn't on PATH, save it with \
     `rsvsim config set tools.wave_viewer <path>`";

/// The given trace, or the newest one in the project.
pub fn trace_path(cwd: &Path, file: Option<&str>) -> Result<PathBuf, String> {
    Ok(match file {
        Some(f) => {
            let p = cwd.join(f);
            if !p.is_file() {
                return Err(format!("{f} is not a file"));
            }
            p
        }
        None => {
            let root = rsvsim_project::find(cwd)
                .and_then(|f| f.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| cwd.to_path_buf());
            latest_trace(&root).ok_or_else(|| {
                format!(
                    "no .vcd or .fst file under {}; write one with `rsvsim run --trace vcd` \
                     (or `trace = \"vcd\"` under [build] in rsvsim.toml) and $dumpfile/$dumpvars \
                     in the testbench",
                    root.display()
                )
            })?
        }
    })
}

pub fn open(g: Global, file: Option<&str>) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let trace = trace_path(&cwd, file)?;
    let config = load_config()?;
    let shown = crate::render::display_path(&trace, &cwd);
    let Some(viewer) = find_viewer(&config) else {
        return Err(format!("{NO_VIEWER}\ntrace: {shown}"));
    };
    let (program, args) = viewer_command(&viewer, &trace);
    Command::new(&program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("can't run {}: {e}", program.display()))?;
    if g.json {
        print_json(&json!({ "ok": true, "file": trace, "viewer": viewer }));
    } else {
        eprintln!("opening {shown} in {}", viewer.display());
    }
    Ok(ExitCode::SUCCESS)
}

/// `[from, to]` in zs; open ends are the trace start and end.
pub fn window(w: &Window, unit: Zs, end: Zs) -> Result<(Zs, Zs), String> {
    let from = w.from.as_deref().map(|t| parse_time(t, unit)).transpose()?;
    let to = w.to.as_deref().map(|t| parse_time(t, unit)).transpose()?;
    let (from, to) =
        (from.unwrap_or(0), to.unwrap_or(end.max(from.unwrap_or(0))));
    if from > to {
        return Err(format!(
            "--from {} is after --to {}",
            format_time(from),
            format_time(to)
        ));
    }
    Ok((from, to))
}

fn val_json(v: Option<&wavedata::Val>) -> serde_json::Value {
    match v {
        None => serde_json::Value::Null,
        Some(wavedata::Val::Bits(b)) => {
            json!({ "bits": b, "value": v.and_then(|v| v.as_u128()).map(|n| n.to_string()), "text": v.map(|v| v.show()) })
        }
        Some(other) => json!({ "text": other.show() }),
    }
}

fn shown(v: Option<&wavedata::Val>) -> String {
    v.map_or_else(|| "(no value yet)".into(), |v| v.show())
}

/// Femtoseconds, for `--json` (sub-fs parts are dropped).
fn fs(t: Zs) -> u64 {
    u64::try_from(t / 1_000_000).unwrap_or(u64::MAX)
}

pub struct QueryOpts<'a> {
    pub signal: Option<&'a str>,
    pub file: Option<&'a str>,
    pub at: Option<&'a str>,
    pub first: Option<&'a str>,
    pub list: bool,
    pub window: &'a Window,
}

pub fn query(g: Global, o: QueryOpts) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let path = trace_path(&cwd, o.file)?;
    let mut trace = Trace::open(&path)?;
    let file = crate::render::display_path(&path, &cwd);

    if o.list {
        let names: Vec<&str> = trace
            .names()
            .filter(|n| o.signal.is_none_or(|f| n.contains(f)))
            .collect();
        if g.json {
            print_json(&json!({ "ok": true, "file": path, "signals": names }));
        } else {
            for n in &names {
                println!("{n}");
            }
            eprintln!("{} signals in {file}", names.len());
        }
        return Ok(ExitCode::SUCCESS);
    }

    let (from, to) = window(o.window, trace.unit, trace.end())?;
    let signal = o.signal.map(|s| trace.find(s)).transpose()?;

    if let Some(cond) = o.first {
        let mut expr = wavedata::parse_expr(cond)?;
        let mut full = HashMap::new();
        for s in expr.signals() {
            full.insert(s.clone(), trace.find(&s)?);
        }
        expr.rename(|s| full.get(s).cloned().unwrap_or_else(|| s.to_string()));
        let mut names = expr.signals();
        names.extend(signal.clone());
        names.sort();
        names.dedup();
        let sigs = trace.load(&names);
        let found = wavedata::first_true(&expr, &sigs, from, to);
        let values: Vec<(&Sig, Option<&wavedata::Val>)> = sigs
            .iter()
            .map(|s| (s, found.and_then(|t| s.at(t))))
            .collect();
        if g.json {
            print_json(&json!({
                "ok": true,
                "file": path,
                "condition": cond,
                "found": found.is_some(),
                "time": found.map(format_time),
                "time_fs": found.map(fs),
                "values": values.iter().map(|(s, v)| json!({ "signal": s.name, "value": val_json(*v) })).collect::<Vec<_>>(),
            }));
        } else {
            match found {
                Some(t) => {
                    println!("`{cond}` is first true at {}", format_time(t));
                    for (s, v) in &values {
                        println!("  {} = {}", s.name, shown(*v));
                    }
                }
                None => println!(
                    "`{cond}` is never true between {} and {} in {file}",
                    format_time(from),
                    format_time(to)
                ),
            }
        }
        return Ok(if found.is_some() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }

    let Some(signal) = signal else {
        return Err(
            "name a signal (see `rsvsim wave query --list`), or use --first \"<condition>\""
                .into(),
        );
    };
    let sig = trace
        .load(std::slice::from_ref(&signal))
        .pop()
        .unwrap_or_default();

    if let Some(at) = o.at {
        let t = parse_time(at, trace.unit)?;
        let v = sig.at(t);
        if g.json {
            print_json(&json!({
                "ok": true, "file": path, "signal": signal,
                "time": format_time(t), "time_fs": fs(t), "value": val_json(v),
            }));
        } else {
            println!("{signal} = {} at {}", shown(v), format_time(t));
        }
        return Ok(ExitCode::SUCCESS);
    }

    // --changes (the default): the value at `from`, then each change.
    let mut rows: Vec<(Zs, &wavedata::Val)> = Vec::new();
    if let Some(v) = sig.at(from) {
        rows.push((from, v));
    }
    rows.extend(
        sig.changes
            .iter()
            .filter(|(t, _)| *t > from && *t <= to)
            .map(|(t, v)| (*t, v)),
    );
    if g.json {
        print_json(&json!({
            "ok": true, "file": path, "signal": signal,
            "changes": rows.iter().map(|(t, v)| json!({ "time": format_time(*t), "time_fs": fs(*t), "value": val_json(Some(v)) })).collect::<Vec<_>>(),
        }));
    } else {
        println!("{signal}:");
        let width = rows
            .iter()
            .map(|(t, _)| format_time(*t).len())
            .max()
            .unwrap_or(0);
        for (t, v) in &rows {
            println!("  {:>width$}  {}", format_time(*t), v.show());
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub struct DiffOpts<'a> {
    pub a: &'a str,
    pub b: &'a str,
    pub map: &'a [String],
    pub ignore: &'a [String],
    pub show: usize,
    pub open: bool,
    pub window: &'a Window,
}

/// `OLD=NEW` pairs from `--map`.
fn parse_maps(maps: &[String]) -> Result<Vec<(String, String)>, String> {
    maps.iter()
        .map(|m| {
            m.split_once('=')
                .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
                .filter(|(a, _)| !a.is_empty())
                .ok_or_else(|| format!("--map {m}: write it as OLD=NEW, for example tb_old.dut=tb.dut"))
        })
        .collect()
}

/// A name from trace A as it is called in trace B.
pub fn map_name(name: &str, maps: &[(String, String)]) -> String {
    for (old, new) in maps {
        if let Some(rest) = name.strip_prefix(old.as_str())
            && (rest.is_empty() || rest.starts_with('.') || old.ends_with('.'))
        {
            return format!("{new}{rest}");
        }
    }
    name.to_string()
}

pub fn diff(g: Global, o: DiffOpts) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let (pa, pb) = (trace_path(&cwd, Some(o.a))?, trace_path(&cwd, Some(o.b))?);
    let maps = parse_maps(o.map)?;
    let (mut ta, mut tb) = (Trace::open(&pa)?, Trace::open(&pb)?);
    // Windows are read in A's units; both traces are compared in zs.
    let (from, to) = window(o.window, ta.unit, ta.end().max(tb.end()))?;

    let kept = |n: &str| !o.ignore.iter().any(|i| n.contains(i.as_str()));
    let b_names: std::collections::HashSet<String> =
        tb.names().filter(|n| kept(n)).map(str::to_string).collect();
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut only_a: Vec<String> = Vec::new();
    for n in ta.names().filter(|n| kept(n)) {
        let m = map_name(n, &maps);
        if b_names.contains(&m) {
            pairs.push((n.to_string(), m));
        } else {
            only_a.push(n.to_string());
        }
    }
    let matched: std::collections::HashSet<&str> =
        pairs.iter().map(|(_, m)| m.as_str()).collect();
    let mut only_b: Vec<String> = b_names
        .iter()
        .filter(|n| !matched.contains(n.as_str()))
        .cloned()
        .collect();
    only_b.sort();
    if pairs.is_empty() {
        return Err(format!(
            "the traces have no signal names in common; map them with --map OLD=NEW \
             (A has e.g. {}, B has e.g. {})",
            ta.names().next().unwrap_or("-"),
            tb.names().next().unwrap_or("-")
        ));
    }

    let sa = ta.load(&pairs.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>());
    let sb: HashMap<String, Sig> = tb
        .load(&pairs.iter().map(|(_, b)| b.clone()).collect::<Vec<_>>())
        .into_iter()
        .map(|s| (s.name.clone(), s))
        .collect();
    let mut diffs: Vec<(&str, wavedata::Difference)> = Vec::new();
    for (a, (_, bname)) in sa.iter().zip(&pairs) {
        if let Some(b) = sb.get(bname)
            && let Some(d) = wavedata::first_difference(a, b, from, to)
        {
            diffs.push((a.name.as_str(), d));
        }
    }
    diffs.sort_by(|x, y| x.1.0.cmp(&y.1.0).then(x.0.cmp(y.0)));
    let first = diffs.first().map(|d| d.1.0);
    let at_first: Vec<&(&str, wavedata::Difference)> =
        diffs.iter().filter(|d| Some(d.1.0) == first).collect();

    let viewer = if o.open && first.is_some() {
        let config = load_config()?;
        let v = find_viewer(&config).ok_or_else(|| NO_VIEWER.to_string())?;
        let (program, args) = viewer_command(&v, &pb);
        Command::new(&program)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("can't run {}: {e}", program.display()))?;
        Some(v)
    } else {
        None
    };

    if g.json {
        let row = |(n, (t, va, vb)): &&(&str, wavedata::Difference)| json!({ "signal": n, "time": format_time(*t), "time_fs": fs(*t), "a": val_json(va.as_ref()), "b": val_json(vb.as_ref()) });
        print_json(&json!({
            "ok": true,
            "a": pa, "b": pb,
            "same": first.is_none(),
            "first_time": first.map(format_time),
            "first_time_fs": first.map(fs),
            "compared": pairs.len(),
            "differing": diffs.len(),
            "at_first": at_first.iter().map(row).collect::<Vec<_>>(),
            "later": diffs.iter().filter(|d| Some(d.1.0) != first).take(o.show).collect::<Vec<_>>().iter().map(row).collect::<Vec<_>>(),
            "only_in_a": only_a, "only_in_b": only_b,
            "viewer": viewer,
        }));
    } else {
        let (na, nb) = (
            crate::render::display_path(&pa, &cwd),
            crate::render::display_path(&pb, &cwd),
        );
        match first {
            None => println!(
                "same: {} signals agree between {} and {}",
                pairs.len(),
                format_time(from),
                format_time(to)
            ),
            Some(t) => {
                println!(
                    "first difference at {} ({} of {} signals differ somewhere)",
                    format_time(t),
                    diffs.len(),
                    pairs.len()
                );
                let w = at_first
                    .iter()
                    .take(o.show)
                    .map(|d| d.0.len())
                    .max()
                    .unwrap_or(0);
                println!("  {:w$}  {na}  |  {nb}", "");
                for (n, (_, va, vb)) in at_first.iter().take(o.show) {
                    println!(
                        "  {n:w$}  {}  |  {}",
                        shown(va.as_ref()),
                        shown(vb.as_ref())
                    );
                }
                if at_first.len() > o.show {
                    println!(
                        "  ... and {} more at this time",
                        at_first.len() - o.show
                    );
                }
                let later: Vec<_> =
                    diffs.iter().filter(|d| Some(d.1.0) != first).collect();
                if !later.is_empty() && o.show > 0 {
                    println!("later first differences:");
                    for (n, (t, va, vb)) in later.iter().take(o.show) {
                        println!(
                            "  {:>12}  {n}: {}  |  {}",
                            format_time(*t),
                            shown(va.as_ref()),
                            shown(vb.as_ref())
                        );
                    }
                    if later.len() > o.show {
                        println!(
                            "  ... and {} more (--show N lists more)",
                            later.len() - o.show
                        );
                    }
                }
            }
        }
        for (label, list) in [(&na, &only_a), (&nb, &only_b)] {
            if !list.is_empty() {
                println!(
                    "{} signals only in {label} (e.g. {}); --map OLD=NEW pairs renamed scopes",
                    list.len(),
                    list.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                );
            }
        }
        if let (Some(v), Some(t)) = (&viewer, first) {
            eprintln!(
                "opened {nb} in {}; go to {}",
                v.display(),
                format_time(t)
            );
        }
    }
    Ok(if first.is_none() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub struct PlotOpts<'a> {
    pub signals: &'a [String],
    pub file: Option<&'a str>,
    pub output: &'a Path,
    pub width: u32,
    pub title: Option<&'a str>,
    pub time_unit: &'a str,
    pub analysis: Option<&'a str>,
    pub exprs: &'a [String],
    pub open: bool,
    pub window: &'a Window,
}

fn open_with_system(path: &Path) -> Result<(), String> {
    let mut c = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        Command::new("xdg-open")
    };
    c.arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("can't open {}: {e}", path.display()))
}

pub struct VisionOpts<'a> {
    pub file: Option<&'a str>,
    pub add: &'a [String],
    pub session: Option<&'a Path>,
    pub cursors: Option<&'a str>,
    pub time_unit: &'a str,
    pub screenshot: Option<&'a Path>,
    pub exprs: &'a [String],
    pub compare: Option<&'a Path>,
    pub log: Option<&'a Path>,
    pub analysis: Option<&'a str>,
    /// The port of the window's MCP server, 0: any.
    pub mcp_serve: Option<u16>,
}

/// rsvsim-vision's option for its MCP server.
pub fn serve_arg(port: u16) -> String {
    format!("--mcp-serve={port}")
}

/// `rsvsim vision`: run the rsvsim-vision window and wait for it.
pub fn vision(g: Global, o: VisionOpts) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let file = match trace_path(&cwd, o.file) {
        Ok(f) => Some(f),
        // the client can open files later
        Err(_) if o.mcp_serve.is_some() && o.file.is_none() => None,
        Err(e) => return Err(e),
    };
    let config = load_config()?;
    let dirs = os::search_dirs(&toolchain::extra_dirs(&config));
    let program = find_vision(&dirs).ok_or(VISION_MISSING)?;
    let mut cmd = Command::new(&program);
    cmd.args(&file).arg("--time-unit").arg(o.time_unit);
    cmd.args(o.mcp_serve.map(serve_arg));
    for a in o.add {
        cmd.arg("--add").arg(a);
    }
    if let Some(s) = o.session {
        cmd.arg("--session").arg(s);
    }
    if let Some(c) = o.cursors {
        cmd.arg("--cursors").arg(c);
    }
    for e in o.exprs {
        cmd.arg("--expr").arg(e);
    }
    // relative to where rsvsim was started, like FILE
    if let Some(c) = o.compare {
        cmd.arg("--compare").arg(cwd.join(c));
    }
    if let Some(l) = o.log {
        cmd.arg("--log").arg(cwd.join(l));
    }
    if let Some(a) = o.analysis {
        cmd.arg("--analysis").arg(a);
    }
    if let Some(s) = o.screenshot {
        cmd.arg("--screenshot").arg(s);
    }
    if !g.json {
        eprintln!(
            "opening {} in rsvsim-vision",
            file.as_ref().map_or_else(
                || "a window".into(),
                |f| crate::render::display_path(f, &cwd)
            )
        );
    }
    let status = cmd
        .status()
        .map_err(|e| format!("can't run {}: {e}", program.display()))?;
    if g.json {
        print_json(
            &json!({ "ok": status.success(), "file": file, "viewer": program }),
        );
    }
    // rsvsim-vision already printed its error
    if status.success() {
        Ok(ExitCode::SUCCESS)
    } else {
        Err(String::new())
    }
}

/// Write the plot bytes for `output`'s extension.
fn write_plot(
    cwd: &Path,
    output: &Path,
    svg: impl Fn() -> String,
    html: impl Fn() -> String,
) -> Result<(PathBuf, String), String> {
    let out = cwd.join(output);
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let bytes = match ext.as_str() {
        "svg" => svg().into_bytes(),
        "html" | "htm" => html().into_bytes(),
        "png" => plot::png(&svg(), 2.0)?,
        "pdf" => rsvsim_wave::vector::pdf(&svg(), Sheet::Plot)?,
        "ps" => rsvsim_wave::vector::ps(&svg(), Sheet::Plot)?,
        "eps" => rsvsim_wave::vector::eps(&svg())?,
        _ => {
            return Err(format!(
                "{}: the output must end in .svg, .pdf, .ps, .eps, .png or .html",
                output.display()
            ));
        }
    };
    if let Some(d) = out.parent() {
        fs::create_dir_all(d)
            .map_err(|e| format!("can't create {}: {e}", d.display()))?;
    }
    fs::write(&out, bytes)
        .map_err(|e| format!("can't write {}: {e}", out.display()))?;
    Ok((out, ext))
}

/// `rsvsim plot` for a DC/AC (non-time) analysis of a raw file.
fn plot_xy(
    g: Global,
    o: &PlotOpts,
    cwd: &Path,
    path: &Path,
    raw: &wavedata::raw::RawPlot,
) -> CmdResult {
    use wavedata::xy;
    let p = xy::XyPlot::from_raw(raw);
    let series = o
        .signals
        .iter()
        .map(|s| p.series(s))
        .collect::<Result<Vec<_>, _>>()?;
    let (lo, hi) = p.x_range();
    let x_range = match (&o.window.from, &o.window.to) {
        (None, None) => None,
        (f, t) => Some((
            f.as_deref().map(xy::parse_si).transpose()?.unwrap_or(lo),
            t.as_deref().map(xy::parse_si).transpose()?.unwrap_or(hi),
        )),
    };
    let opts = xy::XyOptions {
        width: o.width,
        title: Some(
            o.title
                .map(str::to_string)
                .unwrap_or_else(|| format!("{} ({})", p.title, p.analysis)),
        ),
        x_range,
        log_x: None,
        cursors: Vec::new(),
    };
    let (out, ext) = write_plot(
        cwd,
        o.output,
        || xy::svg(&p, &series, &opts),
        || xy::html(&p, &series, &opts),
    )?;
    if o.open {
        open_with_system(&out)?;
    }
    let (a, b) = x_range.unwrap_or((lo, hi));
    let shown = crate::render::display_path(&out, cwd);
    if g.json {
        print_json(&json!({
            "ok": true,
            "output": out,
            "format": ext,
            "source": path,
            "analysis": p.analysis,
            "x": p.x_name,
            "log_x": p.log_x && a > 0.0,
            "series": series.iter().map(|s| json!({
                "name": s.name,
                "unit": s.unit,
                "curves": s.curves.iter().map(|c| c.label.clone()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "from": xy::si(a, &p.x_unit),
            "to": xy::si(b, &p.x_unit),
        }));
    } else {
        eprintln!(
            "wrote {shown}: {} panel{} of the {}, {} to {}",
            series.len(),
            if series.len() == 1 { "" } else { "s" },
            p.analysis,
            xy::si(a, &p.x_unit),
            xy::si(b, &p.x_unit)
        );
    }
    Ok(ExitCode::SUCCESS)
}

pub fn plot(g: Global, o: PlotOpts) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let path = trace_path(&cwd, o.file)?;
    let csv_unit = wavedata::csv::unit_zs(o.time_unit).ok_or_else(|| {
        format!("--time-unit {}: use s, ms, us, ns, ps or fs", o.time_unit)
    })?;
    let is_raw = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("raw"));
    if is_raw {
        let bytes = fs::read(&path)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        let plots = wavedata::raw::parse(&bytes)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let chosen = match o.analysis {
            Some(a) => Some(wavedata::xy::pick(&plots, Some(a))?),
            None if plots.iter().any(|p| p.is_transient()) => None,
            None => Some(wavedata::xy::pick(&plots, None)?),
        };
        if let Some(p) = chosen
            && !p.is_transient()
        {
            if !o.exprs.is_empty() {
                return Err(
                    "--expr works on time-domain data (traces, CSV, transient analyses); \
                     for AC use views like vdb(out) or v(out):phase"
                        .into(),
                );
            }
            return plot_xy(g, &o, &cwd, &path, p);
        }
    }
    let mut source = wavedata::Source::open(&path, csv_unit)?;
    let mut names = source.names();
    // derived signals: computed here, then plotted by name like the others
    let mut derived: Vec<Sig> = Vec::new();
    for spec in o.exprs {
        let (name, text) = wavedata::expr::parse_named(spec)?;
        if wavedata::resolve_name(names.iter().map(String::as_str), &name)
            .is_ok()
        {
            return Err(format!(
                "--expr {spec}: `{name}` is already a signal of the file; pick another name"
            ));
        }
        let d = wavedata::expr::Derived::parse(&name, &text, &names)
            .map_err(|e| format!("--expr {spec}: {e}"))?;
        let inputs: Vec<String> = d
            .inputs()
            .iter()
            .filter(|n| !derived.iter().any(|s| &s.name == *n))
            .cloned()
            .collect();
        let loaded = source.load(&inputs);
        let sig = d
            .compute(
                &|n| loaded.iter().chain(derived.iter()).find(|s| s.name == n),
                (0, source.end()),
            )
            .map_err(|e| format!("--expr {spec}: {e}"))?;
        names.push(name);
        derived.push(sig);
    }
    let specs =
        plot::resolve_specs(&names, o.signals).map_err(|e| match source {
            // `wave query --list` reads only traces: name the columns here
            wavedata::Source::Samples { .. } => format!(
                "{e}; {} has: {}",
                path.file_name().map_or_else(String::new, |f| f
                    .to_string_lossy()
                    .into_owned()),
                names
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            wavedata::Source::Trace(_) => e,
        })?;
    let wanted: Vec<String> = specs
        .iter()
        .map(|(n, _)| n.clone())
        .filter(|n| !derived.iter().any(|s| &s.name == n))
        .collect();
    let loaded = source.load(&wanted);
    let sigs: Vec<Sig> = specs
        .iter()
        .filter_map(|(n, _)| {
            derived
                .iter()
                .chain(loaded.iter())
                .find(|s| &s.name == n)
                .cloned()
        })
        .collect();
    let (end, unit) = (source.end(), source.unit(csv_unit));
    let (from, to) = window(o.window, unit, end)?;
    let lanes: Vec<plot::Lane> = sigs
        .into_iter()
        .zip(&specs)
        .map(|(sig, (_, style))| plot::Lane {
            label: sig
                .name
                .strip_prefix("TOP.")
                .unwrap_or(&sig.name)
                .to_string(),
            sig,
            style: *style,
            with: Vec::new(),
        })
        .collect();
    let opts = plot::Options {
        from,
        to,
        width: o.width,
        title: o.title.map(str::to_string),
        cursors: Vec::new(),
    };
    let out = cwd.join(o.output);
    let out_ext = out
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let bytes = match out_ext.as_str() {
        "svg" => plot::svg(&lanes, &opts).into_bytes(),
        "html" | "htm" => plot::html(&lanes, &opts).into_bytes(),
        "png" => plot::png(&plot::svg(&lanes, &opts), 2.0)?,
        "pdf" => {
            rsvsim_wave::vector::pdf(&plot::svg(&lanes, &opts), Sheet::Plot)?
        }
        "ps" => {
            rsvsim_wave::vector::ps(&plot::svg(&lanes, &opts), Sheet::Plot)?
        }
        "eps" => rsvsim_wave::vector::eps(&plot::svg(&lanes, &opts))?,
        _ => {
            return Err(format!(
                "{}: the output must end in .svg, .pdf, .ps, .eps, .png or .html",
                o.output.display()
            ));
        }
    };
    if let Some(d) = out.parent() {
        fs::create_dir_all(d)
            .map_err(|e| format!("can't create {}: {e}", d.display()))?;
    }
    fs::write(&out, bytes)
        .map_err(|e| format!("can't write {}: {e}", out.display()))?;
    if o.open {
        open_with_system(&out)?;
    }
    let shown = crate::render::display_path(&out, &cwd);
    if g.json {
        print_json(&json!({
            "ok": true,
            "output": out,
            "format": out_ext,
            "source": path,
            "lanes": lanes.iter().map(|l| &l.sig.name).collect::<Vec<_>>(),
            "from": format_time(from),
            "to": format_time(to),
        }));
    } else {
        eprintln!(
            "wrote {shown}: {} lane{}, {} to {}",
            lanes.len(),
            if lanes.len() == 1 { "" } else { "s" },
            format_time(from),
            format_time(to)
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_trace_wins() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("sim")).unwrap();
        fs::create_dir_all(d.path().join("build")).unwrap();
        assert_eq!(latest_trace(d.path()), None);
        fs::write(d.path().join("old.vcd"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(d.path().join("sim/new.fst"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(d.path().join("build/skipped.vcd"), "").unwrap();
        assert_eq!(latest_trace(d.path()), Some(d.path().join("sim/new.fst")));
    }

    #[test]
    fn maps_rename_whole_scopes() {
        let m = parse_maps(&["tb_old=tb".into(), "x.".into()]);
        assert!(m.is_err());
        let m = parse_maps(&["tb_old=tb".into()]).unwrap();
        assert_eq!(map_name("tb_old.dut.q", &m), "tb.dut.q");
        assert_eq!(map_name("tb_old", &m), "tb");
        assert_eq!(map_name("tb_older.q", &m), "tb_older.q");
    }

    #[test]
    fn apps_open_through_open() {
        let t = Path::new("/p/a.vcd");
        let (p, a) = viewer_command(Path::new("/Applications/Surfer.app"), t);
        assert_eq!(p, PathBuf::from("open"));
        assert_eq!(a, ["-a", "/Applications/Surfer.app", "/p/a.vcd"]);
        let (p, a) = viewer_command(Path::new("/usr/bin/gtkwave"), t);
        assert_eq!(
            (p, a),
            (
                PathBuf::from("/usr/bin/gtkwave"),
                vec!["/p/a.vcd".to_string()]
            )
        );
    }
}
