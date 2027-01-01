//! The Help and About windows and the native file dialogs, shared by the
//! time view (`app.rs`) and the DC/AC sweep view (`xyview.rs`).

use std::path::{Path, PathBuf};

use crate::theme::p;
use eframe::egui::{self, RichText};

/// Width of the keys column in the Help window.
const KEY_W: f32 = 290.0;

/// One section of the help: a title and (keys, what they do) rows.
pub struct Section {
    pub title: &'static str,
    pub rows: &'static [(&'static str, &'static str)],
}

/// Cmd on macOS, Ctrl elsewhere (for menu shortcut labels).
pub fn cmd(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

pub const MOUSE: Section = Section {
    title: "Mouse",
    rows: &[
        (
            "Left click",
            "Put cursor A there (snaps to the nearest edge)",
        ),
        ("Shift + click", "Put cursor B there"),
        ("Right click", "Menu: cursors, zoom, the lane there, export"),
        ("Drag", "Zoom to the dragged range (B goes back)"),
        ("Middle drag, Alt + drag", "Pan the time axis"),
        ("Ctrl/⌘ + wheel, pinch", "Zoom around the pointer"),
        ("Shift + wheel", "Pan"),
        ("Wheel", "Scroll the lanes"),
    ],
};

pub const KEYS: Section = Section {
    title: "Keys",
    rows: &[
        ("+  /  −", "Zoom in / out"),
        ("F", "Fit horizontal: the whole trace"),
        ("Shift + F", "Fit vertical: panels back to equal heights"),
        ("Z", "Zoom to cursors A..B"),
        ("B", "Zoom back to the previous view"),
        ("←  /  →", "Pan"),
        ("↑  /  ↓", "Select the lane above / below"),
        (
            "N  /  P",
            "Cursor A to the next / previous edge of the selected lane",
        ),
        ("Shift + N / P", "The same for cursor B"),
        ("M", "The Measure tool on / off"),
        ("Esc", "Leave the Measure tool"),
        ("Delete", "Remove the selected lane"),
        ("Ctrl/⌘ O", "Open a file"),
        ("Ctrl/⌘ W", "Close the tab"),
        (
            "Ctrl + Tab, Ctrl + PageDown",
            "Next tab (Shift + Tab, PageUp: back)",
        ),
        ("Ctrl/⌘ S", "Save the session"),
        ("Ctrl/⌘ ,", "Settings: theme and icon colour"),
        ("Ctrl/⌘ Q", "Quit"),
    ],
};

pub const LANES: Section = Section {
    title: "Signals and lanes",
    rows: &[
        (
            "Tree: double-click",
            "Add a signal; on a scope, all its signals as a group",
        ),
        ("Tree: right-click a scope", "Add all its signals"),
        (
            "Lane name: right-click",
            "Hex / dec / bin / analog / digital, colour, merge, order, groups, remove",
        ),
        (
            "Drag a name",
            "Analog onto an analog panel: merge (each unit has its own axis); between rows: move; to the right edge: open a window",
        ),
        (
            "Auto / Analog / Digital",
            "Analog signals fill the window and logic stays in lanes; everything as curves; compact rows",
        ),
        (
            "Merge / Split",
            "All analog signals in one panel / each in its own",
        ),
        (
            "Drag a row's lower edge",
            "Change its height (double-click or Shift + F: equal heights again)",
        ),
        (
            "Drag the line right of the names",
            "Change the width of the name column; double-click fits it to the names",
        ),
        (
            "Overview (right end of the toolbar)",
            "The selected signal over the whole run: drag an edge of the frame to choose the visible part, or the frame to move it; double-click shows everything",
        ),
        (
            "+ Window",
            "Another window with its own zoom, cursors and signals. Click a window to frame it: the toolbar, the menus and new signals are for the framed one; its cross closes it",
        ),
        ("Name column", "Each lane's value at cursor A"),
        ("Status bar", "A, B, Δt and 1/Δt"),
    ],
};

pub const FILES: Section = Section {
    title: "Files and sessions",
    rows: &[
        (
            "File > Open…",
            "VCD, FST, CSV or ngspice raw files, each in a tab of its own",
        ),
        (
            "+ Add files, or drop them on the window",
            "Lists files without showing them; click a file or one of its analyses to show it in a tab",
        ),
        (
            "File in the list: right-click",
            "Reload it after another simulation (the tabs keep their layout), or remove it",
        ),
        (
            "Tab: right-click",
            "Open it in a separate window too, to compare two side by side; reload; close",
        ),
        (
            "File > Save session",
            "Lanes, styles, view, cursors, derived signals, compared file and log in <file>.vision.toml (loaded automatically next time)",
        ),
        ("File > Save screenshot…", "The window as a PNG"),
        (
            "File > MCP Server…",
            "Start lets Claude Code and other MCP clients work in this window: open files, add signals, zoom, measure, take pictures",
        ),
    ],
};

pub const MEASURE: Section = Section {
    title: "Measure on the waves (toolbar > Measure)",
    rows: &[
        (
            "Rise / fall time, Pulse width, Period and frequency",
            "Follows the mouse and shows the edge, pulse or period there; click keeps it on the waves",
        ),
        (
            "Two points",
            "Click two points, also on two signals: time and value between them. Near an edge they snap to its middle, which gives a delay",
        ),
        (
            "Right-click a measurement",
            "Copy the value, copy it as an ngspice .meas line, or remove it",
        ),
        (
            "Right-click a panel > Horizontal cursor here",
            "A line at that value; drag it to move it. With two, the distance is shown",
        ),
        (
            "Table of values",
            "Each signal at A and B, slope, minimum, maximum, average and RMS of the visible part, A to B or the whole run",
        ),
    ],
};

pub const CALCULATOR: Section = Section {
    title: "Calculator (View > Calculator)",
    rows: &[
        (
            "Formula",
            "v(a) - v(b), rms(v(out)), 20*log10(2), q[3:0], sel ? x : y; Enter calculates, ans is the last result",
        ),
        (
            "Plot",
            "Draws a formula as a new lane; right-click > Edit formula changes it",
        ),
        (
            "Right-click a signal",
            "Measure (average, RMS, frequency, rise time, ...), Send to Calculator",
        ),
        (
            "Ctrl+click (⌘ on macOS)",
            "Selects several signals; with two, right-click > Two signals: difference, product, delay, ...",
        ),
        ("Between cursors", "Measures only from cursor A to cursor B"),
    ],
};

pub const SPECTRUM: Section = Section {
    title: "Spectrum (View > Spectrum)",
    rows: &[
        (
            "Right-click a signal > Spectrum",
            "Its tone, harmonics and noise: THD, SNR, SNDR, SFDR and effective bits (ENOB)",
        ),
        (
            "Run  /  Reset",
            "Calculate with these settings  /  clear the result and free its memory. Nothing is calculated before Run",
        ),
        (
            "Tone",
            "The frequency of the input. With it only whole periods are used, so a few are enough; empty: the largest line",
        ),
        (
            "Clock",
            "For the data of a converter: one sample at each rising edge of this signal",
        ),
        (
            "Range",
            "Leave out the start, before the circuit has settled: zoom in and choose visible part, or use the cursors",
        ),
        (
            "Drag in the plot  /  Double-click",
            "Zoom in  /  back to the whole",
        ),
        (
            "Save…",
            "A picture, a table (.csv), or .raw to open as a plot of its own",
        ),
    ],
};

pub const EYE: Section = Section {
    title: "Eye diagram (View > Eye diagram)",
    rows: &[
        (
            "Right-click a signal > Eye diagram and jitter",
            "All bits over each other; the opening's height and width, Q factor, and the jitter of the edges",
        ),
        (
            "Run  /  Reset",
            "Calculate with these settings  /  clear the result and free its memory. Nothing is calculated before Run",
        ),
        (
            "Bit rate",
            "10G, or the time of one bit: 100ps; empty: found from the edges",
        ),
        ("Clock", "Cuts the bits at the rising edges of this signal"),
        (
            "Edges: how late they are",
            "The jitter as a histogram: each edge against its even place",
        ),
        (
            "A clock",
            "Also its period jitter, and the jitter from cycle to cycle",
        ),
    ],
};

pub const VERSUS: Section = Section {
    title: "X-Y plot and conversions",
    rows: &[
        (
            "View > X-Y plot panel",
            "Draws signals over another signal instead of time; the dots are cursors A and B",
        ),
        (
            "Two signals > X-Y plot",
            "The first signal selected is X (Ctrl+click selects several)",
        ),
        (
            "Convert",
            "An analog signal to 0 and 1 or to a bus, a bus to an analog signal; Edit formula sets the levels",
        ),
        (
            "Two signals > Join to a bus",
            "Bits or analog nodes as one bus; the first signal selected is the top bit",
        ),
        (
            "DC and AC: right-click a signal > Use as X axis",
            "The other signals are drawn over it",
        ),
        (
            "Calculator > My functions",
            "Your own functions, e.g. vov(g, s) = v(g) - v(s) - 0.45; rsvsim's commands know them too",
        ),
    ],
};

pub const ANALYSIS: Section = Section {
    title: "Analysis panel (View > Analysis)",
    rows: &[
        (
            "Search",
            "Jump to where a condition becomes true: q == 5 && valid",
        ),
        (
            "Glitches",
            "Mark pulses shorter than a width on the selected lane",
        ),
        (
            "Compare",
            "Another run: differences shaded red; B lanes show its values",
        ),
        (
            "Log markers",
            "Warnings and errors of a simulation log on the time ruler",
        ),
    ],
};

pub const LIVE: Section = Section {
    title: "Live debug (rsvsim debug --gui)",
    rows: &[
        ("F10", "Step one time slot"),
        ("Shift + F10", "Step back (replays the run)"),
        (
            "F5",
            "Continue to the next breakpoint, watch, $stop or the end",
        ),
        ("Green line", "The current simulation time"),
        (
            "Lane name: right-click",
            "Watch it, or break when it equals its value at A",
        ),
        (
            "Source tab",
            "The source with each signal's value at cursor A; jumps to $stop",
        ),
        (
            "Follow",
            "Show the whole run and move cursor A to each stop",
        ),
    ],
};

pub const CONSOLE: Section = Section {
    title: "Console commands",
    rows: &[
        ("step [N]", "Advance N time slots (s)"),
        ("until TIME", "Run up to TIME: until 1200ns (u)"),
        (
            "continue",
            "Run to a breakpoint, watch, $stop or the end (c)",
        ),
        (
            "break COND",
            "Stop when COND holds: b dut.count>=8 && err (b)",
        ),
        ("watch SIGNAL", "Stop when SIGNAL changes (w)"),
        (
            "delete [ID]",
            "Delete a breakpoint or watch; all without ID (d)",
        ),
        ("info", "List breakpoints and watches (i)"),
        ("print SIGNAL…", "Show values (p)"),
        ("set SIGNAL VALUE", "Set a signal: set dut.count 0x40"),
        ("signals [TEXT]", "List the signals"),
        ("time", "The current time (t)"),
        ("back [N]", "Step back N time slots"),
        (
            "!COMMAND",
            "Run a shell command in the project folder: !ls (Stop or Ctrl+C ends it)",
        ),
        ("history", "List the commands typed"),
        (
            "history save FILE",
            "Save the whole console (-commands: only the commands; -force: replace the file)",
        ),
        ("help", "The same list in the console"),
    ],
};

pub const XY_MOUSE: Section = Section {
    title: "Mouse",
    rows: &[
        ("Left click", "Put cursor A there"),
        ("Shift + click", "Put cursor B there"),
        ("Right click", "Menu: cursors, zoom, log x, export"),
        ("Drag", "Zoom to the dragged range (B goes back)"),
        ("Middle drag, Alt + drag, Shift + wheel", "Pan the x axis"),
        ("Ctrl/⌘ + wheel, pinch", "Zoom around the pointer"),
        ("Hover", "x and every curve's value"),
    ],
};

pub const XY_KEYS: Section = Section {
    title: "Keys",
    rows: &[
        ("+  /  −", "Zoom in / out"),
        ("F", "Fit horizontal: the whole sweep"),
        ("Shift + F", "Fit vertical: panels back to equal heights"),
        ("B", "Zoom back to the previous view"),
        ("←  /  →", "Pan"),
        ("Ctrl/⌘ O", "Open a file"),
        ("Ctrl/⌘ ,", "Settings: theme and icon colour"),
        ("Ctrl/⌘ Q", "Quit"),
    ],
};

pub const XY_CALC: Section = Section {
    title: "Calculator",
    rows: &[
        (
            "Right-click a plot > Measure",
            "AC: bandwidth, unity-gain frequency, phase and gain margin. DC: switching point, gain, output swing, noise margins. The result is marked on the curves",
        ),
        (
            "Formula",
            "pm(v(out)/v(in)), bw(v(out)), cross(v(out), 0.9), value(db(v(out)), 1meg); Enter calculates",
        ),
        (
            "Plot",
            "Draws a formula as a new panel: v(out)/v(in), gdelay(v(out)), deriv(v(out))",
        ),
        (
            "Phase margin",
            "For the gain around the whole loop. One that starts at 180 degrees (inverting) counts from there",
        ),
    ],
};

pub const XY_PANELS: Section = Section {
    title: "Panels",
    rows: &[
        ("Left list: double-click", "Add a panel for a vector"),
        (
            "Left list: right-click",
            "Add it as dB, phase, magnitude, real or imaginary (AC)",
        ),
        (
            "Panel name: right-click",
            "Change the view, merge, split, move, remove",
        ),
        (
            "Drag a panel's name",
            "Onto another panel: merge (each unit has its own axis); to the right edge: open a window",
        ),
        (
            "Drag a panel's lower edge",
            "Change its height (double-click or Shift + F: equal heights again)",
        ),
        ("Beside each panel", "Every curve's value at cursor A"),
        (
            "Status bar",
            "A, B, ΔX; on a log axis B/A in decades and octaves",
        ),
        ("View > Log x", "Logarithmic x axis (AC)"),
    ],
};

/// The Help window (a window of its own): sections with a heading and a
/// two-column table.
pub fn help_window(
    ctx: &egui::Context,
    open: &mut bool,
    sections: &[&Section],
    each_frame: &mut dyn FnMut(&egui::Context),
) {
    crate::window::host(
        ctx,
        "rsvsim-help",
        "rsvsim vision — keyboard and mouse",
        [680.0, 640.0],
        open,
        crate::window::DIALOG,
        |ui| {
            help_body(ui, sections);
            each_frame(ui.ctx());
        },
    );
}

fn help_body(ui: &mut egui::Ui, sections: &[&Section]) {
    for (n, s) in sections.iter().enumerate() {
        if n > 0 {
            ui.add_space(10.0);
        }
        ui.label(RichText::new(s.title).size(15.0).strong().color(p().head));
        ui.add_space(2.0);
        egui::Grid::new(("help", n))
            .num_columns(2)
            .striped(true)
            .spacing([18.0, 4.0])
            // one key-column width for every section, so they line up
            .min_col_width(KEY_W)
            .show(ui, |ui| {
                for (k, what) in s.rows {
                    ui.label(RichText::new(*k).monospace().color(p().key));
                    ui.add(egui::Label::new(*what).wrap());
                    ui.end_row();
                }
            });
    }
}

/// The About window (a window of its own).
pub fn about_window(
    ctx: &egui::Context,
    open: &mut bool,
    each_frame: &mut dyn FnMut(&egui::Context),
) {
    crate::window::host(
        ctx,
        "rsvsim-about",
        "About rsvsim vision",
        [480.0, 240.0],
        open,
        crate::window::DIALOG,
        |ui| {
            ui.horizontal(|ui| {
                if let Some(logo) = crate::icon::texture(ui.ctx()) {
                    ui.add(
                        egui::Image::new(&logo)
                            .fit_to_exact_size(egui::vec2(64.0, 64.0)),
                    );
                    ui.add_space(6.0);
                }
                ui.vertical(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("rsvsim vision").size(18.0).strong(),
                    );
                    let version = env!("CARGO_PKG_VERSION");
                    ui.label(
                        RichText::new(format!("version {version}"))
                            .color(p().dim),
                    );
                });
            });
            ui.add_space(6.0);
            ui.label("The waveform window of rSVsim: VCD, FST, CSV and ngspice raw files,");
            ui.label("DC/AC sweeps, analysis, and live debugging of Verilator simulations.");
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Licence: MPL-2.0. Third-party licences: THIRD_PARTY.md",
                )
                .color(p().dim),
            );
            each_frame(ui.ctx());
        },
    );
}

/// File ▸ Open…: a waveform file.
pub fn pick_waveform(start: Option<&Path>) -> Option<PathBuf> {
    waveforms(start).pick_file()
}

/// The folder of a file, for a dialog to start in. (`osc.raw` alone has an
/// empty one, which dialogs ignore.)
pub fn folder(file: &Path) -> Option<PathBuf> {
    let file = std::path::absolute(file).ok()?;
    file.parent().map(Path::to_path_buf)
}

fn waveforms(start: Option<&Path>) -> rfd::FileDialog {
    let mut d = rfd::FileDialog::new()
        .set_title("Open a waveform")
        .add_filter("Waveforms", &["vcd", "fst", "csv", "raw"])
        .add_filter("All files", &["*"]);
    if let Some(dir) = start.and_then(folder) {
        d = d.set_directory(dir);
    }
    d
}

/// Several waveform files.
pub fn pick_waveforms(start: Option<&Path>) -> Vec<PathBuf> {
    waveforms(start).pick_files().unwrap_or_default()
}

/// A file of any kind (compare with, log, session).
pub fn pick_file(
    title: &str,
    filter: (&str, &[&str]),
    start: Option<&Path>,
) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new()
        .set_title(title)
        .add_filter(filter.0, filter.1)
        .add_filter("All files", &["*"]);
    if let Some(dir) = start.and_then(folder) {
        d = d.set_directory(dir);
    }
    d.pick_file()
}

/// File ▸ Save screenshot…: where to write the PNG.
pub fn save_png_as(start: Option<&Path>) -> Option<PathBuf> {
    let mut d = rfd::FileDialog::new()
        .set_title("Save a screenshot")
        .add_filter("PNG image", &["png"])
        .set_file_name("rsvsim-vision.png");
    if let Some(dir) = start.and_then(folder) {
        d = d.set_directory(dir);
    }
    d.save_file()
}

/// Console ▸ Save Output…: where to write the text.
pub fn save_text_as() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Save console output")
        .add_filter("Text", &["txt"])
        .set_file_name("console.txt")
        .save_file()
}

/// Open `path` (analysis `plot` of a raw file) in a new rsvsim-vision window
/// that starts with the layout in the file `session`.
pub fn open_in_new_window(
    path: &Path,
    plot: Option<usize>,
    session: &Path,
) -> Result<(), String> {
    let me = std::env::current_exe()
        .map_err(|e| format!("can't find rsvsim-vision: {e}"))?;
    let mut c = std::process::Command::new(me);
    c.arg(path).arg("--session").arg(session);
    if let Some(i) = plot {
        c.arg("--analysis").arg((i + 1).to_string());
    }
    c.spawn()
        .map(|_| ())
        .map_err(|e| format!("can't open a new window: {e}"))
}
