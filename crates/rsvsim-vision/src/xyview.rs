//! The window for DC and AC analyses (P8e): stacked panels over the swept
//! quantity (log frequency for AC, linear for DC sweeps), families of curves,
//! two cursors with ΔX (and decades/octaves on a log axis), and a readout of
//! every curve at cursor A. Data and specs come from `rsvsim_wave::xy`, the
//! same as `rsvsim plot`.

use std::path::{Path, PathBuf};

use crate::theme::p;

use eframe::egui::{
    self, Align2, CornerRadius, FontId, Key, PointerButton, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Vec2,
};
use rsvsim_wave::{
    raw,
    xy::{self, Series, XyPlot, nice_ticks, si},
};

const AXIS_H: f32 = 40.0;
const MAX_WINDOWS: usize = crate::model::Model::MAX_WINDOWS;
const MIN_PANEL_H: f32 = 50.0;
/// The values of another axis, right of a panel.
const AXIS_W: f32 = 62.0;

/// The DC/AC plot of a raw file, if `file` is a raw file whose chosen
/// analysis isn't a transient one (same rule as `rsvsim plot`).
pub fn xy_for(
    file: &Path,
    analysis: Option<&str>,
) -> Result<Option<XyPlot>, String> {
    let is_raw = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("raw"));
    if !is_raw {
        return match analysis {
            Some(_) => Err("--analysis is for ngspice .raw files".into()),
            None => Ok(None),
        };
    }
    let bytes = std::fs::read(file)
        .map_err(|e| format!("can't read {}: {e}", file.display()))?;
    let plots =
        raw::parse(&bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    let chosen = match analysis {
        Some(a) => Some(xy::pick(&plots, Some(a))?),
        None if plots.iter().any(|p| p.is_transient()) => None,
        None => Some(xy::pick(&plots, None)?),
    };
    Ok(chosen.filter(|p| !p.is_transient()).map(XyPlot::from_raw))
}

/// One panel: the spec it came from and its data.
pub struct Panel {
    pub spec: String,
    pub series: Series,
    /// The merged signals (one for a plain panel).
    parts: Vec<(String, Series)>,
    /// The unit of each curve.
    units: Vec<String>,
    /// The window it is in, from 0.
    window: usize,
    /// Its height relative to the others.
    size: f32,
}

impl Panel {
    fn new(spec: String, series: Series) -> Self {
        Panel::merged(vec![(spec, series)], 0)
    }

    /// Several signals in one panel; every curve is labelled with its
    /// signal, and each unit has an axis.
    fn merged(parts: Vec<(String, Series)>, window: usize) -> Self {
        let join = |f: &dyn Fn(&(String, Series)) -> String| {
            parts.iter().map(f).collect::<Vec<_>>().join(", ")
        };
        let mut p = Panel {
            spec: join(&|p| p.0.clone()),
            series: Series {
                name: join(&|p| p.1.name.clone()),
                unit: parts[0].1.unit.clone(),
                curves: Vec::new(),
            },
            parts: Vec::new(),
            units: Vec::new(),
            window,
            size: 1.0,
        };
        for (_, s) in &parts {
            for c in &s.curves {
                let mut c = c.clone();
                if parts.len() > 1 {
                    c.label = Some(match c.label {
                        Some(l) => format!("{} {l}", s.name),
                        None => s.name.clone(),
                    });
                }
                p.series.curves.push(c);
                p.units.push(s.unit.clone());
            }
        }
        p.parts = parts;
        p
    }

    /// The axis of each curve, and the axes' units.
    fn axes(&self) -> (Vec<usize>, Vec<&str>) {
        let mut names: Vec<&str> = Vec::new();
        let axis = self
            .units
            .iter()
            .map(|u| {
                names.iter().position(|n| n == u).unwrap_or_else(|| {
                    names.push(u);
                    names.len() - 1
                })
            })
            .collect();
        (axis, names)
    }

    /// For an exported plot, which has one axis a panel: a series for each
    /// unit.
    fn by_unit(&self) -> Vec<Series> {
        let (_, units) = self.axes();
        if units.len() < 2 {
            return vec![self.series.clone()];
        }
        units
            .iter()
            .map(|u| {
                let parts =
                    self.parts.iter().filter(|p| p.1.unit == *u).cloned();
                Panel::merged(parts.collect(), 0).series
            })
            .collect()
    }
}

/// Where a dragged panel would go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drop {
    /// Into this panel.
    Merge(usize),
    /// Before or after (true) this panel, or at the end of a window; one
    /// more than there are is a new window.
    Place(Option<(usize, bool)>, usize),
}

/// Sensible first panels: AC → the "output" voltage as dB and phase; DC →
/// up to four vectors that change along the sweep.
pub fn default_specs(p: &XyPlot) -> Vec<String> {
    let names = p.names();
    if p.complex {
        let volt: Vec<&String> =
            names.iter().filter(|n| n.starts_with("v(")).collect();
        let pick = volt
            .iter()
            .find(|n| n.contains("out"))
            .or(volt.last())
            .copied()
            .or(names.first());
        return pick
            .map_or_else(Vec::new, |n| vec![n.clone(), format!("{n}:phase")]);
    }
    // vectors that vary along each curve and aren't the swept value itself
    let mut found: Vec<(bool, String, f64, String)> = Vec::new();
    for n in names {
        let Ok(s) = p.series(n) else { continue };
        let ranges: Vec<f64> =
            s.curves
                .iter()
                .map(|c| {
                    let (lo, hi) = c.points.iter().fold(
                        (f64::INFINITY, f64::NEG_INFINITY),
                        |(l, h), p| (l.min(p.1), h.max(p.1)),
                    );
                    if hi - lo > 1e-12 * hi.abs().max(lo.abs()).max(1e-15) {
                        hi - lo
                    } else {
                        0.0
                    }
                })
                .collect();
        let span = ranges.iter().copied().fold(0.0, f64::max);
        let is_x = s.curves.iter().all(|c| {
            c.points
                .iter()
                .all(|(x, y)| (x - y).abs() <= 1e-12 * x.abs().max(1e-12))
        });
        if span > 0.0 && !is_x {
            found.push((s.unit != "A", n.clone(), span, s.unit.clone()));
        }
    }
    // leave out leakage-sized vectors (pA next to mA of the same unit)
    let biggest = |u: &str| {
        found
            .iter()
            .filter(|f| f.3 == u)
            .map(|f| f.2)
            .fold(0.0, f64::max)
    };
    let mut out: Vec<(bool, String)> = found
        .iter()
        .filter(|f| f.2 >= 1e-6 * biggest(&f.3))
        .map(|f| (f.0, f.1.clone()))
        .collect();
    out.sort_by_key(|(not_current, _)| *not_current); // currents first
    let mut specs: Vec<String> =
        out.into_iter().map(|(_, n)| n).take(4).collect();
    if specs.is_empty()
        && let Some(n) = names.first()
    {
        specs.push(n.clone());
    }
    specs
}

pub struct Opts<'a> {
    pub file: &'a Path,
    pub add: &'a [String],
    pub cursors: Option<&'a str>,
    pub check: bool,
    pub screenshot: Option<PathBuf>,
    pub size: &'a str,
    /// Open the Help window at start.
    pub help: bool,
    pub export: Option<&'a Path>,
    pub settings: crate::settings::Settings,
    /// Deal the panels out to this many windows, merge them (screenshots).
    pub merge: bool,
    pub windows: usize,
}

/// Show (or `--check`) a DC/AC plot.
pub fn run(plot: XyPlot, o: Opts) -> Result<(), String> {
    let specs: Vec<String> = if o.add.is_empty() {
        default_specs(&plot)
    } else {
        o.add.to_vec()
    };
    let panels = specs
        .iter()
        .map(|s| plot.series(s).map(|series| Panel::new(s.clone(), series)))
        .collect::<Result<Vec<_>, _>>()?;
    let (mut ca, mut cb) = (None, None);
    if let Some(c) = o.cursors {
        let mut it = c.split(',').map(|t| {
            xy::parse_si(t).map_err(|e| format!("--cursors {c}: {e}"))
        });
        ca = it.next().transpose()?;
        cb = it.next().transpose()?;
    }
    if let Some(p) = o.export {
        let series: Vec<Series> =
            panels.iter().map(|p| p.series.clone()).collect();
        let svg = xy::svg(
            &plot,
            &series,
            &xy::XyOptions {
                width: 1000,
                title: None,
                x_range: None,
                log_x: None,
                cursors: [(ca, "A"), (cb, "B")]
                    .into_iter()
                    .filter_map(|(x, l)| Some((x?, l.to_string())))
                    .collect(),
            },
        );
        crate::app::write_export(&svg, p)?;
        println!("wrote {}", p.display());
        return Ok(());
    }
    if o.check {
        let (lo, hi) = plot.x_range();
        let summary = serde_json::json!({
            "ok": true,
            "file": o.file,
            "analysis": plot.analysis,
            "x": plot.x_name,
            "x_unit": plot.x_unit,
            "log_x": plot.log_x,
            "x_range": [lo, hi],
            "vectors": plot.names(),
            "cursor_a": ca,
            "cursor_b": cb,
            "panels": panels.iter().map(|p| serde_json::json!({
                "spec": p.spec,
                "name": p.series.name,
                "unit": p.series.unit,
                "curves": p.series.curves.iter().map(|c| c.label.clone()).collect::<Vec<_>>(),
                "at_a": ca.map(|x| p.series.curves.iter().map(|c| value_at(c, x, plot.log_x)).collect::<Vec<_>>()),
        "at_b": cb.map(|x| p.series.curves.iter().map(|c| value_at(c, x, plot.log_x)).collect::<Vec<_>>()),
            })).collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
        return Ok(());
    }
    let (w, h) = o
        .size
        .split_once('x')
        .and_then(|(w, h)| {
            Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
        })
        .ok_or_else(|| format!("--size {}: write it like 1400x820", o.size))?;
    let title = format!(
        "rsvsim vision — {} ({})",
        o.file
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned()),
        plot.analysis
    );
    let options = eframe::NativeOptions {
        viewport: crate::viewport(&title, w, h),
        ..Default::default()
    };
    let result = std::sync::Arc::new(std::sync::Mutex::new(None));
    let r2 = result.clone();
    let mut app = XyApp::new(plot, panels, o.file.to_path_buf());
    app.cursor_a = ca;
    app.cursor_b = cb;
    app.screenshot = o.screenshot.clone();
    app.shot_quit = o.screenshot.is_some();
    app.help_open = o.help;
    app.windows = o.windows.clamp(1, MAX_WINDOWS);
    for (i, p) in app.panels.iter_mut().enumerate() {
        p.window = i % app.windows;
    }
    if o.merge {
        app.merge_all(true);
    }
    app.settings = o.settings;
    app.result = Some(r2);
    crate::native_menu::no_window_tabs();
    eframe::run_native(
        &title,
        options,
        Box::new(move |cc| {
            crate::theme::fonts(&cc.egui_ctx);
            app.settings.frame(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| format!("can't open the window: {e}"))?;
    if o.screenshot.is_some() {
        match result.lock().ok().and_then(|mut g| g.take()) {
            Some(Ok(p)) => eprintln!("wrote {}", p.display()),
            Some(Err(e)) => return Err(e),
            None => {
                return Err("the window closed before the screenshot".into());
            }
        }
    }
    Ok(())
}

type Shot = std::sync::Arc<std::sync::Mutex<Option<Result<PathBuf, String>>>>;

pub struct XyApp {
    plot: XyPlot,
    panels: Vec<Panel>,
    file: PathBuf,
    /// Visible x range in axis units (log10(x) on a log axis).
    u_lo: f64,
    u_hi: f64,
    log: bool,
    cursor_a: Option<f64>,
    cursor_b: Option<f64>,
    filter: String,
    status: String,
    screenshot: Option<PathBuf>,
    frames: u64,
    shot_requested: bool,
    result: Option<Shot>,
    /// Close after the screenshot (`--screenshot`), not after File ▸ Save
    /// screenshot.
    shot_quit: bool,
    help_open: bool,
    about_open: bool,
    /// The macOS menu bar (the egui menu bar elsewhere).
    native: crate::native_menu::Native,
    /// Theme and icon colour, and the Settings window.
    pub settings: crate::settings::Settings,
    /// The Export window.
    pub export: crate::export::Export,
    /// Views for View ▸ Zoom back: (u_lo, u_hi, log).
    history: crate::model::History<(f64, f64, bool)>,
    /// Where a drag-to-zoom started (axis units), while the button is down.
    drag_zoom: Option<f64>,
    /// Where the plot was right-clicked (x).
    menu_at: Option<f64>,
    /// How many windows there are, with the same x axis.
    windows: usize,
    /// The window new panels go to.
    active: usize,
    /// The spec being dragged, and its panel (none: from the list).
    drag: Option<(String, Option<usize>)>,
}

impl XyApp {
    pub fn new(plot: XyPlot, panels: Vec<Panel>, file: PathBuf) -> Self {
        let log = plot.log_x;
        let mut a = XyApp {
            plot,
            panels,
            file,
            u_lo: 0.0,
            u_hi: 1.0,
            log,
            cursor_a: None,
            cursor_b: None,
            filter: String::new(),
            status: String::new(),
            screenshot: None,
            frames: 0,
            shot_requested: false,
            result: None,
            shot_quit: false,
            help_open: false,
            about_open: false,
            native: Default::default(),
            settings: crate::settings::Settings::new(
                Default::default(),
                Ok(String::new()),
            ),
            export: crate::export::Export::new(String::new()),
            history: crate::model::History::new((0.0, 1.0, log)),
            drag_zoom: None,
            menu_at: None,
            windows: 1,
            active: 0,
            drag: None,
        };
        a.fit();
        a.history = crate::model::History::new((a.u_lo, a.u_hi, a.log));
        a
    }

    fn u(&self, x: f64) -> f64 {
        if self.log { x.max(1e-300).log10() } else { x }
    }
    fn x(&self, u: f64) -> f64 {
        if self.log { 10f64.powf(u) } else { u }
    }
    fn fit(&mut self) {
        let (lo, hi) = self.plot.x_range();
        let (lo, hi) = if lo.is_finite() && hi.is_finite() {
            (lo, hi)
        } else {
            (0.0, 1.0)
        };
        self.u_lo = self.u(lo);
        self.u_hi = self.u(hi);
        if self.u_hi <= self.u_lo {
            self.u_hi = self.u_lo + 1.0;
        }
    }
    /// Every panel back to the same height.
    fn fit_vertical(&mut self) {
        for p in &mut self.panels {
            p.size = 1.0;
        }
    }
    fn full(&self) -> (f64, f64) {
        let (lo, hi) = self.plot.x_range();
        (self.u(lo), self.u(hi).max(self.u(lo) + 1e-12))
    }
    fn zoom(&mut self, factor: f64, anchor_u: f64) {
        let (flo, fhi) = self.full();
        let span = ((self.u_hi - self.u_lo) * factor)
            .clamp((fhi - flo) * 1e-6, (fhi - flo) * 1.2);
        let frac =
            ((anchor_u - self.u_lo) / (self.u_hi - self.u_lo)).clamp(0.0, 1.0);
        self.u_lo = anchor_u - frac * span;
        self.u_hi = self.u_lo + span;
        self.clamp();
    }
    /// The plot's right-click menu: cursors, zoom, log x, export.
    fn plot_menu(&mut self, ui: &mut egui::Ui) {
        let Some(x) = self.menu_at else {
            ui.close();
            return;
        };
        ui.label(egui::RichText::new(si(x, &self.plot.x_unit)).color(p().dim));
        if ui.button("Cursor A here").clicked() {
            self.cursor_a = Some(x);
            ui.close();
        }
        if ui
            .add(
                egui::Button::new("Cursor B here").shortcut_text("Shift+click"),
            )
            .clicked()
        {
            self.cursor_b = Some(x);
            ui.close();
        }
        ui.separator();
        let u = self.u(x);
        if ui
            .add(egui::Button::new("Zoom in here").shortcut_text("+"))
            .clicked()
        {
            self.zoom(0.5, u);
            ui.close();
        }
        if ui
            .add(egui::Button::new("Zoom out here").shortcut_text("−"))
            .clicked()
        {
            self.zoom(2.0, u);
            ui.close();
        }
        if ui
            .add(egui::Button::new("Fit horizontal").shortcut_text("F"))
            .clicked()
        {
            self.fit();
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
                self.history.can_go_back(),
                egui::Button::new("Zoom back").shortcut_text("B"),
            )
            .clicked()
        {
            self.zoom_back();
            ui.close();
        }
        let log_ok = self.plot.x_range().0 > 0.0;
        if ui
            .add_enabled(log_ok, egui::Checkbox::new(&mut self.log, "Log x"))
            .changed()
        {
            self.fit();
            ui.close();
        }
        ui.separator();
        if ui.button("Export plot…").clicked() {
            self.export.open = true;
            ui.close();
        }
    }

    /// View ▸ Zoom back: the view before the last zoom or pan.
    fn zoom_back(&mut self) {
        if let Some((lo, hi, log)) = self.history.back() {
            (self.u_lo, self.u_hi, self.log) = (lo, hi, log);
        }
    }
    fn pan(&mut self, frac: f64) {
        let d = (self.u_hi - self.u_lo) * frac;
        self.u_lo += d;
        self.u_hi += d;
        self.clamp();
    }
    fn clamp(&mut self) {
        let (flo, fhi) = self.full();
        let span = self.u_hi - self.u_lo;
        let pad = span * 0.05;
        if self.u_lo < flo - pad {
            self.u_lo = flo - pad;
            self.u_hi = self.u_lo + span;
        }
        if self.u_hi > fhi + pad {
            self.u_hi = fhi + pad;
            self.u_lo = self.u_hi - span;
        }
    }
    fn px(&self, x: f64, r: Rect) -> f32 {
        r.left()
            + ((self.u(x) - self.u_lo) / (self.u_hi - self.u_lo)) as f32
                * r.width()
    }
    fn at_px(&self, px: f32, r: Rect) -> f64 {
        self.x(self.u_lo
            + f64::from((px - r.left()) / r.width().max(1.0))
                * (self.u_hi - self.u_lo))
    }

    fn add(&mut self, spec: String) {
        match self.plot.series(&spec) {
            Ok(series) => {
                self.status = format!("added {}", series.name);
                let mut p = Panel::new(spec, series);
                p.window = self.active;
                self.panels.push(p);
            }
            Err(e) => self.status = e,
        }
    }

    /// Put panel `i` into panel `j`.
    fn merge(&mut self, i: usize, j: usize) {
        if i == j {
            return;
        }
        let (a, b) = (&self.panels[j], &self.panels[i]);
        let parts = a.parts.iter().chain(&b.parts).cloned().collect();
        let mut p = Panel::merged(parts, a.window);
        p.size = a.size;
        self.panels[j] = p;
        self.panels.remove(i);
    }

    /// One panel in each window, or one for each signal.
    fn merge_all(&mut self, together: bool) {
        if !together {
            self.panels = std::mem::take(&mut self.panels)
                .into_iter()
                .flat_map(|p| {
                    let window = p.window;
                    p.parts
                        .into_iter()
                        .map(move |part| Panel::merged(vec![part], window))
                })
                .collect();
            return;
        }
        let mut i = 1;
        while i < self.panels.len() {
            let window = self.panels[i].window;
            match (0..i).find(|j| self.panels[*j].window == window) {
                Some(j) => self.merge(i, j),
                None => i += 1,
            }
        }
    }

    fn add_window(&mut self) {
        if self.windows < MAX_WINDOWS {
            self.active = self.windows;
            self.windows += 1;
        }
    }

    /// Close window `w`; its panels go to the one before it (or after the
    /// first).
    fn close_window(&mut self, w: usize) {
        if self.windows < 2 || w >= self.windows {
            return;
        }
        let w = w.max(1);
        for p in self.panels.iter_mut().filter(|p| p.window >= w) {
            p.window -= 1;
        }
        self.windows -= 1;
        if self.active >= w {
            self.active -= 1;
        }
    }

    fn drop_on(&mut self, spec: String, from: Option<usize>, to: Drop) {
        let i = match from {
            Some(i) if i < self.panels.len() => i,
            Some(_) => return,
            None => {
                let n = self.panels.len();
                self.add(spec);
                if self.panels.len() == n {
                    return;
                }
                n
            }
        };
        match to {
            Drop::Merge(j) => self.merge(i, j),
            Drop::Place(next_to, window) => {
                let mut p = self.panels.remove(i);
                p.window = window.min(self.windows);
                let at = match next_to {
                    Some((j, after)) => {
                        j - usize::from(j > i) + usize::from(after)
                    }
                    None => self.panels.len(),
                };
                self.panels.insert(at.min(self.panels.len()), p);
                self.windows = self.windows.max(window.min(self.windows) + 1);
                self.active = window.min(self.windows - 1);
            }
        }
    }

    fn drop_at(
        &self,
        from: Option<usize>,
        pos: Pos2,
        area: Rect,
        drawn: &[(Rect, usize)],
    ) -> Option<(Drop, Rect)> {
        if !area.contains(pos) {
            return None;
        }
        let n = self.windows;
        let edge = if n == 1 { area.width() * 0.12 } else { 36.0 };
        if n < MAX_WINDOWS && pos.x > area.right() - edge {
            let tiles = crate::window::tiles(area, n + 1);
            return Some((Drop::Place(None, n), tiles[n]));
        }
        let Some((rect, j)) = drawn.iter().find(|d| d.0.contains(pos)) else {
            let tiles = crate::window::tiles(area, n);
            let w = tiles.iter().position(|t| t.contains(pos))?;
            if w == n && n >= MAX_WINDOWS {
                return None;
            }
            return Some((Drop::Place(None, w), tiles[w]));
        };
        if from == Some(*j) {
            return None;
        }
        let f = (pos.y - rect.top()) / rect.height();
        if (0.15..=0.85).contains(&f) {
            return Some((Drop::Merge(*j), *rect));
        }
        let after = f > 0.5;
        let y = if after { rect.bottom() } else { rect.top() };
        let line = Rect::from_x_y_ranges(rect.x_range(), y - 2.0..=y + 2.0);
        let window = self.panels.get(*j)?.window;
        Some((Drop::Place(Some((*j, after)), window), line))
    }

    /// The panels: one window or more, with the same x axis.
    fn plots(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let (rect, _) = ui.allocate_exact_size(avail.size(), Sense::hover());
        let mut drawn = Vec::new();
        let tiles = crate::window::tiles(rect, self.windows);
        if tiles.len() == 1 {
            self.window(ui, rect, 0, &mut drawn);
        } else {
            let press = ui.input(|i| {
                i.pointer.interact_pos().filter(|_| i.pointer.any_pressed())
            });
            let mut close = None;
            for (w, tile) in tiles.iter().enumerate() {
                if w == self.windows {
                    crate::window::empty_cell(ui, *tile);
                    break;
                }
                if press.is_some_and(|p| tile.contains(p)) {
                    self.active = w;
                }
                self.window(ui, tile.shrink(1.0), w, &mut drawn);
                let id = ui.id().with(("close", w));
                if crate::window::close_button(ui, id, *tile) {
                    close = Some(w);
                }
            }
            if let Some(tile) = tiles.get(self.active) {
                ui.painter().rect_stroke(
                    *tile,
                    CornerRadius::ZERO,
                    Stroke::new(1.5_f32, p().cursor_b),
                    StrokeKind::Inside,
                );
            }
            if let Some(w) = close {
                self.close_window(w);
                self.drag = None;
                return;
            }
        }
        let Some((spec, from)) = self.drag.take() else {
            return;
        };
        let target = |pos| self.drop_at(from, pos, rect, &drawn);
        match crate::window::dragging(ui) {
            crate::window::Drag::Over(pos) => {
                let to = target(pos);
                let what = to.map(|(to, _)| match to {
                    Drop::Merge(j) => {
                        format!("merge with {}", self.panels[j].spec)
                    }
                    Drop::Place(None, w) if w == self.windows => {
                        "open a new window".into()
                    }
                    Drop::Place(..) => "move here".into(),
                });
                let mark = to.map(|t| t.1);
                crate::window::show_drag(ui, pos, &spec, what, mark);
                self.drag = Some((spec, from));
            }
            crate::window::Drag::Dropped(pos) => {
                if let Some((to, _)) = target(pos) {
                    self.drop_on(spec, from, to);
                }
            }
            crate::window::Drag::Ended => {}
        }
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.text_edit_singleline(&mut self.filter);
        });
        ui.label(
            egui::RichText::new(
                "double-click or drag adds a panel; right-click for views",
            )
            .color(p().dim),
        );
        ui.separator();
        let complex = self.plot.complex;
        let mut add = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for n in self.plot.names() {
                if !self.filter.is_empty()
                    && !n.to_lowercase().contains(&self.filter.to_lowercase())
                {
                    continue;
                }
                let r = ui.selectable_label(false, format!("〰 {n}"));
                if r.double_clicked() {
                    add = Some(n.clone());
                }
                if r.interact(Sense::drag()).drag_started() {
                    self.drag = Some((n.clone(), None));
                }
                r.context_menu(|ui| {
                    let views: &[(&str, &str)] = if complex {
                        &[
                            ("magnitude (dB)", "db"),
                            ("phase (deg)", "phase"),
                            ("magnitude", "mag"),
                            ("real", "re"),
                            ("imaginary", "im"),
                        ]
                    } else {
                        &[("add", "re")]
                    };
                    for (label, v) in views {
                        if ui.button(*label).clicked() {
                            add = Some(if complex {
                                format!("{n}:{v}")
                            } else {
                                n.clone()
                            });
                            ui.close();
                        }
                    }
                });
            }
        });
        if let Some(s) = add {
            self.add(s);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let u = self.plot.x_unit.clone();
        ui.horizontal(|ui| {
            let fmt = |v: Option<f64>| v.map_or("-".to_string(), |x| si(x, &u));
            ui.colored_label(
                p().cursor_a,
                format!("A: {}", fmt(self.cursor_a)),
            );
            ui.colored_label(
                p().cursor_b,
                format!("B: {}", fmt(self.cursor_b)),
            );
            if let (Some(a), Some(b)) = (self.cursor_a, self.cursor_b) {
                let mut t = format!("ΔX = {}", si(b - a, &u));
                if self.log && a > 0.0 && b > 0.0 {
                    let r = b / a;
                    t += &format!(
                        "  B/A = {}  ({:.3} decades, {:.3} octaves)",
                        ratio_text(r),
                        r.log10(),
                        r.log2()
                    );
                }
                ui.strong(t);
            }
            ui.separator();
            ui.label(egui::RichText::new(&self.status).color(p().dim));
        });
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let mid = (self.u_lo + self.u_hi) / 2.0;
        ctx.input(|i| {
            if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) {
                self.zoom(0.5, mid);
            }
            if i.key_pressed(Key::Minus) {
                self.zoom(2.0, mid);
            }
            if i.key_pressed(Key::F) {
                if i.modifiers.shift {
                    self.fit_vertical();
                } else {
                    self.fit();
                }
            }
            if i.key_pressed(Key::B) {
                self.zoom_back();
            }
            if i.key_pressed(Key::ArrowLeft) {
                self.pan(-0.2);
            }
            if i.key_pressed(Key::ArrowRight) {
                self.pan(0.2);
            }
        });
    }

    /// x ticks: (x, major, label?)
    fn x_ticks(&self, width: f32) -> Vec<(f64, bool, bool)> {
        let (lo, hi) = (self.x(self.u_lo), self.x(self.u_hi));
        if self.log {
            let decades = self.u_hi - self.u_lo;
            let mut v = Vec::new();
            for d in self.u_lo.floor() as i32..=self.u_hi.ceil() as i32 {
                for m in 1..10 {
                    let x = f64::from(m) * 10f64.powi(d);
                    if x >= lo && x <= hi {
                        let label = m == 1
                            || (decades < 1.5 && matches!(m, 2 | 5))
                            || decades < 0.5;
                        v.push((x, m == 1, label));
                    }
                }
            }
            if v.iter().filter(|t| t.2).count() < 2 {
                return nice_ticks(lo, hi, 5)
                    .into_iter()
                    .map(|x| (x, true, true))
                    .collect();
            }
            v
        } else {
            nice_ticks(lo, hi, ((width / 100.0) as usize).max(2))
                .into_iter()
                .map(|x| (x, true, true))
                .collect()
        }
    }
    /// The width of the name column in a window `width` wide: as dragged,
    /// else what the names and values of its panels need.
    fn name_width(&self, panels: &[usize], width: f32) -> f32 {
        let least = crate::window::MIN_NAMES;
        if let Some(w) = self.settings.prefs.names {
            return f32::from(w).min(width * 0.6).max(least);
        }
        let mut need: f32 = 0.0;
        for i in panels {
            let s = &self.panels[*i].series;
            if self.panels[*i].parts.len() == 1 {
                need = need.max(s.name.chars().count() as f32 * 7.3);
            }
            // `label: ` and a value like -535.6 mV
            for c in &s.curves {
                let l = c.label.as_ref().map_or(0, |l| l.chars().count() + 2);
                need = need.max((l + 10) as f32 * 6.1);
            }
        }
        (need + 16.0).min(width * 0.3).min(300.0).max(least)
    }

    /// One window of panels; adds what it drew to `drawn`.
    fn window(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        window: usize,
        drawn: &mut Vec<(Rect, usize)>,
    ) {
        let resp = ui.interact(
            rect,
            ui.id().with(("plots", window)),
            Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, p().bg);
        let mine: Vec<usize> = (0..self.panels.len())
            .filter(|i| self.panels[*i].window == window)
            .collect();
        // names, then the values of the y axis
        let names = self.name_width(&mine, rect.width());
        let name_w = names + AXIS_W;
        let plot_l = rect.left() + name_w;
        // room for the other axes of merged panels, or the close button
        let axes = mine.iter().map(|i| self.panels[*i].axes().1.len()).max();
        let margin = match axes.unwrap_or(1) {
            0 | 1 if self.windows > 1 => 24.0,
            0 | 1 => 14.0,
            k => AXIS_W * (k - 1) as f32 + 8.0,
        };
        let plot_w = (rect.width() - name_w - margin).max(60.0);
        let sizes: f32 = mine.iter().map(|i| self.panels[*i].size).sum();
        let unit = (rect.height() - AXIS_H) / sizes.max(0.01);
        let heights: Vec<f32> = mine
            .iter()
            .map(|i| (unit * self.panels[*i].size).max(MIN_PANEL_H))
            .collect();
        let xr = Rect::from_min_size(
            Pos2::new(plot_l, rect.top()),
            Vec2::new(plot_w, rect.height()),
        );

        // input
        if let Some(pos) = resp.hover_pos() {
            let (zoom, scroll, mods) = ui.input(|i| {
                (i.zoom_delta(), i.smooth_scroll_delta, i.modifiers)
            });
            let anchor = self.u(self.at_px(pos.x, xr));
            if (zoom - 1.0).abs() > 1e-3 {
                self.zoom(1.0 / f64::from(zoom), anchor);
            } else if scroll != Vec2::ZERO
                && (mods.shift || scroll.x.abs() > scroll.y.abs())
            {
                let dx = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                self.pan(-f64::from(dx / plot_w));
            }
        }
        // drag: left zooms to the dragged range; middle, or Alt + left,
        // pans
        let alt = ui.input(|i| i.modifiers.alt);
        if resp.drag_started_by(PointerButton::Primary) && !alt {
            self.drag_zoom = ui
                .input(|i| i.pointer.press_origin())
                .filter(|p| p.x >= plot_l)
                .map(|p| self.u(self.at_px(p.x, xr)));
        }
        if resp.dragged_by(PointerButton::Middle)
            || (resp.dragged_by(PointerButton::Primary) && alt)
        {
            self.drag_zoom = None;
            let dx = resp.drag_delta().x;
            if dx != 0.0 {
                self.pan(-f64::from(dx / plot_w));
            }
        }
        let zoom_band = match (self.drag_zoom, resp.interact_pointer_pos()) {
            (Some(u0), Some(pos)) => {
                let x0 = self.px(self.x(u0), xr);
                let x1 = pos.x.clamp(plot_l, plot_l + plot_w);
                Some((x0, x1, u0, self.u(self.at_px(x1, xr))))
            }
            _ => None,
        };
        if resp.drag_stopped() {
            if let Some((x0, x1, u0, u1)) = zoom_band
                && (x1 - x0).abs() >= 4.0
            {
                self.u_lo = u0.min(u1);
                self.u_hi = u0.max(u1).max(self.u_lo + 1e-12);
                self.clamp();
            }
            self.drag_zoom = None;
        }
        // click: cursor A, Shift + click: cursor B; right click: the menu
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
            && p.x >= plot_l
        {
            let x = Some(self.at_px(p.x, xr));
            if ui.input(|i| i.modifiers.shift) {
                self.cursor_b = x;
            } else {
                self.cursor_a = x;
            }
        }
        if resp.secondary_clicked() {
            self.menu_at = resp
                .interact_pointer_pos()
                .filter(|p| p.x >= plot_l)
                .map(|p| self.at_px(p.x, xr));
        }
        resp.context_menu(|ui| self.plot_menu(ui));

        let ticks = self.x_ticks(plot_w);
        let log = self.log;
        let mut remove = None;
        let mut move_up = None;
        let mut change: Option<(usize, String)> = None;
        let mut join: Option<(usize, usize)> = None;
        let mut split = None;
        let mut other = None;
        let mut drag = None;
        if mine.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                if self.panels.is_empty() {
                    "double-click a vector on the left to plot it"
                } else {
                    "drag signals here"
                },
                FontId::proportional(14.0),
                p().dim,
            );
        }
        let mut top = rect.top();
        for (row, pi) in mine.iter().copied().enumerate() {
            let panel = &self.panels[pi];
            let ph = heights[row];
            drawn.push((
                Rect::from_min_size(
                    Pos2::new(rect.left(), top),
                    Vec2::new(rect.width(), ph),
                )
                .intersect(rect),
                pi,
            ));
            let pr = Rect::from_min_size(
                Pos2::new(plot_l, top + 8.0),
                Vec2::new(plot_w, ph - 16.0),
            );
            if pr.top() > rect.bottom() {
                break;
            }
            let pclip = painter.with_clip_rect(pr.expand(1.0).intersect(rect));
            // each axis: its range from the visible points, and ticks
            let (xlo, xhi) = (self.x(self.u_lo), self.x(self.u_hi));
            let (axis, units) = panel.axes();
            let n = (pr.height() / 45.0).clamp(2.0, 10.0) as usize;
            let scales: Vec<(f64, f64, Vec<f64>)> = (0..units.len())
                .map(|k| {
                    let (lo, hi) = panel
                        .series
                        .curves
                        .iter()
                        .zip(&axis)
                        .filter(|(_, a)| **a == k)
                        .flat_map(|(c, _)| &c.points)
                        .filter(|(x, y)| {
                            *x >= xlo.min(xhi)
                                && *x <= xhi.max(xlo)
                                && y.is_finite()
                        })
                        .fold(
                            (f64::INFINITY, f64::NEG_INFINITY),
                            |(l, h), p| (l.min(p.1), h.max(p.1)),
                        );
                    if lo.is_finite() {
                        crate::model::y_axis(lo, hi, n)
                    } else {
                        crate::model::y_axis(0.0, 1.0, n)
                    }
                })
                .collect();
            let py = |v: f64, k: usize| {
                let (lo, hi, _) = &scales[k];
                pr.bottom() - ((v - lo) / (hi - lo)) as f32 * pr.height()
            };
            painter.rect_stroke(
                pr,
                CornerRadius::ZERO,
                Stroke::new(1.0_f32, p().grid),
                StrokeKind::Inside,
            );
            for (x, major, _) in &ticks {
                let px = self.px(*x, pr);
                pclip.line_segment(
                    [Pos2::new(px, pr.top()), Pos2::new(px, pr.bottom())],
                    Stroke::new(
                        1.0_f32,
                        if *major { p().grid } else { p().grid_minor },
                    ),
                );
            }
            for (k, (_, _, yticks)) in scales.iter().enumerate() {
                let unit = match units[k] {
                    "dB" | "deg" => "",
                    u => u,
                };
                // with several axes, one with a single curve has its colour
                let mut mine = (0..axis.len()).filter(|ci| axis[*ci] == k);
                let ink = match (mine.next(), mine.next()) {
                    (Some(ci), None) if units.len() > 1 => p().curves[ci % 8],
                    _ => p().dim,
                };
                let right = pr.right() + AXIS_W * (k.max(1) - 1) as f32;
                if k > 1 {
                    painter.vline(
                        right,
                        pr.y_range(),
                        Stroke::new(1.0_f32, p().grid),
                    );
                }
                for v in yticks {
                    let y = py(*v, k);
                    let (x, align) = if k == 0 {
                        pclip.line_segment(
                            [Pos2::new(pr.left(), y), Pos2::new(pr.right(), y)],
                            Stroke::new(1.0_f32, p().grid_minor),
                        );
                        (pr.left() - 4.0, Align2::RIGHT_CENTER)
                    } else {
                        (right + 4.0, Align2::LEFT_CENTER)
                    };
                    painter.text(
                        Pos2::new(x, y),
                        align,
                        si(*v, unit),
                        FontId::monospace(10.0),
                        ink,
                    );
                }
            }
            for (ci, c) in panel.series.curves.iter().enumerate() {
                let pts: Vec<Pos2> = c
                    .points
                    .iter()
                    .filter(|(x, y)| y.is_finite() && (!log || *x > 0.0))
                    .map(|(x, y)| Pos2::new(self.px(*x, pr), py(*y, axis[ci])))
                    .collect();
                pclip.add(Shape::line(
                    pts,
                    Stroke::new(1.5_f32, p().curves[ci % 8]),
                ));
            }
            // legend for families
            let labels: Vec<(usize, &String)> = panel
                .series
                .curves
                .iter()
                .enumerate()
                .filter_map(|(i, c)| c.label.as_ref().map(|l| (i, l)))
                .collect();
            if !labels.is_empty() {
                let wmax = labels
                    .iter()
                    .map(|(_, l)| l.chars().count())
                    .max()
                    .unwrap_or(0) as f32;
                let rows =
                    labels.len().min(((pr.height() - 8.0) / 13.0) as usize);
                let lw = 26.0 + wmax * 6.6;
                let lr = Rect::from_min_size(
                    Pos2::new(pr.right() - lw - 6.0, pr.top() + 4.0),
                    Vec2::new(lw, rows as f32 * 13.0 + 6.0),
                );
                pclip.rect_filled(
                    lr,
                    CornerRadius::same(3),
                    p().bg.gamma_multiply(0.9),
                );
                for (row, (ci, l)) in labels.iter().take(rows).enumerate() {
                    let y = lr.top() + 9.0 + row as f32 * 13.0;
                    let col = p().curves[ci % 8];
                    pclip.line_segment(
                        [
                            Pos2::new(lr.left() + 4.0, y),
                            Pos2::new(lr.left() + 18.0, y),
                        ],
                        Stroke::new(2.0_f32, col),
                    );
                    pclip.text(
                        Pos2::new(lr.left() + 22.0, y),
                        Align2::LEFT_CENTER,
                        *l,
                        FontId::monospace(10.0),
                        p().text,
                    );
                }
            }
            // name column: name, unit, values at A
            let nr = Rect::from_min_size(
                Pos2::new(rect.left(), top),
                Vec2::new(names, ph),
            );
            let painter = painter.with_clip_rect(nr.intersect(rect));
            painter.text(
                Pos2::new(rect.left() + 8.0, top + 16.0),
                Align2::LEFT_CENTER,
                match panel.parts.len() {
                    1 => panel.series.name.clone(),
                    k => format!("{k} signals"),
                },
                FontId::monospace(12.0),
                p().curves[0],
            );
            let named: Vec<&str> =
                units.iter().copied().filter(|u| !u.is_empty()).collect();
            if !named.is_empty() {
                painter.text(
                    Pos2::new(rect.left() + 8.0, top + 31.0),
                    Align2::LEFT_CENTER,
                    format!("({})", named.join(", ")),
                    FontId::monospace(10.0),
                    p().dim,
                );
            }
            if let Some(a) = self.cursor_a {
                let rows = ((ph - 50.0) / 13.0).max(1.0) as usize;
                for (ci, c) in panel.series.curves.iter().enumerate().take(rows)
                {
                    let v = value_at(c, a, log);
                    let text = match (&c.label, v) {
                        (_, None) => "-".to_string(),
                        (Some(l), Some(v)) => {
                            format!("{l}: {}", value_text(v, &panel.units[ci]))
                        }
                        (None, Some(v)) => value_text(v, &panel.units[ci]),
                    };
                    painter.text(
                        Pos2::new(
                            rect.left() + 8.0,
                            top + 46.0 + ci as f32 * 13.0,
                        ),
                        Align2::LEFT_CENTER,
                        text,
                        FontId::monospace(10.0),
                        if panel.series.curves.len() > 1 {
                            p().curves[ci % 8]
                        } else {
                            p().cursor_a
                        },
                    );
                }
            }
            let hit = ui.interact(
                nr.intersect(rect),
                ui.id().with(("xypanel", pi)),
                Sense::click_and_drag(),
            );
            if hit.drag_started_by(PointerButton::Primary) {
                drag = Some((panel.spec.clone(), Some(pi)));
            }
            let complex = self.plot.complex && panel.parts.len() == 1;
            hit.context_menu(|ui| {
                ui.label(egui::RichText::new(&panel.spec).strong());
                if complex {
                    let base = panel
                        .spec
                        .rsplit_once(':')
                        .map_or(panel.spec.as_str(), |(b, _)| b)
                        .to_string();
                    for (label, v) in [
                        ("dB", "db"),
                        ("phase", "phase"),
                        ("magnitude", "mag"),
                        ("real", "re"),
                        ("imaginary", "im"),
                    ] {
                        if ui.button(label).clicked() {
                            change = Some((pi, format!("{base}:{v}")));
                            ui.close();
                        }
                    }
                    ui.separator();
                }
                if row > 0 {
                    if ui.button("Merge with the panel above").clicked() {
                        join = Some((pi, mine[row - 1]));
                        ui.close();
                    }
                    if ui.button("Move up").clicked() {
                        move_up = Some((pi, mine[row - 1]));
                        ui.close();
                    }
                }
                if panel.parts.len() > 1
                    && ui.button("Split into panels").clicked()
                {
                    split = Some(pi);
                    ui.close();
                }
                if self.windows > 1 {
                    ui.menu_button("Move to window", |ui| {
                        for w in (0..self.windows).filter(|w| *w != window) {
                            if ui.button(format!("{}", w + 1)).clicked() {
                                other = Some((pi, w));
                                ui.close();
                            }
                        }
                    });
                }
                if self.windows < MAX_WINDOWS
                    && ui.button("Move to a new window").clicked()
                {
                    other = Some((pi, self.windows));
                    ui.close();
                }
                if ui.button("Remove").clicked() {
                    remove = Some(pi);
                    ui.close();
                }
            });
            top += ph;
        }
        // edges between the panels, on top of them
        let mut y = rect.top();
        let mut edge = None;
        let inner = mine.len().saturating_sub(1);
        for (k, h) in heights.iter().enumerate().take(inner) {
            y += h;
            let row = Rect::from_min_max(
                Pos2::new(rect.left(), y - h),
                Pos2::new(rect.right(), y),
            );
            let id = ui.id().with(("edge", window, k));
            if let Some(e) = crate::window::edge(ui, id, row, rect) {
                edge = Some((k, e));
            }
        }
        let id = ui.id().with(("names", window));
        if let Some(d) = crate::window::divider(ui, id, rect, names) {
            self.settings.names_moved(d);
        }
        match edge {
            Some((k, crate::window::Edge::Moved(d))) => {
                let side = |k: usize| {
                    (heights[k], self.panels[mine[k]].size, MIN_PANEL_H)
                };
                let (a, b) = crate::window::resize(side(k), side(k + 1), d);
                self.panels[mine[k]].size = a;
                self.panels[mine[k + 1]].size = b;
            }
            Some((_, crate::window::Edge::Reset)) => {
                for i in &mine {
                    self.panels[*i].size = 1.0;
                }
            }
            None => {}
        }
        if let Some((i, spec)) = change {
            match self.plot.series(&spec) {
                Ok(series) => {
                    let mut p = Panel::new(spec, series);
                    (p.window, p.size) = (window, self.panels[i].size);
                    self.panels[i] = p;
                }
                Err(e) => self.status = e,
            }
        }
        if drag.is_some() {
            self.drag = drag;
        }
        if let Some((i, j)) = move_up {
            self.panels.swap(i, j);
        }
        if let Some((i, j)) = join {
            self.merge(i, j);
        }
        if let Some(i) = split {
            let old = self.panels.remove(i);
            let new = old
                .parts
                .into_iter()
                .map(|part| Panel::merged(vec![part], window));
            self.panels.splice(i..i, new);
        }
        if let Some((i, w)) = other {
            self.panels[i].window = w;
            self.windows = self.windows.max(w + 1);
        }
        if let Some(i) = remove {
            self.panels.remove(i);
        }

        // x axis labels
        let base = (rect.top() + heights.iter().sum::<f32>())
            .min(rect.bottom() - AXIS_H)
            + 4.0;
        for (x, _, label) in &ticks {
            if *label {
                // keep the end labels inside the window
                let px = self.px(*x, xr);
                let align = if px > rect.right() - 30.0 {
                    Align2::RIGHT_TOP
                } else {
                    Align2::CENTER_TOP
                };
                painter.text(
                    Pos2::new(px.min(rect.right() - 2.0), base + 6.0),
                    align,
                    si(*x, &self.plot.x_unit),
                    FontId::monospace(10.0),
                    p().text,
                );
            }
        }
        painter.text(
            Pos2::new(plot_l + plot_w / 2.0, base + 20.0),
            Align2::CENTER_TOP,
            &self.plot.x_name,
            FontId::monospace(11.0),
            p().dim,
        );

        // cursors
        for (c, col, tag) in [
            (self.cursor_a, p().cursor_a, "A"),
            (self.cursor_b, p().cursor_b, "B"),
        ] {
            if let Some(x) = c {
                let px = self.px(x, xr);
                if px >= plot_l && px <= plot_l + plot_w {
                    painter.line_segment(
                        [Pos2::new(px, rect.top()), Pos2::new(px, base)],
                        Stroke::new(1.5_f32, col),
                    );
                    painter.text(
                        Pos2::new(px + 3.0, rect.top() + 2.0),
                        Align2::LEFT_TOP,
                        tag,
                        FontId::monospace(11.0),
                        col,
                    );
                }
            }
        }
        if let Some((x0, x1, u0, u1)) = zoom_band {
            let band = Rect::from_x_y_ranges(
                x0.min(x1)..=x0.max(x1),
                rect.top()..=rect.bottom(),
            );
            let pt = ui.painter_at(rect);
            pt.rect_filled(
                band,
                CornerRadius::ZERO,
                p().selected.gamma_multiply(0.35),
            );
            for x in [x0, x1] {
                pt.line_segment(
                    [Pos2::new(x, band.top()), Pos2::new(x, band.bottom())],
                    Stroke::new(1.0_f32, p().text),
                );
            }
            let (a, b) = (self.x(u0.min(u1)), self.x(u0.max(u1)));
            pt.text(
                Pos2::new(band.center().x, rect.top() + 4.0),
                Align2::CENTER_TOP,
                format!(
                    "zoom to {} … {}",
                    si(a, &self.plot.x_unit),
                    si(b, &self.plot.x_unit)
                ),
                FontId::proportional(12.0),
                p().text,
            );
        }
        // hover: x and every value (not while dragging a zoom band)
        if let Some(pos) = resp.hover_pos()
            && zoom_band.is_none()
            && pos.x >= plot_l
        {
            let x = self.at_px(pos.x, xr);
            let mut t = si(x, &self.plot.x_unit);
            for p in self.panels.iter().filter(|p| p.window == window) {
                for (c, unit) in p.series.curves.iter().zip(&p.units) {
                    if let Some(v) = value_at(c, x, log) {
                        let lab = c
                            .label
                            .as_ref()
                            .map_or(String::new(), |l| format!(" [{l}]"));
                        let name = if p.parts.len() == 1 {
                            p.series.name.as_str()
                        } else {
                            ""
                        };
                        t +=
                            &format!("\n{name}{lab} = {}", value_text(v, unit));
                    }
                }
            }
            resp.on_hover_text_at_pointer(t);
        }
    }

    fn screenshot_step(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else {
            return;
        };
        self.frames += 1;
        ctx.request_repaint();
        if self.frames == 60 && !self.shot_requested {
            self.shot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::UserData::default(),
            ));
        }
        let image = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let done = if let Some(img) = image {
            Some(save_png(&img, &path).map(|_| path.clone()))
        } else if self.frames > 600 {
            Some(Err("no screenshot arrived".into()))
        } else {
            None
        };
        if let Some(r) = done {
            if !self.shot_quit {
                // File ▸ Save screenshot: keep working
                self.status = match r {
                    Ok(p) => format!("saved {}", p.display()),
                    Err(e) => e,
                };
                self.screenshot = None;
                self.shot_requested = false;
                self.frames = 0;
                return;
            }
            if let Some(slot) = &self.result
                && let Ok(mut g) = slot.lock()
            {
                *g = Some(r);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// The curve at `x`; an x a rounding error past either end reads the end
/// point (sweeps stop at 3.4999999 when asked for 3.5).
pub fn value_at(c: &xy::Curve, x: f64, log: bool) -> Option<f64> {
    c.at(x, log).or_else(|| {
        let tol = 1e-9 * x.abs().max(1e-300);
        [c.points.first(), c.points.last()]
            .into_iter()
            .flatten()
            .find(|p| (p.0 - x).abs() <= tol)
            .map(|p| p.1)
    })
}

/// `0.001`, `1000`, `2.5e-7`: a plain ratio.
fn ratio_text(r: f64) -> String {
    if (1e-4..1e5).contains(&r.abs()) {
        let t = format!("{r:.6}");
        t.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        format!("{r:.4e}")
    }
}

/// `-17.125 dB`, `-56.15 deg`, `3.703 mA`.
fn value_text(v: f64, unit: &str) -> String {
    match unit {
        "dB" | "deg" => format!("{v:.3} {unit}"),
        u => si(v, u),
    }
}

fn save_png(img: &egui::ColorImage, path: &Path) -> Result<(), String> {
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

impl XyApp {
    /// File ▸ Open…: any file opens in a new window.
    fn open_dialog(&mut self) {
        if let Some(p) = crate::help::pick_waveform(Some(&self.file)) {
            self.status = match crate::help::open_in_new_window(&p) {
                Ok(()) => format!("opened {} in a new window", p.display()),
                Err(e) => e,
            };
        }
    }

    /// The menu bar: File, View, Help.
    /// An entry of the native menu bar: the same as a click on the egui
    /// entry.
    fn run_cmd(&mut self, c: crate::native_menu::Cmd, ctx: &egui::Context) {
        use crate::native_menu::Cmd;
        let mid = (self.u_lo + self.u_hi) / 2.0;
        match c {
            Cmd::Open => self.open_dialog(),
            Cmd::Screenshot => {
                if let Some(p) = crate::help::save_png_as(Some(&self.file)) {
                    self.screenshot = Some(p);
                    self.shot_quit = false;
                    self.shot_requested = false;
                    self.frames = 58;
                }
            }
            Cmd::Quit => {
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Close,
                );
            }
            Cmd::ZoomIn => self.zoom(0.5, mid),
            Cmd::ZoomOut => self.zoom(2.0, mid),
            Cmd::Fit => self.fit(),
            Cmd::FitVertical => self.fit_vertical(),
            Cmd::ZoomBack => self.zoom_back(),
            Cmd::Merge => self.merge_all(true),
            Cmd::Split => self.merge_all(false),
            Cmd::NewWindow => self.add_window(),
            Cmd::CloseWindow => self.close_window(self.active),
            Cmd::LogX => {
                if self.plot.x_range().0 > 0.0 {
                    self.log = !self.log;
                    self.fit();
                }
            }
            Cmd::Export => self.export.open = true,
            Cmd::Help => self.help_open = true,
            Cmd::About => self.about_open = true,
            Cmd::Settings => self.settings.open = true,
            _ => {}
        }
        ctx.request_repaint();
    }

    /// The Export window (File ▸ Export plot…): format, range, width,
    /// title and a preview.
    fn export_window(&mut self, ctx: &egui::Context) {
        use crate::export::Range;
        use std::hash::{Hash, Hasher};
        let series: Vec<Series> =
            self.panels.iter().flat_map(Panel::by_unit).collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            self.u_lo.to_bits(),
            self.u_hi.to_bits(),
            self.log,
            self.cursor_a.map(f64::to_bits),
            self.cursor_b.map(f64::to_bits),
        )
            .hash(&mut h);
        for p in &self.panels {
            p.spec.hash(&mut h);
        }
        let cursors = self.cursor_a.is_some() && self.cursor_b.is_some();
        let view = (self.x(self.u_lo), self.x(self.u_hi));
        let (plot, log, ca, cb) =
            (&self.plot, self.log, self.cursor_a, self.cursor_b);
        let svg = |o: &crate::export::Opts| {
            let x_range = match o.range {
                Range::View => Some(view),
                Range::All => None,
                Range::Cursors => match (ca, cb) {
                    (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
                    _ => Some(view),
                },
            };
            let title = o.title.trim();
            Ok(xy::svg(
                plot,
                &series,
                &xy::XyOptions {
                    width: o.width,
                    title: (!title.is_empty()).then(|| title.to_string()),
                    x_range,
                    log_x: Some(log),
                    cursors: if o.cursors {
                        [(ca, "A"), (cb, "B")]
                            .into_iter()
                            .filter_map(|(x, l)| Some((x?, l.to_string())))
                            .collect()
                    } else {
                        Vec::new()
                    },
                },
            ))
        };
        let subject = crate::export::Subject {
            kind: "plot",
            data: h.finish(),
            cursors,
            any_cursor: ca.is_some() || cb.is_some(),
            start: &self.file,
            svg: &svg,
        };
        self.export.window(ctx, &subject, &mut |_| {});
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("File", |ui| {
            if ui
                .add(
                    egui::Button::new("Open…")
                        .shortcut_text(crate::help::cmd("O")),
                )
                .clicked()
            {
                ui.close();
                self.open_dialog();
            }
            ui.separator();
            if ui.button("Save screenshot…").clicked() {
                ui.close();
                if let Some(p) = crate::help::save_png_as(Some(&self.file)) {
                    self.screenshot = Some(p);
                    self.shot_quit = false;
                    self.shot_requested = false;
                    self.frames = 58;
                }
            }
            if ui
                .button("Export plot…")
                .on_hover_text("The panels as PDF, SVG, PostScript or PNG")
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
            let mid = (self.u_lo + self.u_hi) / 2.0;
            if ui
                .add(egui::Button::new("Zoom in").shortcut_text("+"))
                .clicked()
            {
                self.zoom(0.5, mid);
            }
            if ui
                .add(egui::Button::new("Zoom out").shortcut_text("−"))
                .clicked()
            {
                self.zoom(2.0, mid);
            }
            if ui
                .add(egui::Button::new("Fit horizontal").shortcut_text("F"))
                .clicked()
            {
                self.fit();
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
                    self.history.can_go_back(),
                    egui::Button::new("Zoom back").shortcut_text("B"),
                )
                .clicked()
            {
                self.zoom_back();
                ui.close();
            }
            let (lo, _) = self.plot.x_range();
            ui.separator();
            if ui.button("Merge signals").clicked() {
                self.merge_all(true);
                ui.close();
            }
            if ui.button("Split merged signals").clicked() {
                self.merge_all(false);
                ui.close();
            }
            if ui
                .add_enabled(
                    self.windows < MAX_WINDOWS,
                    egui::Button::new("New window"),
                )
                .clicked()
            {
                self.add_window();
                ui.close();
            }
            if ui
                .add_enabled(
                    self.windows > 1,
                    egui::Button::new("Close the framed window"),
                )
                .clicked()
            {
                self.close_window(self.active);
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(
                    lo > 0.0,
                    egui::Checkbox::new(&mut self.log, "Log x"),
                )
                .changed()
            {
                self.fit();
            }
        });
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
}

impl eframe::App for XyApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::icon::settle(ctx);
        self.settings.frame(ctx);
        self.history
            .note((self.u_lo, self.u_hi, self.log), ctx.input(|i| i.time));
        {
            use egui::{Key, KeyboardShortcut, Modifiers};
            let sc = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
            let (open, quit, prefs) = ctx.input_mut(|i| {
                (
                    i.consume_shortcut(&sc(Key::O)),
                    i.consume_shortcut(&sc(Key::Q)),
                    i.consume_shortcut(&sc(Key::Comma)),
                )
            });
            if prefs {
                self.settings.open = true;
            }
            if open {
                self.open_dialog();
            }
            if quit {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        self.keys(ctx);
        // row 1: the menu bar (at the top of the screen on macOS); row 2:
        // the header and view buttons
        if self.native.active(ctx, crate::native_menu::Kind::Sweep) {
            for c in self.native.activated() {
                self.run_cmd(c, ctx);
            }
            let log_ok = self.plot.x_range().0 > 0.0;
            let (log, windows) = (self.log, self.windows);
            let back = self.history.can_go_back();
            self.native.sync(
                &|c| match c {
                    crate::native_menu::Cmd::LogX => log,
                    _ => false,
                },
                &|c| match c {
                    crate::native_menu::Cmd::LogX => log_ok,
                    crate::native_menu::Cmd::ZoomBack => back,
                    crate::native_menu::Cmd::NewWindow => windows < MAX_WINDOWS,
                    crate::native_menu::Cmd::CloseWindow => windows > 1,
                    _ => true,
                },
                crate::native_menu::typing(ctx),
            );
        } else {
            egui::TopBottomPanel::top("xy_menubar").show(ctx, |ui| {
                egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
            });
        }
        egui::TopBottomPanel::top("xy_toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("rsvsim vision");
                let name =
                    self.file.file_name().map_or_else(String::new, |f| {
                        f.to_string_lossy().into_owned()
                    });
                ui.label(
                    egui::RichText::new(format!(
                        "{name} — {} ({})",
                        self.plot.title, self.plot.analysis
                    ))
                    .color(p().dim),
                );
                ui.separator();
                let mid = (self.u_lo + self.u_hi) / 2.0;
                if ui.button("➕").on_hover_text("Zoom in (+)").clicked() {
                    self.zoom(0.5, mid);
                }
                if ui.button("➖").on_hover_text("Zoom out (-)").clicked() {
                    self.zoom(2.0, mid);
                }
                if ui
                    .button("Fit ↔")
                    .on_hover_text("Fit horizontal: whole sweep (F)")
                    .clicked()
                {
                    self.fit();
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
                ui.separator();
                if ui
                    .button("Merge")
                    .on_hover_text(
                        "All signals in one panel, with an axis for each unit \
                         (or drag one name onto another panel)",
                    )
                    .clicked()
                {
                    self.merge_all(true);
                }
                if ui
                    .button("Split")
                    .on_hover_text("Each signal in its own panel")
                    .clicked()
                {
                    self.merge_all(false);
                }
                if ui
                    .add_enabled(
                        self.windows < MAX_WINDOWS,
                        egui::Button::new("+ Window"),
                    )
                    .on_hover_text(
                        "Another window beside these; drag signals between \
                         them",
                    )
                    .clicked()
                {
                    self.add_window();
                }
                let (lo, _) = self.plot.x_range();
                if lo > 0.0 && ui.checkbox(&mut self.log, "log x").changed() {
                    self.fit();
                }
            });
        });
        crate::help::help_window(
            ctx,
            &mut self.help_open,
            &[
                &crate::help::XY_MOUSE,
                &crate::help::XY_KEYS,
                &crate::help::XY_PANELS,
            ],
            &mut |_| {},
        );
        crate::help::about_window(ctx, &mut self.about_open, &mut |_| {});
        self.settings.window(ctx, &mut |_| {});
        self.export_window(ctx);
        egui::TopBottomPanel::bottom("xy_status")
            .show(ctx, |ui| self.status_bar(ui));
        egui::SidePanel::left("xy_vectors")
            .resizable(true)
            .default_width(220.0)
            .min_width(160.0)
            .show(ctx, |ui| {
                // keep the panel's width (default or dragged)
                ui.set_min_width(ui.max_rect().width());
                self.side(ui);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.plots(ui));
        self.screenshot_step(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> XyApp {
        let series = |name: &str, unit: &str, up: f64| {
            let curve = xy::Curve {
                label: None,
                points: vec![(0.0, 0.0), (1.0, up)],
            };
            let s = Series {
                name: name.into(),
                unit: unit.into(),
                curves: vec![curve],
            };
            Panel::new(name.into(), s)
        };
        let raw = "Title: t\nDate: d\nPlotname: DC transfer characteristic\n\
                   Flags: real\nNo. Variables: 2\nNo. Points: 2\nVariables:\n\
                   \t0\tv-sweep\tvoltage\n\t1\tv(e)\tvoltage\nValues:\n\
                   0\t0\n\t1\n1\t1\n\t2\n";
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("t.raw");
        std::fs::write(&f, raw).unwrap();
        let plot = xy_for(&f, None).unwrap().unwrap();
        let panels = vec![
            series("v(a)", "V", 1.0),
            series("i(b)", "A", 1.0),
            series("v(c)", "V", 2.0),
        ];
        XyApp::new(plot, panels, f)
    }

    fn specs(a: &XyApp, window: usize) -> Vec<&str> {
        a.panels
            .iter()
            .filter(|p| p.window == window)
            .map(|p| p.spec.as_str())
            .collect()
    }

    #[test]
    fn panels_merge_and_split() {
        let mut a = app();
        a.merge_all(true);
        assert_eq!(specs(&a, 0), ["v(a), i(b), v(c)"]);
        // the same unit shares an axis, another unit has its own
        assert_eq!(a.panels[0].axes(), (vec![0, 1, 0], vec!["V", "A"]));
        let names = |s: &Series| s.name.clone();
        let out: Vec<String> =
            a.panels[0].by_unit().iter().map(names).collect();
        assert_eq!(out, ["v(a), v(c)", "i(b)"]);
        let labels: Vec<_> = a.panels[0]
            .series
            .curves
            .iter()
            .map(|c| c.label.as_deref())
            .collect();
        assert_eq!(labels, [Some("v(a)"), Some("i(b)"), Some("v(c)")]);
        a.merge_all(false);
        assert_eq!(specs(&a, 0), ["v(a)", "i(b)", "v(c)"]);
        assert_eq!(a.panels[0].series.curves[0].label, None);
    }

    #[test]
    fn dropping_moves_between_windows() {
        let mut a = app();
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 300.0));
        let row = |k: f32| {
            Rect::from_min_size(
                Pos2::new(0.0, 100.0 * k),
                Vec2::new(1000.0, 100.0),
            )
        };
        let drawn = [(row(0.0), 0), (row(1.0), 1), (row(2.0), 2)];
        let at = |a: &XyApp, from, x, y| {
            a.drop_at(from, Pos2::new(x, y), area, &drawn).map(|d| d.0)
        };
        assert_eq!(at(&a, Some(2), 500.0, 50.0), Some(Drop::Merge(0)));
        assert_eq!(at(&a, Some(0), 500.0, 50.0), None);
        let up = at(&a, Some(2), 500.0, 5.0);
        assert_eq!(up, Some(Drop::Place(Some((0, false)), 0)));
        a.drop_on("v(c)".into(), Some(2), up.unwrap());
        assert_eq!(specs(&a, 0), ["v(c)", "v(a)", "i(b)"]);
        let side = at(&a, Some(0), 950.0, 50.0);
        assert_eq!(side, Some(Drop::Place(None, 1)));
        a.drop_on("v(c)".into(), Some(0), side.unwrap());
        assert_eq!(a.windows, 2);
        assert_eq!(specs(&a, 0), ["v(a)", "i(b)"]);
        assert_eq!(specs(&a, 1), ["v(c)"]);
        // from the list
        a.drop_on("v(e)".into(), None, Drop::Merge(2));
        assert_eq!(specs(&a, 1), ["v(c), v(e)"]);
        a.close_window(0);
        assert_eq!(specs(&a, 0).len(), 3);
        assert_eq!(a.windows, 1);
    }
}
