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
use rsvsim_wave::{
    compare::{self, Tolerance},
    data,
    spice_meas::{Kind, Netlist},
    vector::Sheet,
};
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

/// The viewer: rsvsim-vision, unless `tools.wave_viewer` names another.
pub fn find_viewer(config: &rsvsim_toolchain::rc::Config) -> Option<PathBuf> {
    let extra = toolchain::extra_dirs(config);
    match config.get_str("tools.wave_viewer") {
        Some(v) => Some(resolve(v, &extra)),
        None => find_vision(&os::search_dirs(&extra)),
    }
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
        return Err(format!("{VISION_MISSING}\ntrace: {shown}"));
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
            json!({ "bits": b.to_string(), "value": v.and_then(|v| v.as_u128()).map(|n| n.to_string()), "text": v.map(|v| v.show()) })
        }
        Some(other) => json!({ "text": other.show() }),
    }
}

fn shown(v: Option<&wavedata::Val>) -> String {
    v.map_or_else(|| "(no value yet)".into(), |v| v.show())
}

/// Like [`shown`], with a real number rounded to six digits; `name` tells
/// its unit.
fn shown_short(name: &str, v: Option<&wavedata::Val>) -> String {
    match v {
        Some(wavedata::Val::Real(r)) => si6(*r, plot::unit_of(name)),
        v => shown(v),
    }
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
        let values: Vec<(&Sig, Option<wavedata::Val>)> = sigs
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
                "values": values.iter().map(|(s, v)| json!({ "signal": s.name, "value": val_json(v.as_ref()) })).collect::<Vec<_>>(),
            }));
        } else {
            match found {
                Some(t) => {
                    println!("`{cond}` is first true at {}", format_time(t));
                    for (s, v) in &values {
                        println!("  {} = {}", s.name, shown(v.as_ref()));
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
                "time": format_time(t), "time_fs": fs(t), "value": val_json(v.as_ref()),
            }));
        } else {
            println!("{signal} = {} at {}", shown(v.as_ref()), format_time(t));
        }
        return Ok(ExitCode::SUCCESS);
    }

    // --changes (the default): the value at `from`, then each change.
    let mut rows: Vec<(Zs, wavedata::Val)> = Vec::new();
    if let Some(v) = sig.at(from) {
        rows.push((from, v));
    }
    rows.extend(sig.changes.iter().filter(|(t, _)| *t > from && *t <= to));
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
    pub tol: &'a str,
    pub time_tol: Option<&'a str>,
    pub window: &'a Window,
}

/// A signal that differs: the first time, both values there, and where an
/// analog one is furthest off.
struct Differs<'a> {
    name: &'a str,
    first: wavedata::Difference,
    worst: Option<(Zs, f64)>,
}

/// A time as text; one that was worked out has no round number of zs.
fn about(t: Zs) -> String {
    let text = format_time(t);
    if text.len() > 12 {
        si6(wavedata::measure::seconds(t), "s")
    } else {
        text
    }
}

fn si6(v: f64, unit: &str) -> String {
    wavedata::xy::si6(v, unit)
}

/// The value of a signal at `t`, between samples too.
fn value_at(s: &Sig, t: Zs) -> Option<wavedata::Val> {
    if s.linear {
        plot::value_at(s, t).map(wavedata::Val::Real)
    } else {
        s.at(t)
    }
}

/// A CSV file whose time column names no unit counts in ns.
const CSV_UNIT: Zs = 1_000_000_000_000;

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
    let open = |p: &Path| wavedata::Source::open(p, CSV_UNIT);
    let (mut ta, mut tb) = (open(&pa)?, open(&pb)?);
    // Windows are read in A's units; both traces are compared in zs.
    let unit = ta.unit(CSV_UNIT);
    let time = o.time_tol.map(|t| parse_time(t, unit)).transpose()?;
    let tol = Tolerance::parse(o.tol, time.unwrap_or(0))
        .map_err(|e| format!("--tol: {e}"))?;
    let exact = o.tol.trim().is_empty() && tol.time == 0;
    let ends = (ta.end(), tb.end());
    let (from, to) = window(o.window, unit, ends.0.max(ends.1))?;

    let kept = |n: &str| !o.ignore.iter().any(|i| n.contains(i.as_str()));
    let (names_a, names_b) = (ta.names(), tb.names());
    let b_names: std::collections::HashSet<String> =
        names_b.iter().filter(|n| kept(n)).cloned().collect();
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut only_a: Vec<String> = Vec::new();
    for n in names_a.iter().filter(|n| kept(n)) {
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
            names_a.first().map_or("-", String::as_str),
            names_b.first().map_or("-", String::as_str)
        ));
    }

    let sa = ta.load(&pairs.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>());
    let sb: HashMap<String, Sig> = tb
        .load(&pairs.iter().map(|(_, b)| b.clone()).collect::<Vec<_>>())
        .into_iter()
        .map(|s| (s.name.clone(), s))
        .collect();
    let mut diffs: Vec<Differs> = Vec::new();
    let mut analog = false;
    for (a, (_, bname)) in sa.iter().zip(&pairs) {
        let Some(b) = sb.get(bname) else { continue };
        if !a.linear && !b.linear && exact {
            // bit for bit, widths too
            if let Some(first) = wavedata::first_difference(a, b, from, to) {
                diffs.push(Differs {
                    name: &a.name,
                    first,
                    worst: None,
                });
            }
            continue;
        }
        let real = a.linear || b.linear;
        analog |= real;
        // continuous signals end with the shorter file
        let to = if real { to.min(ends.0.min(ends.1)) } else { to };
        if to < from {
            continue;
        }
        let ranges = compare::differences(a, b, (from, to), &tol);
        if let Some((t, _)) = ranges.first() {
            diffs.push(Differs {
                name: &a.name,
                first: (*t, value_at(a, *t), value_at(b, *t)),
                worst: compare::largest(a, b, &ranges).filter(|_| real),
            });
        }
    }
    diffs.sort_by(|x, y| x.first.0.cmp(&y.first.0).then(x.name.cmp(y.name)));
    let first = diffs.first().map(|d| d.first.0);
    let (at_first, later): (Vec<&Differs>, Vec<&Differs>) =
        diffs.iter().partition(|d| Some(d.first.0) == first);
    // what was not looked at must not read as "same"
    let short = ends.0.min(ends.1);
    let cut = analog
        && to > short + tol.time
        && (to - short) as f64 > 1e-6 * to as f64;
    let limit = if o.tol.trim().is_empty() {
        compare::DEFAULT_TOL
    } else {
        o.tol.trim()
    };

    let viewer = if o.open && first.is_some() {
        let config = load_config()?;
        let v =
            find_viewer(&config).ok_or_else(|| VISION_MISSING.to_string())?;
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
        let row = |d: &&Differs| {
            let (t, va, vb) = &d.first;
            let mut v = json!({
                "signal": d.name, "time": about(*t), "time_fs": fs(*t),
                "a": val_json(va.as_ref()), "b": val_json(vb.as_ref()),
            });
            if let Some((t, by)) = d.worst {
                v["largest"] = json!({ "difference": by, "time": about(t), "time_fs": fs(t) });
            }
            v
        };
        print_json(&json!({
            "ok": true,
            "a": pa, "b": pb,
            "same": first.is_none(),
            "first_time": first.map(about),
            "first_time_fs": first.map(fs),
            "compared": pairs.len(),
            "differing": diffs.len(),
            "at_first": at_first.iter().map(row).collect::<Vec<_>>(),
            "later": later.iter().take(o.show).map(row).collect::<Vec<_>>(),
            "tolerance": analog.then_some(limit),
            "compared_to": cut.then(|| about(short)),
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
                "same: {} signal{} agree{} between {} and {}{}",
                pairs.len(),
                if pairs.len() == 1 { "" } else { "s" },
                if pairs.len() == 1 { "s" } else { "" },
                about(from),
                about(if cut { short } else { to }),
                if analog {
                    format!(" (analog values within {limit})")
                } else {
                    String::new()
                }
            ),
            Some(t) => {
                println!(
                    "first difference at {} ({} of {} signals differ somewhere)",
                    about(t),
                    diffs.len(),
                    pairs.len()
                );
                let w = at_first
                    .iter()
                    .take(o.show)
                    .map(|d| d.name.len())
                    .max()
                    .unwrap_or(0);
                println!("  {:w$}  {na}  |  {nb}", "");
                let worst = |d: &Differs| {
                    d.worst.map_or_else(String::new, |(t, by)| {
                        let unit = plot::unit_of(d.name);
                        format!(
                            "   (at most {} off, at {})",
                            si6(by.abs(), unit),
                            about(t)
                        )
                    })
                };
                for d in at_first.iter().take(o.show) {
                    println!(
                        "  {:w$}  {}  |  {}{}",
                        d.name,
                        shown_short(d.name, d.first.1.as_ref()),
                        shown_short(d.name, d.first.2.as_ref()),
                        worst(d)
                    );
                }
                if at_first.len() > o.show {
                    println!(
                        "  ... and {} more at this time",
                        at_first.len() - o.show
                    );
                }
                if !later.is_empty() && o.show > 0 {
                    println!("later first differences:");
                    for d in later.iter().take(o.show) {
                        println!(
                            "  {:>12}  {}: {}  |  {}{}",
                            about(d.first.0),
                            d.name,
                            shown_short(d.name, d.first.1.as_ref()),
                            shown_short(d.name, d.first.2.as_ref()),
                            worst(d)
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
        if cut {
            println!(
                "{} ends at {}: the analog signals after that were not compared",
                if ends.0 < ends.1 { &na } else { &nb },
                about(short)
            );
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
            eprintln!("opened {nb} in {}; go to {}", v.display(), about(t));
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
    /// The signal on the x axis instead of time.
    pub versus: Option<&'a str>,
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
    pub tol: &'a str,
    pub time_tol: &'a str,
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
    for (option, value) in [("--tol", o.tol), ("--time-tol", o.time_tol)] {
        if !value.is_empty() {
            cmd.arg(option).arg(value);
        }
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
    let mut p = xy::XyPlot::from_raw(raw);
    if let Some(x) = o.versus {
        p = p.versus(x)?;
    }
    draw_xy(g, o, cwd, path, &p)
}

/// Signals over another signal, while time runs.
fn plot_versus(
    g: Global,
    o: &PlotOpts,
    cwd: &Path,
    path: &Path,
    source: &mut wavedata::Source,
    (x, csv_unit): (&str, Zs),
) -> CmdResult {
    let (ys, _) = pick_signals(source, path, o.signals, o.exprs)?;
    let xs = pick_signals(source, path, &[x.to_string()], o.exprs)?.0;
    let [x] = xs.as_slice() else {
        return Err("--vs needs one signal".into());
    };
    let unit = source.unit(csv_unit);
    let range = window(o.window, unit, source.end())?;
    let file = path
        .file_name()
        .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
    let p = wavedata::convert::versus_plot(file, x, &ys, range)?;
    // the range was one of time
    let all = Window::default();
    let names: Vec<String> = p.names().to_vec();
    let o = PlotOpts {
        signals: &names,
        window: &all,
        ..*o
    };
    draw_xy(g, &o, cwd, path, &p)
}

fn draw_xy(
    g: Global,
    o: &PlotOpts,
    cwd: &Path,
    path: &Path,
    p: &wavedata::xy::XyPlot,
) -> CmdResult {
    use wavedata::xy;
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
        || xy::svg(p, &series, &opts),
        || xy::html(p, &series, &opts),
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

/// The DC or AC analysis of a raw file, if that is what is wanted; none for
/// a transient analysis and for other files.
fn sweep_of(
    path: &Path,
    analysis: Option<&str>,
) -> Result<Option<wavedata::raw::RawPlot>, String> {
    let is_raw = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("raw"));
    if !is_raw {
        return Ok(None);
    }
    let bytes = fs::read(path)
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let plots = wavedata::raw::parse(&bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if analysis.is_none() && plots.iter().any(|p| p.is_transient()) {
        return Ok(None);
    }
    let p = wavedata::xy::pick(&plots, analysis)?;
    Ok((!p.is_transient()).then(|| p.clone()))
}

/// The signals asked for with their styles, `--expr` ones too.
type Picked = (Vec<Sig>, Vec<(String, plot::Style)>);

fn pick_signals(
    source: &mut wavedata::Source,
    path: &Path,
    signals: &[String],
    exprs: &[String],
) -> Result<Picked, String> {
    let mut names = source.names();
    // derived signals: computed here, then plotted by name like the others
    let mut derived: Vec<Sig> = Vec::new();
    for spec in exprs {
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
        plot::resolve_specs(&names, signals).map_err(|e| match source {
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
    Ok((sigs, specs))
}

/// What `wave spectrum` and `wave eye` read.
pub struct Wanted<'a> {
    pub signals: &'a [String],
    pub file: Option<&'a str>,
    pub clock: Option<&'a str>,
    pub output: Option<&'a Path>,
    pub exprs: &'a [String],
    pub time_unit: &'a str,
    pub range: &'a Window,
}

pub struct Loaded {
    pub cwd: PathBuf,
    pub path: PathBuf,
    pub sigs: Vec<Sig>,
    pub clock: Option<Sig>,
    pub range: (Zs, Zs),
}

pub fn load(o: &Wanted) -> Result<Loaded, String> {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let path = trace_path(&cwd, o.file)?;
    let csv_unit = wavedata::csv::unit_zs(o.time_unit).ok_or_else(|| {
        format!("--time-unit {}: use s, ms, us, ns, ps or fs", o.time_unit)
    })?;
    if let Some(p) = o.output
        && let Ok(out) = fs::canonicalize(cwd.join(p))
        && fs::canonicalize(&path).is_ok_and(|p| p == out)
    {
        return Err("the output is the file it reads".into());
    }
    let mut source = wavedata::Source::open(&path, csv_unit)?;
    let (sigs, _) = pick_signals(&mut source, &path, o.signals, o.exprs)?;
    let clock = match o.clock {
        Some(c) => {
            let name = [c.to_string()];
            pick_signals(&mut source, &path, &name, o.exprs)?.0.pop()
        }
        None => None,
    };
    let range = window(o.range, source.unit(csv_unit), source.end())?;
    Ok(Loaded {
        cwd,
        path,
        sigs,
        clock,
        range,
    })
}

/// Write an output file, and the folders it is in.
pub fn write_bytes(
    cwd: &Path,
    output: &Path,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let out = cwd.join(output);
    if let Some(d) = out.parent() {
        fs::create_dir_all(d)
            .map_err(|e| format!("can't create {}: {e}", d.display()))?;
    }
    fs::write(&out, bytes)
        .map_err(|e| format!("can't write {}: {e}", out.display()))?;
    Ok(out)
}

pub fn plot(g: Global, o: PlotOpts) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let path = trace_path(&cwd, o.file)?;
    let csv_unit = wavedata::csv::unit_zs(o.time_unit).ok_or_else(|| {
        format!("--time-unit {}: use s, ms, us, ns, ps or fs", o.time_unit)
    })?;
    {
        let chosen = sweep_of(&path, o.analysis)?;
        if let Some(p) = chosen {
            if !o.exprs.is_empty() {
                return Err(
                    "--expr works on time-domain data (traces, CSV, transient analyses); \
                     for AC use views like vdb(out) or v(out):phase"
                        .into(),
                );
            }
            return plot_xy(g, &o, &cwd, &path, &p);
        }
    }
    let mut source = wavedata::Source::open(&path, csv_unit)?;
    if let Some(x) = o.versus {
        return plot_versus(g, &o, &cwd, &path, &mut source, (x, csv_unit));
    }
    let (sigs, specs) = pick_signals(&mut source, &path, o.signals, o.exprs)?;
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

pub struct ExportOpts<'a> {
    pub signals: &'a [String],
    pub file: Option<&'a str>,
    pub output: Option<&'a Path>,
    pub analysis: Option<&'a str>,
    pub exprs: &'a [String],
    pub time_unit: &'a str,
    pub step: Option<&'a str>,
    pub levels: [Option<&'a str>; 2],
    pub edge: Option<&'a str>,
    pub window: &'a Window,
}

/// The first line of the netlists that `wave export` writes.
const OURS: &str = "* Sources from rsvsim";

/// `rsvsim wave export`: signals as a table or as ngspice sources.
pub fn export(g: Global, o: ExportOpts) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let path = trace_path(&cwd, o.file)?;
    let out = o.output.map(|p| cwd.join(p));
    let format = match &out {
        None => data::Format::Csv,
        Some(p) => p
            .extension()
            .and_then(|e| data::Format::of(&e.to_string_lossy()))
            .ok_or_else(|| {
                format!(
                    "{}: the output must end in .csv (a table) or .pwl, .cir, .inc, .sp \
                     (ngspice sources); pictures: `rsvsim plot`",
                    p.display()
                )
            })?,
    };
    if let Some(p) = &out
        && p.exists()
    {
        let same = |a: &Path| fs::canonicalize(a).ok();
        if same(p) == same(&path) {
            return Err("the output is the file it reads".into());
        }
        // a netlist somebody wrote is not replaced
        if format == data::Format::Pwl
            && !fs::read_to_string(p).is_ok_and(|t| t.starts_with(OURS))
        {
            return Err(format!(
                "{} exists and was not written by rsvsim; choose another name",
                p.display()
            ));
        }
    }
    let csv_unit = wavedata::csv::unit_zs(o.time_unit).ok_or_else(|| {
        format!("--time-unit {}: use s, ms, us, ns, ps or fs", o.time_unit)
    })?;
    let (text, names, notes) = match sweep_of(&path, o.analysis)? {
        Some(raw) => export_sweep(&o, format, &raw)?,
        None => {
            let mut source = wavedata::Source::open(&path, csv_unit)?;
            let every = source.names();
            let wanted = if o.signals.is_empty() && o.exprs.is_empty() {
                &every
            } else if o.signals.is_empty() {
                return Err("name the signals to write, --expr ones too".into());
            } else {
                o.signals
            };
            let (sigs, _) = pick_signals(&mut source, &path, wanted, o.exprs)?;
            let unit = source.unit(csv_unit);
            let range = window(o.window, unit, source.end())?;
            let time =
                |t: Option<&str>| t.map(|t| parse_time(t, unit)).transpose();
            let names: Vec<String> =
                sigs.iter().map(|s| s.name.clone()).collect();
            let (text, notes) = match format {
                data::Format::Csv => {
                    (data::csv(&sigs, range, time(o.step)?)?, Vec::new())
                }
                data::Format::Pwl => {
                    let mut l = data::Levels::default();
                    let [low, high] = o.levels;
                    if let Some(v) = low {
                        l.low = wavedata::xy::parse_si(v)?;
                    }
                    if let Some(v) = high {
                        l.high = wavedata::xy::parse_si(v)?;
                    }
                    if let Some(e) = time(o.edge)? {
                        l.edge = e.max(1);
                    }
                    data::pwl(&sigs, range, l)?
                }
            };
            (text, names, notes)
        }
    };
    let Some(out) = out else {
        // a closed pipe (`| head`) is no error
        use std::io::Write;
        let _ = std::io::stdout().write_all(text.as_bytes());
        return Ok(ExitCode::SUCCESS);
    };
    if let Some(d) = out.parent() {
        fs::create_dir_all(d)
            .map_err(|e| format!("can't create {}: {e}", d.display()))?;
    }
    fs::write(&out, &text)
        .map_err(|e| format!("can't write {}: {e}", out.display()))?;
    if g.json {
        print_json(&json!({
            "ok": true, "output": out, "source": path, "signals": names,
            "notes": notes,
        }));
    } else {
        eprintln!(
            "wrote {}: {} signal{}",
            crate::render::display_path(&out, &cwd),
            names.len(),
            if names.len() == 1 { "" } else { "s" }
        );
        for n in &notes {
            eprintln!("note: {n}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

type Exported = (String, Vec<String>, Vec<String>);

/// The table of a DC or AC analysis.
fn export_sweep(
    o: &ExportOpts,
    format: data::Format,
    raw: &wavedata::raw::RawPlot,
) -> Result<Exported, String> {
    use wavedata::xy;
    if format == data::Format::Pwl {
        return Err(
            "a source needs a signal over time; write DC and AC as .csv".into(),
        );
    }
    if !o.exprs.is_empty() || o.step.is_some() {
        return Err(
            "--expr and --step are for signals over time; here a formula can be a signal: \
             \"v(out)/v(in)\""
                .into(),
        );
    }
    let p = xy::XyPlot::from_raw(raw);
    let every: Vec<String> = p
        .names()
        .iter()
        .flat_map(|n| {
            if p.complex {
                vec![n.clone(), format!("{n}:phase")]
            } else {
                vec![n.clone()]
            }
        })
        .collect();
    let wanted = if o.signals.is_empty() {
        &every
    } else {
        o.signals
    };
    let series = wanted
        .iter()
        .map(|s| p.series(s))
        .collect::<Result<Vec<_>, _>>()?;
    let (lo, hi) = p.x_range();
    let end =
        |t: &Option<String>, or: f64| t.as_deref().map_or(Ok(or), xy::parse_si);
    let range = (end(&o.window.from, lo)?, end(&o.window.to, hi)?);
    let text = data::sweep_csv(&p, &series, Some(range))?;
    let names = series.into_iter().map(|s| s.name).collect();
    Ok((text, names, Vec::new()))
}

/// The points of a signal over time; a step has both its values.
fn points(s: &Sig) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (t, v) in &s.changes {
        let Some(y) = v.as_f64() else { continue };
        let t = wavedata::measure::seconds(t);
        if let Some(last) = out.last().filter(|_| !s.linear) {
            out.push((t, last.1));
        }
        out.push((t, y));
    }
    out
}

/// The result of one `.meas` line on one curve.
pub struct MeasRow {
    pub name: String,
    pub analysis: &'static str,
    pub line: usize,
    pub curve: Option<String>,
    pub result: Result<wavedata::spice_meas::Found, String>,
}

/// The analysis of a raw file that a `.meas` line reads.
pub fn raw_plot(
    plots: &[wavedata::raw::RawPlot],
    kind: Kind,
) -> Option<wavedata::xy::XyPlot> {
    plots
        .iter()
        .find(|p| match kind {
            Kind::Tran => p.is_transient(),
            Kind::Ac => p.complex,
            Kind::Dc => p.name.to_lowercase().starts_with("dc"),
        })
        .map(wavedata::xy::XyPlot::from_raw)
}

type Points = Result<Vec<(f64, f64)>, String>;

/// Run the `.meas` lines of a netlist; `other` gives signals that are not
/// in a raw file.
pub fn meas_rows(
    net: &Netlist,
    plot: &dyn Fn(Kind) -> Option<wavedata::xy::XyPlot>,
    other: &dyn Fn(Kind, &str) -> Points,
) -> Vec<MeasRow> {
    let mut out = Vec::new();
    for kind in [Kind::Tran, Kind::Ac, Kind::Dc] {
        if !net.has(kind) {
            continue;
        }
        let xy = plot(kind);
        let labels = xy
            .as_ref()
            .map_or_else(|| vec![None], |p| p.curve_labels().to_vec());
        for (k, label) in labels.iter().enumerate() {
            let get = |name: &str| match &xy {
                Some(p) => p.meas_points(name, k),
                None => other(kind, name),
            };
            for (s, result) in net.run(kind, &get) {
                out.push(MeasRow {
                    name: s.name.clone(),
                    analysis: kind.name(),
                    line: s.line,
                    curve: label.clone(),
                    result,
                });
            }
        }
    }
    out
}

pub fn meas_json(rows: &[MeasRow]) -> Vec<serde_json::Value> {
    let row = |m: &MeasRow| {
        let mut v = json!({
            "name": m.name, "analysis": m.analysis, "line": m.line,
            "curve": m.curve,
        });
        match &m.result {
            Ok(f) => {
                v["value"] = json!(f.value);
                v["at"] = json!(f.at);
            }
            Err(e) => v["error"] = json!(e),
        }
        v
    };
    rows.iter().map(row).collect()
}

/// A line for each measurement of `circuit`.
pub fn print_meas(rows: &[MeasRow], circuit: &str) {
    for m in rows {
        let curve = m
            .curve
            .as_ref()
            .map_or_else(String::new, |l| format!("   ({l})"));
        match &m.result {
            Ok(f) => {
                let at =
                    f.at.map_or_else(String::new, |x| format!("   at {x:.6e}"));
                println!("{:<20}= {:.6e}{at}{curve}", m.name, f.value);
            }
            Err(e) => println!(
                "{:<20}  failed: {e} ({circuit}:{}){curve}",
                m.name, m.line
            ),
        }
    }
}

/// `rsvsim wave meas`: the `.meas` lines of a netlist on a finished run.
pub fn meas(g: Global, circuit: &str, results: &str) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let bytes = fs::read(cwd.join(circuit))
        .map_err(|e| format!("can't read {circuit}: {e}"))?;
    let net = Netlist::parse(&String::from_utf8_lossy(&bytes))
        .map_err(|e| format!("{circuit}: {e}"))?;
    if net.statements.is_empty() {
        return Err(format!("{circuit} has no .meas lines"));
    }
    let path = trace_path(&cwd, Some(results))?;
    let is_raw = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("raw"));
    let mut plots = Vec::new();
    let mut sigs: Vec<Sig> = Vec::new();
    if is_raw {
        let bytes = fs::read(&path)
            .map_err(|e| format!("can't read {results}: {e}"))?;
        plots = wavedata::raw::parse(&bytes)
            .map_err(|e| format!("{results}: {e}"))?;
    } else {
        let mut source = wavedata::Source::open(&path, CSV_UNIT)?;
        let names = source.names();
        sigs = source.load(&names);
    }
    let other = |kind: Kind, name: &str| {
        if is_raw || kind != Kind::Tran {
            return Err(format!("{results} has no {} analysis", kind.name()));
        }
        let full =
            wavedata::resolve_name(sigs.iter().map(|s| s.name.as_str()), name)?;
        sigs.iter()
            .find(|s| s.name == full)
            .map(points)
            .ok_or_else(|| format!("no signal {name}"))
    };
    let found = meas_rows(&net, &|k| raw_plot(&plots, k), &other);
    let failed = found.iter().filter(|r| r.result.is_err()).count();
    if !g.json {
        print_meas(&found, circuit);
    }
    if g.json {
        print_json(&json!({
            "ok": failed == 0, "circuit": circuit, "file": path,
            "failed": failed, "results": meas_json(&found),
        }));
    }
    Ok(if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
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
        let (p, a) = viewer_command(Path::new("/Applications/Viewer.app"), t);
        assert_eq!(p, PathBuf::from("open"));
        assert_eq!(a, ["-a", "/Applications/Viewer.app", "/p/a.vcd"]);
        let (p, a) = viewer_command(Path::new("/usr/bin/viewer"), t);
        assert_eq!(
            (p, a),
            (
                PathBuf::from("/usr/bin/viewer"),
                vec!["/p/a.vcd".to_string()]
            )
        );
    }
}
