//! File ▸ Export waves… / Export plot…: a window to choose the format (PDF,
//! SVG, PostScript/EPS, PNG), the range, the width and the title, with a
//! preview of the plot as it will be written.

use std::{path::Path, sync::OnceLock};

use eframe::egui::{self, RichText};

use crate::theme::p;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Pdf,
    Svg,
    Eps,
    Png,
}

impl Format {
    pub const ALL: [Format; 4] =
        [Format::Pdf, Format::Svg, Format::Eps, Format::Png];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Svg => "svg",
            Format::Eps => "eps",
            Format::Png => "png",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Pdf => "PDF",
            Format::Svg => "SVG",
            Format::Eps => "PostScript (EPS)",
            Format::Png => "PNG",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Format::Pdf => "vector, text stays text; for papers and slides",
            Format::Svg => "vector; for the web and drawing programs",
            Format::Eps => "vector; for LaTeX and print",
            Format::Png => "picture (2× resolution)",
        }
    }
}

/// Which part of the run to export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Range {
    /// What the window shows now.
    View,
    /// The whole run (or sweep).
    All,
    /// Between cursors A and B.
    Cursors,
}

/// What the plot is drawn with.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Opts {
    pub range: Range,
    pub width: u32,
    /// Empty: no title (waves) or the analysis' own title (DC/AC).
    pub title: String,
    /// Draw cursors A and B (and their distance in the header).
    pub cursors: bool,
}

/// What is being exported, for [`Export::window`].
pub struct Subject<'a> {
    /// "waves" or "plot" (the window title).
    pub kind: &'a str,
    /// Changes when what would be drawn changes (zoom, lanes, live time).
    pub data: u64,
    /// Both cursors are set.
    pub cursors: bool,
    /// At least one cursor is set.
    pub any_cursor: bool,
    /// The file the export is named after.
    pub start: &'a Path,
    /// Draws the plot for some options.
    pub svg: &'a dyn Fn(&Opts) -> Result<String, String>,
}

/// The Export window.
pub struct Export {
    pub open: bool,
    format: Format,
    opts: Opts,
    /// The options and data `key` the preview was drawn for.
    preview: Option<(Opts, u64, Result<egui::TextureHandle, String>)>,
    msg: Result<String, String>,
}

impl Export {
    pub fn new(title: String) -> Self {
        Export {
            open: false,
            format: Format::Pdf,
            opts: Opts {
                range: Range::View,
                width: 1200,
                title,
                cursors: true,
            },
            preview: None,
            msg: Ok(String::new()),
        }
    }

    /// Show the window while open.
    pub fn window(
        &mut self,
        ctx: &egui::Context,
        subject: &Subject,
        each_frame: &mut dyn FnMut(&egui::Context),
    ) {
        let Subject {
            kind,
            data,
            cursors,
            any_cursor,
            start,
            svg,
        } = *subject;
        if !self.open {
            return;
        }
        if self.opts.range == Range::Cursors && !cursors {
            self.opts.range = Range::View;
        }
        // redraw the preview when the options or the data change
        let stale = self
            .preview
            .as_ref()
            .is_none_or(|(o, d, _)| *o != self.opts || *d != data);
        if stale {
            let img = svg(&self.opts).and_then(|s| picture(&s, 900));
            let tex = img.map(|i| {
                ctx.load_texture(
                    "rsvsim-export-preview",
                    i,
                    egui::TextureOptions::LINEAR,
                )
            });
            self.preview = Some((self.opts.clone(), data, tex));
        }
        let mut export = false;
        let (format, opts, preview, msg) =
            (&mut self.format, &mut self.opts, &self.preview, &self.msg);
        crate::window::host(
            ctx,
            "rsvsim-export",
            &format!("Export {kind} — rsvsim vision"),
            [760.0, 640.0],
            &mut self.open,
            crate::window::DIALOG,
            |ui| {
                egui::Grid::new("export-opts")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Format").strong().color(p().head),
                        );
                        ui.vertical(|ui| {
                            for f in Format::ALL {
                                ui.horizontal(|ui| {
                                    ui.radio_value(format, f, f.label());
                                    ui.label(
                                        RichText::new(f.hint())
                                            .small()
                                            .color(p().dim),
                                    );
                                });
                            }
                        });
                        ui.end_row();
                        ui.label(
                            RichText::new("Range").strong().color(p().head),
                        );
                        ui.horizontal(|ui| {
                            ui.radio_value(
                                &mut opts.range,
                                Range::View,
                                "Current view",
                            );
                            ui.radio_value(
                                &mut opts.range,
                                Range::All,
                                "Everything",
                            );
                            ui.add_enabled_ui(cursors, |ui| {
                                ui.radio_value(
                                    &mut opts.range,
                                    Range::Cursors,
                                    "Cursors A–B",
                                )
                                .on_disabled_hover_text(
                                    "Set cursors A and B first",
                                );
                            });
                        });
                        ui.end_row();
                        ui.label(
                            RichText::new("Cursors").strong().color(p().head),
                        );
                        ui.add_enabled_ui(any_cursor, |ui| {
                            ui.checkbox(
                                &mut opts.cursors,
                                "Show cursors A and B",
                            )
                            .on_disabled_hover_text("Set a cursor first");
                        });
                        ui.end_row();
                        ui.label(
                            RichText::new("Width").strong().color(p().head),
                        );
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut opts.width)
                                    .range(400..=4000)
                                    .speed(10)
                                    .suffix(" px"),
                            );
                            for w in [800, 1200, 1600] {
                                if ui.small_button(w.to_string()).clicked() {
                                    opts.width = w;
                                }
                            }
                        });
                        ui.end_row();
                        ui.label(
                            RichText::new("Title").strong().color(p().head),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut opts.title)
                                .desired_width(320.0)
                                .hint_text("none"),
                        );
                        ui.end_row();
                    });
                ui.add_space(6.0);
                ui.label(RichText::new("Preview").strong().color(p().head));
                match preview.as_ref().map(|(_, _, t)| t) {
                    Some(Ok(t)) => {
                        let w = ui.available_width().max(100.0);
                        let size = t.size_vec2();
                        let h = size.y * w / size.x.max(1.0);
                        egui::Frame::new()
                            .stroke(egui::Stroke::new(1.0_f32, p().grid))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Image::new(t)
                                        .fit_to_exact_size(egui::vec2(w, h)),
                                );
                            });
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(p().err));
                    }
                    None => {}
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(format!(
                            "Export {}…",
                            format.label()
                        )))
                        .clicked()
                    {
                        export = true;
                    }
                    match msg {
                        Ok(t) => ui.label(RichText::new(t).color(p().dim)),
                        Err(e) => ui.label(RichText::new(e).color(p().err)),
                    };
                });
                each_frame(ui.ctx());
            },
        );
        if export {
            self.msg = self.save(start, svg);
        }
    }

    fn save(
        &self,
        start: &Path,
        svg: &dyn Fn(&Opts) -> Result<String, String>,
    ) -> Result<String, String> {
        let ext = self.format.ext();
        let mut d = rfd::FileDialog::new()
            .set_title("Export the plot")
            .add_filter(self.format.label(), &[ext]);
        if let Some(dir) = start.parent().filter(|d| !d.as_os_str().is_empty())
        {
            d = d.set_directory(dir);
        }
        if let Some(stem) = start.file_stem() {
            d = d.set_file_name(format!("{}.{ext}", stem.to_string_lossy()));
        }
        let Some(mut path) = d.save_file() else {
            return Ok(String::new());
        };
        if path.extension().is_none() {
            path.set_extension(ext);
        }
        let text = svg(&self.opts)?;
        crate::app::write_export(&text, &path)?;
        Ok(format!("exported {}", path.display()))
    }
}

/// The SVG drawn as a picture at most `max_w` pixels wide (for the
/// preview), with the system fonts (loaded once).
pub fn picture(svg: &str, max_w: u32) -> Result<egui::ColorImage, String> {
    use resvg::{tiny_skia, usvg};
    static FONTS: OnceLock<std::sync::Arc<usvg::fontdb::Database>> =
        OnceLock::new();
    let db = FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        std::sync::Arc::new(db)
    });
    let opt = usvg::Options {
        fontdb: db.clone(),
        ..Default::default()
    };
    let tree =
        usvg::Tree::from_str(svg, &opt).map_err(|e| format!("preview: {e}"))?;
    let size = tree.size();
    let s = (max_w as f32 / size.width().max(1.0)).min(2.0);
    let (w, h) = (
        (size.width() * s).ceil().max(1.0) as u32,
        (size.height() * s).ceil().max(1.0) as u32,
    );
    let mut pixmap =
        tiny_skia::Pixmap::new(w, h).ok_or("preview: the plot is too large")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(s, s),
        &mut pixmap.as_mut(),
    );
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        &rgba,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_have_extensions() {
        let exts: Vec<_> = Format::ALL.iter().map(|f| f.ext()).collect();
        assert_eq!(exts, ["pdf", "svg", "eps", "png"]);
        // every extension is one `vector::encode` writes
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"></svg>";
        for e in exts {
            assert!(rsvsim_wave::vector::encode(svg, e).is_ok(), "{e}");
        }
    }

    #[test]
    fn preview_draws_a_plot() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"100\">\
                   <rect width=\"100%\" height=\"100%\" fill=\"white\"/>\
                   <line x1=\"0\" y1=\"50\" x2=\"400\" y2=\"50\" stroke=\"black\"/></svg>";
        let img = picture(svg, 200).unwrap();
        assert_eq!(img.size, [200, 50]);
        assert!(picture("not svg", 200).is_err());
    }
}
