//! F1 readable errors: parse Verilator's `%Error` / `%Warning` output into
//! structured diagnostics, with a hint for common mistakes. The CLI renders
//! them with the source line and the column underlined, or as `--json`.

use std::path::PathBuf;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Verilator's code, e.g. `WIDTHTRUNC` (absent for syntax errors).
    pub code: Option<String>,
    pub message: String,
    pub file: Option<PathBuf>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// Width of Verilator's underline (`^~~` is 3).
    pub span: u32,
    /// Extra lines worth keeping (`In instance 'tb'`, other locations).
    pub notes: Vec<String>,
    /// The page that explains the code.
    pub url: Option<String>,
    /// rSVsim's suggestion, for common mistakes.
    pub hint: Option<String>,
}

/// Split `file:line:col: message` (or `file:line: message`). Windows drive
/// letters (`C:\x.sv:3:1: m`) work because the numbers are looked for first.
fn split_location(
    rest: &str,
) -> (Option<PathBuf>, Option<u32>, Option<u32>, String) {
    let bytes = rest.as_bytes();
    let mut i = 0;
    while let Some(off) = rest[i..].find(':') {
        let colon = i + off;
        // digits after this colon?
        let digits: String = rest[colon + 1..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !digits.is_empty() && colon > 0 {
            let after_line = colon + 1 + digits.len();
            let line = digits.parse().ok();
            if bytes.get(after_line) == Some(&b':') {
                let cdigits: String = rest[after_line + 1..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                let after_col = after_line + 1 + cdigits.len();
                if !cdigits.is_empty() && rest[after_col..].starts_with(": ") {
                    return (
                        Some(PathBuf::from(&rest[..colon])),
                        line,
                        cdigits.parse().ok(),
                        rest[after_col + 2..].to_string(),
                    );
                }
                if rest[after_line..].starts_with(": ") {
                    return (
                        Some(PathBuf::from(&rest[..colon])),
                        line,
                        None,
                        rest[after_line + 2..].to_string(),
                    );
                }
            }
        }
        i = colon + 1;
    }
    (None, None, None, rest.to_string())
}

/// Parse everything Verilator printed.
pub fn parse_verilator(output: &str) -> Vec<Diagnostic> {
    let mut out: Vec<Diagnostic> = Vec::new();
    let mut skipping_list = false;
    for raw in output.lines() {
        let line = raw.trim_end();
        let (severity, after) = if let Some(r) = line.strip_prefix("%Error") {
            (Severity::Error, r)
        } else if let Some(r) = line.strip_prefix("%Warning") {
            (Severity::Warning, r)
        } else {
            if let Some(d) = out.last_mut() {
                continuation(d, line, &mut skipping_list);
            }
            continue;
        };
        skipping_list = false;
        let (code, rest) = match after.strip_prefix('-') {
            Some(r) => match r.split_once(": ") {
                Some((c, m)) => (Some(c.to_string()), m),
                None => (Some(r.trim_end_matches(':').to_string()), ""),
            },
            None => (None, after.strip_prefix(": ").unwrap_or(after)),
        };
        if code.is_none()
            && (rest.starts_with("Exiting due to")
                || rest.starts_with("Command Failed"))
        {
            continue;
        }
        let (file, line_no, column, message) = split_location(rest);
        let mut d = Diagnostic {
            severity,
            code,
            message,
            file,
            line: line_no,
            column,
            span: 1,
            notes: Vec::new(),
            url: None,
            hint: None,
        };
        d.hint = hint(&d);
        out.push(d);
    }
    out
}

fn continuation(d: &mut Diagnostic, line: &str, skipping_list: &mut bool) {
    let t = line.trim_start();
    // source snippet: "    5 |   b = ;" and "      |       ^~~"
    if let Some((left, right)) = t.split_once('|')
        && left.trim().chars().all(|c| c.is_ascii_digit())
    {
        if left.trim().is_empty() {
            let marks = right.trim();
            if marks.starts_with('^') {
                d.span = marks
                    .chars()
                    .take_while(|c| *c == '^' || *c == '~')
                    .count()
                    .max(1) as u32;
            }
        }
        return;
    }
    let t = t.strip_prefix(": ").unwrap_or(t);
    if let Some(n) = t.strip_prefix("... ") {
        *skipping_list = false;
        if let Some(url) = n
            .strip_prefix("For warning description see ")
            .or_else(|| n.strip_prefix("For error description see "))
        {
            d.url = Some(url.trim().to_string());
        } else if n.starts_with("Looked in:") {
            *skipping_list = true;
        } else if n.starts_with("See the manual")
            || n.starts_with("Use \"/* verilator lint_off")
            || n.starts_with("With current working directory")
        {
        } else {
            d.notes
                .push(n.strip_prefix("note: ").unwrap_or(n).to_string());
        }
        return;
    }
    if *skipping_list || t.is_empty() {
        return;
    }
    // another location: "file:6:13: ... Location of variable process write"
    let (file, l, c, msg) = split_location(t);
    if let (Some(f), Some(l)) = (file, l) {
        let msg = msg.trim_start_matches("... ");
        let col = c.map_or(String::new(), |c| format!(":{c}"));
        d.notes.push(format!("{msg} ({}:{l}{col})", f.display()));
    }
}

/// rSVsim's hint for common mistakes.
pub fn hint(d: &Diagnostic) -> Option<String> {
    let m = d.message.as_str();
    let code = d.code.as_deref().unwrap_or("");
    let h = if m.starts_with("syntax error") {
        "check this line and the one before it for a missing `;`, `end`, `)` or a misspelt keyword"
    } else if m.starts_with("Cannot find file containing module") {
        "add the file that declares this module to `sources` in rsvsim.toml (or name it on the command line)"
    } else if m.starts_with("Cannot find include file") {
        "add the folder that holds this file to `include_dirs` in rsvsim.toml"
    } else {
        match code {
            "NEEDTIMINGOPT" | "STMTDLY" => {
                "delays need timing support: set `[build] timing = true` in rsvsim.toml (the default)"
            }
            "TIMESCALEMOD" => "give every file a `timescale (or none of them)",
            "WIDTHTRUNC" | "WIDTHEXPAND" | "WIDTH" => {
                "the two sides have different widths: size the constant (e.g. 4'd3) or slice the signal"
            }
            "PROCASSINIT" => {
                "drop the initial value and set it in a reset or initial block, or use a 2-state type (bit, int) that starts at 0"
            }
            "MULTIDRIVEN" => {
                "this signal is assigned in more than one always block; drive it from one place"
            }
            "BLKSEQ" => "use non-blocking `<=` in clocked always blocks",
            "LATCH" | "NOLATCH" => {
                "assign the signal on every path (add a default) to avoid a latch"
            }
            "CASEINCOMPLETE" => "add a `default:` item",
            "UNUSEDSIGNAL" | "UNUSEDPARAM" | "UNUSEDGENVAR" | "UNDRIVEN"
            | "DECLFILENAME" | "EOFNEWLINE" => {
                return Some(format!(
                    "style warning; to silence it add \"-Wno-{code}\" to `[build] verilator_flags`"
                ));
            }
            _ => return None,
        }
    };
    Some(h.to_string())
}

/// Counts of (errors, warnings).
pub fn counts(diags: &[Diagnostic]) -> (usize, usize) {
    let e = diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    (e, diags.len() - e)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Recorded from Verilator 5.054 --lint-only -Wall.
    const SEM: &str = r#"%Warning-DECLFILENAME: sem.sv:1:8: Filename 'sem' does not match MODULE name: 'tb'
    1 | module tb;
      |        ^~
                       ... For warning description see https://verilator.org/warn/DECLFILENAME?v=5.054
                       ... Use "/* verilator lint_off DECLFILENAME */" and lint_on around source to disable this message.
%Error-MODMISSING: sem.sv:4:3: Cannot find file containing module: 'sub'
    4 |   sub u();
      |   ^~~
                   ... For error description see https://verilator.org/warn/MODMISSING?v=5.054
                   ... This may be because there's no search path specified with -I<dir>.
                   ... Looked in:
                        sub
                        sub.v
                   ... With current working directory '/tmp/x'
%Warning-WIDTHTRUNC: sem.sv:5:13: Operator ASSIGN expects 4 bits on the Assign RHS, but Assign RHS's VARREF 'w' generates 8 bits.
                                : ... note: In instance 'tb'
    5 |   initial a = w;
      |             ^
%Error: Exiting due to 1 error(s), 2 warning(s)
"#;

    #[test]
    fn parses_recorded_output() {
        let d = parse_verilator(SEM);
        assert_eq!(d.len(), 3);
        assert_eq!(counts(&d), (1, 2));
        let m = &d[1];
        assert_eq!(m.severity, Severity::Error);
        assert_eq!(m.code.as_deref(), Some("MODMISSING"));
        assert_eq!(m.file, Some(PathBuf::from("sem.sv")));
        assert_eq!((m.line, m.column, m.span), (Some(4), Some(3), 3));
        assert_eq!(m.message, "Cannot find file containing module: 'sub'");
        assert_eq!(
            m.url.as_deref(),
            Some("https://verilator.org/warn/MODMISSING?v=5.054")
        );
        assert_eq!(
            m.notes,
            [
                "This may be because there's no search path specified with -I<dir>."
            ]
        );
        assert!(m.hint.as_deref().unwrap().contains("sources"));
        assert_eq!(d[0].span, 2);
        assert!(d[0].hint.as_deref().unwrap().contains("-Wno-DECLFILENAME"));
        assert_eq!(d[2].notes, ["In instance 'tb'"]);
        assert!(d[2].hint.as_deref().unwrap().contains("widths"));
    }

    #[test]
    fn syntax_error_and_other_locations() {
        let d = parse_verilator(
            "%Error: syn.sv:5:9: syntax error, unexpected ';', expecting IDENTIFIER-for-type\n    5 |     b = ;\n      |         ^\n        ... See the manual at https://x for more assistance.\n%Error: Exiting due to 1 error(s)\n",
        );
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].code, None);
        assert_eq!((d[0].line, d[0].column), (Some(5), Some(9)));
        assert!(d[0].notes.is_empty());
        assert!(d[0].hint.is_some());

        let d = parse_verilator(
            "%Warning-PROCASSINIT: t.sv:4:15: Procedural assignment\n                      t.sv:6:13: ... Location of variable process write\n",
        );
        assert_eq!(
            d[0].notes,
            ["Location of variable process write (t.sv:6:13)"]
        );
    }

    #[test]
    fn locations() {
        assert_eq!(
            split_location("C:\\w\\a.sv:3:7: msg: x"),
            (
                Some(PathBuf::from("C:\\w\\a.sv")),
                Some(3),
                Some(7),
                "msg: x".into()
            )
        );
        assert_eq!(
            split_location("a.sv:12: msg"),
            (Some(PathBuf::from("a.sv")), Some(12), None, "msg".into())
        );
        assert_eq!(
            split_location("Cannot find: 'x'"),
            (None, None, None, "Cannot find: 'x'".into())
        );
        let d = parse_verilator(
            "%Error: Specified --top-module 'x' was not found in design.\n",
        );
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].file, None);
    }
}
