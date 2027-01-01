//! Writing signals as data: CSV tables, and ngspice sources (PWL) that play
//! a waveform back in another circuit.

use std::{collections::HashMap, fmt::Write};

use crate::{
    Sig, Val, Zs,
    measure::seconds,
    plot::unit_of,
    xy::{Series, XyPlot},
};

/// More rows than this are refused (a wrong `--step` fills the disk).
const MOST_ROWS: u128 = 20_000_000;

/// The kind of data file a name asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Csv,
    Pwl,
}

impl Format {
    pub fn of(ext: &str) -> Option<Format> {
        match ext.to_ascii_lowercase().as_str() {
            "csv" => Some(Format::Csv),
            "pwl" | "cir" | "inc" | "sp" | "spice" | "lib" => Some(Format::Pwl),
            _ => None,
        }
    }
}

/// The shortest text that reads back as the same number.
fn num(v: f64) -> String {
    if v == 0.0 {
        "0".into()
    } else if (1e-3..1e7).contains(&v.abs()) {
        format!("{v}")
    } else {
        format!("{v:e}")
    }
}

/// A CSV cell, quoted if it must be.
fn cell(text: &str) -> String {
    if text.contains([',', '"', ';', '\n', '\r', '\t']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.into()
    }
}

fn known(v: &Val) -> Option<f64> {
    v.as_f64().filter(|y| y.is_finite())
}

/// A continuous signal just before and just after `t`.
fn sides(s: &Sig, t: Zs) -> (Option<f64>, Option<f64>) {
    let at = |i: usize| s.changes.get(i).and_then(|c| known(&c.1));
    let first = s.changes.partition_point(|c| c.0 < t);
    let after = s.changes.partition_point(|c| c.0 <= t);
    if after > first {
        return (at(first), at(after - 1));
    }
    let Some((i, (b, _))) = first
        .checked_sub(1)
        .zip(s.changes.get(first))
        .filter(|_| s.linear)
    else {
        return (None, None); // outside the samples
    };
    let v = s.changes.get(i).map(|c| c.0).zip(at(i).zip(at(first))).map(
        |(a, (ya, yb))| {
            ya + (yb - ya) * ((t - a) as f64 / (b - a).max(1) as f64)
        },
    );
    (v, v)
}

/// What a digital signal has in a cell: a number, nothing when unknown.
fn step_cell(s: &Sig, t: Zs) -> String {
    match s.at(t) {
        Some(Val::Text(x)) => cell(x),
        Some(v) => match v.as_u128() {
            Some(n) => n.to_string(),
            None => known(v).map_or_else(String::new, num),
        },
        None => String::new(),
    }
}

/// A table of `sigs` from `from` to `to`: a row at every change or sample,
/// or every `step`.
pub fn csv(
    sigs: &[Sig],
    (from, to): (Zs, Zs),
    step: Option<Zs>,
) -> Result<String, String> {
    if sigs.is_empty() {
        return Err("no signals to write".into());
    }
    let times: Vec<Zs> = match step {
        Some(0) => return Err("the step must be more than 0".into()),
        Some(step) => {
            let n = to.saturating_sub(from) / step;
            if n >= MOST_ROWS {
                return Err(format!(
                    "{n} rows are too many: use a longer step"
                ));
            }
            (0..=n).map(|k| from + k * step).collect()
        }
        None => {
            let mut t: Vec<Zs> = sigs
                .iter()
                .flat_map(|s| &s.changes)
                .map(|c| c.0)
                .filter(|t| *t >= from && *t <= to)
                .collect();
            t.extend([from, to]);
            t.sort_unstable();
            t.dedup();
            t
        }
    };
    let mut out = String::from("time_s");
    for s in sigs {
        out.push(',');
        out.push_str(&cell(&s.name));
    }
    out.push('\n');
    for t in times {
        let pairs: Vec<_> = sigs
            .iter()
            .map(|s| if s.linear { sides(s, t) } else { (None, None) })
            .collect();
        // a jump has a row for each side
        let jump = step.is_none() && pairs.iter().any(|p| p.0 != p.1);
        for before in [true, false] {
            if before && !jump {
                continue;
            }
            out.push_str(&num(seconds(t)));
            for (s, p) in sigs.iter().zip(&pairs) {
                out.push(',');
                if s.linear {
                    let v = if before { p.0 } else { p.1 };
                    out.push_str(&v.map_or_else(String::new, num));
                } else {
                    out.push_str(&step_cell(s, t));
                }
            }
            out.push('\n');
        }
    }
    Ok(out)
}

/// A table of DC or AC curves. The curves of a nested sweep follow each
/// other; the first column tells which one it is.
pub fn sweep_csv(
    plot: &XyPlot,
    series: &[Series],
    range: Option<(f64, f64)>,
) -> Result<String, String> {
    let Some(first) = series.first() else {
        return Err("no signals to write".into());
    };
    let nested = first.curves.iter().any(|c| c.label.is_some());
    let head = |name: &str, unit: &str| {
        cell(&if unit.is_empty() {
            name.to_string()
        } else {
            format!("{name} ({unit})")
        })
    };
    let mut out = String::new();
    if nested {
        out.push_str("curve,");
    }
    out.push_str(&head(&plot.x_name, &plot.x_unit));
    for s in series {
        out.push(',');
        out.push_str(&head(&s.name, &s.unit));
    }
    out.push('\n');
    for (k, c) in first.curves.iter().enumerate() {
        let columns: Vec<HashMap<u64, f64>> = series
            .iter()
            .map(|s| {
                let points = s.curves.get(k).map(|c| c.points.as_slice());
                points
                    .unwrap_or_default()
                    .iter()
                    .map(|p| (p.0.to_bits(), p.1))
                    .collect()
            })
            .collect();
        for (x, _) in &c.points {
            if range.is_some_and(|(lo, hi)| {
                let near = 1e-9 * lo.abs().max(hi.abs());
                *x < lo - near || *x > hi + near
            }) {
                continue;
            }
            if nested {
                out.push_str(&cell(c.label.as_deref().unwrap_or("")));
                out.push(',');
            }
            out.push_str(&num(*x));
            for col in &columns {
                out.push(',');
                if let Some(y) = col.get(&x.to_bits()).filter(|y| y.is_finite())
                {
                    out.push_str(&num(*y));
                }
            }
            out.push('\n');
        }
    }
    Ok(out)
}

/// How digital signals become voltages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    pub low: f64,
    pub high: f64,
    /// The rise and fall time.
    pub edge: Zs,
}

impl Default for Levels {
    fn default() -> Self {
        Levels {
            low: 0.0,
            high: 1.0,
            edge: 100_000_000_000, // 100 ps
        }
    }
}

/// The corners of a wave that changes in steps; each step takes `edge`, or
/// half the time to the next one if that is shorter.
fn ramps(steps: &[(Zs, f64)], to: Zs, edge: Zs) -> Vec<(Zs, f64)> {
    let mut out: Vec<(Zs, f64)> = Vec::new();
    for (k, (t, y)) in steps.iter().enumerate() {
        match out.last().copied() {
            None => out.push((*t, *y)),
            Some((_, old)) if old == *y => {}
            Some((_, old)) => {
                let next = steps.get(k + 1).map_or(Zs::MAX, |n| n.0);
                let e = edge.min(next.saturating_sub(*t) / 2).max(1);
                out.push((*t, old));
                out.push((t + e, *y));
            }
        }
    }
    if let Some((t, y)) = out.last().copied()
        && t < to
    {
        out.push((to, y));
    }
    out
}

/// The corners of a continuous signal, a jump as a short ramp.
fn corners(s: &Sig, (from, to): (Zs, Zs), edge: Zs) -> Vec<(Zs, f64)> {
    let mut raw: Vec<(Zs, f64)> = Vec::new();
    raw.extend(sides(s, from).1.map(|y| (from, y)));
    raw.extend(
        s.changes
            .iter()
            .filter(|c| c.0 > from && c.0 < to)
            .filter_map(|c| Some((c.0, known(&c.1)?))),
    );
    raw.extend(sides(s, to).0.map(|y| (to, y)));
    let mut out: Vec<(Zs, f64)> = Vec::new();
    for (k, (t, y)) in raw.iter().enumerate() {
        match out.last() {
            Some(l) if l.0 >= *t => {
                let next = raw
                    .iter()
                    .skip(k + 1)
                    .map(|n| n.0)
                    .find(|n| n > t)
                    .unwrap_or(t + 2 * edge);
                let e = edge.min((next - t) / 2).max(1);
                // of several values at one time the last one counts
                if l.0 > *t {
                    out.pop();
                }
                out.push((t + e, *y));
            }
            _ => out.push((*t, *y)),
        }
    }
    out
}

/// A name for a node: the letters and digits of `v(x1.out)`, `tb.dut.q`.
fn node(name: &str) -> String {
    let inner = name
        .split_once('(')
        .filter(|(f, _)| f.len() <= 2)
        .and_then(|(_, r)| r.strip_suffix(')'))
        .unwrap_or(name);
    let mut out = String::new();
    for c in inner.trim_start_matches("TOP.").chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_');
    if out.is_empty() {
        "x".into()
    } else {
        out.into()
    }
}

/// ngspice sources that play `sigs` back: one for each signal, and one for
/// each bit of a bus. Time 0 is `from`. Second: what to tell the user.
pub fn pwl(
    sigs: &[Sig],
    (from, to): (Zs, Zs),
    levels: Levels,
) -> Result<(String, Vec<String>), String> {
    if to <= from {
        return Err("the time range is empty".into());
    }
    let mut notes = Vec::new();
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut out = String::from(
        "* Sources from rsvsim: add this file to a netlist with .include.\n\
         * Each one drives the node it names; change the node as needed.\n",
    );
    let mut add = |name: &str, about: &str, unit: &str, p: &[(Zs, f64)]| {
        let mut n = node(name);
        let k = used.entry(n.clone()).or_default();
        *k += 1;
        if *k > 1 {
            n = format!("{n}_{k}");
        }
        let kind = if unit == "A" { 'I' } else { 'V' };
        let _ = write!(out, "\n* {about}\n{kind}_{n} {n} 0 PWL(");
        for (t, y) in p {
            // one pair a line keeps lines short and files easy to compare
            let t = seconds(t.saturating_sub(from));
            let _ = write!(out, "\n+ {} {}", num(t), num(*y));
        }
        out.push_str(")\n");
    };
    let mut any = false;
    for s in sigs {
        let unit = unit_of(&s.name);
        let real = s.changes.iter().any(|c| matches!(c.1, Val::Real(_)));
        if s.linear || real {
            let p = if s.linear {
                corners(s, (from, to), levels.edge)
            } else {
                let start = s.at(from).and_then(known).map(|y| (from, y));
                let steps: Vec<(Zs, f64)> = start
                    .into_iter()
                    .chain(
                        s.changes
                            .iter()
                            .filter(|c| c.0 > from && c.0 < to)
                            .filter_map(|c| Some((c.0, known(&c.1)?))),
                    )
                    .collect();
                ramps(&steps, to, levels.edge)
            };
            if p.is_empty() {
                notes.push(format!("{}: no values in this range", s.name));
                continue;
            }
            add(&s.name, &s.name, unit, &p);
            any = true;
            continue;
        }
        let width = s
            .changes
            .iter()
            .filter_map(|c| match &c.1 {
                Val::Bits(b) => Some(b.len()),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        if width == 0 {
            notes.push(format!("{}: text can't be a source", s.name));
            continue;
        }
        let mut unknown = false;
        for bit in (0..width).rev() {
            let level = |v: &Val| match v {
                Val::Bits(b) => {
                    let c = b.len().checked_sub(bit + 1);
                    match c.and_then(|i| b.as_bytes().get(i)) {
                        Some(b'1') => (levels.high, false),
                        Some(b'0') | None => (levels.low, false),
                        _ => (levels.low, true),
                    }
                }
                _ => (levels.low, true),
            };
            let start = s.at(from).map_or((levels.low, true), level);
            let mut steps = vec![(from, start.0)];
            unknown |= start.1;
            for (t, v) in s.changes.iter().filter(|c| c.0 > from && c.0 < to) {
                let (y, x) = level(v);
                unknown |= x;
                steps.push((*t, y));
            }
            let p = ramps(&steps, to, levels.edge);
            let name = if width == 1 {
                s.name.clone()
            } else {
                format!(
                    "{}[{bit}]",
                    s.name
                        .trim_end_matches(']')
                        .split('[')
                        .next()
                        .unwrap_or(&s.name)
                )
            };
            add(&name, &name, "V", &p);
            any = true;
        }
        if unknown {
            notes.push(format!("{}: x and z are written as low", s.name));
        }
    }
    if any {
        Ok((out, notes))
    } else {
        Err(if notes.is_empty() {
            "no signals to write".into()
        } else {
            notes.join("; ")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: Zs = 1_000_000_000_000;

    fn wave(name: &str, p: &[(Zs, f64)]) -> Sig {
        Sig {
            name: name.into(),
            changes: p.iter().map(|(t, y)| (t * NS, Val::Real(*y))).collect(),
            linear: true,
        }
    }

    fn bits(name: &str, p: &[(Zs, &str)]) -> Sig {
        Sig {
            name: name.into(),
            changes: p
                .iter()
                .map(|(t, y)| (t * NS, Val::Bits((*y).into())))
                .collect(),
            linear: false,
        }
    }

    #[test]
    fn a_table_reads_back() {
        let a = wave("v(a,b)", &[(0, 0.0), (10, 1.0), (10, 3.0), (20, 3.0)]);
        let q = bits("tb.q", &[(5, "101"), (10, "1x1"), (15, "010")]);
        let t = csv(&[a.clone(), q.clone()], (0, 20 * NS), None).unwrap();
        assert_eq!(
            t,
            "time_s,\"v(a,b)\",tb.q\n0,0,\n5e-9,0.5,5\n1e-8,1,\n1e-8,3,\n\
             1.5e-8,3,2\n2e-8,3,2\n"
        );
        let back = crate::csv::parse(&t, NS).unwrap();
        assert_eq!(back[0].name, "v(a,b)");
        assert_eq!(back[0].changes.len(), 6);
        let d = crate::compare::differences(
            &a,
            &back[0],
            (0, 20 * NS),
            &Default::default(),
        );
        assert!(d.is_empty());
        let t =
            csv(std::slice::from_ref(&a), (0, 20 * NS), Some(5 * NS)).unwrap();
        assert_eq!(t.lines().count(), 6);
        assert!(csv(std::slice::from_ref(&a), (0, 20 * NS), Some(0)).is_err());
        assert!(csv(&[a], (0, 20 * NS), Some(1)).is_err());
        assert!(csv(&[], (0, 1), None).is_err());
    }

    #[test]
    fn sources_start_at_the_range_and_never_go_back() {
        let a = wave("v(x1.out)", &[(0, 0.0), (10, 1.0), (10, 3.0), (20, 3.0)]);
        let i = wave("i(v1)", &[(0, 1e-6), (20, 1e-6)]);
        let q = bits("tb.q[1:0]", &[(0, "0x"), (10, "10"), (15, "11")]);
        let l = Levels {
            low: 0.0,
            high: 1.8,
            edge: NS,
        };
        let (t, notes) = pwl(&[a, i, q], (5 * NS, 20 * NS), l).unwrap();
        assert!(
            t.contains(
                "V_x1_out x1_out 0 PWL(\n+ 0 0.5\n+ 5e-9 1\n+ 6e-9 3\n+ 1.5e-8 3)"
            ),
            "{t}"
        );
        assert!(t.contains("I_v1 v1 0 PWL("), "{t}");
        assert!(
            t.contains("V_tb_q_1 tb_q_1 0 PWL(\n+ 0 0\n+ 5e-9 0\n+ 6e-9 1.8\n+ 1.5e-8 1.8)"),
            "{t}"
        );
        assert_eq!(notes, ["tb.q[1:0]: x and z are written as low"]);
        let text = Sig {
            name: "s".into(),
            changes: vec![(0, Val::Text("hi".into()))].into(),
            linear: false,
        };
        assert!(pwl(&[text], (0, NS), l).is_err());
        assert!(pwl(&[], (0, NS), l).is_err());
    }

    #[test]
    fn short_pulses_keep_their_order() {
        let q = bits("q", &[(0, "0"), (10, "1"), (11, "0"), (12, "1")]);
        let l = Levels {
            edge: 5 * NS,
            ..Levels::default()
        };
        let (t, _) = pwl(&[q], (0, 30 * NS), l).unwrap();
        let times: Vec<f64> = t
            .lines()
            .filter_map(|l| l.strip_prefix("+ "))
            .map(|l| l.split(' ').next().unwrap().parse().unwrap())
            .collect();
        assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
        assert_eq!(times.len(), 8);
    }
}
