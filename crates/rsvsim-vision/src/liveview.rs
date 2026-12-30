//! The live-debug panels of the window (P8d): a debug bar (step, continue,
//! run until, back, follow), and a bottom panel with the console, the
//! breakpoints and watches, and the source with values next to the names.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use eframe::egui::{self, Color32, Key, RichText, Sense};
use rsvsim_wave::{Val, Zs, format_time, plot::Style};

use crate::theme::p;
use crate::{
    live::{self, Kind, Live, Module},
    model::{Model, View, show_value},
};

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Console,
    Points,
    Source,
}

struct SourceFile {
    path: PathBuf,
    lines: Vec<String>,
    modules: Vec<Module>,
}

pub struct LiveView {
    pub live: Live,
    step_n: String,
    until: String,
    cmd: String,
    brk: String,
    watch: String,
    tab: Tab,
    follow: bool,
    files: Vec<SourceFile>,
    file: usize,
    inst: HashMap<String, String>,
    known: HashSet<String>,
    index: HashMap<String, usize>,
    scroll_to: Option<usize>,
    stop_line: Option<(usize, usize)>,
    /// Console lines already shown (new ones scroll the console down).
    console_seen: usize,
    /// The panel is in a window of its own.
    pub popped: bool,
}

/// A value as a number for a breakpoint (no x/z, at most 64 bits).
fn as_number(v: &Val) -> Option<u64> {
    match v {
        Val::Bits(b) if b.len() <= 64 => u64::from_str_radix(b, 2).ok(),
        _ => None,
    }
}

/// The whole run so far, with a little room after the current time.
pub fn follow_view(end: Zs) -> View {
    View {
        from: 0.0,
        to: (end as f64 * 1.04).max(1.0),
    }
}

fn short(name: &str) -> &str {
    name.strip_prefix("TOP.").unwrap_or(name)
}

/// The start-up header of the console, in one piece so that its lines join.
fn banner(ui: &egui::Ui) -> egui::text::LayoutJob {
    use rsvsim_wave::banner::{Ink, lines};
    let dark = ui.visuals().dark_mode;
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    for (i, line) in lines(crate::live::HINT).into_iter().enumerate() {
        if i > 0 {
            job.append(
                "\n",
                0.0,
                egui::TextFormat::simple(font.clone(), p().text),
            );
        }
        for (ink, text) in line {
            let rgb = egui::Color32::from_rgb;
            let side = rgb(84, 66, 165);
            let color = match (ink, dark) {
                (Ink::Text, _) => p().text,
                (Ink::Pin, true) => rgb(150, 142, 195),
                (Ink::Pin, false) => rgb(125, 115, 175),
                (Ink::Face | Ink::Edge, true) => rgb(190, 178, 250),
                (Ink::Face | Ink::Edge, false) => rgb(150, 132, 232),
                (Ink::Side, _) => side,
                (Ink::Screen, _) => rgb(95, 222, 130),
                (Ink::Clock, true) => rgb(120, 170, 240),
                (Ink::Clock, false) => rgb(30, 90, 190),
                (Ink::Data, true) => rgb(90, 210, 125),
                (Ink::Data, false) => rgb(20, 135, 60),
                (Ink::Bus, true) => rgb(240, 170, 80),
                (Ink::Bus, false) => rgb(185, 95, 0),
            };
            let mut format = egui::TextFormat::simple(font.clone(), color);
            format.background = match ink {
                Ink::Edge => side,
                Ink::Screen => rgb(32, 24, 84),
                _ => egui::Color32::TRANSPARENT,
            };
            job.append(&text, 0.0, format);
        }
    }
    job
}

impl LiveView {
    pub fn new(live: Live) -> Self {
        let st = &live.state;
        let files: Vec<SourceFile> = st
            .sources
            .iter()
            .filter_map(|p| {
                let text = std::fs::read_to_string(p).ok()?;
                Some(SourceFile {
                    path: p.clone(),
                    modules: live::modules(&text),
                    lines: text.lines().map(str::to_string).collect(),
                })
            })
            .collect();
        let mods: Vec<Module> =
            files.iter().flat_map(|f| f.modules.clone()).collect();
        let inst = live::instance_scopes(&st.signals, &mods);
        let known = st.signals.iter().map(|(n, _)| n.clone()).collect();
        let index = st
            .signals
            .iter()
            .enumerate()
            .map(|(i, (n, _))| (n.clone(), i))
            .collect();
        // start on the file with the top module
        let file = files
            .iter()
            .position(|f| f.modules.iter().any(|m| m.name == st.top))
            .unwrap_or(0);
        LiveView {
            live,
            step_n: "10".into(),
            until: String::new(),
            cmd: String::new(),
            brk: String::new(),
            watch: String::new(),
            tab: Tab::Console,
            follow: true,
            files,
            file,
            inst,
            known,
            index,
            scroll_to: None,
            stop_line: None,
            console_seen: 0,
            popped: false,
        }
    }

    /// Take what the debugger sent; returns true when anything changed.
    pub fn tick(&mut self, m: &mut Model) -> bool {
        let changed = self.live.poll();
        self.sync(m);
        changed
    }

    /// Bring the lanes and the view up to date with the debugger.
    pub fn sync(&mut self, m: &mut Model) {
        let st = &mut self.live.state;
        if st.dirty {
            st.dirty = false;
            // at least 1000 time units, so the ruler starts in sensible
            // units (1 ns for a 1 ps precision), not zeptoseconds
            m.live_refresh(st.hist.clone(), st.now().max(st.unit * 1000));
        }
        if st.stopped {
            st.stopped = false;
            let now = st.now();
            m.end = m.end.max(now).max(st.unit * 1000);
            if self.follow {
                m.view = follow_view(m.end);
                m.cursor_a = Some(now);
            }
            self.stop_line = None;
            if let Some((f, line)) = st.stop_at.clone() {
                let name = std::path::Path::new(&f).file_name();
                if let Some(i) = self.files.iter().position(|s| {
                    s.path == std::path::Path::new(&f)
                        || s.path.file_name() == name
                }) {
                    self.file = i;
                    let l = (line as usize).saturating_sub(1);
                    self.stop_line = Some((i, l));
                    self.scroll_to = Some(l);
                    self.tab = Tab::Source;
                }
            }
        }
    }

    pub fn now(&self) -> Zs {
        self.live.state.now()
    }

    /// F10 step, Shift+F10 back, F5 continue.
    pub fn keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (step, back, cont) = ctx.input(|i| {
            (
                i.key_pressed(Key::F10) && !i.modifiers.shift,
                i.key_pressed(Key::F10) && i.modifiers.shift,
                i.key_pressed(Key::F5),
            )
        });
        if step {
            self.live.send("step");
        }
        if back {
            self.live.send("back");
        }
        if cont {
            self.live.send("continue");
        }
    }

    /// The Debug menu.
    pub fn menu(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        let can = self.live.state.running && self.live.idle();
        if ui
            .add_enabled(can, egui::Button::new("Step").shortcut_text("F10"))
            .clicked()
        {
            self.live.send("step");
        }
        let n = self.step_n.trim().to_string();
        if ui
            .add_enabled(can, egui::Button::new(format!("Step {n} time slots")))
            .clicked()
        {
            self.live.send(&format!("step {n}"));
        }
        if ui
            .add_enabled(can, egui::Button::new("Continue").shortcut_text("F5"))
            .clicked()
        {
            self.live.send("continue");
            ui.close();
        }
        if ui
            .add_enabled(
                self.live.idle(),
                egui::Button::new("Step back").shortcut_text("Shift+F10"),
            )
            .clicked()
        {
            self.live.send("back");
        }
        ui.separator();
        if ui
            .checkbox(&mut self.follow, "Follow the current time")
            .changed()
            && self.follow
        {
            m.view = follow_view(m.end);
            m.cursor_a = Some(self.now());
        }
        ui.separator();
        for (tab, name) in [
            (Tab::Console, "Console"),
            (Tab::Points, "Breakpoints and watches"),
            (Tab::Source, "Source"),
        ] {
            if ui.radio(self.tab == tab, name).clicked() {
                self.tab = tab;
                ui.close();
            }
        }
        ui.checkbox(&mut self.popped, "Debug panel in its own window");
        ui.separator();
        if ui.button("Delete all breakpoints and watches").clicked() {
            self.live.send("delete");
            ui.close();
        }
    }

    /// A Debug entry of the native menu bar (the same as in [`Self::menu`]).
    pub fn run(&mut self, c: crate::native_menu::Cmd, m: &mut Model) {
        use crate::native_menu::Cmd;
        if !self.enabled(c) {
            return;
        }
        match c {
            Cmd::Step => self.live.send("step"),
            Cmd::StepN => {
                let n = self.step_n.trim().to_string();
                self.live.send(&format!("step {n}"));
            }
            Cmd::Continue => self.live.send("continue"),
            Cmd::Back => self.live.send("back"),
            Cmd::Follow => {
                self.follow = !self.follow;
                if self.follow {
                    m.view = follow_view(m.end);
                    m.cursor_a = Some(self.now());
                }
            }
            Cmd::TabConsole => self.tab = Tab::Console,
            Cmd::TabPoints => self.tab = Tab::Points,
            Cmd::TabSource => self.tab = Tab::Source,
            Cmd::DebugPopped => self.popped = !self.popped,
            Cmd::DeleteAll => self.live.send("delete"),
            _ => {}
        }
    }

    /// Whether a Debug entry is on (check items).
    pub fn checked(&self, c: crate::native_menu::Cmd) -> bool {
        use crate::native_menu::Cmd;
        match c {
            Cmd::Follow => self.follow,
            Cmd::TabConsole => self.tab == Tab::Console,
            Cmd::TabPoints => self.tab == Tab::Points,
            Cmd::TabSource => self.tab == Tab::Source,
            Cmd::DebugPopped => self.popped,
            _ => false,
        }
    }

    /// Whether a Debug entry can be chosen now.
    pub fn enabled(&self, c: crate::native_menu::Cmd) -> bool {
        use crate::native_menu::Cmd;
        let can = self.live.state.running && self.live.idle();
        match c {
            Cmd::Step | Cmd::StepN | Cmd::Continue => can,
            Cmd::Back => self.live.idle(),
            _ => true,
        }
    }

    /// The debug bar under the toolbar.
    pub fn bar(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        ui.horizontal(|ui| {
            let can = self.live.state.running && self.live.idle();
            ui.strong(RichText::new("debug").color(p().now));
            ui.label(RichText::new(&self.live.state.top).color(p().dim));
            ui.separator();
            if ui
                .add_enabled(can, egui::Button::new("Step"))
                .on_hover_text("One time slot (F10)")
                .clicked()
            {
                self.live.send("step");
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.step_n)
                    .desired_width(36.0),
            );
            if ui
                .add_enabled(can, egui::Button::new("Step N"))
                .on_hover_text("That many time slots")
                .clicked()
            {
                let n = self.step_n.trim().to_string();
                self.live.send(&format!("step {n}"));
            }
            if ui
                .add_enabled(can, egui::Button::new("Continue"))
                .on_hover_text(
                    "To the next breakpoint, watch, $stop or the end (F5)",
                )
                .clicked()
            {
                self.live.send("continue");
            }
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.until)
                    .hint_text("100ns")
                    .desired_width(70.0),
            );
            let enter =
                r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui
                .add_enabled(can, egui::Button::new("Run until"))
                .clicked()
                || enter)
                && !self.until.trim().is_empty()
            {
                let t = self.until.trim().to_string();
                self.live.send(&format!("until {t}"));
            }
            if ui
                .add_enabled(self.live.idle(), egui::Button::new("Back"))
                .on_hover_text(
                    "One time slot back (Shift+F10; replays from the start)",
                )
                .clicked()
            {
                self.live.send("back");
            }
            ui.separator();
            if ui
                .checkbox(&mut self.follow, "Follow")
                .on_hover_text(
                    "Show the whole run and put cursor A at the current time after each stop",
                )
                .changed()
                && self.follow
            {
                m.view = follow_view(m.end);
                m.cursor_a = Some(self.now());
            }
            ui.separator();
            ui.label(RichText::new(self.live.state.status()).color(p().now));
            if self.live.busy {
                ui.spinner();
            }
        });
    }

    /// The bottom panel: console, breakpoints/watches, source.
    pub fn panel(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        // the panel's height is what its content used: claim exactly the
        // panel (default or dragged), so a short tab doesn't shrink it
        ui.set_min_height(ui.max_rect().height());
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Console, "Console");
            let n = self.live.state.points.len();
            ui.selectable_value(
                &mut self.tab,
                Tab::Points,
                format!("Breakpoints ({n})"),
            );
            ui.selectable_value(&mut self.tab, Tab::Source, "Source");
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let (text, tip) = if self.popped {
                        ("Dock", "Put the panel back into the main window")
                    } else {
                        ("Pop out", "Move the panel into a window of its own")
                    };
                    if ui.small_button(text).on_hover_text(tip).clicked() {
                        self.popped = !self.popped;
                    }
                },
            );
        });
        ui.separator();
        match self.tab {
            Tab::Console => self.console(ui),
            Tab::Points => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.points(ui));
            }
            Tab::Source => self.source(ui, m),
        }
    }

    /// Show a tab: `console`, `breakpoints` or `source` (`--tab`).
    pub fn set_tab(&mut self, name: &str) -> Result<(), String> {
        self.tab = match name {
            "console" => Tab::Console,
            "breakpoints" => Tab::Points,
            "source" => Tab::Source,
            _ => {
                return Err(format!(
                    "--tab {name}: use console, breakpoints or source"
                ));
            }
        };
        Ok(())
    }

    /// A terminal: output line by line, the `% ` prompt right after the
    /// last line; when the text is taller than the panel it scrolls up so
    /// the prompt stays in view. Clicking the console focuses the prompt.
    fn console(&mut self, ui: &mut egui::Ui) {
        let prompt_id = ui.id().with("console prompt");
        let out = egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(banner(ui)).extend());
                ui.add_space(8.0);
                for (kind, text) in &self.live.state.console {
                    let (prefix, c) = match kind {
                        Kind::Cmd => ("% ", p().cmd),
                        Kind::Say => ("", p().text),
                        Kind::Out => ("", p().out),
                        Kind::Error => ("", p().err),
                    };
                    ui.label(
                        RichText::new(format!("{prefix}{text}"))
                            .monospace()
                            .color(c),
                    );
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if self.live.shell_running() {
                        // a `!` command is running: Stop (or Ctrl+C)
                        ui.spinner();
                        ui.add_space(6.0);
                        if ui
                            .small_button("Stop")
                            .on_hover_text("Stop the shell command (Ctrl+C)")
                            .clicked()
                            || ui.input(|i| {
                                i.modifiers.ctrl && i.key_pressed(Key::C)
                            })
                        {
                            self.live.stop_shell();
                        }
                        ui.add_space(8.0);
                    }
                    ui.label(RichText::new("% ").monospace().color(p().cmd));
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.cmd)
                            .id(prompt_id)
                            .font(egui::TextStyle::Monospace)
                            .text_color(p().cmd)
                            .frame(false)
                            .margin(egui::Margin::ZERO)
                            .desired_width(ui.available_width()),
                    );
                    if self.live.state.console.is_empty() && self.cmd.is_empty()
                    {
                        r.clone().on_hover_text(
                            "step 5, until 1us, b sum>=28 && big, w q, p q, set q 5, back, help; shell commands start with ! (!ls)",
                        );
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                    {
                        let c = std::mem::take(&mut self.cmd);
                        self.live.send(&c);
                        // stay at the prompt, like a terminal
                        r.request_focus();
                    }
                });
                // new output (or a command just sent) scrolls down to the
                // prompt by itself
                let n = self.live.state.console.len();
                if n != self.console_seen {
                    self.console_seen = n;
                    ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                }
            });
        // a click anywhere in the console puts the cursor in the prompt
        let bg = ui.interact(
            out.inner_rect,
            ui.id().with("console bg"),
            Sense::click(),
        );
        if bg.clicked() {
            ui.memory_mut(|m| m.request_focus(prompt_id));
        }
        bg.context_menu(|ui| {
            if ui.button("Copy All").clicked() {
                ui.ctx().copy_text(self.live.state.console_text());
                ui.close();
            }
            if ui.button("Save Output…").clicked() {
                ui.close();
                self.save_console();
            }
        });
    }

    /// Write the console to a file chosen in the system's file window.
    fn save_console(&mut self) {
        let Some(path) = crate::help::save_text_as() else {
            return;
        };
        let st = &mut self.live.state;
        let line = match std::fs::write(&path, st.console_text()) {
            Ok(()) => (Kind::Say, format!("saved {}", path.display())),
            Err(e) => {
                (Kind::Error, format!("can't write {}: {e}", path.display()))
            }
        };
        st.console.push(line);
    }

    fn points(&mut self, ui: &mut egui::Ui) {
        let mut delete = None;
        egui::Grid::new("points").striped(true).show(ui, |ui| {
            for p in &self.live.state.points {
                ui.label(
                    RichText::new(p.id.to_string())
                        .color(crate::theme::p().dim),
                );
                ui.label(&p.kind);
                ui.label(RichText::new(&p.text).monospace());
                if ui.small_button("✖").on_hover_text("Delete").clicked() {
                    delete = Some(p.id);
                }
                ui.end_row();
            }
        });
        if self.live.state.points.is_empty() {
            ui.label(
                RichText::new(
                    "No breakpoints or watches. Add one below, or right-click a lane name.",
                )
                .color(p().dim),
            );
        }
        if let Some(id) = delete {
            self.live.send(&format!("delete {id}"));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Break when");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.brk)
                    .hint_text("dut.count >= 8 && err")
                    .desired_width(260.0),
            );
            let enter =
                r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui.button("Add").clicked() || enter)
                && !self.brk.trim().is_empty()
            {
                let b = std::mem::take(&mut self.brk);
                self.live.send(&format!("break {}", b.trim()));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Watch       ");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.watch)
                    .hint_text("dut.state (stops when it changes)")
                    .desired_width(260.0),
            );
            let enter =
                r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui.button("Add").clicked() || enter)
                && !self.watch.trim().is_empty()
            {
                let w = std::mem::take(&mut self.watch);
                self.live.send(&format!("watch {}", w.trim()));
            }
            if ui.button("Delete all").clicked() {
                self.live.send("delete");
            }
        });
    }

    fn source(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        if self.files.is_empty() {
            ui.label(
                RichText::new("No source files could be read.").color(p().dim),
            );
            return;
        }
        let at = m.cursor_a.unwrap_or_else(|| self.now());
        ui.horizontal(|ui| {
            let name = |p: &PathBuf| {
                p.file_name().map_or_else(
                    || p.display().to_string(),
                    |f| f.to_string_lossy().into_owned(),
                )
            };
            egui::ComboBox::from_id_salt("source file")
                .selected_text(name(&self.files[self.file].path))
                .show_ui(ui, |ui| {
                    for (i, f) in self.files.iter().enumerate() {
                        ui.selectable_value(&mut self.file, i, name(&f.path));
                    }
                });
            ui.label(
                RichText::new(format!(
                    "values at {} (cursor A); click a value to add its lane",
                    format_time(at)
                ))
                .color(p().dim),
            );
        });
        let file = &self.files[self.file];
        let row_h = 16.0;
        let mut area = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .id_salt(("source", self.file));
        if let Some(l) = self.scroll_to.take() {
            area =
                area.vertical_scroll_offset((l as f32 - 4.0).max(0.0) * row_h);
        }
        let mut add = None;
        let stop_line = self.stop_line;
        let this_file = self.file;
        area.show_rows(ui, row_h, file.lines.len(), |ui, range| {
            for n in range {
                let line = &file.lines[n];
                let sigs = live::line_signals(
                    line,
                    n,
                    &file.modules,
                    &self.inst,
                    &self.known,
                );
                let stop = stop_line == Some((this_file, n));
                let frame = egui::Frame::NONE.fill(if stop {
                    p().stop_line
                } else {
                    Color32::TRANSPARENT
                });
                frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(row_h);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            RichText::new(format!("{:>4}", n + 1))
                                .monospace()
                                .color(if stop { p().value } else { p().dim }),
                        );
                        ui.label(
                            RichText::new(line.replace('\t', "    "))
                                .monospace()
                                .color(p().text),
                        );
                        for full in sigs {
                            let Some(&i) = self.index.get(&full) else {
                                continue;
                            };
                            let v = self.live.state.hist[i].at(at);
                            let leaf = full.rsplit('.').next().unwrap_or(&full);
                            let text = format!(
                                "{leaf}={}",
                                show_value(v, Style::Auto)
                            );
                            if ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(text)
                                            .monospace()
                                            .color(p().value),
                                    )
                                    .sense(Sense::click()),
                                )
                                .on_hover_text(short(&full))
                                .clicked()
                            {
                                add = Some(full.clone());
                            }
                        }
                    });
                });
            }
        });
        if let Some(full) = add {
            m.add(&[full], None);
        }
    }

    /// Extra entries in a lane's context menu.
    pub fn lane_menu(&mut self, ui: &mut egui::Ui, name: &str, m: &Model) {
        if !self.known.contains(name) {
            return;
        }
        ui.separator();
        if ui.button("Watch (stop when it changes)").clicked() {
            self.live.send(&format!("watch {}", short(name)));
            ui.close();
        }
        let at = m.cursor_a.unwrap_or_else(|| self.now());
        let v = self
            .index
            .get(name)
            .and_then(|&i| self.live.state.hist[i].at(at))
            .and_then(as_number);
        if let Some(v) = v
            && ui
                .button(format!("Break when it equals {v} (its value at A)"))
                .clicked()
        {
            self.live.send(&format!("break {}=={v}", short(name)));
            ui.close();
        }
        if ui.button("Print").clicked() {
            self.live.send(&format!("print {}", short(name)));
            ui.close();
        }
    }
}
