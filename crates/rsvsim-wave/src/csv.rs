//! CSV files as waveforms (P8a/P8e): a time column, then one numeric column
//! per signal, e.g. from `$fwrite` in a testbench or exported from ngspice.
//!
//! The first non-comment line is the header unless its first cell is a
//! number. The delimiter is `,`, `;` or tab (whichever the first line uses
//! most). The time unit comes from the time column's name (`time_ns`,
//! `t(us)`, `time [ps]`) or else from the caller. Every column becomes a
//! `linear` signal of `Val::Real` samples.

use std::{path::Path, sync::Arc};

use crate::{Changes, Sig, Zs, samples::Times};

const UNITS: [(&str, u32); 6] = [
    ("s", 21),
    ("ms", 18),
    ("us", 15),
    ("ns", 12),
    ("ps", 9),
    ("fs", 6),
];

/// Zeptoseconds per unit for `ns`, `us`, ...
pub fn unit_zs(unit: &str) -> Option<Zs> {
    UNITS
        .iter()
        .find(|(u, _)| *u == unit.trim())
        .map(|(_, e)| 10u128.pow(*e))
}

/// A unit named in a column header: `time_ns`, `t(us)`, `time [ps]`.
fn header_unit(name: &str) -> Option<Zs> {
    let n = name.trim().to_lowercase();
    let inner = n
        .rsplit_once(['(', '['])
        .map(|(_, r)| r.trim_end_matches([')', ']']).trim().to_string())
        .or_else(|| n.rsplit_once(['_', ' ']).map(|(_, r)| r.to_string()))?;
    unit_zs(&inner)
}

fn delimiter(line: &str) -> char {
    [',', ';', '\t']
        .into_iter()
        .max_by_key(|d| line.matches(*d).count())
        .unwrap_or(',')
}

/// The cells of a line; a quoted one may hold the delimiter.
fn split(line: &str, d: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == d && !quoted {
            out.push(String::new());
            continue;
        }
        if c == '"' {
            // two in a quoted cell are one
            if !(quoted && chars.next_if_eq(&'"').is_some()) {
                quoted = !quoted;
                continue;
            }
        }
        if let Some(cell) = out.last_mut() {
            cell.push(c);
        }
    }
    for cell in &mut out {
        *cell = cell.trim().to_string();
    }
    out
}

/// Data rows: (line index, cells).
/// A column while it is read: its values, and their times where it has empty
/// cells.
#[derive(Default)]
struct Cells {
    values: Vec<f64>,
    times: Option<Vec<Zs>>,
}

/// Parse CSV text. `default_unit`: zs per time unit when the header names
/// none.
pub fn parse(text: &str, default_unit: Zs) -> Result<Vec<Sig>, String> {
    let mut lines = text.lines().enumerate().filter(|(_, l)| {
        !l.trim().is_empty() && !l.trim_start().starts_with('#')
    });
    let Some((_, first)) = lines.next() else {
        return Err("the CSV file is empty".into());
    };
    let d = delimiter(first);
    let cells = |l: &str| split(l, d);
    let head = cells(first);
    if head.len() < 2 {
        return Err(
            "a CSV waveform needs a time column and at least one signal column"
                .into(),
        );
    }
    let has_header = head[0].parse::<f64>().is_err();
    let (names, unit): (Vec<String>, Zs) = if has_header {
        let unit = header_unit(&head[0]).unwrap_or(default_unit);
        (head[1..].to_vec(), unit)
    } else {
        let names = (1..head.len()).map(|i| format!("col{i}"));
        (names.collect(), default_unit)
    };
    let mut columns: Vec<Cells> =
        names.iter().map(|_| Cells::default()).collect();
    let mut times: Vec<Zs> = Vec::new();
    let data = (!has_header).then_some((0, first)).into_iter().chain(lines);
    for (i, text) in data {
        let (line, row) = (i + 1, cells(text));
        let t: f64 =
            row.first().and_then(|c| c.parse().ok()).ok_or_else(|| {
                format!(
                    "line {line}: the time `{}` is not a number",
                    row.first().map_or("", |s| s.as_str())
                )
            })?;
        if t.is_nan() || t < 0.0 {
            return Err(format!("line {line}: times must be 0 or more"));
        }
        let zs = (t * unit as f64).round() as Zs;
        if times.last().is_some_and(|last| zs < *last) {
            return Err(format!("line {line}: times must not go backwards"));
        }
        for (k, (name, c)) in names.iter().zip(&mut columns).enumerate() {
            let cell = row.get(k + 1).map_or("", String::as_str);
            if cell.is_empty() {
                // from here on it has times of its own
                c.times.get_or_insert_with(|| times.clone());
                continue;
            }
            let v: f64 = cell.parse().map_err(|_| {
                format!(
                    "line {line}: `{cell}` in column {name} is not a number"
                )
            })?;
            c.values.push(v);
            if let Some(own) = &mut c.times {
                own.push(zs);
            }
        }
        times.push(zs);
    }
    let times = Times::from(times);
    let sig = |(name, mut c): (String, Cells)| {
        c.values.shrink_to_fit();
        let times = c.times.map_or_else(|| times.clone(), Times::from);
        Sig {
            name,
            changes: Changes::samples(times, Arc::new(c.values)),
            linear: true,
        }
    };
    Ok(names.into_iter().zip(columns).map(sig).collect())
}

pub fn read(path: &Path, default_unit: Zs) -> Result<Vec<Sig>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    parse(&text, default_unit).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Val;

    const NS: Zs = 1_000_000_000_000;

    #[test]
    fn header_units_and_delimiters() {
        let s = parse(
            "# from ngspice\ntime_us;v(out);i(r1)\n0;0;1e-3\n0.5;1.25;2e-3\n",
            NS,
        )
        .unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].name, "v(out)");
        assert!(s[0].linear);
        assert_eq!(s[0].changes.get(1), Some((500 * NS, Val::Real(1.25))));
        let s = parse("t (ps)\tx\n10\t1\n", NS).unwrap();
        assert_eq!(s[0].changes.time(0), Some(10_000_000_000));
    }

    #[test]
    fn no_header_uses_the_default_unit() {
        let s = parse("0,1\n5,2\n", NS).unwrap();
        assert_eq!(s[0].name, "col1");
        assert_eq!(s[0].changes.time(1), Some(5 * NS));
    }

    #[test]
    fn errors_name_the_line() {
        assert!(
            parse("time,a\n0,1\n1,x\n", NS)
                .unwrap_err()
                .contains("line 3")
        );
        assert!(
            parse("time,a\n5,1\n1,2\n", NS)
                .unwrap_err()
                .contains("backwards")
        );
        assert!(parse("time\n0\n", NS).is_err());
        assert!(parse("", NS).is_err());
    }
}
