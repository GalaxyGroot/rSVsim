//! `rsvsim-vision`: rsvsim's waveform viewer window (P8b, plan 4d). Usually
//! started through `rsvsim vision [file]`, or by a double click (then File ▸
//! Open… opens a file). On Windows it is a window program, so no console opens with
//! it; see [`console`] for its text output.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod calculator;
mod export;
mod eyeview;
mod functions;
mod help;
mod icon;
#[cfg(test)]
#[allow(dead_code)] // files() is for examples/icons.rs
mod icon_files;
mod live;
mod liveview;
mod mcp;
mod meters;
mod model;
mod native_menu;
mod overview;
mod reduced;
mod settings;
mod spectrum;
mod sweepcalc;
mod tabs;
mod theme;
mod versus;
mod window;
mod xyview;

use std::{path::PathBuf, process::ExitCode};

use clap::Parser;
use rsvsim_wave::{Source, csv::unit_zs, plot::resolve_specs};

#[derive(Parser)]
#[command(
    name = "rsvsim-vision",
    version,
    about = "rsvsim's waveform viewer: browse, zoom, cursors, measure (VCD, FST, CSV, ngspice raw)"
)]
struct Args {
    /// The .vcd, .fst, .csv or ngspice .raw file (without it: File ▸
    /// Open… in the window). More files are listed in the window.
    #[arg(value_name = "FILE")]
    files: Vec<PathBuf>,
    /// Signals to show at start (any end of a name, `scope.*`, `:hex`/`:dec`/
    /// `:bin`/`:analog`/`:digital`), repeatable.
    #[arg(long = "add", value_name = "SIGNAL")]
    add: Vec<String>,
    /// A session file (default: <file>.vision.toml when it exists).
    #[arg(long)]
    session: Option<PathBuf>,
    /// Time unit of a CSV file whose time column names none.
    #[arg(long, default_value = "ns")]
    time_unit: String,
    /// Save a PNG of the window after it is drawn, then quit (for checks and
    /// documentation).
    #[arg(long, value_name = "PNG")]
    screenshot: Option<PathBuf>,
    /// Put cursor A (and B) at these times, e.g. `25ns,65ns`.
    #[arg(long, value_name = "A[,B]")]
    cursors: Option<String>,
    /// Window size, e.g. 1400x800.
    #[arg(long, default_value = "1400x820")]
    size: String,
    /// Load the file and session, print a summary as JSON and quit (no window).
    #[arg(long)]
    check: bool,
    /// Write the shown lanes as a plot and quit (no window); the extension
    /// picks the format: .pdf, .svg, .ps/.eps or .png.
    #[arg(long, value_name = "FILE")]
    export: Option<PathBuf>,
    /// A derived signal `NAME=EXPR` shown as a lane (e.g. `diff=a-b`,
    /// `low=q[3:0]`, `hot=temp > 80`), repeatable.
    #[arg(long = "expr", value_name = "NAME=EXPR")]
    exprs: Vec<String>,
    /// A second file to compare with (differences are marked).
    #[arg(long, value_name = "FILE")]
    compare: Option<PathBuf>,
    /// How far analog values may be off from that file: 1%, 10mV or
    /// 10mV,1uA (default 0.1%).
    #[arg(long, default_value = "", hide_default_value = true)]
    tol: String,
    /// How far edges may move, for example 50ps.
    #[arg(long, default_value = "", hide_default_value = true)]
    time_tol: String,
    /// A simulation log whose `[time] %Error ...` lines become markers.
    #[arg(long, value_name = "FILE")]
    log: Option<PathBuf>,
    /// Which analysis of an ngspice raw file: tran, dc, ac, noise, or part of
    /// its name (default: a transient one, else the first with data). DC/AC
    /// open in the sweep view; --add then takes `vdb(out)`, `vp(out)`,
    /// `v(out):phase`, ... and --cursors x values like `1k,1MEG`.
    #[arg(long)]
    analysis: Option<String>,
    /// Live debugging: run the debugger command given after `--` (normally
    /// `rsvsim debug --machine ...`, which `rsvsim debug --gui` starts).
    #[arg(long, conflicts_with = "files")]
    live: bool,
    /// A debugger command to run first with --live (`step 5`, `b q==3`,
    /// `continue`), repeatable; --check/--screenshot run after them.
    #[arg(long = "run", value_name = "CMD", requires = "live")]
    run: Vec<String>,
    /// The bottom tab to show at start with --live (console, breakpoints,
    /// source); for screenshots.
    #[arg(long, hide = true, requires = "live")]
    tab: Option<String>,
    /// Colours for this run: light, dark, classic or system (Settings…
    /// changes the saved default, `vision.theme` in .rsvsimrc).
    #[arg(long, value_name = "THEME")]
    theme: Option<String>,
    /// Open the Help window at start (for screenshots).
    #[arg(long, hide = true)]
    help_window: bool,
    /// Open the Settings window at start (for screenshots).
    #[arg(long, hide = true)]
    settings_window: bool,
    /// Open the Export window at start (for screenshots).
    #[arg(long, hide = true)]
    export_window: bool,
    /// Start with the analog signals merged (for screenshots).
    #[arg(long, hide = true)]
    merge: bool,
    /// Start with this many windows, the lanes dealt out (for screenshots).
    #[arg(long, hide = true, default_value_t = 1)]
    windows: usize,
    /// Which window --screenshot captures: main, help, about, debug,
    /// analysis, calculator, spectrum, eye, xy.
    #[arg(long, hide = true)]
    shot_window: Option<String>,
    /// Open the Calculator and calculate this formula, repeatable.
    #[arg(long, value_name = "FORMULA")]
    calc: Vec<String>,
    /// Open the Spectrum of this signal.
    #[arg(long, value_name = "SIGNAL")]
    spectrum: Option<String>,
    /// Open the eye diagram of this signal.
    #[arg(long, value_name = "SIGNAL")]
    eye: Option<String>,
    /// Draw signals over another one: X, then each Y.
    #[arg(long, value_names = ["X", "Y"], num_args = 2..)]
    xy: Vec<String>,
    /// Start with these panels in their own window: debug, analysis,
    /// calculator, spectrum, eye, xy.
    #[arg(long, hide = true, value_delimiter = ',')]
    pop: Vec<String>,
    /// Start the MCP server (File ▸ MCP Server) on this port of 127.0.0.1;
    /// without a number the system chooses one.
    #[arg(
        long,
        value_name = "PORT",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "0"
    )]
    mcp_serve: Option<u16>,
    /// The debugger command line (after `--`).
    #[arg(last = true)]
    command: Vec<String>,
}

fn run() -> Result<(), String> {
    let a = Args::parse();
    for p in rsvsim_wave::func::load() {
        eprintln!("note: {p}");
    }
    if let Some(t) = &a.theme
        && theme::Theme::parse(t).is_none()
    {
        return Err(format!("--theme {t}: use light, dark, classic or system"));
    }
    if a.live {
        return run_live(&a);
    }
    let (file, others) = match a.files.split_first() {
        Some((f, others)) => (f.clone(), others),
        // started from Finder, the Dock or Explorer (the .app, the .exe)
        None if !needs_file(&a) => return run_empty(&a),
        None => return Err("give a waveform file".into()),
    };
    let csv_unit = unit_zs(&a.time_unit).ok_or_else(|| {
        format!("--time-unit {}: use s, ms, us, ns, ps or fs", a.time_unit)
    })?;
    let (loaded, data) = tabs::load(&file, a.analysis.as_deref(), csv_unit)?;
    let source = match loaded {
        tabs::Loaded::Time(source) => source,
        // DC/AC analyses of raw files: the sweep view (xyview.rs)
        tabs::Loaded::Sweep(plot) => {
            let opts = xyview::Opts {
                file: &file,
                add: &a.add,
                calc: &a.calc,
                cursors: a.cursors.as_deref(),
                check: a.check,
                export: a.export.as_deref(),
                session: a.session.as_deref(),
                merge: a.merge,
                windows: a.windows,
            };
            let Some(mut app) = xyview::start(*plot, opts)? else {
                return Ok(());
            };
            app.settings = settings(&a)?;
            app.shot =
                app::Shot::new(a.screenshot.clone(), a.shot_window.clone());
            app.help_open = a.help_window;
            app.export.open = a.export_window;
            let view = tabs::View::Sweep(Box::new(app));
            let mut shell = tabs::Shell::new(view, Some(data), csv_unit);
            shell.list_files(others);
            return open_window(&a, shell);
        }
    };
    let mut m = model::Model::new(source);
    m.csv_unit = csv_unit;
    let mut messages = Vec::new();
    let session = a.session.clone().or_else(|| {
        let p = tabs::session_file(&data);
        p.is_file().then_some(p)
    });
    if let Some(p) = &session {
        let s = model::Model::load_session(p)?;
        let problems = m.apply(&s);
        messages.push(format!("session {}", p.display()));
        messages.extend(problems);
    }
    if !a.add.is_empty() {
        for (name, style) in resolve_specs(&m.names, &a.add)? {
            m.add_styled(
                std::slice::from_ref(&name),
                None,
                model::style_name(style),
            );
        }
    }
    for spec in &a.exprs {
        let (name, text) = rsvsim_wave::expr::parse_named(spec)?;
        m.add_expr(&name, &text)
            .map_err(|e| format!("--expr {spec}: {e}"))?;
    }
    if !a.tol.is_empty() || !a.time_tol.is_empty() {
        m.set_tolerance(&a.tol, &a.time_tol)?;
    }
    if let Some(p) = &a.compare {
        m.open_compare(p)
            .map_err(|e| format!("--compare {}: {e}", p.display()))?;
    }
    if let Some(p) = &a.log {
        m.load_log(p)?;
    }
    if let Some(c) = &a.cursors {
        let mut it = c.split(',').map(|t| {
            rsvsim_wave::parse_time(t.trim(), m.source.unit(csv_unit))
                .map_err(|e| format!("--cursors {c}: {e}"))
        });
        m.cursor_a = it.next().transpose()?;
        m.cursor_b = it.next().transpose()?;
    }
    // the window opens empty: the user picks the signals. A picture without
    // --add shows all of a small file (derived lanes from --expr go last)
    if a.export.is_some()
        && m.lanes.iter().all(|l| l.expr.is_some())
        && m.names.len() <= 12
    {
        let names = m.names.clone();
        m.add(&names, None);
        m.lanes.sort_by_key(|l| l.expr.is_some());
    }
    if a.windows > 1 {
        m.windows = a.windows.min(model::Model::MAX_WINDOWS);
        for (i, l) in m.lanes.iter_mut().enumerate() {
            l.window = i % m.windows;
        }
    }
    if a.cursors.is_some() {
        m.same_windows();
    }
    if a.merge {
        m.merge_all(true);
    }
    if a.check {
        let summary = serde_json::json!({
            "ok": true,
            "file": m.source.path(),
            "signals": m.names.len(),
            "end": rsvsim_wave::format_time(m.end),
            "lanes": m.lanes.iter().enumerate().map(|(i, l)| serde_json::json!({
                "name": l.name, "style": model::style_name(m.style(i)),
                "expr": l.expr,
            })).collect::<Vec<_>>(),
            "scopes": m.tree.scopes.keys().collect::<Vec<_>>(),
            "compare": m.compare.as_ref().map(|c| serde_json::json!({
                "file": c.path,
                "differences": m.difference_count(),
                "first_difference": c.diffs.values().flatten().map(|d| d.0).min()
                    .map(rsvsim_wave::format_time),
                "missing": c.missing,
            })),
            "markers": m.markers.iter().map(|k| serde_json::json!({
                "time": rsvsim_wave::format_time(k.time),
                "level": k.level.name(),
                "text": k.text,
            })).collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
        return Ok(());
    }
    if let Some(p) = &a.export {
        let svg = m.export_svg(1200)?;
        app::write_export(&svg, p, Default::default())?;
        println!("wrote {}", p.display());
        return Ok(());
    }
    size(&a)?;
    let start = app::Start {
        screenshot: a.screenshot.clone(),
        messages,
        help: a.help_window,
        shot_window: a.shot_window.clone(),
        pop: a.pop.clone(),
        settings: settings(&a)?,
    };
    let mut app = app::App::new(m, start);
    app.export.open = a.export_window;
    for f in &a.calc {
        app.calc.show = true;
        app.calc.text.clone_from(f);
        app.calc.run(&mut app.m, f);
    }
    if let Some(s) = &a.spectrum {
        app.spectrum.open(&app.m.full_name(s)?);
        if a.screenshot.is_some() {
            app.spectrum.run(&mut app.m);
        }
    }
    if let Some(s) = &a.eye {
        app.eye.open(&app.m.full_name(s)?);
        if a.screenshot.is_some() {
            app.eye.run(&mut app.m);
        }
    }
    if let [x, y @ ..] = a.xy.as_slice() {
        let y = y
            .iter()
            .map(|n| app.m.full_name(n))
            .collect::<Result<Vec<_>, _>>()?;
        app.versus.open(&app.m.full_name(x)?, &y);
    }
    let view = tabs::View::Time(Box::new(app));
    let mut shell = tabs::Shell::new(view, Some(data), csv_unit);
    shell.list_files(others);
    open_window(&a, shell)
}

/// Options that say something about the file.
fn needs_file(a: &Args) -> bool {
    a.check
        || a.export.is_some()
        || a.session.is_some()
        || a.compare.is_some()
        || a.log.is_some()
        || a.cursors.is_some()
        || a.analysis.is_some()
        || !a.add.is_empty()
        || !a.exprs.is_empty()
        || !a.calc.is_empty()
        || a.spectrum.is_some()
        || a.eye.is_some()
        || !a.xy.is_empty()
}

/// The window without a file: File ▸ Open… opens one.
fn run_empty(a: &Args) -> Result<(), String> {
    size(a)?;
    let mut m = model::Model::new(Source::Samples {
        about: None,
        path: PathBuf::new(),
        sigs: Vec::new(),
    });
    m.csv_unit = unit_zs(&a.time_unit).ok_or_else(|| {
        format!("--time-unit {}: use s, ms, us, ns, ps or fs", a.time_unit)
    })?;
    let start = app::Start {
        screenshot: a.screenshot.clone(),
        messages: Vec::new(),
        help: a.help_window,
        shot_window: a.shot_window.clone(),
        pop: a.pop.clone(),
        settings: settings(a)?,
    };
    let csv_unit = m.csv_unit;
    let view = tabs::View::Time(Box::new(app::App::new(m, start)));
    open_window(a, tabs::Shell::new(view, None, csv_unit))
}

/// `--live`: start the debugger, run `--run` commands, then show the window
/// (or print a summary with --check).
fn run_live(a: &Args) -> Result<(), String> {
    size(a)?;
    let mut live = live::Live::start(&a.command)?;
    live.poll();
    for c in &a.run {
        live.send(c);
    }
    live.settle();
    let st = &live.state;
    let source = Source::Samples {
        about: None,
        path: PathBuf::from(format!("{} (live)", st.top)),
        sigs: st.sigs(),
    };
    let mut m = model::Model::new(source);
    // the shallowest signals first (the testbench's own), up to 16 lanes
    let mut names = m.names.clone();
    names.sort_by_key(|n| n.matches('.').count());
    names.truncate(16);
    let order: Vec<String> = m
        .names
        .iter()
        .filter(|n| names.contains(n))
        .cloned()
        .collect();
    m.add(&order, None);
    for spec in &a.add {
        for (name, style) in
            resolve_specs(&m.names, std::slice::from_ref(spec))?
        {
            m.add_styled(
                std::slice::from_ref(&name),
                None,
                model::style_name(style),
            );
        }
    }
    for spec in &a.exprs {
        let (name, text) = rsvsim_wave::expr::parse_named(spec)?;
        m.add_expr(&name, &text)
            .map_err(|e| format!("--expr {spec}: {e}"))?;
    }
    let mut lv = liveview::LiveView::new(live);
    lv.popped = a.pop.iter().any(|p| p == "debug");
    lv.sync(&mut m);
    if let Some(t) = &a.tab {
        lv.set_tab(t)?;
    }
    m.view = liveview::follow_view(m.end);
    m.looks.shared = true;
    m.cursor_a = Some(lv.now());
    if a.check {
        let st = &lv.live.state;
        let now = st.now();
        let summary = serde_json::json!({
            "ok": true,
            "live": st.top,
            "time": rsvsim_wave::format_time(now),
            "slot": st.slot,
            "running": st.running,
            "status": st.status(),
            "signals": st.signals.len(),
            "sources": st.sources,
            "points": st.points.iter().map(|p| serde_json::json!({
                "id": p.id, "kind": p.kind, "text": p.text,
            })).collect::<Vec<_>>(),
            "lanes": m.lanes.iter().enumerate().map(|(i, l)| serde_json::json!({
                "name": l.name, "value": m.value_text(i, now),
                "changes": m.sigs.get(&l.name).map_or(0, |s| s.changes.len()),
            })).collect::<Vec<_>>(),
            "console": st.console.iter().map(|(k, t)| format!("{k:?}: {t}"))
                .collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
        return Ok(());
    }
    let start = app::Start {
        screenshot: a.screenshot.clone(),
        messages: Vec::new(),
        help: a.help_window,
        shot_window: a.shot_window.clone(),
        pop: a.pop.clone(),
        settings: settings(a)?,
    };
    let mut app = app::App::new(m, start);
    app.live = Some(lv);
    open_window(a, tabs::Shell::live(tabs::View::Time(Box::new(app))))
}

/// Window size from `--size`.
fn size(a: &Args) -> Result<(f32, f32), String> {
    a.size
        .split_once('x')
        .and_then(|(w, h)| {
            Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
        })
        .ok_or_else(|| format!("--size {}: write it like 1400x820", a.size))
}

/// Run the window; report the screenshot when one was asked for.
/// The saved Settings (`[vision]` in .rsvsimrc), with --theme for this run;
/// the icon colour is chosen before any window opens.
fn settings(a: &Args) -> Result<settings::Settings, String> {
    // --check/--export open no window: don't read .rsvsimrc for them
    let headless = a.check || a.export.is_some();
    let loaded = if headless {
        Ok(settings::Prefs::default())
    } else {
        settings::Prefs::load()
    };
    let (mut prefs, note) = match loaded {
        Ok(p) => (p, Ok(String::new())),
        Err(e) => (settings::Prefs::default(), Err(e)),
    };
    if let Some(t) = &a.theme {
        prefs.theme = theme::Theme::parse(t).ok_or_else(|| {
            format!("--theme {t}: use light, dark, classic or system")
        })?;
    }
    icon::choose(prefs.icon);
    let mut s = settings::Settings::new(prefs, note);
    s.open = a.settings_window;
    Ok(s)
}

/// The main window's viewport: title, size and icon.
pub fn viewport(title: &str, w: f32, h: f32) -> eframe::egui::ViewportBuilder {
    let b = eframe::egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size([w, h]);
    match icon::window_icon() {
        Some(i) => b.with_icon(i),
        None => b,
    }
}

fn open_window(a: &Args, mut shell: tabs::Shell) -> Result<(), String> {
    let title = shell.window_title();
    let title = title.as_str();
    let (w, h) = size(a)?;
    let options = eframe::NativeOptions {
        viewport: viewport(title, w, h),
        ..Default::default()
    };
    let result = std::sync::Arc::new(std::sync::Mutex::new(None));
    let r2 = result.clone();
    native_menu::no_window_tabs();
    let serve = a.mcp_serve;
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            theme::fonts(&cc.egui_ctx);
            shell.chrome().settings.frame(&cc.egui_ctx);
            if let Some(port) = serve {
                mcp::serve(&mut shell, &cc.egui_ctx, port);
            }
            Ok(Box::new(Wrapper { shell, result: r2 }))
        }),
    )
    .map_err(|e| format!("can't open the window: {e}"))?;
    if a.screenshot.is_some() {
        let r = result.lock().ok().and_then(|mut g| g.take());
        match r {
            Some(Ok(p)) => eprintln!("wrote {}", p.display()),
            Some(Err(e)) => return Err(e),
            None => {
                return Err("the window closed before the screenshot".into());
            }
        }
    }
    Ok(())
}

/// Passes the screenshot result out of the window.
struct Wrapper {
    shell: tabs::Shell,
    result: std::sync::Arc<std::sync::Mutex<Option<Result<PathBuf, String>>>>,
}

impl eframe::App for Wrapper {
    fn update(
        &mut self,
        ctx: &eframe::egui::Context,
        _frame: &mut eframe::Frame,
    ) {
        self.shell.frame(ctx);
        if let Some(r) = self.shell.chrome().shot.result.take()
            && let Ok(mut g) = self.result.lock()
        {
            *g = Some(r);
        }
    }
}

/// Windows gives a window program no console. When started from a terminal,
/// use that one, so `--help` and errors are seen. Returns whether messages can
/// be seen at all: not after a double click or a file dropped on the `.exe`.
#[cfg(windows)]
#[allow(unsafe_code)]
fn console() -> bool {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    const PARENT: u32 = u32::MAX;
    // redirected or piped output (`> file`, tests) already has a handle
    if !std::io::stderr().as_raw_handle().is_null() {
        return true;
    }
    // SAFETY: the declaration matches the Windows API; it takes a number and
    // reports failure in its result.
    unsafe { AttachConsole(PARENT) != 0 }
}

#[cfg(not(windows))]
fn console() -> bool {
    // no arguments: started from Finder, where nobody sees stderr
    std::env::args_os().len() > 1
}

fn main() -> ExitCode {
    let console = console();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            if !console {
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("rsvsim vision")
                    .set_description(&e)
                    .show();
            }
            ExitCode::FAILURE
        }
    }
}
