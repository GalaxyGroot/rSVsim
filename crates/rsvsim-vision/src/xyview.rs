//! The window for DC and AC analyses (P8e): stacked panels over the swept
//! quantity (log frequency for AC, linear for DC sweeps), families of curves,
//! two cursors with ΔX (and decades/octaves on a log axis), and a readout of
//! every curve at cursor A. Data and specs come from `rsvsim_wave::xy`, the
//! same as `rsvsim plot`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::app::Shot;
use crate::tabs::{Ask, Chrome, Nav, Page};
use crate::theme::p;
use crate::window::{NameWidths, PerWindow};

use crate::sweepcalc::SweepCalc;
use eframe::egui::{
    self, Align2, CornerRadius, FontId, Key, PointerButton, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Vec2,
};
use rsvsim_wave::xy::{self, Series, XyPlot, nice_ticks, si};

const AXIS_H: f32 = 40.0;
const MAX_WINDOWS: usize = crate::model::Model::MAX_WINDOWS;
const MIN_PANEL_H: f32 = 50.0;
/// The values of another axis, right of a panel.
const AXIS_W: f32 = 62.0;

/// One panel: the spec it came from and its data.
pub struct Panel {
    pub spec: String,
    pub series: Series,
    /// The merged signals (one for a plain panel).
    pub parts: Vec<(String, Series)>,
    /// The unit of each curve.
    units: Vec<String>,
    /// The window it is in, from 0.
    pub window: usize,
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

/// The panels of a picture made without --add: AC → the "output" voltage as dB and phase; DC →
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
    pub export: Option<&'a Path>,
    /// Formulas for the Calculator.
    pub calc: &'a [String],
    /// A layout saved for a separate window.
    pub session: Option<&'a Path>,
    /// Deal the panels out to this many windows, merge them (screenshots).
    pub merge: bool,
    pub windows: usize,
}

/// The view of a DC/AC plot as the command line asks; none when `--check` or
/// `--export` did all there is to do.
pub fn start(plot: XyPlot, o: Opts) -> Result<Option<XyApp>, String> {
    // the window opens empty: the user picks the signals
    let specs: Vec<String> = if o.add.is_empty() && o.export.is_some() {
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
        crate::app::write_export(&svg, p, Default::default())?;
        println!("wrote {}", p.display());
        return Ok(None);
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
        return Ok(None);
    }
    let mut app = XyApp::new(plot, panels, o.file.to_path_buf());
    app.windows = o.windows.clamp(1, MAX_WINDOWS);
    for (i, p) in app.panels.iter_mut().enumerate() {
        p.window = i % app.windows;
    }
    if o.merge {
        app.merge_all(true);
    }
    if let Some(f) = o.session {
        let text = std::fs::read_to_string(f)
            .map_err(|e| format!("can't read {}: {e}", f.display()))?;
        let layout = toml::from_str(&text)
            .map_err(|e| format!("{}: {e}", f.display()))?;
        app.status = app.apply(&layout).join("; ");
    }
    for f in o.calc {
        app.calc.run(&app.plot, f);
    }
    if o.cursors.is_some() {
        (app.cursor_a, app.cursor_b) = (ca, cb);
        app.same_windows();
    }
    Ok(Some(app))
}

/// What a view shows: signals, windows, zoom and cursors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    windows: usize,
    active: usize,
    #[serde(default, skip_serializing_if = "NameWidths::is_default")]
    name_widths: NameWidths,
    /// Of each window.
    #[serde(default)]
    panes: Vec<Pane>,
    panels: Vec<PanelCfg>,
    /// The kept measurements, and whether the Calculator is open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    measure: Vec<String>,
    #[serde(default)]
    calculator: bool,
    /// A signal on the x axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    x_axis: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct PanelCfg {
    /// The signals in it.
    specs: Vec<String>,
    window: usize,
    size: f32,
}

/// A window's zoom and cursors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pane {
    /// Visible x range in axis units; none: all of it.
    range: Option<(f64, f64)>,
    log: bool,
    cursor_a: Option<f64>,
    cursor_b: Option<f64>,
}

/// What each window has of its own.
#[derive(Clone)]
struct Look {
    u_lo: f64,
    u_hi: f64,
    log: bool,
    cursor_a: Option<f64>,
    cursor_b: Option<f64>,
    history: crate::model::History<(f64, f64, bool)>,
}

/// What the menu bar offers for the time view only.
const TIME_ONLY: &[crate::native_menu::Cmd] = {
    use crate::native_menu::Cmd;
    &[
        Cmd::Compare,
        Cmd::LoadLog,
        Cmd::SaveSession,
        Cmd::LoadSession,
        Cmd::ZoomCursors,
        Cmd::PlotsAuto,
        Cmd::PlotsAnalog,
        Cmd::PlotsDigital,
        Cmd::Analysis,
        Cmd::AnalysisPopped,
        Cmd::CalculatorPopped,
        Cmd::Spectrum,
        Cmd::SpectrumPopped,
        Cmd::Eye,
        Cmd::EyePopped,
        Cmd::Versus,
        Cmd::VersusPopped,
        Cmd::BLanes,
    ]
};

pub struct XyApp {
    pub plot: XyPlot,
    /// A signal on the x axis, and the analysis as it was without that.
    x_axis: Option<(String, XyPlot)>,
    pub panels: Vec<Panel>,
    file: PathBuf,
    /// Visible x range in axis units (log10(x) on a log axis).
    u_lo: f64,
    u_hi: f64,
    pub log: bool,
    // the range, `log`, the cursors and `history` are those of the framed
    // window (while drawing: of that window); `looks` has the others'
    pub cursor_a: Option<f64>,
    pub cursor_b: Option<f64>,
    looks: PerWindow<Look>,
    filter: String,
    status: String,
    pub shot: Shot,
    /// For the window around it: open a file, close the tab.
    asks: Vec<Ask>,
    pub help_open: bool,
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
    /// The panel there.
    menu_panel: Option<usize>,
    pub calc: SweepCalc,
    /// How many windows there are.
    pub windows: usize,
    /// The window new panels go to.
    pub active: usize,
    /// The spec being dragged, and its panel (none: from the list).
    drag: Option<(String, Option<usize>)>,
    /// The whole sweep in the toolbar.
    overview: crate::overview::Overview,
    /// Of the windows' name columns.
    name_widths: NameWidths,
}

impl XyApp {
    pub fn new(plot: XyPlot, panels: Vec<Panel>, file: PathBuf) -> Self {
        let log = plot.log_x;
        let name = file
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let mut a = XyApp {
            plot,
            x_axis: None,
            panels,
            file,
            u_lo: 0.0,
            u_hi: 1.0,
            log,
            cursor_a: None,
            cursor_b: None,
            looks: PerWindow::default(),
            filter: String::new(),
            status: String::new(),
            shot: Shot::new(None, None),
            asks: Vec::new(),
            help_open: false,
            about_open: false,
            native: Default::default(),
            settings: crate::settings::Settings::new(
                Default::default(),
                Ok(String::new()),
            ),
            export: crate::export::Export::new(name),
            history: crate::model::History::new((0.0, 1.0, log)),
            drag_zoom: None,
            menu_at: None,
            menu_panel: None,
            calc: SweepCalc::default(),
            windows: 1,
            active: 0,
            drag: None,
            overview: Default::default(),
            name_widths: NameWidths::default(),
        };
        a.fit();
        a.history = crate::model::History::new((a.u_lo, a.u_hi, a.log));
        a
    }

    /// A plot without panels: the user picks the signals.
    pub fn open(plot: XyPlot, file: PathBuf) -> Self {
        XyApp::new(plot, Vec::new(), file)
    }

    /// What it shows, to put back later.
    pub fn layout(&self) -> Layout {
        Layout {
            windows: self.windows,
            active: self.active,
            name_widths: self.name_widths.clone(),
            panes: (0..self.windows).map(|w| self.pane(w)).collect(),
            panels: self
                .panels
                .iter()
                .map(|p| PanelCfg {
                    specs: p.parts.iter().map(|s| s.0.clone()).collect(),
                    window: p.window,
                    size: p.size,
                })
                .collect(),
            measure: self.calc.formulas(),
            calculator: self.calc.show,
            x_axis: self.x_axis.as_ref().map(|x| x.0.clone()),
        }
    }

    /// Put a layout back; returns what the plot does not have.
    pub fn apply(&mut self, l: &Layout) -> Vec<String> {
        let mut problems = Vec::new();
        if let Some((_, swept)) = self.x_axis.take() {
            self.plot = swept;
        }
        if let Some(x) = &l.x_axis {
            match self.plot.versus(x) {
                Ok(p) => {
                    let swept = std::mem::replace(&mut self.plot, p);
                    self.x_axis = Some((x.clone(), swept));
                }
                Err(e) => problems.push(e),
            }
        }
        self.windows = l.windows.clamp(1, MAX_WINDOWS);
        self.active = l.active.min(self.windows - 1);
        self.name_widths = l.name_widths.clone();
        self.panels.clear();
        for c in &l.panels {
            let mut parts = Vec::new();
            for spec in &c.specs {
                match self.plot.series(spec) {
                    Ok(s) => parts.push((spec.clone(), s)),
                    Err(e) => problems.push(e),
                }
            }
            if !parts.is_empty() {
                let window = c.window.min(self.windows - 1);
                let mut p = Panel::merged(parts, window);
                p.size = c.size;
                self.panels.push(p);
            }
        }
        self.calc.restore(&self.plot, &l.measure);
        self.calc.show = l.calculator;
        let looks: Vec<Look> = (0..self.windows)
            .map(|w| {
                l.panes
                    .get(w)
                    .map_or_else(|| self.new_look(), |p| self.look_of(p))
            })
            .collect();
        let look = self.looks.set(looks, self.active);
        self.set_look(look);
        problems
    }

    /// The file was written again: the same layout with its new data.
    pub fn reload(&mut self, plot: XyPlot) -> Vec<String> {
        let l = self.layout();
        self.plot = plot;
        self.x_axis = None;
        self.drag = None;
        self.menu_at = None;
        self.menu_panel = None;
        self.apply(&l)
    }

    /// Draw everything over a signal, or again over the swept value.
    pub fn set_x(&mut self, spec: Option<&str>) -> Result<(), String> {
        let swept = self.x_axis.as_ref().map_or(&self.plot, |x| &x.1);
        let log = match spec {
            Some(s) => {
                swept.versus(s)?;
                false
            }
            None => swept.log_x,
        };
        let mut l = self.layout();
        l.x_axis = spec.map(str::to_string);
        l.panes.fill(Pane {
            range: None,
            log,
            cursor_a: None,
            cursor_b: None,
        });
        self.status = self.apply(&l).join("; ");
        Ok(())
    }

    fn u(&self, x: f64) -> f64 {
        if self.log { x.max(1e-300).log10() } else { x }
    }
    fn x(&self, u: f64) -> f64 {
        if self.log { 10f64.powf(u) } else { u }
    }
    pub fn fit(&mut self) {
        (self.u_lo, self.u_hi) = self.whole(self.log);
    }
    /// The whole sweep in axis units.
    fn whole(&self, log: bool) -> (f64, f64) {
        let (lo, hi) = self.plot.x_range();
        let (lo, hi) = if lo.is_finite() && hi.is_finite() {
            (lo, hi)
        } else {
            (0.0, 1.0)
        };
        let u = |x: f64| if log { x.max(1e-300).log10() } else { x };
        let (lo, hi) = (u(lo), u(hi));
        (lo, if hi > lo { hi } else { lo + 1.0 })
    }
    /// Every panel back to the same height.
    fn fit_vertical(&mut self) {
        let active = self.active;
        for p in self.panels.iter_mut().filter(|p| p.window == active) {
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
        if let Some(name) = self.x_axis.as_ref().map(|x| x.1.x_name.clone())
            && ui.button(format!("X axis: back to {name}")).clicked()
        {
            if let Err(e) = self.set_x(None) {
                self.status = e;
            }
            ui.close();
            return;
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
        if let Some(i) = self.menu_panel.filter(|i| *i < self.panels.len()) {
            ui.menu_button("Measure", |ui| self.measure_menu(ui, i));
        }
        if ui.button("Export plot…").clicked() {
            self.export.open = true;
            ui.close();
        }
    }

    /// What a formula calls a panel's signal: the vector itself, not a view
    /// of it such as its phase.
    fn operand(&self, (spec, series): &(String, Series)) -> String {
        let name = &series.name;
        let vector = self.plot.names().iter().find(|n| {
            name.strip_prefix(n.as_str()).is_some_and(|r| {
                ["", " magnitude", " phase", " real", " imag"].contains(&r)
            })
        });
        match vector {
            Some(n) => crate::calculator::operand(n),
            None => match spec.rsplit_once(':') {
                Some((f, _)) => f.to_string(),
                None => spec.clone(),
            },
        }
    }

    /// The Measure menu of panel `i`, for each of its signals.
    fn measure_menu(&mut self, ui: &mut egui::Ui, i: usize) {
        let mut signals: Vec<String> = Vec::new();
        for part in &self.panels[i].parts {
            let s = self.operand(part);
            if !signals.contains(&s) {
                signals.push(s);
            }
        }
        if let [one] = signals.as_slice() {
            self.calc.menu(ui, &self.plot, one);
            return;
        }
        for s in signals {
            ui.menu_button(&s, |ui| self.calc.menu(ui, &self.plot, &s));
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

    /// Take signals of the framed window away; returns how many.
    pub fn remove(&mut self, gone: &dyn Fn(&str) -> bool) -> usize {
        let mut n = 0;
        for p in std::mem::take(&mut self.panels) {
            let (window, size, before) = (p.window, p.size, p.parts.len());
            if window != self.active || !p.parts.iter().any(|s| gone(&s.0)) {
                self.panels.push(p);
                continue;
            }
            let parts: Vec<_> =
                p.parts.into_iter().filter(|s| !gone(&s.0)).collect();
            n += before - parts.len();
            if !parts.is_empty() {
                let mut p = Panel::merged(parts, window);
                p.size = size;
                self.panels.push(p);
            }
        }
        self.drag = None;
        n
    }

    pub fn add(&mut self, spec: String) {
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
        for w in 0..self.windows {
            self.merge_in(w, together);
        }
    }

    /// One panel in window `w`, or one for each of its signals.
    fn merge_in(&mut self, w: usize, together: bool) {
        if !together {
            let mut out = Vec::new();
            for p in std::mem::take(&mut self.panels) {
                if p.window == w && p.parts.len() > 1 {
                    let parts = p.parts.into_iter();
                    out.extend(parts.map(|q| Panel::merged(vec![q], w)));
                } else {
                    out.push(p);
                }
            }
            self.panels = out;
            return;
        }
        let first = self.panels.iter().position(|p| p.window == w);
        let Some(first) = first else {
            return;
        };
        let mut i = first + 1;
        while i < self.panels.len() {
            if self.panels[i].window == w {
                self.merge(i, first);
            } else {
                i += 1;
            }
        }
    }

    fn add_window(&mut self) {
        if self.windows < MAX_WINDOWS {
            self.active = self.windows;
            self.windows += 1;
            self.use_window(self.active);
        }
    }

    /// Close window `w` with its panels; the others stay as they are.
    fn close_window(&mut self, w: usize) {
        if self.windows < 2 || w >= self.windows {
            return;
        }
        self.panels.retain(|p| p.window != w);
        for p in self.panels.iter_mut().filter(|p| p.window > w) {
            p.window -= 1;
        }
        self.name_widths.closed(w);
        self.windows -= 1;
        if self.active > w || self.active == self.windows {
            self.active -= 1;
        }
        let now = self.look();
        let look = self.looks.closed(w, self.active, now);
        self.set_look(look);
    }

    fn look(&self) -> Look {
        Look {
            u_lo: self.u_lo,
            u_hi: self.u_hi,
            log: self.log,
            cursor_a: self.cursor_a,
            cursor_b: self.cursor_b,
            history: self.history.clone(),
        }
    }

    /// A new window's: the whole sweep.
    fn new_look(&self) -> Look {
        self.look_of(&Pane {
            range: None,
            log: self.plot.log_x,
            cursor_a: None,
            cursor_b: None,
        })
    }

    fn set_look(&mut self, look: Option<Look>) {
        let l = look.unwrap_or_else(|| self.new_look());
        (self.u_lo, self.u_hi, self.log) = (l.u_lo, l.u_hi, l.log);
        (self.cursor_a, self.cursor_b) = (l.cursor_a, l.cursor_b);
        self.history = l.history;
    }

    /// Bring what window `w` has of its own to hand: the range, `log`, the
    /// cursors and `history`.
    pub fn use_window(&mut self, w: usize) {
        if !self.looks.at_hand(w) {
            let now = self.look();
            let look = self.looks.go(w, now);
            self.set_look(look);
        }
    }

    /// Give every window the zoom and cursors at hand.
    fn same_windows(&mut self) {
        let look = self.look();
        let look = self.looks.set(vec![look; self.windows], self.active);
        self.set_look(look);
    }

    fn pane(&self, w: usize) -> Pane {
        let l = if self.looks.at_hand(w) {
            self.look()
        } else {
            match self.looks.get(w) {
                Some(l) => l.clone(),
                None => self.new_look(),
            }
        };
        let all = (l.u_lo, l.u_hi) == self.whole(l.log);
        Pane {
            range: (!all).then_some((l.u_lo, l.u_hi)),
            log: l.log,
            cursor_a: l.cursor_a,
            cursor_b: l.cursor_b,
        }
    }

    fn look_of(&self, p: &Pane) -> Look {
        // a log axis needs values above zero
        let log = p.log && self.plot.x_range().0 > 0.0;
        let range = p.range.filter(|(lo, hi)| log == p.log && hi > lo);
        let (u_lo, u_hi) = range.unwrap_or_else(|| self.whole(log));
        Look {
            u_lo,
            u_hi,
            log,
            cursor_a: p.cursor_a,
            cursor_b: p.cursor_b,
            history: crate::model::History::new((u_lo, u_hi, log)),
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
                self.use_window(self.active);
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

    /// The panels: one window or more, each with its own zoom and cursors.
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
                self.use_window(w);
                self.window(ui, tile.shrink(1.0), w, &mut drawn);
                let now = ui.input(|i| i.time);
                self.history.note((self.u_lo, self.u_hi, self.log), now);
                let id = ui.id().with(("close", w));
                if crate::window::close_button(ui, id, *tile) {
                    close = Some(w);
                }
            }
            self.use_window(self.active);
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
        let complex = self.plot.complex;
        let mut add = None;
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
    fn name_width(&self, panels: &[usize], window: usize, width: f32) -> f32 {
        let least = crate::window::MIN_NAMES;
        let chosen = self.name_widths.get(window, self.settings.prefs.names);
        if let Some(w) = chosen {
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
        let rect = crate::window::heading(
            ui,
            rect,
            Some(self.plot.about.as_str()),
            self.windows,
        );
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
        let names = self.name_width(&mine, window, rect.width());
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
            let mut top = rect.top();
            let y = resp.interact_pointer_pos().map_or(0.0, |p| p.y);
            self.menu_panel = mine.iter().zip(&heights).find_map(|(i, h)| {
                top += h;
                (y < top).then_some(*i)
            });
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
        // the marked results, each named once; a phase margin at a phase
        let mut named = Vec::new();
        let shows_phase = |p: &Panel| p.units.iter().any(|u| u == "deg");
        let phases = mine.iter().any(|i| shows_phase(&self.panels[*i]));
        let mut measure = None;
        let mut x_axis: Option<Option<String>> = None;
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
                    .filter(|(x, y)| {
                        x.is_finite() && y.is_finite() && (!log || *x > 0.0)
                    })
                    .map(|(x, y)| Pos2::new(self.px(*x, pr), py(*y, axis[ci])))
                    .collect();
                pclip.add(Shape::line(
                    pts,
                    Stroke::new(1.5_f32, p().curves[ci % 8]),
                ));
            }
            let area = crate::sweepcalc::Area {
                rect: pr,
                parts: panel
                    .parts
                    .iter()
                    .map(|p| (p.1.name.as_str(), p.1.curves.len()))
                    .collect(),
                curves: &panel.series.curves,
                phase: shows_phase(panel),
                log,
            };
            self.calc.draw(
                &pclip,
                &area,
                &|x| self.px(x, pr),
                &|v, ci| py(v, axis[ci]),
                phases,
                &mut named,
            );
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
                let signal = self.operand(&panel.parts[0]);
                ui.menu_button("Measure", |ui| {
                    let list = if self.plot.complex {
                        rsvsim_wave::sweep::AC_MENU
                    } else {
                        rsvsim_wave::sweep::DC_MENU
                    };
                    for (label, f) in list {
                        if ui.button(*label).clicked() {
                            measure = Some(format!("{f}({signal})"));
                            ui.close();
                        }
                    }
                });
                if panel.parts.len() == 1
                    && ui
                        .button("Use as X axis")
                        .on_hover_text("Draw the other signals over this one")
                        .clicked()
                {
                    x_axis = Some(Some(panel.spec.clone()));
                    ui.close();
                }
                if let Some((_, swept)) = &self.x_axis
                    && ui
                        .button(format!("X axis: back to {}", swept.x_name))
                        .clicked()
                {
                    x_axis = Some(None);
                    ui.close();
                }
                ui.separator();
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
            let n = self.windows;
            self.name_widths.moved(window, n, d, &mut self.settings);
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
        if let Some(f) = measure {
            self.calc.run(&self.plot, &f);
        }
        if let Some(x) = x_axis {
            if let Err(e) = self.set_x(x.as_deref()) {
                self.status = e;
            }
            // the panels are new
            return;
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
}

/// `series` as a table; `look`: the visible range and the cursors.
fn export_data(
    plot: &XyPlot,
    series: &[Series],
    look: ((f64, f64), Option<f64>, Option<f64>),
    o: &crate::export::Opts,
    format: rsvsim_wave::data::Format,
) -> Result<String, String> {
    use rsvsim_wave::data;
    if format == data::Format::Pwl {
        return Err(
            "a source needs a signal over time: choose CSV for a sweep".into(),
        );
    }
    if series.is_empty() {
        return Err("nothing to export: add signals first".into());
    }
    data::sweep_csv(plot, series, export_xs(look, o))
}

/// The part of the sweep to export; none: all.
fn export_xs(
    (view, ca, cb): ((f64, f64), Option<f64>, Option<f64>),
    o: &crate::export::Opts,
) -> Option<(f64, f64)> {
    use crate::export::Range;
    match o.range {
        Range::View => Some(view),
        Range::All => None,
        Range::Cursors => match (ca, cb) {
            (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
            _ => Some(view),
        },
    }
}

/// `series` as an SVG plot; `look`: the visible range, log x, cursors.
fn export_svg(
    plot: &XyPlot,
    series: &[Series],
    look: ((f64, f64), bool, Option<f64>, Option<f64>),
    o: &crate::export::Opts,
) -> Result<String, String> {
    let (view, log, ca, cb) = look;
    let x_range = export_xs((view, ca, cb), o);
    if series.is_empty() {
        return Err("nothing to export: add signals first".into());
    }
    let title = o.title.trim();
    Ok(xy::svg(
        plot,
        series,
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
pub fn value_text(v: f64, unit: &str) -> String {
    match unit {
        "dB" | "deg" => format!("{v:.3} {unit}"),
        u => si(v, u),
    }
}

impl XyApp {
    fn screenshot_dialog(&mut self) {
        if let Some(p) = crate::help::save_png_as(Some(&self.file)) {
            self.shot.save(p);
        }
    }

    /// The menu bar: File, View, Help.
    /// An entry of the native menu bar: the same as a click on the egui
    /// entry.
    fn run_cmd(&mut self, c: crate::native_menu::Cmd, ctx: &egui::Context) {
        use crate::native_menu::Cmd;
        let mid = (self.u_lo + self.u_hi) / 2.0;
        match c {
            Cmd::Open => self.asks.push(Ask::Open),
            Cmd::AddFiles => self.asks.push(Ask::AddFiles),
            Cmd::CloseTab => self.asks.push(Ask::CloseTab),
            Cmd::Screenshot => self.screenshot_dialog(),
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
            Cmd::Merge => self.merge_in(self.active, true),
            Cmd::Split => self.merge_in(self.active, false),
            Cmd::NewWindow => self.add_window(),
            Cmd::CloseWindow => self.close_window(self.active),
            Cmd::LogX => {
                if self.plot.x_range().0 > 0.0 {
                    self.log = !self.log;
                    self.fit();
                }
            }
            Cmd::Calculator => self.calc.show = !self.calc.show,
            Cmd::Export => self.export.open = true,
            Cmd::Mcp => self.asks.push(Ask::Mcp),
            Cmd::Help => self.help_open = true,
            Cmd::About => self.about_open = true,
            Cmd::Settings => self.settings.open = true,
            _ => {}
        }
        ctx.request_repaint();
    }

    /// The panels of the framed window, a series for each unit.
    fn shown_series(&self) -> Vec<Series> {
        self.panels
            .iter()
            .filter(|p| p.window == self.active)
            .flat_map(Panel::by_unit)
            .collect()
    }

    /// The framed window's panels as an SVG plot.
    pub fn export(&self, o: &crate::export::Opts) -> Result<String, String> {
        let look = (self.range(), self.log, self.cursor_a, self.cursor_b);
        export_svg(&self.plot, &self.shown_series(), look, o)
    }

    /// Their numbers.
    pub fn export_data(
        &self,
        o: &crate::export::Opts,
        format: rsvsim_wave::data::Format,
    ) -> Result<String, String> {
        let look = (self.range(), self.cursor_a, self.cursor_b);
        export_data(&self.plot, &self.shown_series(), look, o, format)
    }

    /// The visible x range.
    pub fn range(&self) -> (f64, f64) {
        (self.x(self.u_lo), self.x(self.u_hi))
    }

    /// Show `lo` to `hi`.
    pub fn show(&mut self, lo: f64, hi: f64) {
        (self.u_lo, self.u_hi) = (self.u(lo), self.u(hi));
        self.clamp();
    }

    /// Whether a menu entry's mark is set.
    fn is_on(&self, c: crate::native_menu::Cmd) -> bool {
        use crate::native_menu::Cmd;
        match c {
            Cmd::LogX => self.log,
            Cmd::Calculator => self.calc.show,
            _ => false,
        }
    }

    /// Whether a menu entry can be chosen now.
    fn can(&self, c: crate::native_menu::Cmd) -> bool {
        use crate::native_menu::Cmd;
        match c {
            Cmd::LogX => self.plot.x_range().0 > 0.0,
            Cmd::ZoomBack => self.history.can_go_back(),
            Cmd::NewWindow => self.windows < MAX_WINDOWS,
            Cmd::CloseWindow => self.windows > 1,
            c => !TIME_ONLY.contains(&c),
        }
    }

    /// The Export window (File ▸ Export plot…): format, range, width,
    /// title and a preview.
    fn export_window(&mut self, ctx: &egui::Context) {
        use std::hash::{Hash, Hasher};
        let series = self.shown_series();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            self.active,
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
        let look = (view, log, ca, cb);
        let svg = |o: &crate::export::Opts| export_svg(plot, &series, look, o);
        let subject = crate::export::Subject {
            kind: "plot",
            data: h.finish(),
            cursors,
            any_cursor: ca.is_some() || cb.is_some(),
            start: &self.file,
            svg: &svg,
            text: &|o, f| export_data(plot, &series, (view, ca, cb), o, f),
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
                self.asks.push(Ask::Open);
            }
            if ui.button("Add files to the list…").clicked() {
                ui.close();
                self.asks.push(Ask::AddFiles);
            }
            if ui
                .add(
                    egui::Button::new("Close tab")
                        .shortcut_text(crate::help::cmd("W")),
                )
                .clicked()
            {
                ui.close();
                self.asks.push(Ask::CloseTab);
            }
            ui.separator();
            if ui.button("Save screenshot…").clicked() {
                ui.close();
                self.screenshot_dialog();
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
                self.merge_in(self.active, true);
                ui.close();
            }
            if ui.button("Split merged signals").clicked() {
                self.merge_in(self.active, false);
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
            if ui.checkbox(&mut self.calc.show, "Calculator").clicked() {
                ui.close();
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

impl XyApp {
    fn toolbar(&mut self, ui: &mut egui::Ui) {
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
                self.merge_in(self.active, true);
            }
            if ui
                .button("Split")
                .on_hover_text("Each signal in its own panel")
                .clicked()
            {
                self.merge_in(self.active, false);
            }
            if ui
                .add_enabled(
                    self.windows < MAX_WINDOWS,
                    egui::Button::new("+ Window"),
                )
                .on_hover_text(
                    "Another window beside these, with its own zoom and \
                         cursors; click a window to use the toolbar for it",
                )
                .clicked()
            {
                self.add_window();
            }
            let (lo, _) = self.plot.x_range();
            if lo > 0.0 && ui.checkbox(&mut self.log, "log x").changed() {
                self.fit();
            }
            ui.separator();
            ui.toggle_value(&mut self.calc.show, "Calculator")
                .on_hover_text(if self.plot.complex {
                    "Bandwidth, unity gain, phase and gain margin, group \
                     delay, and formulas such as v(out)/v(in)"
                } else {
                    "Switching point, gain, output swing, noise margins, and \
                     formulas such as v(a)-v(b)"
                });
            self.show_overview(ui);
        });
    }

    /// The first signal of the framed window over the whole sweep, at the
    /// right end of the toolbar.
    fn show_overview(&mut self, ui: &egui::Ui) {
        let panel = self.panels.iter().find(|p| p.window == self.active);
        let (Some(r), Some((spec, series))) = (
            crate::overview::place(ui),
            panel.and_then(|p| p.parts.first()),
        ) else {
            return;
        };
        let axis = crate::overview::Axis {
            full: self.full(),
            view: (self.u_lo, self.u_hi),
            cursors: [self.cursor_a, self.cursor_b]
                .map(|c| c.map(|x| self.u(x))),
        };
        let log = self.log;
        let u = |x: f64| match log {
            true if x > 0.0 => x.log10(),
            true => f64::NAN,
            false => x,
        };
        (self.u_lo, self.u_hi) =
            self.overview
                .show_sweep(ui, r, spec, &series.curves, &u, axis);
    }
}

impl Page for XyApp {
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
        (self.can(c), self.is_on(c))
    }

    fn filter(&mut self) -> &mut String {
        &mut self.filter
    }

    fn hint(&self) -> &'static str {
        "double-click or drag adds a panel; right-click for views"
    }

    fn signals(&mut self, ui: &mut egui::Ui) {
        self.side(ui);
    }

    fn frame(&mut self, ctx: &egui::Context, mut nav: Option<&mut Nav>) {
        crate::icon::settle(ctx);
        self.settings.frame(ctx);
        self.history
            .note((self.u_lo, self.u_hi, self.log), ctx.input(|i| i.time));
        {
            use egui::{Key, KeyboardShortcut, Modifiers};
            let sc = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
            let (open, close, quit, prefs) = ctx.input_mut(|i| {
                (
                    i.consume_shortcut(&sc(Key::O)),
                    i.consume_shortcut(&sc(Key::W)),
                    i.consume_shortcut(&sc(Key::Q)),
                    i.consume_shortcut(&sc(Key::Comma)),
                )
            });
            if prefs {
                self.settings.open = true;
            }
            if open {
                self.asks.push(Ask::Open);
            }
            if close {
                self.asks.push(Ask::CloseTab);
            }
            if quit {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        self.keys(ctx);
        // row 1: the menu bar (at the top of the screen on macOS); row 2:
        // the header and view buttons
        if self.native.active(ctx, crate::native_menu::Kind::Waves) {
            for c in self.native.activated() {
                self.run_cmd(c, ctx);
            }
            let mut native = std::mem::take(&mut self.native);
            native.sync(
                &|c| self.is_on(c),
                &|c| self.can(c),
                crate::native_menu::typing(ctx),
            );
            self.native = native;
        } else {
            egui::TopBottomPanel::top("menubar").show(ctx, |ui| {
                egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
            });
        }
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| self.toolbar(ui));
        let shot = &mut self.shot;
        let mut msg = None;
        crate::help::help_window(
            ctx,
            &mut self.help_open,
            &[
                &crate::help::XY_MOUSE,
                &crate::help::XY_KEYS,
                &crate::help::XY_PANELS,
                &crate::help::XY_CALC,
            ],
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
        self.export_window(ctx);
        egui::TopBottomPanel::bottom("status")
            .show(ctx, |ui| self.status_bar(ui));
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
        if self.calc.show {
            let signal = self
                .panels
                .iter()
                .find(|p| p.window == self.active)
                .and_then(|p| p.parts.first())
                .map(|part| self.operand(part));
            let draw = egui::SidePanel::right("sweep calculator")
                .resizable(true)
                .default_width(320.0)
                .min_width(240.0)
                .show(ctx, |ui| {
                    ui.set_min_width(ui.max_rect().width());
                    self.calc.ui(ui, &self.plot, signal.as_deref())
                });
            if let Some(f) = draw.inner {
                self.add(f);
            }
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.plots(ui));
        if let Some(m) = msg.or(self.shot.step(ctx, "main")) {
            self.status = m;
        }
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
        let plots = rsvsim_wave::raw::parse(raw.as_bytes()).unwrap();
        let plot = XyPlot::from_raw(&plots[0]);
        let panels = vec![
            series("v(a)", "V", 1.0),
            series("i(b)", "A", 1.0),
            series("v(c)", "V", 2.0),
        ];
        XyApp::new(plot, panels, "t.raw".into())
    }

    fn specs(a: &XyApp, window: usize) -> Vec<&str> {
        a.panels
            .iter()
            .filter(|p| p.window == window)
            .map(|p| p.spec.as_str())
            .collect()
    }

    #[test]
    fn a_signal_becomes_the_x_axis() {
        let mut a = app();
        let (name, first) = (a.plot.x_name.clone(), a.plot.names()[0].clone());
        let before = a.plot.x_range();
        a.add(first.clone());
        a.set_x(Some(&first)).unwrap();
        assert!(a.plot.x_name.starts_with(&first));
        assert_eq!(a.panels.len(), 1);
        let kept = a.layout();
        a.set_x(None).unwrap();
        assert_eq!((a.plot.x_name.clone(), a.plot.x_range()), (name, before));
        assert!(a.apply(&kept).is_empty());
        assert!(a.x_axis.is_some());
        assert!(a.set_x(Some("v(nothing)")).is_err());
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
        // a closed window takes its panels along
        a.close_window(0);
        assert_eq!(specs(&a, 0), ["v(c), v(e)"]);
        assert_eq!(a.windows, 1);
    }

    #[test]
    fn the_overview_chooses_the_visible_part() {
        use egui::{Event, Modifiers, PointerButton, RawInput};
        let mut a = app();
        let go = |a: &mut XyApp, path: Option<(f32, f32)>| {
            let ctx = egui::Context::default();
            let w = crate::overview::MAX_W;
            let at = |f: f32| Pos2::new(1400.0 - 8.0 - 4.0 - w + w * f, 16.0);
            let press = |f: f32, pressed| Event::PointerButton {
                pos: at(f),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let mut b = vec![vec![], vec![]];
            if let Some((x, y)) = path {
                b.push(vec![Event::PointerMoved(at(x))]);
                b.push(vec![press(x, true)]);
                b.push(vec![Event::PointerMoved(at(f32::midpoint(x, y)))]);
                b.push(vec![Event::PointerMoved(at(y))]);
                b.push(vec![press(y, false)]);
            }
            for (n, events) in b.into_iter().enumerate() {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        Vec2::new(1400.0, 300.0),
                    )),
                    time: Some(n as f64 * 0.5),
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| a.toolbar(ui));
                });
            }
        };
        let near = |a: &XyApp, lo: f64, hi: f64| {
            assert!(
                (a.u_lo - lo).abs() < 0.02 && (a.u_hi - hi).abs() < 0.02,
                "{}..{}",
                a.u_lo,
                a.u_hi
            );
        };
        // drawing alone changes nothing
        go(&mut a, None);
        assert_eq!((a.u_lo, a.u_hi), (0.0, 1.0));
        go(&mut a, Some((0.0, 0.5)));
        near(&a, 0.5, 1.0);
        go(&mut a, Some((1.0, 0.75)));
        near(&a, 0.5, 0.75);
        go(&mut a, Some((0.6, 0.2)));
        near(&a, 0.1, 0.35);
        // no signals: no overview
        a.panels.clear();
        go(&mut a, Some((0.6, 0.2)));
        near(&a, 0.1, 0.35);
    }

    #[test]
    fn each_window_has_its_own_cursors() {
        let mut a = app();
        a.cursor_a = Some(0.25);
        a.add_window();
        assert_eq!((a.active, a.cursor_a), (1, None));
        a.cursor_a = Some(0.75);
        let l = a.layout();
        let text = toml::to_string(&l).unwrap();
        a.apply(&toml::from_str(&text).unwrap());
        assert_eq!(a.layout().panes, l.panes);
        a.use_window(0);
        assert_eq!(a.cursor_a, Some(0.25));
        a.use_window(1);
        assert_eq!(a.cursor_a, Some(0.75));
        a.close_window(1);
        assert_eq!((a.windows, a.cursor_a), (1, Some(0.25)));
    }

    #[test]
    fn each_window_has_its_own_zoom_and_panels() {
        let mut a = app();
        a.windows = 2;
        a.panels[2].window = 1;
        a.panels[2].size = 3.0;
        a.zoom(0.5, 0.0);
        a.merge_in(0, true);
        a.fit_vertical();
        assert_eq!(specs(&a, 0), ["v(a), i(b)"]);
        assert_eq!((specs(&a, 1), a.panels[1].size), (vec!["v(c)"], 3.0));
        a.active = 1;
        a.use_window(1);
        assert_eq!((a.u_lo, a.u_hi), (0.0, 1.0));
        a.use_window(0);
        assert_eq!((a.u_lo, a.u_hi), (0.0, 0.5));
        a.active = 0;
        let l = a.layout();
        a.merge_in(0, false);
        assert_eq!(specs(&a, 0), ["v(a)", "i(b)"]);
        a.apply(&l);
        assert_eq!(a.layout().panes, l.panes);
        assert_eq!(a.u_hi, 0.5);
    }

    #[test]
    fn measurements_stay_with_the_layout() {
        let mut a = app();
        a.panels.clear();
        a.add("v(e)".into());
        a.add("v(e) * 2".into());
        assert_eq!(specs(&a, 0), ["v(e)", "v(e) * 2"]);
        let parts: Vec<String> =
            a.panels.iter().map(|p| a.operand(&p.parts[0])).collect();
        assert_eq!(parts, ["v(e)", "v(e) * 2"]);
        a.calc.run(&a.plot, "cross(v(e), 1.5)");
        // a curve and a mistake are not kept
        a.calc.run(&a.plot, "v(e) * 2");
        a.calc.run(&a.plot, "nothing(v(e))");
        assert_eq!(a.calc.formulas(), ["cross(v(e), 1.5)"]);
        let l = a.layout();
        let text = toml::to_string(&l).unwrap();
        let l: Layout = toml::from_str(&text).unwrap();
        a.calc = SweepCalc::default();
        assert!(a.apply(&l).is_empty());
        assert_eq!(a.calc.formulas().len(), 1);
        assert!(a.calc.show);
        // both panels read v(e): marked in both, named once
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(1200.0, 700.0),
                )),
                ..Default::default()
            };
            shapes = ctx.run(input, |ctx| a.frame(ctx, None)).shapes;
        }
        let named = shapes.iter().filter(|s| {
            matches!(&s.shape, Shape::Text(t)
                if t.galley.text() == "cross 500 mV")
        });
        assert_eq!(named.count(), 1);
    }
}
