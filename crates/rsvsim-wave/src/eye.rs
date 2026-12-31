//! The eye diagram of a data signal, and the jitter of its edges.
//!
//! The signal is cut into bits at even times: a fit through its own edges,
//! a bit rate that is given, or the edges of a clock. All bits drawn over
//! each other are the eye; how far each edge is from its place is the
//! jitter (time interval error).

use crate::{
    Sig, Zs,
    measure::{Wave, seconds},
    plot::esc,
    xy::{nice_ticks, parse_si, si, si6},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// Seconds per bit; none: found from the edges.
    pub bit: Option<f64>,
    /// The value that decides 0 or 1; none: the middle.
    pub level: Option<f64>,
}

/// A bit rate (above 1), or the time of a bit, as a time.
pub fn bit_time(v: f64) -> Result<f64, String> {
    if !(v > 0.0 && v.is_finite()) {
        return Err("the bit rate must be above 0".into());
    }
    Ok(if v >= 1.0 { 1.0 / v } else { v })
}

impl Options {
    /// From what a user typed: `10G` or `100ps`, and `0.9`; an empty text
    /// is the default.
    pub fn parse(rate: &str, level: &str) -> Result<Options, String> {
        let some = |t: &str| match t.trim() {
            "" => Ok(None),
            t => parse_si(t).map(Some),
        };
        Ok(Options {
            bit: some(rate)?.map(bit_time).transpose()?,
            level: some(level)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    /// Seconds from the start of the range.
    pub t: f64,
    pub rising: bool,
    /// How late it is (seconds).
    pub late: f64,
}

/// The periods of a clock (seconds).
#[derive(Clone, Debug, PartialEq)]
pub struct Clock {
    pub period: f64,
    pub rms: f64,
    pub pp: f64,
    /// From one period to the next.
    pub cycle_rms: f64,
    pub cycle_max: f64,
}

/// The eye in the middle of the bits.
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    /// The average of the ones and of the zeros.
    pub one: f64,
    pub zero: f64,
    /// The lowest one to the highest zero; below 0 the eye is closed.
    pub height: f64,
    /// (one - zero) / (sum of their RMS spreads).
    pub q: f64,
    /// Where rising and falling edges cross, in % of the height.
    pub crossing: f64,
}

#[derive(Clone, Debug)]
pub struct Eye {
    /// Seconds per bit.
    pub bit: f64,
    pub level: f64,
    pub range: (Zs, Zs),
    /// How many bits are read.
    pub bits: usize,
    pub edges: Vec<Edge>,
    /// Of the edges against their places.
    pub rms: f64,
    pub pp: f64,
    /// How much later rising edges are than falling ones.
    pub skew: f64,
    /// When the signal is a clock.
    pub clock: Option<Clock>,
    opening: Result<Opening, String>,
    /// Bits drawn over each other: x in bits (the eye is from 0 to 1, with
    /// half a bit on each side), and the value.
    pub traces: Vec<Vec<(f64, f64)>>,
}

const FEWEST: usize = 4;
/// Traces kept for drawing.
const TRACES: usize = 600;
const POINTS: usize = 160;

fn mean(v: impl Iterator<Item = f64> + Clone) -> f64 {
    let n = v.clone().count().max(1);
    v.sum::<f64>() / n as f64
}

fn spread(v: impl Iterator<Item = f64> + Clone) -> f64 {
    let m = mean(v.clone());
    mean(v.map(|x| (x - m) * (x - m))).sqrt()
}

fn limits(v: impl Iterator<Item = f64>) -> (f64, f64) {
    v.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| {
        (a.min(x), b.max(x))
    })
}

/// The number of the bit each edge starts, counted from the first edge.
fn count(t: &[f64], bit: f64) -> Vec<f64> {
    let mut k = 0.0;
    let mut out = vec![0.0];
    for w in t.windows(2) {
        k += ((w[1] - w[0]) / bit).round().max(0.0);
        out.push(k);
    }
    out
}

/// The time of a bit and the first edge's place that fit the edges best.
fn fit(t: &[f64], bit: Option<f64>) -> Result<(f64, f64), String> {
    if let Some(bit) = bit {
        let k = count(t, bit);
        let first = mean(t.iter().zip(&k).map(|(t, k)| t - k * bit));
        return Ok((bit, first));
    }
    let gaps = || t.windows(2).map(|w| w[1] - w[0]);
    // the shortest distances are single bits
    let least = limits(gaps()).0;
    let mut bit = mean(gaps().filter(|g| *g <= 1.5 * least));
    let mut first = t[0];
    for _ in 0..4 {
        let k = count(t, bit);
        let (mk, mt) = (mean(k.iter().copied()), mean(t.iter().copied()));
        let kk: f64 = k.iter().map(|k| (k - mk) * (k - mk)).sum();
        let kt: f64 = k.iter().zip(t).map(|(k, t)| (k - mk) * (t - mt)).sum();
        if kk <= 0.0 || kt <= 0.0 {
            break;
        }
        bit = kt / kk;
        first = mt - bit * mk;
    }
    let k = count(t, bit);
    let off = spread(t.iter().zip(&k).map(|(t, k)| t - k * bit));
    if off > 0.2 * bit {
        return Err("no even bit rate fits the edges: give the rate".into());
    }
    Ok((bit, first))
}

/// Where the bits start, in time order, and the time of one.
fn places(
    t: &[f64],
    end: f64,
    clock: Option<&[f64]>,
    o: &Options,
) -> Result<(Vec<f64>, f64), String> {
    let Some(c) = clock else {
        let (bit, first) = fit(t, o.bit)?;
        let n = ((end - first) / bit).floor();
        let before = (first / bit).floor();
        if n + before > 1e7 {
            return Err("more than 10 million bits: choose a shorter \
                        range, or check the rate"
                .into());
        }
        let k = -(before as i64)..=(n as i64);
        return Ok((k.map(|k| first + k as f64 * bit).collect(), bit));
    };
    let bit = (c[c.len() - 1] - c[0]) / (c.len() - 1) as f64;
    // where in the clock's period the data changes, on average: as angles,
    // since just before an edge is close to just after it
    let (mut x, mut y) = (0.0, 0.0);
    for t in t {
        let j = c.partition_point(|c| c <= t);
        if j == 0 || j == c.len() {
            continue;
        }
        let part = (t - c[j - 1]) / (c[j] - c[j - 1]);
        let (s, co) = (std::f64::consts::TAU * part).sin_cos();
        (x, y) = (x + co, y + s);
    }
    let shift = y.atan2(x) / std::f64::consts::TAU * bit;
    Ok((c.iter().map(|c| c + shift).collect(), bit))
}

fn periods(edges: &[Edge], bit: f64) -> Option<Clock> {
    // an edge every bit, up and down in turn
    let clock = edges
        .windows(2)
        .all(|w| w[1].rising != w[0].rising && w[1].t - w[0].t < 1.5 * bit);
    let up: Vec<f64> = edges.iter().filter(|e| e.rising).map(|e| e.t).collect();
    if !clock || up.len() < 4 {
        return None;
    }
    let p: Vec<f64> = up.windows(2).map(|w| w[1] - w[0]).collect();
    let d: Vec<f64> = p.windows(2).map(|w| w[1] - w[0]).collect();
    let (lo, hi) = limits(p.iter().copied());
    Some(Clock {
        period: mean(p.iter().copied()),
        rms: spread(p.iter().copied()),
        pp: hi - lo,
        cycle_rms: mean(d.iter().map(|d| d * d)).sqrt(),
        cycle_max: d.iter().fold(0.0, |m: f64, d| m.max(d.abs())),
    })
}

/// The eye of `sig` over a time range; `clock` marks a bit with each rising
/// edge.
pub fn of_signal(
    sig: &Sig,
    clock: Option<&Sig>,
    range: (Zs, Zs),
    o: &Options,
) -> Result<Eye, String> {
    let w = Wave::new(sig, range.0, range.1)?;
    let (found, level) = w.edges_at(o.level)?;
    if found.len() < FEWEST {
        return Err(format!(
            "`{}` has {} edges in this range; at least {FEWEST} are needed",
            sig.name,
            found.len()
        ));
    }
    let ticks = match clock {
        Some(c) => {
            let (e, _) = Wave::new(c, range.0, range.1)?.edges_at(None)?;
            let up: Vec<f64> = e.iter().filter(|e| e.1).map(|e| e.0).collect();
            if up.len() < FEWEST {
                return Err(format!(
                    "the clock `{}` has too few edges in this range",
                    c.name
                ));
            }
            Some(up)
        }
        None => None,
    };
    let t: Vec<f64> = found.iter().map(|e| e.0).collect();
    let (starts, bit) = places(&t, w.end(), ticks.as_deref(), o)?;
    if starts.len() < 2 {
        return Err("the range is shorter than two bits".into());
    }
    // the place nearest to a time
    let near = |t: f64| {
        let k = starts.partition_point(|s| *s < t).min(starts.len() - 1);
        match k.checked_sub(1) {
            Some(j) if t - starts[j] < starts[k] - t => j,
            _ => k,
        }
    };
    let mut changes = vec![false; starts.len()];
    let edges: Vec<Edge> = found
        .iter()
        .map(|(t, rising)| {
            let k = near(*t);
            changes[k] = true;
            Edge {
                t: *t,
                rising: *rising,
                late: t - starts[k],
            }
        })
        // the clock can start later or end earlier
        .filter(|e| e.late.abs() <= 0.6 * bit)
        .collect();
    let late = || edges.iter().map(|e| e.late);
    let side = |up: bool| {
        mean(edges.iter().filter(move |e| e.rising == up).map(|e| e.late))
    };
    let (lo, hi) = limits(late());
    let pp = (hi - lo).max(0.0);

    let middle: Vec<(usize, f64)> = starts
        .iter()
        .enumerate()
        .filter_map(|(k, s)| Some((k, w.at(s + bit / 2.0)?)))
        .collect();
    let mut keep = Vec::new();
    // the traces that limit the eye are always drawn
    for e in edges
        .iter()
        .filter(|e| e.late == lo || e.late == hi)
        .take(4)
    {
        keep.push(near(e.t));
    }
    let opening = open(&w, &starts, bit, level, &middle, &changes, &mut keep);
    let every = starts.len().div_ceil(TRACES);
    keep.extend((0..starts.len()).step_by(every));
    keep.sort_unstable();
    keep.dedup();
    let traces = keep
        .into_iter()
        .filter_map(|k| trace(&w, starts[k], bit))
        .collect();
    Ok(Eye {
        bit,
        level,
        range,
        bits: middle.len(),
        rms: spread(late()),
        pp,
        skew: side(true) - side(false),
        clock: periods(&edges, bit),
        opening,
        traces,
        edges,
    })
}

fn open(
    w: &Wave,
    starts: &[f64],
    bit: f64,
    level: f64,
    middle: &[(usize, f64)],
    changes: &[bool],
    keep: &mut Vec<usize>,
) -> Result<Opening, String> {
    let part =
        |up: bool| middle.iter().copied().filter(move |m| (m.1 >= level) == up);
    let lowest = part(true).min_by(|a, b| a.1.total_cmp(&b.1));
    let highest = part(false).max_by(|a, b| a.1.total_cmp(&b.1));
    let (Some(low), Some(high)) = (lowest, highest) else {
        return Err(
            "there is no eye: the bits are all ones, or all zeros".into()
        );
    };
    keep.extend([low.0, high.0]);
    let of = |up: bool| part(up).map(|m| m.1);
    let (one, zero) = (mean(of(true)), mean(of(false)));
    let noise = spread(of(true)) + spread(of(false));
    let cross = mean(
        starts
            .iter()
            .zip(changes)
            .filter(|(_, c)| **c)
            .filter_map(|(s, _)| {
                // a bit that changes starts between its two levels
                w.at(*s).filter(|_| w.at(s + bit / 2.0).is_some())
            })
            .collect::<Vec<_>>()
            .into_iter(),
    );
    Ok(Opening {
        one,
        zero,
        height: low.1 - high.1,
        // rounding is no noise
        q: if noise > 1e-9 * (one - zero) {
            (one - zero) / noise
        } else {
            f64::INFINITY
        },
        crossing: 100.0 * (cross - zero) / (one - zero),
    })
}

fn trace(w: &Wave, start: f64, bit: f64) -> Option<Vec<(f64, f64)>> {
    let (a, b) = (start - bit / 2.0, start + 1.5 * bit);
    if a < 0.0 || b > w.end() {
        return None;
    }
    let mut p = w.piece(a, b)?;
    if p.len() > POINTS {
        p = (0..=POINTS)
            .filter_map(|i| {
                let t = a + (b - a) * i as f64 / POINTS as f64;
                Some((t, w.at(t)?))
            })
            .collect();
    }
    Some(p.into_iter().map(|(t, y)| ((t - start) / bit, y)).collect())
}

impl Eye {
    pub fn opening(&self) -> Result<&Opening, String> {
        self.opening.as_ref().map_err(Clone::clone)
    }

    /// The time in a bit without edges, at the deciding level.
    pub fn width(&self) -> f64 {
        (self.bit - self.pp).max(0.0)
    }

    /// Name and value of each reading; `unit` is the signal's.
    pub fn rows(&self, unit: &str) -> Vec<(&'static str, String)> {
        let time = |t: f64| si6(t, "s");
        let share = |t: f64| {
            format!("{} ({:.2} % of a bit)", time(t), 100.0 * t / self.bit)
        };
        let mut rows = vec![
            (
                "Bit",
                format!("{} ({})", time(self.bit), si6(1.0 / self.bit, "b/s")),
            ),
            (
                "Bits, edges",
                format!("{}, {}", self.bits, self.edges.len()),
            ),
        ];
        match &self.opening {
            Ok(o) => {
                let height = if o.height > 0.0 {
                    si6(o.height, unit)
                } else {
                    format!("closed ({})", si6(o.height, unit))
                };
                let q = if o.q.is_finite() {
                    format!("{:.2}", o.q)
                } else {
                    "no noise".into()
                };
                rows.extend([
                    ("Eye height", height),
                    ("Eye width", share(self.width())),
                    (
                        "One, zero",
                        format!("{}, {}", si6(o.one, unit), si6(o.zero, unit)),
                    ),
                    ("Q factor", q),
                    ("Crossing", format!("{:.1} %", o.crossing)),
                ]);
            }
            Err(e) => rows.push(("Eye", e.clone())),
        }
        rows.extend([
            ("Jitter RMS", share(self.rms)),
            ("Jitter p-p", share(self.pp)),
            ("Rise - fall", time(self.skew)),
        ]);
        if let Some(c) = &self.clock {
            rows.extend([
                (
                    "Clock",
                    format!(
                        "{} ({})",
                        si6(1.0 / c.period, "Hz"),
                        time(c.period)
                    ),
                ),
                (
                    "Period jitter",
                    format!("{} RMS, {} p-p", time(c.rms), time(c.pp)),
                ),
                (
                    "Cycle to cycle",
                    format!(
                        "{} RMS, {} largest",
                        time(c.cycle_rms),
                        time(c.cycle_max)
                    ),
                ),
            ]);
        }
        rows
    }

    /// How many edges are how late: the middle of each bar (seconds) and
    /// its count.
    pub fn histogram(&self) -> Vec<(f64, usize)> {
        let late = || self.edges.iter().map(|e| e.late);
        let n = ((self.edges.len() as f64).sqrt() as usize).clamp(11, 61) | 1;
        let (lo, hi) = limits(late());
        let half = lo.abs().max(hi.abs()).max(1e-6 * self.bit);
        let size = 2.0 * half / n as f64;
        let mut bars = vec![0usize; n];
        for l in late() {
            let k = ((l + half) / size) as usize;
            bars[k.min(n - 1)] += 1;
        }
        bars.into_iter()
            .enumerate()
            .map(|(k, c)| ((k as f64 + 0.5) * size - half, c))
            .collect()
    }

    /// The lowest and highest value that is drawn, with some room.
    pub fn y_range(&self) -> (f64, f64) {
        let (lo, hi) = limits(self.traces.iter().flatten().map(|p| p.1));
        if lo >= hi || !lo.is_finite() {
            return (self.level - 1.0, self.level + 1.0);
        }
        let room = 0.06 * (hi - lo);
        (lo - room, hi + room)
    }

    /// Every edge as a table.
    pub fn csv(&self) -> String {
        let mut s = String::from("time (s),edge,late (s)\n");
        let from = seconds(self.range.0);
        for e in &self.edges {
            let edge = if e.rising { "rise" } else { "fall" };
            s.push_str(&format!("{:e},{edge},{:e}\n", from + e.t, e.late));
        }
        s
    }

    /// The eye, the jitter's histogram and the readings as a picture.
    pub fn svg(&self, title: &str, unit: &str) -> String {
        const W: f64 = 960.0;
        const H: f64 = 580.0;
        const X: f64 = 78.0;
        const EYE: (f64, f64) = (560.0, 360.0);
        const TOP: f64 = 40.0;
        const BARS: (f64, f64) = (440.0, 90.0);
        let mut s = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{W}\" \
             height=\"{H}\" viewBox=\"0 0 {W} {H}\" \
             font-family=\"Helvetica, Arial, sans-serif\" font-size=\"11\">\n\
             <rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n\
             <text x=\"10\" y=\"20\" font-size=\"13\" font-weight=\"bold\" \
             fill=\"#1f2328\">{}</text>\n",
            esc(title)
        );
        let text = |x: f64, y: f64, anchor: &str, t: &str| {
            format!(
                "<text x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\" \
                 fill=\"#57606a\">{}</text>\n",
                esc(t)
            )
        };
        let line = |a: (f64, f64), b: (f64, f64), color: &str| {
            format!(
                "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" \
                 stroke=\"{color}\"/>\n",
                a.0, a.1, b.0, b.1
            )
        };
        let (lo, hi) = self.y_range();
        let px = |u: f64| X + (u + 0.5) / 2.0 * EYE.0;
        let py = |v: f64| TOP + (hi - v) / (hi - lo) * EYE.1;
        for v in nice_ticks(lo, hi, 6) {
            s += &line((X, py(v)), (X + EYE.0, py(v)), "#e5e7eb");
            s += &text(X - 6.0, py(v) + 4.0, "end", &si(v, unit));
        }
        for k in -2..=6 {
            let u = f64::from(k) / 4.0;
            s += &line((px(u), TOP), (px(u), TOP + EYE.1), "#e5e7eb");
            if k % 2 == 0 {
                let t = si(u * self.bit, "s");
                s += &text(px(u), TOP + EYE.1 + 14.0, "middle", &t);
            }
        }
        for t in &self.traces {
            let mut d = String::new();
            for (i, (u, v)) in t.iter().enumerate() {
                let c = if i == 0 { 'M' } else { 'L' };
                d += &format!("{c}{:.1} {:.1}", px(*u), py(*v));
            }
            s += &format!(
                "<path d=\"{d}\" fill=\"none\" stroke=\"#0b62a4\" \
                 stroke-width=\"0.6\" stroke-opacity=\"0.35\"/>\n"
            );
        }
        s += &format!(
            "<rect x=\"{X}\" y=\"{TOP}\" width=\"{}\" height=\"{}\" \
             fill=\"none\" stroke=\"#d0d7de\"/>\n",
            EYE.0, EYE.1
        );
        let bars = self.histogram();
        let most = bars.iter().map(|b| b.1).max().unwrap_or(1).max(1) as f64;
        let wide = EYE.0 / bars.len() as f64;
        for (k, (_, n)) in bars.iter().enumerate() {
            let h = *n as f64 / most * BARS.1;
            s += &format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" \
                 height=\"{h:.1}\" fill=\"#0b62a4\"/>\n",
                X + k as f64 * wide,
                BARS.0 + BARS.1 - h,
                (wide - 1.0).max(1.0)
            );
        }
        let base = BARS.0 + BARS.1;
        s += &line((X, base), (X + EYE.0, base), "#d0d7de");
        let half = bars.last().map_or(0.0, |b| b.0)
            + bars.get(1).map_or(0.0, |b| (b.0 - bars[0].0) / 2.0);
        for u in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            let x = X + (u + 1.0) / 2.0 * EYE.0;
            s += &text(x, base + 14.0, "middle", &si(u * half, "s"));
        }
        s += &text(X, BARS.0 - 4.0, "start", "Edges: how late they are");
        for (i, (what, value)) in self.rows(unit).iter().enumerate() {
            let y = TOP + 12.0 + 32.0 * i as f64;
            s += &text(X + EYE.0 + 20.0, y, "start", what);
            s += &format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" font-weight=\"bold\" \
                 fill=\"#1f2328\">{}</text>\n",
                X + EYE.0 + 20.0,
                y + 14.0,
                esc(value)
            );
        }
        s + "</svg>\n"
    }

    /// The picture, or the edges as a table, as a file.
    pub fn encode(
        &self,
        title: &str,
        unit: &str,
        ext: &str,
    ) -> Result<Vec<u8>, String> {
        let ext = ext.to_ascii_lowercase();
        if ext == "csv" {
            return Ok(self.csv().into_bytes());
        }
        if !FILES.contains(&ext.as_str()) {
            return Err(format!(
                "the output must end in .{}",
                FILES.join(", .")
            ));
        }
        let sheet = crate::vector::Sheet::Plot;
        crate::vector::encode(&self.svg(title, unit), &ext, sheet)
    }
}

/// Endings of the files [`Eye::encode`] writes.
pub const FILES: [&str; 6] = ["svg", "pdf", "png", "eps", "ps", "csv"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Val, measure::zs};

    /// Numbers that look random, the same every time.
    struct Noise(u64);

    impl Noise {
        fn bits(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        /// From -1 to 1.
        fn next(&mut self) -> f64 {
            (self.bits() >> 12) as f64 / (1u64 << 51) as f64 - 1.0
        }
    }

    fn sig(name: &str, points: &[(f64, f64)]) -> Sig {
        Sig {
            name: name.into(),
            changes: points
                .iter()
                .map(|(t, y)| (zs(*t).unwrap(), Val::Real(*y)))
                .collect(),
            linear: true,
        }
    }

    const NS: f64 = 1e-9;

    /// `n` bits of 1 ns from 0.1 to 1.1 V, edges of 100 ps, moved by
    /// `late(bit)`; also a clock with its edges in the middle of the bits.
    fn data(
        n: usize,
        next: &mut dyn FnMut(usize) -> bool,
        late: &mut dyn FnMut(usize, bool) -> f64,
    ) -> (Sig, Sig, Zs) {
        let mut p = vec![(0.0, 0.1)];
        let mut clock = vec![(0.0, 0.0)];
        let mut was = false;
        for i in 0..n {
            let t = (i as f64 + 1.0) * NS;
            let b = next(i);
            if b != was {
                let t = t + late(i, b);
                let (y0, y1) = if b { (0.1, 1.1) } else { (1.1, 0.1) };
                p.push((t - 0.05 * NS, y0));
                p.push((t + 0.05 * NS, y1));
                was = b;
            }
            clock.push((t + 0.49 * NS, 0.0));
            clock.push((t + 0.51 * NS, 1.0));
            clock.push((t + 0.89 * NS, 1.0));
            clock.push((t + 0.91 * NS, 0.0));
        }
        let end = (n as f64 + 1.0) * NS;
        p.push((end, if was { 1.1 } else { 0.1 }));
        clock.push((end, 0.0));
        (sig("d", &p), sig("clk", &clock), zs(end).unwrap())
    }

    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() <= by, "{a} is not {b} (±{by})");
    }

    #[test]
    fn a_clean_eye_is_open() {
        let mut r = Noise(7);
        let (d, clk, end) =
            data(2000, &mut |_| r.bits() >> 40 & 1 == 1, &mut |_, _| 0.0);
        for (clock, o) in [
            (None, Options::default()),
            (None, Options::parse("1G", "0.6").unwrap()),
            (None, Options::parse("1ns", "").unwrap()),
            (Some(&clk), Options::default()),
        ] {
            let e = of_signal(&d, clock, (0, end), &o).unwrap();
            near(e.bit, NS, 1e-15);
            near(e.pp, 0.0, 1e-15);
            near(e.width(), NS, 1e-14);
            let p = e.opening().unwrap();
            near(p.height, 1.0, 1e-9);
            near(p.crossing, 50.0, 0.1);
            assert!(p.q.is_infinite());
            assert!(e.clock.is_none());
            assert!(e.traces.len() > 500 && e.traces.len() < 620);
        }
    }

    #[test]
    fn jitter_is_what_was_put_in() {
        let mut r = Noise(3);
        let mut j = Noise(99);
        let mut all = Vec::new();
        let (d, clk, end) =
            data(4000, &mut |_| r.bits() >> 40 & 1 == 1, &mut |_, up| {
                // even noise of ±50 ps, and rising edges 20 ps later
                let l = 0.05 * NS * j.next() + if up { 0.02 * NS } else { 0.0 };
                all.push(l);
                l
            });
        let (lo, hi) = limits(all.iter().copied());
        let rms = spread(all.iter().copied());
        for clock in [None, Some(&clk)] {
            let e =
                of_signal(&d, clock, (0, end), &Options::default()).unwrap();
            near(e.bit, NS, 1e-14);
            near(e.rms, rms, 0.5e-12);
            // without a clock the fit follows some of the noise
            near(e.pp, hi - lo, 4e-12);
            near(e.skew, 20e-12, 3e-12);
            near(e.width(), NS - (hi - lo), 4e-12);
            let bars = e.histogram();
            assert_eq!(bars.iter().map(|b| b.1).sum::<usize>(), e.edges.len());
            assert!(bars[bars.len() / 2].1 > 10);
        }
    }

    #[test]
    fn a_clock_has_periods() {
        let mut j = Noise(5);
        let mut ups = Vec::new();
        let (d, _, end) = data(1000, &mut |i| i % 2 == 0, &mut |i, up| {
            let l = 0.03 * NS * j.next();
            if up {
                ups.push(i as f64 * NS + l);
            }
            l
        });
        let e = of_signal(&d, None, (0, end), &Options::default()).unwrap();
        let c = e.clock.unwrap();
        near(c.period, 2.0 * NS, 1e-13);
        let p: Vec<f64> = ups.windows(2).map(|w| w[1] - w[0]).collect();
        near(c.rms, spread(p.iter().copied()), 1e-15);
        let most = p
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f64::max);
        near(c.cycle_max, most, 1e-15);
        assert!(c.cycle_rms > c.rms);
    }

    #[test]
    fn a_slow_channel_closes_the_eye() {
        // an RC of 1.5 bits, seen through its exact response
        let mut r = Noise(11);
        let tau = 1.5 * NS;
        let (mut y, mut p) = (0.0, vec![(0.0, 0.0)]);
        for i in 0..1000 {
            let to = f64::from(u8::from(r.bits() >> 40 & 1 == 1));
            for k in 1..=20 {
                y = to + (y - to) * (-NS / 20.0 / tau).exp();
                p.push(((i as f64 + f64::from(k) / 20.0) * NS, y));
            }
        }
        let end = zs(1000.0 * NS).unwrap();
        let o = Options::parse("1G", "0.5").unwrap();
        let e = of_signal(&sig("v(o)", &p), None, (0, end), &o).unwrap();
        let h = e.opening().unwrap();
        assert!(h.height < 0.1 && h.q < 5.0, "{h:?}");
        assert!(e.pp > 0.2 * NS);
        assert!(e.rows("V").iter().any(|r| r.0 == "Eye height"));
    }

    #[test]
    fn pictures_tables_and_errors() {
        let mut r = Noise(7);
        let (d, _, end) =
            data(200, &mut |_| r.bits() >> 40 & 1 == 1, &mut |_, _| 0.0);
        let e = of_signal(&d, None, (0, end), &Options::default()).unwrap();
        for ext in ["svg", "pdf", "csv", "eps"] {
            assert!(e.encode("t", "V", ext).unwrap().len() > 1000, "{ext}");
        }
        assert!(e.encode("t", "V", "txt").is_err());
        let flat = sig("f", &[(0.0, 1.0), (NS, 1.0)]);
        let o = Options::default();
        assert!(of_signal(&flat, None, (0, end), &o).is_err());
        assert!(of_signal(&d, Some(&flat), (0, end), &o).is_err());
        assert!(Options::parse("0", "").is_err());
        // a rate that is far too high
        let o = Options::parse("1e18", "").unwrap();
        assert!(of_signal(&d, None, (0, end), &o).is_err());
    }
}
