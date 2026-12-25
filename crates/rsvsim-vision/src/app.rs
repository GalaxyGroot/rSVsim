//! The rsvsim-vision window (egui): toolbar, signal tree, waveform area with
//! a time ruler, lanes and two cursors, and a status bar with Δt; the
//! Analysis panel (P8c): derived signals, search, glitches, compare with a
//! second file, log markers.

use std::{collections::HashSet, path::PathBuf};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, PointerButton, Pos2,
    Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};
use rsvsim_wave::{
    Sig, Val, Zs,
    analysis::Level,
    format_time, parse_time,
    plot::{Style, axis_unit, radix_text, segments, short_num, tick_step},
};

use crate::model::{Model, PALETTE_LEN, Scope, contains_ci, session_path};
use crate::theme::p;

fn level_color(l: Level) -> Color32 {
    match l {
        Level::Info => p().info,
        Level::Warning => p().warning,
        Level::Error => p().error,
        Level::Fatal => p().fatal,
    }
}

const NAME_W: f32 = 230.0;
const RULER_H: f32 = 26.0;
const ROW_H: f32 = 26.0;
const ANALOG_H: f32 = 90.0;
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
        Shot {
            path: None,
            quit: false,
            target: String::new(),
            frames: 0,
            requested: false,
            result: None,
        }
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
    collapsed: HashSet<String>,
    scroll: f32,
    status: String,
    /// Screenshots (`--screenshot`, File ▸ Save screenshot).
    pub shot: Shot,
    ui: AnalysisUi,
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
    history: crate::model::History<crate::model::View>,
    /// Where a drag-to-zoom started (time), while the button is down.
    drag_zoom: Option<f64>,
    /// Where the waves were right-clicked: time and the lane there.
    menu_at: Option<(Zs, Option<usize>)>,
    /// For the window itself, sent with the next frame (title, close).
    to_window: Vec<egui::ViewportCommand>,
}

/// What the Analysis panel's fields hold.
struct AnalysisUi {
    show: bool,
    expr_name: String,
    expr_text: String,
    expr_msg: Result<String, String>,
    search: String,
    search_msg: Result<String, String>,
    glitch_width: String,
    glitch_msg: Result<String, String>,
    compare_path: String,
    compare_msg: Result<String, String>,
    show_b: bool,
    log_path: String,
    log_msg: Result<String, String>,
    log_level: Level,
}

fn time_text(t: Zs) -> String {
    format_time(t)
}

fn color(i: usize) -> Color32 {
    p().lanes[i % PALETTE_LEN]
}

impl App {
    pub fn new(m: Model, start: Start) -> Self {
        let file_name = m
            .source
            .path()
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        // started with --compare: show B's lanes too
        let m_has_compare = m.compare.is_some();
        let view = m.view;
        let m_has_analysis = m.compare.is_some()
            || !m.markers.is_empty()
            || m.lanes.iter().any(|l| l.expr.is_some());
        let compare_path = m
            .compare
            .as_ref()
            .map_or_else(String::new, |c| c.path.display().to_string());
        let log_path = m
            .log_path
            .as_ref()
            .map_or_else(String::new, |p| p.display().to_string());
        App {
            m,
            filter: String::new(),
            collapsed: HashSet::new(),
            scroll: 0.0,
            status: start.messages.join("; "),
            shot: Shot {
                quit: start.screenshot.is_some(),
                path: start.screenshot,
                target: start.shot_window.unwrap_or_else(|| "main".into()),
                frames: 0,
                requested: false,
                result: None,
            },
            analysis_popped: start.pop.iter().any(|p| p == "analysis"),
            ui: AnalysisUi {
                show: m_has_analysis,
                expr_name: String::new(),
                expr_text: String::new(),
                expr_msg: Ok(String::new()),
                search: String::new(),
                search_msg: Ok(String::new()),
                glitch_width: "2ns".into(),
                glitch_msg: Ok(String::new()),
                compare_path,
                compare_msg: Ok(String::new()),
                show_b: m_has_compare,
                log_path,
                log_msg: Ok(String::new()),
                log_level: Level::Warning,
            },
            live: None,
            help_open: start.help,
            about_open: false,
            tree_sel: None,
            native: Default::default(),
            settings: start.settings,
            export: crate::export::Export::new(file_name),
            history: crate::model::History::new(view),
            drag_zoom: None,
            menu_at: None,
            to_window: Vec::new(),
        }
    }

    /// Started without a file, and none opened yet.
    fn no_file(&self) -> bool {
        self.live.is_none() && self.m.source.path().as_os_str().is_empty()
    }

    /// File ▸ Open…: a time-domain file replaces this one (its session is
    /// loaded when there is one); a DC/AC raw file opens in a new window.
    fn open_file(&mut self, path: &std::path::Path) {
        match crate::xyview::xy_for(path, None) {
            Ok(Some(_)) => {
                self.status = match crate::help::open_in_new_window(path) {
                    Ok(()) => {
                        if self.no_file() {
                            // that window takes the place of this empty one
                            self.to_window.push(egui::ViewportCommand::Close);
                        }
                        format!("opened {} in a new window", path.display())
                    }
                    Err(e) => e,
                };
                return;
            }
            Ok(None) => {}
            Err(e) => {
                self.status = e;
                return;
            }
        }
        let source = match rsvsim_wave::Source::open(path, self.m.csv_unit) {
            Ok(s) => s,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let mut m = Model::new(source);
        m.csv_unit = self.m.csv_unit;
        let mut msg = format!("opened {}", path.display());
        let sp = session_path(path);
        if sp.is_file() {
            match Model::load_session(&sp) {
                Ok(s) => {
                    let problems = m.apply(&s);
                    msg.push_str(" with its session");
                    if !problems.is_empty() {
                        msg.push_str(&format!("; {}", problems.join("; ")));
                    }
                }
                Err(e) => msg.push_str(&format!("; {e}")),
            }
        }
        if m.lanes.is_empty() && m.names.len() <= 12 {
            let names = m.names.clone();
            m.add(&names, None);
        }
        self.m = m;
        let name = path
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        self.to_window.push(egui::ViewportCommand::Title(format!(
            "rsvsim vision — {name}"
        )));
        self.export = crate::export::Export::new(name);
        self.ui.compare_path.clear();
        self.ui.log_path.clear();
        self.ui.show_b = false;
        self.status = msg;
    }

    /// File ▸ Compare with…
    fn compare_dialog(&mut self) {
        let start = self.m.source.path().to_path_buf();
        if let Some(p) = crate::help::pick_waveform(Some(&start)) {
            self.ui.compare_path = p.display().to_string();
            self.ui.compare_msg =
                self.m.open_compare(&p).map(|()| String::new());
            self.status = match &self.ui.compare_msg {
                Ok(_) => format!("comparing with {}", p.display()),
                Err(e) => e.clone(),
            };
            self.ui.show = true;
            self.ui.show_b = true;
        }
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
            self.shot.path = Some(p);
            self.shot.quit = false;
            self.shot.requested = false;
            self.shot.target = "main".into();
            self.shot.frames = 58; // take it on the next frames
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
            Cmd::Open => self.open_dialog(),
            Cmd::Compare => self.compare_dialog(),
            Cmd::LoadLog => self.log_dialog(),
            Cmd::SaveSession => self.save_session(),
            Cmd::LoadSession => self.load_session(),
            Cmd::Screenshot => self.screenshot_dialog(),
            Cmd::Export => self.export.open = true,
            Cmd::Quit => {
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Close,
                );
            }
            Cmd::ZoomIn => self.m.view.zoom(0.5, mid, end),
            Cmd::ZoomOut => self.m.view.zoom(2.0, mid, end),
            Cmd::Fit => self.m.view = crate::model::View::fit(end),
            Cmd::ZoomCursors => self.zoom_to_cursors(),
            Cmd::ZoomBack => self.zoom_back(),
            Cmd::Analysis => self.ui.show = !self.ui.show,
            Cmd::AnalysisPopped => self.analysis_popped = !self.analysis_popped,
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
            Cmd::Analysis => self.ui.show,
            Cmd::AnalysisPopped => self.analysis_popped,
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
                if self.no_file() =>
            {
                false
            }
            Cmd::Open | Cmd::SaveSession | Cmd::LoadSession => !live,
            Cmd::AnalysisPopped => self.ui.show,
            Cmd::BLanes => self.m.compare.is_some(),
            Cmd::ZoomBack => self.history.can_go_back(),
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
        use crate::export::Range;
        use std::hash::{Hash, Hasher};
        let m = &self.m;
        // what the plot shows: zoom, lanes, cursors, the end of a live run
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            m.view.from.to_bits(),
            m.view.to.to_bits(),
            m.end,
            m.cursor_a,
            m.cursor_b,
        )
            .hash(&mut h);
        for l in &m.lanes {
            (&l.name, &l.style).hash(&mut h);
        }
        let cursors = m.cursor_a.is_some() && m.cursor_b.is_some();
        let start = m.source.path().to_path_buf();
        let svg = |o: &crate::export::Opts| {
            let (from, to) = match o.range {
                Range::View => (m.view.from, m.view.to),
                Range::All => (0.0, m.end as f64),
                Range::Cursors => match (m.cursor_a, m.cursor_b) {
                    (Some(a), Some(b)) => (a.min(b) as f64, a.max(b) as f64),
                    _ => (m.view.from, m.view.to),
                },
            };
            let marks: Vec<(Zs, String)> = if o.cursors {
                [(m.cursor_a, "A"), (m.cursor_b, "B")]
                    .into_iter()
                    .filter_map(|(t, l)| Some((t?, l.to_string())))
                    .collect()
            } else {
                Vec::new()
            };
            m.export_range(from, to, o.width, &o.title, &marks)
        };
        let subject = crate::export::Subject {
            kind: "waves",
            data: h.finish(),
            cursors,
            any_cursor: m.cursor_a.is_some() || m.cursor_b.is_some(),
            start: &start,
            svg: &svg,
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
                self.open_dialog();
            }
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
                .add(egui::Button::new("Fit").shortcut_text("F"))
                .clicked()
            {
                self.m.view = crate::model::View::fit(end);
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
                    self.history.can_go_back(),
                    egui::Button::new("Zoom back").shortcut_text("B"),
                )
                .clicked()
            {
                self.zoom_back();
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

    fn open_dialog(&mut self) {
        let start = self.m.source.path().to_path_buf();
        if let Some(p) = crate::help::pick_waveform(Some(&start)) {
            self.open_file(&p);
        }
    }

    /// Cmd/Ctrl + O, S, Q.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{KeyboardShortcut, Modifiers};
        let sc = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
        let (open, save, quit, prefs) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&sc(Key::O)),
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
            self.open_dialog();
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
                    let (text, tip) = if self.analysis_popped {
                        ("Dock", "Put the panel back into the main window")
                    } else {
                        ("Pop out", "Move the panel into a window of its own")
                    };
                    if ui.small_button(text).on_hover_text(tip).clicked() {
                        self.analysis_popped = !self.analysis_popped;
                    }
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
            egui::CollapsingHeader::new("Derived signal")
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.ui.expr_name)
                                .desired_width(80.0),
                        );
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ui.expr_text)
                            .hint_text("a - b,  q[3:0],  sel ? x : y")
                            .desired_width(f32::INFINITY),
                    );
                    if ui.button("Add lane").clicked() {
                        let (n, t) = (
                            self.ui.expr_name.clone(),
                            self.ui.expr_text.clone(),
                        );
                        self.ui.expr_msg = self
                            .m
                            .add_expr(&n, &t)
                            .map(|()| format!("{n} = {t}"));
                    }
                    msg(ui, &self.ui.expr_msg);
                });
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
                    if let Some(c) = &self.m.compare {
                        let n = self.m.difference_count();
                        let lanes =
                            c.diffs.values().filter(|d| !d.is_empty()).count();
                        ui.label(format!(
                            "{n} differing range{} in {lanes} lane{}",
                            plural(n),
                            plural(lanes)
                        ));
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
        let p = session_path(self.m.source.path());
        self.status = match self.m.save(&p) {
            Ok(()) => format!("saved {}", p.display()),
            Err(e) => e,
        };
    }

    fn load_session(&mut self) {
        let p = session_path(self.m.source.path());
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
            .add(egui::Button::new("Fit").shortcut_text("F"))
            .clicked()
        {
            self.m.view = crate::model::View::fit(end);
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
                self.history.can_go_back(),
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

    /// View ▸ Zoom back: the view before the last zoom or pan.
    fn zoom_back(&mut self) {
        if let Some(v) = self.history.back() {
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
            if ui.button("Fit").on_hover_text("Whole trace (F)").clicked() {
                self.m.view = crate::model::View::fit(end);
            }
            if ui
                .button("A↔B")
                .on_hover_text("Zoom to the cursors (Z)")
                .clicked()
            {
                self.zoom_to_cursors();
            }
            ui.separator();
            ui.toggle_value(&mut self.ui.show, "Analysis")
                .on_hover_text(
                    "Derived signals, search, glitches, compare, log markers",
                );
        });
    }

    fn tree(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.text_edit_singleline(&mut self.filter);
        });
        ui.label(
            egui::RichText::new(
                "double-click adds a signal; right-click for more",
            )
            .color(p().dim),
        );
        ui.separator();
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
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                scope_ui(
                    ui,
                    &self.m.tree,
                    "",
                    0,
                    &mut t,
                    &mut self.live,
                    &self.m,
                );
            });
        for act in t.acts {
            match act {
                TreeAct::Add {
                    names,
                    group,
                    style,
                } => {
                    let n = names.len();
                    self.m.add_styled(&names, group.as_deref(), style);
                    self.status = format!(
                        "added {n} signal{}",
                        if n == 1 { "" } else { "s" }
                    );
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
                    // the lane too, when it is shown
                    self.m.selected =
                        self.m.lanes.iter().position(|l| l.name == name);
                    self.tree_sel = Some(name);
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
                self.m.view = crate::model::View::fit(end);
            }
            if i.key_pressed(Key::ArrowLeft) {
                self.m.view.pan(-0.2, end);
            }
            if i.key_pressed(Key::ArrowRight) {
                self.m.view.pan(0.2, end);
            }
            if i.key_pressed(Key::ArrowUp) {
                self.m.selected =
                    Some(self.m.selected.map_or(0, |s| s.saturating_sub(1)));
            }
            if i.key_pressed(Key::ArrowDown) && !self.m.lanes.is_empty() {
                self.m.selected = Some(
                    self.m
                        .selected
                        .map_or(0, |s| (s + 1).min(self.m.lanes.len() - 1)),
                );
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

    /// The rows to draw: group headers and visible lanes, with heights.
    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut current: Option<&str> = None;
        for (i, l) in self.m.lanes.iter().enumerate() {
            let g = l.group.as_deref();
            if g != current {
                if let Some(name) = g {
                    rows.push(Row::Group(name.to_string()));
                }
                current = g;
            }
            if g.is_some_and(|g| self.collapsed.contains(g)) {
                continue;
            }
            rows.push(Row::Lane(i));
            if self.ui.show_b
                && self
                    .m
                    .compare
                    .as_ref()
                    .is_some_and(|c| c.sigs.contains_key(&l.name))
            {
                rows.push(Row::B(i));
            }
        }
        rows
    }

    fn row_h(&self, r: &Row) -> f32 {
        match r {
            Row::Group(_) => GROUP_H,
            Row::Lane(i) | Row::B(i) if self.m.style(*i) == Style::Analog => {
                ANALOG_H
            }
            Row::Lane(_) | Row::B(_) => ROW_H,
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
                self.open_dialog();
            }
        });
    }

    fn waves(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let (rect, resp) =
            ui.allocate_exact_size(avail.size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, p().bg);
        let wave_x0 = rect.left() + NAME_W;
        let wave_w = (rect.width() - NAME_W - 8.0).max(50.0);
        let end = self.m.end;
        let view = self.m.view;
        let from = view.from.max(0.0) as Zs;
        let to = (view.to.max(view.from + 1.0)) as Zs;

        // input: zoom (ctrl/cmd + wheel, pinch), pan (drag, horizontal wheel),
        // scroll lanes (vertical wheel), cursors (left/right click)
        let rows = self.rows();
        let total_h: f32 = rows.iter().map(|r| self.row_h(r)).sum();
        let max_scroll = (total_h - (rect.height() - RULER_H)).max(0.0);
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
                    self.scroll =
                        (self.scroll - scroll.y).clamp(0.0, max_scroll);
                }
            }
        }
        self.scroll = self.scroll.clamp(0.0, max_scroll);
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
        let step = tick_step(span, ((wave_w / 110.0) as u128).max(2));
        let (unit, size) = axis_unit(step);
        let ruler =
            Rect::from_min_size(rect.min, Vec2::new(rect.width(), RULER_H));
        painter.rect_filled(ruler, CornerRadius::ZERO, p().ruler);
        painter.text(
            Pos2::new(rect.left() + 8.0, ruler.center().y),
            Align2::LEFT_CENTER,
            format!("time ({unit})"),
            FontId::monospace(12.0),
            p().dim,
        );
        let mut t = from.div_ceil(step) * step;
        while t <= to {
            let x = view.t_to_x(t as f64, wave_x0, wave_w);
            painter.line_segment(
                [Pos2::new(x, ruler.bottom()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0_f32, p().grid),
            );
            let label = if t.is_multiple_of(size) {
                (t / size).to_string()
            } else {
                format!("{:.3}", t as f64 / size as f64)
            };
            painter.text(
                Pos2::new(x, ruler.center().y),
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
                    [Pos2::new(x, ruler.bottom()), Pos2::new(x, rect.bottom())],
                    Stroke::new(1.0_f32, c.gamma_multiply(0.45)),
                );
            }
            painter.add(Shape::convex_polygon(
                vec![
                    Pos2::new(x - 5.0, ruler.bottom() - 9.0),
                    Pos2::new(x + 5.0, ruler.bottom() - 9.0),
                    Pos2::new(x, ruler.bottom()),
                ],
                c,
                Stroke::NONE,
            ));
            if let Some(h) = hover
                && h.y <= ruler.bottom()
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
        let clip = Rect::from_min_max(
            Pos2::new(rect.left(), ruler.bottom()),
            rect.max,
        );
        let painter = painter.with_clip_rect(clip);
        let mut y = ruler.bottom() - self.scroll;
        let mut lane_at: Vec<(f32, f32, usize)> = Vec::new();
        for row in &rows {
            let h = self.row_h(row);
            if y + h >= clip.top() && y <= clip.bottom() {
                match row {
                    Row::Group(name) => {
                        let r = Rect::from_min_size(
                            Pos2::new(rect.left(), y),
                            Vec2::new(rect.width(), h),
                        );
                        painter.rect_filled(r, CornerRadius::ZERO, p().group);
                        let open = !self.collapsed.contains(name);
                        painter.text(
                            Pos2::new(rect.left() + 6.0, y + h / 2.0),
                            Align2::LEFT_CENTER,
                            format!("{} {name}", if open { "▾" } else { "▸" }),
                            FontId::proportional(12.0),
                            p().text,
                        );
                        let hit = ui.interact(
                            r.intersect(clip),
                            ui.id().with(("group", name)),
                            Sense::click(),
                        );
                        if hit.clicked() {
                            if open {
                                self.collapsed.insert(name.clone());
                            } else {
                                self.collapsed.remove(name);
                            }
                        }
                    }
                    Row::Lane(i) => {
                        self.lane_name(
                            ui,
                            &painter,
                            *i,
                            Rect::from_min_size(
                                Pos2::new(rect.left(), y),
                                Vec2::new(NAME_W, h),
                            ),
                            clip,
                        );
                        let r = Rect::from_min_size(
                            Pos2::new(wave_x0, y),
                            Vec2::new(wave_w, h),
                        );
                        self.draw_lane(&painter, *i, r, from, to);
                        self.draw_marks(&painter, *i, r);
                        lane_at.push((y, y + h, *i));
                    }
                    Row::B(i) => {
                        let nr = Rect::from_min_size(
                            Pos2::new(rect.left(), y),
                            Vec2::new(NAME_W, h),
                        );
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
                            let c = color(lane.color).gamma_multiply(0.55);
                            self.draw_sig(
                                &painter,
                                sig,
                                self.m.style(*i),
                                c,
                                r,
                                from,
                                to,
                            );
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
        if self.m.lanes.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "double-click signals in the tree to add them",
                FontId::proportional(14.0),
                p().dim,
            );
        }

        // cursors: click sets A, Shift + click sets B (snapped to an edge
        // of the lane under the mouse, within 6 pixels); right click opens
        // the menu
        let snap_tol = view.span() / f64::from(wave_w) * 6.0;
        let click = |m: &Model, pos: Pos2| -> Option<Zs> {
            if pos.x < wave_x0 {
                return None;
            }
            let t = view.x_to_t(pos.x, wave_x0, wave_w).max(0.0);
            let lane = lane_at
                .iter()
                .find(|(a, b, _)| pos.y >= *a && pos.y < *b)
                .map(|l| l.2);
            Some(
                lane.and_then(|i| m.snap(i, t, snap_tol))
                    .unwrap_or(t.round() as Zs),
            )
        };
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            if let Some(t) = click(&self.m, pos) {
                if ui.input(|i| i.modifiers.shift) {
                    self.m.cursor_b = Some(t);
                } else {
                    self.m.cursor_a = Some(t);
                }
            }
            if let Some(l) =
                lane_at.iter().find(|(a, b, _)| pos.y >= *a && pos.y < *b)
            {
                self.m.selected = Some(l.2);
            }
        }
        if resp.secondary_clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let lane = lane_at
                .iter()
                .find(|(a, b, _)| pos.y >= *a && pos.y < *b)
                .map(|l| l.2);
            self.menu_at = click(&self.m, pos).map(|t| (t, lane));
        }
        resp.context_menu(|ui| self.wave_menu(ui));
        for (cur, c, tag) in [
            (self.m.cursor_a, p().cursor_a, "A"),
            (self.m.cursor_b, p().cursor_b, "B"),
        ] {
            if let Some(t) = cur {
                let x = view.t_to_x(t as f64, wave_x0, wave_w);
                if x >= wave_x0 && x <= wave_x0 + wave_w {
                    let p = ui.painter_at(rect);
                    p.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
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
            let band = Rect::from_x_y_ranges(
                x0.min(x1)..=x0.max(x1),
                ruler.top()..=rect.bottom(),
            );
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
                Pos2::new(band.center().x, ruler.bottom() + 4.0),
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
                    [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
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
        if let Some(text) = marker_hover {
            resp.on_hover_text_at_pointer(text);
        } else if let Some(pos) = resp.hover_pos()
            && pos.x >= wave_x0
        {
            let t = view.x_to_t(pos.x, wave_x0, wave_w).max(0.0);
            resp.on_hover_text_at_pointer(time_text(t.round() as Zs));
        }
    }

    /// The name column of a lane: name, value at cursor A, context menu.
    fn lane_name(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        i: usize,
        r: Rect,
        clip: Rect,
    ) {
        let selected = self.m.selected == Some(i);
        if selected {
            painter.rect_filled(r, CornerRadius::ZERO, p().selected);
        }
        let lane = &self.m.lanes[i];
        let label = lane.name.strip_prefix("TOP.").unwrap_or(&lane.name);
        let label = if label.chars().count() > 26 {
            format!(
                "…{}",
                label
                    .chars()
                    .rev()
                    .take(25)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            )
        } else {
            label.to_string()
        };
        painter.text(
            Pos2::new(r.left() + 8.0, r.top() + 13.0),
            Align2::LEFT_CENTER,
            label,
            FontId::monospace(12.0),
            color(lane.color),
        );
        if let Some(a) = self.m.cursor_a {
            painter.text(
                Pos2::new(r.right() - 6.0, r.top() + 13.0),
                Align2::RIGHT_CENTER,
                self.m.value_text(i, a),
                FontId::monospace(11.0),
                p().cursor_a,
            );
        }
        let hit = ui.interact(
            r.intersect(clip),
            ui.id().with(("lane", i)),
            Sense::click(),
        );
        if hit.clicked() {
            self.m.selected = Some(i);
        }
        hit.context_menu(|ui| self.lane_menu(ui, i));
    }

    /// A lane's right-click menu (on its name, or on its waves).
    fn lane_menu(&mut self, ui: &mut egui::Ui, i: usize) {
        ui.label(egui::RichText::new(&self.m.lanes[i].name).strong());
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
                ui.painter()
                    .rect_filled(rr, CornerRadius::same(3), color(c));
                if cr.clicked() {
                    self.m.lanes[i].color = c;
                }
            }
        });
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
        }
        if let Some(lv) = self.live.as_mut() {
            let name = self.m.lanes[i].name.clone();
            lv.lane_menu(ui, &name, &self.m);
        }
    }

    fn draw_lane(
        &self,
        painter: &egui::Painter,
        i: usize,
        r: Rect,
        from: Zs,
        to: Zs,
    ) {
        let lane = &self.m.lanes[i];
        if let Some(sig) = self.m.sigs.get(&lane.name) {
            self.draw_sig(
                painter,
                sig,
                self.m.style(i),
                color(lane.color),
                r,
                from,
                to,
            );
        }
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
            Style::Analog => {
                let vals: Vec<f64> = segs
                    .iter()
                    .filter_map(|s| s.2.and_then(Val::as_f64))
                    .collect();
                let (mut lo, mut hi) = vals
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
                        (a.min(*v), b.max(*v))
                    });
                if !lo.is_finite() {
                    return;
                }
                if hi - lo < 1e-30 {
                    lo -= 1.0;
                    hi += 1.0;
                }
                let vy =
                    |v: f64| bot - ((v - lo) / (hi - lo)) as f32 * (bot - top);
                let mut pts: Vec<Pos2> = Vec::new();
                for (t0, t1, v) in &segs {
                    let Some(n) = v.and_then(Val::as_f64) else {
                        continue;
                    };
                    pts.push(Pos2::new(x_of(*t0), vy(n)));
                    if !sig.linear || *t1 == to {
                        pts.push(Pos2::new(x_of(*t1), vy(n)));
                    }
                }
                let pts = thin(pts);
                painter.add(Shape::line(pts, Stroke::new(1.5_f32, c)));
                for (v, yy, align) in [
                    (hi, top, Align2::LEFT_TOP),
                    (lo, bot, Align2::LEFT_BOTTOM),
                ] {
                    painter.text(
                        Pos2::new(r.left() + 4.0, yy),
                        align,
                        short_num(v),
                        FontId::monospace(10.0),
                        p().dim,
                    );
                }
            }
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
    Lane(usize),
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
fn thin(pts: Vec<Pos2>) -> Vec<Pos2> {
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
        let lo = run
            .iter()
            .copied()
            .fold(run[0], |a, p| if p.y < a.y { p } else { a });
        let hi = run
            .iter()
            .copied()
            .fold(run[0], |a, p| if p.y > a.y { p } else { a });
        out.extend([run[0], lo, hi, run[run.len() - 1]]);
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
                "Add another lane"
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
pub fn write_export(svg: &str, path: &std::path::Path) -> Result<(), String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = rsvsim_wave::vector::encode(svg, &ext)?;
    std::fs::write(path, bytes)
        .map_err(|e| format!("can't write {}: {e}", path.display()))
}

fn save_png(
    img: &egui::ColorImage,
    path: &std::path::Path,
) -> Result<(), String> {
    use resvg::tiny_skia::{IntSize, Pixmap};
    let [w, h] = img.size;
    let mut data = Vec::with_capacity(w * h * 4);
    for p in &img.pixels {
        data.extend_from_slice(&[p.r(), p.g(), p.b(), p.a()]);
    }
    let size =
        IntSize::from_wh(w as u32, h as u32).ok_or("empty screenshot")?;
    let pix = Pixmap::from_vec(data, size).ok_or("bad screenshot size")?;
    let png = pix
        .encode_png()
        .map_err(|e| format!("can't encode the screenshot: {e}"))?;
    std::fs::write(path, png)
        .map_err(|e| format!("can't write {}: {e}", path.display()))
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.settings.frame(ctx);
        for c in self.to_window.drain(..) {
            ctx.send_viewport_cmd(c);
        }
        self.history.note(self.m.view, ctx.input(|i| i.time));
        if self.shot.quit && self.shot.path.is_some() {
            let key = match self.shot.target.as_str() {
                "debug" => Some("rsvsim-debug-panel"),
                "analysis" => Some("rsvsim-analysis"),
                "help" => Some("rsvsim-help"),
                "settings" => Some("rsvsim-settings"),
                "export" => Some("rsvsim-export"),
                "about" => Some("rsvsim-about"),
                _ => None,
            };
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
        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(260.0)
            .min_width(160.0)
            .show(ctx, |ui| {
                // keep the panel's width (default or dragged), not the
                // content's
                ui.set_min_width(ui.max_rect().width());
                self.tree(ui);
            });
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
                &crate::help::ANALYSIS,
                &crate::help::FILES,
            ]
        } else {
            vec![
                &crate::help::MOUSE,
                &crate::help::KEYS,
                &crate::help::LANES,
                &crate::help::FILES,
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
    fn starts_empty_and_opens_a_file() {
        use crate::native_menu::Cmd;
        let mut a = app();
        a.m = Model::new(Source::Samples {
            path: Default::default(),
            sigs: Vec::new(),
        });
        assert!(a.no_file());
        assert!(a.enabled(Cmd::Open));
        assert!(!a.enabled(Cmd::SaveSession) && !a.enabled(Cmd::Export));
        // a file that can't be read leaves the window as it was
        a.open_file(std::path::Path::new("missing.csv"));
        assert!(a.no_file() && !a.status.is_empty());

        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("w.csv");
        std::fs::write(&f, "time_ns,q\n0,0\n10,1\n").unwrap();
        a.open_file(&f);
        assert!(!a.no_file() && a.enabled(Cmd::SaveSession));
        assert_eq!(a.m.lanes.len(), 1);
        assert!(matches!(
            a.to_window.as_slice(),
            [egui::ViewportCommand::Title(t)] if t.ends_with("w.csv")
        ));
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
                a.history.note(a.m.view, ctx.input(|i| i.time));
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
}
