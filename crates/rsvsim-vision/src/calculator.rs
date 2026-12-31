//! The Calculator panel: formulas over the file's signals, with one engine
//! for the panel, `rsvsim calc` and `rsvsim plot --expr`.

use eframe::egui;
use rsvsim_wave::{
    Zs,
    expr::{Answer, FUNCTIONS, Kind, Num},
};

use crate::{model::Model, theme::p};

/// The formula field.
const FIELD: &str = "calculator formula";
/// The most answers kept.
const HISTORY: usize = 100;

/// Measurements of the right-click menu: label and function.
pub const MEASURES: &[(&str, &str)] = &[
    ("Average", "avg"),
    ("RMS", "rms"),
    ("Peak to peak", "pp"),
    ("Minimum", "ymin"),
    ("Maximum", "ymax"),
    ("Frequency", "freq"),
    ("Period", "period"),
    ("Duty cycle", "duty"),
    ("Rise time", "rise"),
    ("Fall time", "fall"),
    ("Slew rate", "slew"),
    ("Overshoot", "overshoot"),
    ("Integral", "integ"),
];

struct Done {
    formula: String,
    /// The answer as shown, and exact (a number can be used again).
    text: String,
    value: Num,
    /// Measured between the cursors.
    between: bool,
}

pub struct Calculator {
    pub show: bool,
    pub popped: bool,
    pub text: String,
    /// The name of a plotted result; empty: the formula itself.
    pub name: String,
    msg: Result<String, String>,
    history: Vec<Done>,
    /// Measure between the cursors, not the whole wave.
    pub between: bool,
    kind: Kind,
    /// The formula was just calculated: the next signal starts a new one.
    done: bool,
    own: crate::functions::MyFunctions,
    /// Put the text cursor here (in characters) and focus the field.
    caret: Option<usize>,
}

impl Default for Calculator {
    fn default() -> Self {
        Calculator {
            show: false,
            popped: false,
            text: String::new(),
            name: String::new(),
            msg: Ok(String::new()),
            history: Vec::new(),
            between: false,
            kind: Kind::Measure,
            done: false,
            own: Default::default(),
            caret: None,
        }
    }
}

/// A signal's name as a formula takes it: quoted unless it reads as one.
pub fn operand(name: &str) -> String {
    let name = name.strip_prefix("TOP.").unwrap_or(name);
    let word = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.$".contains(c))
    };
    // v(out), i(v1)
    let spice = name
        .strip_suffix(')')
        .and_then(|n| n.split_once('('))
        .is_some_and(|(f, node)| {
            matches!(f, "v" | "i" | "V" | "I") && !node.contains(['(', ')'])
        });
    if word(name) || spice {
        name.to_string()
    } else {
        format!("\"{name}\"")
    }
}

fn byte(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

impl Calculator {
    pub fn new(show: bool, popped: bool) -> Self {
        Calculator {
            show,
            popped,
            ..Default::default()
        }
    }

    /// The range measurements read (`None`: the whole wave).
    fn range(&self, m: &Model) -> Option<(Zs, Zs)> {
        let (a, b) = (m.cursor_a?, m.cursor_b?);
        (self.between && a != b).then(|| (a.min(b), a.max(b)))
    }

    /// Where the text cursor is in the formula, if it was used.
    pub fn caret(ctx: &egui::Context) -> Option<usize> {
        egui::text_edit::TextEditState::load(ctx, egui::Id::new(FIELD))?
            .cursor
            .char_range()
            .map(|r| r.primary.index)
    }

    /// Change a plotted formula: Plot with the same name replaces it.
    pub fn edit(&mut self, name: &str, formula: &str) {
        self.text = formula.to_string();
        self.name = if name == formula {
            String::new()
        } else {
            name.to_string()
        };
        self.caret = Some(self.text.chars().count());
        self.done = false;
        self.show = true;
    }

    /// Put a signal into the formula at `at` (its end without one).
    pub fn insert_signal(&mut self, name: &str, at: Option<usize>) {
        let signal = operand(name);
        if self.done {
            self.text.clear();
            self.done = false;
        }
        let at = byte(&self.text, at.unwrap_or(usize::MAX));
        let before = self.text[..at].trim_end();
        let after_value = before.ends_with(|c: char| {
            c.is_alphanumeric() || matches!(c, ')' | ']' | '"' | '_')
        });
        let open = before.matches('(').count() > before.matches(')').count();
        let gap = match (after_value, open) {
            (true, true) => ", ",
            (true, false) => " ",
            _ => "",
        };
        self.text.insert_str(at, &format!("{gap}{signal}"));
        let end = at + gap.len() + signal.len();
        self.caret = Some(self.text[..end].chars().count());
        self.show = true;
    }

    /// A function button: around the marked text, else around the whole
    /// formula when it is complete, else empty at the text cursor.
    fn insert_function(&mut self, f: &str, marked: Option<(usize, usize)>) {
        let all = self.text.chars().count();
        let (a, b) = marked.unwrap_or((all, all));
        let (i, j) = (byte(&self.text, a), byte(&self.text, b));
        let ends_open = self.text.trim_end().ends_with([
            '+', '-', '*', '/', '%', '(', ',', '?', ':', '<', '>', '=', '&',
            '|', '^', '~', '!',
        ]);
        let (i, j) = if i == j
            && j == self.text.len()
            && !self.text.trim().is_empty()
            && !ends_open
        {
            (0, j)
        } else {
            (i, j)
        };
        let inner = self.text[i..j].trim().to_string();
        self.text.replace_range(i..j, &format!("{f}({inner})"));
        // before the `)`, to go on with more arguments
        let one = rsvsim_wave::expr::function(f)
            .is_some_and(|f| !f.args.contains(','))
            || rsvsim_wave::func::list()
                .iter()
                .any(|o| o.name == f && o.args.len() == 1);
        let end = i + f.len() + 1 + inner.len();
        let end = if one && !inner.is_empty() {
            end + 1
        } else {
            end
        };
        self.caret = Some(self.text[..end].chars().count());
        self.done = false;
    }

    /// Calculate a formula; numbers go to the history.
    pub fn run(&mut self, m: &mut Model, formula: &str) {
        let formula = formula.trim();
        if formula.is_empty() {
            return;
        }
        let range = self.range(m);
        let ans = self.history.first().map(|h| h.value);
        self.msg = match m.calculate(formula, range, ans) {
            Ok(Answer::Number(value, unit)) => {
                self.history.insert(
                    0,
                    Done {
                        formula: formula.to_string(),
                        text: value.show(&unit),
                        value,
                        between: range.is_some()
                            && m.has_measurement(formula, ans),
                    },
                );
                self.history.truncate(HISTORY);
                Ok(String::new())
            }
            Ok(Answer::Wave(..)) => {
                Ok("The result is a signal: press Plot to draw it.".into())
            }
            Err(e) => Err(e),
        };
        self.done = true;
    }

    /// What the last calculation gave.
    pub fn answer(&self) -> Result<String, String> {
        match (&self.msg, self.history.first()) {
            (Ok(m), Some(h)) if m.is_empty() => {
                Ok(format!("{} = {}", h.formula, h.text))
            }
            (m, _) => m.clone(),
        }
    }

    /// Draw a formula as a new lane.
    pub fn plot(&mut self, m: &mut Model, name: &str, formula: &str) {
        let formula = formula.trim();
        if formula.is_empty() {
            return;
        }
        let name = match name.trim() {
            "" => formula,
            n => n,
        };
        // the lane outlives the history: `ans` becomes its number
        let ans = self.history.first().map(|h| h.value);
        let range = self.range(m);
        self.msg = m
            .add_expr_in(name, &with_ans(formula, ans), range)
            .map(|()| format!("added {name}"));
        self.done = true;
    }

    /// A measurement from the right-click menu.
    pub fn measure(&mut self, m: &mut Model, f: &str, signals: &[&str]) {
        let args: Vec<String> = signals.iter().map(|s| operand(s)).collect();
        self.text = format!("{f}({})", args.join(", "));
        self.show = true;
        let text = self.text.clone();
        self.run(m, &text);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, m: &mut Model) {
        ui.horizontal(|ui| {
            ui.strong("Calculator");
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
        let id = egui::Id::new(FIELD);
        if let Some(at) = self.caret.take() {
            let mut st = egui::text_edit::TextEditState::load(ui.ctx(), id)
                .unwrap_or_default();
            let at = egui::text::CCursor::new(at);
            st.cursor
                .set_char_range(Some(egui::text::CCursorRange::one(at)));
            st.store(ui.ctx(), id);
            ui.memory_mut(|mem| mem.request_focus(id));
        }
        let r = ui.add(
            egui::TextEdit::singleline(&mut self.text)
                .id(id)
                .font(egui::TextStyle::Monospace)
                .hint_text("rms(v(out)),  a - b,  20*log10(2)")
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
                .on_hover_text("Calculate (Enter)");
            if go.clicked() || enter {
                let text = self.text.clone();
                self.run(m, &text);
                self.caret = Some(self.text.chars().count());
            }
            if ui
                .add_enabled(some, egui::Button::new("Plot"))
                .on_hover_text("Draw the result as a new lane")
                .clicked()
            {
                let (name, text) = (self.name.clone(), self.text.clone());
                self.plot(m, &name, &text);
            }
            if ui.add_enabled(some, egui::Button::new("Clear")).clicked() {
                self.text.clear();
                self.msg = Ok(String::new());
                self.caret = Some(0);
            }
            ui.label("as");
            ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .hint_text("name (optional)")
                    .desired_width(f32::INFINITY),
            )
            .on_hover_text(
                "The name of a plotted result, to use it in other formulas",
            );
        });
        match &self.msg {
            Ok(t) if !t.is_empty() => {
                ui.label(egui::RichText::new(t).color(p().dim));
            }
            Err(e) => {
                ui.label(egui::RichText::new(e).color(p().diff));
            }
            _ => {}
        }
        ui.horizontal(|ui| {
            ui.label("Measure");
            ui.radio_value(&mut self.between, false, "whole wave");
            let both = m.cursor_a.is_some() && m.cursor_b.is_some();
            ui.add_enabled_ui(both, |ui| {
                ui.radio_value(&mut self.between, true, "between cursors")
                    .on_disabled_hover_text(
                        "Click in the waves for cursor A, Shift+click for B",
                    );
            });
            if !both {
                self.between = false;
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            for (kind, label) in [
                (Kind::Measure, "Measure"),
                (Kind::Math, "Math"),
                (Kind::Signal, "Signal"),
            ] {
                ui.selectable_value(&mut self.kind, kind, label);
            }
        });
        let marked = egui::text_edit::TextEditState::load(ui.ctx(), id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| {
                let (a, b) = (r.primary.index, r.secondary.index);
                (a.min(b), a.max(b))
            });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            let kind = self.kind;
            for f in FUNCTIONS.iter().filter(|f| f.kind == kind) {
                if ui
                    .small_button(f.name)
                    .on_hover_text(format!(
                        "{}({}): {}",
                        f.name, f.args, f.help
                    ))
                    .clicked()
                {
                    self.insert_function(f.name, marked);
                }
            }
        });
        if let Some(f) = self.own.ui(ui) {
            self.insert_function(&f, marked);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Results");
            if !self.history.is_empty() && ui.small_button("Clear").clicked() {
                self.history.clear();
            }
        });
        if self.history.is_empty() {
            ui.label(
                egui::RichText::new(
                    "Right-click a waveform for Measure and Send to \
                     Calculator. Ctrl+click (⌘+click on macOS) selects \
                     several.",
                )
                .color(p().dim),
            );
        }
        let mut again = None;
        egui::ScrollArea::vertical()
            .id_salt("calculator results")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for h in &self.history {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(&h.text).monospace().strong(),
                        );
                        if ui
                            .small_button("Copy")
                            .on_hover_text(format!("Copy {}", h.value))
                            .clicked()
                        {
                            ui.ctx().copy_text(h.value.to_string());
                        }
                    });
                    let mut t = h.formula.clone();
                    if h.between {
                        t.push_str("   (between cursors)");
                    }
                    let t = egui::RichText::new(t).monospace().color(p().dim);
                    if ui
                        .add(
                            egui::Label::new(t)
                                .truncate()
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text("Click to use this formula again")
                        .clicked()
                    {
                        again = Some(h.formula.clone());
                    }
                    ui.add_space(4.0);
                }
            });
        if let Some(f) = again {
            self.caret = Some(f.chars().count());
            self.text = f;
            self.done = false;
        }
    }
}

/// `formula` with the word `ans` as its number.
fn with_ans(formula: &str, ans: Option<Num>) -> String {
    let Some(ans) = ans else {
        return formula.to_string();
    };
    let part = |c: char| c.is_ascii_alphanumeric() || "_.$".contains(c);
    let mut out = String::new();
    let mut rest = formula;
    let mut quoted = false;
    while let Some(c) = rest.chars().next() {
        let word = rest.find(|c| !part(c)).unwrap_or(rest.len());
        if word == 0 {
            quoted ^= c == '"';
            out.push(c);
            rest = &rest[c.len_utf8()..];
        } else {
            let (w, r) = rest.split_at(word);
            if w == "ans" && !quoted && !r.starts_with('(') {
                out.push_str(&format!("({ans})"));
            } else {
                out.push_str(w);
            }
            rest = r;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsvsim_wave::Source;

    fn model() -> Model {
        let sigs = rsvsim_wave::csv::parse(
            "time_ns,v(a),i(r),net 1\n0,0,2,1\n10,4,2,1\n20,4,2,1\n",
            1,
        )
        .unwrap();
        Model::new(Source::Samples {
            about: None,
            path: "t.csv".into(),
            sigs,
        })
    }

    #[test]
    fn signals_and_functions_build_a_formula() {
        assert_eq!(operand("TOP.tb.q"), "tb.q");
        assert_eq!(operand("v(out)"), "v(out)");
        assert_eq!(operand("net 1"), "\"net 1\"");
        assert_eq!(operand("v(a)-v(b)"), "\"v(a)-v(b)\"");
        let mut c = Calculator::default();
        c.insert_signal("v(a)", None);
        assert_eq!((c.text.as_str(), c.caret), ("v(a)", Some(4)));
        c.insert_function("rms", None);
        assert_eq!((c.text.as_str(), c.caret), ("rms(v(a))", Some(9)));
        c.text.push_str(" / ");
        c.insert_function("delay", None);
        assert_eq!(c.text, "rms(v(a)) / delay()");
        let at = c.caret;
        c.insert_signal("v(a)", at);
        let at = c.caret;
        c.insert_signal("v(b)", at);
        assert_eq!(c.text, "rms(v(a)) / delay(v(a), v(b))");
        c.text = "a + b".into();
        c.insert_function("abs", Some((4, 5)));
        assert_eq!(c.text, "a + abs(b)");
    }

    #[test]
    fn results_history_and_lanes() {
        let mut m = model();
        let mut c = Calculator::default();
        c.measure(&mut m, "avg", &["v(a)"]);
        assert_eq!(c.history[0].text, "3 V");
        c.run(&mut m, "ans * 2");
        assert_eq!(c.history[0].text, "6");
        // a signal is offered for drawing, not kept
        c.run(&mut m, "v(a) * i(r)");
        assert!(c.msg.as_ref().is_ok_and(|t| t.contains("Plot")));
        c.plot(&mut m, "", "v(a) * i(r)");
        assert_eq!(m.lanes[0].name, "v(a) * i(r)");
        assert_eq!(m.unit("v(a) * i(r)"), "W");
        c.measure(&mut m, "ymax", &["v(a) * i(r)"]);
        assert_eq!(c.history[0].text, "8 W");
        c.plot(&mut m, "up", "v(a) + ans");
        assert_eq!(m.lanes[1].expr.as_deref(), Some("v(a) + (8)"));
        // the next signal starts a new formula
        c.insert_signal("net 1", None);
        assert_eq!(c.text, "\"net 1\"");
        c.run(&mut m, "v(nope)");
        assert!(c.msg.is_err());
        // between the cursors
        let ns = 1_000_000_000_000;
        (m.cursor_a, m.cursor_b) = (Some(20 * ns), Some(10 * ns));
        c.between = true;
        c.measure(&mut m, "avg", &["v(a)"]);
        assert_eq!(c.history[0].text, "4 V");
        assert!(c.history[0].between);
        c.plot(&mut m, "dc", "avg(v(a))");
        assert_eq!(m.value_text(2, 0), "4 V");
        // and after loading the session again
        let s = m.session();
        let mut m2 = model();
        assert_eq!(m2.apply(&s), Vec::<String>::new());
        assert_eq!(m2.value_text(2, 0), "4 V");
        assert_eq!(
            with_ans("ans+a.ans+\"ans\"", Some(Num::Int(2))),
            "(2)+a.ans+\"ans\""
        );
    }
}
