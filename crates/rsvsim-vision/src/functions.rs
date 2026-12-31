//! "My functions" in both calculators: the user's own functions, saved for
//! rsvsim's other commands too.

use eframe::egui::{self, RichText};
use rsvsim_wave::func;

use crate::theme::p;

#[derive(Default)]
pub struct MyFunctions {
    text: String,
    msg: Option<Result<String, String>>,
}

impl MyFunctions {
    /// The list and the field for a new one; the name of a clicked function.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let mut clicked = None;
        egui::CollapsingHeader::new("My functions").show(ui, |ui| {
            // (above the list: a second click on Save hits no ×)
            ui.horizontal(|ui| {
                let add = ui
                    .add_enabled(
                        !self.text.trim().is_empty(),
                        egui::Button::new("Save"),
                    )
                    .clicked();
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.text)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("vov(g, s) = v(g) - v(s) - 0.45")
                        .desired_width(f32::INFINITY),
                );
                let enter = r.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if add || enter {
                    self.save();
                }
            });
            for f in func::list() {
                ui.horizontal(|ui| {
                    if ui.small_button("×").on_hover_text("Remove").clicked() {
                        self.msg = Some(
                            func::remove(&f.name)
                                .map(|_| format!("removed {}()", f.name)),
                        );
                    }
                    if ui
                        .small_button(&f.name)
                        .on_hover_text("Put it into the formula")
                        .clicked()
                    {
                        clicked = Some(f.name.clone());
                    }
                    let t = RichText::new(f.to_string()).monospace();
                    let r = ui.add(
                        egui::Label::new(t.color(p().dim))
                            .truncate()
                            .sense(egui::Sense::click()),
                    );
                    if r.on_hover_text("Click to change it").clicked() {
                        self.text = f.to_string();
                    }
                });
            }
            match &self.msg {
                Some(Ok(t)) => {
                    ui.label(RichText::new(t).color(p().dim));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(p().diff));
                }
                None => {}
            }
        });
        clicked
    }

    fn save(&mut self) {
        let f = func::parse(&self.text).unwrap_or_else(|| {
            Err("write name(a, b) = formula, e.g. half(x) = x/2".into())
        });
        self.msg = Some(f.and_then(|f| {
            let name = f.name.clone();
            let path = func::save(f)?;
            Ok(format!("saved {name}() in {}", path.display()))
        }));
        if matches!(self.msg, Some(Ok(_))) {
            self.text.clear();
        }
    }
}
