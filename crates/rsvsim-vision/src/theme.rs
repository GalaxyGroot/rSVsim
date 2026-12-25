//! Colour themes: Light (the default), Dark, Classic (black, as in GTKWave)
//! and System (Light or Dark as the OS is set). Every view draws with
//! [`p()`], the palette of the current theme; [`apply`] switches it and the
//! egui widget colours.

use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui::{self, Color32};

/// A theme as chosen in Settings (`vision.theme` in `.rsvsimrc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
    Classic,
    System,
}

impl Theme {
    pub const ALL: [Theme; 4] =
        [Theme::Light, Theme::Dark, Theme::Classic, Theme::System];

    pub fn name(self) -> &'static str {
        match self {
            Theme::Light => "light",
            Theme::Dark => "dark",
            Theme::Classic => "classic",
            Theme::System => "system",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::Light => "Light",
            Theme::Dark => "Dark",
            Theme::Classic => "Classic",
            Theme::System => "System",
        }
    }

    pub fn parse(s: &str) -> Option<Theme> {
        Theme::ALL.into_iter().find(|t| t.name() == s.trim())
    }
}

/// Every colour the views use.
#[derive(Debug)]
pub struct Palette {
    /// The waveform area.
    pub bg: Color32,
    /// The time ruler above the waves.
    pub ruler: Color32,
    /// A group header row.
    pub group: Color32,
    /// The lane name column.
    pub name_bg: Color32,
    /// The line between lanes.
    pub row_line: Color32,
    /// The selected lane.
    pub selected: Color32,
    pub grid: Color32,
    pub grid_minor: Color32,
    pub text: Color32,
    pub dim: Color32,
    /// Unknown (x) and high-impedance (z) values.
    pub x: Color32,
    pub z: Color32,
    /// Differences from the compared file.
    pub diff: Color32,
    pub cursor_a: Color32,
    pub cursor_b: Color32,
    /// The current simulation time (live debugging).
    pub now: Color32,
    /// The source line of a `$stop`.
    pub stop_line: Color32,
    /// Console: commands, testbench output, errors, values.
    pub cmd: Color32,
    pub out: Color32,
    pub err: Color32,
    pub value: Color32,
    /// Help: keys and headings.
    pub key: Color32,
    pub head: Color32,
    /// Lane colours (Signal ▸ colour index).
    pub lanes: [Color32; 8],
    /// DC/AC curve colours.
    pub curves: [Color32; 8],
    /// Log marker levels.
    pub info: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub fatal: Color32,
}

const fn c(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const LIGHT: Palette = Palette {
    bg: c(255, 255, 255),
    ruler: c(246, 248, 250),
    group: c(234, 238, 242),
    name_bg: c(246, 248, 250),
    row_line: c(234, 238, 242),
    selected: c(221, 236, 255),
    grid: c(216, 222, 228),
    grid_minor: c(238, 241, 244),
    text: c(31, 35, 40),
    dim: c(101, 109, 118),
    x: c(207, 34, 46),
    z: c(154, 103, 0),
    diff: c(207, 34, 46),
    cursor_a: c(212, 140, 0),
    cursor_b: c(9, 105, 218),
    now: c(26, 127, 55),
    stop_line: c(255, 244, 191),
    cmd: c(9, 105, 218),
    out: c(26, 127, 55),
    err: c(207, 34, 46),
    value: c(154, 103, 0),
    key: c(154, 103, 0),
    head: c(9, 105, 218),
    lanes: [
        c(26, 127, 55),
        c(9, 105, 218),
        c(130, 80, 223),
        c(188, 76, 0),
        c(191, 57, 137),
        c(27, 124, 131),
        c(154, 103, 0),
        c(87, 96, 106),
    ],
    curves: [
        c(9, 105, 218),
        c(207, 34, 46),
        c(26, 127, 55),
        c(130, 80, 223),
        c(154, 103, 0),
        c(27, 124, 131),
        c(191, 57, 137),
        c(87, 96, 106),
    ],
    info: c(9, 105, 218),
    warning: c(154, 103, 0),
    error: c(207, 34, 46),
    fatal: c(191, 0, 90),
};

pub const DARK: Palette = Palette {
    bg: c(13, 17, 23),
    ruler: c(22, 27, 34),
    group: c(33, 38, 45),
    name_bg: c(18, 22, 29),
    row_line: c(30, 35, 42),
    selected: c(31, 41, 55),
    grid: c(48, 54, 61),
    grid_minor: c(30, 35, 42),
    text: c(201, 209, 217),
    dim: c(139, 148, 158),
    x: c(248, 81, 73),
    z: c(210, 153, 34),
    diff: c(248, 81, 73),
    cursor_a: c(255, 196, 0),
    cursor_b: c(0, 200, 255),
    now: c(63, 185, 80),
    stop_line: c(58, 46, 10),
    cmd: c(0, 200, 255),
    out: c(126, 231, 135),
    err: c(248, 81, 73),
    value: c(255, 196, 0),
    key: c(255, 196, 0),
    head: c(88, 166, 255),
    lanes: [
        c(46, 160, 67),
        c(56, 139, 253),
        c(163, 113, 247),
        c(219, 109, 40),
        c(219, 97, 162),
        c(57, 197, 207),
        c(210, 153, 34),
        c(201, 209, 217),
    ],
    curves: [
        c(56, 139, 253),
        c(248, 81, 73),
        c(46, 160, 67),
        c(163, 113, 247),
        c(210, 153, 34),
        c(57, 197, 207),
        c(219, 97, 162),
        c(201, 209, 217),
    ],
    info: c(88, 166, 255),
    warning: c(210, 153, 34),
    error: c(248, 81, 73),
    fatal: c(255, 0, 110),
};

const GREEN: Color32 = c(0, 230, 0);

pub const CLASSIC: Palette = Palette {
    bg: c(0, 0, 0),
    ruler: c(18, 18, 18),
    group: c(40, 40, 40),
    name_bg: c(10, 10, 10),
    row_line: c(28, 28, 28),
    selected: c(0, 48, 80),
    grid: c(48, 48, 48),
    grid_minor: c(24, 24, 24),
    text: c(235, 235, 235),
    dim: c(150, 150, 150),
    x: c(255, 60, 60),
    z: c(255, 150, 0),
    diff: c(255, 60, 60),
    cursor_a: c(255, 230, 0),
    cursor_b: c(0, 210, 255),
    now: c(255, 90, 255),
    stop_line: c(60, 50, 0),
    cmd: c(0, 210, 255),
    out: GREEN,
    err: c(255, 60, 60),
    value: c(255, 230, 0),
    key: c(255, 230, 0),
    head: c(0, 210, 255),
    lanes: [GREEN; 8],
    curves: DARK.curves,
    info: c(0, 210, 255),
    warning: c(255, 150, 0),
    error: c(255, 60, 60),
    fatal: c(255, 0, 110),
};

/// 0 light, 1 dark, 2 classic (System resolves to 0 or 1).
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The palette of the current theme.
pub fn p() -> &'static Palette {
    match CURRENT.load(Ordering::Relaxed) {
        1 => &DARK,
        2 => &CLASSIC,
        _ => &LIGHT,
    }
}

/// Switch to `theme` (the palette and egui's widget colours). Call it every
/// frame for System, so a change in the OS setting shows.
pub fn apply(ctx: &egui::Context, theme: Theme) {
    let n = match theme {
        Theme::Light => 0,
        Theme::Dark => 1,
        Theme::Classic => 2,
        Theme::System => match ctx.system_theme() {
            Some(egui::Theme::Dark) => 1,
            _ => 0,
        },
    };
    if CURRENT.swap(n, Ordering::Relaxed) == n
        && ctx.style().visuals.dark_mode == (n != 0)
    {
        return;
    }
    let mut v = if n == 0 {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    if n == 0 {
        // egui's light text is mid grey: near black reads better
        let ink = c(31, 35, 40);
        v.widgets.noninteractive.fg_stroke.color = ink;
        v.widgets.inactive.fg_stroke.color = ink;
        v.widgets.hovered.fg_stroke.color = c(0, 0, 0);
        v.widgets.active.fg_stroke.color = c(0, 0, 0);
    }
    if n == 2 {
        v.panel_fill = c(12, 12, 12);
        v.window_fill = c(16, 16, 16);
        v.extreme_bg_color = c(0, 0, 0);
        v.faint_bg_color = c(20, 20, 20);
    }
    ctx.set_visuals_of(egui::Theme::Light, v.clone());
    ctx.set_visuals_of(egui::Theme::Dark, v.clone());
    ctx.set_theme(if n == 0 {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    });
    ctx.request_repaint();
}

/// The operating system's UI font, where it is a plain font file (not
/// shipped, read at start), before egui's own (Ubuntu Light, thin on a
/// light background). Monospace text (lanes, console) keeps egui's Hack.
const UI_FONTS: &[(&str, u32)] = &[
    // macOS: San Francisco, then Helvetica Neue
    ("/System/Library/Fonts/SFNS.ttf", 0),
    ("/System/Library/Fonts/HelveticaNeue.ttc", 0),
    // Windows
    ("C:\\Windows\\Fonts\\segoeui.ttf", 0),
    // Linux
    ("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", 0),
    ("/usr/share/fonts/noto/NotoSans-Regular.ttf", 0),
    ("/usr/share/fonts/google-noto/NotoSans-Regular.ttf", 0),
    ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
    ("/usr/share/fonts/dejavu/DejaVuSans.ttf", 0),
    ("/usr/share/fonts/TTF/DejaVuSans.ttf", 0),
    ("/usr/share/fonts/cantarell/Cantarell-VF.otf", 0),
];

/// Use the system UI font for proportional text (once, at start).
pub fn fonts(ctx: &egui::Context) {
    let Some((data, index)) = UI_FONTS
        .iter()
        .find_map(|(path, i)| std::fs::read(path).ok().map(|d| (d, *i)))
    else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    let mut fd = egui::FontData::from_owned(data);
    fd.index = index;
    fonts
        .font_data
        .insert("system-ui".into(), std::sync::Arc::new(fd));
    if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional)
    {
        list.insert(0, "system-ui".into());
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for t in Theme::ALL {
            assert_eq!(Theme::parse(t.name()), Some(t));
        }
        assert_eq!(Theme::parse("pink"), None);
    }

    #[test]
    fn text_stands_out() {
        // text and the cursor lines are far from the background in every
        // palette (sum of channel differences)
        let far = |a: Color32, b: Color32| {
            (a.r() as i32 - b.r() as i32).abs()
                + (a.g() as i32 - b.g() as i32).abs()
                + (a.b() as i32 - b.b() as i32).abs()
        };
        for pal in [&LIGHT, &DARK, &CLASSIC] {
            assert!(far(pal.text, pal.bg) > 400, "{pal:?}");
            assert!(far(pal.cursor_a, pal.bg) > 250);
            assert!(far(pal.cursor_b, pal.bg) > 250);
            for l in pal.lanes {
                assert!(far(l, pal.bg) > 200);
            }
        }
    }
}
