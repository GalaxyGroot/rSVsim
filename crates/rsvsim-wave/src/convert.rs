//! From buses to analog signals and back (the calculator's `dac`, `adc`,
//! `logic`, `bus` and `sample`).

use crate::{
    Sig, Val, Zs,
    measure::{Wave, seconds, zs},
    plot::value_at,
};

type Changes = Vec<(Zs, Val)>;

/// The most changes a conversion may make.
const MOST: usize = 5_000_000;

fn unknown(bits: usize) -> Val {
    Val::Bits("x".repeat(bits.max(1)).into())
}

fn made(name: &str, mut changes: Changes) -> Sig {
    changes.dedup_by(|b, a| a.1 == b.1);
    Sig {
        name: name.into(),
        changes: changes.into(),
        linear: false,
    }
}

fn end(sig: &Sig) -> Zs {
    sig.changes.last().map_or(0, |c| c.0)
}

/// Whether the values are numbers of a continuous quantity, not bits.
pub fn is_analog(sig: &Sig) -> bool {
    sig.changes.iter().any(|(_, v)| matches!(v, Val::Real(_)))
}

/// A bus as an analog signal: all zeros is `lo`, all ones is `hi`.
pub fn dac(sig: &Sig, lo: f64, hi: f64, name: &str) -> Result<Sig, String> {
    if is_analog(sig) {
        return Err("dac(): the signal is analog already".into());
    }
    let changes = sig
        .changes
        .iter()
        .map(|(t, v)| {
            let v = match (&v, v.as_u128()) {
                (Val::Bits(b), Some(n)) => {
                    let top = 2f64.powi(b.len() as i32) - 1.0;
                    Val::Real(lo + (hi - lo) * n as f64 / top)
                }
                _ => unknown(1),
            };
            (t, v)
        })
        .collect();
    Ok(made(name, changes))
}

/// An analog signal as a bus: `lo` is all zeros, `hi` all ones, and each
/// value takes the nearest code.
pub fn adc(
    sig: &Sig,
    bits: f64,
    (lo, hi): (f64, f64),
    name: &str,
) -> Result<Sig, String> {
    if !(1.0..=32.0).contains(&bits) || bits.fract() != 0.0 {
        return Err("adc(): the number of bits must be 1 to 32".into());
    }
    if lo == hi {
        return Err("adc(): the two ends of the range are the same".into());
    }
    let bits = bits as usize;
    let top = 2f64.powi(bits as i32) - 1.0;
    let place = |y: f64| (y - lo) / (hi - lo) * top;
    let code = |p: f64| (p + 0.5).floor().clamp(0.0, top);
    let value = |c: f64| Val::Bits(format!("{:0bits$b}", c as u64).into());
    let mut out: Changes = Vec::new();
    for (i, (t, v)) in sig.changes.iter().enumerate() {
        let Some(y) = v.as_f64().filter(|y| y.is_finite()) else {
            out.push((t, unknown(bits)));
            continue;
        };
        let p = place(y);
        out.push((t, value(code(p))));
        let next = sig.changes.get(i + 1).filter(|_| sig.linear);
        let Some((t1, q)) = next.and_then(|(t1, v)| {
            Some((t1, place(v.as_f64().filter(|y| y.is_finite())?)))
        }) else {
            continue;
        };
        // every code passed on the straight line to the next sample
        let (a, b) = (code(p), code(q));
        let steps = (b - a).abs() as usize;
        if out.len() + steps > MOST {
            return Err("adc(): too many changes; use fewer bits".into());
        }
        let up = b > a;
        for k in 0..steps {
            let k = k as f64;
            let (edge, c) = if up {
                (a + k + 0.5, a + k + 1.0)
            } else {
                (a - k - 0.5, a - k - 1.0)
            };
            let part = ((edge - p) / (q - p)).clamp(0.0, 1.0);
            let at = t + ((t1 - t) as f64 * part) as Zs;
            out.push((at.min(t1), value(c)));
        }
    }
    // several at one time: the last counts
    let mut one: Changes = Vec::with_capacity(out.len());
    for c in out {
        match one.last_mut() {
            Some(l) if l.0 == c.0 => *l = c,
            _ => one.push(c),
        }
    }
    Ok(made(name, one))
}

/// An analog signal as 0 and 1, switching at `level` (none: the middle)
/// with a little hysteresis.
pub fn logic(sig: &Sig, level: Option<f64>, name: &str) -> Result<Sig, String> {
    if !is_analog(sig) && level.is_none() {
        // bits: any 1 is true
        let bit = |v: &Val| match v.as_u128() {
            Some(n) => Val::Bits(u8::from(n != 0).to_string().into()),
            None => unknown(1),
        };
        let changes = sig.changes.iter().map(|(t, v)| (t, bit(&v))).collect();
        return Ok(made(name, changes));
    }
    let first = sig
        .changes
        .iter()
        .find_map(|(t, v)| Some((t, v.as_f64().filter(|y| y.is_finite())?)));
    let Some((from, y0)) = first else {
        return Err("logic(): the signal has no known values".into());
    };
    let to = if sig.linear { end(sig) } else { end(sig) + 1 };
    let bit = |up: bool| Val::Bits(u8::from(up).to_string().into());
    let w = Wave::new(sig, from, to)?;
    let (edges, level) = match (w.edges_at(level), level) {
        (Ok(e), _) => e,
        // flat
        (Err(_), Some(l)) => (Vec::new(), l),
        (Err(_), None) => {
            return Err("logic(): the signal doesn't change, so give the \
                        level: logic(x, 0.9)"
                .into());
        }
    };
    let start = edges.first().map_or(y0 >= level, |e| !e.1);
    let mut changes = vec![(from, bit(start))];
    for (t, up) in edges {
        changes.push((from + zs(t).unwrap_or(0), bit(up)));
    }
    Ok(made(name, changes))
}

/// Signals next to each other as one bus, the first at the top. Analog ones
/// become bits at the middle between the lowest and the highest of them.
pub fn bus(sigs: &[Sig], name: &str) -> Result<Sig, String> {
    let (lo, hi) = sigs
        .iter()
        .filter(|s| is_analog(s))
        .flat_map(|s| s.changes.iter().filter_map(|(_, v)| v.as_f64()))
        .filter(|y| y.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), y| {
            (a.min(y), b.max(y))
        });
    let mut bits: Vec<Sig> = Vec::new();
    for s in sigs {
        bits.push(if is_analog(s) {
            logic(s, Some((lo + hi) / 2.0), &s.name)?
        } else {
            s.clone()
        });
    }
    let width = |s: &Sig| {
        s.changes
            .iter()
            .map(|(_, v)| match v {
                Val::Bits(b) => b.len(),
                _ => 1,
            })
            .max()
            .unwrap_or(1)
    };
    let widths: Vec<usize> = bits.iter().map(width).collect();
    let mut times: Vec<Zs> =
        bits.iter().flat_map(|s| s.changes.times()).collect();
    times.sort_unstable();
    times.dedup();
    let changes = times
        .into_iter()
        .map(|t| {
            let mut all = String::new();
            for (s, w) in bits.iter().zip(&widths) {
                match s.at(t) {
                    Some(Val::Bits(b)) => {
                        all.push_str(&"0".repeat(w.saturating_sub(b.len())));
                        all.push_str(&b.to_string());
                    }
                    _ => all.push_str(&"x".repeat(*w)),
                }
            }
            (t, Val::Bits(all.into()))
        })
        .collect();
    Ok(made(name, changes))
}

/// The value at each rising edge of `clock`, held until the next.
pub fn sample(sig: &Sig, clock: &Sig, name: &str) -> Result<Sig, String> {
    let c = logic(clock, None, "clock").map_err(|_| {
        "sample(): the clock doesn't change in this file".to_string()
    })?;
    let one = |v: &Val| matches!(v, Val::Bits(b) if *b == *"1");
    let zero = |v: &Val| matches!(v, Val::Bits(b) if *b == *"0");
    let mut changes: Changes = Vec::new();
    for (before, (t, after)) in c.changes.iter().zip(c.changes.after(1)) {
        if !(zero(&before.1) && one(&after)) {
            continue;
        }
        let v = if sig.linear {
            value_at(sig, t).map(Val::Real)
        } else {
            // data that changes with the clock: the value before it
            sig.at(t.saturating_sub(1))
        };
        changes.push((t, v.unwrap_or_else(|| unknown(1))));
    }
    if changes.is_empty() {
        return Err("sample(): the clock has no rising edge".into());
    }
    Ok(made(name, changes))
}

/// `y` over `x`: both at every sample of either in the range; a value that
/// is unknown breaks the line (NaN).
pub fn versus(
    x: &Sig,
    y: &Sig,
    (from, to): (Zs, Zs),
) -> Result<Vec<(Zs, f64, f64)>, String> {
    let mut times = vec![from, to];
    for s in [x, y] {
        for t in s.changes.times() {
            if t >= from && t <= to {
                times.push(t);
                // a step: also the value before it
                if !s.linear && t > from {
                    times.push(t - 1);
                }
            }
        }
    }
    times.sort_unstable();
    times.dedup();
    let at = |s: &Sig, t: Zs| {
        // nothing after the last sample of an analog signal
        if s.linear && t > end(s) {
            return f64::NAN;
        }
        value_at(s, t).unwrap_or(f64::NAN)
    };
    let points: Vec<(Zs, f64, f64)> =
        times.into_iter().map(|t| (t, at(x, t), at(y, t))).collect();
    if points.iter().all(|p| !(p.1.is_finite() && p.2.is_finite())) {
        return Err(format!(
            "`{}` and `{}` have no values at the same time from {:e} s to \
             {:e} s",
            x.name,
            y.name,
            seconds(from),
            seconds(to)
        ));
    }
    Ok(points)
}

/// Each of `ys` over `x` as a plot; the points follow the time.
pub fn versus_plot(
    title: String,
    x: &Sig,
    ys: &[Sig],
    range: (Zs, Zs),
) -> Result<crate::xy::XyPlot, String> {
    let name =
        |s: &Sig| s.name.strip_prefix("TOP.").unwrap_or(&s.name).to_string();
    let unit = |s: &Sig| crate::plot::unit_of(&s.name).to_string();
    let joined: Vec<Vec<(Zs, f64, f64)>> = ys
        .iter()
        .map(|y| versus(x, y, range))
        .collect::<Result<_, _>>()?;
    // the times of all of them
    let mut times: Vec<Zs> = joined.iter().flatten().map(|p| p.0).collect();
    times.sort_unstable();
    times.dedup();
    let at = |s: &Sig, t: Zs| {
        if s.linear && t > end(s) {
            return f64::NAN;
        }
        value_at(s, t).unwrap_or(f64::NAN)
    };
    let values = |s: &Sig| times.iter().map(|t| at(s, *t)).collect();
    Ok(crate::xy::XyPlot::over(
        title,
        (&name(x), &unit(x)),
        values(x),
        ys.iter().map(|y| (name(y), unit(y), values(y))).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analog(p: &[(Zs, f64)]) -> Sig {
        Sig {
            name: "a".into(),
            changes: p.iter().map(|(t, y)| (*t, Val::Real(*y))).collect(),
            linear: true,
        }
    }

    fn bits(p: &[(Zs, &str)]) -> Sig {
        Sig {
            name: "b".into(),
            changes: p
                .iter()
                .map(|(t, b)| (*t, Val::Bits((*b).into())))
                .collect(),
            linear: false,
        }
    }

    fn text(s: &Sig) -> Vec<(Zs, String)> {
        s.changes
            .iter()
            .map(|(t, v)| {
                let v = match v {
                    Val::Bits(b) => b.to_string(),
                    v => v.show(),
                };
                (t, v)
            })
            .collect()
    }

    #[test]
    fn a_ramp_passes_every_code() {
        let ramp = analog(&[(0, 0.0), (3000, 3.0), (6000, 0.0)]);
        let q = adc(&ramp, 2.0, (0.0, 3.0), "q").unwrap();
        let want = [
            (0, "00"),
            (500, "01"),
            (1500, "10"),
            (2500, "11"),
            (3500, "10"),
            (4500, "01"),
            (5500, "00"),
        ];
        let want: Vec<(Zs, String)> =
            want.iter().map(|(t, b)| (*t, (*b).to_string())).collect();
        // (a code's edge belongs to the higher code)
        for (a, b) in text(&q).iter().zip(&want) {
            assert_eq!(a.1, b.1);
            assert!(a.0.abs_diff(b.0) <= 1, "{a:?} {b:?}");
        }
        assert_eq!(q.changes.len(), want.len());
        // and back: within half a step, exact at the codes
        let back = dac(&q, 0.0, 3.0, "d").unwrap();
        assert_eq!(value_at(&back, 2000), Some(2.0));
        assert_eq!(text(&adc(&back, 2.0, (0.0, 3.0), "q").unwrap()), text(&q));
        assert!(!back.linear);
        // outside the range: the ends
        let far = analog(&[(0, -9.0), (10, 99.0)]);
        let q = adc(&far, 2.0, (0.0, 3.0), "q").unwrap();
        assert_eq!(text(&q).last().unwrap().1, "11");
        assert!(adc(&far, 40.0, (0.0, 1.0), "q").is_err());
        assert!(adc(&far, 8.0, (1.0, 1.0), "q").is_err());
        assert!(dac(&far, 0.0, 1.0, "d").is_err());
    }

    #[test]
    fn unknown_bits_stay_unknown() {
        let b = bits(&[(0, "xx"), (10, "11")]);
        let d = dac(&b, 0.0, 1.8, "d").unwrap();
        assert_eq!(value_at(&d, 5), None);
        assert_eq!(value_at(&d, 10), Some(1.8));
    }

    #[test]
    fn analog_nodes_become_a_bus() {
        let b1 = analog(&[(0, 0.0), (1000, 0.0), (1100, 1.8), (3000, 1.8)]);
        let b0 = analog(&[(0, 1.8), (2000, 1.8), (2100, 0.0), (3000, 0.0)]);
        // never changes; its level comes from the others
        let flat = analog(&[(0, 0.0), (3000, 0.0)]);
        let q = bus(&[flat.clone(), b1, b0], "q").unwrap();
        let t = text(&q);
        assert_eq!(t[0], (0, "001".into()));
        assert_eq!(t[1], (1050, "011".into()));
        assert_eq!(t[2], (2050, "010".into()));
        assert!(logic(&flat, None, "l").is_err());
        assert_eq!(text(&logic(&flat, Some(1.0), "l").unwrap())[0].1, "0");
        // buses join too
        let q = bus(&[bits(&[(0, "10")]), bits(&[(0, "1"), (5, "0")])], "q");
        assert_eq!(text(&q.unwrap())[1], (5, "100".into()));
    }

    #[test]
    fn samples_are_held() {
        let ramp = analog(&[(0, 0.0), (1000, 1.0)]);
        let clk = bits(&[(0, "0"), (100, "1"), (200, "0"), (500, "1")]);
        let s = sample(&ramp, &clk, "s").unwrap();
        assert_eq!(value_at(&s, 50), None);
        assert_eq!(value_at(&s, 450), Some(0.1));
        assert_eq!(value_at(&s, 999), Some(0.5));
        // a register's output: the value before the edge
        let q = bits(&[(0, "0"), (500, "1")]);
        assert_eq!(text(&sample(&q, &clk, "s").unwrap()), [(100, "0".into())]);
        assert!(sample(&ramp, &bits(&[(0, "1")]), "s").is_err());
    }

    #[test]
    fn one_signal_over_another() {
        let x = analog(&[(0, 0.0), (100, 1.0), (200, 0.0)]);
        let y = analog(&[(0, 0.0), (50, 2.0), (200, 0.0)]);
        let p = versus(&x, &y, (0, 200)).unwrap();
        assert_eq!(p[1], (50, 0.5, 2.0));
        assert_eq!(p.len(), 4);
        let late = analog(&[(900, 0.0), (950, 1.0)]);
        assert!(versus(&x, &late, (0, 200)).is_err());
    }
}
