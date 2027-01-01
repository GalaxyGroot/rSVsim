//! The Spectrum panel: the frequencies in a signal, and its distortion,
//! noise and effective bits.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke,
    Vec2,
};
use rsvsim_wave::{
    Zs,
    spectrum::{self, Options, Spectrum, Window},
    xy::{nice_ticks, si, si6},
};

use crate::{model::Model, theme::p};

/// Which part of the run is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    All,
    View,
    Cursors,
}

impl Range {
    pub fn times(self, m: &Model) -> (Zs, Zs) {
        match (self, m.cursor_a, m.cursor_b) {
            (Range::View, ..) => {
                let from = m.view.from.max(0.0) as Zs;
                (from, (m.view.to.max(0.0) as Zs).min(m.end))
            }
            (Range::Cursors, Some(a), Some(b)) => (a.min(b), a.max(b)),
            _ => (0, m.end),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, m: &Model) {
        ui.horizontal(|ui| {
            ui.label("Range");
            ui.radio_value(self, Range::All, "whole run");
            ui.radio_value(self, Range::View, "visible part");
            let both = m.cursor_a.is_some() && m.cursor_b.is_some();
            ui.add_enabled_ui(both, |ui| {
                ui.radio_value(self, Range::Cursors, "A to B")
                    .on_disabled_hover_text(
                        "Click in the waves for cursor A, Shift+click for B",
                    );
            });
        });
    }
}

/// What a spectrum was made of.
#[derive(Clone, PartialEq)]
struct Key {
    signal: String,
    clock: String,
    options: Options,
    range: (Zs, Zs),
}

pub struct SpectrumPanel {
    pub show: bool,
    pub popped: bool,
    pub signal: String,
    /// As typed; empty: the default.
    pub freq: String,
    pub clock: String,
    pub window: String,
    pub band: String,
    pub harmonics: usize,
    pub range: Range,
    /// A logarithmic frequency axis.
    log: bool,
    /// Heights to the tone (dBc), not to 1 V.
    relative: bool,
    /// The part of the frequency axis that is shown; none: what is of
    /// interest.
    zoom: Option<(f64, f64)>,
    drag: Option<f64>,
    /// The result of the last Run.
    made: Option<(Key, Spectrum)>,
    /// Why the last Run gave none.
    error: Option<String>,
    msg: Result<String, String>,
}

impl Default for SpectrumPanel {
    fn default() -> Self {
        SpectrumPanel {
            show: false,
            popped: false,
            signal: String::new(),
            freq: String::new(),
            clock: String::new(),
            window: String::new(),
            band: String::new(),
            harmonics: 9,
            range: Range::All,
            log: false,
            relative: false,
            zoom: None,
            drag: None,
            made: None,
            error: None,
            msg: Ok(String::new()),
        }
    }
}

/// The plot's frequency axis.
struct Axis {
    lo: f64,
    hi: f64,
    log: bool,
    r: Rect,
}

impl Axis {
    fn u(&self, f: f64) -> f64 {
        if self.log { f.max(1e-30).log10() } else { f }
    }
    fn px(&self, f: f64) -> f32 {
        let (a, b) = (self.u(self.lo), self.u(self.hi));
        let part = (self.u(f) - a) / (b - a);
        self.r.left() + (part * f64::from(self.r.width())) as f32
    }
    fn at(&self, x: f32) -> f64 {
        let (a, b) = (self.u(self.lo), self.u(self.hi));
        let part = f64::from((x - self.r.left()) / self.r.width());
        let u = a + part.clamp(0.0, 1.0) * (b - a);
        if self.log { 10f64.powf(u) } else { u }
    }
    fn ticks(&self) -> Vec<f64> {
        if !self.log || self.hi / self.lo < 10.0 {
            let n = (self.r.width() / 80.0) as usize;
            return nice_ticks(self.lo, self.hi, n.max(2));
        }
        let (a, b) = (self.lo.log10().ceil(), self.hi.log10().floor());
        let every = ((b - a) / f64::from(self.r.width() / 60.0)).ceil();
        (0..)
            .map(|k| a + f64::from(k) * every.max(1.0))
            .take_while(|d| *d <= b)
            .map(|d| 10f64.powf(d))
            .collect()
    }
}

impl SpectrumPanel {
    pub fn new(popped: bool) -> Self {
        SpectrumPanel {
            popped,
            ..Default::default()
        }
    }

    /// Choose a signal; Run calculates.
    pub fn open(&mut self, signal: &str) {
        self.reset();
        self.show = true;
        self.zoom = None;
        self.signal = signal.into();
    }

    fn options(&self) -> Result<Options, String> {
        Ok(Options {
            harmonics: self.harmonics,
            ..Options::parse(&self.window, &self.freq, &self.band)?
        })
    }

    /// Forget the result and free its memory; the settings stay.
    pub fn reset(&mut self) {
        self.made = None;
        self.error = None;
        self.msg = Ok(String::new());
    }

    fn key(&self, m: &Model) -> Result<Key, String> {
        if self.signal.is_empty() {
            return Err("choose a signal".into());
        }
        Ok(Key {
            signal: self.signal.clone(),
            clock: match self.clock.trim() {
                "" => String::new(),
                c => m.full_name(c)?,
            },
            options: self.options()?,
            range: self.range.times(m),
        })
    }

    /// Calculate, in place of the last result.
    pub fn run(&mut self, m: &mut Model) {
        self.reset();
        let made = self.key(m).and_then(|key| {
            let names = [key.signal.clone(), key.clock.clone()];
            let s = m.with_loaded(&names, |m| {
                let sig = m
                    .sigs
                    .get(&key.signal)
                    .ok_or_else(|| format!("no signal {}", key.signal))?;
                match m.sigs.get(&key.clock) {
                    Some(c) => spectrum::sample(sig, c, key.range)
                        .and_then(|x| spectrum::of_samples(x, &key.options)),
                    None => spectrum::of_signal(sig, key.range, &key.options),
                }
            })?;
            Ok((key, s))
        });
        match made {
            Ok(made) => self.made = Some(made),
            Err(e) => self.error = Some(e),
        }
    }

    /// Run, and the readings as text, for an MCP client.
    pub fn text(&mut self, m: &mut Model) -> Result<String, String> {
        self.run(m);
        let Some((key, s)) = &self.made else {
            return Err(self.error.clone().unwrap_or_default());
        };
        let name = &key.signal;
        let unit = m.unit(name).to_string();
        let r = s.reading.as_ref().map_err(Clone::clone)?;
        let mut out = format!("{name}: {}", s.about());
        out.push_str(&format!("\nDC: {}", si6(s.dc, &unit)));
        for (what, value) in r.rows(&unit) {
            out.push_str(&format!("\n{what}: {value}"));
        }
        for h in &r.harmonics {
            out.push_str(&format!(
                "\nharmonic {} at {}: {} ({:.1} dBc)",
                h.n,
                si(h.freq, "Hz"),
                si(h.amplitude, &unit),
                20.0 * (h.amplitude / r.amplitude).log10()
            ));
        }
        Ok(out)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        heading(ui, "Spectrum", &mut self.popped);
        if self.signal.is_empty()
            && let Some(l) = m.selected.and_then(|i| m.lanes.get(i))
        {
            self.signal.clone_from(&l.name);
        }
        self.settings(ui, m);
        let stale = self
            .made
            .as_ref()
            .map(|(k, _)| self.key(m).ok().as_ref() != Some(k));
        match run_bar(ui, stale, &self.error) {
            Some(Press::Run) => self.run(m),
            Some(Press::Reset) => self.reset(),
            None => {}
        }
        ui.separator();
        // the spectrum is taken out while it is drawn
        let made = self.made.take();
        if let Some((key, s)) = &made {
            let unit = m.unit(&key.signal).to_string();
            self.look(ui, s, key, m);
            let height = if self.popped {
                (ui.available_height() - 230.0).max(160.0)
            } else {
                240.0
            };
            self.plot(ui, s, key, &unit, height);
            egui::ScrollArea::vertical()
                .id_salt("spectrum readings")
                .auto_shrink([false, true])
                .show(ui, |ui| readings(ui, s, &unit));
        }
        self.made = made;
    }

    fn settings(&mut self, ui: &mut egui::Ui, m: &Model) {
        let field = |ui: &mut egui::Ui, text: &mut String, hint, tip| {
            ui.add(
                egui::TextEdit::singleline(text)
                    .hint_text(hint)
                    .desired_width(110.0),
            )
            .on_hover_text(tip);
        };
        egui::Grid::new("spectrum settings")
            .num_columns(4)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label("Signal");
                signals(ui, "spectrum signal", &mut self.signal, m);
                ui.label("Window");
                let shown = match self.window.as_str() {
                    "" => "auto",
                    w => w,
                }
                .to_string();
                egui::ComboBox::from_id_salt("spectrum window")
                    .selected_text(shown)
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.window,
                            String::new(),
                            "auto",
                        )
                        .on_hover_text("harris; none for a few whole periods");
                        for w in Window::ALL {
                            ui.selectable_value(
                                &mut self.window,
                                w.name().into(),
                                w.name(),
                            )
                            .on_hover_text(w.help());
                        }
                    });
                ui.end_row();
                ui.label("Tone");
                field(
                    ui,
                    &mut self.freq,
                    "largest line",
                    "Its frequency, e.g. 1k or 2.5meg: only whole periods \
                     are used then",
                );
                ui.label("Clock");
                field(
                    ui,
                    &mut self.clock,
                    "none",
                    "For the data of a converter: sample at the rising edges \
                     of this signal",
                );
                ui.end_row();
                ui.label("Band");
                field(
                    ui,
                    &mut self.band,
                    "all",
                    "Only this part counts, e.g. 20,20k",
                );
                ui.label("Harmonics");
                ui.add(egui::DragValue::new(&mut self.harmonics).range(2..=99))
                    .on_hover_text("The highest one that counts as distortion");
                ui.end_row();
            });
        self.range.ui(ui, m);
    }

    fn look(&mut self, ui: &mut egui::Ui, s: &Spectrum, key: &Key, m: &Model) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.log, "Log axis");
            ui.checkbox(&mut self.relative, "dBc")
                .on_hover_text("Heights relative to the tone");
            if ui.small_button("Fit").clicked() {
                self.zoom = None;
            }
            if ui
                .small_button("Save…")
                .on_hover_text("A picture, a table (.csv) or .raw")
                .clicked()
                && let Some(path) =
                    ask(m.source.path(), "spectrum", &spectrum::FILES)
            {
                self.msg = self.save(s, key, m, &path);
            }
        });
        match &self.msg {
            Ok(t) if !t.is_empty() => {
                ui.label(RichText::new(t).color(p().dim));
            }
            Err(e) => {
                ui.label(RichText::new(e).color(p().diff));
            }
            _ => {}
        }
    }

    fn save(
        &self,
        s: &Spectrum,
        key: &Key,
        m: &Model,
        path: &std::path::Path,
    ) -> Result<String, String> {
        if path == m.source.path() {
            return Err("that is the open file: choose another name".into());
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let title = m
            .source
            .path()
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let range = Some(self.shown(s, key));
        let list = [(key.signal.clone(), s)];
        let bytes = spectrum::encode(&title, &list, &ext, self.log, range)?;
        std::fs::write(path, bytes)
            .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        Ok(format!("saved {}", path.display()))
    }

    fn shown(&self, s: &Spectrum, key: &Key) -> (f64, f64) {
        self.zoom.unwrap_or_else(|| {
            spectrum::span(s, &key.options, !key.clock.is_empty())
        })
    }

    fn plot(
        &mut self,
        ui: &mut egui::Ui,
        s: &Spectrum,
        key: &Key,
        unit: &str,
        height: f32,
    ) {
        let size = Vec2::new(ui.available_width(), height);
        let (all, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let r = Rect::from_min_max(
            all.min + Vec2::new(46.0, 8.0),
            all.max - Vec2::new(10.0, 20.0),
        );
        let painter = ui.painter_at(all);
        painter.rect_filled(r, 0.0, p().bg);
        let (lo, hi) = self.shown(s, key);
        let axis = Axis {
            lo,
            hi,
            log: self.log,
            r,
        };
        let one = match (&s.reading, self.relative) {
            (Ok(r), true) => r.amplitude,
            _ => 1.0,
        };
        let db = |k: usize| 20.0 * (s.height(k) / one).max(1e-20).log10();
        let last = s.bins.len() - 1;
        let bin = |f: f64| ((f / s.step).max(1.0) as usize).min(last);
        let (first, end) = (bin(lo), (bin(hi) + 1).min(last));
        // from a little above the top to a little below most lines
        let mut sorted: Vec<f64> = (first..=end).map(db).collect();
        sorted.sort_unstable_by(f64::total_cmp);
        let top = sorted.last().copied().unwrap_or(0.0);
        let low = sorted.get(sorted.len() / 10).copied().unwrap_or(top);
        let low = low.clamp(top - 180.0, top - 40.0);
        // with room for the marks
        let top = ((top + 0.12 * (top - low)) / 10.0).ceil() * 10.0;
        let low = (low / 10.0).floor() * 10.0;
        let y =
            |v: f64| r.top() + ((top - v) / (top - low)) as f32 * r.height();
        let font = FontId::proportional(10.5);
        for t in nice_ticks(low, top, 6) {
            painter.hline(r.x_range(), y(t), Stroke::new(1.0_f32, p().grid));
            painter.text(
                Pos2::new(r.left() - 4.0, y(t)),
                Align2::RIGHT_CENTER,
                format!("{t}"),
                font.clone(),
                p().dim,
            );
        }
        for t in axis.ticks() {
            painter.vline(
                axis.px(t),
                r.y_range(),
                Stroke::new(1.0_f32, p().grid),
            );
            painter.text(
                Pos2::new(axis.px(t), r.bottom() + 3.0),
                Align2::CENTER_TOP,
                si(t, "Hz"),
                font.clone(),
                p().dim,
            );
        }
        let label = match (self.relative, unit) {
            (true, _) => "dBc".to_string(),
            (_, u) => format!("dB{u}"),
        };
        painter.text(
            all.left_top() + Vec2::new(2.0, 0.0),
            Align2::LEFT_TOP,
            label,
            font.clone(),
            p().dim,
        );
        let inner = ui.painter_at(r);
        let points = crate::app::thin(
            (first..=end)
                .map(|k| Pos2::new(axis.px(s.freq(k)), y(db(k))))
                .collect(),
        );
        inner.add(Shape::line(points, Stroke::new(1.2_f32, p().curves[0])));
        if let Ok(read) = &s.reading {
            let mark = |f: f64, text: String, color: Color32| {
                let k = (f / s.step).round() as usize;
                let near = k.saturating_sub(1)..=(k + 1).min(last);
                let v = near.map(db).fold(f64::NEG_INFINITY, f64::max);
                let at =
                    Pos2::new(axis.px(f), y(v.max(low)).max(r.top() + 14.0));
                inner.circle_filled(at, 3.0, color);
                // the whole label stays inside the plot
                let text = inner.layout_no_wrap(text, font.clone(), color);
                let size = text.size();
                let x =
                    (at.x - size.x / 2.0).min(r.right() - size.x).max(r.left());
                inner.galley(Pos2::new(x, at.y - 4.0 - size.y), text, color);
            };
            for h in &read.harmonics {
                mark(h.freq, h.n.to_string(), p().diff);
            }
            // where the tone is when it is above half the sample rate
            let turns = (read.freq / s.rate).round();
            let folded = (read.freq - turns * s.rate).abs();
            mark(folded, si(read.freq, "Hz"), p().cursor_b);
        }
        self.mouse(ui, &resp, &axis, &|x| {
            // the highest line near the mouse
            let near = bin(axis.at(x - 4.0))..=bin(axis.at(x + 4.0));
            let k =
                near.max_by(|a, b| s.height(*a).total_cmp(&s.height(*b)))?;
            Some((
                Pos2::new(axis.px(s.freq(k)), y(db(k))),
                format!(
                    "{}: {:.1} dB, {}",
                    si6(s.freq(k), "Hz"),
                    db(k),
                    si(s.height(k), unit)
                ),
            ))
        });
    }

    /// Hover shows a line's values, dragging zooms, a double click zooms
    /// out.
    fn mouse(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        axis: &Axis,
        line: &dyn Fn(f32) -> Option<(Pos2, String)>,
    ) {
        let r = axis.r;
        let painter = ui.painter_at(r);
        if resp.double_clicked() {
            self.zoom = None;
            self.drag = None;
        }
        let pos = resp.interact_pointer_pos().or(resp.hover_pos());
        let Some(pos) = pos else {
            self.drag = None;
            return;
        };
        if resp.drag_started()
            && let Some(o) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = Some(axis.at(o.x));
        }
        if let Some(from) = self.drag {
            let (a, b) = (axis.px(from), pos.x.clamp(r.left(), r.right()));
            let band = Rect::from_x_y_ranges(a.min(b)..=a.max(b), r.y_range());
            painter.rect_filled(band, 0.0, p().cursor_b.gamma_multiply(0.2));
            if resp.drag_stopped() {
                self.drag = None;
                let to = axis.at(b);
                if band.width() > 4.0 {
                    self.zoom = Some((from.min(to), from.max(to)));
                }
            }
            return;
        }
        if !r.contains(pos) {
            return;
        }
        if let Some((at, text)) = line(pos.x) {
            painter.circle_stroke(at, 4.0, Stroke::new(1.5_f32, p().text));
            resp.clone().on_hover_text_at_pointer(text);
        }
    }
}

/// Where to save; the first of `files` is the default ending.
pub fn ask(
    start: &std::path::Path,
    name: &str,
    files: &[&str],
) -> Option<std::path::PathBuf> {
    let mut d = rfd::FileDialog::new()
        .set_title(format!("Save the {name}"))
        .add_filter(name, files)
        .set_file_name(format!("{name}.{}", files.first().unwrap_or(&"svg")));
    if let Some(dir) = crate::help::folder(start) {
        d = d.set_directory(dir);
    }
    d.save_file()
}

/// A panel's title and its Pop out button.
pub fn heading(ui: &mut egui::Ui, title: &str, popped: &mut bool) {
    ui.horizontal(|ui| {
        ui.strong(title);
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, |ui| {
            crate::window::pop_button(ui, popped);
        });
    });
    ui.separator();
}

/// What was pressed in the row of `run_bar`.
pub enum Press {
    Run,
    Reset,
}

/// The Run and Reset buttons of a panel: nothing is calculated without Run,
/// so that a long recording takes time and memory only when it is asked for.
/// `stale`: whether the result is of other settings; none: no result.
pub fn run_bar(
    ui: &mut egui::Ui,
    stale: Option<bool>,
    error: &Option<String>,
) -> Option<Press> {
    let mut press = None;
    ui.horizontal(|ui| {
        if ui
            .button("Run")
            .on_hover_text("Calculate with these settings")
            .clicked()
        {
            press = Some(Press::Run);
        }
        let any = stale.is_some() || error.is_some();
        if ui
            .add_enabled(any, egui::Button::new("Reset"))
            .on_hover_text("Clear the result and free its memory")
            .clicked()
        {
            press = Some(Press::Reset);
        }
        let (text, color) = match (error, stale) {
            (Some(e), _) => (e.as_str(), p().diff),
            (None, None) => ("press Run to calculate", p().dim),
            (None, Some(true)) => {
                ("settings changed: press Run again", p().diff)
            }
            (None, Some(false)) => return,
        };
        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
    });
    press
}

/// Choose one of the shown signals.
pub fn signals(ui: &mut egui::Ui, id: &str, signal: &mut String, m: &Model) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(signal.as_str())
        .width(110.0)
        .show_ui(ui, |ui| {
            let mut seen = std::collections::HashSet::new();
            for l in m.lanes.iter().filter(|l| seen.insert(&l.name)) {
                ui.selectable_value(signal, l.name.clone(), &l.name);
            }
        });
}

fn readings(ui: &mut egui::Ui, s: &Spectrum, unit: &str) {
    let r = match &s.reading {
        Ok(r) => r,
        Err(e) => {
            ui.label(RichText::new(e).color(p().diff));
            return;
        }
    };
    let row = |ui: &mut egui::Ui, a: &str, b: String| {
        ui.label(RichText::new(a).color(p().head));
        ui.label(RichText::new(b).monospace());
    };
    ui.horizontal_top(|ui| {
        egui::Grid::new("spectrum values")
            .num_columns(2)
            .spacing([12.0, 3.0])
            .show(ui, |ui| {
                for (what, value) in r.rows(unit) {
                    row(ui, what, value);
                    ui.end_row();
                }
                row(ui, "DC", si6(s.dc, unit));
                ui.end_row();
            });
        ui.add_space(12.0);
        egui::Grid::new("spectrum harmonics")
            .num_columns(2)
            .spacing([12.0, 3.0])
            .show(ui, |ui| {
                for h in &r.harmonics {
                    let part = 20.0 * (h.amplitude / r.amplitude).log10();
                    row(ui, &h.n.to_string(), format!("{part:.1} dBc"));
                    ui.end_row();
                }
            });
    });
    ui.label(RichText::new(s.about()).small().color(p().dim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsvsim_wave::{Sig, Source, Val};

    /// 20 ms of 1 kHz with 10% second harmonic, sampled every 10 µs.
    fn model() -> Model {
        let us: Zs = 1_000_000_000_000_000;
        let changes = (0..=2000u32)
            .map(|i| {
                let x = std::f64::consts::TAU * f64::from(i) / 100.0;
                let y = x.sin() + 0.1 * (2.0 * x).sin();
                (Zs::from(i) * 10 * us, Val::Real(y))
            })
            .collect();
        let sig = Sig {
            name: "v(out)".into(),
            changes,
            linear: true,
        };
        let mut m = Model::new(Source::Samples {
            path: "a.raw".into(),
            sigs: vec![sig],
            about: None,
        });
        m.add(&["v(out)".into()], None);
        m
    }

    #[test]
    fn readings_follow_the_settings() {
        let mut m = model();
        let mut s = SpectrumPanel::default();
        assert!(s.text(&mut m).is_err());
        s.open("v(out)");
        let t = s.text(&mut m).unwrap();
        assert!(t.contains("Tone: 1 kHz"), "{t}");
        assert!(t.contains("THD: -20.00 dB (10.0"), "{t}");
        assert!(t.contains("harmonic 2 at 2 kHz: 100 mV (-20.0 dBc)"), "{t}");
        // a part of the run
        m.cursor_a = Some(m.end);
        m.cursor_b = Some(m.end / 2);
        s.range = Range::Cursors;
        let t = s.text(&mut m).unwrap();
        assert!(t.contains("from 10 ms to 20 ms"), "{t}");
        s.band = "20".into();
        assert!(s.text(&mut m).is_err());
        s.band = "20,20k".into();
        s.clock = "no".into();
        assert!(s.text(&mut m).is_err());
    }

    #[test]
    fn nothing_is_calculated_without_run() {
        let mut m = model();
        let mut s = SpectrumPanel::default();
        s.open("v(out)");
        let ctx = egui::Context::default();
        let draw = |s: &mut SpectrumPanel, m: &mut Model| {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| s.ui(ui, m));
            });
        };
        draw(&mut s, &mut m);
        assert!(s.made.is_none() && s.error.is_none());
        s.run(&mut m);
        assert!(s.made.is_some());
        // other settings: the result stays as it was until the next Run
        s.harmonics = 3;
        draw(&mut s, &mut m);
        assert_eq!(s.made.as_ref().unwrap().0.options.harmonics, 9);
        s.run(&mut m);
        assert_eq!(s.made.as_ref().unwrap().0.options.harmonics, 3);
        s.band = "x".into();
        s.run(&mut m);
        assert!(s.made.is_none() && s.error.is_some());
        s.reset();
        assert!(s.made.is_none() && s.error.is_none());
        assert_eq!(s.signal, "v(out)");
        // a signal that is not shown is only borrowed
        s.band.clear();
        m.sigs.clear();
        s.run(&mut m);
        assert!(s.made.is_some() && m.sigs.is_empty());
    }

    #[test]
    fn the_plot_is_drawn_and_zoomed() {
        let mut m = model();
        let mut s = SpectrumPanel::default();
        s.open("v(out)");
        s.run(&mut m);
        let ctx = egui::Context::default();
        let mut frame = |s: &mut SpectrumPanel, events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(500.0, 700.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| s.ui(ui, &mut m));
            });
        };
        for log in [false, true] {
            for relative in [false, true] {
                (s.log, s.relative) = (log, relative);
                frame(&mut s, vec![]);
            }
        }
        s.log = false;
        let press = |x: f32, pressed| egui::Event::PointerButton {
            pos: Pos2::new(x, 300.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let to = |x: f32| egui::Event::PointerMoved(Pos2::new(x, 300.0));
        frame(&mut s, vec![to(100.0)]);
        frame(&mut s, vec![press(100.0, true)]);
        frame(&mut s, vec![to(200.0)]);
        frame(&mut s, vec![to(250.0)]);
        frame(&mut s, vec![press(250.0, false)]);
        let (a, b) = s.zoom.unwrap();
        assert!(a > 500.0 && b > a && b < 12e3, "{a} {b}");
        s.open("v(out)");
        assert!(s.zoom.is_none());
        s.signal = "gone".into();
        frame(&mut s, vec![]);
    }
}
