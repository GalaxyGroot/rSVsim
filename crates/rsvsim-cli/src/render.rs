//! F1: show Verilator diagnostics with the source line and the column
//! underlined, a hint for common mistakes, and colour on a terminal.

use std::{
    fs,
    io::IsTerminal,
    path::{Path, PathBuf},
};

use rsvsim_toolchain::diag::{Diagnostic, Severity};

pub struct Style {
    color: bool,
}

impl Style {
    /// Colour when stderr is a terminal and `NO_COLOR` is unset.
    pub fn stderr() -> Self {
        Style {
            color: std::io::stderr().is_terminal()
                && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    #[cfg(test)]
    pub fn plain() -> Self {
        Style { color: false }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
}

/// Show `file` relative to `base` when it is inside it.
pub fn display_path(file: &Path, base: &Path) -> String {
    let rel = file.strip_prefix(base).unwrap_or(file);
    rel.to_string_lossy().into_owned()
}

fn source_line(file: &Path, base: &Path, line: u32) -> Option<String> {
    let path: PathBuf = if file.is_absolute() {
        file.to_path_buf()
    } else {
        base.join(file)
    };
    let text = fs::read_to_string(path).ok()?;
    text.lines()
        .nth(line.checked_sub(1)? as usize)
        .map(|l| l.replace('\t', " "))
}

/// Render one diagnostic. `base` is the folder Verilator ran in (for
/// reading the source and shortening paths).
pub fn render(d: &Diagnostic, base: &Path, style: &Style) -> String {
    let (label, color) = match d.severity {
        Severity::Error => ("error", "1;31"),
        Severity::Warning => ("warning", "1;33"),
    };
    let head = match &d.code {
        Some(c) => format!("{label}[{c}]"),
        None => label.to_string(),
    };
    let mut s = format!(
        "{}{}\n",
        style.paint(color, &head),
        style.paint("1", &format!(": {}", d.message))
    );
    let blue = |t: &str| style.paint("1;34", t);
    let mut gutter = 1;
    if let (Some(file), Some(line)) = (&d.file, d.line) {
        let col = d.column.map_or(String::new(), |c| format!(":{c}"));
        let num = line.to_string();
        gutter = num.len();
        let pad = " ".repeat(gutter);
        s.push_str(&format!(
            "{pad}{} {}:{line}{col}\n",
            blue("-->"),
            display_path(file, base)
        ));
        if let Some(src) = source_line(file, base, line) {
            s.push_str(&format!("{pad} {}\n", blue("|")));
            s.push_str(&format!("{} {} {src}\n", blue(&num), blue("|")));
            if let Some(c) = d.column.filter(|c| *c > 0) {
                let marks = format!(
                    "^{}",
                    "~".repeat(d.span.saturating_sub(1) as usize)
                );
                s.push_str(&format!(
                    "{pad} {} {}{}\n",
                    blue("|"),
                    " ".repeat(c as usize - 1),
                    style.paint(color, &marks)
                ));
            }
        }
    }
    let pad = " ".repeat(gutter);
    let prefix = format!("{}{}", base.display(), std::path::MAIN_SEPARATOR);
    for n in &d.notes {
        let n = n.replace(&prefix, "");
        s.push_str(&format!("{pad} {} note: {n}\n", blue("=")));
    }
    if let Some(h) = &d.hint {
        s.push_str(&format!(
            "{pad} {} {}: {h}\n",
            blue("="),
            style.paint("1;32", "hint")
        ));
    }
    if let Some(u) = &d.url {
        s.push_str(&format!("{pad} {} see: {u}\n", blue("=")));
    }
    s
}

/// Render a list, with a blank line between items.
pub fn render_all(diags: &[Diagnostic], base: &Path, style: &Style) -> String {
    diags
        .iter()
        .map(|d| render(d, base, style))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsvsim_toolchain::diag::parse_verilator;

    #[test]
    fn renders_source_line_with_column_marked() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("tb.sv"),
            "module tb;\n  initial begin\n    b = ;\n  end\nendmodule\n",
        )
        .unwrap();
        let diags = parse_verilator(
            "%Error: tb.sv:3:9: syntax error, unexpected ';'\n    3 |     b = ;\n      |         ^\n",
        );
        let out = render(&diags[0], d.path(), &Style::plain());
        let want = "\
error: syntax error, unexpected ';'
 --> tb.sv:3:9
  |
3 |     b = ;
  |         ^
";
        assert!(out.starts_with(want), "{out}");
        assert!(out.contains(" = hint: "), "{out}");
    }

    #[test]
    fn missing_source_and_span() {
        let diags = parse_verilator(
            "%Warning-WIDTHTRUNC: /nope/x.sv:12:5: too wide\n   12 | x\n      |     ^~~~\n",
        );
        let out = render(&diags[0], Path::new("/"), &Style::plain());
        assert!(
            out.starts_with(
                "warning[WIDTHTRUNC]: too wide\n  --> nope/x.sv:12:5\n"
            ),
            "{out}"
        );
        assert!(!out.contains(" | "), "no source line expected: {out}");
        assert_eq!(diags[0].span, 4);
    }
}
