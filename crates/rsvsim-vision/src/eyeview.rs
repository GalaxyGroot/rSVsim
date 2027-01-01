//! The Eye panel: the eye diagram of a data signal, and its jitter.

use eframe::egui::{
    self, Align2, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use rsvsim_wave::{
    Zs,
    eye::{self, Eye, Options},
    xy::{nice_ticks, si, si6},
};

use crate::{
    model::Model,
    spectrum::{Press, Range, run_bar},
    theme::p,
};

/// What an eye was made of.
#[derive(Clone, PartialEq)]
struct Key {
    signal: String,
    clock: String,
    options: Options,
    range: (Zs, Zs),
}

pub struct EyePanel {
    pub show: bool,
    pub popped: bool,
    pub signal: String,
    /// As typed; empty: the default.
    pub rate: String,
    pub clock: String,
    pub level: String,
    pub range: Range,
    /// The result of the last Run.
    made: Option<(Key, Eye)>,
    /// Why the last Run gave none.
    error: Option<String>,
    msg: Result<String, String>,
}

impl EyePanel {
    pub fn new(popped: bool) -> Self {
        EyePanel {
            show: false,
            popped,
            signal: String::new(),
            rate: String::new(),
            clock: String::new(),
            level: String::new(),
            range: Range::All,
            made: None,
            error: None,
            msg: Ok(String::new()),
        }
    }

    /// Choose a signal; Run calculates.
    pub fn open(&mut self, signal: &str) {
        self.reset();
        self.show = true;
        self.signal = signal.into();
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
            options: Options::parse(&self.rate, &self.level)?,
            range: self.range.times(m),
        })
    }

    /// Calculate, in place of the last result.
    pub fn run(&mut self, m: &mut Model) {
        self.reset();
        let made = self.key(m).and_then(|key| {
            let names = [key.signal.clone(), key.clock.clone()];
            let e = m.with_loaded(&names, |m| {
                let sig = m
                    .sigs
                    .get(&key.signal)
                    .ok_or_else(|| format!("no signal {}", key.signal))?;
                let clock = m.sigs.get(&key.clock);
                eye::of_signal(sig, clock, key.range, &key.options)
            })?;
            Ok((key, e))
        });
        match made {
            Ok(made) => self.made = Some(made),
            Err(e) => self.error = Some(e),
        }
    }

    /// Run, and the readings as text, for an MCP client.
    pub fn text(&mut self, m: &mut Model) -> Result<String, String> {
        self.run(m);
        let Some((key, e)) = &self.made else {
            return Err(self.error.clone().unwrap_or_default());
        };
        let rows = e.rows(m.unit(&key.signal));
        let rows = rows.iter().map(|(a, b)| format!("\n{a}: {b}"));
        Ok(format!("{}:{}", key.signal, rows.collect::<String>()))
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        crate::spectrum::heading(ui, "Eye diagram", &mut self.popped);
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
        // taken out while it is drawn
        let made = self.made.take();
        if let Some((key, e)) = &made {
            let unit = m.unit(&key.signal).to_string();
            let height = if self.popped {
                (ui.available_height() - 420.0).max(200.0)
            } else {
                240.0
            };
            egui::ScrollArea::vertical()
                .id_salt("eye")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    plot(ui, e, &unit, height);
                    histogram(ui, e);
                    self.save_button(ui, e, m, &key.signal, &unit);
                    readings(ui, e, &unit);
                });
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
        egui::Grid::new("eye settings")
            .num_columns(4)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label("Signal");
                crate::spectrum::signals(ui, "eye signal", &mut self.signal, m);
                ui.label("Bit rate");
                let clocked = !self.clock.trim().is_empty();
                ui.add_enabled_ui(!clocked, |ui| {
                    field(
                        ui,
                        &mut self.rate,
                        "from the edges",
                        "Bits per second (10G), or the time of one bit \
                         (100ps)",
                    );
                });
                ui.end_row();
                ui.label("Level");
                field(
                    ui,
                    &mut self.level,
                    "middle",
                    "The value that decides 0 or 1, e.g. 0.9",
                );
                ui.label("Clock");
                field(
                    ui,
                    &mut self.clock,
                    "none",
                    "Cut the bits at the rising edges of this signal",
                );
                ui.end_row();
            });
        self.range.ui(ui, m);
    }

    fn save_button(
        &mut self,
        ui: &mut egui::Ui,
        e: &Eye,
        m: &Model,
        signal: &str,
        unit: &str,
    ) {
        ui.horizontal(|ui| {
            if ui
                .small_button("Save…")
                .on_hover_text("A picture, or every edge as a table (.csv)")
                .clicked()
                && let Some(path) =
                    crate::spectrum::ask(m.source.path(), "eye", &eye::FILES)
            {
                self.msg = save(e, m, &path, signal, unit);
            }
            match &self.msg {
                Ok(t) if !t.is_empty() => {
                    ui.label(RichText::new(t).color(p().dim));
                }
                Err(e) => {
                    ui.label(RichText::new(e).color(p().diff));
                }
                _ => {}
            }
        });
    }
}

fn save(
    e: &Eye,
    m: &Model,
    path: &std::path::Path,
    signal: &str,
    unit: &str,
) -> Result<String, String> {
    if path == m.source.path() {
        return Err("that is the open file: choose another name".into());
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = e.encode(signal, unit, &ext)?;
    std::fs::write(path, bytes)
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(format!("saved {}", path.display()))
}
/// Room for a plot, and the part inside its axes.
fn frame(
    ui: &mut egui::Ui,
    height: f32,
) -> (Rect, egui::Response, egui::Painter) {
    let size = Vec2::new(ui.available_width(), height);
    let (all, resp) = ui.allocate_exact_size(size, Sense::hover());
    let r = Rect::from_min_max(
        all.min + Vec2::new(52.0, 6.0),
        all.max - Vec2::new(26.0, 18.0),
    );
    let painter = ui.painter_at(all);
    painter.rect_filled(r, 0.0, p().bg);
    (r, resp, painter)
}

fn plot(ui: &mut egui::Ui, e: &Eye, unit: &str, height: f32) {
    let (r, resp, painter) = frame(ui, height);
    let (lo, hi) = e.y_range();
    let px = |u: f64| r.left() + ((u + 0.5) / 2.0) as f32 * r.width();
    let py = |v: f64| r.top() + ((hi - v) / (hi - lo)) as f32 * r.height();
    let font = FontId::proportional(10.5);
    let grid = Stroke::new(1.0_f32, p().grid);
    for v in nice_ticks(lo, hi, 5) {
        painter.hline(r.x_range(), py(v), grid);
        painter.text(
            Pos2::new(r.left() - 4.0, py(v)),
            Align2::RIGHT_CENTER,
            si(v, unit),
            font.clone(),
            p().dim,
        );
    }
    for k in 0..=4 {
        let u = f64::from(k) / 2.0 - 0.5;
        painter.vline(px(u), r.y_range(), grid);
        painter.text(
            Pos2::new(px(u), r.bottom() + 3.0),
            Align2::CENTER_TOP,
            si(u * e.bit, "s"),
            font.clone(),
            p().dim,
        );
    }
    let inner = painter.with_clip_rect(r);
    // where many bits run the lines add up
    let line = Stroke::new(1.0_f32, p().curves[0].gamma_multiply(0.3));
    for t in &e.traces {
        let points = t.iter().map(|(u, v)| Pos2::new(px(*u), py(*v)));
        inner.add(Shape::line(points.collect(), line));
    }
    // the opening
    if let Ok(o) = e.opening()
        && o.height > 0.0
    {
        let late = e.edges.iter().map(|x| x.late / e.bit);
        let first = late.clone().fold(f64::NEG_INFINITY, f64::max);
        let last = 1.0 + late.fold(f64::INFINITY, f64::min);
        let mark = Stroke::new(1.5_f32, p().diff);
        inner.line_segment(
            [
                Pos2::new(px(first), py(e.level)),
                Pos2::new(px(last), py(e.level)),
            ],
            mark,
        );
        // the lowest one and the highest zero in the middle of a bit
        let middle = |t: &Vec<(f64, f64)>| {
            let k = t.partition_point(|p| p.0 <= 0.5).clamp(1, t.len() - 1);
            let ((a, y), (b, z)) = (t[k - 1], t[k]);
            if b > a {
                y + (z - y) * (0.5 - a) / (b - a)
            } else {
                y
            }
        };
        let (mut top, mut low) = (f64::INFINITY, f64::NEG_INFINITY);
        for v in e.traces.iter().filter(|t| t.len() > 1).map(middle) {
            if v >= e.level {
                top = top.min(v);
            } else {
                low = low.max(v);
            }
        }
        if top.is_finite() && low.is_finite() {
            inner.line_segment(
                [Pos2::new(px(0.5), py(top)), Pos2::new(px(0.5), py(low))],
                mark,
            );
        }
    }
    if let Some(pos) = resp.hover_pos().filter(|p| r.contains(*p)) {
        let u = f64::from((pos.x - r.left()) / r.width()) * 2.0 - 0.5;
        let v = hi - f64::from((pos.y - r.top()) / r.height()) * (hi - lo);
        resp.on_hover_text_at_pointer(format!(
            "{}, {}",
            si(u * e.bit, "s"),
            si(v, unit)
        ));
    }
}

fn histogram(ui: &mut egui::Ui, e: &Eye) {
    ui.label(
        RichText::new("Edges: how late they are")
            .small()
            .color(p().dim),
    );
    let (r, resp, painter) = frame(ui, 90.0);
    let bars = e.histogram();
    let most = bars.iter().map(|b| b.1).max().unwrap_or(1).max(1);
    let wide = r.width() / bars.len() as f32;
    for (k, (_, n)) in bars.iter().enumerate() {
        let x = r.left() + k as f32 * wide;
        let h = *n as f32 / most as f32 * (r.height() - 4.0);
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(x, r.bottom() - h),
                Pos2::new(x + (wide - 1.0).max(1.0), r.bottom()),
            ),
            0.0,
            p().curves[0],
        );
    }
    let half = bars[bars.len() - 1].0 + (bars[1].0 - bars[0].0) / 2.0;
    for u in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        painter.text(
            Pos2::new(r.center().x + u * r.width() / 2.0, r.bottom() + 3.0),
            Align2::CENTER_TOP,
            si(f64::from(u) * half, "s"),
            FontId::proportional(10.5),
            p().dim,
        );
    }
    if let Some(pos) = resp.hover_pos().filter(|p| r.contains(*p)) {
        let k = ((pos.x - r.left()) / wide) as usize;
        if let Some((late, n)) = bars.get(k) {
            resp.on_hover_text_at_pointer(format!(
                "{n} edges around {}",
                si6(*late, "s")
            ));
        }
    }
}

fn readings(ui: &mut egui::Ui, e: &Eye, unit: &str) {
    egui::Grid::new("eye values")
        .num_columns(2)
        .spacing([12.0, 3.0])
        .show(ui, |ui| {
            for (what, value) in e.rows(unit) {
                ui.label(RichText::new(what).color(p().head));
                ui.label(RichText::new(value).monospace());
                ui.end_row();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsvsim_wave::{Sig, Source, Val};

    /// Bits of 1 ns between 0 and 1 V.
    fn model() -> Model {
        let ps: Zs = 1_000_000_000;
        let mut changes = vec![(0, Val::Real(0.0))];
        let (mut was, mut r) = (false, 0x1234_5678u32);
        for i in 1..400u32 {
            r = r.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let b = r >> 31 == 1;
            let t = Zs::from(i) * 1000 * ps;
            if b != was {
                changes
                    .push((t - 50 * ps, Val::Real(f64::from(u8::from(was)))));
                changes.push((t + 50 * ps, Val::Real(f64::from(u8::from(b)))));
                was = b;
            }
        }
        let last = f64::from(u8::from(was));
        changes.push((400_000 * ps, Val::Real(last)));
        let mut m = Model::new(Source::Samples {
            path: "a.raw".into(),
            sigs: vec![Sig {
                name: "v(d)".into(),
                changes: changes.into(),
                linear: true,
            }],
            about: None,
        });
        m.add(&["v(d)".into()], None);
        m
    }

    #[test]
    fn the_panel_draws_and_reads() {
        let mut m = model();
        let mut e = EyePanel::new(false);
        assert!(e.text(&mut m).is_err());
        e.open("v(d)");
        let t = e.text(&mut m).unwrap();
        assert!(t.contains("Bit: 1 ns (1 Gb/s)"), "{t}");
        assert!(t.contains("Eye height: 1 V"), "{t}");
        let ctx = egui::Context::default();
        let mut frame = |e: &mut EyePanel, events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(500.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| e.ui(ui, &mut m));
            });
        };
        for y in [250.0, 420.0] {
            let to = egui::Event::PointerMoved(Pos2::new(250.0, y));
            frame(&mut e, vec![to]);
            frame(&mut e, vec![]);
        }
        e.popped = true;
        frame(&mut e, vec![]);
        for (rate, clock) in [("x", ""), ("", "gone"), ("1ns", "v(d)")] {
            // the last result stays until Run is pressed
            (e.rate, e.clock) = (rate.into(), clock.into());
            frame(&mut e, vec![]);
            assert!(e.made.is_some());
        }
        (e.rate, e.clock) = ("x".into(), String::new());
        assert!(e.text(&mut m).is_err() && e.made.is_none());
        e.reset();
        assert!(e.error.is_none());
    }
}
