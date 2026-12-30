//! The start-up header of the debugger, in line-drawing characters: the
//! chip of rSVsim's logo, two clock cycles of a counter, the name and the
//! version. Shown in the console of `rsvsim-vision` and by `rsvsim debug` in
//! a terminal.

use std::io::{IsTerminal, Write};

/// What a part of the header shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// Labels, the name and the version.
    Text,
    Pin,
    /// The chip's lit face.
    Face,
    /// The chip's side, in the shade.
    Side,
    /// The face's lower edge, with the shaded side below it.
    Edge,
    /// The waveform on the chip's dark screen.
    Screen,
    Clock,
    /// `q`.
    Data,
    /// `count`.
    Bus,
}

const VERSION: &str = concat!("rSVsim ", env!("CARGO_PKG_VERSION"));

/// A solid chip lit from the upper left.
const CHIP: [&[(Ink, &str)]; 6] = [
    &[(Ink::Pin, "   ┃ ┃ ┃ ┃    ")],
    &[(Ink::Face, " ▆▆▆▆▆▆▆▆▆▆▆  ")],
    &[
        (Ink::Pin, "━"),
        (Ink::Face, "█"),
        (Ink::Screen, "  ┏━┓ ┏━ "),
        (Ink::Face, "█"),
        (Ink::Side, "█"),
        (Ink::Pin, "━"),
    ],
    &[
        (Ink::Pin, "━"),
        (Ink::Face, "█"),
        (Ink::Screen, " ━┛ ┗━┛  "),
        (Ink::Face, "█"),
        (Ink::Side, "█"),
        (Ink::Pin, "━"),
    ],
    &[
        (Ink::Face, " ▀"),
        (Ink::Edge, "▀▀▀▀▀▀▀▀▀▀"),
        (Ink::Side, "█ "),
    ],
    &[(Ink::Pin, "   ┃ ┃ ┃ ┃    ")],
];

/// Beside the chip: a label, a waveform and its ink, and the name.
const LINES: [(&str, &str, Ink, &str); 6] = [
    ("", "  ┌──┐  ┌──┐  ", Ink::Clock, r"      ______     __   _"),
    (
        "clk",
        "──┘  └──┘  └──",
        Ink::Clock,
        r" _ __/ ___\ \   / /__(_)_ __ ___",
    ),
    (
        "",
        "  ┌─────┐     ",
        Ink::Data,
        r"| '__\___ \\ \ / / __| | '_ ` _ \",
    ),
    (
        "q",
        "──┘     └─────",
        Ink::Data,
        r"| |   ___) |\ V /\__ \ | | | | | |",
    ),
    (
        "count",
        "0 │  1  │  2  ",
        Ink::Bus,
        r"|_|  |____/  \_/ |___/_|_| |_| |_|",
    ),
    ("", "              ", Ink::Text, VERSION),
];

/// Where the name begins, in characters.
const NAME_AT: usize = 39;

/// The header's lines, each in parts of one ink; `hint` is the last line.
pub fn lines(hint: &str) -> Vec<Vec<(Ink, String)>> {
    let mut out = Vec::new();
    for (chip, (label, wave, ink, name)) in CHIP.iter().zip(LINES) {
        let mut parts: Vec<(Ink, String)> =
            chip.iter().map(|(i, t)| (*i, t.to_string())).collect();
        parts.push((Ink::Text, format!("  {label:<6}")));
        parts.push((ink, wave.to_string()));
        parts.push((Ink::Text, format!("   {name}")));
        out.push(parts);
    }
    if !hint.is_empty() {
        out.push(vec![(Ink::Text, format!("{:NAME_AT$}{hint}", ""))]);
    }
    out
}

/// The header for a terminal.
fn terminal(colour: bool) -> String {
    let mut out = String::new();
    for line in lines("") {
        for (ink, text) in line {
            // (of the 256 colours: the logo's purples)
            let code = match ink {
                Ink::Text => "",
                Ink::Pin => "38;5;103",
                Ink::Face => "38;5;141",
                Ink::Side => "38;5;60",
                Ink::Edge => "38;5;141;48;5;60",
                Ink::Screen => "38;5;84;48;5;17",
                Ink::Clock => "94",
                Ink::Data => "32",
                Ink::Bus => "33",
            };
            if colour && !code.is_empty() {
                out.push_str(&format!("\x1b[{code}m{text}\x1b[0m"));
            } else {
                out.push_str(&text);
            }
        }
        out.push('\n');
    }
    out.push('\n');
    out
}

/// Whether the terminal shows colours; `var` reads the environment. An old
/// Windows console would print the colour codes as text, so there only
/// terminals known to have colours do.
fn colours(windows: bool, var: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty());
    if set("NO_COLOR") || var("TERM").is_some_and(|t| t == "dumb") {
        return false;
    }
    !windows || ["WT_SESSION", "TERM", "TERM_PROGRAM"].into_iter().any(set)
}

/// Print the header if stdout is a terminal (not a file or a pipe).
pub fn print() {
    let mut out = std::io::stdout();
    if out.is_terminal() {
        let colour = colours(cfg!(windows), |n| std::env::var(n).ok());
        // (a terminal closed meanwhile is no reason to stop)
        let _ = out.write_all(terminal(colour).as_bytes());
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_line_up() {
        for chip in CHIP {
            let n: usize = chip.iter().map(|(_, t)| t.chars().count()).sum();
            assert_eq!(n, 14, "{chip:?}");
        }
        for (label, wave, _, name) in LINES {
            assert_eq!(wave.chars().count(), 14, "{wave}");
            assert!(label.len() < 6);
            assert_eq!(14 + 2 + 6 + 14 + 3, NAME_AT);
            assert!(NAME_AT + name.len() < 80);
        }
        let plain = terminal(false);
        assert!(!plain.contains('\x1b'));
        assert!(plain.contains(VERSION));
        assert!(terminal(true).contains("\x1b[32m──┘     └─────\x1b[0m"));
        assert_eq!(lines("hint").len(), 7);
    }

    #[test]
    fn colours_only_where_the_terminal_has_them() {
        let with = |windows, vars: &[(&str, &str)]| {
            colours(windows, |n| {
                vars.iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, v)| v.to_string())
            })
        };
        assert!(with(false, &[("TERM", "xterm-256color")]));
        assert!(!with(false, &[("TERM", "dumb")]));
        assert!(!with(false, &[("NO_COLOR", "1")]));
        assert!(!with(true, &[]));
        assert!(with(true, &[("WT_SESSION", "x")]));
    }
}
