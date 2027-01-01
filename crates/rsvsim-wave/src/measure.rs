//! Measurements of one signal over a time range (the calculator's `avg`,
//! `rms`, `rise`, `freq`, ...).
//!
//! A [`Wave`] is the exact shape of the signal: straight lines between the
//! samples of an analog signal, steps for a digital one. Samples of an
//! analog simulation are unevenly spaced, so averages weigh by time, never by
//! sample. Where the value is unknown (`x`, `z`) there is no shape.

use crate::{Sig, Val, Zs};

const SECOND: f64 = 1e21;

/// Zeptoseconds as seconds.
pub fn seconds(t: Zs) -> f64 {
    t as f64 / SECOND
}

/// Seconds as zeptoseconds (`None`: negative or not a number).
pub fn zs(s: f64) -> Option<Zs> {
    (s >= 0.0 && s.is_finite()).then(|| (s * SECOND).round() as Zs)
}

fn known(v: &Val) -> Option<f64> {
    v.as_f64().filter(|y| y.is_finite())
}

/// A straight piece; times in seconds from the start of the range.
#[derive(Clone, Copy, Debug)]
struct Seg {
    t0: f64,
    y0: f64,
    t1: f64,
    y1: f64,
}

/// A signal's shape in a time range.
pub struct Wave {
    segs: Vec<Seg>,
    from: Zs,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Edge {
    t: f64,
    rising: bool,
}

const FLAT: &str = "the signal doesn't change in this range";

impl Wave {
    pub fn new(sig: &Sig, from: Zs, to: Zs) -> Result<Wave, String> {
        let mut segs = Vec::new();
        let c = &sig.changes;
        let first = c.partition_point(|t| t <= from).max(1) - 1;
        let mut rest = c.after(first).peekable();
        while let Some((t, v)) = rest.next() {
            if t >= to {
                break;
            }
            let next = rest.peek();
            let end = match next {
                Some((n, _)) => *n,
                None if sig.linear => break, // nothing after the last sample
                None => to,
            };
            let (a, b) = (t.max(from), end.min(to));
            let Some(y0) = known(&v).filter(|_| b > a) else {
                continue;
            };
            let (ya, yb) = if sig.linear {
                let Some((n, y1)) =
                    next.and_then(|(n, v)| Some((*n, known(v)?)))
                else {
                    continue;
                };
                // exact at the samples: two at one time are a jump
                let at =
                    |x: Zs| y0 + (y1 - y0) * ((x - t) as f64 / (n - t) as f64);
                (at(a), if b == n { y1 } else { at(b) })
            } else {
                (y0, y0)
            };
            segs.push(Seg {
                t0: seconds(a - from),
                y0: ya,
                t1: seconds(b - from),
                y1: yb,
            });
        }
        if segs.is_empty() {
            return Err(format!(
                "`{}` has no known values in this range",
                sig.name
            ));
        }
        Ok(Wave { segs, from })
    }

    fn origin(&self) -> f64 {
        seconds(self.from)
    }

    fn negated(&self) -> Wave {
        let segs = self
            .segs
            .iter()
            .map(|s| Seg {
                y0: -s.y0,
                y1: -s.y1,
                ..*s
            })
            .collect();
        Wave {
            segs,
            from: self.from,
        }
    }

    fn duration(&self) -> f64 {
        self.segs.iter().map(|s| s.t1 - s.t0).sum()
    }

    /// The area under the signal.
    pub fn integral(&self) -> f64 {
        self.segs
            .iter()
            .map(|s| (s.t1 - s.t0) * (s.y0 + s.y1) / 2.0)
            .sum()
    }

    pub fn average(&self) -> f64 {
        self.integral() / self.duration()
    }

    /// Root mean square of the signal minus `offset`.
    fn rms_of(&self, offset: f64) -> f64 {
        let sum: f64 = self
            .segs
            .iter()
            .map(|s| {
                let (a, b) = (s.y0 - offset, s.y1 - offset);
                (s.t1 - s.t0) * (a * a + a * b + b * b) / 3.0
            })
            .sum();
        (sum / self.duration()).sqrt()
    }

    pub fn rms(&self) -> f64 {
        self.rms_of(0.0)
    }

    /// RMS without the DC part.
    pub fn stddev(&self) -> f64 {
        self.rms_of(self.average())
    }

    pub fn min(&self) -> f64 {
        self.values().fold(f64::INFINITY, f64::min)
    }

    pub fn max(&self) -> f64 {
        self.values().fold(f64::NEG_INFINITY, f64::max)
    }

    fn values(&self) -> impl Iterator<Item = f64> + '_ {
        self.segs.iter().flat_map(|s| [s.y0, s.y1])
    }

    /// The low and high level the signal rests at. A square wave with
    /// ringing rests at its levels, not at its peaks; a sine rests nowhere,
    /// and its levels are its lowest and highest value.
    pub fn levels(&self) -> Result<(f64, f64), String> {
        const BINS: usize = 100;
        let (lo, hi) = (self.min(), self.max());
        let size = (hi - lo) / BINS as f64;
        if size <= 0.0 || !size.is_finite() {
            return Err(FLAT.into());
        }
        // time spent, and the sum of time x value, per bin of values
        let mut bins = [(0.0f64, 0.0f64); BINS];
        let bin = |y: f64| (((y - lo) / size) as usize).min(BINS - 1);
        for s in &self.segs {
            let (a, b) = (s.y0.min(s.y1), s.y0.max(s.y1));
            let dt = s.t1 - s.t0;
            let (i, j) = (bin(a), bin(b));
            for (k, slot) in bins.iter_mut().enumerate().take(j + 1).skip(i) {
                let from = a.max(lo + k as f64 * size);
                let to = if k == j {
                    b
                } else {
                    lo + (k + 1) as f64 * size
                };
                let part = if i == j {
                    dt
                } else {
                    dt * ((to - from) / (b - a)).clamp(0.0, 1.0)
                };
                slot.0 += part;
                slot.1 += part * (from + to) / 2.0;
            }
        }
        // `edge`: the outermost bin of this half; a signal that rests there
        // has no peak beyond its level, so the level is the extreme itself
        let level = |half: &[(f64, f64)], edge: usize, extreme: f64| {
            let all: f64 = half.iter().map(|b| b.0).sum();
            half.iter()
                .enumerate()
                .max_by(|a, b| a.1.0.total_cmp(&b.1.0))
                .filter(|(i, b)| *i != edge && b.0 > all * 0.25)
                .map_or(extreme, |(_, b)| b.1 / b.0)
        };
        let (low, high) = bins.split_at(BINS / 2);
        Ok((level(low, 0, lo), level(high, BINS / 2 - 1, hi)))
    }

    /// Every crossing of `level`.
    fn crossings(&self, level: f64) -> Vec<Edge> {
        let mut out = Vec::new();
        let mut last: Option<Seg> = None;
        for s in &self.segs {
            if let Some(p) = last
                && p.t1 == s.t0
                && (p.y1 >= level) != (s.y0 >= level)
            {
                out.push(Edge {
                    t: s.t0,
                    rising: s.y0 >= level,
                });
            }
            if (s.y0 >= level) != (s.y1 >= level) {
                let k = (level - s.y0) / (s.y1 - s.y0);
                out.push(Edge {
                    t: s.t0 + k * (s.t1 - s.t0),
                    rising: s.y1 >= level,
                });
            }
            last = Some(*s);
        }
        out
    }

    /// The edges through the middle between the levels; noise around the
    /// middle (less than 10 % of the height) is one edge.
    fn edges(&self) -> Result<Vec<Edge>, String> {
        let (lo, hi) = self.levels()?;
        self.edges_through((lo + hi) / 2.0, (hi - lo) * 0.1)
    }

    fn edges_through(&self, mid: f64, h: f64) -> Result<Vec<Edge>, String> {
        let (mut state, mut at) = (None, 0.0);
        let mut out = Vec::new();
        let mut y = self.segs[0].y0;
        for s in &self.segs {
            for (t0, y0, t1, y1) in
                [(s.t0, y, s.t0, s.y0), (s.t0, s.y0, s.t1, s.y1)]
            {
                if (y0 >= mid) != (y1 >= mid) {
                    at = t0 + (mid - y0) / (y1 - y0) * (t1 - t0);
                }
                let now = if y1 >= mid + h {
                    Some(true)
                } else if y1 <= mid - h {
                    Some(false)
                } else {
                    state
                };
                if state.is_some() && now != state {
                    out.push(Edge {
                        t: at,
                        rising: now == Some(true),
                    });
                }
                state = now;
            }
            y = s.y1;
        }
        Ok(out)
    }

    /// The edges through `level` (none: the middle) in seconds from the
    /// start of the range, whether they rise, and the level.
    pub(crate) fn edges_at(
        &self,
        level: Option<f64>,
    ) -> Result<(Vec<(f64, bool)>, f64), String> {
        let (lo, hi) = self.levels()?;
        let level = level.unwrap_or((lo + hi) / 2.0);
        let edges = self.edges_through(level, (hi - lo) * 0.1)?;
        Ok((edges.iter().map(|e| (e.t, e.rising)).collect(), level))
    }

    /// The value `t` seconds after the start of the range.
    pub(crate) fn at(&self, t: f64) -> Option<f64> {
        let k = self.segs.partition_point(|s| s.t0 <= t).checked_sub(1)?;
        let s = self.segs[k];
        (t <= s.t1).then_some(s.y0 + (s.y1 - s.y0) * (t - s.t0) / (s.t1 - s.t0))
    }

    /// The shape from `a` to `b`; none where a value is unknown.
    pub(crate) fn piece(&self, a: f64, b: f64) -> Option<Vec<(f64, f64)>> {
        let mut out = vec![(a, self.at(a)?)];
        let first = self.segs.partition_point(|s| s.t0 <= a) - 1;
        let mut end = self.segs[first].t1;
        for s in &self.segs[first..] {
            if s.t0 >= b {
                break;
            }
            if s.t0 > end {
                return None;
            }
            if s.t0 > a && out.last() != Some(&(s.t0, s.y0)) {
                out.push((s.t0, s.y0));
            }
            if s.t1 < b {
                out.push((s.t1, s.y1));
            }
            end = s.t1;
        }
        out.push((b, self.at(b)?));
        Some(out)
    }

    /// How long the range is that has values.
    pub(crate) fn end(&self) -> f64 {
        self.segs.last().map_or(0.0, |s| s.t1)
    }

    /// The edges as absolute times, and whether they rise.
    pub(crate) fn edge_times(&self) -> Result<Vec<(Zs, bool)>, String> {
        let at = |t: f64| self.from + zs(t).unwrap_or(0);
        Ok(self.edges()?.iter().map(|e| (at(e.t), e.rising)).collect())
    }

    fn rising(&self) -> Result<Vec<f64>, String> {
        let t: Vec<f64> = self
            .edges()?
            .iter()
            .filter(|e| e.rising)
            .map(|e| e.t)
            .collect();
        if t.len() < 2 {
            return Err("there is no full period in this range".into());
        }
        Ok(t)
    }

    /// The average period, over all full periods.
    pub fn period(&self) -> Result<f64, String> {
        let t = self.rising()?;
        Ok((t[t.len() - 1] - t[0]) / (t.len() - 1) as f64)
    }

    /// Time above the middle, in percent of the full periods.
    pub fn duty(&self) -> Result<f64, String> {
        let t = self.rising()?;
        let (start, end) = (t[0], t[t.len() - 1]);
        let (mut high, mut up) = (0.0, start);
        for e in self.edges()? {
            if e.rising {
                up = e.t;
            } else if e.t > start && e.t < end {
                high += e.t - up;
            }
        }
        Ok(100.0 * high / (end - start))
    }

    /// The time of the first rising edge, from 10 % to 90 % of its height
    /// (or between the two given levels).
    pub fn rise(&self, between: Option<(f64, f64)>) -> Result<f64, String> {
        self.rise_named(between, "rising")
    }

    pub fn fall(&self, between: Option<(f64, f64)>) -> Result<f64, String> {
        // a fall from `a` to `b` is a rise from `-a` to `-b`
        let b = between.map(|(a, b)| (-a.max(b), -a.min(b)));
        self.negated().rise_named(b, "falling")
    }

    fn rise_named(
        &self,
        between: Option<(f64, f64)>,
        what: &str,
    ) -> Result<f64, String> {
        let (a, b) = match between {
            Some((a, b)) => (a.min(b), a.max(b)),
            None => self.ten_ninety()?,
        };
        let up = |level| {
            self.crossings(level)
                .into_iter()
                .filter(|e| e.rising)
                .map(|e| e.t)
                .collect::<Vec<_>>()
        };
        let starts = up(a);
        up(b)
            .into_iter()
            .find_map(|end| {
                let n = starts.partition_point(|t| *t <= end);
                Some(end - starts[n.checked_sub(1)?])
            })
            .ok_or_else(|| {
                format!("there is no complete {what} edge in this range")
            })
    }

    fn ten_ninety(&self) -> Result<(f64, f64), String> {
        let (lo, hi) = self.levels()?;
        let d = (hi - lo) * 0.1;
        Ok((lo + d, hi - d))
    }

    /// How fast the first rising edge is, from 10 % to 90 %.
    pub fn slew(&self) -> Result<f64, String> {
        let (a, b) = self.ten_ninety()?;
        Ok((b - a) / self.rise(None)?)
    }

    /// How far the peak is above the high level, in percent of the height.
    pub fn overshoot(&self) -> Result<f64, String> {
        let (lo, hi) = self.levels()?;
        Ok(100.0 * (self.max() - hi) / (hi - lo))
    }

    /// The time of the `n`th crossing of `level`, up or down.
    pub fn cross(&self, level: f64, n: usize) -> Result<f64, String> {
        let c = self.crossings(level);
        match n.checked_sub(1).and_then(|i| c.get(i)) {
            Some(e) => Ok(self.origin() + e.t),
            None => Err(format!(
                "the signal crosses {level} {} time(s) in this range",
                c.len()
            )),
        }
    }

    /// From this signal's first edge to the next edge of `other`, both at
    /// the middle and in either direction.
    pub fn delay(&self, other: &Wave) -> Result<f64, String> {
        let a = self
            .edges()?
            .first()
            .map(|e| self.origin() + e.t)
            .ok_or("the first signal has no edge in this range")?;
        other
            .edges()?
            .iter()
            .map(|e| other.origin() + e.t - a)
            .find(|d| *d >= 0.0)
            .ok_or_else(|| {
                "the second signal has no edge after the first one's".into()
            })
    }

    /// The area so far, as a signal.
    pub fn running_integral(&self, name: &str) -> Sig {
        let at = |t: f64| self.from + zs(t).unwrap_or(0);
        let mut sum = 0.0;
        let mut changes = vec![(at(self.segs[0].t0), Val::Real(0.0))];
        for s in &self.segs {
            sum += (s.t1 - s.t0) * (s.y0 + s.y1) / 2.0;
            changes.push((at(s.t1), Val::Real(sum)));
        }
        Sig {
            name: name.into(),
            changes: changes.into(),
            linear: true,
        }
    }
}

/// The slope of an analog signal at each of its samples.
pub fn derivative(sig: &Sig, name: &str) -> Result<Sig, String> {
    if !sig.linear {
        return Err("deriv() needs an analog signal".into());
    }
    let p: Vec<(Zs, f64)> = sig
        .changes
        .iter()
        .filter_map(|(t, v)| Some((t, known(&v)?)))
        .collect();
    let step = |i: usize| -> Option<(f64, f64)> {
        let (a, b) = (p.get(i)?, p.get(i + 1)?);
        let h = seconds(b.0 - a.0);
        (h > 0.0).then_some((h, (b.1 - a.1) / h))
    };
    let changes: Vec<(Zs, Val)> = (0..p.len())
        .filter_map(|i| {
            let before = i.checked_sub(1).and_then(step);
            let slope = match (before, step(i)) {
                // the parabola through three uneven samples
                (Some((h0, s0)), Some((h1, s1))) => {
                    (s0 * h1 + s1 * h0) / (h0 + h1)
                }
                (Some((_, s)), None) | (None, Some((_, s))) => s,
                (None, None) => return None,
            };
            Some((p[i].0, Val::Real(slope)))
        })
        .collect();
    if changes.is_empty() {
        return Err("deriv() needs at least two samples".into());
    }
    Ok(Sig {
        name: name.into(),
        changes: changes.into(),
        linear: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: Zs = 1_000_000_000_000;

    fn analog(p: &[(f64, f64)]) -> Sig {
        Sig {
            name: "v(x)".into(),
            changes: p
                .iter()
                .map(|(t, y)| (zs(t * 1e-9).unwrap(), Val::Real(*y)))
                .collect(),
            linear: true,
        }
    }

    fn wave(s: &Sig) -> Wave {
        Wave::new(s, 0, s.changes.last().unwrap().0).unwrap()
    }

    fn near(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol * b.abs().max(1e-30), "{a} is not {b}");
    }

    /// 5 periods of 100 MHz around 0.5 V, unevenly sampled.
    fn sine() -> Sig {
        let mut p = Vec::new();
        let mut t = 0.0f64;
        let mut k = 0;
        while t < 50.0 {
            p.push(t);
            t += if k % 3 == 0 { 0.02 } else { 0.05 };
            k += 1;
        }
        p.push(50.0);
        let f = |t: f64| 0.5 + (t / 10.0 * std::f64::consts::TAU).sin();
        analog(&p.iter().map(|t| (*t, f(*t))).collect::<Vec<_>>())
    }

    #[test]
    fn sine_wave() {
        let s = sine();
        let w = wave(&s);
        near(w.average(), 0.5, 1e-3);
        near(w.stddev(), 0.5f64.sqrt(), 1e-3);
        near(w.rms(), 0.75f64.sqrt(), 1e-3);
        near(w.max() - w.min(), 2.0, 1e-3);
        near(w.period().unwrap(), 10e-9, 1e-4);
        near(w.duty().unwrap(), 50.0, 1e-2);
        // 10 % to 90 % of a sine: 2 asin(0.8) / 2 pi of the period
        near(w.rise(None).unwrap(), 2.952e-9, 1e-2);
        near(w.fall(None).unwrap(), 2.952e-9, 1e-2);
        let d = derivative(&s, "d").unwrap();
        near(wave(&d).max(), std::f64::consts::TAU / 10e-9, 1e-3);
    }

    #[test]
    fn a_step_with_overshoot_rests_at_its_levels() {
        // 0 to 1 V in 1 ns, a peak of 1.2 V, then flat
        let s = analog(&[
            (0.0, 0.0),
            (10.0, 0.0),
            (11.0, 1.0),
            (11.2, 1.2),
            (11.4, 1.0),
            (30.0, 1.0),
        ]);
        let w = wave(&s);
        let (lo, hi) = w.levels().unwrap();
        assert!(lo.abs() < 0.01 && (hi - 1.0).abs() < 0.01, "{lo} {hi}");
        near(w.rise(None).unwrap(), 0.8e-9, 1e-2);
        near(w.rise(Some((0.2, 0.8))).unwrap(), 0.6e-9, 1e-9);
        near(w.overshoot().unwrap(), 20.0, 1e-2);
        near(w.slew().unwrap(), 1e9, 1e-2);
        near(w.cross(0.5, 1).unwrap(), 10.5e-9, 1e-9);
        assert!(w.cross(0.5, 2).unwrap_err().contains("1 time"));
        assert!(w.fall(None).unwrap_err().contains("falling"));
        assert!(w.period().unwrap_err().contains("period"));
    }

    #[test]
    fn an_rc_step_rises_in_2_2_rc() {
        // RC = 10 ns
        let s = analog(
            &(0..2000)
                .map(|k| f64::from(k) * 0.05)
                .map(|t| (t, 1.8 * (1.0 - (-t / 10.0).exp())))
                .collect::<Vec<_>>(),
        );
        near(wave(&s).rise(None).unwrap(), 9f64.ln() * 10e-9, 1e-3);
    }

    #[test]
    fn samples_weigh_by_time_and_the_range_cuts_them() {
        // 1 V for 9 ns with one sample, 0 V for 1 ns with many
        let s = analog(&[
            (0.0, 1.0),
            (9.0, 1.0),
            (9.0, 0.0),
            (9.3, 0.0),
            (9.6, 0.0),
            (10.0, 0.0),
        ]);
        near(wave(&s).average(), 0.9, 1e-9);
        let ramp = analog(&[(0.0, 0.0), (10.0, 10.0)]);
        let w = Wave::new(&ramp, 2 * NS, 4 * NS).unwrap();
        near(w.average(), 3.0, 1e-9);
        assert_eq!((w.min(), w.max()), (2.0, 4.0));
        near(w.cross(3.0, 1).unwrap(), 3e-9, 1e-9);
        near(w.integral(), 6e-9, 1e-9);
        let i = wave(&ramp).running_integral("i");
        assert_eq!(i.changes.last().unwrap().0, 10 * NS);
        assert!(Wave::new(&ramp, 20 * NS, 30 * NS).is_err());
    }

    fn digital(ch: &[(Zs, &str)]) -> Sig {
        Sig {
            name: "clk".into(),
            changes: ch
                .iter()
                .map(|(t, v)| (t * NS, Val::Bits((*v).into())))
                .collect(),
            linear: false,
        }
    }

    #[test]
    fn digital_signals() {
        let clk = digital(&[
            (0, "x"),
            (1, "0"),
            (5, "1"),
            (8, "0"),
            (15, "1"),
            (18, "0"),
            (25, "1"),
        ]);
        let w = Wave::new(&clk, 0, 30 * NS).unwrap();
        near(w.period().unwrap(), 10e-9, 1e-9);
        near(w.duty().unwrap(), 30.0, 1e-9);
        assert_eq!(w.rise(None).unwrap(), 0.0);
        let q = digital(&[(0, "0"), (7, "1")]);
        let q = Wave::new(&q, 0, 30 * NS).unwrap();
        near(w.delay(&q).unwrap(), 2e-9, 1e-9);
        assert!(q.delay(&q).unwrap() == 0.0);
        let flat = digital(&[(0, "1")]);
        let flat = Wave::new(&flat, 0, 30 * NS).unwrap();
        assert!(flat.period().unwrap_err().contains("doesn't change"));
        assert!(derivative(&clk, "d").is_err());
    }

    #[test]
    fn noise_around_the_middle_is_one_edge() {
        let s = analog(&[
            (0.0, 0.0),
            (4.0, 0.0),
            (5.0, 0.52),
            (5.1, 0.48),
            (5.2, 0.53),
            (6.0, 1.0),
            (9.0, 1.0),
            (10.0, 0.0),
            (14.0, 0.0),
            (16.0, 1.0),
            (19.0, 1.0),
        ]);
        let w = wave(&s);
        assert_eq!(w.edges().unwrap().len(), 3);
        near(w.period().unwrap(), 9.9e-9, 2e-2);
    }
}
