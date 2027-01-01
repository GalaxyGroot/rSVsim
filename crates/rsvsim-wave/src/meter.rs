//! Measurements at a place on a signal: the edge, pulse or period there, or
//! two points of it (the window's Measure tool), and the same as ngspice
//! `.meas` lines.

use serde::{Deserialize, Serialize};

use crate::{
    Sig, Val, Zs,
    measure::{Wave, seconds},
    plot::value_at,
    xy::si,
};

/// What to measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Rise or fall time, 10 % to 90 %, and the slew rate.
    Edge,
    /// How long the signal stays high or low.
    Width,
    /// Period, frequency and duty cycle.
    Period,
    /// Two points: time and value between them.
    Points,
}

impl Kind {
    pub const ALL: [(Kind, &'static str, &'static str); 4] = [
        (
            Kind::Edge,
            "Rise / fall time",
            "10 % to 90 % of the edge nearest to the mouse, and its slew rate",
        ),
        (
            Kind::Width,
            "Pulse width",
            "How long the signal stays high or low there",
        ),
        (
            Kind::Period,
            "Period and frequency",
            "The period there, with its frequency and duty cycle",
        ),
        (
            Kind::Points,
            "Two points",
            "Click two points, also on two signals (a delay); they snap to \
             the middle of an edge",
        ),
    ];
}

/// A measurement kept on the waves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Meter {
    pub kind: Kind,
    pub signal: String,
    /// The place (zs): any time in the pulse, or near the edge.
    pub at: f64,
    /// The second point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    /// The second point's signal, if it is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
}

/// A signal's levels and its edges through the middle.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub low: f64,
    pub high: f64,
    /// Time, and whether it rises. For a bus: every change.
    pub edges: Vec<(Zs, bool)>,
    /// Several bits: it changes, but is not high or low.
    pub bus: bool,
}

/// A measurement's result.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    /// The two points: time and value.
    pub from: (Zs, f64),
    pub to: (Zs, f64),
    /// The result, as shown (`rise 1.2 ns`).
    pub text: String,
    /// More of it (`1.2 GV/s`).
    pub detail: String,
}

impl Shape {
    pub fn new(sig: &Sig, end: Zs) -> Result<Shape, String> {
        let bus = !sig.linear
            && sig
                .changes
                .iter()
                .any(|(_, v)| matches!(v, Val::Bits(b) if b.len() > 1));
        if bus {
            let mut last: Option<Val> = None;
            let mut edges = Vec::new();
            for (t, v) in &sig.changes {
                let v = Some(v);
                if last != v {
                    edges.push((t, true));
                }
                last = v;
            }
            return Ok(Shape {
                low: 0.0,
                high: 0.0,
                edges,
                bus,
            });
        }
        let wave = Wave::new(sig, 0, end)?;
        let (low, high) = wave.levels()?;
        Ok(Shape {
            low,
            high,
            edges: wave.edge_times()?,
            bus,
        })
    }

    pub fn middle(&self) -> f64 {
        (self.low + self.high) / 2.0
    }

    /// The edge nearest to `t`: its number.
    fn nearest(&self, t: Zs) -> Option<usize> {
        let k = self.edges.partition_point(|e| e.0 < t);
        [k.checked_sub(1), Some(k)]
            .into_iter()
            .flatten()
            .filter(|k| *k < self.edges.len())
            .min_by_key(|k| self.edges[*k].0.abs_diff(t))
    }

    /// The edge nearest to `t` within `tol`.
    pub fn snap(&self, t: Zs, tol: Zs) -> Option<Zs> {
        let e = self.edges.get(self.nearest(t)?)?.0;
        (e.abs_diff(t) <= tol).then_some(e)
    }
}

/// When the line from `a` to `b` is at `level`.
fn crossing(a: (Zs, f64), b: (Zs, f64), level: f64) -> Zs {
    let k = ((level - a.1) / (b.1 - a.1)).clamp(0.0, 1.0);
    a.0 + (k * b.0.saturating_sub(a.0) as f64).round() as Zs
}

fn sample(sig: &Sig, k: usize) -> Option<(Zs, f64)> {
    let (t, v) = sig.changes.get(k)?;
    Some((t, v.as_f64()?))
}

/// Where edge `k` passes 10 % and 90 % of the height, in that order.
fn ten_ninety(
    sig: &Sig,
    s: &Shape,
    k: usize,
) -> Option<((Zs, f64), (Zs, f64))> {
    let (te, rising) = *s.edges.get(k)?;
    let d = (s.high - s.low) * 0.1;
    // a falling edge is a rising one upside down
    let sign = if rising { 1.0 } else { -1.0 };
    let (start, stop) = if rising {
        (s.low + d, s.high - d)
    } else {
        (s.high - d, s.low + d)
    };
    let before = k.checked_sub(1).map_or(0, |k| s.edges[k].0);
    let after = s.edges.get(k + 1).map_or(Zs::MAX, |e| e.0);
    let mut j = sig.changes.partition_point(|c| c <= te).checked_sub(1)?;
    let mut p = sample(sig, j)?;
    while p.1 * sign >= start * sign {
        if p.0 < before {
            return None;
        }
        j = j.checked_sub(1)?;
        p = sample(sig, j)?;
    }
    let from = crossing(p, sample(sig, j + 1)?, start);
    let mut i = j + 1;
    let mut q = sample(sig, i)?;
    while q.1 * sign < stop * sign {
        if q.0 > after {
            return None;
        }
        p = q;
        i += 1;
        q = sample(sig, i)?;
    }
    if i > j + 1 {
        p = sample(sig, i - 1)?;
    }
    Some(((from, start), (crossing(p, q, stop), stop)))
}

fn time(t: Zs) -> String {
    si(seconds(t), "s")
}

/// A value with its unit; `500 m` alone would read as metres.
pub fn number(v: f64, unit: &str) -> String {
    match unit {
        "" => crate::plot::short_num(v),
        "%" | "dB" | "°" => format!("{} {unit}", crate::plot::short_num(v)),
        _ => si(v, unit),
    }
}

/// Measure the edge, pulse or period of `sig` at `t`.
pub fn read(
    kind: Kind,
    sig: &Sig,
    shape: &Shape,
    unit: &str,
    t: Zs,
) -> Result<Reading, String> {
    let mid = shape.middle();
    match kind {
        Kind::Edge => {
            if !sig.linear {
                return Err("a digital signal has no rise time".into());
            }
            let k = shape.nearest(t).ok_or("no edge")?;
            let (from, to) = ten_ninety(sig, shape, k)
                .ok_or("this edge does not reach 10 % and 90 %")?;
            let dt = to.0.saturating_sub(from.0);
            let what = if shape.edges[k].1 { "rise" } else { "fall" };
            let detail = if dt == 0 {
                String::new()
            } else {
                let per = if unit.is_empty() { "1" } else { unit };
                si((to.1 - from.1) / seconds(dt), &format!("{per}/s"))
            };
            Ok(Reading {
                from,
                to,
                text: format!("{what} {}", time(dt)),
                detail,
            })
        }
        Kind::Width => {
            let k = shape.edges.partition_point(|e| e.0 <= t);
            let (Some(a), Some(b)) = (
                k.checked_sub(1).and_then(|k| shape.edges.get(k)),
                shape.edges.get(k),
            ) else {
                return Err("no complete pulse here".into());
            };
            let what = match (shape.bus, a.1) {
                (true, _) => "stable",
                (_, true) => "high",
                (_, false) => "low",
            };
            Ok(Reading {
                from: (a.0, mid),
                to: (b.0, mid),
                text: format!("{what} {}", time(b.0 - a.0)),
                detail: String::new(),
            })
        }
        Kind::Period => {
            if shape.bus {
                return Err("a bus has no period".into());
            }
            let k = shape.edges.partition_point(|e| e.0 <= t);
            let a = shape.edges[..k].iter().rev().find(|e| e.1);
            let b = shape.edges[k..].iter().find(|e| e.1);
            let (Some(a), Some(b)) = (a, b) else {
                return Err("no complete period here".into());
            };
            let fall = shape
                .edges
                .iter()
                .find(|e| e.0 > a.0 && !e.1)
                .map_or(b.0, |e| e.0);
            let dt = b.0 - a.0;
            Ok(Reading {
                from: (a.0, mid),
                to: (b.0, mid),
                text: format!("period {}", time(dt)),
                detail: format!(
                    "{}, duty {:.1} %",
                    si(1.0 / seconds(dt), "Hz"),
                    100.0 * (fall - a.0) as f64 / dt as f64
                ),
            })
        }
        Kind::Points => Err("two points are needed".into()),
    }
}

/// Measure from a point of `a` to a point of `b`, each with its unit.
pub fn between(
    (a, unit_a, ta): (&Sig, &str, Zs),
    (b, unit_b, tb): (&Sig, &str, Zs),
) -> Result<Reading, String> {
    let at = |s: &Sig, t| {
        value_at(s, t).ok_or(format!("`{}` has no value there", s.name))
    };
    let (ya, yb) = (at(a, ta)?, at(b, tb)?);
    let sign = if tb < ta { "−" } else { "" };
    let dt = ta.abs_diff(tb);
    let analog = a.linear && b.linear && unit_a == unit_b;
    Ok(Reading {
        from: (ta, ya),
        to: (tb, yb),
        text: format!("Δt {sign}{}", time(dt)),
        detail: if analog {
            format!("Δ {}", number(yb - ya, unit_a))
        } else {
            String::new()
        },
    })
}

/// What a table shows of a signal in a range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    pub rms: f64,
}

impl Stats {
    pub fn new(sig: &Sig, from: Zs, to: Zs) -> Result<Stats, String> {
        let w = Wave::new(sig, from, to)?;
        Ok(Stats {
            min: w.min(),
            max: w.max(),
            avg: w.average(),
            rms: w.rms(),
        })
    }
}

/// The slope of an analog signal at `t`, per second.
pub fn slope_at(sig: &Sig, t: Zs) -> Option<f64> {
    if !sig.linear {
        return None;
    }
    let k = sig.changes.partition_point(|c| c <= t);
    // on the last sample: the slope up to it
    let k = k.min(sig.changes.len().checked_sub(1)?);
    let (a, b) = (sample(sig, k.checked_sub(1)?)?, sample(sig, k)?);
    let dt = seconds(b.0.checked_sub(a.0).filter(|d| *d > 0)?);
    Some((b.1 - a.1) / dt)
}

/// `n` digits, short.
fn digits(v: f64, n: usize) -> String {
    let v: f64 = format!("{v:.*e}", n - 1).parse().unwrap_or(v);
    if v == 0.0 || (1e-3..1e6).contains(&v.abs()) {
        v.to_string()
    } else {
        format!("{v:e}")
    }
}

/// `v(out) VAL=0.9 RISE=3`: the crossing of `level` nearest to `t`, counted
/// as ngspice does.
fn event(sig: &Sig, level: f64, rising: bool, t: Zs) -> Option<String> {
    // the level as it is written, so that both count the same
    let val = digits(level, 6);
    let level: f64 = val.parse().ok()?;
    let mut best: Option<(Zs, usize)> = None;
    let mut n = 0;
    for k in 1..sig.changes.len() {
        let (Some(a), Some(b)) = (sample(sig, k - 1), sample(sig, k)) else {
            continue;
        };
        let hit = if rising {
            a.1 < level && b.1 >= level
        } else {
            a.1 > level && b.1 <= level
        };
        if hit {
            n += 1;
            let d = crossing(a, b, level).abs_diff(t);
            if best.is_none_or(|(old, _)| d < old) {
                best = Some((d, n));
            }
        }
    }
    let way = if rising { "RISE" } else { "FALL" };
    best.map(|(_, n)| format!("{} VAL={val} {way}={n}", sig.name))
}

/// The measurement as ngspice `.meas` lines; `n` makes their names unique.
/// `other`: the second point's signal.
pub fn spice(
    m: &Meter,
    r: &Reading,
    (sig, shape): (&Sig, &Shape),
    (other, other_shape): (&Sig, &Shape),
    n: usize,
) -> Result<String, String> {
    if !sig.linear || !other.linear {
        return Err(".meas needs signals of an analog simulation".into());
    }
    let short: String = sig
        .name
        .trim_end_matches(')')
        .rsplit(['(', '.'])
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let id = format!("{short}_{n}").to_lowercase();
    let lost = || "this crossing is not in the signal".to_string();
    let trig = |what: &str, a: Option<String>, b: Option<String>| {
        Ok(format!(
            ".meas tran {what}_{id} TRIG {} TARG {}",
            a.ok_or_else(lost)?,
            b.ok_or_else(lost)?
        ))
    };
    // whether the shape's edge at `t` rises
    let edge =
        |s: &Shape, t: Zs| s.edges.iter().find(|e| e.0 == t).map(|e| e.1);
    let ((t0, y0), (t1, y1)) = (r.from, r.to);
    match m.kind {
        Kind::Edge => {
            let up = y1 > y0;
            trig(
                if up { "rise" } else { "fall" },
                event(sig, y0, up, t0),
                event(sig, y1, up, t1),
            )
        }
        Kind::Width => {
            let up = edge(shape, t0).ok_or_else(lost)?;
            trig(
                if up { "high" } else { "low" },
                event(sig, y0, up, t0),
                event(sig, y1, !up, t1),
            )
        }
        Kind::Period => {
            let line = trig(
                "period",
                event(sig, y0, true, t0),
                event(sig, y1, true, t1),
            )?;
            Ok(format!(
                "{line}\n.meas tran freq_{id} PARAM='1/period_{id}'"
            ))
        }
        Kind::Points => {
            if let (Some(a), Some(b)) = (edge(shape, t0), edge(other_shape, t1))
            {
                return trig(
                    "delay",
                    event(sig, shape.middle(), a, t0),
                    event(other, other_shape.middle(), b, t1),
                );
            }
            let find = |what: &str, s: &Sig, t| {
                format!(
                    ".meas tran {what}_{id} FIND {} AT={}",
                    s.name,
                    digits(seconds(t), 9)
                )
            };
            Ok(format!(
                "{}\n{}\n.meas tran diff_{id} PARAM='to_{id}-from_{id}'",
                find("from", sig, t0),
                find("to", other, t1)
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: Zs = 1_000_000_000_000;

    fn sig(points: &[(Zs, f64)]) -> Sig {
        Sig {
            name: "v(out)".into(),
            changes: points
                .iter()
                .map(|(t, y)| (t * NS, Val::Real(*y)))
                .collect(),
            linear: true,
        }
    }

    /// Low 0 V, high 2 V; rises in 10 ns, falls in 20 ns; period 100 ns.
    fn pulses() -> Sig {
        let mut p = Vec::new();
        for k in 0..3 {
            let t = k * 100;
            p.extend([
                (t, 0.0),
                (t + 10, 0.0),
                (t + 20, 2.0),
                (t + 50, 2.0),
                (t + 70, 0.0),
            ]);
        }
        p.push((300, 0.0));
        sig(&p)
    }

    fn at(kind: Kind, ns: Zs) -> Result<Reading, String> {
        let s = pulses();
        let shape = Shape::new(&s, 300 * NS)?;
        read(kind, &s, &shape, "V", ns * NS)
    }

    #[test]
    fn measures_the_edge_pulse_and_period_at_a_place() {
        let r = at(Kind::Edge, 12).unwrap();
        assert_eq!((r.from.0, r.to.0), (11 * NS, 19 * NS));
        assert_eq!(
            (r.text.as_str(), r.detail.as_str()),
            ("rise 8 ns", "200 MV/s")
        );
        let r = at(Kind::Edge, 175).unwrap();
        assert_eq!((r.from.0, r.to.0), (152 * NS, 168 * NS));
        assert_eq!(
            (r.text.as_str(), r.detail.as_str()),
            ("fall 16 ns", "-100 MV/s")
        );
        let r = at(Kind::Width, 30).unwrap();
        assert_eq!((r.from.0, r.to.0), (15 * NS, 60 * NS));
        assert_eq!(r.text, "high 45 ns");
        assert_eq!(at(Kind::Width, 80).unwrap().text, "low 55 ns");
        assert!(at(Kind::Width, 5).is_err() && at(Kind::Width, 290).is_err());
        let r = at(Kind::Period, 90).unwrap();
        assert_eq!(
            (r.text.as_str(), r.detail.as_str()),
            ("period 100 ns", "10 MHz, duty 45.0 %")
        );
        assert!(at(Kind::Period, 250).is_err());
    }

    #[test]
    fn a_jump_and_a_cut_edge() {
        // two samples at one time
        let s = sig(&[(0, 0.0), (10, 0.0), (10, 1.0), (20, 1.0)]);
        let shape = Shape::new(&s, 20 * NS).unwrap();
        let r = read(Kind::Edge, &s, &shape, "V", 0).unwrap();
        assert_eq!((r.from.0, r.to.0), (10 * NS, 10 * NS));
        assert!(r.detail.is_empty());
        // flat: nothing to measure
        assert!(Shape::new(&sig(&[(0, 1.0), (9, 1.0)]), 9 * NS).is_err());
        assert!(Shape::new(&sig(&[]), 9 * NS).is_err());
    }

    #[test]
    fn digital_signals() {
        let bits = |v: &[(Zs, &str)]| Sig {
            name: "d".into(),
            changes: v
                .iter()
                .map(|(t, b)| (t * NS, Val::Bits((*b).into())))
                .collect(),
            linear: false,
        };
        let clk = bits(&[(0, "0"), (5, "1"), (10, "0"), (15, "1"), (20, "0")]);
        let s = Shape::new(&clk, 25 * NS).unwrap();
        let get = |k| read(k, &clk, &s, "", 7 * NS);
        assert_eq!(get(Kind::Width).unwrap().text, "high 5 ns");
        assert_eq!(get(Kind::Period).unwrap().detail, "100 MHz, duty 50.0 %");
        assert!(get(Kind::Edge).is_err());
        let bus = bits(&[(0, "00"), (5, "xx"), (12, "10"), (20, "11")]);
        let s = Shape::new(&bus, 25 * NS).unwrap();
        let r = read(Kind::Width, &bus, &s, "", 13 * NS).unwrap();
        assert_eq!(r.text, "stable 8 ns");
        assert!(read(Kind::Period, &bus, &s, "", 13 * NS).is_err());
    }

    #[test]
    fn two_points_and_the_table() {
        let s = pulses();
        let r = between((&s, "V", 15 * NS), (&s, "V", 60 * NS)).unwrap();
        assert_eq!((r.text.as_str(), r.detail.as_str()), ("Δt 45 ns", "Δ 0 V"));
        let r = between((&s, "V", 20 * NS), (&s, "V", 10 * NS)).unwrap();
        assert_eq!(
            (r.text.as_str(), r.detail.as_str()),
            ("Δt −10 ns", "Δ -2 V")
        );
        let t = Stats::new(&s, 20 * NS, 50 * NS).unwrap();
        assert_eq!((t.min, t.max, t.avg, t.rms), (2.0, 2.0, 2.0, 2.0));
        assert!((slope_at(&s, 12 * NS).unwrap() - 2e8).abs() < 1.0);
        assert_eq!(slope_at(&s, 30 * NS), Some(0.0));
        assert_eq!(slope_at(&sig(&[]), 0), None);
    }

    #[test]
    fn writes_meas_lines() {
        let s = pulses();
        let shape = Shape::new(&s, 300 * NS).unwrap();
        let line = |kind, ns: Zs| {
            let m = Meter {
                kind,
                signal: s.name.clone(),
                at: 0.0,
                to: None,
                other: None,
            };
            let r = read(kind, &s, &shape, "V", ns * NS).unwrap();
            spice(&m, &r, (&s, &shape), (&s, &shape), 1).unwrap()
        };
        assert_eq!(
            line(Kind::Edge, 112),
            ".meas tran rise_out_1 TRIG v(out) VAL=0.2 RISE=2 \
             TARG v(out) VAL=1.8 RISE=2"
        );
        assert_eq!(
            line(Kind::Width, 80),
            ".meas tran low_out_1 TRIG v(out) VAL=1 FALL=1 \
             TARG v(out) VAL=1 RISE=2"
        );
        assert_eq!(
            line(Kind::Period, 150),
            ".meas tran period_out_1 TRIG v(out) VAL=1 RISE=2 \
             TARG v(out) VAL=1 RISE=3\n\
             .meas tran freq_out_1 PARAM='1/period_out_1'"
        );
        let m = Meter {
            kind: Kind::Points,
            signal: s.name.clone(),
            at: 0.0,
            to: Some(0.0),
            other: None,
        };
        let points = |a: Zs, b: Zs| {
            let r = between((&s, "V", a * NS), (&s, "V", b * NS)).unwrap();
            spice(&m, &r, (&s, &shape), (&s, &shape), 2).unwrap()
        };
        assert_eq!(
            points(15, 60),
            ".meas tran delay_out_2 TRIG v(out) VAL=1 RISE=1 \
             TARG v(out) VAL=1 FALL=1"
        );
        assert_eq!(
            points(12, 30),
            ".meas tran from_out_2 FIND v(out) AT=1.2e-8\n\
             .meas tran to_out_2 FIND v(out) AT=3e-8\n\
             .meas tran diff_out_2 PARAM='to_out_2-from_out_2'"
        );
    }
}
