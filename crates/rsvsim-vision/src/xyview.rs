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

const NAME_W: f32 = 230.0;
const AXIS_H: f32 = 30.0;
const MIN_PANEL_H: f32 = 110.0;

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
        .map(|s| {
            plot.series(s).map(|series| Panel {
                spec: s.clone(),
                series,
            })
        })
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
            .add(egui::Button::new("Fit").shortcut_text("F"))
            .clicked()
        {
            self.fit();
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
                self.panels.push(Panel { spec, series });
            }
            Err(e) => self.status = e,
        }
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.text_edit_singleline(&mut self.filter);
        });
        ui.label(
            egui::RichText::new(
                "double-click adds a panel; right-click for views",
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
                self.fit();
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

    fn plots(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let (rect, resp) =
            ui.allocate_exact_size(avail.size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, p().bg);
        let plot_l = rect.left() + NAME_W;
        let plot_w = (rect.width() - NAME_W - 14.0).max(60.0);
        let n = self.panels.len().max(1) as f32;
        let ph = ((rect.height() - AXIS_H) / n).max(MIN_PANEL_H);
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
        if self.panels.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "double-click a vector on the left to plot it",
                FontId::proportional(14.0),
                p().dim,
            );
        }
        for (pi, panel) in self.panels.iter().enumerate() {
            let top = rect.top() + pi as f32 * ph;
            let pr = Rect::from_min_size(
                Pos2::new(plot_l, top + 8.0),
                Vec2::new(plot_w, ph - 16.0),
            );
            if pr.top() > rect.bottom() {
                break;
            }
            let pclip = painter.with_clip_rect(pr.expand(1.0).intersect(rect));
            // y range from the visible points
            let (xlo, xhi) = (self.x(self.u_lo), self.x(self.u_hi));
            let (mut ylo, mut yhi) = panel
                .series
                .curves
                .iter()
                .flat_map(|c| &c.points)
                .filter(|(x, y)| {
                    *x >= xlo.min(xhi) && *x <= xhi.max(xlo) && y.is_finite()
                })
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), p| {
                    (l.min(p.1), h.max(p.1))
                });
            if !ylo.is_finite() {
                (ylo, yhi) = (0.0, 1.0);
            }
            if yhi - ylo < 1e-15 * yhi.abs().max(1e-30) {
                let d = yhi.abs().max(1e-12) * 0.1;
                (ylo, yhi) = (ylo - d, yhi + d);
            }
            let first = nice_ticks(ylo, yhi, 4);
            let step = if first.len() > 1 {
                first[1] - first[0]
            } else {
                (yhi - ylo) / 4.0
            };
            let mut yticks = first.clone();
            if step > 0.0 {
                ylo = (ylo / step + 1e-9).floor() * step;
                yhi = (yhi / step - 1e-9).ceil() * step;
                // the same step after rounding out, so both ends get a label
                let k = ((yhi - ylo) / step).round() as usize;
                yticks = (0..=k).map(|i| ylo + i as f64 * step).collect();
            }
            let py = |v: f64| {
                pr.bottom() - ((v - ylo) / (yhi - ylo)) as f32 * pr.height()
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
            let unit_tick =
                if panel.series.unit == "dB" || panel.series.unit == "deg" {
                    ""
                } else {
                    panel.series.unit.as_str()
                };
            for v in yticks {
                let y = py(v);
                pclip.line_segment(
                    [Pos2::new(pr.left(), y), Pos2::new(pr.right(), y)],
                    Stroke::new(1.0_f32, p().grid_minor),
                );
                painter.text(
                    Pos2::new(pr.left() - 4.0, y),
                    Align2::RIGHT_CENTER,
                    si(v, unit_tick),
                    FontId::monospace(10.0),
                    p().dim,
                );
            }
            for (ci, c) in panel.series.curves.iter().enumerate() {
                let pts: Vec<Pos2> = c
                    .points
                    .iter()
                    .filter(|(x, y)| y.is_finite() && (!log || *x > 0.0))
                    .map(|(x, y)| Pos2::new(self.px(*x, pr), py(*y)))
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
                Vec2::new(NAME_W - 60.0, ph),
            );
            painter.text(
                Pos2::new(rect.left() + 8.0, top + 16.0),
                Align2::LEFT_CENTER,
                &panel.series.name,
                FontId::monospace(12.0),
                p().curves[0],
            );
            if !panel.series.unit.is_empty() {
                painter.text(
                    Pos2::new(rect.left() + 8.0, top + 31.0),
                    Align2::LEFT_CENTER,
                    format!("({})", panel.series.unit),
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
                        (Some(l), Some(v)) => format!(
                            "{l}: {}",
                            value_text(v, &panel.series.unit)
                        ),
                        (None, Some(v)) => value_text(v, &panel.series.unit),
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
                Sense::click(),
            );
            let complex = self.plot.complex;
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
                if pi > 0 && ui.button("Move up").clicked() {
                    move_up = Some(pi);
                    ui.close();
                }
                if ui.button("Remove").clicked() {
                    remove = Some(pi);
                    ui.close();
                }
            });
        }
        if let Some((i, spec)) = change {
            match self.plot.series(&spec) {
                Ok(series) => self.panels[i] = Panel { spec, series },
                Err(e) => self.status = e,
            }
        }
        if let Some(i) = move_up {
            self.panels.swap(i, i - 1);
        }
        if let Some(i) = remove {
            self.panels.remove(i);
        }

        // x axis labels
        let base = (rect.top() + n * ph).min(rect.bottom() - AXIS_H) + 4.0;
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
            Pos2::new(rect.left() + 8.0, base + 6.0),
            Align2::LEFT_TOP,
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
            for p in &self.panels {
                for c in &p.series.curves {
                    if let Some(v) = value_at(c, x, log) {
                        let lab = c
                            .label
                            .as_ref()
                            .map_or(String::new(), |l| format!(" [{l}]"));
                        t += &format!(
                            "\n{}{lab} = {}",
                            p.series.name,
                            value_text(v, &p.series.unit)
                        );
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
            Cmd::ZoomBack => self.zoom_back(),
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
            self.panels.iter().map(|p| p.series.clone()).collect();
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
                .add(egui::Button::new("Fit").shortcut_text("F"))
                .clicked()
            {
                self.fit();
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
            let log = self.log;
            let back = self.history.can_go_back();
            self.native.sync(
                &|c| c == crate::native_menu::Cmd::LogX && log,
                &|c| match c {
                    crate::native_menu::Cmd::LogX => log_ok,
                    crate::native_menu::Cmd::ZoomBack => back,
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
                if ui.button("Fit").on_hover_text("Whole sweep (F)").clicked() {
                    self.fit();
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
