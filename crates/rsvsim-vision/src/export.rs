//! File ▸ Export waves… / Export plot…: a window to choose the format (PDF,
//! SVG, EPS, PostScript, PNG), the range, the width, the paper and the title, with a
//! preview of the plot as it will be written.

use std::{path::Path, sync::OnceLock};

use eframe::egui::{self, RichText};

use crate::theme::p;
use rsvsim_wave::{data, vector::Sheet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Pdf,
    Svg,
    Eps,
    Ps,
    Png,
    /// The numbers, not a picture.
    Csv,
    Pwl,
}

impl Format {
    pub const ALL: [Format; 7] = [
        Format::Pdf,
        Format::Svg,
        Format::Eps,
        Format::Ps,
        Format::Png,
        Format::Csv,
        Format::Pwl,
    ];

    /// For the formats that hold numbers.
    fn numbers(self) -> Option<data::Format> {
        match self {
            Format::Csv => Some(data::Format::Csv),
            Format::Pwl => Some(data::Format::Pwl),
            _ => None,
        }
    }

    /// Whether the file can be a sheet of paper.
    fn has_page(self) -> bool {
        matches!(self, Format::Pdf | Format::Ps)
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Svg => "svg",
            Format::Eps => "eps",
            Format::Ps => "ps",
            Format::Png => "png",
            Format::Csv => "csv",
            Format::Pwl => "pwl",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Pdf => "PDF",
            Format::Svg => "SVG",
            Format::Eps => "EPS",
            Format::Ps => "PS",
            Format::Png => "PNG",
            Format::Csv => "CSV",
            Format::Pwl => "PWL",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Format::Pdf => "vector, text stays text; for papers and slides",
            Format::Svg => "vector; for the web and drawing programs",
            Format::Eps => "vector; a picture for LaTeX",
            Format::Ps => "vector; a page to print",
            Format::Png => "picture (2× resolution)",
            Format::Csv => "the numbers as a table",
            Format::Pwl => {
                "ngspice sources that play the waves back (.include)"
            }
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

/// The Page line: the paper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Paper {
    Plot,
    A4,
    Letter,
}

/// The sheet for the choices in the Page line.
fn sheet(format: Format, paper: Paper, landscape: bool) -> Sheet {
    match paper {
        Paper::A4 if format.has_page() => Sheet::A4 { landscape },
        Paper::Letter if format.has_page() => Sheet::Letter { landscape },
        _ => Sheet::Plot,
    }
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
    /// PWL: the voltage of a digital 1.
    pub high: String,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            range: Range::View,
            width: 1200,
            title: String::new(),
            cursors: true,
            high: "1".into(),
        }
    }
}

impl Opts {
    pub fn levels(&self) -> Result<data::Levels, String> {
        Ok(data::Levels {
            high: rsvsim_wave::xy::parse_si(&self.high)
                .map_err(|e| format!("High: {e}"))?,
            ..Default::default()
        })
    }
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
    /// Writes its numbers.
    pub text: &'a dyn Fn(&Opts, data::Format) -> Result<String, String>,
}

/// What the preview was made for: the options, the format if it holds
/// numbers, and the data.
type Made = (Opts, Option<data::Format>, u64);

#[derive(Clone)]
enum Preview {
    Picture(egui::TextureHandle),
    /// The first lines.
    Text(String),
}

/// The first lines of a data file, and how long it is.
fn head(text: &str) -> String {
    const SHOWN: usize = 14;
    let mut out: Vec<String> = text
        .lines()
        .take(SHOWN)
        .map(|l| l.chars().take(200).collect())
        .collect();
    let n = text.lines().count();
    if n > SHOWN {
        out.push(format!("… {n} lines"));
    }
    out.join("\n")
}

/// The Export window.
pub struct Export {
    pub open: bool,
    format: Format,
    paper: Paper,
    landscape: bool,
    opts: Opts,
    preview: Option<(Made, Result<Preview, String>)>,
    msg: Result<String, String>,
}

impl Export {
    pub fn new(title: String) -> Self {
        Export {
            open: false,
            format: Format::Pdf,
            paper: Paper::Plot,
            landscape: true,
            opts: Opts {
                title,
                ..Opts::default()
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
            text,
        } = *subject;
        if !self.open {
            return;
        }
        if self.opts.range == Range::Cursors && !cursors {
            self.opts.range = Range::View;
        }
        // redraw the preview when the options or the data change
        let made = (self.opts.clone(), self.format.numbers(), data);
        if self.preview.as_ref().is_none_or(|(m, _)| *m != made) {
            let shown = match made.1 {
                Some(f) => text(&self.opts, f).map(|t| Preview::Text(head(&t))),
                None => {
                    svg(&self.opts).and_then(|s| picture(&s, 900)).map(|i| {
                        Preview::Picture(ctx.load_texture(
                            "rsvsim-export-preview",
                            i,
                            egui::TextureOptions::LINEAR,
                        ))
                    })
                }
            };
            self.preview = Some((made, shown));
        }
        let mut export = false;
        let (format, opts, preview, msg) =
            (&mut self.format, &mut self.opts, &self.preview, &self.msg);
        let (paper, landscape) = (&mut self.paper, &mut self.landscape);
        crate::window::host(
            ctx,
            "rsvsim-export",
            &format!("Export {kind} — rsvsim vision"),
            [760.0, 700.0],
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
                        let drawn = format.numbers().is_none();
                        ui.add_enabled_ui(any_cursor && drawn, |ui| {
                            ui.checkbox(
                                &mut opts.cursors,
                                "Show cursors A and B",
                            )
                            .on_disabled_hover_text(if drawn {
                                "Set a cursor first"
                            } else {
                                "For pictures"
                            });
                        });
                        ui.end_row();
                        ui.label(
                            RichText::new("Width").strong().color(p().head),
                        );
                        ui.add_enabled_ui(drawn, |ui| {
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
                            RichText::new("Page").strong().color(p().head),
                        );
                        ui.add_enabled_ui(format.has_page(), |ui| {
                            page_line(ui, *format, paper, landscape);
                        });
                        ui.end_row();
                        ui.label(
                            RichText::new("Title").strong().color(p().head),
                        );
                        ui.add_enabled(
                            drawn,
                            egui::TextEdit::singleline(&mut opts.title)
                                .desired_width(320.0)
                                .hint_text("none"),
                        );
                        ui.end_row();
                        if *format == Format::Pwl {
                            ui.label(
                                RichText::new("High").strong().color(p().head),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut opts.high)
                                    .desired_width(80.0)
                                    .hint_text("1.8"),
                            )
                            .on_hover_text(
                                "The voltage of a digital 1; a 0 is 0 V",
                            );
                            ui.end_row();
                        }
                    });
                ui.add_space(6.0);
                ui.label(RichText::new("Preview").strong().color(p().head));
                match preview.as_ref().map(|(_, t)| t) {
                    Some(Ok(Preview::Text(t))) => {
                        egui::ScrollArea::horizontal()
                            .id_salt("export text")
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(t).monospace(),
                                    )
                                    .extend(),
                                );
                            });
                    }
                    Some(Ok(Preview::Picture(t))) => {
                        // the frame's lines and the button below stay
                        // visible without scrolling
                        let below = ui.spacing().interact_size.y
                            + 3.0 * ui.spacing().item_spacing.y
                            + 10.0;
                        let room =
                            ui.available_size() - egui::vec2(2.0, 2.0 + below);
                        let plot = t.size_vec2();
                        let on = sheet(*format, *paper, *landscape)
                            .place(plot.x as f64, plot.y as f64);
                        let page =
                            egui::vec2(on.page.0 as f32, on.page.1 as f32);
                        let size = preview_size(page, room);
                        egui::Frame::new()
                            .stroke(egui::Stroke::new(1.0_f32, p().grid))
                            .show(ui, |ui| {
                                // the paper, with the plot where the file has it
                                let (r, _) = ui.allocate_exact_size(
                                    size,
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    r,
                                    0.0,
                                    egui::Color32::WHITE,
                                );
                                let k = on.scale as f32 * size.x / page.x;
                                egui::Image::new(t).paint_at(
                                    ui,
                                    egui::Rect::from_center_size(
                                        r.center(),
                                        plot * k,
                                    ),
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
                    let (t, color) = match msg {
                        Ok(t) => (t, p().dim),
                        Err(e) => (e, p().err),
                    };
                    // a long path is cut off; hovering shows all of it
                    ui.add(
                        egui::Label::new(RichText::new(t).color(color))
                            .truncate(),
                    );
                });
                each_frame(ui.ctx());
            },
        );
        if export {
            self.msg = self.save(start, svg, text);
        }
    }

    fn save(
        &self,
        start: &Path,
        svg: &dyn Fn(&Opts) -> Result<String, String>,
        numbers: &dyn Fn(&Opts, data::Format) -> Result<String, String>,
    ) -> Result<String, String> {
        let ext = self.format.ext();
        let mut d = rfd::FileDialog::new()
            .set_title("Export the plot")
            .add_filter(self.format.label(), &[ext]);
        if let Some(dir) = crate::help::folder(start) {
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
        if let Some(f) = self.format.numbers() {
            std::fs::write(&path, numbers(&self.opts, f)?)
                .map_err(|e| format!("can't write {}: {e}", path.display()))?;
            return Ok(format!("exported {}", path.display()));
        }
        let text = svg(&self.opts)?;
        let sheet = sheet(self.format, self.paper, self.landscape);
        crate::app::write_export(&text, &path, sheet)?;
        Ok(format!("exported {}", path.display()))
    }
}

/// The choices of the Page line.
fn page_line(
    ui: &mut egui::Ui,
    format: Format,
    paper: &mut Paper,
    landscape: &mut bool,
) {
    // a format without a page keeps the choice, but shows what it does
    let mut plot = Paper::Plot;
    let paper = if format.has_page() { paper } else { &mut plot };
    ui.horizontal(|ui| {
        for (v, t) in [
            (Paper::Plot, "Fit to plot"),
            (Paper::A4, "A4"),
            (Paper::Letter, "Letter"),
        ] {
            ui.radio_value(paper, v, t)
                .on_disabled_hover_text("For PDF and PS");
        }
        ui.add_space(12.0);
        ui.add_enabled_ui(*paper != Paper::Plot, |ui| {
            for (v, t) in [(false, "Portrait"), (true, "Landscape")] {
                ui.radio_value(landscape, v, t)
                    .on_disabled_hover_text("For A4 and Letter");
            }
        });
    });
}

/// The size of a picture of `size` in `room`, with its shape kept.
fn preview_size(size: egui::Vec2, room: egui::Vec2) -> egui::Vec2 {
    let room = room.max(egui::vec2(100.0, 80.0));
    size * (room.x / size.x.max(1.0)).min(room.y / size.y.max(1.0))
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
        rsvsim_wave::plot::choose_fonts(&mut db);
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
        assert_eq!(exts, ["pdf", "svg", "eps", "ps", "png", "csv", "pwl"]);
        // every extension is one that can be written
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"></svg>";
        for f in Format::ALL {
            let e = f.ext();
            if let Some(n) = f.numbers() {
                assert_eq!(data::Format::of(e), Some(n));
                continue;
            }
            assert!(
                rsvsim_wave::vector::encode(svg, e, Sheet::Plot).is_ok(),
                "{e}"
            );
        }
    }

    #[test]
    fn only_pdf_and_ps_have_paper() {
        let a4 = Sheet::A4 { landscape: true };
        for f in Format::ALL {
            let paper = matches!(f, Format::Pdf | Format::Ps);
            let want = if paper { a4 } else { Sheet::Plot };
            assert_eq!(sheet(f, Paper::A4, true), want, "{f:?}");
            assert_eq!(sheet(f, Paper::Plot, true), Sheet::Plot);
        }
    }

    #[test]
    fn preview_fits_the_window() {
        let v = egui::vec2;
        assert_eq!(
            preview_size(v(900.0, 300.0), v(600.0, 400.0)),
            v(600.0, 200.0)
        );
        assert_eq!(
            preview_size(v(900.0, 900.0), v(600.0, 300.0)),
            v(300.0, 300.0)
        );
        assert_eq!(
            preview_size(v(900.0, 900.0), v(600.0, -50.0)),
            v(80.0, 80.0)
        );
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

    #[test]
    fn long_data_is_cut_in_the_preview() {
        assert_eq!(head("a\nb\n"), "a\nb");
        let long: String = (0..100).map(|k| format!("{k}\n")).collect();
        let h = head(&long);
        assert_eq!(h.lines().count(), 15);
        assert!(h.ends_with("… 100 lines"));
    }

    #[test]
    fn the_window_previews_numbers() {
        for format in Format::ALL {
            let mut e = Export::new("t".into());
            (e.open, e.format) = (true, format);
            let ctx = egui::Context::default();
            let subject = Subject {
                kind: "waves",
                data: 1,
                cursors: false,
                any_cursor: false,
                start: Path::new("a.raw"),
                svg: &|_| Err("a picture".into()),
                text: &|o, f| Ok(format!("{f:?} {:?}", o.levels()?.high)),
            };
            for _ in 0..3 {
                let _ = ctx.run(Default::default(), |ctx| {
                    e.window(ctx, &subject, &mut |_| {});
                });
            }
            let shown = e.preview.as_ref().unwrap();
            match (format.numbers(), &shown.1) {
                (Some(f), Ok(Preview::Text(t))) => {
                    assert_eq!(*t, format!("{f:?} 1.0"));
                }
                (None, Err(e)) => assert_eq!(e, "a picture"),
                _ => panic!("{format:?}"),
            }
        }
    }
}
