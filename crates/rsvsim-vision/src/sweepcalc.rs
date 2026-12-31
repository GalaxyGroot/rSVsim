//! The Calculator of DC and AC plots: formulas over the sweep, and
//! measurements that stay marked on the curves.

use std::collections::HashMap;

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Pos2, Rect, Shape, Stroke, StrokeKind,
    Vec2,
};
use rsvsim_wave::{
    sweep::{self, AC_MENU, DC_MENU, Evaluation, FUNCTIONS, Value},
    xy::{self, XyPlot},
};

use crate::theme::p;

/// The formula field.
const FIELD: &str = "sweep formula";
/// The most measurements kept, and curves marked for each.
const MOST: usize = 40;
const MARKED: usize = 8;

/// A kept measurement.
struct Mark {
    formula: String,
    /// Worked out when it was made, and again with new data.
    result: Result<Evaluation, String>,
}

#[derive(Default)]
pub struct SweepCalc {
    own: crate::functions::MyFunctions,
    pub show: bool,
    text: String,
    msg: Option<Result<String, String>>,
    marks: Vec<Mark>,
    /// The formula was calculated: a button starts a new one.
    done: bool,
}

/// `pm` of `pm(v(out)/v(in))`; the whole of `value(…) + 1`.
fn short(formula: &str) -> &str {
    match formula.split_once('(') {
        Some((f, rest))
            if f.chars().all(|c| c.is_ascii_alphanumeric())
                && closes_at_the_end(rest) =>
        {
            f
        }
        _ => formula,
    }
}

/// Whether the parenthesis opened before `rest` is closed by its last
/// character.
fn closes_at_the_end(rest: &str) -> bool {
    let mut depth = 1;
    for (i, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return i + 1 == rest.len();
        }
    }
    false
}

/// The result on each curve, as text: `v(g)=1: 2.5 V`.
pub fn lines(e: &Evaluation) -> Vec<String> {
    e.rows
        .iter()
        .map(|r| {
            let v = match &r.result {
                Ok(Value::Number(n)) => n.show(),
                Ok(Value::Curve(_)) => "a curve".into(),
                Err(e) => format!("- ({e})"),
            };
            match &r.label {
                Some(l) => format!("{l}: {v}"),
                None => v,
            }
        })
        .collect()
}

pub fn is_curve(e: &Evaluation) -> bool {
    e.rows
        .iter()
        .any(|r| matches!(r.result, Ok(Value::Curve(_))))
}

/// What a panel gives to mark on it.
pub struct Area<'a> {
    pub rect: Rect,
    /// Its signals: the shown name and the number of curves.
    pub parts: Vec<(&'a str, usize)>,
    pub curves: &'a [xy::Curve],
    /// Whether it shows a phase.
    pub phase: bool,
    pub log: bool,
}

impl SweepCalc {
    pub fn formulas(&self) -> Vec<String> {
        self.marks.iter().map(|m| m.formula.clone()).collect()
    }

    /// Keep these measurements, worked out on `plot`.
    pub fn restore(&mut self, plot: &XyPlot, formulas: &[String]) {
        self.marks = formulas
            .iter()
            .take(MOST)
            .map(|f| Mark {
                formula: f.clone(),
                result: sweep::evaluate(plot, f, &HashMap::new()),
            })
            .collect();
    }

    /// Calculate; a number is kept and marked.
    pub fn run(&mut self, plot: &XyPlot, formula: &str) {
        let formula = formula.trim();
        if formula.is_empty() {
            return;
        }
        self.show = true;
        self.text = formula.to_string();
        self.done = true;
        self.msg = match sweep::evaluate(plot, formula, &HashMap::new()) {
            Ok(e) if is_curve(&e) => {
                Some(Ok("The result is a curve: press Plot to draw it.".into()))
            }
            Ok(e) => {
                self.marks.retain(|m| m.formula != formula);
                self.marks.truncate(MOST - 1);
                self.marks.insert(
                    0,
                    Mark {
                        formula: formula.to_string(),
                        result: Ok(e),
                    },
                );
                None
            }
            Err(e) => Some(Err(e)),
        };
    }

    /// The Measure menu for a signal.
    pub fn menu(&mut self, ui: &mut egui::Ui, plot: &XyPlot, signal: &str) {
        let list = if plot.complex { AC_MENU } else { DC_MENU };
        for (label, f) in list {
            if ui.button(*label).clicked() {
                self.run(plot, &format!("{f}({signal})"));
                ui.close();
            }
        }
    }

    /// The panel; a formula to draw, if Plot was pressed. `signal`: what
    /// the buttons measure.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        plot: &XyPlot,
        signal: Option<&str>,
    ) -> Option<String> {
        let mut draw = None;
        ui.horizontal(|ui| {
            ui.strong("Calculator");
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if ui.small_button("×").on_hover_text("Close").clicked() {
                        self.show = false;
                    }
                },
            );
        });
        ui.separator();
        let hint = if plot.complex {
            "pm(v(out)/v(in)),  bw(v(out))"
        } else {
            "trip(v(out)),  cross(v(out), 0.9)"
        };
        let r = ui.add(
            egui::TextEdit::singleline(&mut self.text)
                .id(egui::Id::new(FIELD))
                .font(egui::TextStyle::Monospace)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        if r.changed() {
            self.done = false;
        }
        let enter =
            r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            let some = !self.text.trim().is_empty();
            let go = ui
                .add_enabled(some, egui::Button::new("  =  "))
                .on_hover_text("Calculate (Enter) and mark it on the curves");
            if go.clicked() || enter {
                let text = self.text.clone();
                self.run(plot, &text);
            }
            if ui
                .add_enabled(some, egui::Button::new("Plot"))
                .on_hover_text("Draw the formula as a new panel")
                .clicked()
            {
                match plot.series(&self.text) {
                    Ok(_) => {
                        self.msg = None;
                        draw = Some(self.text.trim().to_string());
                    }
                    Err(e) => self.msg = Some(Err(e)),
                }
            }
            if ui.add_enabled(some, egui::Button::new("Clear")).clicked() {
                self.text.clear();
                self.msg = None;
            }
        });
        match &self.msg {
            Some(Ok(t)) => {
                ui.label(egui::RichText::new(t).color(p().dim));
            }
            Some(Err(e)) => {
                ui.label(egui::RichText::new(e).color(p().diff));
            }
            None => {}
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.functions(ui, plot, signal);
                if let Some(f) = self.own.ui(ui) {
                    let of = match (self.done, signal) {
                        (false, _) => self.text.trim().to_string(),
                        (true, s) => s.unwrap_or_default().to_string(),
                    };
                    self.text = format!("{f}({of})");
                    self.done = false;
                }
                ui.separator();
                self.results(ui);
            });
        draw
    }

    /// The function buttons.
    fn functions(
        &mut self,
        ui: &mut egui::Ui,
        plot: &XyPlot,
        signal: Option<&str>,
    ) {
        let mine = if plot.complex {
            sweep::Kind::Ac
        } else {
            sweep::Kind::Dc
        };
        let mut run = None;
        for (kind, label) in [
            (mine, "Measure"),
            (sweep::Kind::Any, "Values"),
            (sweep::Kind::Math, "Curves"),
        ] {
            ui.label(egui::RichText::new(label).color(p().dim));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for f in FUNCTIONS.iter().filter(|f| f.kind == kind) {
                    let hint = format!("{}({}): {}", f.name, f.args, f.help);
                    if !ui.small_button(f.name).on_hover_text(hint).clicked() {
                        continue;
                    }
                    // a finished formula is not measured again
                    let typed = if self.done { "" } else { self.text.trim() };
                    let typed = typed.to_string();
                    let of = match (typed.as_str(), signal) {
                        ("", Some(s)) => s,
                        (t, _) => t,
                    };
                    self.text = format!("{}({of})", f.name);
                    // one argument is enough: the answer at once
                    let whole = !f.args.contains(',') || f.args.contains('[');
                    if whole && !of.is_empty() && f.kind != sweep::Kind::Math {
                        run = Some(self.text.clone());
                    }
                }
            });
        }
        if let Some(f) = run {
            self.run(plot, &f);
        }
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Results");
            if !self.marks.is_empty() {
                if ui
                    .small_button("Copy all")
                    .on_hover_text("As text, one line a result")
                    .clicked()
                {
                    let text: Vec<String> =
                        self.marks.iter().map(Mark::text).collect();
                    ui.ctx().copy_text(text.join("\n"));
                }
                if ui.small_button("Remove all").clicked() {
                    self.marks.clear();
                }
            }
        });
        if self.marks.is_empty() {
            ui.label(
                egui::RichText::new(
                    "Right-click a plot for Measure. Results are marked on \
                     the curves.",
                )
                .color(p().dim),
            );
        }
        let mut gone = None;
        for (k, m) in self.marks.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("×").on_hover_text("Remove").clicked() {
                    gone = Some(k);
                }
                let t = egui::RichText::new(&m.formula).monospace();
                let r = ui.add(
                    egui::Label::new(t.color(p().dim))
                        .truncate()
                        .sense(egui::Sense::click()),
                );
                if r.on_hover_text("Click to use this formula again").clicked()
                {
                    self.text.clone_from(&m.formula);
                }
            });
            match &m.result {
                Ok(e) => {
                    for l in lines(e) {
                        ui.label(egui::RichText::new(l).monospace().strong());
                    }
                }
                Err(e) => {
                    ui.label(egui::RichText::new(e).color(p().diff));
                }
            }
            ui.add_space(4.0);
        }
        if let Some(k) = gone {
            self.marks.remove(k);
        }
    }

    /// Mark the results on a panel. `named`: the labels drawn in this
    /// window so far; each result is named once. `phases`: another panel
    /// shows a phase, where margins of the phase belong.
    pub fn draw(
        &self,
        painter: &egui::Painter,
        a: &Area,
        px: &dyn Fn(f64) -> f32,
        py: &dyn Fn(f64, usize) -> f32,
        phases: bool,
        named: &mut Vec<usize>,
    ) {
        // the dots, which no label covers, and then the labels
        let mut taken: Vec<Rect> = Vec::new();
        let mut labels: Vec<(Pos2, String)> = Vec::new();
        for (k, m) in self.marks.iter().enumerate() {
            let Ok(e) = &m.result else { continue };
            // the parts of this panel that the formula reads
            let mut start = 0;
            let mut parts = Vec::new();
            for (name, n) in &a.parts {
                if e.signals.iter().any(|s| name.contains(s.as_str())) {
                    parts.push(start);
                }
                start += n;
            }
            if parts.is_empty() {
                continue;
            }
            let wants_phase = short(&m.formula) == "pm";
            let label_here =
                !named.contains(&k) && (!phases || wants_phase == a.phase);
            for (row, r) in e.rows.iter().enumerate().take(MARKED) {
                let Ok(Value::Number(n)) = &r.result else {
                    continue;
                };
                for x in &n.at {
                    let sx = px(*x);
                    if !a.rect.x_range().contains(sx) {
                        continue;
                    }
                    painter.extend(Shape::dashed_line(
                        &[
                            Pos2::new(sx, a.rect.top()),
                            Pos2::new(sx, a.rect.bottom()),
                        ],
                        Stroke::new(1.0_f32, p().text.gamma_multiply(0.45)),
                        4.0,
                        4.0,
                    ));
                    let mut dot = None;
                    for start in &parts {
                        let ci = start + row;
                        let Some(v) = a
                            .curves
                            .get(ci)
                            .and_then(|c| crate::xyview::value_at(c, *x, a.log))
                            .filter(|v| v.is_finite())
                        else {
                            continue;
                        };
                        let at = Pos2::new(sx, py(v, ci));
                        painter.circle_filled(at, 3.5, p().curves[ci % 8]);
                        painter.circle_stroke(
                            at,
                            3.5,
                            Stroke::new(1.0_f32, p().text),
                        );
                        taken
                            .push(Rect::from_center_size(at, Vec2::splat(9.0)));
                        dot = dot.or(Some(at));
                    }
                    // one name for each curve, at its first place
                    if label_here && n.at.first() == Some(x) {
                        let at =
                            dot.unwrap_or(Pos2::new(sx, a.rect.center().y));
                        let text =
                            format!("{} {}", short(&m.formula), n.show());
                        labels.push((at, text));
                        if !named.contains(&k) {
                            named.push(k);
                        }
                    }
                }
            }
        }
        for (at, text) in labels {
            label(painter, a.rect, at, text, &mut taken);
        }
    }
}

impl Mark {
    fn text(&self) -> String {
        match &self.result {
            Ok(e) => format!("{} = {}", self.formula, lines(e).join(", ")),
            Err(e) => format!("{}: {e}", self.formula),
        }
    }
}

/// `text` beside the dot at `at`, inside `area`, not over other labels.
fn label(
    painter: &egui::Painter,
    area: Rect,
    at: Pos2,
    text: String,
    taken: &mut Vec<Rect>,
) {
    let ink: Color32 = p().text;
    let galley = painter.layout_no_wrap(text, FontId::monospace(11.0), ink);
    let size = galley.size() + Vec2::new(8.0, 4.0);
    let x = if at.x + 8.0 + size.x > area.right() {
        (at.x - 8.0 - size.x).max(area.left())
    } else {
        at.x + 8.0
    };
    let fit = |y: f32| {
        let y = y.min(area.bottom() - size.y - 2.0).max(area.top() + 2.0);
        Rect::from_min_size(Pos2::new(x, y), size)
    };
    let mut r = fit(at.y - size.y - 6.0);
    // down past the others; at the bottom, up
    for down in [true, false] {
        for _ in 0..taken.len() {
            let Some(o) = taken.iter().find(|o| o.intersects(r)) else {
                break;
            };
            r = fit(if down {
                o.bottom() + 2.0
            } else {
                o.top() - size.y - 2.0
            });
        }
    }
    taken.push(r);
    painter.rect_filled(r, CornerRadius::same(3), p().bg);
    painter.rect_stroke(
        r,
        CornerRadius::same(3),
        Stroke::new(1.0_f32, ink.gamma_multiply(0.6)),
        StrokeKind::Inside,
    );
    painter.galley(r.min + Vec2::new(4.0, 2.0), galley, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names() {
        assert_eq!(short("pm(v(out)/v(in))"), "pm");
        assert_eq!(short("bw(v(a)) - bw(v(b))"), "bw(v(a)) - bw(v(b))");
        assert_eq!(short("1+2"), "1+2");
        assert_eq!(short("bw("), "bw(");
    }
}
