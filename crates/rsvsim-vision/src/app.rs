//! The rsvsim-vision window (egui): toolbar, signal tree, waveform area with
//! a time ruler, lanes and two cursors, and a status bar with Δt; the
//! Analysis panel (P8c): search, glitches, compare with a
//! second file, log markers.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, PointerButton, Pos2,
    Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use rsvsim_wave::{
    Sig, Val, Zs,
    analysis::Level,
    format_time, parse_time,
    plot::{self, Style, axis_unit, radix_text, segments, tick_step},
};

use crate::calculator::Calculator;
use crate::eyeview::EyePanel;
use crate::meters::{self, Hit, Tool};
use crate::model::{
    Model, PALETTE_LEN, Plots, Scope, Units, contains_ci, session_path,
    tick_text, y_axis,
};
use crate::spectrum::SpectrumPanel;
use crate::tabs::{Ask, Chrome, Nav, Page};
use crate::theme::p;
use crate::versus::VersusPanel;

fn level_color(l: Level) -> Color32 {
    match l {
        Level::Info => p().info,
        Level::Warning => p().warning,
        Level::Error => p().error,
        Level::Fatal => p().fatal,
    }
}

const RULER_H: f32 = 26.0;
/// The time axis below analog panels: numbers and `time (us)`.
const TIME_AXIS_H: f32 = 38.0;
const ROW_H: f32 = 26.0;
/// Analog panels share the height the other rows leave, but are at least
/// this high (then the window scrolls).
const ANALOG_H: f32 = 90.0;
/// The values left of an analog panel.
const AXIS_W: f32 = 58.0;
/// A name in a panel with several signals.
const NAME_H: f32 = 18.0;
const GROUP_H: f32 = 20.0;

/// Things the command line asks for.
pub struct Start {
    pub screenshot: Option<PathBuf>,
    pub messages: Vec<String>,
    /// Open the Help window at start.
    pub help: bool,
    /// Which window `screenshot` captures: main (default), help, about,
    /// debug or analysis.
    pub shot_window: Option<String>,
    /// Panels to start in their own window: debug, analysis.
    pub pop: Vec<String>,
    /// Theme and icon colour (Settings).
    pub settings: crate::settings::Settings,
}

impl Start {
    /// For a tab opened later: its window has the settings.
    pub fn plain(message: String) -> Start {
        Start {
            screenshot: None,
            messages: vec![message],
            help: false,
            shot_window: None,
            pop: Vec::new(),
            settings: crate::settings::Settings::new(
                Default::default(),
                Ok(String::new()),
            ),
        }
    }
}

/// A screenshot in progress: taken after 60 frames of window `target`.
pub struct Shot {
    path: Option<PathBuf>,
    /// Close the window afterwards (`--screenshot`), not after File ▸ Save
    /// screenshot.
    quit: bool,
    target: String,
    frames: u64,
    requested: bool,
    pub result: Option<Result<PathBuf, String>>,
}

impl Shot {
    /// No screenshot.
    fn none() -> Shot {
        Shot::new(None, None)
    }

    /// `--screenshot`, of the window `target` (default: main).
    pub fn new(path: Option<PathBuf>, target: Option<String>) -> Shot {
        Shot {
            quit: path.is_some(),
            path,
            target: target.unwrap_or_else(|| "main".into()),
            frames: 0,
            requested: false,
            result: None,
        }
    }

    /// File ▸ Save screenshot…: of the main window, on the next frames.
    pub fn save(&mut self, path: PathBuf) {
        *self = Shot {
            quit: false,
            frames: 58,
            ..Shot::new(Some(path), None)
        };
    }

    /// One frame of window `here`; returns a status message when a File ▸
    /// Save screenshot finished.
    pub fn step(&mut self, ctx: &egui::Context, here: &str) -> Option<String> {
        let path = self.path.clone()?;
        if here != self.target {
            return None;
        }
        self.frames += 1;
        ctx.request_repaint();
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        // after a second of frames, so a layout that drifts would show
        if self.frames == 60 && !self.requested {
            self.requested = true;
            if ctx.viewport_id() == egui::ViewportId::ROOT {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::UserData::default(),
                ));
            } else {
                // eframe (glow) ignores Screenshot in a separate window
                // drawn in the main window's pass: grab its screen area
                let rect = ctx.input(|i| i.viewport().inner_rect);
                let r = grab_screen(rect, &path).map(|_| path.clone());
                return self.finish(ctx, r);
            }
        }
        let image = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = image {
            let r = save_png(&img, &path).map(|_| path.clone());
            return self.finish(ctx, r);
        }
        if self.frames > 600 {
            self.result = Some(Err(format!(
                "no screenshot of the {here} window arrived"
            )));
            ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::Close,
            );
        }
        None
    }

    fn finish(
        &mut self,
        ctx: &egui::Context,
        r: Result<PathBuf, String>,
    ) -> Option<String> {
        if self.quit {
            self.result = Some(r);
            ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::Close,
            );
            return None;
        }
        // File ▸ Save screenshot: keep working
        self.path = None;
        self.requested = false;
        self.frames = 0;
        Some(match r {
            Ok(p) => format!("saved {}", p.display()),
            Err(e) => e,
        })
    }
}

pub struct App {
    pub m: Model,
    filter: String,
    collapsed: HashSet<(usize, String)>,
    /// Of each window.
    scroll: [f32; Model::MAX_WINDOWS],
    status: String,
    /// Screenshots (`--screenshot`, File ▸ Save screenshot).
    pub shot: Shot,
    ui: AnalysisUi,
    pub calc: Calculator,
    pub spectrum: SpectrumPanel,
    pub eye: EyePanel,
    pub versus: VersusPanel,
    /// Live debugging (P8d, `rsvsim debug --gui`).
    pub live: Option<crate::liveview::LiveView>,
    help_open: bool,
    about_open: bool,
    /// The signal selected in the tree.
    tree_sel: Option<String>,
    /// The Analysis panel is in a window of its own.
    analysis_popped: bool,
    /// The macOS menu bar (the egui menu bar elsewhere).
    native: crate::native_menu::Native,
    /// Theme and icon colour, and the Settings window.
    pub settings: crate::settings::Settings,
    /// The Export window.
    pub export: crate::export::Export,
    /// Views for View ▸ Zoom back.
    /// Where a drag-to-zoom started (time), while the button is down.
    drag_zoom: Option<f64>,
    /// Where the waves were right-clicked: time and the lane there.
    menu_at: Option<(Zs, Option<usize>)>,
    /// The measurement or horizontal cursor there, and the analog signal
    /// with its value at that height.
    menu_hit: Option<Hit>,
    menu_value: Option<(String, f64)>,
    /// Measuring with the mouse.
    pub tool: Tool,
    /// A signal being dragged from the tree or a lane's name.
    drag: Option<Dragged>,
    /// The widest value each signal showed in the name column (characters):
    /// the column does not jump while a cursor moves.
    value_chars: HashMap<String, usize>,
    overview: crate::overview::Overview,
    /// For the window around it: open a file, close the tab.
    asks: Vec<Ask>,
    /// Where File ▸ Save session writes.
    pub session: PathBuf,
}

struct Dragged {
    name: String,
    /// Its lane; none when it comes from the tree.
    lane: Option<usize>,
    /// It can share a panel.
    analog: bool,
}

/// Where a dragged signal would go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drop {
    /// Into the panel of this lane.
    Merge(usize),
    /// Before or after (true) the row of this lane, or at the end of a
    /// window; one more than there are is a new window.
    Place(Option<(usize, bool)>, usize),
}

/// A drawn row, for clicks and drops.
pub(crate) struct Drawn {
    pub rect: Rect,
    pub lanes: Vec<usize>,
    /// The scale of each lane, for an analog panel.
    pub scales: Vec<Scale>,
    /// The compared file's row.
    pub b: bool,
    window: usize,
}

/// How a curve's values map to the screen.
#[derive(Clone, Copy)]
pub(crate) struct Scale {
    lo: f64,
    hi: f64,
    top: f32,
    bot: f32,
}

impl Scale {
    pub fn y(&self, v: f64) -> f32 {
        self.bot
            - ((v - self.lo) / (self.hi - self.lo)) as f32
                * (self.bot - self.top)
    }

    /// The value at height `y`.
    pub fn value(&self, y: f32) -> f64 {
        self.lo
            + f64::from((self.bot - y) / (self.bot - self.top))
                * (self.hi - self.lo)
    }
}

/// A curve of an analog panel.
struct Curve<'a> {
    sig: &'a Sig,
    unit: &'a str,
    color: Color32,
    width: f32,
}

/// What the Analysis panel's fields hold.
struct AnalysisUi {
    show: bool,
    search: String,
    search_msg: Result<String, String>,
    glitch_width: String,
    glitch_msg: Result<String, String>,
    compare_path: String,
    compare_msg: Result<String, String>,
    /// How far values and edges may be off.
    tol: String,
    time_tol: String,
    show_b: bool,
    log_path: String,
    log_msg: Result<String, String>,
    log_level: Level,
}

/// A time to read: exact, but rounded when it is only whole in zs (a sample
/// time of an analog simulation).
fn time_text(t: Zs) -> String {
    let s = format_time(t);
    if !s.ends_with(" zs") || t < 1_000_000 {
        return s;
    }
    rsvsim_wave::xy::si6(t as f64 * 1e-21, "s")
}

fn color(i: usize) -> Color32 {
    p().lanes[i % PALETTE_LEN]
}

/// The colour of an analog lane: the Classic theme draws every digital lane
/// green, but curves in one panel must differ.
pub(crate) fn curve_color(i: usize) -> Color32 {
    let p = p();
    if p.lanes[0] == p.lanes[1] {
        p.curves[i % p.curves.len()]
    } else {
        color(i)
    }
}

/// `text`, its start cut off when it is longer than `n` characters.
fn clip_start(text: &str, n: usize) -> String {
    let len = text.chars().count();
    if len <= n {
        return text.to_string();
    }
    let tail: String = text.chars().skip(len + 1 - n.max(1)).collect();
    format!("…{tail}")
}

/// At most `n` characters of a value; the rest is `…`.
fn clip_end(text: String, n: usize) -> String {
    if text.chars().count() <= n {
        return text;
    }
    let head: String = text.chars().take(n.saturating_sub(1)).collect();
    format!("{head}…")
}

impl App {
    pub fn new(mut m: Model, start: Start) -> Self {
        let file_name = m
            .source
            .path()
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        // started with --compare: show B's lanes too
        let m_has_compare = m.compare.is_some();
        m.history = crate::model::History::new(m.view);
        let session = session_path(m.source.path());
        let m_has_analysis = m.compare.is_some() || !m.markers.is_empty();
        let m_has_formula = m.lanes.iter().any(|l| l.expr.is_some());
        let compare_path = m
            .compare
            .as_ref()
            .map_or_else(String::new, |c| c.path.display().to_string());
        let (tol, time_tol) = m.tol_text.clone();
        let log_path = m
            .log_path
            .as_ref()
            .map_or_else(String::new, |p| p.display().to_string());
        App {
            m,
            filter: String::new(),
            collapsed: HashSet::new(),
            scroll: [0.0; Model::MAX_WINDOWS],
            status: start.messages.join("; "),
            shot: Shot::new(start.screenshot, start.shot_window),
            analysis_popped: start.pop.iter().any(|p| p == "analysis"),
            ui: AnalysisUi {
                show: m_has_analysis,
                search: String::new(),
                search_msg: Ok(String::new()),
                glitch_width: "2ns".into(),
                glitch_msg: Ok(String::new()),
                compare_path,
                compare_msg: Ok(String::new()),
                tol,
                time_tol,
                show_b: m_has_compare,
                log_path,
                log_msg: Ok(String::new()),
                log_level: Level::Warning,
            },
            calc: Calculator::new(
                m_has_formula,
                start.pop.iter().any(|p| p == "calculator"),
            ),
            spectrum: SpectrumPanel::new(
                start.pop.iter().any(|p| p == "spectrum"),
            ),
            eye: EyePanel::new(start.pop.iter().any(|p| p == "eye")),
            versus: VersusPanel::new(start.pop.iter().any(|p| p == "xy")),
            live: None,
            help_open: start.help,
            about_open: false,
            tree_sel: None,
            native: Default::default(),
            settings: start.settings,
            export: crate::export::Export::new(file_name),
            drag_zoom: None,
            menu_at: None,
            menu_hit: None,
            menu_value: None,
            tool: Tool::default(),
            drag: None,
            value_chars: HashMap::new(),
            overview: Default::default(),
            asks: Vec::new(),
            session,
        }
    }

    /// Started without a file, and none opened yet.
    /// The status bar's text.
    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn no_file(&self) -> bool {
        self.live.is_none() && self.m.source.path().as_os_str().is_empty()
    }

    /// Windows, signals, zoom and cursors, to put back later.
    pub fn state(&self) -> crate::model::Session {
        self.m.session()
    }

    /// The file was written again: the same lanes with its new data.
    /// Returns what could not be restored.
    pub fn reload(&mut self, source: rsvsim_wave::Source) -> Vec<String> {
        let mut s = self.m.session();
        if self.m.view == self.m.fit() {
            s.view = None; // the whole run, also when it is longer now
        }
        let mut m = Model::new(source);
        m.csv_unit = self.m.csv_unit;
        let problems = m.apply(&s);
        self.m = m;
        // of the old data
        self.spectrum.reset();
        self.eye.reset();
        (self.ui.tol, self.ui.time_tol) = self.m.tol_text.clone();
        self.drag = None;
        self.menu_at = None;
        self.menu_hit = None;
        self.menu_value = None;
        problems
    }

    /// File ▸ Compare with…
    fn compare_dialog(&mut self) {
        let start = self.m.source.path().to_path_buf();
        if let Some(p) = crate::help::pick_waveform(Some(&start)) {
            self.compare_with(&p);
        }
    }

    /// How far a compared file may be off, in the Analysis panel too.
    pub fn set_tolerance(
        &mut self,
        values: &str,
        edges: &str,
    ) -> Result<(), String> {
        self.m.set_tolerance(values, edges)?;
        (self.ui.tol, self.ui.time_tol) = self.m.tol_text.clone();
        Ok(())
    }

    /// Mark the differences to another file, in the Analysis panel too.
    pub fn compare_with(&mut self, p: &std::path::Path) {
        self.ui.compare_path = p.display().to_string();
        self.ui.compare_msg = self.m.open_compare(p).map(|()| String::new());
        self.status = match &self.ui.compare_msg {
            Ok(_) => format!("comparing with {}", p.display()),
            Err(e) => e.clone(),
        };
        self.ui.show = true;
        self.ui.show_b = true;
    }

    /// File ▸ Load log…
    fn log_dialog(&mut self) {
        let start = self.m.source.path().to_path_buf();
        if let Some(p) = crate::help::pick_file(
            "Load a simulation log",
            ("Logs", &["log", "txt", "out"]),
            Some(&start),
        ) {
            self.ui.log_path = p.display().to_string();
            self.ui.log_msg = self
                .m
                .load_log(&p)
                .map(|n| format!("{n} marker{}", plural(n)));
            self.status = match &self.ui.log_msg {
                Ok(t) => format!("{}: {t}", p.display()),
                Err(e) => e.clone(),
            };
            self.ui.show = true;
        }
    }

    /// File ▸ Save screenshot…
    fn screenshot_dialog(&mut self) {
        let start = self.m.source.path().to_path_buf();
        if let Some(p) = crate::help::save_png_as(Some(&start)) {
            self.shot.save(p);
        }
    }

    /// An entry of the native menu bar: the same as a click on the egui
    /// entry.
    fn run_cmd(&mut self, c: crate::native_menu::Cmd, ctx: &egui::Context) {
        use crate::native_menu::Cmd;
        if !self.enabled(c) {
            return;
        }
        let end = self.m.end;
        let mid = (self.m.view.from + self.m.view.to) / 2.0;
        match c {
            Cmd::Open => self.asks.push(Ask::Open),
            Cmd::AddFiles => self.asks.push(Ask::AddFiles),
            Cmd::CloseTab => self.asks.push(Ask::CloseTab),
            Cmd::Compare => self.compare_dialog(),
            Cmd::LoadLog => self.log_dialog(),
            Cmd::SaveSession => self.save_session(),
            Cmd::LoadSession => self.load_session(),
            Cmd::Screenshot => self.screenshot_dialog(),
            Cmd::Export => self.export.open = true,
            Cmd::Mcp => self.asks.push(Ask::Mcp),
            Cmd::Quit => {
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Close,
                );
            }
            Cmd::ZoomIn => self.m.view.zoom(0.5, mid, end),
            Cmd::ZoomOut => self.m.view.zoom(2.0, mid, end),
            Cmd::Fit => self.m.view = self.m.fit(),
            Cmd::FitVertical => self.fit_vertical(),
            Cmd::ZoomCursors => self.zoom_to_cursors(),
            Cmd::ZoomBack => self.zoom_back(),
            Cmd::PlotsAuto => self.m.plots = Plots::Auto,
            Cmd::PlotsAnalog => self.m.plots = Plots::Analog,
            Cmd::PlotsDigital => self.m.plots = Plots::Digital,
            Cmd::Merge => self.m.merge_in(self.m.active, true),
            Cmd::Split => self.m.merge_in(self.m.active, false),
            Cmd::NewWindow => self.m.add_window(),
            Cmd::CloseWindow => self.m.close_window(self.m.active),
            Cmd::Analysis => self.ui.show = !self.ui.show,
            Cmd::AnalysisPopped => self.analysis_popped = !self.analysis_popped,
            Cmd::Calculator => self.calc.show = !self.calc.show,
            Cmd::CalculatorPopped => self.calc.popped = !self.calc.popped,
            Cmd::Spectrum => self.spectrum.show = !self.spectrum.show,
            Cmd::SpectrumPopped => {
                self.spectrum.popped = !self.spectrum.popped;
            }
            Cmd::Eye => self.eye.show = !self.eye.show,
            Cmd::EyePopped => self.eye.popped = !self.eye.popped,
            Cmd::Versus => self.versus.show = !self.versus.show,
            Cmd::VersusPopped => self.versus.popped = !self.versus.popped,
            Cmd::BLanes => self.ui.show_b = !self.ui.show_b,
            Cmd::Help => self.help_open = true,
            Cmd::About => self.about_open = true,
            Cmd::Settings => self.settings.open = true,
            Cmd::LogX => {}
            _ => {
                if let Some(lv) = self.live.as_mut() {
                    lv.run(c, &mut self.m);
                }
            }
        }
        ctx.request_repaint();
    }

    /// Whether a check entry of the native menu bar is on.
    fn checked(&self, c: crate::native_menu::Cmd) -> bool {
        use crate::native_menu::Cmd;
        match c {
            Cmd::PlotsAuto => self.m.plots == Plots::Auto,
            Cmd::PlotsAnalog => self.m.plots == Plots::Analog,
            Cmd::PlotsDigital => self.m.plots == Plots::Digital,
            Cmd::Analysis => self.ui.show,
            Cmd::AnalysisPopped => self.analysis_popped,
            Cmd::Calculator => self.calc.show,
            Cmd::CalculatorPopped => self.calc.popped,
            Cmd::Spectrum => self.spectrum.show,
            Cmd::SpectrumPopped => self.spectrum.popped,
            Cmd::Eye => self.eye.show,
            Cmd::EyePopped => self.eye.popped,
            Cmd::Versus => self.versus.show,
            Cmd::VersusPopped => self.versus.popped,
            Cmd::BLanes => self.ui.show_b,
            _ => self.live.as_ref().is_some_and(|lv| lv.checked(c)),
        }
    }

    /// Whether an entry of the native menu bar can be chosen now.
    fn enabled(&self, c: crate::native_menu::Cmd) -> bool {
        use crate::native_menu::Cmd;
        let live = self.live.is_some();
        match c {
            Cmd::Compare
            | Cmd::LoadLog
            | Cmd::SaveSession
            | Cmd::LoadSession
            | Cmd::Export
            | Cmd::CloseTab
                if self.no_file() =>
            {
                false
            }
            Cmd::Open
            | Cmd::AddFiles
            | Cmd::CloseTab
            | Cmd::SaveSession
            | Cmd::LoadSession => !live,
            Cmd::LogX => false,
            Cmd::AnalysisPopped => self.ui.show,
            Cmd::CalculatorPopped => self.calc.show,
            Cmd::SpectrumPopped => self.spectrum.show,
            Cmd::EyePopped => self.eye.show,
            Cmd::VersusPopped => self.versus.show,
            Cmd::NewWindow => self.m.windows < Model::MAX_WINDOWS,
            Cmd::CloseWindow => self.m.windows > 1,
            Cmd::Merge | Cmd::Split => self.analog_lanes() > 1,
            Cmd::BLanes => self.m.compare.is_some(),
            Cmd::ZoomBack => self.m.history.can_go_back(),
            _ => self.live.as_ref().is_none_or(|lv| lv.enabled(c)),
        }
    }

    /// The Export window (File ▸ Export waves…): format, range, width,
    /// title and a preview.
    fn export_window(
        &mut self,
        ctx: &egui::Context,
        each_frame: &mut dyn FnMut(&egui::Context),
    ) {
        use std::hash::{Hash, Hasher};
        let m = &self.m;
        // what the plot shows: zoom, lanes, cursors, the end of a live run
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            m.active,
            m.view.from.to_bits(),
            m.view.to.to_bits(),
            m.end,
            m.cursor_a,
            m.cursor_b,
        )
            .hash(&mut h);
        for l in &m.lanes {
            (&l.name, &l.style, l.window).hash(&mut h);
        }
        let cursors = m.cursor_a.is_some() && m.cursor_b.is_some();
        let start = m.source.path().to_path_buf();
        let svg = |o: &crate::export::Opts| export_svg(m, o);
        let subject = crate::export::Subject {
            kind: "waves",
            data: h.finish(),
            cursors,
            any_cursor: m.cursor_a.is_some() || m.cursor_b.is_some(),
            start: &start,
            svg: &svg,
            text: &|o, f| export_data(m, o, f),
        };
        self.export.window(ctx, &subject, each_frame);
    }

    /// The menu bar: File, View, Debug (live), Help.
    fn menus(&mut self, ui: &mut egui::Ui) {
        let live = self.live.is_some();
        let file = !self.no_file();
        ui.menu_button("File", |ui| {
            if ui
                .add_enabled(
                    !live,
                    egui::Button::new("Open…")
                        .shortcut_text(crate::help::cmd("O")),
                )
                .clicked()
            {
                ui.close();
                self.asks.push(Ask::Open);
            }
            if ui
                .add_enabled(!live, egui::Button::new("Add files to the list…"))
                .clicked()
            {
                ui.close();
                self.asks.push(Ask::AddFiles);
            }
            if ui
                .add_enabled(
                    !live && file,
                    egui::Button::new("Close tab")
                        .shortcut_text(crate::help::cmd("W")),
                )
                .clicked()
            {
                ui.close();
                self.asks.push(Ask::CloseTab);
            }
            ui.separator();
            if ui
                .add_enabled(file, egui::Button::new("Compare with…"))
                .clicked()
            {
                ui.close();
                self.compare_dialog();
            }
            if ui
                .add_enabled(file, egui::Button::new("Load log…"))
                .clicked()
            {
                ui.close();
                self.log_dialog();
            }
            ui.separator();
            if ui
                .add_enabled(
                    !live && file,
                    egui::Button::new("Save session")
                        .shortcut_text(crate::help::cmd("S")),
                )
                .on_hover_text("<file>.vision.toml next to the file")
                .clicked()
            {
                ui.close();
                self.save_session();
            }
            if ui
                .add_enabled(!live && file, egui::Button::new("Load session"))
                .clicked()
            {
                ui.close();
                self.load_session();
            }
            ui.separator();
            if ui.button("Save screenshot…").clicked() {
                ui.close();
                self.screenshot_dialog();
            }
            if ui
                .add_enabled(file, egui::Button::new("Export waves…"))
                .on_hover_text("The shown lanes as PDF, SVG, PostScript or PNG")
                .clicked()
            {
                ui.close();
                self.export.open = true;
            }
            ui.separator();
            if ui
                .button("MCP Server…")
                .on_hover_text(
                    "Let Claude Code and other MCP clients work in this \
                     window",
                )
                .clicked()
            {
                ui.close();
                self.asks.push(Ask::Mcp);
            }
            if ui
                .add(
                    egui::Button::new("Preferences…")
                        .shortcut_text(crate::help::cmd(",")),
                )
                .clicked()
            {
                ui.close();
                self.settings.open = true;
            }
            if ui
                .add(
                    egui::Button::new("Quit")
                        .shortcut_text(crate::help::cmd("Q")),
                )
                .clicked()
            {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        ui.menu_button("View", |ui| {
            let end = self.m.end;
            let mid = (self.m.view.from + self.m.view.to) / 2.0;
            if ui
                .add(egui::Button::new("Zoom in").shortcut_text("+"))
                .clicked()
            {
                self.m.view.zoom(0.5, mid, end);
            }
            if ui
                .add(egui::Button::new("Zoom out").shortcut_text("−"))
                .clicked()
            {
                self.m.view.zoom(2.0, mid, end);
            }
            if ui
                .add(egui::Button::new("Fit horizontal").shortcut_text("F"))
                .clicked()
            {
                self.m.view = self.m.fit();
                ui.close();
            }
            if ui
                .add(egui::Button::new("Fit vertical").shortcut_text("Shift+F"))
                .clicked()
            {
                self.fit_vertical();
                ui.close();
            }
            if ui
                .add(egui::Button::new("Zoom to cursors").shortcut_text("Z"))
                .clicked()
            {
                self.zoom_to_cursors();
                ui.close();
            }
            if ui
                .add_enabled(
                    self.m.history.can_go_back(),
                    egui::Button::new("Zoom back").shortcut_text("B"),
                )
                .clicked()
            {
                self.zoom_back();
                ui.close();
            }
            ui.separator();
            ui.menu_button("Plots", |ui| {
                for (plots, label, hint) in Plots::ALL {
                    if ui
                        .radio_value(&mut self.m.plots, plots, label)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        ui.close();
                    }
                }
            });
            let several = self.analog_lanes() > 1;
            if ui
                .add_enabled(several, egui::Button::new("Merge analog signals"))
                .clicked()
            {
                self.m.merge_in(self.m.active, true);
                ui.close();
            }
            if ui
                .add_enabled(several, egui::Button::new("Split analog signals"))
                .clicked()
            {
                self.m.merge_in(self.m.active, false);
                ui.close();
            }
            if ui
                .add_enabled(
                    self.m.windows < Model::MAX_WINDOWS,
                    egui::Button::new("New window"),
                )
                .clicked()
            {
                self.m.add_window();
                ui.close();
            }
            if ui
                .add_enabled(
                    self.m.windows > 1,
                    egui::Button::new("Close the framed window"),
                )
                .clicked()
            {
                self.m.close_window(self.m.active);
                ui.close();
            }
            ui.separator();
            ui.checkbox(&mut self.ui.show, "Analysis panel");
            ui.add_enabled(
                self.ui.show,
                egui::Checkbox::new(
                    &mut self.analysis_popped,
                    "Analysis in its own window",
                ),
            );
            ui.checkbox(&mut self.calc.show, "Calculator panel");
            ui.add_enabled(
                self.calc.show,
                egui::Checkbox::new(
                    &mut self.calc.popped,
                    "Calculator in its own window",
                ),
            );
            ui.checkbox(&mut self.spectrum.show, "Spectrum panel");
            ui.add_enabled(
                self.spectrum.show,
                egui::Checkbox::new(
                    &mut self.spectrum.popped,
                    "Spectrum in its own window",
                ),
            );
            ui.checkbox(&mut self.eye.show, "Eye diagram panel");
            ui.add_enabled(
                self.eye.show,
                egui::Checkbox::new(
                    &mut self.eye.popped,
                    "Eye diagram in its own window",
                ),
            );
            ui.checkbox(&mut self.versus.show, "X-Y plot panel");
            ui.add_enabled(
                self.versus.show,
                egui::Checkbox::new(
                    &mut self.versus.popped,
                    "X-Y plot in its own window",
                ),
            );
            ui.add_enabled(
                self.m.compare.is_some(),
                egui::Checkbox::new(
                    &mut self.ui.show_b,
                    "B lanes (compared file)",
                ),
            );
        });
        if let Some(lv) = self.live.as_mut() {
            ui.menu_button("Debug", |ui| lv.menu(ui, &mut self.m));
        }
        ui.menu_button("Help", |ui| {
            if ui.button("Keyboard and mouse…").clicked() {
                self.help_open = true;
                ui.close();
            }
            if ui.button("About rsvsim vision").clicked() {
                self.about_open = true;
                ui.close();
            }
        });
    }

    /// Cmd/Ctrl + O, W, S, Q.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{KeyboardShortcut, Modifiers};
        let sc = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
        let (open, close, save, quit, prefs) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&sc(Key::O)),
                i.consume_shortcut(&sc(Key::W)),
                i.consume_shortcut(&sc(Key::S)),
                i.consume_shortcut(&sc(Key::Q)),
                i.consume_shortcut(&sc(Key::Comma)),
            )
        });
        if prefs {
            self.settings.open = true;
        }
        let live = self.live.is_some();
        if open && !live {
            self.asks.push(Ask::Open);
        }
        if close && !live && !self.no_file() {
            self.asks.push(Ask::CloseTab);
        }
        if save && !live && !self.no_file() {
            self.save_session();
        }
        if quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Put cursor A at `t` and bring it into view.
    fn jump(&mut self, t: Zs) {
        self.m.cursor_a = Some(t);
        let (tf, v) = (t as f64, self.m.view);
        if tf < v.from || tf > v.to {
            let span = v.span();
            self.m
                .view
                .show(tf - span / 2.0, tf + span / 2.0, self.m.end);
        }
    }

    fn here(&self) -> Zs {
        self.m.cursor_a.unwrap_or(self.m.view.from.max(0.0) as Zs)
    }

    fn analysis(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Analysis");
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    crate::window::pop_button(ui, &mut self.analysis_popped);
                },
            );
        });
        ui.separator();
        let msg = |ui: &mut egui::Ui, m: &Result<String, String>| match m {
            Ok(t) if !t.is_empty() => {
                ui.label(egui::RichText::new(t).color(p().dim));
            }
            Err(e) => {
                ui.label(egui::RichText::new(e).color(p().diff));
            }
            _ => {}
        };
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::CollapsingHeader::new("Search")
                .default_open(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ui.search)
                            .hint_text("q == 5 && valid")
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal(|ui| {
                        for (label, forward) in
                            [("◀ previous", false), ("next ▶", true)]
                        {
                            if ui.button(label).clicked() {
                                let from = self.here();
                                let text = self.ui.search.clone();
                                self.ui.search_msg =
                                    match self.m.search(&text, from, forward) {
                                        Ok(Some(t)) => {
                                            self.jump(t);
                                            Ok(format!(
                                                "true from {}",
                                                time_text(t)
                                            ))
                                        }
                                        Ok(None) => Ok(format!(
                                            "no match {} {}",
                                            if forward {
                                                "after"
                                            } else {
                                                "before"
                                            },
                                            time_text(from)
                                        )),
                                        Err(e) => Err(e),
                                    };
                            }
                        }
                    });
                    msg(ui, &self.ui.search_msg);
                });
            egui::CollapsingHeader::new("Glitches")
                .default_open(true)
                .show(ui, |ui| {
                    let lane = self
                        .m
                        .selected
                        .and_then(|i| self.m.lanes.get(i))
                        .map(|l| l.name.clone());
                    ui.label(format!(
                        "lane: {}",
                        lane.as_deref().unwrap_or("(click one)")
                    ));
                    ui.horizontal(|ui| {
                        ui.label("shorter than");
                        ui.add(
                            egui::TextEdit::singleline(
                                &mut self.ui.glitch_width,
                            )
                            .desired_width(60.0),
                        );
                        if ui.button("Find").clicked() {
                            let unit = self.m.source.unit(self.m.csv_unit);
                            self.ui.glitch_msg =
                                parse_time(&self.ui.glitch_width, unit)
                                    .and_then(|w| {
                                        self.m.find_glitches(
                                            self.m
                                                .selected
                                                .unwrap_or(usize::MAX),
                                            w,
                                        )
                                    })
                                    .map(|n| format!("{n} found"));
                        }
                    });
                    msg(ui, &self.ui.glitch_msg);
                    if let Some(g) =
                        lane.and_then(|n| self.m.glitches.get(&n)).cloned()
                    {
                        egui::ScrollArea::vertical()
                            .id_salt("glitches")
                            .max_height(110.0)
                            .show(ui, |ui| {
                                for (a, b) in g {
                                    if ui
                                        .selectable_label(
                                            false,
                                            format!(
                                                "{}  ({} wide)",
                                                time_text(a),
                                                time_text(b - a)
                                            ),
                                        )
                                        .clicked()
                                    {
                                        self.jump(a);
                                    }
                                }
                            });
                    }
                });
            egui::CollapsingHeader::new("Compare")
                .default_open(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ui.compare_path)
                            .hint_text("other run: b.vcd")
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Open").clicked() {
                            let p = PathBuf::from(self.ui.compare_path.trim());
                            self.ui.compare_msg =
                                self.m.open_compare(&p).map(|()| String::new());
                        }
                        if self.m.compare.is_some()
                            && ui.button("Close").clicked()
                        {
                            self.m.compare = None;
                            self.ui.compare_msg = Ok(String::new());
                        }
                        ui.checkbox(&mut self.ui.show_b, "B lanes");
                    });
                    let mut changed = false;
                    ui.horizontal(|ui| {
                        ui.label("Tolerance");
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut self.ui.tol)
                                    .hint_text(
                                        rsvsim_wave::compare::DEFAULT_TOL,
                                    )
                                    .desired_width(70.0),
                            )
                            .on_hover_text(
                                "How far analog values may be off: 1% (of \
                                 the largest value), 10mV, or 10mV,1uA. \
                                 Digital values must be the same",
                            )
                            .changed();
                        ui.label("time");
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(
                                    &mut self.ui.time_tol,
                                )
                                .hint_text("0")
                                .desired_width(60.0),
                            )
                            .on_hover_text("How far edges may move, e.g. 50ps")
                            .changed();
                    });
                    if changed {
                        self.ui.compare_msg = self
                            .m
                            .set_tolerance(&self.ui.tol, &self.ui.time_tol)
                            .map(|()| String::new());
                    }
                    let mut go = None;
                    if let Some(c) = &self.m.compare {
                        let n = self.m.difference_count();
                        let lanes =
                            c.diffs.values().filter(|d| !d.is_empty()).count();
                        ui.label(format!(
                            "{n} differing range{} in {lanes} lane{}",
                            plural(n),
                            plural(lanes)
                        ));
                        for (name, t, by) in self.m.worst().take(6) {
                            let text = format!(
                                "{name}: {} off at {}",
                                rsvsim_wave::xy::si(
                                    by.abs(),
                                    self.m.unit(name)
                                ),
                                time_text(t)
                            );
                            if ui
                                .link(text)
                                .on_hover_text(
                                    "The largest difference: click to go there",
                                )
                                .clicked()
                            {
                                go = Some(t);
                            }
                        }
                        if !c.missing.is_empty() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "not in B: {}",
                                    c.missing.join(", ")
                                ))
                                .color(p().dim),
                            );
                        }
                        ui.horizontal(|ui| {
                            for (label, forward) in
                                [("◀ previous", false), ("next ▶", true)]
                            {
                                if ui.button(label).clicked() {
                                    let from = self.here();
                                    match self.m.next_difference(from, forward)
                                    {
                                        Some(t) => self.jump(t),
                                        None => {
                                            self.ui.compare_msg =
                                                Ok("no more differences".into())
                                        }
                                    }
                                }
                            }
                        });
                    }
                    if let Some(t) = go {
                        self.jump(t);
                    }
                    msg(ui, &self.ui.compare_msg);
                });
            egui::CollapsingHeader::new("Log markers")
                .default_open(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ui.log_path)
                            .hint_text(
                                "run.log (rsvsim run 2>&1 | tee run.log)",
                            )
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Load").clicked() {
                            let p = PathBuf::from(self.ui.log_path.trim());
                            self.ui.log_msg = self
                                .m
                                .load_log(&p)
                                .map(|n| format!("{n} marker{}", plural(n)));
                        }
                        egui::ComboBox::from_id_salt("level")
                            .selected_text(format!(
                                "{}+",
                                self.ui.log_level.name()
                            ))
                            .show_ui(ui, |ui| {
                                for l in [
                                    Level::Info,
                                    Level::Warning,
                                    Level::Error,
                                    Level::Fatal,
                                ] {
                                    ui.selectable_value(
                                        &mut self.ui.log_level,
                                        l,
                                        l.name(),
                                    );
                                }
                            });
                    });
                    if !self.m.markers.is_empty() {
                        ui.horizontal(|ui| {
                            for (label, forward) in
                                [("◀ previous", false), ("next ▶", true)]
                            {
                                if ui.button(label).clicked() {
                                    let from = self.here();
                                    if let Some(t) = self.m.next_marker(
                                        from,
                                        forward,
                                        self.ui.log_level,
                                    ) {
                                        self.jump(t);
                                    }
                                }
                            }
                        });
                    }
                    msg(ui, &self.ui.log_msg);
                    let shown: Vec<_> = self
                        .m
                        .markers
                        .iter()
                        .filter(|k| k.level >= self.ui.log_level)
                        .cloned()
                        .collect();
                    egui::ScrollArea::vertical()
                        .id_salt("markers")
                        .max_height(160.0)
                        .show(ui, |ui| {
                            for k in shown {
                                let text = egui::RichText::new(format!(
                                    "{}  {}",
                                    time_text(k.time),
                                    k.text
                                ))
                                .color(level_color(k.level))
                                .monospace();
                                if ui.selectable_label(false, text).clicked() {
                                    self.jump(k.time);
                                }
                            }
                        });
                });
        });
    }

    fn save_session(&mut self) {
        let p = self.session.clone();
        self.status = match self.m.save(&p) {
            Ok(()) => format!("saved {}", p.display()),
            Err(e) => e,
        };
    }

    fn load_session(&mut self) {
        let p = self.session.clone();
        self.status = match Model::load_session(&p) {
            Ok(s) => {
                let problems = self.m.apply(&s);
                if let Some(c) = &self.m.compare {
                    self.ui.compare_path = c.path.display().to_string();
                }
                if let Some(l) = &self.m.log_path {
                    self.ui.log_path = l.display().to_string();
                }
                if problems.is_empty() {
                    format!("loaded {}", p.display())
                } else {
                    format!("loaded {}; {}", p.display(), problems.join("; "))
                }
            }
            Err(e) => e,
        };
    }

    /// The waves' right-click menu: cursors, zoom, and the lane there.
    fn wave_menu(&mut self, ui: &mut egui::Ui) {
        let Some((t, lane)) = self.menu_at else {
            ui.close();
            return;
        };
        let end = self.m.end;
        let hit = self.menu_hit;
        let here = self.menu_value.clone();
        if let Some(text) = meters::context(ui, &mut self.m, hit, here) {
            self.status = text;
        }
        ui.label(egui::RichText::new(time_text(t)).color(p().dim));
        if ui.button("Cursor A here").clicked() {
            self.m.cursor_a = Some(t);
            ui.close();
        }
        if ui
            .add(
                egui::Button::new("Cursor B here").shortcut_text("Shift+click"),
            )
            .clicked()
        {
            self.m.cursor_b = Some(t);
            ui.close();
        }
        ui.separator();
        if ui
            .add(egui::Button::new("Zoom in here").shortcut_text("+"))
            .clicked()
        {
            self.m.view.zoom(0.5, t as f64, end);
            ui.close();
        }
        if ui
            .add(egui::Button::new("Zoom out here").shortcut_text("−"))
            .clicked()
        {
            self.m.view.zoom(2.0, t as f64, end);
            ui.close();
        }
        if ui
            .add(egui::Button::new("Fit horizontal").shortcut_text("F"))
            .clicked()
        {
            self.m.view = self.m.fit();
            ui.close();
        }
        if ui
            .add(egui::Button::new("Fit vertical").shortcut_text("Shift+F"))
            .clicked()
        {
            self.fit_vertical();
            ui.close();
        }
        if ui
            .add_enabled(
                self.m.cursor_a.is_some() && self.m.cursor_b.is_some(),
                egui::Button::new("Zoom to cursors").shortcut_text("Z"),
            )
            .clicked()
        {
            self.zoom_to_cursors();
            ui.close();
        }
        if ui
            .add_enabled(
                self.m.history.can_go_back(),
                egui::Button::new("Zoom back").shortcut_text("B"),
            )
            .clicked()
        {
            self.zoom_back();
            ui.close();
        }
        if let Some(i) = lane.filter(|i| *i < self.m.lanes.len()) {
            ui.separator();
            let name = self.m.lanes[i].name.clone();
            ui.menu_button(name, |ui| self.lane_menu(ui, i));
        }
        ui.separator();
        if ui.button("Export waves…").clicked() {
            self.export.open = true;
            ui.close();
        }
    }

    /// View ▸ Fit vertical: every row back to its normal height, in all
    /// windows; analog panels then share the window's height equally.
    fn fit_vertical(&mut self) {
        for i in 0..self.m.lanes.len() {
            if self.m.lanes[i].window == self.m.active {
                self.m.set_size(&[i], 1.0);
            }
        }
    }

    /// View ▸ Zoom back: the view before the last zoom or pan.
    fn zoom_back(&mut self) {
        if let Some(v) = self.m.history.back() {
            self.m.view = v;
        }
    }

    fn zoom_to_cursors(&mut self) {
        if let (Some(a), Some(b)) = (self.m.cursor_a, self.m.cursor_b) {
            let pad = (a.abs_diff(b) as f64 * 0.1).max(10.0);
            let (lo, hi) = (a.min(b) as f64 - pad, a.max(b) as f64 + pad);
            self.m.view.show(lo.max(0.0), hi, self.m.end);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("rsvsim vision");
            let path = self.m.source.path();
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |f| f.to_string_lossy().into_owned(),
            );
            ui.label(egui::RichText::new(name).color(p().dim))
                .on_hover_text(path.display().to_string());
            ui.separator();
            let end = self.m.end;
            let mid = (self.m.view.from + self.m.view.to) / 2.0;
            if ui.button("➕").on_hover_text("Zoom in (+)").clicked() {
                self.m.view.zoom(0.5, mid, end);
            }
            if ui.button("➖").on_hover_text("Zoom out (-)").clicked() {
                self.m.view.zoom(2.0, mid, end);
            }
            if ui
                .button("Fit ↔")
                .on_hover_text("Fit horizontal: whole trace (F)")
                .clicked()
            {
                self.m.view = self.m.fit();
            }
            if ui
                .button("Fit ↕")
                .on_hover_text(
                    "Fit vertical: every panel back to its normal height (Shift+F)",
                )
                .clicked()
            {
                self.fit_vertical();
            }
            if ui
                .button("A↔B")
                .on_hover_text("Zoom to the cursors (Z)")
                .clicked()
            {
                self.zoom_to_cursors();
            }
            ui.separator();
            for (plots, label, hint) in Plots::ALL {
                ui.selectable_value(&mut self.m.plots, plots, label)
                    .on_hover_text(hint);
            }
            ui.separator();
            let several = self.analog_lanes() > 1;
            if ui
                .add_enabled(several, egui::Button::new("Merge"))
                .on_hover_text(
                    "All analog signals in one panel (or drag one signal \
                     onto another)",
                )
                .clicked()
            {
                self.m.merge_in(self.m.active, true);
            }
            if ui
                .add_enabled(several, egui::Button::new("Split"))
                .on_hover_text("Each analog signal in its own panel")
                .clicked()
            {
                self.m.merge_in(self.m.active, false);
            }
            if ui
                .add_enabled(
                    self.m.windows < Model::MAX_WINDOWS,
                    egui::Button::new("+ Window"),
                )
                .on_hover_text(
                    "Another window beside these, with its own zoom and \
                     cursors; click a window to use the toolbar for it",
                )
                .clicked()
            {
                self.m.add_window();
            }
            ui.separator();
            self.tool.menu(ui, &mut self.m);
            ui.toggle_value(&mut self.ui.show, "Analysis")
                .on_hover_text("Search, glitches, compare, log markers");
            ui.toggle_value(&mut self.calc.show, "Calculator")
                .on_hover_text(
                    "Math and measurements on signals: v(a) - v(b), rms, \
                     rise time, frequency",
                );
            ui.toggle_value(&mut self.spectrum.show, "Spectrum")
                .on_hover_text(
                    "The frequencies in a signal: distortion, noise, \
                     effective bits",
                );
            ui.toggle_value(&mut self.eye.show, "Eye")
                .on_hover_text("Eye diagram and jitter");
            ui.toggle_value(&mut self.versus.show, "X-Y")
                .on_hover_text("Signals over another signal, not over time");
            // the rest of the row, at the right
            if let Some(r) = crate::overview::place(ui)
                && !self.m.lanes.is_empty()
            {
                self.overview.show(ui, r, &mut self.m);
            }
        });
    }

    fn tree(&mut self, ui: &mut egui::Ui) {
        let filter = self.filter.clone();
        let shown: HashSet<String> =
            self.m.lanes.iter().map(|l| l.name.clone()).collect();
        let selected = self.tree_sel.clone();
        let mut t = TreeCtx {
            filter: &filter,
            selected: selected.as_deref(),
            shown: &shown,
            acts: Vec::new(),
        };
        scope_ui(ui, &self.m.tree, "", 0, &mut t, &mut self.live, &self.m);
        for act in t.acts {
            match act {
                TreeAct::Add {
                    names,
                    group,
                    style,
                } => {
                    let n = self.m.add_styled(&names, group.as_deref(), style);
                    self.status = match n {
                        0 => "already shown in this window".into(),
                        1 => "added 1 signal".into(),
                        n => format!("added {n} signals"),
                    };
                }
                TreeAct::Remove(name) => {
                    while let Some(i) =
                        self.m.lanes.iter().position(|l| l.name == name)
                    {
                        self.m.remove(i);
                    }
                    self.status = format!("removed {name}");
                }
                TreeAct::Select(name) => {
                    // the lane too, when it is shown (the framed window
                    // first)
                    self.m.selected =
                        self.m.lane_in(&name, self.m.active).or_else(|| {
                            self.m.lanes.iter().position(|l| l.name == name)
                        });
                    self.tree_sel = Some(name);
                }
                TreeAct::Drag(name) => {
                    let analog = self.m.analog_signal(&name);
                    self.drag = Some(Dragged {
                        name,
                        lane: None,
                        analog,
                    });
                }
                TreeAct::Copy(name) => {
                    ui.ctx().copy_text(name.clone());
                    self.status = format!("copied {name}");
                }
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let a = self.m.cursor_a.map_or("-".into(), time_text);
            let b = self.m.cursor_b.map_or("-".into(), time_text);
            ui.colored_label(p().cursor_a, format!("A: {a}"));
            ui.colored_label(p().cursor_b, format!("B: {b}"));
            if let Some((d, forward)) = self.m.delta() {
                let sign = if forward { "" } else { "−" };
                let freq = if d > 0 {
                    format!("  1/Δt = {}", freq_text(1e21 / d as f64))
                } else {
                    String::new()
                };
                ui.strong(format!("Δt = {sign}{}{freq}", time_text(d)));
            }
            ui.separator();
            ui.label(egui::RichText::new(&self.status).color(p().dim));
        });
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let end = self.m.end;
        let mid = (self.m.view.from + self.m.view.to) / 2.0;
        ctx.input(|i| {
            let shift = i.modifiers.shift;
            if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) {
                self.m.view.zoom(0.5, mid, end);
            }
            if i.key_pressed(Key::Minus) {
                self.m.view.zoom(2.0, mid, end);
            }
            if i.key_pressed(Key::F) {
                if i.modifiers.shift {
                    self.fit_vertical();
                } else {
                    self.m.view = self.m.fit();
                }
            }
            if i.key_pressed(Key::ArrowLeft) {
                self.m.view.pan(-0.2, end);
            }
            if i.key_pressed(Key::ArrowRight) {
                self.m.view.pan(0.2, end);
            }
            // the lanes of the framed window
            let mine: Vec<usize> = (0..self.m.lanes.len())
                .filter(|k| self.m.lanes[*k].window == self.m.active)
                .collect();
            let at = self
                .m
                .selected
                .and_then(|s| mine.iter().position(|k| *k == s));
            if i.key_pressed(Key::ArrowUp)
                && let Some(k) = mine.get(at.map_or(0, |k| k.saturating_sub(1)))
            {
                self.m.select(*k, false);
            }
            if i.key_pressed(Key::ArrowDown) && !mine.is_empty() {
                let k = at.map_or(0, |k| (k + 1).min(mine.len() - 1));
                self.m.select(mine[k], false);
            }
            for (key, forward) in [(Key::N, true), (Key::P, false)] {
                if i.key_pressed(key)
                    && let Some(sel) = self.m.selected
                {
                    let cur = if shift {
                        self.m.cursor_b
                    } else {
                        self.m.cursor_a
                    };
                    let from = cur.unwrap_or(self.m.view.from.max(0.0) as Zs);
                    if let Some(t) = self.m.edge(sel, from, forward) {
                        if shift {
                            self.m.cursor_b = Some(t);
                        } else {
                            self.m.cursor_a = Some(t);
                        }
                        if (t as f64) < self.m.view.from
                            || (t as f64) > self.m.view.to
                        {
                            let span = self.m.view.span();
                            self.m.view.show(
                                t as f64 - span / 2.0,
                                t as f64 + span / 2.0,
                                end,
                            );
                        }
                    }
                }
            }
            if i.key_pressed(Key::Z) {
                self.zoom_to_cursors();
            }
            if i.key_pressed(Key::M) && !i.modifiers.any() {
                self.tool.toggle();
            }
            if i.key_pressed(Key::Escape) {
                self.tool.escape();
            }
            if i.key_pressed(Key::B) {
                self.zoom_back();
            }
            if (i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
                && let Some(sel) = self.m.selected
            {
                self.m.remove(sel);
            }
        });
    }

    /// How many of the lanes can share a panel.
    fn analog_lanes(&self) -> usize {
        (0..self.m.lanes.len())
            .filter(|i| self.m.can_merge(*i))
            .count()
    }

    /// The rows of a window: group headers and visible
    /// lanes.
    fn rows(&self, window: usize) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut current: Option<&str> = None;
        for block in self.m.blocks(window) {
            let g = self.m.lanes[block[0]].group.as_deref();
            if g != current {
                if let Some(name) = g {
                    rows.push(Row::Group(name.to_string()));
                }
                current = g;
            }
            if g.is_some_and(|g| {
                self.collapsed.contains(&(window, g.to_string()))
            }) {
                continue;
            }
            let b: Vec<usize> = block
                .iter()
                .copied()
                .filter(|i| {
                    self.ui.show_b
                        && self.m.compare.as_ref().is_some_and(|c| {
                            c.sigs.contains_key(&self.m.lanes[*i].name)
                        })
                })
                .collect();
            rows.push(Row::Lanes(block));
            rows.extend(b.into_iter().map(Row::B));
        }
        rows
    }

    /// Whether a row is an analog panel.
    fn is_panel(&self, r: &Row) -> bool {
        match r {
            Row::Group(_) => false,
            Row::Lanes(l) => self.m.style(l[0]) == Style::Analog,
            Row::B(i) => self.m.style(*i) == Style::Analog,
        }
    }

    /// Whether the analog panels share the window's height.
    fn fills(&self) -> bool {
        self.m.plots != Plots::Digital
    }

    /// The least height of a row: a panel shows all its names.
    fn min_h(r: &Row) -> f32 {
        match r {
            Row::Lanes(l) if l.len() > 1 => l.len() as f32 * NAME_H + 8.0,
            _ => NAME_H,
        }
    }

    /// The height of every row in a window `height` high: analog panels
    /// share what the other rows leave, by their sizes.
    fn heights(&self, rows: &[Row], height: f32) -> Vec<f32> {
        let size = |r: &Row| match r {
            Row::Lanes(l) => self.m.size(l),
            _ => 1.0,
        };
        let fixed = |r: &Row| match r {
            Row::Group(_) => GROUP_H,
            r if self.is_panel(r) => ANALOG_H * size(r),
            r => ROW_H * size(r),
        };
        let shares = |r: &Row| self.fills() && self.is_panel(r);
        let sizes: f32 = rows.iter().filter(|r| shares(r)).map(size).sum();
        let used: f32 = rows.iter().filter(|r| !shares(r)).map(fixed).sum();
        let unit = ((height - used) / sizes.max(0.01)).max(ANALOG_H);
        rows.iter()
            .map(|r| {
                let h = if shares(r) { unit * size(r) } else { fixed(r) };
                h.max(Self::min_h(r))
            })
            .collect()
    }

    /// Whether analog panels take the height the other rows leave.
    fn filled(&self, rows: &[Row]) -> bool {
        self.fills() && rows.iter().any(|r| self.is_panel(r))
    }

    /// The row that gives the height when the lower edge of row `k` moves:
    /// none is needed when nothing fills the window.
    fn partner(&self, rows: &[Row], k: usize) -> Option<usize> {
        let mut below =
            (k + 1..rows.len()).filter(|m| matches!(rows[*m], Row::Lanes(_)));
        let first = below.clone().next();
        below.find(|m| self.is_panel(&rows[*m])).or(first)
    }

    /// The mouse moved the lower edge of row `k` by `d`.
    fn move_edge(&mut self, rows: &[Row], heights: &[f32], k: usize, d: f32) {
        let min = |k: usize| {
            let least = if self.is_panel(&rows[k]) { 40.0 } else { 20.0 };
            Self::min_h(&rows[k]).max(least).min(heights[k])
        };
        let mut new = heights.to_vec();
        let filled = self.filled(rows);
        let low = min(k) - heights[k];
        if filled {
            let Some(m) = self.partner(rows, k) else {
                return;
            };
            let d = d.clamp(low, heights[m] - min(m));
            new[k] += d;
            new[m] -= d;
        } else {
            new[k] += d.max(low);
        }
        let panels: Vec<f32> = rows
            .iter()
            .zip(&new)
            .filter(|(r, _)| self.is_panel(r))
            .map(|(_, h)| *h)
            .collect();
        let mean = panels.iter().sum::<f32>() / panels.len().max(1) as f32;
        for (k, r) in rows.iter().enumerate() {
            let Row::Lanes(l) = r else { continue };
            let normal = match self.is_panel(r) {
                true if filled => mean,
                true => ANALOG_H,
                false => ROW_H,
            };
            self.m.set_size(l, new[k] / normal);
        }
    }

    /// In place of the waves while no file is open.
    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.painter()
            .rect_filled(ui.max_rect(), CornerRadius::ZERO, p().bg);
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.4);
            ui.label(egui::RichText::new("No waveform open").size(18.0));
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("VCD, FST, CSV and ngspice raw files")
                    .color(p().dim),
            );
            ui.add_space(10.0);
            if ui.button("Open…").clicked() {
                self.asks.push(Ask::Open);
            }
        });
    }

    /// The waves: one window or more, each with its own zoom and cursors.
    fn waves(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let (rect, _) = ui.allocate_exact_size(avail.size(), Sense::hover());
        let mut drawn = Vec::new();
        let tiles = crate::window::tiles(rect, self.m.windows);
        if tiles.len() == 1 {
            self.window(ui, rect, 0, &mut drawn);
        } else {
            let press = ui.input(|i| {
                i.pointer.interact_pos().filter(|_| i.pointer.any_pressed())
            });
            let mut close = None;
            for (w, tile) in tiles.iter().enumerate() {
                if w == self.m.windows {
                    crate::window::empty_cell(ui, *tile);
                    break;
                }
                if press.is_some_and(|p| tile.contains(p)) {
                    self.m.active = w;
                }
                self.m.use_window(w);
                self.window(ui, tile.shrink(1.0), w, &mut drawn);
                let now = ui.input(|i| i.time);
                self.m.history.note(self.m.view, now);
                let id = ui.id().with(("close", w));
                if crate::window::close_button(ui, id, *tile) {
                    close = Some(w);
                }
            }
            self.m.use_window(self.m.active);
            if let Some(tile) = tiles.get(self.m.active) {
                ui.painter().rect_stroke(
                    *tile,
                    CornerRadius::ZERO,
                    Stroke::new(1.5_f32, p().cursor_b),
                    StrokeKind::Inside,
                );
            }
            if let Some(w) = close {
                self.m.close_window(w);
                self.drag = None;
                return;
            }
        }
        self.drop_signal(ui, rect, &drawn);
        self.m.use_window(self.m.active);
    }

    /// Where a signal dragged to `pos` goes, and the area to mark.
    fn drop_at(
        &self,
        d: &Dragged,
        pos: Pos2,
        area: Rect,
        drawn: &[Drawn],
    ) -> Option<(Drop, Rect)> {
        if !area.contains(pos) {
            return None;
        }
        // the right edge opens another window
        let n = self.m.windows;
        let edge = if n == 1 { area.width() * 0.12 } else { 36.0 };
        if n < Model::MAX_WINDOWS && pos.x > area.right() - edge {
            let tiles = crate::window::tiles(area, n + 1);
            return Some((Drop::Place(None, n), tiles[n]));
        }
        let Some(row) = drawn.iter().find(|r| r.rect.contains(pos)) else {
            let tiles = crate::window::tiles(area, n);
            let w = tiles.iter().position(|t| t.contains(pos))?;
            if w == n {
                return (n < Model::MAX_WINDOWS)
                    .then_some((Drop::Place(None, n), tiles[n]));
            }
            let mut mark = tiles[w];
            let below = drawn
                .iter()
                .filter(|r| r.window == w)
                .map(|r| r.rect.bottom())
                .fold(mark.top() + RULER_H, f32::max);
            mark.min.y = below.min(mark.bottom() - 4.0);
            return Some((Drop::Place(None, w), mark));
        };
        let j = row.lanes[0];
        let f = (pos.y - row.rect.top()) / row.rect.height();
        let panel = d.analog && self.m.can_merge(j) && !row.b;
        if panel && (0.15..=0.85).contains(&f) {
            let same = d.lane.is_some_and(|i| row.lanes.contains(&i));
            return (!same).then_some((Drop::Merge(j), row.rect));
        }
        if d.lane.is_some_and(|i| row.lanes == [i]) {
            return None;
        }
        let after = f > 0.5 || row.b;
        let y = if after {
            row.rect.bottom()
        } else {
            row.rect.top()
        };
        let line = Rect::from_x_y_ranges(row.rect.x_range(), y - 2.0..=y + 2.0);
        Some((Drop::Place(Some((j, after)), row.window), line))
    }

    /// A signal dragged over the waves: mark the place, drop it there.
    fn drop_signal(&mut self, ui: &egui::Ui, area: Rect, drawn: &[Drawn]) {
        let Some(d) = self.drag.take() else {
            return;
        };
        let pos = match crate::window::dragging(ui) {
            crate::window::Drag::Over(pos) => pos,
            crate::window::Drag::Dropped(pos) => {
                if let Some((to, _)) = self.drop_at(&d, pos, area, drawn) {
                    self.drop_on(&d, to);
                }
                return;
            }
            crate::window::Drag::Ended => return,
        };
        let to = self.drop_at(&d, pos, area, drawn);
        let what = to.map(|(to, _)| match to {
            Drop::Merge(j) => format!("merge with {}", self.m.lanes[j].name),
            Drop::Place(None, w) if w == self.m.windows => {
                "open a new window".into()
            }
            Drop::Place(_, w)
                if d.lane.is_none() && self.m.lane_in(&d.name, w).is_none() =>
            {
                "add here".into()
            }
            Drop::Place(..) => "move here".into(),
        });
        crate::window::show_drag(ui, pos, &d.name, what, to.map(|t| t.1));
        self.drag = Some(d);
    }

    fn drop_on(&mut self, d: &Dragged, to: Drop) {
        let known =
            |i: &usize| self.m.lanes.get(*i).is_some_and(|l| l.name == d.name);
        let i = match d.lane {
            Some(i) if known(&i) => i,
            Some(_) => return,
            // from the list: a lane in that window, besides those in others
            None => {
                let w = match to {
                    Drop::Merge(j) => self.m.lanes[j].window,
                    Drop::Place(_, w) => w,
                };
                match self.m.lane_in(&d.name, w) {
                    Some(i) => i,
                    None => {
                        self.m.active = w; // it may be a new one
                        if self.m.add_styled(
                            std::slice::from_ref(&d.name),
                            None,
                            "auto",
                        ) == 0
                        {
                            self.m.active = w.min(self.m.windows - 1);
                            return;
                        }
                        self.m.lanes.len() - 1
                    }
                }
            }
        };
        let at = match to {
            Drop::Merge(j) => self.m.merge(i, j),
            Drop::Place(next_to, w) => self.m.place(i, next_to, w),
        };
        self.m.selected = Some(at);
        self.m.active = self.m.lanes[at].window;
    }

    /// One window of waves: time ruler, names and lanes.
    fn window(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        window: usize,
        drawn: &mut Vec<Drawn>,
    ) {
        let rect = crate::window::heading(
            ui,
            rect,
            self.m.source.about(),
            self.m.windows,
        );
        let resp = ui.interact(
            rect,
            ui.id().with(("waves", window)),
            Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, p().bg);
        let rows = self.rows(window);
        // time is below analog panels, and above rows of only logic
        let analog = rows.iter().any(|r| self.is_panel(r));
        let (ruler, area) = if analog {
            let (a, b) =
                rect.split_top_bottom_at_y(rect.bottom() - TIME_AXIS_H);
            (b, a)
        } else {
            rect.split_top_bottom_at_y(rect.top() + RULER_H)
        };
        let heights = self.heights(&rows, area.height());
        let name_w = self.name_width(&rows, window, rect.width());
        // digital lanes start at the names, unless a panel needs its values
        let wave_x0 = rect.left() + name_w + if analog { AXIS_W } else { 0.0 };
        // more units in a panel than one: their axes go to the right
        let axes = rows
            .iter()
            .map(|r| match r {
                Row::Lanes(l) if self.is_panel(r) => {
                    let mut units = Units::default();
                    for i in l {
                        units.of(self.m.unit(&self.m.lanes[*i].name));
                    }
                    units.len()
                }
                _ => 1,
            })
            .max()
            .unwrap_or(1);
        let margin = if axes > 1 {
            AXIS_W * (axes - 1) as f32
        } else if self.m.windows > 1 {
            32.0 // the close button
        } else {
            8.0
        };
        let wave_w = (rect.right() - wave_x0 - margin).max(50.0);
        let end = self.m.end;
        let view = self.m.view;
        let from = view.from.max(0.0) as Zs;
        let to = (view.to.max(view.from + 1.0)) as Zs;

        // input: zoom (ctrl/cmd + wheel, pinch), pan (drag, horizontal wheel),
        // scroll lanes (vertical wheel), cursors (left/right click)
        let total_h: f32 = heights.iter().sum();
        let max_scroll = (total_h - area.height()).max(0.0);
        if let Some(pos) = resp.hover_pos() {
            let (zoom, scroll, modifiers) = ui.input(|i| {
                (i.zoom_delta(), i.smooth_scroll_delta, i.modifiers)
            });
            let t = view.x_to_t(pos.x, wave_x0, wave_w);
            if (zoom - 1.0).abs() > 1e-3 {
                self.m.view.zoom(1.0 / f64::from(zoom), t, end);
            } else if scroll != Vec2::ZERO {
                if modifiers.shift || scroll.x.abs() > scroll.y.abs() {
                    let dx = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                    self.m.view.pan(-f64::from(dx / wave_w), end);
                } else {
                    self.scroll[window] -= scroll.y;
                }
            }
        }
        let scroll = self.scroll[window].clamp(0.0, max_scroll);
        self.scroll[window] = scroll;
        // drag: left zooms to the dragged range (as in GTKWave); middle,
        // or Alt + left, pans
        let alt = ui.input(|i| i.modifiers.alt);
        if resp.drag_started_by(PointerButton::Primary) && !alt {
            self.drag_zoom = ui
                .input(|i| i.pointer.press_origin())
                .filter(|p| p.x >= wave_x0)
                .map(|p| view.x_to_t(p.x, wave_x0, wave_w));
        }
        if resp.dragged_by(PointerButton::Middle)
            || (resp.dragged_by(PointerButton::Primary) && alt)
        {
            self.drag_zoom = None;
            let dx = resp.drag_delta().x;
            if dx != 0.0 {
                self.m.view.pan(-f64::from(dx / wave_w), end);
            }
        }
        let zoom_band = match (self.drag_zoom, resp.interact_pointer_pos()) {
            (Some(t0), Some(pos)) => {
                let x0 = view.t_to_x(t0, wave_x0, wave_w);
                let x1 = pos.x.clamp(wave_x0, wave_x0 + wave_w);
                let t1 = view.x_to_t(x1, wave_x0, wave_w);
                Some((x0, x1, t0, t1))
            }
            _ => None,
        };
        if resp.drag_stopped() {
            if let Some((x0, x1, t0, t1)) = zoom_band
                && (x1 - x0).abs() >= 4.0
            {
                self.m.view.show(t0.max(0.0), t1.max(0.0), end);
            }
            self.drag_zoom = None;
        }

        // ruler and grid
        let span = (to - from).max(1);
        let step = tick_step(
            span,
            (wave_w / 110.0).max((wave_w / 60.0).min(5.0)).max(2.0) as u128,
        );
        let (unit, size) = axis_unit(step);
        painter.rect_filled(ruler, CornerRadius::ZERO, p().ruler);
        let (title, align, numbers_y) = if analog {
            painter.hline(
                wave_x0..=wave_x0 + wave_w,
                ruler.top(),
                Stroke::new(1.0_f32, p().dim),
            );
            (
                Pos2::new(wave_x0 + wave_w / 2.0, ruler.bottom() - 9.0),
                Align2::CENTER_CENTER,
                ruler.top() + 13.0,
            )
        } else {
            (
                Pos2::new(rect.left() + 8.0, ruler.center().y),
                Align2::LEFT_CENTER,
                ruler.center().y,
            )
        };
        painter.text(
            title,
            align,
            format!("time ({unit})"),
            FontId::monospace(12.0),
            p().dim,
        );
        let mut t = from.div_ceil(step) * step;
        while t <= to {
            let x = view.t_to_x(t as f64, wave_x0, wave_w);
            painter.line_segment(
                [Pos2::new(x, area.top()), Pos2::new(x, area.bottom())],
                Stroke::new(1.0_f32, p().grid),
            );
            if analog {
                painter.vline(
                    x,
                    ruler.top()..=ruler.top() + 5.0,
                    Stroke::new(1.0_f32, p().dim),
                );
            }
            let label = if t.is_multiple_of(size) {
                (t / size).to_string()
            } else {
                format!("{:.3}", t as f64 / size as f64)
            };
            painter.text(
                Pos2::new(x, numbers_y),
                Align2::CENTER_CENTER,
                label,
                FontId::monospace(11.0),
                p().text,
            );
            t += step;
        }

        // log markers: triangles on the ruler, a faint line for errors
        let mut marker_hover: Option<String> = None;
        let hover = resp.hover_pos();
        for k in self
            .m
            .markers
            .iter()
            .filter(|k| k.level >= self.ui.log_level)
        {
            let x = view.t_to_x(k.time as f64, wave_x0, wave_w);
            if x < wave_x0 || x > wave_x0 + wave_w {
                continue;
            }
            let c = level_color(k.level);
            if k.level >= Level::Error {
                painter.line_segment(
                    [Pos2::new(x, area.top()), Pos2::new(x, area.bottom())],
                    Stroke::new(1.0_f32, c.gamma_multiply(0.45)),
                );
            }
            // points at the waves
            let (tip, base) = if analog {
                (ruler.top(), ruler.top() + 9.0)
            } else {
                (ruler.bottom(), ruler.bottom() - 9.0)
            };
            painter.add(Shape::convex_polygon(
                vec![
                    Pos2::new(x - 5.0, base),
                    Pos2::new(x + 5.0, base),
                    Pos2::new(x, tip),
                ],
                c,
                Stroke::NONE,
            ));
            if let Some(h) = hover
                && ruler.y_range().contains(h.y)
                && (h.x - x).abs() <= 6.0
            {
                let line = format!("{}  {}", time_text(k.time), k.text);
                marker_hover = Some(match marker_hover {
                    Some(prev) => format!("{prev}\n{line}"),
                    None => line,
                });
            }
        }

        // rows
        let clip = area;
        let painter = painter.with_clip_rect(clip);
        let mut y = area.top() - scroll;
        let first_drawn = drawn.len();
        for (row, h) in rows.iter().zip(&heights) {
            let h = *h;
            if y + h >= clip.top() && y <= clip.bottom() {
                match row {
                    Row::Group(name) => {
                        let r = Rect::from_min_size(
                            Pos2::new(rect.left(), y),
                            Vec2::new(rect.width(), h),
                        );
                        painter.rect_filled(r, CornerRadius::ZERO, p().group);
                        let key = (window, name.clone());
                        let open = !self.collapsed.contains(&key);
                        painter.text(
                            Pos2::new(rect.left() + 6.0, y + h / 2.0),
                            Align2::LEFT_CENTER,
                            format!("{} {name}", if open { "⏷" } else { "⏵" }),
                            FontId::proportional(12.0),
                            p().text,
                        );
                        let hit = ui.interact(
                            r.intersect(clip),
                            ui.id().with(("group", window, name)),
                            Sense::click(),
                        );
                        if hit.clicked() {
                            if open {
                                self.collapsed.insert(key);
                            } else {
                                self.collapsed.remove(&key);
                            }
                        }
                    }
                    Row::Lanes(lanes) => {
                        let r = Rect::from_min_size(
                            Pos2::new(wave_x0, y),
                            Vec2::new(wave_w, h),
                        );
                        let scales =
                            self.draw_lanes(&painter, lanes, r, from, to);
                        for i in lanes {
                            self.draw_marks(&painter, *i, r);
                        }
                        self.lane_names(
                            ui,
                            &painter,
                            lanes,
                            Rect::from_min_size(
                                Pos2::new(rect.left(), y),
                                Vec2::new(name_w, h),
                            ),
                            clip,
                        );
                        drawn.push(Drawn {
                            rect: Rect::from_min_size(
                                Pos2::new(rect.left(), y),
                                Vec2::new(rect.width(), h),
                            )
                            .intersect(clip),
                            lanes: lanes.clone(),
                            scales,
                            b: false,
                            window,
                        });
                    }
                    Row::B(i) => {
                        let nr = Rect::from_min_size(
                            Pos2::new(rect.left(), y),
                            Vec2::new(name_w, h),
                        );
                        drawn.push(Drawn {
                            rect: Rect::from_min_size(
                                nr.min,
                                Vec2::new(rect.width(), h),
                            )
                            .intersect(clip),
                            lanes: vec![*i],
                            scales: Vec::new(),
                            b: true,
                            window,
                        });
                        painter.rect_filled(
                            nr,
                            CornerRadius::ZERO,
                            p().name_bg,
                        );
                        let lane = &self.m.lanes[*i];
                        let short =
                            lane.name.rsplit('.').next().unwrap_or(&lane.name);
                        painter.text(
                            Pos2::new(nr.left() + 18.0, nr.top() + 13.0),
                            Align2::LEFT_CENTER,
                            format!("B: {short}"),
                            FontId::monospace(11.0),
                            p().dim,
                        );
                        if let Some(a) = self.m.cursor_a
                            && let Some(bv) = self.m.b_value_text(*i, a)
                        {
                            let differs = bv != self.m.value_text(*i, a);
                            painter.text(
                                Pos2::new(nr.right() - 6.0, nr.top() + 13.0),
                                Align2::RIGHT_CENTER,
                                bv,
                                FontId::monospace(11.0),
                                if differs { p().diff } else { p().dim },
                            );
                        }
                        let r = Rect::from_min_size(
                            Pos2::new(wave_x0, y),
                            Vec2::new(wave_w, h),
                        );
                        if let Some(sig) = self
                            .m
                            .compare
                            .as_ref()
                            .and_then(|c| c.sigs.get(&lane.name))
                        {
                            let style = self.m.style(*i);
                            if style == Style::Analog {
                                let curve = Curve {
                                    sig,
                                    unit: self.m.unit(&lane.name),
                                    color: curve_color(lane.color)
                                        .gamma_multiply(0.55),
                                    width: 1.5,
                                };
                                self.draw_analog(
                                    &painter,
                                    &[curve],
                                    r,
                                    from,
                                    to,
                                );
                            } else {
                                let c = color(lane.color).gamma_multiply(0.55);
                                self.draw_sig(
                                    &painter, sig, style, c, r, from, to,
                                );
                            }
                        }
                        self.draw_marks(&painter, *i, r);
                    }
                }
                painter.line_segment(
                    [
                        Pos2::new(rect.left(), y + h),
                        Pos2::new(rect.right(), y + h),
                    ],
                    Stroke::new(1.0_f32, p().row_line),
                );
            }
            y += h;
        }
        // edges to drag, on top of the rows
        let mut edges: Vec<(usize, crate::window::Edge)> = Vec::new();
        let mut y = area.top() - scroll;
        let filled = self.filled(&rows);
        for (k, (row, h)) in rows.iter().zip(&heights).enumerate() {
            y += h;
            // the last row of a filled window ends with it
            if !matches!(row, Row::Lanes(_))
                || (filled && self.partner(&rows, k).is_none())
            {
                continue;
            }
            let r = Rect::from_min_max(
                Pos2::new(rect.left(), y - h),
                Pos2::new(rect.right(), y),
            );
            let id = ui.id().with(("edge", window, k));
            if let Some(e) = crate::window::edge(ui, id, r, clip) {
                edges.push((k, e));
            }
        }
        let id = ui.id().with(("names", window));
        if let Some(d) = crate::window::divider(ui, id, area, name_w) {
            let n = self.m.windows;
            self.m.name_widths.moved(window, n, d, &mut self.settings);
        }
        for (k, e) in edges {
            match e {
                crate::window::Edge::Moved(d) => {
                    self.move_edge(&rows, &heights, k, d);
                }
                crate::window::Edge::Reset => {
                    for r in &rows {
                        if let Row::Lanes(l) = r {
                            self.m.set_size(l, 1.0);
                        }
                    }
                }
            }
        }
        if rows.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                if self.m.lanes.is_empty() {
                    "double-click signals in the tree to add them"
                } else {
                    "drag signals here"
                },
                FontId::proportional(14.0),
                p().dim,
            );
        }

        // cursors: click sets A, Shift + click sets B (snapped to an edge
        // of the lane under the mouse, within 6 pixels); right click opens
        // the menu
        let snap_tol = view.span() / f64::from(wave_w) * 6.0;
        // the lane at a place; in a panel with several, the nearest curve
        let lane_at = |m: &Model, pos: Pos2| -> Option<usize> {
            let row = drawn[first_drawn..]
                .iter()
                .find(|r| !r.b && r.rect.contains(pos))?;
            let t = view.x_to_t(pos.x, wave_x0, wave_w).max(0.0) as Zs;
            let far = |i: usize, s: &Scale| {
                m.sigs
                    .get(&m.lanes[i].name)
                    .and_then(|sig| plot::value_at(sig, t))
                    .map_or(f32::INFINITY, |v| (s.y(v) - pos.y).abs())
            };
            row.lanes
                .iter()
                .zip(&row.scales)
                .min_by(|a, b| far(*a.0, a.1).total_cmp(&far(*b.0, b.1)))
                .map(|(i, _)| *i)
                .or(row.lanes.first().copied())
        };
        let click = |m: &Model, pos: Pos2| -> Option<Zs> {
            if pos.x < wave_x0 {
                return None;
            }
            let t = view.x_to_t(pos.x, wave_x0, wave_w).max(0.0);
            Some(
                lane_at(m, pos)
                    .and_then(|i| m.snap(i, t, snap_tol))
                    .unwrap_or(t.round() as Zs),
            )
        };
        // measurements and horizontal cursors, over the rows
        let axis = meters::Axis {
            x0: wave_x0,
            width: wave_w,
        };
        let over = ui.painter_at(area);
        let hits = meters::overlay(&over, &self.m, &drawn[first_drawn..], axis);
        let hovered = resp
            .hover_pos()
            .filter(|h| h.x >= wave_x0 && area.contains(*h));
        // a horizontal cursor is dragged, not the zoom
        if resp.drag_started_by(PointerButton::Primary)
            && !alt
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
            && let Some(Hit::Level(k)) = meters::hit(&hits, at)
        {
            self.drag_zoom = None;
            self.tool.drag = Some(k);
        }
        if let Some(k) = self.tool.drag {
            if resp.dragged_by(PointerButton::Primary)
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let rows = &drawn[first_drawn..];
                meters::drag_level(&mut self.m, rows, k, pos.y);
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            if ui.input(|i| !i.pointer.primary_down()) {
                self.tool.drag = None;
            }
        } else if let Some(h) = hovered
            && let Some(Hit::Level(_)) = meters::hit(&hits, h)
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        let mut cannot: Option<String> = None;
        if self.tool.kind.is_some()
            && self.drag_zoom.is_none()
            && self.tool.drag.is_none()
            && let Some(h) = hovered
            && let Some(i) = lane_at(&self.m, h)
        {
            let t = view.x_to_t(h.x, wave_x0, wave_w).max(0.0) as Zs;
            let rows = &drawn[first_drawn..];
            let tol = snap_tol as Zs;
            cannot = self
                .tool
                .preview(&over, &self.m, rows, axis, i, t, tol)
                .err();
        }
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let more = ui.input(|i| i.modifiers.command);
            let shift = ui.input(|i| i.modifiers.shift);
            if self.tool.kind.is_some()
                && !more
                && !shift
                && pos.x >= wave_x0
                && area.contains(pos)
            {
                let t = view.x_to_t(pos.x, wave_x0, wave_w).max(0.0) as Zs;
                if let Some(i) = lane_at(&self.m, pos)
                    && let Err(e) =
                        self.tool.click(&mut self.m, i, t, snap_tol as Zs)
                {
                    self.status = e;
                }
            } else if let Some(t) = click(&self.m, pos).filter(|_| !more) {
                if shift {
                    self.m.cursor_b = Some(t);
                } else {
                    self.m.cursor_a = Some(t);
                }
            }
            if let Some(i) = lane_at(&self.m, pos) {
                self.m.select(i, more);
            }
        }
        if resp.secondary_clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let lane = lane_at(&self.m, pos);
            self.menu_at = click(&self.m, pos).map(|t| (t, lane));
            self.menu_hit = meters::hit(&hits, pos);
            self.menu_value = lane.and_then(|i| {
                let row = drawn[first_drawn..]
                    .iter()
                    .find(|r| !r.b && r.rect.contains(pos))?;
                let k = row.lanes.iter().position(|l| *l == i)?;
                let v = row.scales.get(k)?.value(pos.y);
                Some((self.m.lanes[i].name.clone(), v))
            });
        }
        resp.context_menu(|ui| self.wave_menu(ui));
        // not through `time (us)`
        let line_end = if analog { area.bottom() } else { rect.bottom() };
        for (cur, c, tag) in [
            (self.m.cursor_a, p().cursor_a, "A"),
            (self.m.cursor_b, p().cursor_b, "B"),
        ] {
            if let Some(t) = cur {
                let x = view.t_to_x(t as f64, wave_x0, wave_w);
                if x >= wave_x0 && x <= wave_x0 + wave_w {
                    let p = ui.painter_at(rect);
                    p.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, line_end)],
                        Stroke::new(1.5_f32, c),
                    );
                    p.text(
                        Pos2::new(x + 3.0, rect.top() + 2.0),
                        Align2::LEFT_TOP,
                        tag,
                        FontId::monospace(11.0),
                        c,
                    );
                }
            }
        }
        if let Some((x0, x1, t0, t1)) = zoom_band {
            let band =
                Rect::from_x_y_ranges(x0.min(x1)..=x0.max(x1), rect.y_range());
            let p = ui.painter_at(rect);
            let c = crate::theme::p().selected;
            p.rect_filled(band, CornerRadius::ZERO, c.gamma_multiply(0.35));
            for x in [x0, x1] {
                p.line_segment(
                    [Pos2::new(x, band.top()), Pos2::new(x, band.bottom())],
                    Stroke::new(1.0_f32, crate::theme::p().text),
                );
            }
            p.text(
                Pos2::new(band.center().x, area.top() + 4.0),
                Align2::CENTER_TOP,
                format!("zoom to {}", time_text((t1 - t0).abs() as Zs)),
                FontId::proportional(12.0),
                crate::theme::p().text,
            );
        }
        if let Some(lv) = &self.live {
            let x = view.t_to_x(lv.now() as f64, wave_x0, wave_w);
            if x >= wave_x0 && x <= wave_x0 + wave_w {
                let p = ui.painter_at(rect);
                let c = crate::theme::p().now;
                p.line_segment(
                    [Pos2::new(x, rect.top()), Pos2::new(x, line_end)],
                    Stroke::new(1.0_f32, c.gamma_multiply(0.7)),
                );
                p.text(
                    Pos2::new(x - 3.0, rect.top() + 2.0),
                    Align2::RIGHT_TOP,
                    "now",
                    FontId::monospace(11.0),
                    c,
                );
            }
        }
        if let Some(text) = marker_hover.or(cannot) {
            resp.on_hover_text_at_pointer(text);
        } else if self.tool.kind.is_some() {
            // the measurement is drawn
        } else if let Some(pos) = resp.hover_pos()
            && pos.x >= wave_x0
        {
            let t = view.x_to_t(pos.x, wave_x0, wave_w).max(0.0);
            resp.on_hover_text_at_pointer(time_text(t.round() as Zs));
        }
    }

    /// How wide lane `i` wants the name column: its name and its value.
    fn name_need(&self, i: usize) -> f32 {
        let name = &self.m.lanes[i].name;
        let label = name.strip_prefix("TOP.").unwrap_or(name);
        let value = self.value_chars.get(name).copied().unwrap_or(0);
        label.chars().count() as f32 * 7.3 + value as f32 * 6.7 + 30.0
    }

    /// The width of the name column in a window `width` wide: as dragged,
    /// else what the names and values need.
    fn name_width(&mut self, rows: &[Row], window: usize, width: f32) -> f32 {
        let at = self.m.cursor_a.unwrap_or(self.m.view.from.max(0.0) as Zs);
        let mut need: f32 = 0.0;
        for r in rows {
            let lanes = match r {
                Row::Lanes(l) => l.as_slice(),
                Row::B(i) => std::slice::from_ref(i),
                Row::Group(_) => continue,
            };
            for i in lanes {
                // room for a value like -535.6 mV
                let least = if self.m.style(*i) == Style::Analog {
                    9
                } else {
                    1
                };
                let mut n =
                    self.m.value_text(*i, at).chars().count().max(least);
                if let Some(b) = self.m.b_value_text(*i, at) {
                    n = n.max(b.chars().count());
                }
                let name = &self.m.lanes[*i].name;
                match self.value_chars.get_mut(name) {
                    Some(old) => *old = n.max(*old),
                    None => {
                        self.value_chars.insert(name.clone(), n);
                    }
                }
                need = need.max(self.name_need(*i));
            }
        }
        let least = crate::window::MIN_NAMES;
        match self.m.name_widths.get(window, self.settings.prefs.names) {
            Some(w) => f32::from(w).min(width * 0.6).max(least),
            None => need.min(width * 0.35).min(360.0).max(least),
        }
    }

    /// The name column of a row: every lane's name, its value at cursor A
    /// and its menu. A name can be dragged.
    fn lane_names(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        lanes: &[usize],
        r: Rect,
        clip: Rect,
    ) {
        let clip = clip.intersect(r);
        let painter = &painter.with_clip_rect(clip);
        // in a narrow column the values go below the names
        let two_lines = lanes.iter().any(|i| {
            self.m.style(*i) == Style::Analog && self.name_need(*i) > r.width()
        });
        for (k, i) in lanes.iter().enumerate() {
            let i = *i;
            let analog = self.m.style(i) == Style::Analog;
            let area = if lanes.len() == 1 {
                r
            } else {
                let h = if two_lines { 2.0 * NAME_H } else { NAME_H };
                Rect::from_min_size(
                    Pos2::new(r.left(), r.top() + 4.0 + k as f32 * h),
                    Vec2::new(r.width(), h),
                )
            };
            if self.m.is_marked(i) {
                painter.rect_filled(area, CornerRadius::ZERO, p().selected);
            }
            let y = if lanes.len() == 1 {
                area.top() + 13.0
            } else {
                area.top() + NAME_H / 2.0
            };
            let lane = &self.m.lanes[i];
            let c = if analog {
                curve_color(lane.color)
            } else {
                color(lane.color)
            };
            let mut room = r.width() - 14.0;
            // a long value leaves room for some of the name
            let most = if two_lines { room } else { room - 40.0 } / 6.7;
            let value = self
                .m
                .cursor_a
                .map(|a| clip_end(self.m.value_text(i, a), most as usize));
            if let Some(v) = value.as_ref().filter(|_| !two_lines) {
                room -= v.chars().count() as f32 * 6.7 + 6.0;
            }
            let label = lane.name.strip_prefix("TOP.").unwrap_or(&lane.name);
            painter.text(
                Pos2::new(r.left() + 8.0, y),
                Align2::LEFT_CENTER,
                clip_start(label, ((room / 7.3) as usize).max(3)),
                FontId::monospace(12.0),
                c,
            );
            if let Some(v) = value {
                painter.text(
                    Pos2::new(
                        r.right() - 6.0,
                        if two_lines { y + NAME_H - 2.0 } else { y },
                    ),
                    Align2::RIGHT_CENTER,
                    v,
                    FontId::monospace(11.0),
                    p().cursor_a,
                );
            }
            let hit = ui.interact(
                area.intersect(clip),
                ui.id().with(("lane", i)),
                Sense::click_and_drag(),
            );
            if hit.clicked() {
                self.m.select(i, ui.input(|i| i.modifiers.command));
            }
            if hit.drag_started_by(PointerButton::Primary) {
                self.m.select(i, false);
                self.drag = Some(Dragged {
                    name: self.m.lanes[i].name.clone(),
                    lane: Some(i),
                    analog: self.m.can_merge(i),
                });
            }
            hit.context_menu(|ui| self.lane_menu(ui, i));
        }
    }

    /// A lane's right-click menu (on its name, or on its waves).
    fn lane_menu(&mut self, ui: &mut egui::Ui, i: usize) {
        if i >= self.m.lanes.len() {
            ui.close(); // removed while the menu was open
            return;
        }
        ui.label(egui::RichText::new(&self.m.lanes[i].name).strong());
        ui.separator();
        self.calc_menu(ui, i);
        ui.separator();
        ui.label("Show as");
        for s in ["auto", "hex", "dec", "bin", "analog", "digital"] {
            if ui.radio(self.m.lanes[i].style == s, s).clicked() {
                self.m.lanes[i].style = s.to_string();
                ui.close();
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            for c in 0..PALETTE_LEN {
                let (rr, cr) =
                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                let shown = if self.m.style(i) == Style::Analog {
                    curve_color(c)
                } else {
                    color(c)
                };
                ui.painter().rect_filled(rr, CornerRadius::same(3), shown);
                if cr.clicked() {
                    self.m.lanes[i].color = c;
                }
            }
        });
        ui.separator();
        if self.m.can_merge(i) {
            if let Some(j) = self.m.analog_above(i)
                && ui.button("Merge with the panel above").clicked()
            {
                self.m.merge(i, j);
                ui.close();
                return;
            }
            if self.m.panel_of(i).len() > 1
                && ui.button("Move to its own panel").clicked()
            {
                self.m.split(i);
                ui.close();
                return;
            }
        }
        let here = self.m.lanes[i].window;
        let n = self.m.windows;
        let mut to = None;
        if n > 1 {
            ui.menu_button("Move to window", |ui| {
                for w in (0..n).filter(|w| *w != here) {
                    if ui.button(format!("{}", w + 1)).clicked() {
                        to = Some(w);
                    }
                }
            });
        }
        if n < Model::MAX_WINDOWS && ui.button("Move to a new window").clicked()
        {
            to = Some(n);
        }
        if let Some(w) = to {
            self.m.place(i, None, w);
            ui.close();
            return;
        }
        ui.separator();
        if ui.button("Move up").clicked() {
            self.m.move_lane(i, true);
            ui.close();
        }
        if ui.button("Move down").clicked() {
            self.m.move_lane(i, false);
            ui.close();
        }
        if i > 0 && ui.button("Group with the lane above").clicked() {
            let g = self.m.lanes[i - 1]
                .group
                .clone()
                .unwrap_or_else(|| "group".into());
            self.m.lanes[i - 1].group = Some(g.clone());
            self.m.lanes[i].group = Some(g);
            ui.close();
        }
        if self.m.lanes[i].group.is_some() && ui.button("Ungroup").clicked() {
            self.m.lanes[i].group = None;
            ui.close();
        }
        if ui.button("Remove").clicked() {
            self.m.remove(i);
            ui.close();
            return;
        }
        if let Some(lv) = self.live.as_mut() {
            let name = self.m.lanes[i].name.clone();
            lv.lane_menu(ui, &name, &self.m);
        }
    }

    /// The Calculator's part of a lane's right-click menu.
    fn calc_menu(&mut self, ui: &mut egui::Ui, i: usize) {
        let name = self.m.lanes[i].name.clone();
        let chosen: Vec<String> =
            self.m.chosen().into_iter().map(str::to_string).collect();
        // the first two chosen, if this is one of them
        if let [a, b, ..] = chosen.as_slice()
            && chosen.contains(&name)
        {
            let (x, y) =
                (crate::calculator::operand(a), crate::calculator::operand(b));
            ui.menu_button("Two signals", |ui| {
                for op in ["-", "+", "*", "/"] {
                    let f = format!("{x} {op} {y}");
                    if ui.button(&f).clicked() {
                        self.calc.text.clone_from(&f);
                        self.calc.show = true;
                        self.calc.plot(&mut self.m, "", &f);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button(format!("Delay from {x} to {y}")).clicked() {
                    self.calc.measure(&mut self.m, "delay", &[a, b]);
                    ui.close();
                }
                if ui.button(format!("X-Y plot: {y} over {x}")).clicked() {
                    self.versus.open(a, &chosen[1..]);
                    ui.close();
                }
                if ui
                    .button(format!("Join {} signals to a bus", chosen.len()))
                    .on_hover_text("The first one selected is the top bit")
                    .clicked()
                {
                    let all: Vec<String> = chosen
                        .iter()
                        .map(|n| crate::calculator::operand(n))
                        .collect();
                    self.convert(&format!("bus({})", all.join(", ")));
                    ui.close();
                }
            });
        }
        ui.menu_button("Measure", |ui| {
            for (label, f) in crate::calculator::MEASURES {
                if ui.button(*label).clicked() {
                    self.calc.measure(&mut self.m, f, &[&name]);
                    ui.close();
                }
            }
        });
        if ui.button("Spectrum").clicked() {
            self.spectrum.open(&name);
            ui.close();
        }
        if ui.button("Eye diagram and jitter").clicked() {
            self.eye.open(&name);
            ui.close();
        }
        if ui.button("X-Y plot over this signal").clicked() {
            self.versus.open(&name, &[]);
            ui.close();
        }
        let analog =
            self.m.sigs.get(&name).map(rsvsim_wave::convert::is_analog);
        if let Some(analog) = analog {
            let of = crate::calculator::operand(&name);
            ui.menu_button("Convert", |ui| {
                let list: &[(&str, String)] = if analog {
                    &[
                        ("To 0 and 1", format!("logic({of})")),
                        ("To a bus of 8 bits", self.quantized(&name, &of)),
                    ]
                } else {
                    &[(
                        "To an analog signal, 0 to 1 V",
                        format!("dac({of}, 0, 1)"),
                    )]
                };
                for (label, f) in list {
                    if ui
                        .button(*label)
                        .on_hover_text(format!(
                            "{f}\nTo change it: right-click the new signal > \
                             Edit formula"
                        ))
                        .clicked()
                    {
                        self.convert(f);
                        ui.close();
                    }
                }
            });
        }
        if ui.button("Send to Calculator").clicked() {
            let at = Calculator::caret(ui.ctx());
            self.calc.insert_signal(&name, at);
            ui.close();
        }
        if let Some(text) = self.m.lanes[i].expr.clone()
            && ui.button("Edit formula").clicked()
        {
            self.calc.edit(&name, &text);
            ui.close();
        }
    }

    /// Draw a converted signal; the calculator shows what is wrong.
    fn convert(&mut self, formula: &str) {
        self.calc.text = formula.to_string();
        self.calc.plot(&mut self.m, "", formula);
        self.calc.show |= self.calc.answer().is_err();
    }

    /// `adc()` over the signal's own range.
    fn quantized(&self, name: &str, of: &str) -> String {
        let (lo, hi) = self
            .m
            .sigs
            .get(name)
            .into_iter()
            .flat_map(|s| s.changes.iter().filter_map(|(_, v)| v.as_f64()))
            .filter(|y| y.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), y| {
                (a.min(y), b.max(y))
            });
        let short = |v: f64| {
            let r: f64 = format!("{v:.3e}").parse().unwrap_or(v);
            rsvsim_wave::expr::Num::Real(r).to_string()
        };
        format!("adc({of}, 8, {}, {})", short(lo), short(hi))
    }

    /// Draw a row's lanes; an analog panel returns each lane's scale.
    fn draw_lanes(
        &self,
        painter: &egui::Painter,
        lanes: &[usize],
        r: Rect,
        from: Zs,
        to: Zs,
    ) -> Vec<Scale> {
        let style = self.m.style(lanes[0]);
        if style != Style::Analog {
            let lane = &self.m.lanes[lanes[0]];
            if let Some(sig) = self.m.sigs.get(&lane.name) {
                let c = color(lane.color);
                self.draw_sig(painter, sig, style, c, r, from, to);
            }
            return Vec::new();
        }
        let curves: Vec<Curve> = lanes
            .iter()
            .filter_map(|i| {
                let lane = &self.m.lanes[*i];
                let selected = self.m.is_marked(*i) && lanes.len() > 1;
                Some(Curve {
                    sig: self.m.sigs.get(&lane.name)?,
                    unit: self.m.unit(&lane.name),
                    color: curve_color(lane.color),
                    width: if selected { 2.5 } else { 1.5 },
                })
            })
            .collect();
        self.draw_analog(painter, &curves, r, from, to)
    }

    /// Curves in one analog panel, with values and a grid. Curves of the same
    /// unit share an axis; other units than the first (a current with a
    /// voltage) have theirs at the right.
    fn draw_analog(
        &self,
        painter: &egui::Painter,
        curves: &[Curve],
        r: Rect,
        from: Zs,
        to: Zs,
    ) -> Vec<Scale> {
        let view = self.m.view;
        let x_of = |t: Zs| view.t_to_x(t as f64, r.left(), r.width());
        let inside = painter.with_clip_rect(painter.clip_rect().intersect(r));
        let (top, bot) = (r.top() + 9.0, r.bottom() - 9.0);
        let mut units = Units::default();
        let axis: Vec<usize> =
            curves.iter().map(|c| units.of(c.unit)).collect();
        let points: Vec<Vec<(Zs, f64)>> = curves
            .iter()
            .map(|c| plot::curve(c.sig, from, to))
            .collect();
        let mut scales = vec![
            Scale {
                lo: 0.0,
                hi: 1.0,
                top,
                bot,
            };
            units.len()
        ];
        for (side, scale) in scales.iter_mut().enumerate() {
            let Some((lo, hi)) = plot::value_range(
                axis.iter()
                    .zip(&points)
                    .filter(|(a, _)| **a == side)
                    .flat_map(|(_, p)| p),
            ) else {
                continue;
            };
            let n = ((bot - top) / 40.0).clamp(2.0, 12.0) as usize;
            let (lo, hi, ticks) = y_axis(lo, hi, n);
            (scale.lo, scale.hi) = (lo, hi);
            let mut mine =
                curves.iter().zip(&axis).filter(|(_, a)| **a == side);
            let first = mine.next().map(|(c, _)| c);
            let unit = first.map_or("", |c| c.unit);
            // with several axes, one that has a single curve gets its colour
            let ink = match first {
                Some(c) if units.len() > 1 && mine.next().is_none() => c.color,
                _ => p().dim,
            };
            let x_axis = r.right() + AXIS_W * (side.max(1) - 1) as f32;
            if side > 0 {
                painter.vline(
                    x_axis,
                    r.y_range(),
                    Stroke::new(1.0_f32, p().grid),
                );
            }
            for v in &ticks {
                let y = scale.y(*v);
                let (x, align) = if side == 0 {
                    inside.line_segment(
                        [Pos2::new(r.left(), y), Pos2::new(r.right(), y)],
                        Stroke::new(1.0_f32, p().grid_minor),
                    );
                    (r.left() - 5.0, Align2::RIGHT_CENTER)
                } else {
                    (x_axis + 5.0, Align2::LEFT_CENTER)
                };
                painter.text(
                    Pos2::new(x, y),
                    align,
                    tick_text(*v, &ticks, unit),
                    FontId::monospace(10.0),
                    ink,
                );
            }
        }
        painter.line_segment(
            [r.left_top(), r.left_bottom()],
            Stroke::new(1.0_f32, p().grid),
        );
        for ((c, pts), a) in curves.iter().zip(&points).zip(&axis) {
            let scale = scales[*a];
            let pts = pts
                .iter()
                .map(|(t, v)| Pos2::new(x_of(*t), scale.y(*v)))
                .collect();
            inside.add(Shape::line(thin(pts), Stroke::new(c.width, c.color)));
        }
        // a dot where a cursor crosses a curve
        for t in [self.m.cursor_a, self.m.cursor_b].into_iter().flatten() {
            for (c, a) in curves.iter().zip(&axis) {
                if let Some(v) = plot::value_at(c.sig, t) {
                    inside.circle_filled(
                        Pos2::new(x_of(t), scales[*a].y(v)),
                        3.5,
                        c.color,
                    );
                }
            }
        }
        axis.iter().map(|a| scales[*a]).collect()
    }

    /// Differences with the compared file (red shading) and glitches (red
    /// boxes with a tick below) over lane `i`'s area `r`.
    fn draw_marks(&self, painter: &egui::Painter, i: usize, r: Rect) {
        let name = &self.m.lanes[i].name;
        let view = self.m.view;
        let x_of = |t: Zs| {
            view.t_to_x(t as f64, r.left(), r.width())
                .clamp(r.left(), r.right())
        };
        if let Some(d) = self.m.compare.as_ref().and_then(|c| c.diffs.get(name))
        {
            for (a, b) in d {
                let (xa, xb) = (x_of(*a), x_of(*b));
                if xb > r.left() && xa < r.right() {
                    let rr = Rect::from_min_max(
                        Pos2::new(xa, r.top() + 1.0),
                        Pos2::new(xb.max(xa + 2.0), r.bottom() - 1.0),
                    );
                    painter.rect_filled(
                        rr,
                        CornerRadius::ZERO,
                        p().diff.gamma_multiply(0.22),
                    );
                    painter.line_segment(
                        [
                            Pos2::new(xa, r.bottom() - 2.0),
                            Pos2::new(xb.max(xa + 2.0), r.bottom() - 2.0),
                        ],
                        Stroke::new(2.0_f32, p().diff),
                    );
                }
            }
        }
        if let Some(g) = self.m.glitches.get(name) {
            for (a, b) in g {
                let (xa, xb) = (x_of(*a), x_of(*b));
                if xb >= r.left() && xa <= r.right() {
                    let rr = Rect::from_min_max(
                        Pos2::new(xa - 2.0, r.top() + 1.0),
                        Pos2::new(xb.max(xa) + 2.0, r.bottom() - 1.0),
                    );
                    painter.rect_stroke(
                        rr,
                        CornerRadius::ZERO,
                        Stroke::new(1.5_f32, p().diff),
                        StrokeKind::Outside,
                    );
                    let cx = (xa + xb) / 2.0;
                    painter.add(Shape::convex_polygon(
                        vec![
                            Pos2::new(cx, r.bottom() - 6.0),
                            Pos2::new(cx - 4.0, r.bottom()),
                            Pos2::new(cx + 4.0, r.bottom()),
                        ],
                        p().diff,
                        Stroke::NONE,
                    ));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_sig(
        &self,
        painter: &egui::Painter,
        sig: &Sig,
        style: Style,
        c: Color32,
        r: Rect,
        from: Zs,
        to: Zs,
    ) {
        let view = self.m.view;
        let x_of = |t: Zs| {
            view.t_to_x(t as f64, r.left(), r.width())
                .clamp(r.left(), r.right())
        };
        let segs = segments(sig, from, to);
        let (top, bot) = (r.top() + 4.0, r.bottom() - 4.0);
        match style {
            Style::Digital => {
                let mut last: Option<f32> = None;
                let mut dense: Option<(f32, f32)> = None;
                let flush = |d: &mut Option<(f32, f32)>| {
                    if let Some((a, b)) = d.take() {
                        painter.rect_filled(
                            Rect::from_min_max(
                                Pos2::new(a, top),
                                Pos2::new(b.max(a + 1.0), bot),
                            ),
                            CornerRadius::ZERO,
                            c.gamma_multiply(0.5),
                        );
                    }
                };
                for (t0, t1, v) in &segs {
                    let (x0, x1) = (x_of(*t0), x_of(*t1));
                    if x1 - x0 < 1.0 {
                        dense = Some(dense.map_or((x0, x1), |(a, _)| (a, x1)));
                        last = None;
                        continue;
                    }
                    flush(&mut dense);
                    let bit = match v {
                        Some(Val::Bits(b)) => b.chars().last().unwrap_or('x'),
                        Some(Val::Real(x)) => {
                            if *x != 0.0 {
                                '1'
                            } else {
                                '0'
                            }
                        }
                        _ => '?',
                    };
                    match bit {
                        '1' | '0' => {
                            let yy = if bit == '1' { top } else { bot };
                            if let Some(py) = last
                                && (py - yy).abs() > 0.1
                            {
                                painter.line_segment(
                                    [Pos2::new(x0, py), Pos2::new(x0, yy)],
                                    Stroke::new(1.5_f32, c),
                                );
                            }
                            painter.line_segment(
                                [Pos2::new(x0, yy), Pos2::new(x1, yy)],
                                Stroke::new(1.5_f32, c),
                            );
                            last = Some(yy);
                        }
                        b => {
                            let col = if matches!(b, 'z' | 'Z') {
                                p().z
                            } else {
                                p().x
                            };
                            let rr = Rect::from_min_max(
                                Pos2::new(x0, top),
                                Pos2::new(x1, bot),
                            );
                            painter.rect_filled(
                                rr,
                                CornerRadius::ZERO,
                                col.gamma_multiply(0.25),
                            );
                            painter.rect_stroke(
                                rr,
                                CornerRadius::ZERO,
                                Stroke::new(1.0_f32, col),
                                StrokeKind::Inside,
                            );
                            last = None;
                        }
                    }
                }
                flush(&mut dense);
            }
            _ => {
                let mid = (top + bot) / 2.0;
                let mut dense: Option<(f32, f32)> = None;
                for (t0, t1, v) in &segs {
                    let (x0, x1) = (x_of(*t0), x_of(*t1));
                    if x1 - x0 < 2.0 {
                        dense = Some(dense.map_or((x0, x1), |(a, _)| (a, x1)));
                        continue;
                    }
                    if let Some((a, b)) = dense.take() {
                        painter.rect_filled(
                            Rect::from_min_max(
                                Pos2::new(a, top),
                                Pos2::new(b.max(a + 1.0), bot),
                            ),
                            CornerRadius::ZERO,
                            c.gamma_multiply(0.5),
                        );
                    }
                    let Some(v) = v else { continue };
                    let unknown =
                        matches!(v, Val::Bits(_)) && v.as_u128().is_none();
                    let col = if unknown { p().x } else { c };
                    let e = 3.0f32.min((x1 - x0) / 2.0);
                    let pts = vec![
                        Pos2::new(x0, mid),
                        Pos2::new(x0 + e, top),
                        Pos2::new(x1 - e, top),
                        Pos2::new(x1, mid),
                        Pos2::new(x1 - e, bot),
                        Pos2::new(x0 + e, bot),
                    ];
                    painter.add(Shape::convex_polygon(
                        pts,
                        col.gamma_multiply(0.18),
                        Stroke::new(1.0_f32, col),
                    ));
                    let text = radix_text(v, style);
                    let w = text.chars().count() as f32 * 7.0 + 8.0;
                    if w < x1 - x0 {
                        painter.text(
                            Pos2::new((x0 + x1) / 2.0, mid),
                            Align2::CENTER_CENTER,
                            text,
                            FontId::monospace(11.0),
                            p().text,
                        );
                    }
                }
                if let Some((a, b)) = dense {
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(a, top),
                            Pos2::new(b.max(a + 1.0), bot),
                        ),
                        CornerRadius::ZERO,
                        c.gamma_multiply(0.5),
                    );
                }
            }
        }
    }
}

enum Row {
    Group(String),
    /// A lane, or the lanes of a shared analog panel.
    Lanes(Vec<usize>),
    /// The compared file's signal for lane `i`.
    B(usize),
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn freq_text(hz: f64) -> String {
    for (u, s) in [("GHz", 1e9), ("MHz", 1e6), ("kHz", 1e3)] {
        if hz >= s {
            return format!("{:.4} {u}", hz / s).replace(".0000", "");
        }
    }
    format!("{hz:.4} Hz")
}

/// At most four points per pixel column (first, min, max, last).
pub(crate) fn thin(pts: Vec<Pos2>) -> Vec<Pos2> {
    if pts.len() < 4000 {
        return pts;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < pts.len() {
        let col = pts[i].x.floor();
        let mut j = i;
        while j < pts.len() && pts[j].x.floor() == col {
            j += 1;
        }
        let run = &pts[i..j];
        let (mut lo, mut hi) = (0, 0);
        for (k, p) in run.iter().enumerate() {
            if p.y < run[lo].y {
                lo = k;
            }
            if p.y > run[hi].y {
                hi = k;
            }
        }
        // in the order they come: going back would thicken the line
        let (a, b) = (lo.min(hi), lo.max(hi));
        out.extend([run[0], run[a], run[b], run[run.len() - 1]]);
        i = j;
    }
    out
}

/// What a click in the signal tree asks for.
enum TreeAct {
    Add {
        names: Vec<String>,
        group: Option<String>,
        style: &'static str,
    },
    Remove(String),
    Select(String),
    Drag(String),
    Copy(String),
}

/// State the tree needs while it is drawn.
struct TreeCtx<'a> {
    filter: &'a str,
    selected: Option<&'a str>,
    shown: &'a HashSet<String>,
    acts: Vec<TreeAct>,
}

fn scope_ui(
    ui: &mut egui::Ui,
    scope: &Scope,
    path: &str,
    depth: usize,
    t: &mut TreeCtx,
    live: &mut Option<crate::liveview::LiveView>,
    m: &Model,
) {
    for (name, child) in &scope.scopes {
        if !child.matches(t.filter) {
            continue;
        }
        let full = if path.is_empty() {
            name.clone()
        } else {
            format!("{path}.{name}")
        };
        let header = egui::CollapsingHeader::new(name)
            .id_salt(&full)
            .default_open(depth < 2 || !t.filter.is_empty())
            .show(ui, |ui| scope_ui(ui, child, &full, depth + 1, t, live, m));
        header.header_response.context_menu(|ui| {
            ui.label(
                egui::RichText::new(full.strip_prefix("TOP.").unwrap_or(&full))
                    .strong(),
            );
            ui.separator();
            if ui.button("Add all signals (as a group)").clicked() {
                t.acts.push(TreeAct::Add {
                    names: child.all_signals(),
                    group: Some(name.clone()),
                    style: "auto",
                });
                ui.close();
            }
            if ui.button("Copy name").clicked() {
                t.acts.push(TreeAct::Copy(full.clone()));
                ui.close();
            }
        });
        if header.header_response.double_clicked() {
            t.acts.push(TreeAct::Add {
                names: child.all_signals(),
                group: Some(name.clone()),
                style: "auto",
            });
        }
    }
    for (local, full) in &scope.signals {
        if !t.filter.is_empty() && !contains_ci(full, t.filter) {
            continue;
        }
        let shown = t.shown.contains(full);
        let mut text = egui::RichText::new(format!("〰 {local}"));
        if shown {
            text = text.strong();
        }
        let r = ui.selectable_label(t.selected == Some(full.as_str()), text);
        if r.clicked() {
            t.acts.push(TreeAct::Select(full.clone()));
        }
        if r.interact(Sense::drag()).drag_started() {
            t.acts.push(TreeAct::Drag(full.clone()));
        }
        if r.double_clicked() {
            t.acts.push(TreeAct::Add {
                names: vec![full.clone()],
                group: None,
                style: "auto",
            });
        }
        let r = r.on_hover_text(if shown {
            format!("{full} (shown)")
        } else {
            full.clone()
        });
        r.context_menu(|ui| {
            t.acts.push(TreeAct::Select(full.clone()));
            ui.label(
                egui::RichText::new(full.strip_prefix("TOP.").unwrap_or(full))
                    .strong(),
            );
            ui.separator();
            let add_text = if shown {
                "Add to the framed window"
            } else {
                "Add to the waves"
            };
            if ui.button(add_text).clicked() {
                t.acts.push(TreeAct::Add {
                    names: vec![full.clone()],
                    group: None,
                    style: "auto",
                });
                ui.close();
            }
            ui.menu_button("Add as", |ui| {
                for style in ["hex", "dec", "bin", "analog", "digital"] {
                    if ui.button(style).clicked() {
                        t.acts.push(TreeAct::Add {
                            names: vec![full.clone()],
                            group: None,
                            style,
                        });
                        ui.close();
                    }
                }
            });
            if shown && ui.button("Remove from the waves").clicked() {
                t.acts.push(TreeAct::Remove(full.clone()));
                ui.close();
            }
            ui.separator();
            if ui.button("Copy name").clicked() {
                t.acts.push(TreeAct::Copy(full.clone()));
                ui.close();
            }
            if let Some(lv) = live.as_mut() {
                lv.lane_menu(ui, full, m);
            }
        });
    }
}

/// The part of the run to export.
fn export_times(m: &Model, o: &crate::export::Opts) -> (f64, f64) {
    use crate::export::Range;
    match o.range {
        Range::View => (m.view.from, m.view.to),
        Range::All => (0.0, m.end as f64),
        Range::Cursors => match (m.cursor_a, m.cursor_b) {
            (Some(a), Some(b)) => (a.min(b) as f64, a.max(b) as f64),
            _ => (m.view.from, m.view.to),
        },
    }
}

/// The framed window's signals as numbers.
pub fn export_data(
    m: &Model,
    o: &crate::export::Opts,
    format: rsvsim_wave::data::Format,
) -> Result<String, String> {
    use rsvsim_wave::data;
    let mut seen = HashSet::new();
    let sigs: Vec<Sig> = m
        .lanes
        .iter()
        .filter(|l| l.window == m.active && seen.insert(&l.name))
        .filter_map(|l| m.sigs.get(&l.name).cloned())
        .collect();
    if sigs.is_empty() {
        return Err("nothing to export: add signals first".into());
    }
    let (from, to) = export_times(m, o);
    let from = from.max(0.0) as Zs;
    let range = (from, (to.max(0.0) as Zs).min(m.end).max(from));
    match format {
        data::Format::Csv => data::csv(&sigs, range, None),
        data::Format::Pwl => {
            data::pwl(&sigs, range, o.levels()?).map(|(text, _)| text)
        }
    }
}

/// The framed window's lanes as an SVG plot.
pub fn export_svg(
    m: &Model,
    o: &crate::export::Opts,
) -> Result<String, String> {
    let (from, to) = export_times(m, o);
    let marks: Vec<(Zs, String)> = if o.cursors {
        [(m.cursor_a, "A"), (m.cursor_b, "B")]
            .into_iter()
            .filter_map(|(t, l)| Some((t?, l.to_string())))
            .collect()
    } else {
        Vec::new()
    };
    m.export_range(Some(m.active), (from, to), o.width, &o.title, &marks)
}

/// The screen area `rect` (points) as a PNG, with macOS `screencapture`.
fn grab_screen(
    rect: Option<egui::Rect>,
    path: &std::path::Path,
) -> Result<(), String> {
    let r = rect.ok_or("the window's position is unknown")?;
    if !cfg!(target_os = "macos") {
        return Err("screenshots of a separate window need macOS".into());
    }
    let area = format!(
        "{},{},{},{}",
        r.min.x.round(),
        r.min.y.round(),
        r.width().round(),
        r.height().round()
    );
    let ok = std::process::Command::new("screencapture")
        .args(["-x", "-o", "-R", &area])
        .arg(path)
        .status()
        .map_err(|e| format!("screencapture: {e}"))?
        .success();
    if ok && path.exists() {
        Ok(())
    } else {
        Err("screencapture failed (screen recording permission?)".into())
    }
}

/// Write an SVG plot to `path` in the format of its extension.
pub fn write_export(
    svg: &str,
    path: &std::path::Path,
    sheet: rsvsim_wave::vector::Sheet,
) -> Result<(), String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = rsvsim_wave::vector::encode(svg, &ext, sheet)?;
    std::fs::write(path, bytes)
        .map_err(|e| format!("can't write {}: {e}", path.display()))
}

fn save_png(
    img: &egui::ColorImage,
    path: &std::path::Path,
) -> Result<(), String> {
    std::fs::write(path, png(img)?)
        .map_err(|e| format!("can't write {}: {e}", path.display()))
}

pub fn png(img: &egui::ColorImage) -> Result<Vec<u8>, String> {
    use resvg::tiny_skia::{IntSize, Pixmap};
    let [w, h] = img.size;
    let mut data = Vec::with_capacity(w * h * 4);
    for p in &img.pixels {
        data.extend_from_slice(&[p.r(), p.g(), p.b(), p.a()]);
    }
    let size =
        IntSize::from_wh(w as u32, h as u32).ok_or("empty screenshot")?;
    let pix = Pixmap::from_vec(data, size).ok_or("bad screenshot size")?;
    pix.encode_png()
        .map_err(|e| format!("can't encode the screenshot: {e}"))
}

impl Page for App {
    fn chrome(&mut self) -> Chrome<'_> {
        Chrome {
            settings: &mut self.settings,
            shot: &mut self.shot,
            native: &mut self.native,
            help: &mut self.help_open,
            about: &mut self.about_open,
        }
    }

    fn asks(&mut self) -> Vec<Ask> {
        std::mem::take(&mut self.asks)
    }

    fn say(&mut self, text: String) {
        self.status = text;
    }

    fn menu(&mut self, c: crate::native_menu::Cmd, ctx: &egui::Context) {
        self.run_cmd(c, ctx);
    }

    fn menu_state(&self, c: crate::native_menu::Cmd) -> (bool, bool) {
        (self.enabled(c), self.checked(c))
    }

    fn filter(&mut self) -> &mut String {
        &mut self.filter
    }

    fn hint(&self) -> &'static str {
        "double-click or drag adds a signal; right-click for more"
    }

    fn signals(&mut self, ui: &mut egui::Ui) {
        self.tree(ui);
    }

    fn frame(&mut self, ctx: &egui::Context, mut nav: Option<&mut Nav>) {
        crate::icon::settle(ctx);
        self.settings.frame(ctx);
        self.m.history.note(self.m.view, ctx.input(|i| i.time));
        if self.shot.quit && self.shot.path.is_some() {
            let key = match self.shot.target.as_str() {
                "debug" => Some("rsvsim-debug-panel"),
                "analysis" => Some("rsvsim-analysis"),
                "calculator" => Some("rsvsim-calculator"),
                "spectrum" => Some("rsvsim-spectrum"),
                "eye" => Some("rsvsim-eye"),
                "xy" => Some("rsvsim-xy"),
                "help" => Some("rsvsim-help"),
                "settings" => Some("rsvsim-settings"),
                "export" => Some("rsvsim-export"),
                "about" => Some("rsvsim-about"),
                _ => None,
            };
            self.about_open |= self.shot.target == "about";
            crate::window::set_solo(ctx, key);
        }
        if let Some(lv) = self.live.as_mut() {
            if lv.tick(&mut self.m) {
                ctx.request_repaint();
            }
            // keep reading the debugger's output
            ctx.request_repaint_after(std::time::Duration::from_millis(
                if lv.live.busy { 30 } else { 250 },
            ));
            lv.keys(ctx);
        }
        self.shortcuts(ctx);
        self.keys(ctx);
        // row 1: the menu bar (at the top of the screen on macOS); row 2:
        // the header and view buttons
        let kind = if self.live.is_some() {
            crate::native_menu::Kind::Live
        } else {
            crate::native_menu::Kind::Waves
        };
        if self.native.active(ctx, kind) {
            for c in self.native.activated() {
                self.run_cmd(c, ctx);
            }
            let mut native = std::mem::take(&mut self.native);
            let typing = crate::native_menu::typing(ctx);
            native.sync(&|c| self.checked(c), &|c| self.enabled(c), typing);
            self.native = native;
        } else {
            egui::TopBottomPanel::top("menubar").show(ctx, |ui| {
                egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
            });
        }
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| self.toolbar(ui));
        if let Some(lv) = self.live.as_mut() {
            egui::TopBottomPanel::top("debugbar")
                .show(ctx, |ui| lv.bar(ui, &mut self.m));
        }
        egui::TopBottomPanel::bottom("status")
            .show(ctx, |ui| self.status_bar(ui));
        if let Some(lv) = self.live.as_mut() {
            if lv.popped {
                // the debug panel in a window of its own; closing it docks
                // it back
                let mut open = true;
                let (m, shot, status) =
                    (&mut self.m, &mut self.shot, &mut self.status);
                crate::window::host(
                    ctx,
                    "rsvsim-debug-panel",
                    &format!("Debug {} — rsvsim vision", lv.live.state.top),
                    [900.0, 340.0],
                    &mut open,
                    crate::window::PANEL,
                    |ui| {
                        lv.panel(ui, m);
                        lv.keys(ui.ctx());
                        if let Some(msg) = shot.step(ui.ctx(), "debug") {
                            *status = msg;
                        }
                    },
                );
                if !open {
                    lv.popped = false;
                }
            } else {
                egui::TopBottomPanel::bottom("live")
                    .resizable(true)
                    .default_height(240.0)
                    .min_height(120.0)
                    .show(ctx, |ui| lv.panel(ui, &mut self.m));
            }
        }
        if self.m.values && !self.no_file() {
            egui::TopBottomPanel::bottom("values")
                .resizable(true)
                .default_height(150.0)
                .min_height(70.0)
                .show(ctx, |ui| {
                    if let Some(text) = meters::table(ui, &mut self.m) {
                        self.status = text;
                    }
                });
        }
        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(260.0)
            .min_width(160.0)
            .show(ctx, |ui| {
                crate::tabs::side(ui, nav.as_deref_mut(), self);
            });
        if let Some(nav) = nav {
            nav.bar(ctx);
        }
        if self.ui.show && self.analysis_popped {
            let mut open = true;
            crate::window::host(
                ctx,
                "rsvsim-analysis",
                "Analysis — rsvsim vision",
                [360.0, 640.0],
                &mut open,
                crate::window::PANEL,
                |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.analysis(ui));
                    if let Some(msg) = self.shot.step(ui.ctx(), "analysis") {
                        self.status = msg;
                    }
                },
            );
            if !open {
                self.analysis_popped = false;
            }
        }
        if self.ui.show && !self.analysis_popped {
            egui::SidePanel::right("analysis")
                .resizable(true)
                .default_width(300.0)
                .min_width(220.0)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.max_rect().width());
                    self.analysis(ui);
                });
        }
        if self.calc.show && self.calc.popped {
            let mut open = true;
            crate::window::host(
                ctx,
                "rsvsim-calculator",
                "Calculator — rsvsim vision",
                [380.0, 560.0],
                &mut open,
                crate::window::PANEL,
                |ui| {
                    self.calc.ui(ui, &mut self.m);
                    if let Some(msg) = self.shot.step(ui.ctx(), "calculator") {
                        self.status = msg;
                    }
                },
            );
            if !open {
                self.calc.popped = false;
            }
        }
        if self.calc.show && !self.calc.popped {
            egui::SidePanel::right("calculator")
                .resizable(true)
                .default_width(320.0)
                .min_width(260.0)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.max_rect().width());
                    self.calc.ui(ui, &mut self.m);
                });
        }
        // a closed panel keeps no result
        if !self.spectrum.show {
            self.spectrum.reset();
        }
        if !self.eye.show {
            self.eye.reset();
        }
        if !self.versus.show {
            self.versus.release();
            self.m.hold(&[]);
        }
        if self.spectrum.show && self.spectrum.popped {
            let mut open = true;
            crate::window::host(
                ctx,
                "rsvsim-spectrum",
                "Spectrum — rsvsim vision",
                [820.0, 680.0],
                &mut open,
                crate::window::PANEL,
                |ui| {
                    self.spectrum.ui(ui, &mut self.m);
                    if let Some(msg) = self.shot.step(ui.ctx(), "spectrum") {
                        self.status = msg;
                    }
                },
            );
            if !open {
                self.spectrum.popped = false;
            }
        }
        if self.spectrum.show && !self.spectrum.popped {
            egui::SidePanel::right("spectrum")
                .resizable(true)
                .default_width(420.0)
                .min_width(300.0)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.max_rect().width());
                    self.spectrum.ui(ui, &mut self.m);
                });
        }
        if self.eye.show && self.eye.popped {
            let mut open = true;
            crate::window::host(
                ctx,
                "rsvsim-eye",
                "Eye diagram — rsvsim vision",
                [760.0, 800.0],
                &mut open,
                crate::window::PANEL,
                |ui| {
                    self.eye.ui(ui, &mut self.m);
                    if let Some(msg) = self.shot.step(ui.ctx(), "eye") {
                        self.status = msg;
                    }
                },
            );
            if !open {
                self.eye.popped = false;
            }
        }
        if self.eye.show && !self.eye.popped {
            egui::SidePanel::right("eye")
                .resizable(true)
                .default_width(420.0)
                .min_width(300.0)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.max_rect().width());
                    self.eye.ui(ui, &mut self.m);
                });
        }
        if self.versus.show && self.versus.popped {
            let mut open = true;
            crate::window::host(
                ctx,
                "rsvsim-xy",
                "X-Y plot — rsvsim vision",
                [720.0, 720.0],
                &mut open,
                crate::window::PANEL,
                |ui| {
                    self.versus.ui(ui, &mut self.m);
                    if let Some(msg) = self.shot.step(ui.ctx(), "xy") {
                        self.status = msg;
                    }
                },
            );
            if !open {
                self.versus.popped = false;
            }
        }
        if self.versus.show && !self.versus.popped {
            egui::SidePanel::right("xy")
                .resizable(true)
                .default_width(420.0)
                .min_width(300.0)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.max_rect().width());
                    self.versus.ui(ui, &mut self.m);
                });
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(
            ctx,
            |ui| {
                if self.no_file() {
                    self.welcome(ui);
                } else {
                    self.waves(ui);
                }
            },
        );
        let sections: Vec<&crate::help::Section> = if self.live.is_some() {
            vec![
                &crate::help::LIVE,
                &crate::help::CONSOLE,
                &crate::help::MOUSE,
                &crate::help::KEYS,
                &crate::help::LANES,
                &crate::help::MEASURE,
                &crate::help::CALCULATOR,
                &crate::help::SPECTRUM,
                &crate::help::EYE,
                &crate::help::VERSUS,
                &crate::help::ANALYSIS,
                &crate::help::FILES,
            ]
        } else {
            vec![
                &crate::help::MOUSE,
                &crate::help::KEYS,
                &crate::help::LANES,
                &crate::help::FILES,
                &crate::help::MEASURE,
                &crate::help::CALCULATOR,
                &crate::help::SPECTRUM,
                &crate::help::EYE,
                &crate::help::VERSUS,
                &crate::help::ANALYSIS,
                &crate::help::LIVE,
            ]
        };
        let shot = &mut self.shot;
        let mut msg = None;
        crate::help::help_window(
            ctx,
            &mut self.help_open,
            &sections,
            &mut |c| {
                msg = msg.take().or(shot.step(c, "help"));
            },
        );
        crate::help::about_window(ctx, &mut self.about_open, &mut |c| {
            msg = msg.take().or(shot.step(c, "about"));
        });
        self.settings.window(ctx, &mut |c| {
            msg = msg.take().or(shot.step(c, "settings"));
        });
        let mut shot = std::mem::replace(&mut self.shot, Shot::none());
        self.export_window(ctx, &mut |c| {
            msg = msg.take().or(shot.step(c, "export"));
        });
        self.shot = shot;
        if let Some(m) = msg {
            self.status = m;
        }
        if let Some(msg) = self.shot.step(ctx, "main") {
            self.status = msg;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, RawInput};
    use rsvsim_wave::Source;

    const NS: Zs = 1_000_000_000_000;

    fn app() -> App {
        let sigs = rsvsim_wave::csv::parse(
            "time_ns,a\n0,0\n10,1\n20,0\n30,1\n40,0\n50,1\n60,0\n70,1\n",
            NS,
        )
        .unwrap();
        let mut m = Model::new(Source::Samples {
            about: None,
            path: "t.csv".into(),
            sigs,
        });
        m.add(&["a".to_string()], None);
        App::new(
            m,
            Start {
                screenshot: None,
                messages: Vec::new(),
                help: false,
                shot_window: None,
                pop: Vec::new(),
                settings: crate::settings::Settings::new(
                    Default::default(),
                    Ok(String::new()),
                ),
            },
        )
    }

    #[test]
    fn starts_empty_and_asks_for_a_file() {
        use crate::native_menu::Cmd;
        let mut a = app();
        a.m = Model::new(Source::Samples {
            about: None,
            path: Default::default(),
            sigs: Vec::new(),
        });
        assert!(a.no_file());
        assert!(a.enabled(Cmd::Open));
        assert!(!a.enabled(Cmd::SaveSession) && !a.enabled(Cmd::Export));
        a.run_cmd(Cmd::Open, &egui::Context::default());
        assert_eq!(a.asks(), [Ask::Open]);
    }

    /// Run frames of the waveform area, one per batch of events.
    fn drive(a: &mut App, mods: Modifiers, batches: Vec<Vec<Event>>) {
        let ctx = egui::Context::default();
        for (n, events) in batches.into_iter().enumerate() {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1000.0, 500.0),
                )),
                time: Some(n as f64 * 0.05),
                events,
                modifiers: mods,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| a.waves(ui));
                a.m.history.note(a.m.view, ctx.input(|i| i.time));
            });
        }
    }

    fn drag(
        button: PointerButton,
        mods: Modifiers,
        x0: f32,
        x1: f32,
    ) -> Vec<Vec<Event>> {
        let at = |x: f32| Pos2::new(x, 200.0);
        let mut b = vec![vec![Event::PointerMoved(at(x0))]];
        b.push(vec![Event::PointerButton {
            pos: at(x0),
            button,
            pressed: true,
            modifiers: mods,
        }]);
        for k in 1..=10 {
            let x = x0 + (x1 - x0) * k as f32 / 10.0;
            b.push(vec![Event::PointerMoved(at(x))]);
        }
        b.push(vec![Event::PointerButton {
            pos: at(x1),
            button,
            pressed: false,
            modifiers: mods,
        }]);
        b.push(vec![]);
        b
    }

    #[test]
    fn drag_zooms_and_b_goes_back() {
        let mut a = app();
        drive(&mut a, Modifiers::NONE, vec![vec![]]);
        let full = a.m.view;
        drive(
            &mut a,
            Modifiers::NONE,
            drag(PointerButton::Primary, Modifiers::NONE, 400.0, 700.0),
        );
        let v = a.m.view;
        assert!(v.span() < full.span() * 0.6, "{full:?} -> {v:?}");
        assert!(v.from > full.from, "{v:?}");
        // a drag is not a click: cursor A stays unset
        assert_eq!(a.m.cursor_a, None);
        a.zoom_back();
        assert_eq!(a.m.view, full);
    }

    /// The pointer goes from one place to another with the button down, in
    /// the main window with its toolbar (drawn at the top, 1000 wide).
    fn drive_toolbar(a: &mut App, batches: Vec<Vec<Event>>) -> Rect {
        let ctx = egui::Context::default();
        let mut bar = Rect::NOTHING;
        for (n, events) in batches.into_iter().enumerate() {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1500.0, 500.0),
                )),
                time: Some(n as f64 * 0.5),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    bar = ui.max_rect();
                    a.toolbar(ui);
                });
            });
        }
        bar
    }

    #[test]
    fn the_overview_chooses_the_visible_part() {
        let mut a = app();
        let bar = drive_toolbar(&mut a, vec![vec![]]);
        let w = crate::overview::MAX_W;
        let left = bar.right() - 4.0 - w;
        let at = |f: f32| Pos2::new(left + w * f, bar.top() + 8.0);
        let full = a.m.view;
        let part = |a: &App| {
            let v = a.m.view;
            (v.from / full.to, v.to / full.to)
        };
        let near = |(a, b): (f64, f64), (c, d): (f64, f64)| {
            (a - c).abs() < 0.02 && (b - d).abs() < 0.02
        };
        let go = |a: &mut App, x: f32, y: f32| {
            let mut b = drag_from(at(x), at(y));
            b.insert(1, vec![]);
            drive_toolbar(a, b);
        };
        // the left edge, the right edge, then the frame itself
        go(&mut a, 0.0, 0.5);
        assert!(near(part(&a), (0.5, 1.0)), "{:?}", part(&a));
        go(&mut a, 1.0, 0.75);
        assert!(near(part(&a), (0.5, 0.75)), "{:?}", part(&a));
        go(&mut a, 0.6, 0.2);
        assert!(near(part(&a), (0.1, 0.35)), "{:?}", part(&a));
        // it stops at the ends, and an edge does not pass the other
        go(&mut a, 0.2, 1.0);
        assert!(near(part(&a), (0.75, 1.0)), "{:?}", part(&a));
        go(&mut a, 1.0, 0.1);
        assert!(near(part(&a), (0.75, 0.75)), "{:?}", part(&a));
        assert!(a.m.view.to > a.m.view.from);
        // a click beside the frame brings it there
        a.m.view.show(0.0, full.to * 0.2, a.m.end);
        go(&mut a, 0.6, 0.6);
        assert!(near(part(&a), (0.5, 0.7)), "{:?}", part(&a));
    }

    #[test]
    fn the_name_column_fits_and_can_be_dragged() {
        let mut a = analog_app(&["v(a)", "v(b)"]);
        let width = |a: &mut App| {
            let rows = a.rows(0);
            a.name_width(&rows, 0, 984.0)
        };
        let fit = width(&mut a);
        // the name and a value like -535.6 mV, not much more
        assert!((110.0..135.0).contains(&fit), "{fit}");
        let line = |w: f32| Pos2::new(8.0 + w, 100.0);
        drive(&mut a, Modifiers::NONE, drag_from(line(fit), line(200.0)));
        assert!((width(&mut a) - 200.0).abs() < 1.0);
        assert_eq!(a.m.view, a.m.fit());
        drive(&mut a, Modifiers::NONE, drag_from(line(200.0), line(5.0)));
        assert_eq!(width(&mut a), crate::window::MIN_NAMES);
        let fit_it = crate::window::Divider::Fit;
        a.m.name_widths.moved(0, 1, fit_it, &mut a.settings);
        assert_eq!(width(&mut a), fit);
        // a long name does not take the plot's place
        a.m.lanes[0].name = "x".repeat(200);
        assert!(width(&mut a) <= 984.0 * 0.35);
    }

    #[test]
    fn each_window_has_its_own_cursors() {
        let mut a = analog_app(&["v(a)", "v(b)"]);
        a.m.windows = 2;
        a.m.lanes[1].window = 1;
        let click = |x: f32, modifiers: Modifiers| {
            let pos = Pos2::new(x, 200.0);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            };
            vec![
                vec![Event::PointerMoved(pos)],
                vec![button(true)],
                vec![button(false)],
                vec![],
            ]
        };
        drive(&mut a, Modifiers::NONE, click(300.0, Modifiers::NONE));
        let left = a.m.cursor_a;
        assert!(left.is_some() && a.m.active == 0);
        // the right window has none until it is clicked
        drive(&mut a, Modifiers::SHIFT, click(900.0, Modifiers::SHIFT));
        assert_eq!((a.m.active, a.m.cursor_a), (1, None));
        let right = a.m.cursor_b;
        assert!(right.is_some());
        let all = |a: &App| -> Vec<(Option<Zs>, Option<Zs>)> {
            let time = |t: Option<f64>| t.map(|t| t as Zs);
            let mut panes = a.m.session().panes;
            panes.truncate(a.m.windows);
            panes
                .iter()
                .map(|p| (time(p.cursor_a), time(p.cursor_b)))
                .collect()
        };
        let want = [(left, None), (None, right)];
        assert_eq!(all(&a), want);
        // a session and a reload keep them
        let text = toml::to_string(&a.m.session()).unwrap();
        let s: crate::model::Session = toml::from_str(&text).unwrap();
        a.m.apply(&s);
        assert_eq!(all(&a), want);
        assert_eq!((a.m.active, a.m.cursor_b), (1, right));
        // one from before had the same in all windows
        let old = crate::model::Session {
            cursor_a: left.map(|t| t as f64),
            cursor_b: None,
            panes: Vec::new(),
            ..s
        };
        a.m.apply(&old);
        assert_eq!(all(&a), [(left, None), (left, None)]);
        // a closed window's go with it
        a.m.apply(&crate::model::Session {
            panes: vec![
                crate::model::Pane {
                    cursor_a: Some(5.0),
                    ..Default::default()
                },
                crate::model::Pane {
                    cursor_a: Some(6.0),
                    ..Default::default()
                },
            ],
            ..old
        });
        a.m.close_window(1);
        assert_eq!((a.m.cursor_a, a.m.windows), (Some(5), 1));
        // while debugging A is the current time everywhere
        a.m.looks.shared = true;
        a.m.add_window();
        assert_eq!(all(&a), [(Some(5), None), (Some(5), None)]);
    }

    #[test]
    fn each_window_has_its_own_zoom_and_drawing() {
        use crate::native_menu::Cmd;
        let mut a = analog_app(&["v(a)", "v(b)", "v(c)", "bit"]);
        a.m.windows = 2;
        a.m.lanes[2].window = 1;
        a.m.lanes[3].window = 1;
        let full = a.m.fit();
        let views = |a: &mut App| {
            let at = a.m.active;
            let v = [0, 1].map(|w| {
                a.m.use_window(w);
                a.m.view
            });
            a.m.use_window(at);
            v
        };
        // a wheel over the right window zooms that one, framed or not
        let over = Pos2::new(900.0, 200.0);
        let events = vec![
            vec![Event::PointerMoved(over)],
            vec![Event::Zoom(2.0)],
            vec![],
        ];
        drive(&mut a, Modifiers::NONE, events);
        let v = views(&mut a);
        assert_eq!((a.m.active, v[0]), (0, full));
        assert!(v[1].span() < full.span() * 0.6);
        // the toolbar's Fit is for the framed one
        a.run_cmd(Cmd::ZoomIn, &egui::Context::default());
        a.run_cmd(Cmd::PlotsAnalog, &egui::Context::default());
        a.run_cmd(Cmd::Merge, &egui::Context::default());
        let zoomed = views(&mut a);
        assert!(zoomed[0].span() < full.span());
        assert_eq!(zoomed[1], v[1]);
        assert_eq!(shown(&a, 0), [vec!["v(a)", "v(b)"]]);
        assert_eq!(shown(&a, 1), [vec!["v(c)"], vec!["bit"]]);
        // `bit` is not analog in the right window
        assert_ne!(a.m.style(3), Style::Analog);
        // zoom back is per window too
        a.m.active = 1;
        a.m.use_window(1);
        a.zoom_back();
        let back = views(&mut a);
        assert_eq!(back, [zoomed[0], full]);
        // reloading and sessions keep both
        let s = a.m.session();
        a.m.apply(&s);
        assert_eq!(views(&mut a), back);
        // a new window shows everything
        a.m.add_window();
        assert_eq!((a.m.view, a.m.plots), (full, Plots::Auto));
        // the export is of the framed window
        a.m.active = 0;
        a.m.use_window(0);
        let svg = |w| a.m.export_range(w, (0.0, 1e12), 800, "", &[]);
        let labels = |t: String| (t.contains("v(a)"), t.contains("v(c)"));
        assert_eq!(labels(svg(Some(0)).unwrap()), (true, false));
        assert_eq!(labels(svg(None).unwrap()), (true, true));
    }

    #[test]
    fn each_window_has_its_own_name_column() {
        let mut a = analog_app(&["v(a)", "v(b)"]);
        a.m.windows = 2;
        a.m.lanes[1].window = 1;
        let width = |a: &mut App, w: usize| {
            let rows = a.rows(w);
            a.name_width(&rows, w, 490.0)
        };
        let fit = width(&mut a, 0);
        let line = |w: f32| Pos2::new(8.0 + w, 100.0);
        drive(&mut a, Modifiers::NONE, drag_from(line(fit), line(200.0)));
        // the frame of a window is a point wide
        assert!((width(&mut a, 0) - 200.0).abs() < 2.0);
        assert_eq!(width(&mut a, 1), fit);
        // a new window starts with the last width; moving its line leaves
        // the others
        a.m.add_window();
        assert!((width(&mut a, 2) - 200.0).abs() < 2.0);
        let to = crate::window::Divider::Width(90.0);
        a.m.name_widths.moved(2, 3, to, &mut a.settings);
        let all = |a: &mut App| [0, 1, 2].map(|w| width(a, w));
        let now = all(&mut a);
        assert!((now[0] - 200.0).abs() < 2.0);
        assert_eq!(now[1..], [fit, 90.0]);
        // sessions keep them; a closed window takes its width along
        let s = a.m.session();
        let s: crate::model::Session =
            toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        a.m.apply(&s);
        assert_eq!(all(&mut a), now);
        a.m.close_window(1);
        assert_eq!(width(&mut a, 1), 90.0);
    }

    #[test]
    fn a_heading_names_the_analysis_above_the_plots() {
        let texts = |a: &mut App| {
            let ctx = egui::Context::default();
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1000.0, 500.0),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| a.waves(ui));
            });
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => {
                        Some((t.galley.text().to_string(), t.pos.y))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut a = analog_app(&["v(a)"]);
        let y = |t: &[(String, f32)], what: &str| {
            t.iter().find(|t| t.0 == what).map(|t| t.1)
        };
        let before = y(&texts(&mut a), "v(a)").expect("the name");
        let head = "Transient analysis @2025-12-25 10:31:02";
        if let Source::Samples { about, .. } = &mut a.m.source {
            *about = Some(head.into());
        }
        a.m.windows = 2; // each window has one
        let t = texts(&mut a);
        assert_eq!(t.iter().filter(|t| t.0 == head).count(), 2);
        let name = y(&t, "v(a)").expect("the name");
        assert!(name >= before + crate::window::HEADING_H);
        assert!(y(&t, head).expect("the heading") < 8.0 + 24.0);
    }

    #[test]
    fn time_is_below_analog_panels_and_above_logic() {
        let axis = |mut a: App| {
            let ctx = egui::Context::default();
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        Vec2::new(1000.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| a.waves(ui));
                },
            );
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t)
                        if t.galley.text().starts_with("time (") =>
                    {
                        Some(t.pos.y)
                    }
                    _ => None,
                })
                .expect("a time axis")
        };
        assert!(axis(analog_app(&["v(a)", "bit"])) > 460.0);
        assert!(axis(analog_app(&["bit"])) < 34.0);
    }

    fn click(
        button: PointerButton,
        mods: Modifiers,
        x: f32,
    ) -> Vec<Vec<Event>> {
        // the first lane: below the panel margin and the ruler
        let at = Pos2::new(x, 8.0 + RULER_H + ROW_H / 2.0);
        let ev = |pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: mods,
        };
        vec![
            vec![Event::PointerMoved(at)],
            vec![ev(true)],
            vec![ev(false)],
            vec![],
        ]
    }

    #[test]
    fn shift_click_is_b_and_right_click_opens_the_menu() {
        let mut a = app();
        drive(
            &mut a,
            Modifiers::NONE,
            click(PointerButton::Primary, Modifiers::NONE, 500.0),
        );
        assert!(a.m.cursor_a.is_some());
        assert_eq!(a.m.cursor_b, None);
        drive(
            &mut a,
            Modifiers::SHIFT,
            click(PointerButton::Primary, Modifiers::SHIFT, 700.0),
        );
        assert!(
            a.m.cursor_b > a.m.cursor_a,
            "{:?} {:?}",
            a.m.cursor_a,
            a.m.cursor_b
        );
        let b = a.m.cursor_b;
        let mut a2 = app();
        drive(
            &mut a2,
            Modifiers::NONE,
            click(PointerButton::Secondary, Modifiers::NONE, 600.0),
        );
        assert_eq!(a2.m.cursor_b, None);
        let (t, lane) = a2.menu_at.expect("menu position");
        assert!(t > 0);
        assert_eq!(lane, Some(0));
        assert!(b.is_some());
    }

    #[test]
    fn middle_and_alt_drag_pan() {
        for (button, mods) in [
            (PointerButton::Middle, Modifiers::NONE),
            (PointerButton::Primary, Modifiers::ALT),
        ] {
            let mut a = app();
            a.m.view.show(20.0 * NS as f64, 40.0 * NS as f64, a.m.end);
            let before = a.m.view;
            drive(&mut a, mods, drag(button, mods, 600.0, 450.0));
            let v = a.m.view;
            assert!((v.span() - before.span()).abs() < 1.0, "{v:?}");
            assert!(v.from > before.from, "{before:?} -> {v:?}");
        }
    }

    /// Three voltages, a current and a bit; signals as given, in order.
    fn analog_app(names: &[&str]) -> App {
        let mut a = app();
        let mut sigs = rsvsim_wave::csv::parse(
            "time_ns,v(a),v(b),v(c),i(d)\n0,0,1,2,0\n10,1,2,3,0.001\n\
             20,0,1,2,0\n70,1,2,3,0.001\n",
            NS,
        )
        .unwrap();
        sigs.push(Sig {
            name: "bit".into(),
            changes: vec![
                (0, Val::Bits("0".into())),
                (5 * NS, Val::Bits("1".into())),
            ]
            .into(),
            linear: false,
        });
        a.m = Model::new(Source::Samples {
            about: None,
            path: "t.csv".into(),
            sigs,
        });
        let names: Vec<String> =
            names.iter().map(|n| (*n).to_string()).collect();
        a.m.add(&names, None);
        assert_eq!(a.m.lanes.len(), names.len());
        a
    }

    fn drag_from(from: Pos2, to: Pos2) -> Vec<Vec<Event>> {
        let ev = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut b = vec![vec![Event::PointerMoved(from)], vec![ev(from, true)]];
        for k in 1..=5 {
            b.push(vec![Event::PointerMoved(from.lerp(to, k as f32 / 5.0))]);
        }
        b.extend([vec![ev(to, false)], vec![]]);
        b
    }

    fn shown(a: &App, window: usize) -> Vec<Vec<&str>> {
        a.m.blocks(window)
            .iter()
            .map(|b| b.iter().map(|i| a.m.lanes[*i].name.as_str()).collect())
            .collect()
    }

    #[test]
    fn analog_panels_fill_the_window() {
        let a = analog_app(&["v(a)", "bit", "v(b)"]);
        let rows = a.rows(0);
        assert_eq!(a.heights(&rows, 626.0), [300.0, ROW_H, 300.0]);
        // too low: panels keep a readable height and the window scrolls
        assert_eq!(a.heights(&rows, 100.0), [ANALOG_H, ROW_H, ANALOG_H]);
        let one = analog_app(&["v(a)"]);
        assert_eq!(one.heights(&one.rows(0), 600.0), [600.0]);
    }

    #[test]
    fn plots_switch() {
        let mut a = analog_app(&["v(a)", "bit"]);
        a.m.plots = Plots::Digital;
        assert_eq!(a.heights(&a.rows(0), 600.0), [ANALOG_H, ROW_H]);
        a.m.plots = Plots::Analog;
        assert_eq!(a.heights(&a.rows(0), 600.0), [300.0, 300.0]);
        // a lane's own format wins
        a.m.lanes[1].style = "digital".into();
        assert_eq!(a.heights(&a.rows(0), 600.0), [574.0, ROW_H]);
        drive(&mut a, Modifiers::NONE, vec![vec![]]);
    }

    #[test]
    fn dragging_a_name_merges_moves_and_opens_a_window() {
        // rows at y = 8..454: three panels, about 149 high
        let mut a = analog_app(&["v(a)", "v(b)", "v(c)"]);
        let name = |row: f32| Pos2::new(60.0, 8.0 + 149.0 * row + 13.0);
        let wave = |row: f32| Pos2::new(500.0, 8.0 + 149.0 * (row + 0.5));
        let go = |a: &mut App, from, to| {
            drive(a, Modifiers::NONE, drag_from(from, to));
            assert!(a.drag.is_none());
        };
        // the third onto the first
        go(&mut a, name(2.0), wave(0.0));
        assert_eq!(shown(&a, 0), [vec!["v(a)", "v(c)"], vec!["v(b)"]]);
        // dropping on the waves neither zoomed nor set a cursor
        assert_eq!(a.m.view, crate::model::View::fit(a.m.end));
        assert_eq!(a.m.cursor_a, None);
        // v(c), the second name of the first panel, to the right edge
        go(&mut a, Pos2::new(60.0, 39.0), Pos2::new(960.0, 200.0));
        assert_eq!(a.m.windows, 2);
        assert_eq!(shown(&a, 0), [["v(a)"], ["v(b)"]]);
        assert_eq!(shown(&a, 1), [["v(c)"]]);
        // and back, below everything
        go(&mut a, Pos2::new(560.0, 21.0), Pos2::new(300.0, 485.0));
        assert_eq!(shown(&a, 0), [["v(a)"], ["v(b)"], ["v(c)"]]);
        assert!(shown(&a, 1).is_empty() && a.m.windows == 2);
        // let go outside the waves: nothing happens
        let before = a.m.lanes.clone();
        go(&mut a, name(0.0), Pos2::new(300.0, 499.0));
        assert_eq!(a.m.lanes, before);
    }

    #[test]
    fn a_click_selects_the_nearest_curve() {
        let mut a = analog_app(&["v(a)", "v(c)", "i(d)"]);
        a.m.merge_all(true);
        assert_eq!(shown(&a, 0).len(), 1);
        // v(a) is below v(c) everywhere; i(d) has its own scale
        let mut at = |y: f32| {
            let mut b = drag_from(Pos2::new(700.0, y), Pos2::new(700.0, y));
            b.drain(2..7);
            drive(&mut a, Modifiers::NONE, b);
            a.m.selected.map(|i| a.m.lanes[i].name.clone())
        };
        assert_eq!(at(60.0).as_deref(), Some("v(c)"));
        assert_eq!(at(440.0).as_deref(), Some("v(a)"));
    }

    #[test]
    fn a_signal_can_be_in_several_windows() {
        let mut a = analog_app(&["v(a)", "v(b)"]);
        a.m.add_window();
        // double click: into the framed window, once
        assert_eq!(a.m.add_styled(&["v(a)".into()], None, "auto"), 1);
        assert_eq!(a.m.add_styled(&["v(a)".into()], None, "auto"), 0);
        // dragged from the list: onto a panel, and to the right edge
        let from_list = |name: &str| Dragged {
            name: name.into(),
            lane: None,
            analog: true,
        };
        let j = a.m.lane_in("v(a)", 1).unwrap();
        a.drop_on(&from_list("v(b)"), Drop::Merge(j));
        a.drop_on(&from_list("v(a)"), Drop::Place(None, 2));
        let all = |a: &App| -> Vec<Vec<Vec<String>>> {
            (0..a.m.windows)
                .map(|w| {
                    let b = shown(a, w);
                    b.iter()
                        .map(|b| b.iter().map(|n| n.to_string()).collect())
                        .collect()
                })
                .collect()
        };
        let want = [
            vec![vec!["v(a)"], vec!["v(b)"]],
            vec![vec!["v(a)", "v(b)"]],
            vec![vec!["v(a)"]],
        ];
        assert_eq!(all(&a), want);
        assert_eq!(a.m.active, 2);
        // dropped where it is already: no second copy there
        a.drop_on(&from_list("v(a)"), Drop::Place(None, 2));
        assert_eq!(all(&a), want);
        // a session keeps every copy
        let s = a.m.session();
        assert_eq!(a.m.apply(&s), Vec::<String>::new());
        assert_eq!(all(&a), want);
        drive(&mut a, Modifiers::NONE, vec![vec![]]);
        // removing one copy leaves the others
        let i = a.m.lane_in("v(a)", 1).unwrap();
        a.m.remove(i);
        assert!(a.m.lane_in("v(a)", 0).is_some());
        assert!(a.m.lane_in("v(a)", 2).is_some());
    }

    #[test]
    fn dragging_an_edge_resizes_the_panels() {
        // 446 high above the time axis
        let mut a = analog_app(&["v(a)", "v(b)", "bit"]);
        let h = |a: &App| a.heights(&a.rows(0), 484.0 - TIME_AXIS_H);
        assert_eq!(h(&a), [210.0, 210.0, ROW_H]);
        let edge = |y: f32| Pos2::new(500.0, 8.0 + y);
        drive(&mut a, Modifiers::NONE, drag_from(edge(210.0), edge(310.0)));
        let got = h(&a);
        assert!((got[0] - 310.0).abs() < 1.0, "{got:?}");
        assert!((got[1] - 110.0).abs() < 1.0, "{got:?}");
        assert_eq!(a.m.view, a.m.fit());
        // the digital lane below the last panel grows upwards
        let from = got[0] + got[1];
        drive(
            &mut a,
            Modifiers::NONE,
            drag_from(edge(from), edge(from - 20.0)),
        );
        assert!((h(&a)[0] - 310.0).abs() < 1.0, "{:?}", h(&a));
        assert!((h(&a)[2] - 46.0).abs() < 1.0, "{:?}", h(&a));
        // far past the end: both panels stay visible
        let at = h(&a)[0];
        drive(&mut a, Modifiers::NONE, drag_from(edge(at), edge(-100.0)));
        assert!(h(&a)[0] >= 39.0, "{:?}", h(&a));
        // F changes only the time range, Shift+F only the heights
        let press = |a: &mut App, modifiers: Modifiers| {
            let input = RawInput {
                events: vec![Event::Key {
                    key: Key::F,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                modifiers,
                ..Default::default()
            };
            let _ = egui::Context::default().run(input, |ctx| a.keys(ctx));
        };
        a.m.view.zoom(0.5, 0.0, a.m.end);
        let zoomed = a.m.view;
        press(&mut a, Modifiers::SHIFT);
        assert_eq!(h(&a), [210.0, 210.0, ROW_H]);
        assert_eq!(a.m.view, zoomed);
        press(&mut a, Modifiers::NONE);
        assert_eq!(a.m.view, a.m.fit());
    }

    #[test]
    fn command_click_selects_several_and_the_calculator_draws() {
        let mut a = analog_app(&["v(a)", "v(b)", "v(c)"]);
        let name = |a: &mut App, row: f32, m: Modifiers| {
            let at = Pos2::new(60.0, 8.0 + 152.0 * row + 13.0);
            let ev = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: m,
            };
            drive(
                a,
                m,
                vec![
                    vec![Event::PointerMoved(at)],
                    vec![ev(true)],
                    vec![ev(false)],
                    vec![],
                ],
            );
        };
        name(&mut a, 2.0, Modifiers::NONE);
        assert!(a.m.chosen().is_empty() && a.m.selected == Some(2));
        name(&mut a, 0.0, Modifiers::COMMAND);
        assert_eq!(a.m.chosen(), ["v(c)", "v(a)"]);
        assert!(a.m.is_marked(0) && a.m.is_marked(2) && !a.m.is_marked(1));
        name(&mut a, 0.0, Modifiers::COMMAND);
        assert!(a.m.chosen().is_empty());
        name(&mut a, 1.0, Modifiers::NONE);
        assert!(!a.m.is_marked(2));
        // the panel: every tab, a result and an error
        a.calc.run(&mut a.m, "avg(v(a))");
        a.calc.run(&mut a.m, "avg(");
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let _ = ctx.run(RawInput::default(), |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| a.calc.ui(ui, &mut a.m));
            });
        }
    }

    /// Right-click a lane's name, then click entries of the menu by text.
    fn pick(a: &mut App, lane_y: f32, entries: &[&str]) {
        pick_at(a, Pos2::new(60.0, lane_y), entries);
    }

    fn pick_at(a: &mut App, at: Pos2, entries: &[&str]) {
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |a: &mut App, events: Vec<Event>| {
            time += 0.5;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1000.0, 900.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| a.waves(ui));
            })
        };
        let click = |pos, button| {
            [true, false].map(|pressed| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            })
        };
        frame(a, vec![Event::PointerMoved(at)]);
        for e in click(at, PointerButton::Secondary) {
            frame(a, vec![e]);
        }
        for text in entries {
            let out = frame(a, vec![]);
            // the last one drawn is the menu's, on top
            let at = out
                .shapes
                .iter()
                .rev()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == *text => {
                        Some(t.pos + t.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no menu entry {text}"));
            frame(a, vec![Event::PointerMoved(at)]);
            for e in click(at, PointerButton::Primary) {
                frame(a, vec![e]);
            }
        }
    }

    #[test]
    fn the_right_click_menu_measures_and_combines() {
        let mut a = analog_app(&["v(a)", "v(b)"]);
        pick(&mut a, 21.0, &["Send to Calculator"]);
        assert!(a.calc.show);
        assert_eq!(a.calc.text, "v(a)");
        pick(&mut a, 21.0, &["Measure", "Peak to peak"]);
        assert_eq!(a.calc.text, "pp(v(a))");
        a.m.select(1, false);
        a.m.select(0, true);
        pick(&mut a, 21.0, &["Two signals", "v(b) - v(a)"]);
        assert_eq!(a.m.lanes[2].expr.as_deref(), Some("v(b) - v(a)"));
        assert_eq!(a.m.value_text(2, 0), "1 V");
        a.m.remove(1);
        a.m.remove(0);
        pick(&mut a, 21.0, &["Edit formula"]);
        assert_eq!(a.calc.text, "v(b) - v(a)");
        // Plot again changes the lane instead of adding one
        a.calc.plot(&mut a.m, "", "v(b) - v(a)");
        assert_eq!(a.m.lanes.len(), 1);
    }

    /// Click with the left button at a place of the waves.
    fn click_at(a: &mut App, x: f32, y: f32) {
        let at = Pos2::new(x, y);
        let mut b = drag_from(at, at);
        b.drain(2..7);
        drive(a, Modifiers::NONE, b);
    }

    #[test]
    fn the_measure_tool_keeps_what_is_clicked() {
        use rsvsim_wave::meter::Kind;
        let mut a = app();
        // the bit goes up at 10, 30, 50 and 70 ns, down between
        a.m.lanes[0].style = "digital".into();
        let y = 8.0 + RULER_H + ROW_H / 2.0;
        a.tool.set(Some(Kind::Period));
        click_at(&mut a, 500.0, y);
        assert_eq!(a.m.meters.len(), 1);
        assert_eq!(a.m.cursor_a, None);
        let r = a.m.reading(&a.m.meters[0]).unwrap();
        assert_eq!(r.text, "period 20 ns");
        // the same place again: still one
        click_at(&mut a, 500.0, y);
        assert_eq!(a.m.meters.len(), 1);
        // Shift + click still sets a cursor, and a drag zooms
        let mut b = drag_from(Pos2::new(700.0, y), Pos2::new(700.0, y));
        b.drain(2..7);
        for e in b.iter_mut().flatten() {
            if let Event::PointerButton { modifiers, .. } = e {
                *modifiers = Modifiers::SHIFT;
            }
        }
        drive(&mut a, Modifiers::SHIFT, b);
        assert!(a.m.cursor_b.is_some());
        // kept in the session, gone with the signal
        let s = a.m.session();
        a.m.meters.clear();
        assert!(a.m.apply(&s).is_empty());
        assert_eq!(a.m.meters.len(), 1);
        a.m.remove(0);
        assert!(a.m.meters.is_empty());
    }

    #[test]
    fn two_clicks_measure_between_signals() {
        use rsvsim_wave::meter::Kind;
        let mut a = analog_app(&["v(a)", "v(b)"]);
        a.tool.set(Some(Kind::Points));
        click_at(&mut a, 400.0, 100.0);
        assert!(a.m.meters.is_empty());
        click_at(&mut a, 700.0, 350.0);
        let m = a.m.meters[0].clone();
        assert_eq!(m.signal, "v(a)");
        assert_eq!(m.other.as_deref(), Some("v(b)"));
        assert!(a.m.reading(&m).unwrap().text.starts_with("Δt "));
        assert!(a.m.meas(0).unwrap().contains(".meas tran"));
        // Esc forgets the first point, then leaves the tool
        click_at(&mut a, 400.0, 100.0);
        a.tool.escape();
        assert!(a.tool.kind.is_some());
        a.tool.escape();
        assert!(a.tool.kind.is_none());
        click_at(&mut a, 400.0, 100.0);
        assert!(a.m.cursor_a.is_some());
        // a formula is not in the simulation
        a.m.add_expr("d", "v(a) * 2").unwrap();
        a.m.meters[0].signal = "d".into();
        assert!(a.m.meas(0).is_err());
    }

    #[test]
    fn a_horizontal_cursor_is_dragged() {
        let mut a = analog_app(&["v(a)"]);
        a.m.levels.push(crate::model::LevelLine {
            signal: "v(a)".into(),
            value: 0.5,
        });
        let full = a.m.view;
        // one panel, 8..454: 0.5 V of 0..1 V is in the middle
        let from = Pos2::new(500.0, 231.0);
        drive(
            &mut a,
            Modifiers::NONE,
            drag_from(from, Pos2::new(650.0, 131.0)),
        );
        let v = a.m.levels[0].value;
        assert!(v > 0.65 && v < 0.8, "{v}");
        assert_eq!(a.m.view, full);
        assert_eq!(a.m.cursor_a, None);
    }

    #[test]
    fn the_right_click_menu_keeps_and_removes() {
        let mut a = analog_app(&["v(a)"]);
        // the panel is 8..854 in this taller window
        let at = Pos2::new(600.0, 431.0);
        pick_at(&mut a, at, &["Horizontal cursor here"]);
        assert_eq!(a.m.levels.len(), 1);
        let v = a.m.levels[0].value;
        assert!((v - 0.5).abs() < 0.05, "{v}");
        pick_at(&mut a, at, &["Remove the horizontal cursor"]);
        assert!(a.m.levels.is_empty());
        a.m.meters.push(rsvsim_wave::meter::Meter {
            kind: rsvsim_wave::meter::Kind::Points,
            signal: "v(a)".into(),
            at: 20.0 * NS as f64,
            to: Some(60.0 * NS as f64),
            other: None,
        });
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(1000.0, 900.0),
            )),
            ..Default::default()
        };
        let out = egui::Context::default().run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| a.waves(ui));
        });
        let at = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("Δt ") => {
                    Some(t.pos + t.galley.size() / 2.0)
                }
                _ => None,
            })
            .expect("the label");
        pick_at(&mut a, at, &["Copy as ngspice .meas"]);
        assert!(
            a.status().starts_with("copied: .meas tran"),
            "{}",
            a.status()
        );
        pick_at(&mut a, at, &["Remove the measurement"]);
        assert!(a.m.meters.is_empty());
    }

    #[test]
    fn the_table_shows_values() {
        use crate::model::Range;
        let mut a = analog_app(&["v(a)", "bit"]);
        a.m.cursor_a = Some(0);
        a.m.cursor_b = Some(10 * NS);
        a.m.range = Range::Cursors;
        let (from, to) = a.m.stats_range();
        let row = a.m.values_row(0, from, to);
        assert_eq!(
            row,
            [
                "0 V", "1 V", "1 V", "100 MV/s", "0 V", "1 V", "1 V", "500 mV",
                "577.4 mV"
            ]
        );
        assert_eq!(a.m.values_row(1, from, to)[1], "1");
        // drawn, with a measurement and without signals
        a.m.values = true;
        a.m.meters.push(rsvsim_wave::meter::Meter {
            kind: rsvsim_wave::meter::Kind::Edge,
            signal: "v(a)".into(),
            at: f64::NAN,
            to: None,
            other: None,
        });
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let _ = ctx.run(RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    meters::table(ui, &mut a.m);
                });
            });
            a.m.lanes.clear();
        }
    }

    #[test]
    fn many_windows_draw_and_close() {
        let mut a = analog_app(&["v(a)", "v(b)", "v(c)", "i(d)", "bit"]);
        for i in 0..4 {
            a.m.place(0, None, i + 1);
        }
        assert_eq!(a.m.windows, 5);
        drive(&mut a, Modifiers::NONE, vec![vec![]]);
        // 984 x 484 at (8, 8): the close button of the first of 2 columns
        let x = Pos2::new(8.0 + 984.0 / 2.0 - 11.0, 8.0 + 12.0);
        let mut b = drag_from(x, x);
        b.drain(2..7);
        drive(&mut a, Modifiers::NONE, b);
        assert_eq!(a.m.windows, 4);
    }
}
