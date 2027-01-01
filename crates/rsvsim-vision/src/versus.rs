//! The X-Y panel: signals drawn over another signal instead of time.

use eframe::egui::{
    self, Align2, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use rsvsim_wave::{
    Sig, Zs, convert,
    xy::{self, si, si6},
};

use crate::{model::Model, spectrum::Range, theme::p};

const FILES: [&str; 6] = ["svg", "pdf", "png", "eps", "ps", "csv"];

/// What the curves were made of.
#[derive(Clone, PartialEq)]
struct Key {
    x: String,
    y: Vec<String>,
    range: (Zs, Zs),
    /// Samples and end of the signals: a run can go on.
    data: (usize, Zs),
}

/// Time, x and y of each point of a curve.
type Points = Vec<(Zs, f64, f64)>;

pub struct VersusPanel {
    pub show: bool,
    pub popped: bool,
    pub x: String,
    pub y: Vec<String>,
    pub range: Range,
    made: Option<(Key, Result<Vec<Points>, String>)>,
    msg: Result<String, String>,
}

impl VersusPanel {
    pub fn new(popped: bool) -> Self {
        VersusPanel {
            show: false,
            popped,
            x: String::new(),
            y: Vec::new(),
            range: Range::All,
            made: None,
            msg: Ok(String::new()),
        }
    }

    /// Draw `y` over `x`; without `y` the user picks it.
    pub fn open(&mut self, x: &str, y: &[String]) {
        self.show = true;
        self.msg = Ok(String::new());
        self.x = x.into();
        self.y = y.to_vec();
    }

    /// Free the memory of the curves; the choice stays.
    pub fn release(&mut self) {
        self.made = None;
    }

    /// Calculate again if something it depends on has changed.
    fn make(&mut self, m: &mut Model) -> Result<&[Points], String> {
        if self.x.is_empty() || self.y.is_empty() {
            return Err("choose a signal for X and at least one for Y".into());
        }
        let mut names = self.y.clone();
        names.push(self.x.clone());
        m.hold(&names);
        m.load_missing(&names);
        let sigs = self.sigs(m)?;
        let key = Key {
            x: self.x.clone(),
            y: self.y.clone(),
            range: self.range.times(m),
            data: (sigs.iter().map(|s| s.changes.len()).sum(), m.end),
        };
        if self.made.as_ref().is_none_or(|(k, _)| *k != key) {
            let curves = sigs[1..]
                .iter()
                .map(|y| convert::versus(sigs[0], y, key.range))
                .collect();
            self.made = Some((key, curves));
        }
        match &self.made {
            Some((_, Ok(c))) => Ok(c),
            Some((_, Err(e))) => Err(e.clone()),
            None => Err(String::new()),
        }
    }

    /// The loaded signals: x, then each y.
    fn sigs<'a>(&self, m: &'a Model) -> Result<Vec<&'a Sig>, String> {
        [&self.x]
            .into_iter()
            .chain(&self.y)
            .map(|n| m.sigs.get(n).ok_or_else(|| format!("no signal {n}")))
            .collect()
    }

    /// The ranges as text, for an MCP client.
    pub fn text(&mut self, m: &mut Model) -> Result<String, String> {
        let curves = self.make(m)?.to_vec();
        let mut out = String::new();
        for (i, c) in curves.iter().enumerate() {
            let known = || c.iter().filter(|p| ok(p));
            if i == 0 {
                let (lo, hi) = limits(known().map(|p| p.1));
                let u = m.unit(&self.x);
                out =
                    format!("x = {}: {} to {}", self.x, si6(lo, u), si6(hi, u));
            }
            let (lo, hi) = limits(known().map(|p| p.2));
            let u = m.unit(&self.y[i]);
            out.push_str(&format!(
                "\n{}: {} to {}, {} points",
                self.y[i],
                si6(lo, u),
                si6(hi, u),
                known().count()
            ));
        }
        Ok(out)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        crate::spectrum::heading(ui, "X-Y plot", &mut self.popped);
        ui.horizontal(|ui| {
            ui.label("X");
            crate::spectrum::signals(ui, "x signal", &mut self.x, m);
            ui.label("Y");
            let text = match self.y.as_slice() {
                [] => "choose".to_string(),
                [one] => one.clone(),
                more => format!("{} signals", more.len()),
            };
            ui.menu_button(format!("{text} ⏷"), |ui| {
                let mut seen = std::collections::HashSet::new();
                for l in m.lanes.iter().filter(|l| seen.insert(&l.name)) {
                    let mut on = self.y.contains(&l.name);
                    if ui.checkbox(&mut on, &l.name).changed() {
                        if on {
                            self.y.push(l.name.clone());
                        } else {
                            self.y.retain(|y| *y != l.name);
                        }
                    }
                }
            });
            if ui
                .add_enabled(self.y.len() == 1, egui::Button::new("Swap"))
                .on_hover_text("Exchange X and Y")
                .clicked()
            {
                std::mem::swap(&mut self.x, &mut self.y[0]);
            }
        });
        self.range.ui(ui, m);
        ui.separator();
        if let Err(e) = self.make(m) {
            ui.label(RichText::new(e).color(p().dim));
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .small_button("Save…")
                .on_hover_text("A picture, or the points as a table (.csv)")
                .clicked()
                && let Some(path) =
                    crate::spectrum::ask(m.source.path(), "xy", &FILES)
            {
                self.msg = self.save(m, &path);
            }
            match &self.msg {
                Ok(t) => ui.label(RichText::new(t).color(p().dim)),
                Err(e) => ui.label(RichText::new(e).color(p().diff)),
            };
        });
        if let Some((_, Ok(curves))) = &self.made {
            self.plot(ui, curves, m);
        }
    }

    fn save(
        &self,
        m: &Model,
        path: &std::path::Path,
    ) -> Result<String, String> {
        if path == m.source.path() {
            return Err("that is the open file: choose another name".into());
        }
        let bytes = self.encode(m, path)?;
        std::fs::write(path, bytes)
            .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        Ok(format!("saved {}", path.display()))
    }

    fn encode(
        &self,
        m: &Model,
        path: &std::path::Path,
    ) -> Result<Vec<u8>, String> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !FILES.contains(&ext.as_str()) {
            return Err(format!("use the ending .{}", FILES.join(", .")));
        }
        if ext == "csv" {
            let Some((_, Ok(curves))) = &self.made else {
                return Err("there is nothing to save".into());
            };
            let quoted = |n: &str| format!("\"{}\"", n.replace('"', "\"\""));
            let mut s = String::new();
            for (y, c) in self.y.iter().zip(curves) {
                s.push_str(&format!(
                    "time (s),{},{}\n",
                    quoted(&self.x),
                    quoted(y)
                ));
                for (t, a, b) in c.iter().filter(|p| ok(p)) {
                    let t = rsvsim_wave::measure::seconds(*t);
                    s.push_str(&format!("{t:e},{a:e},{b:e}\n"));
                }
            }
            return Ok(s.into_bytes());
        }
        let sigs = self.sigs(m)?;
        let ys: Vec<Sig> = sigs[1..].iter().map(|s| (*s).clone()).collect();
        let plot = convert::versus_plot(
            String::new(),
            sigs[0],
            &ys,
            self.range.times(m),
        )?;
        let series = plot
            .names()
            .iter()
            .map(|n| plot.series(n))
            .collect::<Result<Vec<_>, _>>()?;
        let svg = xy::svg(
            &plot,
            &series,
            &xy::XyOptions {
                width: 700,
                title: None,
                x_range: None,
                log_x: None,
                cursors: Vec::new(),
            },
        );
        let sheet = rsvsim_wave::vector::Sheet::Plot;
        rsvsim_wave::vector::encode(&svg, &ext, sheet)
    }

    fn plot(&self, ui: &mut egui::Ui, curves: &[Points], m: &Model) {
        for y in &self.y {
            let k = self.y.iter().position(|n| n == y).unwrap_or(0);
            ui.label(
                RichText::new(format!("— {y}"))
                    .monospace()
                    .color(p().curves[k % 8]),
            );
        }
        let size = Vec2::new(
            ui.available_width(),
            (ui.available_height() - 24.0).clamp(160.0, 900.0),
        );
        let (all, resp) = ui.allocate_exact_size(size, Sense::hover());
        let r = Rect::from_min_max(
            all.min + Vec2::new(56.0, 6.0),
            all.max - Vec2::new(20.0, 20.0),
        );
        let painter = ui.painter_at(all);
        painter.rect_filled(r, 0.0, p().bg);
        let known = || curves.iter().flatten().filter(|p| ok(p));
        let (xu, yu) = (m.unit(&self.x), m.unit(&self.y[0]));
        let nx = (r.width() / 90.0).clamp(2.0, 10.0) as usize;
        let ny = (r.height() / 45.0).clamp(2.0, 10.0) as usize;
        let (a, b) = limits(known().map(|p| p.1));
        let (xlo, xhi, xt) = crate::model::y_axis(a, b, nx);
        let (a, b) = limits(known().map(|p| p.2));
        let (ylo, yhi, yt) = crate::model::y_axis(a, b, ny);
        let at = |x: f64, y: f64| {
            Pos2::new(
                r.left() + ((x - xlo) / (xhi - xlo)) as f32 * r.width(),
                r.bottom() - ((y - ylo) / (yhi - ylo)) as f32 * r.height(),
            )
        };
        let font = FontId::proportional(10.5);
        let grid = Stroke::new(1.0_f32, p().grid);
        for v in xt {
            let x = at(v, ylo).x;
            painter.vline(x, r.y_range(), grid);
            painter.text(
                Pos2::new(x, r.bottom() + 3.0),
                Align2::CENTER_TOP,
                si(v, xu),
                font.clone(),
                p().dim,
            );
        }
        for v in yt {
            let y = at(xlo, v).y;
            painter.hline(r.x_range(), y, grid);
            painter.text(
                Pos2::new(r.left() - 4.0, y),
                Align2::RIGHT_CENTER,
                si(v, yu),
                font.clone(),
                p().dim,
            );
        }
        let inner = painter.with_clip_rect(r);
        for (k, c) in curves.iter().enumerate() {
            let stroke = Stroke::new(1.5_f32, p().curves[k % 8]);
            // unknown values break the line
            for part in c.split(|p| !ok(p)) {
                let mut points: Vec<Pos2> = Vec::new();
                for (_, x, y) in part {
                    let q = at(*x, *y);
                    // many samples on one pixel
                    if points.last().is_none_or(|l| l.distance(q) > 0.3) {
                        points.push(q);
                    }
                }
                inner.add(Shape::line(points, stroke));
            }
        }
        // where the curves are at the cursors
        for (t, color, name) in [
            (m.cursor_a, p().cursor_a, "A"),
            (m.cursor_b, p().cursor_b, "B"),
        ] {
            let Some(t) = t else { continue };
            for c in curves {
                let Some(q) = point_at(c, t) else { continue };
                let q = at(q.0, q.1);
                inner.circle_filled(q, 4.0, color);
                inner.text(
                    q + Vec2::new(6.0, -6.0),
                    Align2::LEFT_BOTTOM,
                    name,
                    font.clone(),
                    color,
                );
            }
        }
        // the nearest point under the mouse
        if let Some(pos) = resp.hover_pos().filter(|p| r.contains(*p)) {
            let near = curves
                .iter()
                .enumerate()
                .flat_map(|(k, c)| c.iter().map(move |p| (k, p)))
                .filter(|(_, p)| ok(p))
                .map(|(k, p)| (k, p, at(p.1, p.2).distance(pos)))
                .min_by(|a, b| a.2.total_cmp(&b.2));
            if let Some((k, (t, x, y), d)) = near
                && d < 30.0
            {
                inner.circle_stroke(
                    at(*x, *y),
                    4.0,
                    Stroke::new(1.5_f32, p().curves[k % 8]),
                );
                resp.on_hover_text_at_pointer(format!(
                    "{} = {}\n{} = {}\nat {}",
                    self.x,
                    si6(*x, xu),
                    self.y[k],
                    si6(*y, m.unit(&self.y[k])),
                    si6(rsvsim_wave::measure::seconds(*t), "s")
                ));
            }
        }
    }
}

fn ok(p: &(Zs, f64, f64)) -> bool {
    p.1.is_finite() && p.2.is_finite()
}

fn limits(v: impl Iterator<Item = f64>) -> (f64, f64) {
    let (lo, hi) = v.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), y| {
        (a.min(y), b.max(y))
    });
    if lo.is_finite() { (lo, hi) } else { (0.0, 1.0) }
}

/// The curve at a time, between its samples.
fn point_at(c: &Points, t: Zs) -> Option<(f64, f64)> {
    let k = c.partition_point(|p| p.0 <= t);
    let a = c.get(k.checked_sub(1)?).filter(|p| ok(p))?;
    if a.0 == t {
        return Some((a.1, a.2));
    }
    let b = c.get(k).filter(|p| ok(p))?;
    let part = (t - a.0) as f64 / (b.0 - a.0) as f64;
    Some((a.1 + (b.1 - a.1) * part, a.2 + (b.2 - a.2) * part))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsvsim_wave::{Source, Val};

    fn model() -> Model {
        let wave = |name: &str, f: fn(f64) -> f64| Sig {
            name: name.into(),
            changes: (0..=200u32)
                .map(|i| {
                    let a = f64::from(i) * std::f64::consts::TAU / 200.0;
                    (Zs::from(i) * 1_000_000, Val::Real(f(a)))
                })
                .collect(),
            linear: true,
        };
        let mut m = Model::new(Source::Samples {
            path: "a.raw".into(),
            sigs: vec![wave("v(s)", f64::sin), wave("v(c)", |a| 2.0 * a.cos())],
            about: None,
        });
        m.add(&["v(s)".into(), "v(c)".into()], None);
        m
    }

    #[test]
    fn a_sine_over_a_cosine_is_an_ellipse() {
        let mut m = model();
        let mut v = VersusPanel::new(false);
        assert!(v.text(&mut m).is_err());
        v.open("v(s)", &["v(c)".into()]);
        let t = v.text(&mut m).unwrap();
        assert!(t.contains("x = v(s): -1 V to 1 V"), "{t}");
        assert!(t.contains("v(c): -2 V to 2 V"), "{t}");
        for (_, x, y) in &v.make(&mut m).unwrap()[0] {
            assert!((x * x + y * y / 4.0 - 1.0).abs() < 1e-9);
        }
        for f in FILES {
            let b = v.encode(&m, std::path::Path::new(&format!("a.{f}")));
            assert!(b.unwrap().len() > 500, "{f}");
        }
        m.cursor_a = Some(50_500_000);
        let ctx = egui::Context::default();
        for i in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(500.0, 600.0),
                )),
                events: vec![egui::Event::PointerMoved(Pos2::new(
                    270.0,
                    110.0 + 10.0 * i as f32,
                ))],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| v.ui(ui, &mut m));
            });
        }
    }
}
