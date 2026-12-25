//! Verilator's `coverage.dat` (`SystemC::Coverage-3`): parsing and a summary
//! per coverage type and per file (`rsvsim cov`, P5).
//!
//! Each point is a line `C '<fields>' <count>`, where the fields are
//! `\x01<key>\x02<value>` pairs: `f` file, `l` line, `t` type (`line`,
//! `branch`, `toggle`, `expr`, `user`), `o` what the point is (`block`, `if`,
//! `value[3]:0->1`), `h` the instance.

use std::collections::BTreeMap;

use serde::Serialize;

/// One coverage point.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Point {
    pub file: String,
    pub line: u32,
    pub kind: String,
    pub what: String,
    pub instance: String,
    pub count: u64,
}

/// Parse `coverage.dat`. Lines that aren't points (the header, comments)
/// are skipped; a malformed point is an error with its line number.
pub fn parse(text: &str) -> Result<Vec<Point>, String> {
    let mut points = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let Some(rest) = line.strip_prefix("C '") else {
            continue;
        };
        let bad =
            || format!("coverage file line {}: not a coverage point", i + 1);
        let end = rest.rfind('\'').ok_or_else(bad)?;
        let count = rest[end + 1..].trim().parse::<u64>().map_err(|_| bad())?;
        let mut p = Point {
            file: String::new(),
            line: 0,
            kind: String::new(),
            what: String::new(),
            instance: String::new(),
            count,
        };
        for field in rest[..end].split('\x01').filter(|f| !f.is_empty()) {
            let (k, v) = field.split_once('\x02').ok_or_else(bad)?;
            match k {
                "f" => p.file = v.to_string(),
                "l" => p.line = v.parse().unwrap_or(0),
                "t" => p.kind = v.to_string(),
                "o" => p.what = v.to_string(),
                "h" => p.instance = v.to_string(),
                _ => {}
            }
        }
        if p.kind.is_empty() {
            // older files only have `page` (`v_line/top`)
            p.kind = "user".into();
        }
        points.push(p);
    }
    Ok(points)
}

/// Covered and total points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub covered: usize,
    pub total: usize,
}

impl Tally {
    fn add(&mut self, hit: bool) {
        self.total += 1;
        if hit {
            self.covered += 1;
        }
    }

    /// Percent covered (100 when there are no points).
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            100.0
        } else {
            100.0 * self.covered as f64 / self.total as f64
        }
    }
}

/// Totals per type and per file, and the points never hit.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Summary {
    pub total: Tally,
    pub by_kind: BTreeMap<String, Tally>,
    pub by_file: BTreeMap<String, BTreeMap<String, Tally>>,
    /// Never hit, sorted: statements and branches first (most telling),
    /// then expressions, then toggles; by file and line within each.
    pub uncovered: Vec<Point>,
}

/// Coverage types in report order.
pub const KINDS: [&str; 5] = ["line", "branch", "expr", "toggle", "user"];

fn kind_rank(kind: &str) -> usize {
    KINDS.iter().position(|k| *k == kind).unwrap_or(KINDS.len())
}

/// Points with the same file, line, type and description (one per instance)
/// count once: covered when any instance hit it.
pub fn summarize(points: &[Point]) -> Summary {
    let mut merged: BTreeMap<(String, u32, String, String), (u64, &Point)> =
        BTreeMap::new();
    for p in points {
        let key = (p.file.clone(), p.line, p.kind.clone(), p.what.clone());
        let e = merged.entry(key).or_insert((0, p));
        e.0 += p.count;
    }
    let mut s = Summary::default();
    for (count, p) in merged.values() {
        let hit = *count > 0;
        s.total.add(hit);
        s.by_kind.entry(p.kind.clone()).or_default().add(hit);
        s.by_file
            .entry(p.file.clone())
            .or_default()
            .entry(p.kind.clone())
            .or_default()
            .add(hit);
        if !hit {
            s.uncovered.push((*p).clone());
        }
    }
    s.uncovered.sort_by(|a, b| {
        (kind_rank(&a.kind), &a.file, a.line, &a.what).cmp(&(
            kind_rank(&b.kind),
            &b.file,
            b.line,
            &b.what,
        ))
    });
    s
}

/// An uncovered point for display; the toggles of one signal are merged
/// (`value: 0->1 never on bits 4-7; 1->0 never on bits 3-7`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Uncovered {
    pub file: String,
    pub line: u32,
    pub kind: String,
    pub what: String,
    pub instance: String,
}

/// `signal[3]:0->1` → (`signal`, Some(3), `0->1`).
fn split_toggle(what: &str) -> Option<(&str, Option<u32>, &str)> {
    let (sig, dir) = what.rsplit_once(':')?;
    match sig.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
        Some((base, bit)) => match bit.parse() {
            Ok(n) => Some((base, Some(n), dir)),
            Err(_) => Some((sig, None, dir)),
        },
        None => Some((sig, None, dir)),
    }
}

/// `[3, 4, 5, 7]` → `3-5,7`.
fn ranges(bits: &[u32]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < bits.len() {
        let mut j = i;
        while j + 1 < bits.len() && bits[j + 1] == bits[j] + 1 {
            j += 1;
        }
        out.push(if i == j {
            bits[i].to_string()
        } else {
            format!("{}-{}", bits[i], bits[j])
        });
        i = j + 1;
    }
    out.join(",")
}

/// (file, line, instance, signal)
type ToggleKey = (String, u32, String, String);

/// `summary.uncovered` for people: toggles grouped per signal, in the same
/// order (statements and branches first).
pub fn uncovered_for_display(s: &Summary) -> Vec<Uncovered> {
    let mut out: Vec<Uncovered> = Vec::new();
    // (file, line, instance, signal) -> direction -> bits
    let mut toggles: BTreeMap<ToggleKey, BTreeMap<String, Vec<u32>>> =
        BTreeMap::new();
    let mut order: Vec<ToggleKey> = Vec::new();
    for p in &s.uncovered {
        match (p.kind.as_str(), split_toggle(&p.what)) {
            ("toggle", Some((sig, bit, dir))) => {
                let key = (
                    p.file.clone(),
                    p.line,
                    p.instance.clone(),
                    sig.to_string(),
                );
                if !toggles.contains_key(&key) {
                    order.push(key.clone());
                }
                let bits = toggles
                    .entry(key)
                    .or_default()
                    .entry(dir.to_string())
                    .or_default();
                if let Some(b) = bit {
                    bits.push(b);
                }
            }
            _ => out.push(Uncovered {
                file: p.file.clone(),
                line: p.line,
                kind: p.kind.clone(),
                what: p.what.clone(),
                instance: p.instance.clone(),
            }),
        }
    }
    for key in order {
        let dirs = &toggles[&key];
        let parts: Vec<String> = dirs
            .iter()
            .map(|(dir, bits)| {
                let mut bits = bits.clone();
                bits.sort_unstable();
                bits.dedup();
                if bits.is_empty() {
                    format!("{dir} never")
                } else {
                    format!(
                        "{dir} never on bit{} {}",
                        if bits.len() == 1 { "" } else { "s" },
                        ranges(&bits)
                    )
                }
            })
            .collect();
        let (file, line, instance, sig) = key;
        out.push(Uncovered {
            file,
            line,
            kind: "toggle".into(),
            what: format!("{sig}: {}", parts.join("; ")),
            instance,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(
        file: &str,
        line: u32,
        t: &str,
        o: &str,
        h: &str,
        n: u64,
    ) -> String {
        format!(
            "C '\x01f\x02{file}\x01l\x02{line}\x01n\x023\x01t\x02{t}\x01page\x02v_{t}/m\x01o\x02{o}\x01h\x02{h}' {n}\n"
        )
    }

    #[test]
    fn parses_and_summarizes() {
        let mut text = String::from("# SystemC::Coverage-3\n");
        text += &point("rtl/c.sv", 8, "line", "block", "tb.dut", 11);
        text += &point("rtl/c.sv", 9, "branch", "if", "tb.dut", 1);
        text += &point("rtl/c.sv", 9, "branch", "else", "tb.dut", 0);
        text += &point("rtl/c.sv", 6, "toggle", "value[3]:1->0", "tb.dut", 0);
        // the same point in two instances: covered by the second
        text += &point("rtl/c.sv", 6, "toggle", "value[0]:0->1", "tb.a", 0);
        text += &point("rtl/c.sv", 6, "toggle", "value[0]:0->1", "tb.b", 2);
        text += &point("tb/tb.sv", 12, "line", "block", "tb", 1);
        let points = parse(&text).unwrap();
        assert_eq!(points.len(), 7);
        assert_eq!(points[3].what, "value[3]:1->0");
        assert_eq!(points[0].count, 11);

        let s = summarize(&points);
        assert_eq!(
            s.total,
            Tally {
                covered: 4,
                total: 6
            }
        );
        assert_eq!(
            s.by_kind["toggle"],
            Tally {
                covered: 1,
                total: 2
            }
        );
        assert_eq!(
            s.by_file["rtl/c.sv"]["branch"],
            Tally {
                covered: 1,
                total: 2
            }
        );
        assert_eq!(
            s.by_file["tb/tb.sv"]["line"],
            Tally {
                covered: 1,
                total: 1
            }
        );
        // the branch comes before the toggle
        let u: Vec<&str> =
            s.uncovered.iter().map(|p| p.what.as_str()).collect();
        assert_eq!(u, ["else", "value[3]:1->0"]);
        assert!((s.total.percent() - 66.666).abs() < 0.01);
    }

    #[test]
    fn toggles_are_grouped_per_signal() {
        let mut text = String::new();
        for bit in [3, 4, 5, 7] {
            text += &point(
                "c.sv",
                6,
                "toggle",
                &format!("value[{bit}]:1->0"),
                "tb.dut",
                0,
            );
        }
        text += &point("c.sv", 6, "toggle", "value[6]:0->1", "tb.dut", 0);
        text += &point("c.sv", 5, "toggle", "reset:0->1", "tb.dut", 0);
        text += &point("c.sv", 9, "branch", "else", "tb.dut", 0);
        let s = summarize(&parse(&text).unwrap());
        let u: Vec<String> = uncovered_for_display(&s)
            .iter()
            .map(|u| format!("{}:{} {}", u.line, u.kind, u.what))
            .collect();
        assert_eq!(
            u,
            [
                "9:branch else",
                "5:toggle reset: 0->1 never",
                "6:toggle value: 0->1 never on bit 6; 1->0 never on bits 3-5,7"
            ]
        );
    }

    #[test]
    fn bad_points_are_errors() {
        assert!(parse("C 'broken\n").is_err());
        assert!(parse("C '\x01f\x02a.sv' many\n").is_err());
        assert!(parse("# just a header\n").unwrap().is_empty());
        assert_eq!(Tally::default().percent(), 100.0);
    }
}
