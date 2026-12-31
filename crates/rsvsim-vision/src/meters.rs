//! Measuring on the waves: the Measure tool, kept measurements, horizontal
//! cursors, and the table of values under the waves.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Pos2, Rect, Shape, Stroke, StrokeKind,
    Vec2,
};
use rsvsim_wave::{
    Zs,
    meter::{Kind, Meter, Reading, number},
};

use crate::{
    app::{Drawn, Scale},
    model::{LevelLine, Model, Range},
    theme::p,
};

/// How near (pixels) the mouse takes a horizontal cursor.
const NEAR: f32 = 4.0;

/// The time axis of a window on the screen.
#[derive(Clone, Copy)]
pub struct Axis {
    pub x0: f32,
    pub width: f32,
}

/// Something drawn over the waves that has a menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Meter(usize),
    Level(usize),
}

/// The Measure tool.
pub struct Tool {
    /// What the mouse measures; none: the mouse sets cursors.
    pub kind: Option<Kind>,
    /// The last one, for the M key.
    last: Kind,
    /// The first of two points: signal and time.
    first: Option<(String, Zs)>,
    /// The horizontal cursor being dragged.
    pub drag: Option<usize>,
}

impl Default for Tool {
    fn default() -> Self {
        Tool {
            kind: None,
            last: Kind::Edge,
            first: None,
            drag: None,
        }
    }
}

fn label(kind: Kind) -> &'static str {
    Kind::ALL
        .iter()
        .find(|k| k.0 == kind)
        .map_or("", |(_, label, _)| label)
}

impl Tool {
    pub fn set(&mut self, kind: Option<Kind>) {
        self.kind = kind;
        self.first = None;
        if let Some(k) = kind {
            self.last = k;
        }
    }

    /// The M key.
    pub fn toggle(&mut self) {
        let next = match self.kind {
            Some(_) => None,
            None => Some(self.last),
        };
        self.set(next);
    }

    /// The Esc key: the first point, then the tool.
    pub fn escape(&mut self) {
        if self.first.take().is_none() {
            self.kind = None;
        }
    }

    /// The toolbar's menu.
    pub fn menu(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        let title = match self.kind {
            Some(k) => egui::RichText::new(format!("{} ⏷", label(k))).strong(),
            None => egui::RichText::new("Measure ⏷"),
        };
        let r = ui.menu_button(title, |ui| {
            for (kind, label, hint) in Kind::ALL {
                if ui
                    .radio(self.kind == Some(kind), label)
                    .on_hover_text(hint)
                    .clicked()
                {
                    self.set(Some(kind));
                    ui.close();
                }
            }
            if ui
                .radio(self.kind.is_none(), "Off")
                .on_hover_text("The mouse sets cursors (Esc)")
                .clicked()
            {
                self.set(None);
                ui.close();
            }
            ui.separator();
            if ui
                .checkbox(&mut m.values, "Table of values")
                .on_hover_text(
                    "Under the waves: each signal at A and B, slope, \
                     minimum, maximum, average, RMS",
                )
                .clicked()
            {
                ui.close();
            }
            let any = !m.meters.is_empty() || !m.levels.is_empty();
            if ui
                .add_enabled(any, egui::Button::new("Remove all"))
                .on_hover_text("All measurements and horizontal cursors")
                .clicked()
            {
                m.meters.clear();
                m.levels.clear();
                ui.close();
            }
        });
        r.response.on_hover_text(
            "Measure with the mouse on the waves: rise time, pulse width, \
             frequency, two points (M). Click keeps a measurement",
        );
    }

    /// What the mouse at time `t` of lane `i` measures.
    fn meter(&self, m: &Model, i: usize, t: Zs, tol: Zs) -> Option<Meter> {
        let kind = self.kind?;
        let signal = m.lanes.get(i)?.name.clone();
        if kind != Kind::Points {
            return Some(Meter {
                kind,
                signal,
                at: t as f64,
                to: None,
                other: None,
            });
        }
        let (first, at) = self.first.clone()?;
        let to = point(m, &signal, t, tol);
        Some(Meter {
            kind,
            at: at as f64,
            to: Some(to as f64),
            other: (signal != first).then_some(signal),
            signal: first,
        })
    }

    /// A click on lane `i`; what is wrong, if nothing can be measured there.
    pub fn click(
        &mut self,
        m: &mut Model,
        i: usize,
        t: Zs,
        tol: Zs,
    ) -> Result<(), String> {
        if self.kind == Some(Kind::Points) && self.first.is_none() {
            let Some(name) = m.lanes.get(i).map(|l| l.name.clone()) else {
                return Ok(());
            };
            let t = point(m, &name, t, tol);
            self.first = Some((name, t));
            return Ok(());
        }
        if let Some(meter) = self.meter(m, i, t, tol) {
            m.reading(&meter)?;
            self.first = None;
            if !m.meters.contains(&meter) {
                m.meters.push(meter);
            }
        }
        Ok(())
    }

    /// Draw what the mouse would measure; why not, if it can't.
    #[allow(clippy::too_many_arguments)]
    pub fn preview(
        &self,
        painter: &egui::Painter,
        m: &Model,
        rows: &[Drawn],
        axis: Axis,
        i: usize,
        t: Zs,
        tol: Zs,
    ) -> Result<(), String> {
        let dot = |name: &str, t: Zs| {
            let v = m
                .sigs
                .get(name)
                .and_then(|s| rsvsim_wave::plot::value_at(s, t))
                .unwrap_or(0.0);
            if let Some((pos, _)) = place(m, rows, axis, name, t, v) {
                painter.circle_stroke(pos, 4.0, Stroke::new(1.5_f32, p().text));
            }
        };
        match self.meter(m, i, t, tol) {
            Some(meter) => {
                let r = m.reading(&meter)?;
                draw(painter, m, rows, axis, &meter, &r, true, &mut Vec::new());
            }
            None => {
                if let Some(l) = m.lanes.get(i) {
                    dot(&l.name, point(m, &l.name, t, tol));
                }
            }
        }
        if let Some((name, t)) = &self.first {
            dot(name, *t);
        }
        Ok(())
    }
}

/// A point on a signal: the middle of an edge when one is near.
fn point(m: &Model, name: &str, t: Zs, tol: Zs) -> Zs {
    m.shape(name)
        .as_ref()
        .as_ref()
        .ok()
        .and_then(|s| s.snap(t, tol))
        .unwrap_or(t)
}

/// Where a point of a signal is on the screen, and its row. A row of a
/// digital lane has no scale: its middle.
fn place(
    m: &Model,
    rows: &[Drawn],
    axis: Axis,
    name: &str,
    t: Zs,
    v: f64,
) -> Option<(Pos2, Rect)> {
    let x = m.view.t_to_x(t as f64, axis.x0, axis.width);
    rows.iter().filter(|r| !r.b).find_map(|r| {
        let k = r.lanes.iter().position(|i| m.lanes[*i].name == name)?;
        let y = r.scales.get(k).map_or(r.rect.center().y, |s| s.y(v));
        Some((Pos2::new(x, y), r.rect))
    })
}

/// An arrow from `a` to `b` with heads at both ends, or pointing at them
/// from outside when they are near each other.
fn arrow(painter: &egui::Painter, a: f32, b: f32, y: f32, c: Color32) {
    let stroke = Stroke::new(1.2_f32, c);
    let (l, r) = (a.min(b), a.max(b));
    let head = |x: f32, dir: f32| {
        painter.add(Shape::convex_polygon(
            vec![
                Pos2::new(x, y),
                Pos2::new(x - 7.0 * dir, y - 3.5),
                Pos2::new(x - 7.0 * dir, y + 3.5),
            ],
            c,
            Stroke::NONE,
        ));
    };
    if r - l >= 18.0 {
        painter.hline(l..=r, y, stroke);
        head(l, -1.0);
        head(r, 1.0);
    } else {
        painter.hline(l - 16.0..=l, y, stroke);
        painter.hline(r..=r + 16.0, y, stroke);
        head(l, 1.0);
        head(r, -1.0);
    }
}

/// Draw one measurement; its label's place, if it is in sight. `taken`: the
/// labels so far, which this one avoids.
#[allow(clippy::too_many_arguments)]
fn draw(
    painter: &egui::Painter,
    m: &Model,
    rows: &[Drawn],
    axis: Axis,
    meter: &Meter,
    r: &Reading,
    preview: bool,
    taken: &mut Vec<Rect>,
) -> Option<Rect> {
    let second = meter.other.as_ref().unwrap_or(&meter.signal);
    let (a, row) = place(m, rows, axis, &meter.signal, r.from.0, r.from.1)?;
    let (b, row_b) = place(m, rows, axis, second, r.to.0, r.to.1)?;
    let area = Rect::from_x_y_ranges(
        axis.x0..=axis.x0 + axis.width,
        row.union(row_b).y_range(),
    );
    if a.x.max(b.x) < area.left() || a.x.min(b.x) > area.right() {
        return None;
    }
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(area));
    let c = if preview { p().now } else { p().text };
    let thin = Stroke::new(1.0_f32, c.gamma_multiply(0.6));
    let y = (a.y + b.y) / 2.0;
    for at in [a, b] {
        painter.vline(at.x, at.y.min(y) - 6.0..=at.y.max(y) + 6.0, thin);
        painter.circle_filled(at, 2.5, c);
    }
    arrow(&painter, a.x, b.x, y, c);
    let text = if r.detail.is_empty() {
        r.text.clone()
    } else {
        format!("{}  {}", r.text, r.detail)
    };
    let galley = painter.layout_no_wrap(text, FontId::monospace(11.0), c);
    let size = galley.size() + Vec2::new(8.0, 4.0);
    // above the arrow when it has room, else beside it
    let (left, right) = (a.x.min(b.x), a.x.max(b.x));
    let corner = if right - left > size.x && area.height() > 50.0 {
        Pos2::new((left + right - size.x) / 2.0, y - size.y - 6.0)
    } else {
        Pos2::new(right + 20.0, y - size.y / 2.0)
    };
    let free = |min: Pos2| {
        let x = min
            .x
            .min(area.right() - size.x - 2.0)
            .max(area.left() + 2.0);
        let y = min.y.min(area.bottom() - size.y).max(area.top());
        Rect::from_min_size(Pos2::new(x, y), size)
    };
    let mut at = free(corner);
    for _ in 0..8 {
        let Some(other) = taken.iter().find(|o| o.intersects(at)) else {
            break;
        };
        at = free(Pos2::new(at.left(), other.bottom() + 2.0));
    }
    taken.push(at);
    painter.rect_filled(at, CornerRadius::same(3), p().bg);
    painter.rect_stroke(at, CornerRadius::same(3), thin, StrokeKind::Inside);
    painter.galley(at.min + Vec2::new(4.0, 2.0), galley, c);
    Some(at)
}

/// The scale and row of a signal's panel.
fn panel<'a>(
    m: &Model,
    rows: &'a [Drawn],
    name: &str,
) -> Option<(&'a Scale, Rect)> {
    rows.iter().filter(|r| !r.b).find_map(|r| {
        let k = r.lanes.iter().position(|i| m.lanes[*i].name == name)?;
        Some((r.scales.get(k)?, r.rect))
    })
}

/// Draw the kept measurements and horizontal cursors over `rows`; the
/// labels, for clicks.
pub fn overlay(
    painter: &egui::Painter,
    m: &Model,
    rows: &[Drawn],
    axis: Axis,
) -> Vec<(Hit, Rect)> {
    let mut hits = Vec::new();
    let mut taken = Vec::new();
    // the last line of each panel, for the distance to the next one
    let mut before: Vec<(Rect, f64, &str)> = Vec::new();
    for (k, l) in m.levels.iter().enumerate() {
        let Some((scale, row)) = panel(m, rows, &l.signal) else {
            continue;
        };
        let unit = m.unit(&l.signal);
        let last = before
            .iter()
            .rev()
            .find(|b| b.0 == row && b.2 == unit)
            .map(|b| b.1);
        before.push((row, l.value, unit));
        let y = scale.y(l.value);
        if !row.y_range().contains(y) {
            continue;
        }
        let c = p().cursor_b;
        let painter =
            painter.with_clip_rect(painter.clip_rect().intersect(row));
        let (x0, x1) = (axis.x0, axis.x0 + axis.width);
        painter.extend(Shape::dashed_line(
            &[Pos2::new(x0, y), Pos2::new(x1, y)],
            Stroke::new(1.2_f32, c),
            6.0,
            4.0,
        ));
        let mut text = number(l.value, unit);
        if let Some(v) = last {
            text += &format!("  Δ {}", number(l.value - v, unit));
        }
        let galley = painter.layout_no_wrap(text, FontId::monospace(11.0), c);
        let size = galley.size() + Vec2::new(6.0, 2.0);
        // above the line, or below it at the top
        let top = if y - size.y - 1.0 < row.top() {
            y + 1.0
        } else {
            y - size.y - 1.0
        };
        let at = Rect::from_min_size(Pos2::new(x1 - size.x - 4.0, top), size);
        painter.rect_filled(at, CornerRadius::same(2), p().bg);
        painter.galley(at.min + Vec2::new(3.0, 1.0), galley, c);
        taken.push(at);
        hits.push((Hit::Level(k), at));
        hits.push((
            Hit::Level(k),
            Rect::from_x_y_ranges(x0..=x1, y - NEAR..=y + NEAR),
        ));
    }
    for (k, meter) in m.meters.iter().enumerate() {
        if let Ok(r) = m.reading(meter)
            && let Some(at) =
                draw(painter, m, rows, axis, meter, &r, false, &mut taken)
        {
            hits.push((Hit::Meter(k), at));
        }
    }
    hits
}

/// The topmost thing at `pos`.
pub fn hit(hits: &[(Hit, Rect)], pos: Pos2) -> Option<Hit> {
    hits.iter().rev().find(|h| h.1.contains(pos)).map(|h| h.0)
}

/// Drag horizontal cursor `k` to height `y`.
pub fn drag_level(m: &mut Model, rows: &[Drawn], k: usize, y: f32) {
    let Some(name) = m.levels.get(k).map(|l| l.signal.clone()) else {
        return;
    };
    let Some(v) = panel(m, rows, &name).map(|(s, _)| s.value(y)) else {
        return;
    };
    if v.is_finite()
        && let Some(l) = m.levels.get_mut(k)
    {
        l.value = v;
    }
}

/// The part of the right-click menu for what is there: a measurement, a
/// horizontal cursor, or a place on an analog lane (`here`). What to say.
pub fn context(
    ui: &mut egui::Ui,
    m: &mut Model,
    hit: Option<Hit>,
    here: Option<(String, f64)>,
) -> Option<String> {
    let mut say = None;
    match hit {
        Some(Hit::Meter(k)) if k < m.meters.len() => {
            if let Ok(r) = m.reading(&m.meters[k]) {
                let text = format!("{}  {}", r.text, r.detail);
                let text = text.trim_end().to_string();
                ui.strong(&text);
                if ui.button("Copy the value").clicked() {
                    ui.ctx().copy_text(text);
                    ui.close();
                }
            }
            if ui
                .button("Copy as ngspice .meas")
                .on_hover_text("For the netlist: every run then reports it")
                .clicked()
            {
                say = Some(match m.meas(k) {
                    Ok(line) => {
                        ui.ctx().copy_text(line.clone());
                        format!("copied: {}", line.replace('\n', "; "))
                    }
                    Err(e) => e,
                });
                ui.close();
            }
            if ui.button("Remove the measurement").clicked() {
                m.meters.remove(k);
                ui.close();
            }
            ui.separator();
        }
        Some(Hit::Level(k)) if k < m.levels.len() => {
            if ui.button("Remove the horizontal cursor").clicked() {
                m.levels.remove(k);
                ui.close();
            }
            ui.separator();
        }
        _ => {}
    }
    if let Some((signal, value)) = here
        && ui
            .button("Horizontal cursor here")
            .on_hover_text("A line at this value; drag it to move it")
            .clicked()
    {
        m.levels.push(LevelLine { signal, value });
        ui.close();
    }
    say
}

/// The table under the waves: the framed window's signals and the kept
/// measurements. What to say.
pub fn table(ui: &mut egui::Ui, m: &mut Model) -> Option<String> {
    let mut say = None;
    ui.horizontal(|ui| {
        ui.strong("Values");
        for (r, label, hint) in Range::ALL {
            let able = r != Range::Cursors || m.delta().is_some();
            ui.add_enabled_ui(able, |ui| {
                ui.selectable_value(&mut m.range, r, label)
                    .on_hover_text(hint);
            });
        }
        ui.with_layout(
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if ui.small_button("×").on_hover_text("Close").clicked() {
                    m.values = false;
                }
            },
        );
    });
    let (from, to) = m.stats_range();
    let mono = |ui: &mut egui::Ui, text: String| {
        ui.label(egui::RichText::new(text).monospace());
    };
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("values")
                .striped(true)
                .num_columns(11)
                .spacing([18.0, 3.0])
                .show(ui, |ui| {
                    for h in [
                        "signal",
                        "at A",
                        "at B",
                        "B − A",
                        "slope at A",
                        "min",
                        "max",
                        "pk-pk",
                        "average",
                        "RMS",
                    ] {
                        ui.label(egui::RichText::new(h).color(p().dim));
                    }
                    ui.end_row();
                    let mine: Vec<usize> = (0..m.lanes.len())
                        .filter(|i| m.lanes[*i].window == m.active)
                        .collect();
                    for i in mine {
                        let row = m.values_row(i, from, to);
                        ui.label(&m.lanes[i].name);
                        for cell in row {
                            mono(ui, cell);
                        }
                        ui.end_row();
                    }
                });
            if m.meters.is_empty() {
                return;
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.strong("Measurements");
                if ui
                    .small_button("Copy all as .meas")
                    .on_hover_text("ngspice lines for the netlist")
                    .clicked()
                {
                    let lines: Vec<_> =
                        (0..m.meters.len()).map(|k| m.meas(k)).collect();
                    let good: Vec<&str> =
                        lines.iter().flatten().map(String::as_str).collect();
                    let bad = lines.len() - good.len();
                    if !good.is_empty() {
                        ui.ctx().copy_text(good.join("\n"));
                    }
                    let mut text = format!("copied {}", good.len());
                    if let Some(e) = lines.iter().find_map(|l| l.as_ref().err())
                    {
                        text += &format!("; {bad} left out: {e}");
                    }
                    say = Some(text);
                }
            });
            let mut gone = None;
            egui::Grid::new("measurements")
                .striped(true)
                .spacing([18.0, 3.0])
                .show(ui, |ui| {
                    for (k, meter) in m.meters.iter().enumerate() {
                        ui.label(match &meter.other {
                            Some(o) => format!("{} → {o}", meter.signal),
                            None => meter.signal.clone(),
                        });
                        match m.reading(meter) {
                            Ok(r) => {
                                mono(ui, r.text);
                                mono(ui, r.detail);
                            }
                            Err(e) => {
                                ui.label("-");
                                ui.label(egui::RichText::new(e).color(p().dim));
                            }
                        }
                        if ui.small_button("Remove").clicked() {
                            gone = Some(k);
                        }
                        ui.end_row();
                    }
                });
            if let Some(k) = gone {
                m.meters.remove(k);
            }
        });
    say
}
