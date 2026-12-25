//! Analysis on loaded signals (P8c): search, glitches, where two signals
//! differ, and markers from a simulation log.

use crate::{Sig, Val, Zs, parse_time};

/// A value counts as true when it is a known non-zero number.
pub fn truthy(v: &Val) -> bool {
    v.as_f64().is_some_and(|n| n != 0.0)
}

/// The next (`forward`) or previous time after/before `t` where `sig`
/// becomes true (search with a derived condition signal).
pub fn next_true(sig: &Sig, t: Zs, forward: bool) -> Option<Zs> {
    let rises = sig.changes.iter().enumerate().filter_map(|(i, (ct, v))| {
        let was = i.checked_sub(1).is_some_and(|j| truthy(&sig.changes[j].1));
        (truthy(v) && !was).then_some(*ct)
    });
    if forward {
        rises.into_iter().find(|ct| *ct > t)
    } else {
        rises.into_iter().take_while(|ct| *ct < t).last()
    }
}

/// Pulses shorter than `shorter_than`: a value that held for less than that
/// before changing again. Repeated equal values count as one.
pub fn glitches(sig: &Sig, shorter_than: Zs) -> Vec<(Zs, Zs)> {
    let mut real: Vec<(Zs, &Val)> = Vec::new();
    for (t, v) in &sig.changes {
        if real.last().is_none_or(|(_, last)| *last != v) {
            real.push((*t, v));
        }
    }
    real.windows(2)
        .skip(1) // the first value starts the trace, it isn't a pulse
        .filter(|w| w[1].0 - w[0].0 < shorter_than)
        .map(|w| (w[0].0, w[1].0))
        .collect()
}

fn same(a: Option<&Val>, b: Option<&Val>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => match (x.as_u128(), y.as_u128()) {
            (Some(p), Some(q)) => p == q,
            _ => match (x, y) {
                (Val::Real(p), Val::Real(q)) => {
                    (p - q).abs() <= 1e-12 * p.abs().max(q.abs()).max(1e-30)
                }
                _ => x == y,
            },
        },
        (None, None) => true,
        _ => false,
    }
}

/// The time ranges in `[0, end]` where `a` and `b` differ (numbers compare
/// by value, so different widths of the same number are equal).
pub fn differences(a: &Sig, b: &Sig, end: Zs) -> Vec<(Zs, Zs)> {
    let mut times: Vec<Zs> = a
        .changes
        .iter()
        .chain(&b.changes)
        .map(|c| c.0)
        .filter(|t| *t <= end)
        .collect();
    times.push(0);
    times.sort_unstable();
    times.dedup();
    let mut out: Vec<(Zs, Zs)> = Vec::new();
    let mut start: Option<Zs> = None;
    for t in times {
        let differ = !same(a.at(t), b.at(t));
        match (differ, start) {
            (true, None) => start = Some(t),
            (false, Some(s)) => {
                out.push((s, t));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, end.max(s)));
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Info,
    Warning,
    Error,
    Fatal,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
            Level::Fatal => "fatal",
        }
    }
}

/// A message from the simulation log at a time.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub time: Zs,
    pub level: Level,
    pub text: String,
}

fn level_of(text: &str) -> Level {
    let l = text.to_ascii_lowercase();
    if l.contains("fatal") {
        Level::Fatal
    } else if l.contains("error")
        || l.contains("assertion failed")
        || l.contains("fail")
    {
        Level::Error
    } else if l.contains("warning") {
        Level::Warning
    } else {
        Level::Info
    }
}

/// `12000` or `12.5ns` at the start of `s`: the time and the rest.
fn lead_time(s: &str, unit: Zs) -> Option<(Zs, &str)> {
    let s = s.trim_start();
    let num_end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '_'))
        .unwrap_or(s.len());
    if num_end == 0 {
        return None;
    }
    let rest = &s[num_end..];
    let unit_text = rest.trim_start();
    let unit_end = unit_text
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(unit_text.len());
    let with_unit = format!("{}{}", &s[..num_end], &unit_text[..unit_end]);
    if unit_end > 0
        && let Ok(t) = parse_time(&with_unit, unit)
    {
        return Some((t, &unit_text[unit_end..]));
    }
    let t = parse_time(&s[..num_end], unit).ok()?;
    Some((t, rest))
}

/// Markers from a log: Verilator's `[12000] %Error: ...` (also `$display`
/// lines that start with `[time]`), UVM's `UVM_ERROR file(1) @ 12000: ...`,
/// and untimed `%Error`/`%Fatal` lines (they get the time before them).
/// Bare times are in trace units (`unit` zs), like `%t` prints them.
pub fn parse_log(text: &str, unit: Zs) -> Vec<Marker> {
    let mut out: Vec<Marker> = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        let timed = l.strip_prefix('[').and_then(|rest| {
            let (t, after) = lead_time(rest, unit)?;
            let after = after.trim_start().strip_prefix(']')?;
            Some((t, after.trim()))
        });
        if let Some((time, msg)) = timed {
            out.push(Marker {
                time,
                level: level_of(msg),
                text: msg.to_string(),
            });
            continue;
        }
        if l.starts_with("UVM_")
            && let Some(at) = l.find(" @ ")
            && let Some((time, _)) =
                lead_time(l[at + 3..].trim_end_matches(':'), unit)
        {
            let lv = match l.split_whitespace().next().unwrap_or("") {
                "UVM_FATAL" => Level::Fatal,
                "UVM_ERROR" => Level::Error,
                "UVM_WARNING" => Level::Warning,
                _ => Level::Info,
            };
            out.push(Marker {
                time,
                level: lv,
                text: l.to_string(),
            });
            continue;
        }
        if (l.starts_with("%Error") || l.starts_with("%Fatal"))
            && let Some(prev) = out.last().map(|m| m.time)
        {
            out.push(Marker {
                time: prev,
                level: level_of(l),
                text: l.to_string(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(name: &str, ch: &[(Zs, &str)]) -> Sig {
        Sig {
            name: name.into(),
            changes: ch
                .iter()
                .map(|(t, v)| (*t, Val::Bits(v.to_string())))
                .collect(),
            linear: false,
        }
    }

    #[test]
    fn search_and_glitches() {
        let s = bits(
            "c",
            &[
                (0, "0"),
                (10, "1"),
                (12, "0"),
                (20, "0"),
                (30, "1"),
                (31, "0"),
            ],
        );
        assert_eq!(next_true(&s, 0, true), Some(10));
        assert_eq!(next_true(&s, 10, true), Some(30));
        assert_eq!(next_true(&s, 30, true), None);
        assert_eq!(next_true(&s, 30, false), Some(10));
        assert_eq!(next_true(&s, 10, false), None);
        assert_eq!(glitches(&s, 3), [(10, 12), (30, 31)]);
        assert_eq!(glitches(&s, 2), [(30, 31)]);
        assert!(glitches(&s, 1).is_empty());
    }

    #[test]
    fn differences_as_ranges() {
        let a = bits("a", &[(0, "0001"), (10, "0010"), (20, "0011")]);
        let b = bits("b", &[(0, "1"), (10, "11"), (15, "10"), (25, "0100")]);
        assert_eq!(differences(&a, &b, 40), [(10, 15), (20, 40)]);
        assert!(differences(&a, &a, 40).is_empty());
    }

    #[test]
    fn log_markers() {
        let log = "\
running build/tb/Vtb
[12000] %Warning: tb.sv:8: tb: warn here q=1
[22000] %Error: tb.sv:9: Assertion failed in tb: bad value q=2
%Error: /x/tb.sv:9: Verilog $stop
[25 ns] note: hello
UVM_ERROR tb.sv(10) @ 30000: reporter [ID] broke
UVM_INFO tb.sv(11) @ 31000: reporter [ID] fine
plain line [5] in the middle
";
        let m = parse_log(log, 1_000_000_000); // 1 ps
        let got: Vec<(Zs, Level)> = m
            .iter()
            .map(|m| (m.time / 1_000_000_000, m.level))
            .collect();
        assert_eq!(
            got,
            [
                (12000, Level::Warning),
                (22000, Level::Error),
                (22000, Level::Error),
                (25000, Level::Info),
                (30000, Level::Error),
                (31000, Level::Info),
            ]
        );
        assert!(m[1].text.starts_with("%Error: tb.sv:9"));
    }
}
