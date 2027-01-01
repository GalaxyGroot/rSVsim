//! Comparing two signals with a tolerance. Digital values must be the same
//! (edges may move by the time tolerance); analog ones may differ by a value
//! tolerance, and are read between their samples: two ngspice runs seldom
//! have the same time steps.

use std::collections::VecDeque;

use crate::{Sig, Val, Zs, plot::unit_of, xy::parse_si};

/// How far analog values may differ when nothing is asked for.
pub const DEFAULT_TOL: &str = "0.1%";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Limit {
    /// Of the signal's largest value in the first file.
    Percent(f64),
    /// In the signal's own unit; with a unit only for signals that have it.
    Value(f64, Option<&'static str>),
}

/// What still counts as the same.
#[derive(Clone, Debug, PartialEq)]
pub struct Tolerance {
    limits: Vec<Limit>,
    /// Asked for: also for real numbers that change in steps.
    given: bool,
    /// How far edges may move.
    pub time: Zs,
}

impl Default for Tolerance {
    fn default() -> Self {
        Tolerance {
            limits: vec![Limit::Percent(0.1)],
            given: false,
            time: 0,
        }
    }
}

impl Tolerance {
    /// `1%`, `10m`, `10mV,1uA`: the largest one that fits a signal counts.
    /// Empty: the default, also for signals that none of them fits.
    pub fn parse(text: &str, time: Zs) -> Result<Self, String> {
        let mut limits = Vec::new();
        for t in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            let bad = |why: &str| {
                format!(
                    "tolerance `{t}`{why}; write it like 1%, 10mV or 10mV,1uA"
                )
            };
            let number = |s: &str| {
                let s = s.trim();
                let plain = |c: char| {
                    c.is_alphanumeric() || matches!(c, '.' | '+' | '-')
                };
                parse_si(s)
                    .ok()
                    .filter(|_| s.chars().all(plain))
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .ok_or_else(|| bad(""))
            };
            limits.push(if let Some(p) = t.strip_suffix('%') {
                Limit::Percent(number(p)?)
            } else if let Some(v) = t.strip_suffix(['V', 'v']) {
                Limit::Value(number(v)?, Some("V"))
            } else if let Some(a) = t.strip_suffix('A') {
                Limit::Value(number(a)?, Some("A"))
            } else {
                Limit::Value(number(t)?, None)
            });
        }
        if limits.is_empty() {
            return Ok(Tolerance {
                time,
                ..Tolerance::default()
            });
        }
        Ok(Tolerance {
            limits,
            given: true,
            time,
        })
    }

    /// How far the values of `a` (the first file's signal) may be off.
    fn allowed(&self, a: &Sig, linear: bool) -> f64 {
        let largest = a
            .changes
            .iter()
            .filter_map(|c| number(&c.1))
            .fold(0.0, |m: f64, y| m.max(y.abs()));
        // rounding is not a difference
        let least = 1e-12 * largest.max(1e-30);
        if !linear && !self.given {
            return least;
        }
        let unit = unit_of(&a.name);
        self.limits
            .iter()
            .filter_map(|l| match l {
                Limit::Percent(p) => Some(largest * p / 100.0),
                Limit::Value(v, None) => Some(*v),
                Limit::Value(v, Some(u)) => (*u == unit).then_some(*v),
            })
            .reduce(f64::max)
            // `10mV` says nothing about a current
            .unwrap_or(largest * 1e-3)
            .max(least)
    }
}

fn number(v: &Val) -> Option<f64> {
    v.as_f64().filter(|y| y.is_finite())
}

fn same(a: &Option<Val>, b: &Option<Val>, tol: f64) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => match (x.as_u128(), y.as_u128()) {
            (Some(p), Some(q)) => p == q,
            _ => match (x, y) {
                (Val::Real(p), Val::Real(q)) => (p - q).abs() <= tol,
                _ => x == y,
            },
        },
        (None, None) => true,
        _ => false,
    }
}

/// Times that may lie before 0 (shifted by the time tolerance).
type Time = i128;

fn time(t: Zs) -> Time {
    Time::try_from(t).unwrap_or(Time::MAX / 4)
}

/// The last change at or before `t`.
fn index(s: &Sig, t: Time) -> Option<usize> {
    s.changes.partition_point(|c| time(c) <= t).checked_sub(1)
}

/// A value over an interval: at its start and its end.
type Line = (f64, f64);

/// `s` from `t0` to `t1`, between which it has no change. Before the first
/// and after the last sample a continuous signal keeps its value.
fn line(s: &Sig, t0: Time, t1: Time) -> Option<Line> {
    let i = match index(s, t0) {
        Some(i) => i,
        None if s.linear => {
            let y = number(&s.changes.first()?.1)?;
            return Some((y, y));
        }
        None => return None,
    };
    let (ta, va) = s.changes.get(i)?;
    let ya = number(&va)?;
    let Some((tb, vb)) = s.changes.get(i + 1).filter(|_| s.linear) else {
        return Some((ya, ya));
    };
    let yb = number(&vb)?;
    let (ta, tb) = (time(ta), time(tb));
    let at = |t: Time| {
        if tb <= ta {
            return yb;
        }
        ya + (yb - ya) * ((t - ta) as f64 / (tb - ta) as f64)
    };
    Some((at(t0), at(t1)))
}

/// The largest and smallest sample in a window that only moves forward.
struct Extremes<'a> {
    sig: &'a Sig,
    next: usize,
    high: VecDeque<(Time, f64)>,
    low: VecDeque<(Time, f64)>,
}

impl<'a> Extremes<'a> {
    fn new(sig: &'a Sig) -> Self {
        Extremes {
            sig,
            next: 0,
            high: VecDeque::new(),
            low: VecDeque::new(),
        }
    }

    /// Of the samples in `[from, to]`: (smallest, largest).
    fn window(&mut self, from: Time, to: Time) -> Option<(f64, f64)> {
        while let Some((t, v)) = self.sig.changes.get(self.next) {
            let t = time(t);
            if t > to {
                break;
            }
            self.next += 1;
            let Some(y) = number(&v) else { continue };
            while self.high.back().is_some_and(|h| h.1 <= y) {
                self.high.pop_back();
            }
            self.high.push_back((t, y));
            while self.low.back().is_some_and(|l| l.1 >= y) {
                self.low.pop_back();
            }
            self.low.push_back((t, y));
        }
        for q in [&mut self.high, &mut self.low] {
            while q.front().is_some_and(|f| f.0 < from) {
                q.pop_front();
            }
        }
        Some((self.low.front()?.1, self.high.front()?.1))
    }
}

/// The part of `[0, 1]` in which every line is above 0.
fn all_above(lines: &[Line]) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for (a, b) in lines {
        match (*a > 0.0, *b > 0.0) {
            (true, true) => {}
            (false, false) => return None,
            (true, false) => hi = hi.min(a / (a - b)),
            (false, true) => lo = lo.max(a / (a - b)),
        }
    }
    (hi > lo).then_some((lo, hi))
}

/// Ranges that touch are one.
#[derive(Default)]
struct Ranges(Vec<(Zs, Zs)>);

impl Ranges {
    fn add(&mut self, a: Time, b: Time) {
        let (a, b) = (a.max(0) as Zs, b.max(0) as Zs);
        match self.0.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => self.0.push((a, b)),
        }
    }
}

/// Every time in `[from, to]` where something can change.
fn breaks(a: &Sig, b: &Sig, from: Time, to: Time, dt: Time) -> Vec<Time> {
    let shifts: &[Time] = if dt == 0 { &[0] } else { &[-dt, 0, dt] };
    let mut out: Vec<Time> = a
        .changes
        .times()
        .chain(b.changes.times())
        .flat_map(|c| shifts.iter().map(move |s| time(c) + s))
        .filter(|t| *t > from && *t < to)
        .collect();
    out.extend([from, to]);
    out.sort_unstable();
    out.dedup();
    out
}

/// The time ranges in `[from, to]` where `a` (the reference) and `b` differ
/// by more than `tol`. Numbers compare by value, so different widths of the
/// same number are equal.
pub fn differences(
    a: &Sig,
    b: &Sig,
    (from, to): (Zs, Zs),
    tol: &Tolerance,
) -> Vec<(Zs, Zs)> {
    let (from, to) = (time(from), time(to.max(from)));
    let dt = time(tol.time);
    let times = breaks(a, b, from, to, dt);
    let mut out = Ranges::default();
    let intervals = times.windows(2).filter_map(|w| Some((w[0], *w.get(1)?)));
    if a.linear || b.linear {
        let allowed = tol.allowed(a, true);
        let (mut near_a, mut near_b) = (Extremes::new(a), Extremes::new(b));
        for (t0, t1) in intervals {
            let mut found: Vec<(f64, f64)> = Vec::new();
            for (x, y, near) in [(a, b, &mut near_b), (b, a, &mut near_a)] {
                let inner = near.window(t1 - dt, t0 + dt).filter(|_| dt > 0);
                let v = line(x, t0, t1);
                let early = line(y, t0 - dt, t1 - dt);
                let late = line(y, t0 + dt, t1 + dt);
                let (Some(v), Some(early), Some(late)) = (v, early, late)
                else {
                    if v.is_some() || early.is_some() || late.is_some() {
                        found.push((0.0, 1.0));
                    }
                    continue;
                };
                let over = |l: Line| (v.0 - l.0 - allowed, v.1 - l.1 - allowed);
                let under =
                    |l: Line| (l.0 - v.0 - allowed, l.1 - v.1 - allowed);
                let mut above = vec![over(early), over(late)];
                let mut below = vec![under(early), under(late)];
                if let Some((low, high)) = inner {
                    above.push(over((high, high)));
                    below.push(under((low, low)));
                }
                found.extend(all_above(&above));
                found.extend(all_above(&below));
            }
            found.sort_by(|p, q| p.0.total_cmp(&q.0));
            let at = |u: f64| t0 + ((t1 - t0) as f64 * u).round() as Time;
            for (u0, u1) in found {
                // the exact ends: ranges of neighbours meet there
                let s = if u0 <= 0.0 { t0 } else { at(u0) };
                let e = if u1 >= 1.0 { t1 } else { at(u1) };
                if e > s {
                    out.add(s, e);
                }
            }
        }
        return out.0;
    }
    let allowed = tol.allowed(a, false);
    // `x` at a time is a value `y` has within the time tolerance
    let fits = |x: &Sig, y: &Sig, t: Time| {
        let v = index(x, t).and_then(|i| x.changes.value(i));
        let (first, last) = (index(y, t - dt), index(y, t + dt));
        if first.is_none() && v.is_none() {
            return true;
        }
        let Some(last) = last else { return false };
        (first.unwrap_or(0)..=last)
            .any(|i| same(&v, &y.changes.value(i), allowed))
    };
    let differ = |t: Time| !fits(a, b, t) || !fits(b, a, t);
    for (t0, t1) in intervals {
        if differ(t0) {
            out.add(t0, t1);
        }
    }
    // a change at the very end
    if differ(to) && out.0.last().is_none_or(|l| time(l.1) < to) {
        out.add(to, to);
    }
    out.0
}

/// The largest difference `b - a` in `ranges` and its time (numbers only).
pub fn largest(a: &Sig, b: &Sig, ranges: &[(Zs, Zs)]) -> Option<(Zs, f64)> {
    let mut worst: Option<(Zs, f64)> = None;
    for (from, to) in ranges {
        let times = breaks(a, b, time(*from), time(*to), 0);
        let mut see = |t: Time, d: f64| {
            if worst.is_none_or(|w| d.abs() > w.1.abs()) {
                worst = Some((t.max(0) as Zs, d));
            }
        };
        for w in times.windows(2) {
            let (t0, t1) = (w[0], w[1]);
            if let (Some(p), Some(q)) = (line(a, t0, t1), line(b, t0, t1)) {
                see(t0, q.0 - p.0);
                see(t1, q.1 - p.1);
            }
        }
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: Zs = 1_000_000_000_000;

    fn wave(name: &str, linear: bool, p: &[(Zs, f64)]) -> Sig {
        Sig {
            name: name.into(),
            changes: p.iter().map(|(t, y)| (t * NS, Val::Real(*y))).collect(),
            linear,
        }
    }

    fn bits(p: &[(Zs, &str)]) -> Sig {
        Sig {
            name: "q".into(),
            changes: p
                .iter()
                .map(|(t, y)| (t * NS, Val::Bits((*y).into())))
                .collect(),
            linear: false,
        }
    }

    fn tol(text: &str, ns: Zs) -> Tolerance {
        Tolerance::parse(text, ns * NS).unwrap()
    }

    fn ns(r: &[(Zs, Zs)]) -> Vec<(f64, f64)> {
        let f = |t: Zs| (t as f64 / NS as f64 * 1e6).round() / 1e6;
        r.iter().map(|(a, b)| (f(*a), f(*b))).collect()
    }

    #[test]
    fn other_time_steps_are_no_difference() {
        let a = wave("v(out)", true, &[(0, 0.0), (100, 1.0)]);
        let b = wave(
            "v(out)",
            true,
            &[(0, 0.0), (30, 0.3), (70, 0.7), (100, 1.0)],
        );
        let all = (0, 100 * NS);
        assert!(differences(&a, &b, all, &tol("0", 0)).is_empty());
        // 0.02 V too high at 70 ns, more than 0.01 V from 50 to 85 ns
        let c = wave(
            "v(out)",
            true,
            &[(0, 0.0), (30, 0.3), (70, 0.72), (100, 1.0)],
        );
        let d = differences(&a, &c, all, &tol("10mV", 0));
        assert_eq!(ns(&d), [(50.0, 85.0)]);
        let (t, v) = largest(&a, &c, &d).unwrap();
        assert_eq!(t, 70 * NS);
        assert!((v - 0.02).abs() < 1e-9);
        assert!(differences(&a, &c, all, &tol("2%", 0)).is_empty());
        // a limit for currents leaves a voltage at 0.1%
        let near = wave("v(out)", true, &[(0, 0.0), (100, 1.0005)]);
        assert!(differences(&a, &near, all, &tol("1uA", 0)).is_empty());
        assert!(!differences(&a, &near, all, &tol("1uV", 0)).is_empty());
        assert!(!differences(&a, &c, all, &tol("1A", 0)).is_empty());
        assert!(differences(&a, &c, all, &tol("1A,30mV", 0)).is_empty());
        assert!(!differences(&a, &c, all, &Tolerance::default()).is_empty());
    }

    #[test]
    fn edges_may_move() {
        let a =
            wave("v(q)", true, &[(0, 0.0), (10, 0.0), (11, 1.0), (50, 1.0)]);
        let b =
            wave("v(q)", true, &[(0, 0.0), (12, 0.0), (13, 1.0), (50, 1.0)]);
        let all = (0, 50 * NS);
        assert!(differences(&a, &b, all, &tol("1%", 2)).is_empty());
        assert_eq!(differences(&a, &b, all, &tol("1%", 1)).len(), 1);
        assert_eq!(differences(&b, &a, all, &tol("1%", 1)).len(), 1);
        // a short pulse in one of them is still found, in both directions
        let c = wave(
            "v(q)",
            true,
            &[
                (0, 0.0),
                (10, 0.0),
                (11, 1.0),
                (30, 1.0),
                (31, 0.0),
                (32, 1.0),
                (50, 1.0),
            ],
        );
        assert_eq!(differences(&a, &c, all, &tol("1%", 2)).len(), 1);
        assert_eq!(differences(&c, &a, all, &tol("1%", 2)).len(), 1);
    }

    #[test]
    fn digital_values_are_exact() {
        let a = bits(&[(0, "0"), (10, "1"), (20, "0")]);
        let b = bits(&[(0, "00"), (12, "01"), (20, "00")]);
        let all = (0, 30 * NS);
        assert_eq!(
            differences(&a, &b, all, &Tolerance::default()),
            [(10 * NS, 12 * NS)]
        );
        assert!(differences(&a, &b, all, &tol("", 2)).is_empty());
        let x = bits(&[(0, "0"), (10, "x"), (20, "0")]);
        assert_eq!(differences(&a, &x, all, &tol("50%", 2)).len(), 1);
        // no value yet, and a change at the very end
        let late = bits(&[(5, "0"), (10, "1"), (20, "0"), (30, "1")]);
        assert_eq!(
            differences(&a, &late, all, &tol("", 0)),
            [(0, 5 * NS), (30 * NS, 30 * NS)]
        );
    }

    #[test]
    fn widths_and_ranges() {
        let a = bits(&[(0, "0001"), (10, "0010"), (20, "0011")]);
        let b = bits(&[(0, "1"), (10, "11"), (15, "10"), (25, "0100")]);
        let d = |a, b| differences(a, b, (0, 40 * NS), &Tolerance::default());
        assert_eq!(d(&a, &b), [(10 * NS, 15 * NS), (20 * NS, 40 * NS)]);
        assert!(d(&a, &a).is_empty());
    }

    #[test]
    fn a_check_of_many_times_agrees() {
        // against the definition, tried at every quarter ns
        let y = |k: u64, s: u64| ((k * 7919 + s * 104_729) % 23) as f64 / 10.0;
        for seed in 0..40u64 {
            let make = |s: u64, step: u64| {
                let p: Vec<(Zs, f64)> = (0..=60 / step)
                    .map(|k| (Zs::from(k * step), y(k, s)))
                    .collect();
                wave("x", true, &p)
            };
            let (a, b) = (make(seed, 3), make(seed + 7, 4));
            let dt = Zs::from(seed % 4);
            let t = tol("0.4", 0);
            let t = Tolerance { time: dt * NS, ..t };
            let d = differences(&a, &b, (0, 60 * NS), &t);
            let at = |s: &Sig, t: Time| line(s, t, t + 1).unwrap().0;
            let q = time(NS / 4);
            let off = |x: &Sig, y: &Sig, t: Time| {
                let n = time(dt) * 4;
                let (lo, hi) = (-n..=n)
                    .map(|k| at(y, t + k * q))
                    .fold((f64::MAX, f64::MIN), |(l, h), v| {
                        (l.min(v), h.max(v))
                    });
                (at(x, t) - hi).max(lo - at(x, t)) - 0.4
            };
            for k in 0..240 {
                let t = k * q;
                let by = off(&a, &b, t).max(off(&b, &a, t));
                if by.abs() < 1e-6 {
                    continue; // on the border
                }
                let inside =
                    d.iter().any(|(s, e)| time(*s) <= t && t <= time(*e));
                assert_eq!(inside, by > 0.0, "seed {seed}, {k}/4 ns, {by}");
            }
        }
    }

    #[test]
    fn tolerances_are_read() {
        for bad in ["x", "-1", "1%%", "10 mV/s", "nan"] {
            assert!(Tolerance::parse(bad, 0).is_err(), "{bad}");
        }
        assert_eq!(Tolerance::parse("", 0).unwrap(), Tolerance::default());
        assert_eq!(
            tol("10mV, 1uA,2%", 0).limits,
            [
                Limit::Value(0.01, Some("V")),
                Limit::Value(1e-6, Some("A")),
                Limit::Percent(2.0)
            ]
        );
    }
}
