//! Tabs: one for each file, or for each analysis of an ngspice raw file. A
//! tab is the time view ([`App`]) or the DC/AC view ([`XyApp`]) with its own
//! windows, zoom and cursors. The left panel lists the files with their
//! signals; any number of them can be unfolded.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{self, Key, Modifiers, RichText};
use rsvsim_wave::raw::{self, RawPlot};
use rsvsim_wave::xy::{self, XyPlot};
use rsvsim_wave::{Source, Zs};

use crate::app::{App, Shot, Start};
use crate::model::{Model, Session, session_path};
use crate::native_menu::{Cmd, Native};
use crate::settings::Settings;
use crate::theme::p;
use crate::xyview::{Layout, XyApp};

/// What a view asks of the window around it (its menus and keys).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// File ▸ Open…: files in tabs of their own.
    Open,
    /// Files in the list only.
    AddFiles,
    CloseTab,
    /// File ▸ MCP Server…
    Mcp,
}

/// What belongs to the window, not to a tab: it moves to the tab in front.
pub struct Chrome<'a> {
    pub settings: &'a mut Settings,
    pub shot: &'a mut Shot,
    pub native: &'a mut Native,
    pub help: &'a mut bool,
    pub about: &'a mut bool,
}

/// What a tab holds.
pub trait Page {
    /// Draw the whole window; `nav` has the tabs and files (none while
    /// debugging).
    fn frame(&mut self, ctx: &egui::Context, nav: Option<&mut Nav>);
    fn chrome(&mut self) -> Chrome<'_>;
    fn asks(&mut self) -> Vec<Ask>;
    /// Show a message in the status bar.
    fn say(&mut self, text: String);
    /// Choose an entry of the menus, for an MCP client.
    fn menu(&mut self, c: Cmd, ctx: &egui::Context);
    /// Whether an entry can be chosen now, and whether it is on.
    fn menu_state(&self, c: Cmd) -> (bool, bool);
    /// The search text of the signal list.
    fn filter(&mut self) -> &mut String;
    fn hint(&self) -> &'static str;
    /// The signals of the file.
    fn signals(&mut self, ui: &mut egui::Ui);
}

pub enum View {
    Time(Box<App>),
    Sweep(Box<XyApp>),
}

impl View {
    pub fn page(&mut self) -> &mut dyn Page {
        match self {
            View::Time(a) => a.as_mut(),
            View::Sweep(a) => a.as_mut(),
        }
    }

    /// Windows, signals, zoom and cursors, to put back later.
    fn state(&self) -> State {
        match self {
            View::Time(a) => State::Time(Box::new(a.state())),
            View::Sweep(a) => State::Sweep(a.layout()),
        }
    }
}

/// How a tab looked.
#[derive(Clone)]
enum State {
    Time(Box<Session>),
    Sweep(Layout),
}

/// The data of a tab: a file, and which analysis of a raw file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Data {
    pub file: PathBuf,
    pub plot: Option<usize>,
}

/// An analysis in a raw file.
#[derive(Clone, Debug, PartialEq)]
struct Analysis {
    /// `AC analysis`; with a number when there are several.
    name: String,
    date: String,
    /// One point (an operating point) is nothing to draw.
    drawable: bool,
}

/// A file of the list.
pub struct Entry {
    pub file: PathBuf,
    /// Of a raw file.
    analyses: Vec<Analysis>,
    /// The analysis shown when the file is chosen.
    first: Option<usize>,
    /// Its analyses are unfolded (for signals see [`Nav::open`]).
    unfolded: bool,
}

impl Entry {
    /// More than one analysis to choose from.
    fn several(&self) -> bool {
        self.analyses.iter().filter(|a| a.drawable).count() > 1
    }
}

#[derive(Debug, PartialEq)]
enum Req {
    OpenDialog,
    AddDialog,
    /// Read it for its signals, without changing the plots.
    List(Data),
    Show(usize),
    Close(usize),
    CloseOthers(usize),
    Detach(usize),
    Reload(PathBuf),
    Remove(PathBuf),
}

/// The tabs and the list of files, drawn inside the view in front.
#[derive(Default)]
pub struct Nav {
    pub files: Vec<Entry>,
    /// The data and title of each tab.
    pub tabs: Vec<(Data, String)>,
    pub active: usize,
    /// The data whose signals are unfolded in the list.
    open: HashSet<Data>,
    /// The views behind the one in front, while a frame is drawn.
    back: Vec<View>,
    reqs: Vec<Req>,
}

fn is_raw(file: &Path) -> bool {
    file.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("raw"))
}

fn read_raw(file: &Path) -> Result<Vec<RawPlot>, String> {
    let bytes = std::fs::read(file)
        .map_err(|e| format!("can't read {}: {e}", file.display()))?;
    raw::parse(&bytes).map_err(|e| format!("{}: {e}", file.display()))
}

/// The analysis to show: the one asked for, a transient one, or the first
/// with data (as `rsvsim plot`).
fn choose(plots: &[RawPlot], want: Option<&str>) -> Result<usize, String> {
    if want.is_none()
        && let Some(i) = plots.iter().position(RawPlot::is_transient)
    {
        return Ok(i);
    }
    let p = xy::pick(plots, want)?;
    Ok(plots.iter().position(|q| std::ptr::eq(p, q)).unwrap_or(0))
}

/// A file read for a tab.
pub enum Loaded {
    Time(Source),
    Sweep(Box<XyPlot>),
}

/// Read `file`; `want` is an analysis of a raw file, as `--analysis`.
pub fn load(
    file: &Path,
    want: Option<&str>,
    csv_unit: Zs,
) -> Result<(Loaded, Data), String> {
    if !is_raw(file) {
        if want.is_some() {
            return Err("--analysis is for ngspice .raw files".into());
        }
        let data = Data {
            file: file.to_path_buf(),
            plot: None,
        };
        return Ok((Loaded::Time(Source::open(file, csv_unit)?), data));
    }
    let plots = read_raw(file)?;
    let i = choose(&plots, want)?;
    let data = Data {
        file: file.to_path_buf(),
        plot: Some(i),
    };
    Ok((loaded(file, &plots[i]), data))
}

fn loaded(file: &Path, p: &RawPlot) -> Loaded {
    if p.is_transient() {
        Loaded::Time(Source::Samples {
            path: file.to_path_buf(),
            sigs: p.signals(),
            about: Some(p.about()),
        })
    } else {
        Loaded::Sweep(Box::new(XyPlot::from_raw(p)))
    }
}

/// The session file of a tab: `<file>.vision.toml`, with a number for a
/// transient analysis that is not the one shown by default.
fn session_of(data: &Data, first: Option<usize>) -> PathBuf {
    match data.plot {
        Some(i) if Some(i) != first => {
            let mut s = data.file.as_os_str().to_owned();
            s.push(format!(".{}", i + 1));
            session_path(Path::new(&s))
        }
        _ => session_path(&data.file),
    }
}

/// The session file of what [`load`] read.
pub fn session_file(data: &Data) -> PathBuf {
    let first = data
        .plot
        .and_then(|_| choose(&read_raw(&data.file).ok()?, None).ok());
    session_of(data, first)
}

fn file_name(file: &Path) -> String {
    file.file_name().map_or_else(
        || file.display().to_string(),
        |f| f.to_string_lossy().into_owned(),
    )
}

/// Another spelling of the same file (`./a.raw`) is the same file.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn entry(file: &Path) -> Result<Entry, String> {
    let (mut analyses, mut first) = (Vec::<Analysis>::new(), None);
    if is_raw(file) {
        let plots = read_raw(file)?;
        first = Some(choose(&plots, None)?);
        for p in &plots {
            let about = p.about();
            let (name, date) =
                about.split_once(" @").unwrap_or((about.as_str(), ""));
            let twins = analyses
                .iter()
                .filter(|a| {
                    a.name == name || a.name.starts_with(&format!("{name} ("))
                })
                .count();
            analyses.push(Analysis {
                name: if twins == 0 {
                    name.to_string()
                } else {
                    format!("{name} ({})", twins + 1)
                },
                date: date.to_string(),
                drawable: p.points.len() > 1,
            });
        }
    } else if !file.is_file() {
        return Err(format!("can't read {}", file.display()));
    }
    Ok(Entry {
        file: file.to_path_buf(),
        analyses,
        first,
        unfolded: true,
    })
}

impl Nav {
    fn entry(&self, file: &Path) -> Option<&Entry> {
        self.files.iter().find(|e| e.file == file)
    }

    /// Put a file in the list; returns the path it is listed under.
    fn add(&mut self, file: &Path) -> Result<PathBuf, String> {
        if let Some(e) = self.files.iter().find(|e| same_file(&e.file, file)) {
            return Ok(e.file.clone());
        }
        self.files.push(entry(file)?);
        Ok(file.to_path_buf())
    }

    /// `inv.raw`, or `inv.raw: AC` for one of several analyses; the folder
    /// too when another file has the same name.
    fn title(&self, data: &Data) -> String {
        let mut t = self.name(&data.file);
        if let (Some(e), Some(i)) = (self.entry(&data.file), data.plot)
            && e.several()
            && let Some(a) = e.analyses.get(i)
        {
            t.push_str(": ");
            t.push_str(&a.name.replacen(" analysis", "", 1));
        }
        t
    }

    fn name(&self, file: &Path) -> String {
        let name = file_name(file);
        let twin = self
            .files
            .iter()
            .any(|e| e.file != file && file_name(&e.file) == name);
        match file.parent().and_then(Path::file_name) {
            Some(dir) if twin => {
                format!("{}/{name}", dir.to_string_lossy())
            }
            _ => name,
        }
    }

    /// The row of tabs above the waves.
    pub fn bar(&mut self, ctx: &egui::Context) {
        if self.tabs.is_empty() {
            return;
        }
        egui::TopBottomPanel::top("tabs").show(ctx, |ui| {
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for i in 0..self.tabs.len() {
                        self.tab(ui, i);
                    }
                    if ui
                        .button("+")
                        .on_hover_text("Open a file in a new tab")
                        .clicked()
                    {
                        self.reqs.push(Req::OpenDialog);
                    }
                });
            });
        });
    }

    fn tab(&mut self, ui: &mut egui::Ui, i: usize) {
        let (data, title) = &self.tabs[i];
        let on = i == self.active;
        let mut text = RichText::new(title);
        if on {
            text = text.strong();
        }
        let r = ui
            .selectable_label(on, text)
            .on_hover_text(data.file.display().to_string());
        let close = ui
            .small_button("×")
            .on_hover_text("Close this tab (Ctrl/⌘ W); the file stays listed");
        ui.add_space(4.0);
        if r.clicked() {
            self.reqs.push(Req::Show(i));
        }
        if close.clicked() || r.middle_clicked() {
            self.reqs.push(Req::Close(i));
        }
        let file = data.file.clone();
        r.context_menu(|ui| {
            let mut pick = |ui: &mut egui::Ui, on: bool, t: &str, r: Req| {
                if ui.add_enabled(on, egui::Button::new(t)).clicked() {
                    self.reqs.push(r);
                    ui.close();
                }
            };
            pick(ui, true, "Open in a separate window", Req::Detach(i));
            pick(ui, true, "Reload the file", Req::Reload(file));
            ui.separator();
            pick(ui, true, "Close", Req::Close(i));
            let others = self.tabs.len() > 1;
            pick(ui, others, "Close the other tabs", Req::CloseOthers(i));
        });
    }

    /// The files, each with its signals when it is unfolded.
    fn list(&mut self, ui: &mut egui::Ui, page: &mut dyn Page) {
        let front = self.tabs.get(self.active).map(|t| t.0.clone());
        for k in 0..self.files.len() {
            let e = &self.files[k];
            let file = e.file.clone();
            let here = front.as_ref().filter(|d| d.file == file);
            let several = e.several();
            let first = Data {
                file: file.clone(),
                plot: e.first,
            };
            // without a choice of analysis, the file itself has the signals
            let r = fold_row(
                ui,
                if several {
                    e.unfolded
                } else {
                    self.open.contains(&first)
                },
                here.is_some() && !several,
                RichText::new(self.name(&file)),
                "",
            )
            .on_hover_text(match e.analyses.as_slice() {
                [a] if !a.date.is_empty() => {
                    format!("{}\n{} @{}", file.display(), a.name, a.date)
                }
                _ => file.display().to_string(),
            });
            if several {
                let e = &mut self.files[k];
                e.unfolded = folding(&r, e.unfolded);
            } else {
                self.fold(&r, &first);
            }
            r.context_menu(|ui| {
                if ui.button("Reload").clicked() {
                    self.reqs.push(Req::Reload(file.clone()));
                    ui.close();
                }
                if ui.button("Remove from the list").clicked() {
                    self.reqs.push(Req::Remove(file.clone()));
                    ui.close();
                }
            });
            if several && self.files[k].unfolded {
                ui.indent(("file", k), |ui| self.analyses(ui, k, here, page));
            } else if !several && self.open.contains(&first) {
                ui.indent(("file", k), |ui| self.signals(ui, &first, page));
            }
        }
    }

    /// A click on a row folds or unfolds its signals. The plots stay.
    fn fold(&mut self, r: &egui::Response, data: &Data) {
        let was = self.open.contains(data);
        let now = folding(r, was);
        if now && !was {
            self.open.insert(data.clone());
            if !self.tabs.iter().any(|t| t.0 == *data) {
                self.reqs.push(Req::List(data.clone()));
            }
        } else if was && !now {
            self.open.remove(data);
        }
    }

    /// The signals of `data`; `page` is the view in front.
    fn signals(&mut self, ui: &mut egui::Ui, data: &Data, page: &mut dyn Page) {
        let Some(i) = self.tabs.iter().position(|t| t.0 == *data) else {
            return; // it is read after this frame
        };
        if i == self.active {
            ui.push_id(data, |ui| page.signals(ui));
            return;
        }
        let Some(v) = self.back.get_mut(i - usize::from(i > self.active))
        else {
            return;
        };
        let behind = v.page();
        // one search box for the whole list
        behind.filter().clone_from(page.filter());
        let area = ui.push_id(data, |ui| behind.signals(ui)).response.rect;
        // using one of its signals needs its plots: go there first
        let visible = area.intersect(ui.clip_rect());
        let pressed = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| visible.contains(p))
        });
        if pressed && ui.ui_contains_pointer() {
            self.reqs.push(Req::Show(i));
        }
    }

    fn analyses(
        &mut self,
        ui: &mut egui::Ui,
        k: usize,
        here: Option<&Data>,
        page: &mut dyn Page,
    ) {
        let file = self.files[k].file.clone();
        for (i, a) in self.files[k].analyses.clone().iter().enumerate() {
            let on = here.is_some_and(|d| d.plot == Some(i));
            let data = Data {
                file: file.clone(),
                plot: Some(i),
            };
            let time = a.date.split_once(' ').map_or("", |d| d.1);
            let r = ui
                .add_enabled_ui(a.drawable, |ui| {
                    fold_row(
                        ui,
                        self.open.contains(&data),
                        on,
                        RichText::new(&a.name),
                        time,
                    )
                })
                .inner
                .on_hover_text(&a.date)
                .on_disabled_hover_text("One point: nothing to draw");
            self.fold(&r, &data);
            if self.open.contains(&data) {
                ui.indent(("analysis", i), |ui| self.signals(ui, &data, page));
            }
        }
    }
}

/// Whether a row is unfolded after this frame: a click changes it; the second
/// click of a double click does not change it back.
fn folding(r: &egui::Response, open: bool) -> bool {
    if r.double_clicked() || r.triple_clicked() {
        true
    } else {
        open ^ r.clicked()
    }
}

/// A line of the list: a triangle, the name and a dim note.
fn fold_row(
    ui: &mut egui::Ui,
    open: bool,
    on: bool,
    name: RichText,
    note: &str,
) -> egui::Response {
    let mark = if open { "⏷" } else { "⏵" };
    let mut job = egui::text::LayoutJob::default();
    let style = ui.style().clone();
    let (font, align) = (egui::FontSelection::Default, egui::Align::Center);
    let dim = |t: &str| RichText::new(t.to_string()).color(p().dim);
    dim(&format!("{mark} ")).append_to(&mut job, &style, font.clone(), align);
    name.append_to(&mut job, &style, font.clone(), align);
    if !note.is_empty() {
        dim(&format!("  {note}")).append_to(&mut job, &style, font, align);
    }
    ui.selectable_label(on, job)
}

/// The left panel of a view.
pub fn side(ui: &mut egui::Ui, mut nav: Option<&mut Nav>, page: &mut dyn Page) {
    // keep the panel's width (default or dragged), not the content's
    ui.set_min_width(ui.max_rect().width());
    if let Some(nav) = nav.as_deref_mut() {
        ui.horizontal(|ui| {
            ui.strong("Files");
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                let add = ui.button("+ Add files").on_hover_text(
                    "List more files (or drop them on the window); click one \
                     to see its signals",
                );
                if add.clicked() {
                    nav.reqs.push(Req::AddDialog);
                }
            });
        });
    }
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.text_edit_singleline(page.filter());
    });
    ui.label(RichText::new(page.hint()).color(p().dim));
    ui.separator();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| match nav {
            Some(nav) => nav.list(ui, page),
            None => page.signals(ui),
        });
}

/// The window: its tabs, of which the one in front draws.
pub struct Shell {
    /// One for each of `nav.tabs`; without tabs, an empty time view.
    pub views: Vec<View>,
    pub nav: Nav,
    /// Debugging: one view, no tabs.
    pub live: bool,
    /// Of CSV files without a unit.
    pub csv_unit: Zs,
    /// How closed tabs looked, for when they are opened again.
    closed: HashMap<Data, State>,
    /// Session files written for separate windows.
    temp: Vec<PathBuf>,
    /// MCP clients in this window.
    pub mcp: crate::mcp::Panel,
}

impl Shell {
    /// A window for `view`; `data` is what it shows (none: no file yet).
    pub fn new(view: View, data: Option<Data>, csv_unit: Zs) -> Shell {
        let mut s = Shell {
            views: vec![view],
            nav: Nav::default(),
            live: false,
            csv_unit,
            closed: HashMap::new(),
            temp: Vec::new(),
            mcp: Default::default(),
        };
        if let Some(d) = data {
            if let Err(e) = s.nav.add(&d.file) {
                s.say(e);
            }
            let first = s.nav.entry(&d.file).and_then(|e| e.first);
            if let View::Time(a) = &mut s.views[0] {
                a.session = session_of(&d, first);
            }
            s.nav.open.insert(d.clone());
            s.nav.tabs.push((d, String::new()));
            s.titles();
        }
        s
    }

    pub fn live(view: View) -> Shell {
        let mut s = Shell::new(view, None, 1);
        s.live = true;
        s
    }

    pub fn chrome(&mut self) -> Chrome<'_> {
        self.front().chrome()
    }

    pub fn front(&mut self) -> &mut dyn Page {
        self.views[self.nav.active].page()
    }

    pub fn say(&mut self, text: String) {
        self.front().say(text);
    }

    fn titles(&mut self) {
        let t: Vec<String> =
            self.nav.tabs.iter().map(|t| self.nav.title(&t.0)).collect();
        for (tab, t) in self.nav.tabs.iter_mut().zip(t) {
            tab.1 = t;
        }
    }

    /// One frame of the window.
    pub fn frame(&mut self, ctx: &egui::Context) {
        crate::mcp::step(self, ctx);
        if self.live {
            self.front().frame(ctx, None);
            if self.front().asks().contains(&Ask::Mcp) {
                self.mcp.open = true;
            }
            self.mcp.window(ctx);
            return;
        }
        self.keys(ctx);
        let i = self.nav.active;
        // the list shows signals of the views behind too
        let mut front = self.views.remove(i);
        self.nav.back = std::mem::take(&mut self.views);
        front.page().frame(ctx, Some(&mut self.nav));
        self.views = std::mem::take(&mut self.nav.back);
        self.views.insert(i, front);
        self.mcp.window(ctx);
        for a in self.front().asks() {
            self.nav.reqs.push(match a {
                Ask::Open => Req::OpenDialog,
                Ask::AddFiles => Req::AddDialog,
                Ask::CloseTab => Req::Close(i),
                Ask::Mcp => {
                    self.mcp.open = true;
                    continue;
                }
            });
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_files(&dropped);
        }
        let before = self.window_title();
        for r in std::mem::take(&mut self.nav.reqs) {
            self.handle(r);
            ctx.request_repaint();
        }
        let after = self.window_title();
        if before != after {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(after));
        }
    }

    pub fn window_title(&self) -> String {
        if self.live
            && let Some(View::Time(a)) = self.views.first()
            && let Some(lv) = &a.live
        {
            return format!("rsvsim vision — debug {}", lv.live.state.top);
        }
        match self.nav.tabs.get(self.nav.active) {
            Some((_, t)) => format!("rsvsim vision — {t}"),
            None => "rsvsim vision".into(),
        }
    }

    /// Ctrl+Tab and Ctrl+PageUp/PageDown go to another tab.
    fn keys(&mut self, ctx: &egui::Context) {
        let n = self.nav.tabs.len();
        if n < 2 {
            return;
        }
        let (next, back) = ctx.input_mut(|i| {
            let shift = Modifiers::CTRL | Modifiers::SHIFT;
            let back = i.consume_key(shift, Key::Tab)
                || i.consume_key(Modifiers::CTRL, Key::PageUp);
            let next = i.consume_key(Modifiers::CTRL, Key::Tab)
                || i.consume_key(Modifiers::CTRL, Key::PageDown);
            (next, back)
        });
        if next {
            self.show((self.nav.active + 1) % n);
        } else if back {
            self.show((self.nav.active + n - 1) % n);
        }
    }

    fn handle(&mut self, r: Req) {
        match r {
            Req::OpenDialog => {
                let picked = crate::help::pick_waveforms(self.folder());
                for f in &picked {
                    self.open_file(f);
                }
            }
            Req::AddDialog => {
                let picked = crate::help::pick_waveforms(self.folder());
                self.add_files(&picked);
            }
            Req::List(d) => {
                if let Err(e) = self.place(d.clone()) {
                    self.nav.open.remove(&d);
                    self.say(e);
                }
            }
            Req::Show(i) => self.show(i),
            Req::Close(i) => self.close(i),
            Req::CloseOthers(i) => {
                self.show(i);
                for k in (0..self.nav.tabs.len()).rev().filter(|k| *k != i) {
                    self.close(k);
                }
            }
            Req::Detach(i) => {
                let r = self.detach(i);
                self.say(r.unwrap_or_else(|e| e));
            }
            Req::Reload(f) => {
                let r = self.reload(&f);
                self.say(r.unwrap_or_else(|e| e));
            }
            Req::Remove(f) => {
                for i in (0..self.nav.tabs.len()).rev() {
                    if self.nav.tabs[i].0.file == f {
                        self.close(i);
                    }
                }
                self.nav.files.retain(|e| e.file != f);
                self.closed.retain(|d, _| d.file != f);
                self.nav.open.retain(|d| d.file != f);
                self.titles();
            }
        }
    }

    /// A file near which a dialog starts.
    fn folder(&self) -> Option<&Path> {
        self.nav
            .tabs
            .get(self.nav.active)
            .map(|t| t.0.file.as_path())
            .or(self.nav.files.last().map(|e| e.file.as_path()))
    }

    /// The other files of the command line; only a problem is told.
    pub fn list_files(&mut self, files: &[PathBuf]) {
        let (_, problems) = self.list(files);
        if !problems.is_empty() {
            self.say(problems.join("; "));
        }
    }

    /// List files without showing them.
    fn add_files(&mut self, files: &[PathBuf]) {
        if files.is_empty() {
            return;
        }
        let (n, mut problems) = self.list(files);
        let s = if n == 1 { "" } else { "s" };
        problems.insert(0, format!("added {n} file{s} to the list"));
        self.say(problems.join("; "));
    }

    /// How many are new, and what could not be read.
    fn list(&mut self, files: &[PathBuf]) -> (usize, Vec<String>) {
        let (mut n, mut problems) = (0, Vec::new());
        for f in files {
            let had = self.nav.files.len();
            match self.nav.add(f) {
                Ok(_) => n += self.nav.files.len() - had,
                Err(e) => problems.push(e),
            }
        }
        self.titles();
        (n, problems)
    }

    /// File ▸ Open…: a file in a tab; one that is open is read again.
    fn open_file(&mut self, file: &Path) {
        if let Err(e) = self.open_analysis(file, None) {
            self.say(e);
        }
    }

    /// [`Shell::open_file`]; `want` is an analysis of a raw file.
    pub fn open_analysis(
        &mut self,
        file: &Path,
        want: Option<&str>,
    ) -> Result<(), String> {
        let r = self.nav.add(file).and_then(|f| {
            // before the analysis is looked for: the file may be new
            let again = self.nav.tabs.iter().any(|t| t.0.file == f);
            let note = if again { Some(self.reload(&f)?) } else { None };
            let plot = match want {
                Some(_) if !is_raw(&f) => {
                    return Err("an analysis is for ngspice .raw files".into());
                }
                Some(w) => Some(choose(&read_raw(&f)?, Some(w))?),
                None => self.nav.entry(&f).and_then(|e| e.first),
            };
            self.open(Data { file: f, plot })?;
            if let Some(t) = note {
                self.say(t);
            }
            Ok(())
        });
        self.titles();
        r
    }

    /// Go to the tab of `data`, or open one.
    fn open(&mut self, data: Data) -> Result<(), String> {
        let i = self.place(data)?;
        self.show(i);
        self.unfold(i);
        Ok(())
    }

    /// The tab of `data`; a new one stays behind the one in front.
    fn place(&mut self, data: Data) -> Result<usize, String> {
        if let Some(i) = self.nav.tabs.iter().position(|t| t.0 == data) {
            return Ok(i);
        }
        let first = self.nav.entry(&data.file).and_then(|e| e.first);
        let l = match data.plot {
            None => Loaded::Time(Source::open(&data.file, self.csv_unit)?),
            Some(i) => {
                let plots = read_raw(&data.file)?;
                let p = plots
                    .get(i)
                    .ok_or("the file has changed: right-click it, Reload")?;
                loaded(&data.file, p)
            }
        };
        let was = self.closed.remove(&data);
        let mut msg = format!("opened {}", data.file.display());
        let view = match l {
            Loaded::Time(source) => {
                let mut m = Model::new(source);
                m.csv_unit = self.csv_unit;
                let sp = session_of(&data, first);
                let session = match was {
                    Some(State::Time(s)) => Some(Ok(*s)),
                    _ if sp.is_file() => Some(Model::load_session(&sp)),
                    _ => None,
                };
                match session {
                    Some(Ok(s)) => {
                        let problems = m.apply(&s);
                        if !problems.is_empty() {
                            msg += &format!("; {}", problems.join("; "));
                        }
                    }
                    Some(Err(e)) => msg += &format!("; {e}"),
                    None => {}
                }
                let mut a = App::new(m, Start::plain(msg));
                a.session = sp;
                View::Time(Box::new(a))
            }
            Loaded::Sweep(plot) => {
                let mut a = XyApp::open(*plot, data.file.clone());
                if let Some(State::Sweep(l)) = was {
                    a.apply(&l);
                }
                a.say(msg);
                View::Sweep(Box::new(a))
            }
        };
        if self.nav.tabs.is_empty() {
            // it takes the place of the empty view
            self.views.push(view);
            self.swap_chrome(0, 1);
            self.views.remove(0);
            self.nav.tabs.push((data, String::new()));
        } else {
            self.views.push(view);
            self.nav.tabs.push((data, String::new()));
        }
        self.titles();
        Ok(self.nav.tabs.len() - 1)
    }

    /// List the signals of tab `i`.
    fn unfold(&mut self, i: usize) {
        let Some((d, _)) = self.nav.tabs.get(i) else {
            return;
        };
        self.nav.open.insert(d.clone());
        if let Some(e) = self.nav.files.iter_mut().find(|e| e.file == d.file) {
            e.unfolded = true;
        }
    }

    /// Bring tab `i` to the front.
    pub fn show(&mut self, i: usize) {
        let old = self.nav.active;
        if i >= self.views.len() || i == old {
            return;
        }
        self.swap_chrome(old, i);
        self.nav.active = i;
        self.unfold(i);
    }

    fn swap_chrome(&mut self, a: usize, b: usize) {
        let Ok([a, b]) = self.views.get_disjoint_mut([a, b]) else {
            return;
        };
        let (a, b) = (a.page().chrome(), b.page().chrome());
        std::mem::swap(a.settings, b.settings);
        std::mem::swap(a.shot, b.shot);
        std::mem::swap(a.native, b.native);
        std::mem::swap(a.help, b.help);
        std::mem::swap(a.about, b.about);
    }

    pub fn close(&mut self, i: usize) {
        if i >= self.nav.tabs.len() {
            return;
        }
        let state = self.views[i].state();
        if self.nav.tabs.len() == 1 {
            let mut m = Model::new(Source::Samples {
                path: PathBuf::new(),
                sigs: Vec::new(),
                about: None,
            });
            m.csv_unit = self.csv_unit;
            let empty = App::new(m, Start::plain(String::new()));
            self.views.push(View::Time(Box::new(empty)));
            self.swap_chrome(0, 1);
        } else if i == self.nav.active {
            // the next one, or the one before the last
            let n = self.nav.tabs.len();
            self.show(if i + 1 < n { i + 1 } else { i - 1 });
        }
        self.views.remove(i);
        let (data, _) = self.nav.tabs.remove(i);
        self.nav.open.remove(&data);
        self.closed.insert(data, state);
        if self.nav.active > i {
            self.nav.active -= 1;
        }
    }

    /// Read a file again (after another simulation); its tabs keep their
    /// signals, windows and zoom.
    fn reload(&mut self, file: &Path) -> Result<String, String> {
        let mut new = entry(file)?;
        let plots = if is_raw(file) {
            read_raw(file)?
        } else {
            Vec::new()
        };
        let Some(old) = self.nav.files.iter_mut().find(|e| e.file == file)
        else {
            return Err(format!("{} is not listed", file.display()));
        };
        new.unfolded = old.unfolded;
        let old = std::mem::replace(old, new);
        let new = self.nav.entry(file).map(|e| e.analyses.clone());
        let mut problems = Vec::new();
        let mut moved = Vec::new();
        for i in 0..self.nav.tabs.len() {
            let data = &mut self.nav.tabs[i].0;
            if data.file != file {
                continue;
            }
            let l = match data.plot {
                None => Loaded::Time(Source::open(file, self.csv_unit)?),
                Some(k) => {
                    // the same analysis, which may have another place now
                    let name = old.analyses.get(k).map(|a| &a.name);
                    let k = new
                        .iter()
                        .flatten()
                        .position(|a| Some(&a.name) == name);
                    let Some(k) = k else {
                        problems.push(format!(
                            "{} is no longer in the file",
                            name.map_or("the analysis", |n| n.as_str())
                        ));
                        continue;
                    };
                    if self.nav.open.remove(data) {
                        moved.push(Data {
                            file: file.to_path_buf(),
                            plot: Some(k),
                        });
                    }
                    data.plot = Some(k);
                    loaded(file, &plots[k])
                }
            };
            match (&mut self.views[i], l) {
                (View::Time(a), Loaded::Time(s)) => {
                    problems.extend(a.reload(s));
                }
                (View::Sweep(a), Loaded::Sweep(p)) => {
                    problems.extend(a.reload(*p));
                }
                _ => problems.push("the analysis has changed its kind".into()),
            }
        }
        self.nav.open.extend(moved);
        self.titles();
        problems.insert(0, format!("read {} again", file.display()));
        Ok(problems.join("; "))
    }

    /// Show tab `i` in a window of its own too, next to this one.
    fn detach(&mut self, i: usize) -> Result<String, String> {
        let Some((data, title)) = self.nav.tabs.get(i).cloned() else {
            return Err("no such tab".into());
        };
        let text = match self.views[i].state() {
            State::Time(s) => toml::to_string(&s),
            State::Sweep(l) => toml::to_string(&l),
        }
        .map_err(|e| format!("can't write the layout: {e}"))?;
        let path = std::env::temp_dir().join(format!(
            "rsvsim-vision-{}-{}.toml",
            std::process::id(),
            self.temp.len()
        ));
        std::fs::write(&path, text)
            .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        self.temp.push(path.clone());
        crate::help::open_in_new_window(&data.file, data.plot, &path)?;
        Ok(format!("opened {title} in a separate window"))
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        for f in &self.temp {
            let _ = std::fs::remove_file(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, Rect, Vec2};

    fn tran(end: f64, date: &str) -> String {
        format!(
            "Title: t\nDate: {date}\nPlotname: Transient Analysis\n\
             Flags: real\nNo. Variables: 3\nNo. Points: 3\nVariables:\n\
             \t0\ttime\ttime\n\t1\tv(in)\tvoltage\n\t2\tv(out)\tvoltage\n\
             Values:\n0\t0\n\t0\n\t1\n1\t{}\n\t1\n\t0\n2\t{end}\n\t1\n\t0\n",
            end / 2.0
        )
    }

    fn sweep(name: &str, x: &str, kind: &str) -> String {
        format!(
            "Title: t\nDate: Sat Dec 26 11:20:02  2026\nPlotname: {name}\n\
             Flags: real\nNo. Variables: 2\nNo. Points: 2\nVariables:\n\
             \t0\t{x}\t{kind}\n\t1\tv(out)\tvoltage\nValues:\n\
             0\t1\n\t0\n1\t2\n\t3\n"
        )
    }

    const OP: &str = "Title: t\nPlotname: Operating Point\nFlags: real\n\
        No. Variables: 1\nNo. Points: 1\nVariables:\n\t0\tv(out)\tvoltage\n\
        Values:\n0\t1\n";
    const D: &str = "Sat Dec 26 11:17:10  2026";

    /// `tran.raw` with one analysis, `many.raw` with OP, AC, DC and two
    /// transient ones.
    fn files() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("tran.raw"), d.path().join("many.raw"));
        std::fs::write(&a, tran(1e-6, D)).unwrap();
        let many = [
            OP.to_string(),
            sweep("AC Analysis", "frequency", "frequency"),
            sweep("DC transfer characteristic", "v-sweep", "voltage"),
            tran(1e-6, D),
            tran(2e-6, D),
        ];
        std::fs::write(&b, many.concat()).unwrap();
        (d, a, b)
    }

    fn shell(file: &Path) -> Shell {
        let empty = Model::new(Source::Samples {
            path: PathBuf::new(),
            sigs: Vec::new(),
            about: None,
        });
        let app = App::new(empty, Start::plain(String::new()));
        let mut s = Shell::new(View::Time(Box::new(app)), None, 1);
        s.open_file(file);
        s
    }

    fn titles(s: &Shell) -> Vec<&str> {
        s.nav.tabs.iter().map(|t| t.1.as_str()).collect()
    }

    fn time(s: &mut Shell, i: usize) -> &mut App {
        match &mut s.views[i] {
            View::Time(a) => a,
            View::Sweep(_) => panic!("a DC/AC view"),
        }
    }

    fn data(file: &Path, plot: usize) -> Data {
        Data {
            file: file.into(),
            plot: Some(plot),
        }
    }

    /// Frames of the whole window; returns the texts of the last one.
    fn frames(s: &mut Shell, batches: Vec<Vec<Event>>) -> Vec<(String, Pos2)> {
        let ctx = egui::Context::default();
        let mut texts = Vec::new();
        for (n, events) in batches.into_iter().enumerate() {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1200.0, 700.0),
                )),
                time: Some(n as f64 * 0.05),
                events,
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| s.frame(ctx));
            texts.clear();
            for c in &out.shapes {
                if let egui::Shape::Text(t) = &c.shape {
                    let at = t.pos + t.galley.size() / 2.0;
                    texts.push((t.galley.text().to_string(), at));
                }
            }
        }
        texts
    }

    /// Click the text that contains `what` (the `n`th, from the top left).
    fn click(s: &mut Shell, what: &str, n: usize, times: usize) {
        let t = frames(s, vec![vec![], vec![], vec![]]);
        let at = t
            .iter()
            .filter(|t| t.0.contains(what))
            .nth(n)
            .unwrap_or_else(|| panic!("no {what} in {t:?}"))
            .1;
        let button = |pressed| {
            vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]
        };
        let mut b = vec![vec![], vec![Event::PointerMoved(at)], vec![]];
        for _ in 0..times {
            b.push(button(true));
            b.push(button(false));
        }
        b.extend([vec![], vec![]]);
        frames(s, b);
    }

    #[test]
    fn files_open_in_tabs() {
        let (_d, a, b) = files();
        let mut s = shell(&a);
        assert_eq!(titles(&s), ["tran.raw"], "the empty view is replaced");
        assert_eq!(s.window_title(), "rsvsim vision — tran.raw");
        // listed only
        s.add_files(std::slice::from_ref(&b));
        assert_eq!((s.nav.files.len(), s.nav.tabs.len()), (2, 1));
        s.add_files(&[b.clone(), "missing.raw".into()]);
        assert_eq!(s.nav.files.len(), 2);
        // the default analysis is the first transient one; then the others
        s.open_file(&b);
        s.open(data(&b, 1)).unwrap();
        s.open(data(&b, 2)).unwrap();
        s.open(data(&b, 4)).unwrap();
        assert_eq!(
            titles(&s),
            [
                "tran.raw",
                "many.raw: Transient",
                "many.raw: AC",
                "many.raw: DC",
                "many.raw: Transient (2)"
            ]
        );
        assert_eq!(s.nav.active, 4);
        let end = time(&mut s, 1).m.end;
        assert_eq!(time(&mut s, 4).m.end, 2 * end);
        // choosing one that is open goes to its tab
        s.open(data(&b, 1)).unwrap();
        assert_eq!((s.nav.active, s.nav.tabs.len()), (2, 5));
        // each tab saves its own session
        let session = time(&mut s, 1).session.clone();
        assert_ne!(session, time(&mut s, 4).session);
        assert_eq!(time(&mut s, 1).session, session_path(&b));
    }

    #[test]
    fn tabs_keep_their_own_view_and_share_the_window() {
        let (_d, a, b) = files();
        let mut s = shell(&a);
        time(&mut s, 0).m.add_window();
        time(&mut s, 0).m.cursor_a = Some(5);
        s.chrome().settings.prefs.names = Some(123);
        s.open(data(&a, 0)).unwrap();
        s.nav.add(&b).unwrap();
        s.open(data(&b, 1)).unwrap();
        assert_eq!(s.chrome().settings.prefs.names, Some(123));
        // closed and opened again: as it was
        s.handle(Req::Close(0));
        assert_eq!((titles(&s), s.nav.active), (vec!["many.raw: AC"], 0));
        s.open(data(&a, 0)).unwrap();
        assert_eq!(time(&mut s, 1).m.windows, 2);
        assert_eq!(time(&mut s, 1).m.cursor_a, Some(5));
        // the last one: the empty window; the files stay listed
        s.handle(Req::Close(1));
        s.handle(Req::Close(0));
        assert_eq!((s.nav.tabs.len(), s.views.len()), (0, 1));
        assert_eq!(s.window_title(), "rsvsim vision");
        assert_eq!(s.nav.files.len(), 2);
        assert_eq!(s.chrome().settings.prefs.names, Some(123));
        // removing a file closes its tabs
        s.open_file(&b);
        s.open(data(&b, 2)).unwrap();
        s.open(data(&a, 0)).unwrap();
        s.handle(Req::Remove(b));
        assert_eq!((titles(&s), s.nav.active), (vec!["tran.raw"], 0));
        assert_eq!(s.nav.files.len(), 1);
    }

    #[test]
    fn reload_keeps_the_layout() {
        let (_d, a, b) = files();
        let mut s = shell(&a);
        let old_end = time(&mut s, 0).m.end;
        let names = time(&mut s, 0).m.names.clone();
        time(&mut s, 0).m.add(&names, None);
        time(&mut s, 0).m.merge_all(true);
        let lanes = time(&mut s, 0).m.lanes.clone();
        s.nav.add(&b).unwrap();
        s.open(data(&b, 2)).unwrap();
        // another run: longer, and many.raw has its DC first
        std::fs::write(&a, tran(4e-6, "Sat Dec 26 12:00:00  2026")).unwrap();
        let dc = sweep("DC transfer characteristic", "v-sweep", "voltage");
        std::fs::write(&b, dc + &tran(1e-6, D)).unwrap();
        s.handle(Req::Reload(a.clone()));
        s.handle(Req::Reload(b.clone()));
        let m = &time(&mut s, 0).m;
        assert_eq!((m.end, m.view.to), (4 * old_end, 4.0 * old_end as f64));
        assert_eq!(m.lanes, lanes);
        assert_eq!(
            m.source.about(),
            Some("Transient analysis @2026-12-26 12:00:00")
        );
        assert_eq!(s.nav.tabs[1].0, data(&b, 0));
        // a file that is gone leaves the tab as it was
        std::fs::remove_file(&a).unwrap();
        s.handle(Req::Reload(a));
        assert_eq!(time(&mut s, 0).m.end, 4 * old_end);
    }

    #[test]
    fn a_sweep_layout_survives_a_file() {
        let (_d, _, b) = files();
        let mut s = shell(&b);
        s.open(data(&b, 2)).unwrap();
        let State::Sweep(l) = s.views[1].state() else {
            panic!("a time view");
        };
        let text = toml::to_string(&l).unwrap();
        assert_eq!(toml::from_str::<Layout>(&text).unwrap(), l);
    }

    #[test]
    fn the_list_and_the_tabs_are_clicked() {
        let (_d, a, b) = files();
        let mut s = shell(&a);
        s.add_files(std::slice::from_ref(&b));
        let t = frames(&mut s, vec![vec![], vec![]]);
        let has = |t: &[(String, Pos2)], w: &str| t.iter().any(|t| t.0 == w);
        assert!(has(&t, "〰 v(out)") && has(&t, "+ Add files"), "{t:?}");
        assert!(time(&mut s, 0).m.lanes.is_empty(), "nothing is plotted");
        // an analysis of the other file: its signals are listed too, and
        // the plots in front stay
        click(&mut s, "AC analysis", 0, 1);
        assert_eq!(titles(&s), ["tran.raw", "many.raw: AC"]);
        assert_eq!(s.nav.active, 0);
        let listed = |s: &mut Shell| {
            let t = frames(s, vec![vec![], vec![]]);
            t.iter().filter(|t| t.0 == "〰 v(out)").count()
        };
        assert_eq!(listed(&mut s), 2);
        // a click folds one of them, a double click leaves it listed
        click(&mut s, "AC analysis", 0, 1);
        assert_eq!(listed(&mut s), 1);
        click(&mut s, "AC analysis", 0, 2);
        assert_eq!((listed(&mut s), s.nav.active), (2, 0));
        // an operating point has nothing to draw
        click(&mut s, "Operating Point", 0, 1);
        assert_eq!(s.nav.tabs.len(), 2);
        // a double click adds the signal to its own file's tab
        let View::Sweep(x) = &s.views[1] else {
            panic!("a time view");
        };
        let before = toml::to_string(&x.layout()).unwrap();
        click(&mut s, "〰 v(out)", 1, 2);
        assert_eq!(s.nav.active, 1, "its tab comes to the front");
        assert_eq!(listed(&mut s), 2, "the other file stays unfolded");
        assert!(time(&mut s, 0).m.lanes.is_empty());
        let View::Sweep(x) = &s.views[1] else {
            panic!("a time view");
        };
        let after = toml::to_string(&x.layout()).unwrap();
        let n = |t: &str| t.matches("[[panels]]").count();
        assert_eq!(n(&after), n(&before) + 1);
        // back to the first file through one of its signals
        click(&mut s, "〰 v(in)", 0, 1);
        assert_eq!((s.nav.active, s.nav.tabs.len()), (0, 2));
        // the cross of the first tab
        click(&mut s, "×", 0, 1);
        assert_eq!(titles(&s), ["many.raw: AC"]);
    }

    #[test]
    fn files_of_the_same_name_show_their_folder() {
        let (d, a, _b) = files();
        let sub = d.path().join("slow");
        std::fs::create_dir(&sub).unwrap();
        let other = sub.join("tran.raw");
        std::fs::copy(&a, &other).unwrap();
        let mut s = shell(&a);
        s.open_file(&other);
        assert_eq!(titles(&s)[1], "slow/tran.raw");
        // the same file, written another way
        s.open_file(&sub.join("..").join("tran.raw"));
        assert_eq!((s.nav.tabs.len(), s.nav.active), (2, 0));
    }
}
