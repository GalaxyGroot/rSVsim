//! Settings (rsvsim vision ▸ Settings… on macOS, File ▸ Preferences…
//! elsewhere): the colour theme and the icon colour. They are kept in
//! `.rsvsimrc` under `[vision]` (`theme`, `icon`, and `names`, the width of
//! the name column, set by dragging its edge), the file rsvsim reads, so
//! `rsvsim config show` lists them too.

use std::path::PathBuf;

use eframe::egui::{self, RichText};
use rsvsim_toolchain::rc::{self, Config, LoadContext, Value};

use crate::{icon::IconColor, theme::Theme, theme::p, window::Divider};

/// What Settings holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub theme: Theme,
    pub icon: IconColor,
    /// The width of the name column in points; none: what the names need.
    pub names: Option<u16>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: Theme::Light,
            icon: IconColor::Indigo,
            names: None,
        }
    }
}

impl Prefs {
    /// From already merged settings; unknown words keep the default.
    pub fn from_config(cfg: &Config) -> Prefs {
        let d = Prefs::default();
        Prefs {
            theme: cfg
                .get_str("vision.theme")
                .and_then(Theme::parse)
                .unwrap_or(d.theme),
            icon: cfg
                .get_str("vision.icon")
                .and_then(IconColor::parse)
                .unwrap_or(d.icon),
            names: match cfg.get("vision.names") {
                Some(Value::Int(w)) => u16::try_from(*w).ok(),
                _ => None,
            }
            .filter(|w| *w > 0),
        }
    }

    /// `~/.rsvsimrc` (or the project's, or `RSVSIM_RC`), as rsvsim reads it.
    pub fn load() -> Result<Prefs, String> {
        let env = rc::process_env;
        let ctx = LoadContext::from_process(&env);
        Config::load(&ctx)
            .map(|c| Prefs::from_config(&c))
            .map_err(|e| e.to_string())
    }

    /// Write both keys where `rsvsim config set` writes (`RSVSIM_RC`, else
    /// `~/.rsvsimrc`), keeping the rest of the file.
    pub fn save(&self) -> Result<PathBuf, String> {
        let env = rc::process_env;
        let ctx = LoadContext::from_process(&env);
        let path = rc::write_target(&ctx).map_err(|e| e.to_string())?;
        rc::update_file(
            &path,
            &[
                ("vision.theme", Value::Str(self.theme.name().into())),
                ("vision.icon", Value::Str(self.icon.name().into())),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(path)
    }
}

/// The Settings window and the settings in use.
pub struct Settings {
    pub open: bool,
    pub prefs: Prefs,
    /// What happened when they were last saved (or loaded).
    note: Result<String, String>,
    previews: Vec<egui::TextureHandle>,
}

impl Settings {
    pub fn new(prefs: Prefs, note: Result<String, String>) -> Self {
        Settings {
            open: false,
            prefs,
            note,
            previews: Vec::new(),
        }
    }

    /// The edge of the name column was dragged. The width is saved when the
    /// button is let go; only that key, `--theme` may have changed another.
    pub fn names_moved(&mut self, d: Divider) {
        match d {
            Divider::Width(w) => {
                self.prefs.names = Some(w.round() as u16);
                return;
            }
            Divider::Fit => self.prefs.names = None,
            Divider::Done => {}
        }
        // tests leave the user's file alone
        if cfg!(test) {
            return;
        }
        let env = rc::process_env;
        let ctx = LoadContext::from_process(&env);
        let width = Value::Int(self.prefs.names.unwrap_or(0).into());
        self.note = rc::write_target(&ctx)
            .and_then(|path| {
                rc::update_file(&path, &[("vision.names", width)])?;
                Ok(format!("saved in {}", path.display()))
            })
            .map_err(|e| e.to_string());
    }

    /// Apply the theme for this frame (System follows the OS).
    pub fn frame(&self, ctx: &egui::Context) {
        crate::theme::apply(ctx, self.prefs.theme);
    }

    /// The Settings window, while open.
    pub fn window(
        &mut self,
        ctx: &egui::Context,
        each_frame: &mut dyn FnMut(&egui::Context),
    ) {
        if !self.open {
            return;
        }
        if self.previews.is_empty() {
            for c in IconColor::ALL {
                if let Ok(px) = crate::icon::rgba(c, 64) {
                    let img =
                        egui::ColorImage::from_rgba_unmultiplied([64, 64], &px);
                    self.previews.push(ctx.load_texture(
                        format!("rsvsim-icon-{}", c.name()),
                        img,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }
        let before = self.prefs;
        let (prefs, note, previews) =
            (&mut self.prefs, &self.note, &self.previews);
        crate::window::host(
            ctx,
            "rsvsim-settings",
            "Settings — rsvsim vision",
            [460.0, 420.0],
            &mut self.open,
            crate::window::DIALOG,
            |ui| {
                ui.label(RichText::new("Theme").strong().color(p().head));
                for t in Theme::ALL {
                    ui.radio_value(&mut prefs.theme, t, t.label());
                }
                ui.add_space(10.0);
                ui.label(RichText::new("Icon colour").strong().color(p().head));
                ui.horizontal(|ui| {
                    for (i, c) in IconColor::ALL.into_iter().enumerate() {
                        ui.vertical(|ui| {
                            let on = prefs.icon == c;
                            if let Some(t) = previews.get(i) {
                                let img = egui::Image::new(t)
                                    .fit_to_exact_size(egui::vec2(56.0, 56.0));
                                if ui
                                    .add(
                                        egui::Button::image(img)
                                            .selected(on)
                                            .frame(on),
                                    )
                                    .on_hover_text(c.label())
                                    .clicked()
                                {
                                    prefs.icon = c;
                                }
                            }
                            ui.radio_value(&mut prefs.icon, c, c.label());
                        });
                        ui.add_space(8.0);
                    }
                });
                ui.label(
                    RichText::new(
                        "The window and Dock icon change now; the icon of the \
                         packaged app (Finder, Explorer) is set when it is built.",
                    )
                    .small()
                    .color(p().dim),
                );
                ui.separator();
                match note {
                    Ok(t) => ui.label(RichText::new(t).small().color(p().dim)),
                    Err(e) => ui.label(RichText::new(e).small().color(p().err)),
                };
                each_frame(ui.ctx());
            },
        );
        if self.prefs != before {
            if self.prefs.icon != before.icon {
                crate::icon::set(ctx, self.prefs.icon);
            }
            crate::theme::apply(ctx, self.prefs.theme);
            self.note = self
                .prefs
                .save()
                .map(|p| format!("saved in {}", p.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_prefs_load_back() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("rc");
        std::fs::write(&file, "# mine\nversion = 1\n[tools]\ncxx = \"g++\"\n")
            .unwrap();
        let f = file.to_string_lossy().into_owned();
        let env = move |k: &str| (k == rc::RC_ENV_VAR).then(|| f.clone());
        let ctx = LoadContext {
            cwd: d.path().to_path_buf(),
            home: None,
            env: &env,
            flags: Vec::new(),
            detected: Vec::new(),
        };
        // nothing set yet: the defaults
        let cfg = Config::load(&ctx).unwrap();
        assert_eq!(Prefs::from_config(&cfg), Prefs::default());
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);

        let path = rc::write_target(&ctx).unwrap();
        rc::update_file(
            &path,
            &[
                ("vision.theme", Value::Str("classic".into())),
                ("vision.icon", Value::Str("teal".into())),
                ("vision.names", Value::Int(140)),
            ],
        )
        .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        // the user's comment and keys stay
        assert!(
            text.contains("# mine") && text.contains("cxx = \"g++\""),
            "{text}"
        );
        let cfg = Config::load(&ctx).unwrap();
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        assert_eq!(
            Prefs::from_config(&cfg),
            Prefs {
                theme: Theme::Classic,
                icon: IconColor::Teal,
                names: Some(140),
            }
        );
    }
}
