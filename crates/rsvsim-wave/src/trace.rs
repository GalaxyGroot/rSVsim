//! Reading VCD/FST traces for `rsvsim wave query`, `wave diff` and `plot`.
//!
//! Loading goes through `wellen` (Surfer's reader). Everything else here
//! (times, values, conditions, comparing two signals) works on plain data so
//! it can be unit-tested without a trace file.

use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::Arc,
};

use wellen::{SignalRef, SignalValue, TimescaleUnit, simple::Waveform};

/// Absolute time in zeptoseconds (1e-21 s), so traces with different
/// timescales can be compared exactly.
pub type Zs = u128;

const UNITS: [(&str, u32); 6] = [
    ("s", 21),
    ("ms", 18),
    ("us", 15),
    ("ns", 12),
    ("ps", 9),
    ("fs", 6),
];

/// Parse `1200ns`, `1.5 us` or a bare number (in trace ticks of `unit` zs).
pub fn parse_time(text: &str, unit: Zs) -> Result<Zs, String> {
    let t = text.trim();
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '_'))
        .unwrap_or(t.len());
    let (num, suffix) = (t[..split].replace('_', ""), t[split..].trim());
    let bad = || {
        format!(
            "can't read the time `{text}`; write it like 1200ns, 1.5us or 300 (trace units)"
        )
    };
    let (int, frac) = num.split_once('.').unwrap_or((&num, ""));
    if int.is_empty() && frac.is_empty() {
        return Err(bad());
    }
    let digits: Zs = format!("{int}{frac}").parse().map_err(|_| bad())?;
    let scale: Zs = if suffix.is_empty() {
        if !frac.is_empty() {
            return Err(format!(
                "`{text}`: trace units must be a whole number; add a unit (ns, ps, ...)"
            ));
        }
        return digits.checked_mul(unit).ok_or_else(bad);
    } else {
        let exp = UNITS
            .iter()
            .find(|(u, _)| *u == suffix)
            .map(|(_, e)| *e)
            .ok_or_else(bad)?;
        let k = frac.len() as u32;
        if k > exp {
            return Err(format!("`{text}` is more precise than 1 zs"));
        }
        10u128.pow(exp - k)
    };
    digits.checked_mul(scale).ok_or_else(bad)
}

/// `1200 ns`: the largest unit that shows the time as a whole number.
pub fn format_time(zs: Zs) -> String {
    if zs == 0 {
        return "0".into();
    }
    for (u, e) in UNITS {
        let size = 10u128.pow(e);
        if zs.is_multiple_of(size) {
            return format!("{} {u}", zs / size);
        }
    }
    format!("{zs} zs")
}

/// One value of a signal.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// Bits, most significant first: `0`, `1`, `x`, `z`, ...
    Bits(String),
    Real(f64),
    Text(String),
}

impl Val {
    fn from_wellen(v: SignalValue<'_>) -> Self {
        match v {
            SignalValue::Real(r) => Val::Real(r),
            SignalValue::String(s) => Val::Text(s.to_string()),
            other => Val::Bits(other.to_bit_string().unwrap_or_default()),
        }
    }

    /// The value as a number, when it has only 0/1 bits and fits.
    pub fn as_u128(&self) -> Option<u128> {
        match self {
            Val::Bits(b) if !b.is_empty() && b.len() <= 128 => {
                u128::from_str_radix(b, 2).ok()
            }
            _ => None,
        }
    }

    /// The value as a number for analog plots (`None`: unknown bits, text).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Real(r) => Some(*r),
            Val::Bits(_) => self.as_u128().map(|n| n as f64),
            Val::Text(_) => None,
        }
    }

    /// `1`, `8'h2a (42)`, or `4'b10x1` when some bits are unknown.
    pub fn show(&self) -> String {
        match self {
            Val::Real(r) => r.to_string(),
            Val::Text(s) => format!("{s:?}"),
            Val::Bits(b) if b.len() == 1 => b.clone(),
            Val::Bits(b) => match self.as_u128() {
                Some(n) => format!("{}'h{n:x} ({n})", b.len()),
                None => format!("{}'b{b}", b.len()),
            },
        }
    }
}

/// A signal's values in time order. Copies share the data, so a signal that
/// is shown takes no more memory than the file it comes from; writing to one
/// copies the data first if others use it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes(Arc<Vec<(Zs, Val)>>);

impl Changes {
    /// Whether both are the same data in memory.
    pub fn shares(&self, other: &Changes) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Deref for Changes {
    type Target = Vec<(Zs, Val)>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Changes {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl From<Vec<(Zs, Val)>> for Changes {
    fn from(v: Vec<(Zs, Val)>) -> Self {
        Changes(Arc::new(v))
    }
}

impl FromIterator<(Zs, Val)> for Changes {
    fn from_iter<I: IntoIterator<Item = (Zs, Val)>>(it: I) -> Self {
        it.into_iter().collect::<Vec<_>>().into()
    }
}

impl<'a> IntoIterator for &'a Changes {
    type Item = &'a (Zs, Val);
    type IntoIter = std::slice::Iter<'a, (Zs, Val)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// A signal's name, width and every change, in time order.
#[derive(Clone, Debug, Default)]
pub struct Sig {
    pub name: String,
    pub changes: Changes,
    /// Samples of a continuous quantity (CSV columns): plots join them with
    /// straight lines instead of steps.
    pub linear: bool,
}

impl Sig {
    /// The value at `t`: the last change at or before it.
    pub fn at(&self, t: Zs) -> Option<&Val> {
        let n = self.changes.partition_point(|(ct, _)| *ct <= t);
        n.checked_sub(1).map(|i| &self.changes[i].1)
    }

    /// Change times in `(from, to]`.
    fn times_after(&self, from: Zs, to: Zs) -> impl Iterator<Item = Zs> + '_ {
        let start = self.changes.partition_point(|(t, _)| *t <= from);
        self.changes[start..]
            .iter()
            .map(|(t, _)| *t)
            .take_while(move |t| *t <= to)
    }
}

/// `from`, then every change time of `sigs` up to `to`, sorted and unique.
fn event_times(sigs: &[&Sig], from: Zs, to: Zs) -> Vec<Zs> {
    let mut times = vec![from];
    for s in sigs {
        times.extend(s.times_after(from, to));
    }
    times.sort_unstable();
    times.dedup();
    times
}

pub use rsvsim_cond::{Expr, parse_expr, parse_number};

/// The first time in `[from, to]` the condition is true.
pub fn first_true(expr: &Expr, sigs: &[Sig], from: Zs, to: Zs) -> Option<Zs> {
    let by_name: HashMap<&str, &Sig> =
        sigs.iter().map(|s| (s.name.as_str(), s)).collect();
    let refs: Vec<&Sig> = sigs.iter().collect();
    event_times(&refs, from, to).into_iter().find(|t| {
        expr.eval(&|name| {
            by_name
                .get(name)
                .and_then(|s| s.at(*t))
                .and_then(Val::as_u128)
        })
    })
}

/// Where two signals first differ in `[from, to]`: the time and both values.
pub type Difference = (Zs, Option<Val>, Option<Val>);

pub fn first_difference(
    a: &Sig,
    b: &Sig,
    from: Zs,
    to: Zs,
) -> Option<Difference> {
    event_times(&[a, b], from, to).into_iter().find_map(|t| {
        let (va, vb) = (a.at(t), b.at(t));
        (va != vb).then(|| (t, va.cloned(), vb.cloned()))
    })
}

/// An opened trace.
pub struct Trace {
    pub path: PathBuf,
    /// Zeptoseconds per trace tick.
    pub unit: Zs,
    wave: Waveform,
    /// Full names in file order, with their signal.
    vars: Vec<(String, SignalRef)>,
}

fn unit_zs(ts: Option<wellen::Timescale>) -> Zs {
    // No (or an unknown) timescale: VCD's default unit is 1 s, but traces
    // without one are rare; 1 ns matches Verilator's default.
    let Some(ts) = ts else { return 10u128.pow(12) };
    let exp = match ts.unit {
        TimescaleUnit::Unknown => return 10u128.pow(12),
        u => u.to_exponent().unwrap_or(-9),
    };
    let e = (i32::from(exp) + 21).max(0) as u32;
    Zs::from(ts.factor) * 10u128.pow(e)
}

impl Trace {
    pub fn open(path: &Path) -> Result<Self, String> {
        // wellen panics on a file it can't open, so check first
        std::fs::File::open(path).map_err(|e| {
            format!("can't read the trace {}: {e}", path.display())
        })?;
        let wave = wellen::simple::read(path).map_err(|e| {
            format!("can't read the trace {}: {e}", path.display())
        })?;
        let h = wave.hierarchy();
        let unit = unit_zs(h.timescale());
        let mut seen = std::collections::HashSet::new();
        let vars = h
            .iter_vars()
            .map(|v| (v.full_name(h), v.signal_ref()))
            .filter(|(n, _)| seen.insert(n.clone()))
            .collect();
        Ok(Self {
            path: path.to_path_buf(),
            unit,
            wave,
            vars,
        })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.vars.iter().map(|(n, _)| n.as_str())
    }

    /// The last time in the trace.
    pub fn end(&self) -> Zs {
        self.wave
            .time_table()
            .last()
            .map_or(0, |t| Zs::from(*t) * self.unit)
    }

    /// The full name for `name`: an exact match, else the one signal whose
    /// name ends with `.name` (so `dut.count` finds `TOP.tb.dut.count`).
    pub fn find(&self, name: &str) -> Result<String, String> {
        let file = self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |f| f.to_string_lossy().into_owned(),
        );
        resolve_name(self.names(), name).map_err(|e| {
            format!("{e} in {file}; list the signals with `rsvsim wave query --list`")
        })
    }

    /// Load the named signals (full names from `find` or `names`).
    pub fn load(&mut self, names: &[String]) -> Vec<Sig> {
        let index: HashMap<&str, SignalRef> =
            self.vars.iter().map(|(n, r)| (n.as_str(), *r)).collect();
        let refs: Vec<(String, SignalRef)> = names
            .iter()
            .filter_map(|n| index.get(n.as_str()).map(|r| (n.clone(), *r)))
            .collect();
        let mut ids: Vec<SignalRef> = refs.iter().map(|(_, r)| *r).collect();
        ids.sort();
        ids.dedup();
        self.wave.load_signals_multi_threaded(&ids);
        let times = self.wave.time_table();
        let sigs = refs
            .into_iter()
            .map(|(name, r)| {
                let changes = self
                    .wave
                    .get_signal(r)
                    .map(|s| {
                        s.iter_changes()
                            .map(|(i, v)| {
                                let t =
                                    times.get(i as usize).copied().unwrap_or(0);
                                (Zs::from(t) * self.unit, Val::from_wellen(v))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Sig {
                    name,
                    changes,
                    linear: false,
                }
            })
            .collect();
        // they are ours now; the reader would keep its own copy
        self.wave.unload_signals(&ids);
        sigs
    }
}

/// See [`Trace::find`].
pub fn resolve_name<'a>(
    names: impl Iterator<Item = &'a str>,
    name: &str,
) -> Result<String, String> {
    let suffix = format!(".{name}");
    let mut hits = Vec::new();
    for n in names {
        if n == name {
            return Ok(n.to_string());
        }
        if n.ends_with(&suffix) {
            hits.push(n);
        }
    }
    // A port shows up at every level it is wired through (tb.sum,
    // tb.dut.sum): the one shallowest match wins; a tie is ambiguous.
    let depth = |n: &str| n.matches('.').count();
    let Some(min) = hits.iter().map(|n| depth(n)).min() else {
        return Err(format!("no signal `{name}`"));
    };
    let top: Vec<&str> =
        hits.iter().copied().filter(|n| depth(n) == min).collect();
    match top.as_slice() {
        [one] => Ok(one.to_string()),
        many => Err(format!(
            "`{name}` matches {} signals ({}{}); give more of the path",
            many.len(),
            many.iter().take(5).copied().collect::<Vec<_>>().join(", "),
            if many.len() > 5 { ", ..." } else { "" }
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsvsim_cond::Op;

    const NS: Zs = 1_000_000_000_000;

    fn sig(name: &str, changes: &[(u128, &str)]) -> Sig {
        Sig {
            name: name.into(),
            changes: changes
                .iter()
                .map(|(t, b)| (t * NS, Val::Bits((*b).into())))
                .collect(),
            linear: false,
        }
    }

    #[test]
    fn times() {
        let ps = 1_000_000_000;
        assert_eq!(parse_time("1200ns", ps), Ok(1200 * NS));
        assert_eq!(parse_time("1.5 us", ps), Ok(1500 * NS));
        assert_eq!(parse_time("300", ps), Ok(300 * ps));
        assert_eq!(parse_time("0", ps), Ok(0));
        assert!(parse_time("1.5", ps).is_err());
        assert!(parse_time("ns", ps).is_err());
        assert!(parse_time("10 parsecs", ps).is_err());
        assert_eq!(format_time(1500 * NS), "1500 ns");
        assert_eq!(format_time(2000 * NS), "2 us");
        assert_eq!(format_time(5 * ps), "5 ps");
        assert_eq!(format_time(0), "0");
    }

    #[test]
    fn values() {
        assert_eq!(Val::Bits("1".into()).show(), "1");
        assert_eq!(Val::Bits("00101010".into()).show(), "8'h2a (42)");
        assert_eq!(Val::Bits("10x1".into()).show(), "4'b10x1");
        assert_eq!(Val::Bits("10x1".into()).as_u128(), None);
    }

    #[test]
    fn conditions() {
        let e = parse_expr("a==3 && b || c >= 0x2").unwrap();
        assert_eq!(e.any_of.len(), 2);
        assert_eq!(e.any_of[0][1].op, Op::Ne);
        assert_eq!(e.signals(), ["a", "b", "c"]);
        assert!(parse_expr("a = 3").is_err());
        assert!(parse_expr("a== ").is_err());
        assert!(parse_expr("a && ").is_err());

        let a = sig("a", &[(0, "00"), (10, "01"), (20, "11"), (30, "00")]);
        let b = sig("b", &[(0, "0"), (25, "1")]);
        let sigs = [a, b];
        let first = |s: &str, from| {
            first_true(&parse_expr(s).unwrap(), &sigs, from, 100 * NS)
        };
        assert_eq!(first("a==3", 0), Some(20 * NS));
        assert_eq!(first("a==3 && b", 0), Some(25 * NS));
        assert_eq!(first("a>=1", 15 * NS), Some(15 * NS));
        assert_eq!(first("a==2", 0), None);
        assert_eq!(first("a==2 || b", 0), Some(25 * NS));
        // values hold until the next change
        assert_eq!(sigs[0].at(29 * NS), Some(&Val::Bits("11".into())));
        assert_eq!(sigs[1].at(0), Some(&Val::Bits("0".into())));
    }

    #[test]
    fn unknown_bits_never_match() {
        let s = [sig("a", &[(0, "x"), (5, "1")])];
        let e = parse_expr("a!=1").unwrap();
        assert_eq!(first_true(&e, &s, 0, 10 * NS), None);
    }

    #[test]
    fn differences() {
        let a = sig("x", &[(0, "0"), (10, "1"), (20, "0")]);
        let b = sig("x", &[(0, "0"), (10, "1"), (18, "0")]);
        assert_eq!(
            first_difference(&a, &b, 0, 100 * NS),
            Some((
                18 * NS,
                Some(Val::Bits("1".into())),
                Some(Val::Bits("0".into()))
            ))
        );
        // the window hides it
        assert_eq!(first_difference(&a, &b, 0, 17 * NS), None);
        assert_eq!(first_difference(&a, &b, 21 * NS, 100 * NS), None);
        // starting inside a difference reports the window start
        assert_eq!(
            first_difference(&a, &b, 19 * NS, 100 * NS).map(|d| d.0),
            Some(19 * NS)
        );
    }

    #[test]
    fn names_resolve_by_suffix() {
        let names = [
            "TOP.tb.clk",
            "TOP.tb.dut.count",
            "TOP.tb.dut.u.count",
            "TOP.tb.dut.clk",
            "TOP.tb.a.x",
            "TOP.tb.b.x",
        ];
        let r = |n| resolve_name(names.iter().copied(), n);
        assert_eq!(r("TOP.tb.clk"), Ok("TOP.tb.clk".into()));
        assert_eq!(r("dut.count"), Ok("TOP.tb.dut.count".into()));
        // the shallowest match wins; a tie is ambiguous
        assert_eq!(r("count"), Ok("TOP.tb.dut.count".into()));
        assert_eq!(r("clk"), Ok("TOP.tb.clk".into()));
        assert!(r("x").unwrap_err().contains("matches 2"));
        assert!(r("nope").unwrap_err().contains("no signal"));
    }
}
