//! DC and AC analyses from ngspice raw files (P8e): plots over a swept
//! quantity (frequency, a source voltage, ...) instead of time.
//!
//! - AC values are complex. A vector is shown as dB by default (a Bode
//!   magnitude); `:mag`, `:phase` (degrees, unwrapped), `:re`, `:im` pick
//!   other views, and ngspice's own names work too: `vdb(out)`, `vm(out)`,
//!   `vp(out)`, `vr(out)`, `vi(out)`, `db(v(out))`, `ph(v(out))`, ...
//! - A nested DC sweep (`.dc vds 0 3.5 0.05 vgs 0.5 3.5 0.5`) is stored as
//!   one long run; it is split into one curve per outer value, labelled by
//!   the vector that is constant along each curve (`v(g)=0.5`).
//! - The x axis is logarithmic for AC sweeps over more than two decades.

use crate::{
    plot::{esc, json_str},
    raw::{Column, RawPlot, display_name},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Real,
    Imag,
    Mag,
    Db,
    /// Degrees, unwrapped along each curve.
    Phase,
}

impl Part {
    /// The view after a `:`.
    fn parse(text: &str) -> Option<Part> {
        Some(match text.to_ascii_lowercase().as_str() {
            "re" | "real" => Part::Real,
            "im" | "imag" => Part::Imag,
            "mag" | "abs" => Part::Mag,
            "db" => Part::Db,
            "phase" | "ph" | "deg" => Part::Phase,
            _ => return None,
        })
    }

    pub(crate) fn suffix(self) -> &'static str {
        match self {
            Part::Real => "real",
            Part::Imag => "imag",
            Part::Mag | Part::Db => "magnitude",
            Part::Phase => "phase",
        }
    }
}

/// One curve of a series (one per outer sweep value).
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub label: Option<String>,
    pub points: Vec<(f64, f64)>,
}

/// What one plot panel shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    /// `v(out)`, `v(out) phase`, ...
    pub name: String,
    pub unit: String,
    pub curves: Vec<Curve>,
}

/// A DC/AC (or any non-time) analysis.
#[derive(Clone, Debug)]
pub struct XyPlot {
    pub title: String,
    /// `AC Analysis`, `DC transfer characteristic`, ...
    pub analysis: String,
    /// The analysis and when it ran, as a heading.
    pub about: String,
    pub x_name: String,
    pub x_unit: String,
    pub log_x: bool,
    pub complex: bool,
    names: Vec<String>,
    kinds: Vec<String>,
    x: Vec<f64>,
    re: Vec<Vec<f64>>,
    im: Vec<Vec<f64>>,
    segments: Vec<(usize, usize)>,
    labels: Vec<Option<String>>,
}

fn unit_of(kind: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "voltage" => "V",
        "current" => "A",
        "frequency" => "Hz",
        "time" => "s",
        "power" => "W",
        "admittance" => "S",
        "impedance" => "Ω",
        "voltage-density" => "V/rtHz",
        "current-density" => "A/rtHz",
        "rad/s" => "rad/s",
        _ => "",
    }
}

/// The name and type of a vector. ngspice calls the results of some analyses
/// voltages, `v(Transfer_function)`, which they are not.
fn named(analysis: &str, (name, kind): &(String, String)) -> (String, String) {
    let shown = display_name(name);
    let inner = shown.strip_prefix("v(").and_then(|n| n.strip_suffix(')'));
    let Some(inner) = inner else {
        return (shown, kind.clone());
    };
    let (a, l) = (analysis.to_lowercase(), inner.to_lowercase());
    let kind = if a.starts_with("pole-zero") {
        "rad/s"
    } else if a.starts_with("sensitivity") {
        ""
    } else if a.starts_with("transfer function") {
        if l.contains("impedance") {
            "impedance"
        } else {
            ""
        }
    } else {
        return (shown, kind.clone());
    };
    (inner.to_string(), kind.into())
}

/// `1.5k`, `251.2 kHz`, `3.7 mA`: SI prefixes, 4 significant digits.
pub fn si(v: f64, unit: &str) -> String {
    si_digits(v, unit, 4)
}

/// Like [`si`], with 6 digits.
pub fn si6(v: f64, unit: &str) -> String {
    si_digits(v, unit, 6)
}

fn si_digits(v: f64, unit: &str, digits: i32) -> String {
    if !v.is_finite() {
        return format!("{v} {unit}").trim().to_string();
    }
    let a = v.abs();
    let (scale, p) = [
        (1e12, "T"),
        (1e9, "G"),
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
        (1e-12, "p"),
        (1e-15, "f"),
    ]
    .into_iter()
    .find(|(s, _)| a >= *s * 0.9995)
    .unwrap_or((1.0, ""));
    let n = if a == 0.0 { 0.0 } else { v / scale };
    let decimals = if n == 0.0 {
        0
    } else {
        (digits - 1 - n.abs().log10().floor() as i32).clamp(0, 8) as usize
    };
    let mut t = format!("{n:.decimals$}");
    if t.contains('.') {
        t = t.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if unit.is_empty() && p.is_empty() {
        t
    } else {
        format!("{t} {p}{unit}")
    }
}

/// `10k`, `10MEG`, `2.5`, `1u`, `100Hz`: a number with an optional SPICE
/// scale suffix (m = milli, meg = mega) and unit letters.
pub fn parse_si(text: &str) -> Result<f64, String> {
    let t = text.trim();
    let end = t
        .find(|c: char| {
            !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
        })
        .unwrap_or(t.len());
    // `1e3` is a number but `1meg` isn't an exponent: back off a trailing `e`
    let (mut num, mut rest) = t.split_at(end);
    if num.ends_with(['e', 'E']) && !rest.is_empty() {
        num = &t[..end - 1];
        rest = &t[end - 1..];
    }
    let n: f64 = num
        .parse()
        .map_err(|_| format!("can't read the number `{text}`"))?;
    let r = rest.trim().to_ascii_lowercase();
    let scale = if r.starts_with("meg") {
        1e6
    } else {
        match r.chars().next() {
            None => 1.0,
            Some('t') => 1e12,
            Some('g') => 1e9,
            Some('k') => 1e3,
            Some('m') => 1e-3,
            Some('u' | 'µ') => 1e-6,
            Some('n') => 1e-9,
            Some('p') => 1e-12,
            Some('f') => 1e-15,
            Some(_) => 1.0,
        }
    };
    Ok(n * scale)
}

pub(crate) fn unwrap_deg(v: &mut [f64]) {
    for i in 1..v.len() {
        let d = v[i] - v[i - 1];
        let k = (d / 360.0).round();
        if k != 0.0 {
            v[i] -= k * 360.0;
        }
    }
}

/// A vector's shown name, points and unit.
type Named = (String, Vec<(f64, f64)>, String);

impl XyPlot {
    pub fn from_raw(p: &RawPlot) -> Self {
        let n = p.vars.len();
        // one value for each name: all are vectors
        let skip = usize::from(!p.is_values());
        let col = |c: &[Column], k: usize| -> Vec<f64> {
            match c.get(k) {
                Some(c) => c.to_vec(),
                None => vec![f64::NAN; p.len()],
            }
        };
        let x = match skip {
            0 => vec![0.0; p.len()],
            _ => col(&p.columns, 0),
        };
        let re: Vec<Vec<f64>> = (skip..n).map(|k| col(&p.columns, k)).collect();
        let im: Vec<Vec<f64>> = if p.complex {
            (skip..n).map(|k| col(&p.imag, k)).collect()
        } else {
            Vec::new()
        };
        // a nested sweep starts over at the first value
        let mut segments = Vec::new();
        let mut start = 0;
        for i in 1..x.len() {
            let tol = 1e-9 * x[0].abs().max(1e-12);
            if (x[i] - x[0]).abs() <= tol {
                segments.push((start, i));
                start = i;
            }
        }
        if !x.is_empty() {
            segments.push((start, x.len()));
        }
        let (names, kinds): (Vec<String>, Vec<String>) =
            p.vars.iter().skip(skip).map(|v| named(&p.name, v)).unzip();
        let labels = Self::segment_labels(&segments, &names, &kinds, &re);
        let (x_name, x_kind) = match skip {
            0 => ("point".into(), String::new()),
            _ => p.vars.first().cloned().unwrap_or_default(),
        };
        let pos: Vec<f64> = x.iter().copied().filter(|v| *v > 0.0).collect();
        let noise = p.name.to_lowercase().starts_with("noise");
        let log_x = (p.complex || noise)
            && pos.len() == x.len()
            && pos.iter().cloned().fold(0.0, f64::max)
                / pos.iter().cloned().fold(f64::INFINITY, f64::min)
                > 100.0;
        XyPlot {
            // netlist titles often start with comment stars
            title: p
                .title
                .trim_start_matches(['*', ' '])
                .trim_end_matches(['*', ' '])
                .to_string(),
            analysis: p.name.clone(),
            about: p.about(),
            x_name: display_name(&x_name),
            x_unit: unit_of(&x_kind).to_string(),
            log_x,
            complex: p.complex,
            names,
            kinds,
            x,
            re,
            im,
            segments,
            labels,
        }
    }

    /// For several curves: the first vector (voltages first) that is
    /// constant along each curve and differs between them.
    fn segment_labels(
        segs: &[(usize, usize)],
        names: &[String],
        kinds: &[String],
        re: &[Vec<f64>],
    ) -> Vec<Option<String>> {
        if segs.len() < 2 {
            return vec![None; segs.len()];
        }
        let mut order: Vec<usize> = (0..names.len()).collect();
        order.sort_by_key(|k| !kinds[*k].eq_ignore_ascii_case("voltage"));
        let constant = |k: usize| -> Option<Vec<f64>> {
            let v = &re[k];
            segs.iter()
                .map(|(a, b)| {
                    let s = &v[*a..*b];
                    let (lo, hi) = s.iter().fold(
                        (f64::INFINITY, f64::NEG_INFINITY),
                        |(l, h), x| (l.min(*x), h.max(*x)),
                    );
                    (hi - lo <= 1e-9 * hi.abs().max(lo.abs()).max(1e-12))
                        .then_some(s[0])
                })
                .collect()
        };
        for k in order.iter().copied() {
            if let Some(c) = constant(k)
                && c.windows(2).all(|w| (w[0] - w[1]).abs() > 1e-12)
            {
                let show = |k: usize, v: &[f64]| -> Vec<String> {
                    let unit = unit_of(&kinds[k]);
                    v.iter()
                        .map(|v| format!("{}={}", names[k], si(*v, unit)))
                        .collect()
                };
                let mut labels = show(k, &c);
                // several outer sweeps: name them all
                for other in order.iter().filter(|o| **o != k) {
                    let unique: std::collections::HashSet<&String> =
                        labels.iter().collect();
                    if unique.len() == labels.len() {
                        break;
                    }
                    if let Some(v) = constant(*other)
                        && v.iter().any(|x| (x - v[0]).abs() > 1e-12)
                    {
                        for (l, m) in labels.iter_mut().zip(show(*other, &v)) {
                            *l = format!("{l}, {m}");
                        }
                    }
                }
                return labels.into_iter().map(Some).collect();
            }
        }
        (0..segs.len())
            .map(|i| Some(format!("#{}", i + 1)))
            .collect()
    }

    /// `ys` over `x` instead of time: points of [`crate::convert::versus`].
    pub fn over(
        title: String,
        (x_name, x_unit): (&str, &str),
        x: Vec<f64>,
        ys: Vec<(String, String, Vec<f64>)>,
    ) -> XyPlot {
        let kind = |u: &str| {
            match u {
                "V" => "voltage",
                "A" => "current",
                "Hz" => "frequency",
                "s" => "time",
                _ => "",
            }
            .to_string()
        };
        XyPlot {
            title,
            analysis: "X-Y plot".into(),
            about: String::new(),
            x_name: x_name.into(),
            x_unit: x_unit.into(),
            log_x: false,
            complex: false,
            names: ys.iter().map(|y| y.0.clone()).collect(),
            kinds: ys.iter().map(|y| kind(&y.1)).collect(),
            segments: vec![(0, x.len())],
            labels: vec![None],
            x,
            re: ys.into_iter().map(|y| y.2).collect(),
            im: Vec::new(),
        }
    }

    /// The same analysis with a vector or formula as the x axis.
    pub fn versus(&self, spec: &str) -> Result<XyPlot, String> {
        let s = self.series(spec)?;
        let mut p = self.clone();
        p.x = s
            .curves
            .iter()
            .flat_map(|c| c.points.iter().map(|p| p.1))
            .collect();
        if p.x.len() != self.x.len() {
            return Err(format!("`{spec}` can't be the x axis"));
        }
        // the old x axis stays: as a vector
        if self.find(&self.x_name).is_none() && !self.complex {
            p.names.push(self.x_name.clone());
            p.kinds.push(
                match self.x_unit.as_str() {
                    "V" => "voltage",
                    "A" => "current",
                    "Hz" => "frequency",
                    "s" => "time",
                    _ => "",
                }
                .into(),
            );
            p.re.push(self.x.clone());
        }
        p.x_name = s.name;
        p.x_unit = s.unit;
        p.log_x = false;
        Ok(p)
    }

    /// The vectors (not the swept one), as ngspice shows them.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    fn find(&self, name: &str) -> Option<usize> {
        let lower = name.to_ascii_lowercase();
        self.names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(&lower))
            .or_else(|| {
                self.names.iter().position(|n| {
                    n.eq_ignore_ascii_case(&format!("v({lower})"))
                })
            })
            // `v(S_2_1)`: not a voltage
            .or_else(|| {
                let inner = lower.strip_prefix("v(")?.strip_suffix(')')?;
                self.names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(inner))
            })
    }

    /// The x values and the label of each curve.
    pub(crate) fn curves(
        &self,
    ) -> impl Iterator<Item = (&[f64], Option<&String>)> {
        self.segments
            .iter()
            .zip(&self.labels)
            .map(|((a, b), l)| (&self.x[*a..*b], l.as_ref()))
    }

    /// A vector's name, its complex values on one curve, and its unit.
    pub(crate) fn vector(&self, name: &str, curve: usize) -> Option<Named> {
        let k = self.find(name)?;
        let (a, b) = *self.segments.get(curve)?;
        let im = self.im.get(k);
        let y = (a..b)
            .map(|i| (self.re[k][i], im.map_or(0.0, |v| v[i])))
            .collect();
        Some((self.names[k].clone(), y, unit_of(&self.kinds[k]).into()))
    }

    /// The first value of each vector: its name, real and imaginary part,
    /// and unit.
    pub fn first_values(
        &self,
    ) -> impl Iterator<Item = (&str, f64, f64, &'static str)> {
        self.names.iter().enumerate().filter_map(|(k, n)| {
            let im = self.im.get(k).and_then(|c| c.first());
            let re = self.re.get(k)?.first()?;
            let unit = unit_of(&self.kinds[k]);
            Some((n.as_str(), *re, im.copied().unwrap_or(0.0), unit))
        })
    }

    /// How many curves there are, and the name of each.
    pub fn curve_labels(&self) -> &[Option<String>] {
        &self.labels
    }

    /// The points of curve `k` as ngspice's `.meas` reads them: the real
    /// part of a plain `v(out)`, and phases in radians.
    pub fn meas_points(
        &self,
        name: &str,
        k: usize,
    ) -> Result<Vec<(f64, f64)>, String> {
        let plain = self.complex && self.find(name).is_some();
        let s = if plain {
            self.vector_series(&format!("{name}:re"))?
        } else {
            self.vector_series(name)?
        };
        let c = s.curves.into_iter().nth(k).ok_or("no such curve")?;
        let mut points = c.points;
        if s.unit == "deg" {
            for p in &mut points {
                p.1 = p.1.to_radians();
            }
        }
        Ok(points)
    }

    /// A vector or a view of it ([`XyPlot::vector_series`]), or a formula:
    /// `v(out)/v(in)`, `v(out)/v(in):phase`, `deriv(v(out))`.
    pub fn series(&self, spec: &str) -> Result<Series, String> {
        let spec = spec.trim();
        let vector = match self.vector_series(spec) {
            Ok(s) => return Ok(s),
            Err(e) => e,
        };
        let (text, part) = match spec.rsplit_once(':') {
            Some((t, p)) => (t, Part::parse(p)),
            None => (spec, None),
        };
        let text = if part.is_some() { text } else { spec };
        // a name that is not there, rather than a wrong formula
        let formula = text.contains(['+', '-', '*', '/', ','])
            || text.matches('(').count() > 1;
        crate::sweep::series(self, text, part)
            .map_err(|e| if formula { e } else { vector })
    }

    /// `v(out)`, `v(out):phase`, `vdb(out)`, `ph(v(out))`, `out`.
    pub(crate) fn vector_series(&self, spec: &str) -> Result<Series, String> {
        let spec = spec.trim();
        let (mut name, mut part) = match spec.rsplit_once(':') {
            // a colon of the name itself: `c1:cap`
            _ if self.find(spec).is_some() => (spec.to_string(), None),
            Some((n, p)) => {
                let part = Part::parse(p).ok_or_else(|| {
                    format!(
                        "`{spec}`: unknown view `{p}`; use :db, :mag, :phase, :re or :im"
                    )
                })?;
                (n.to_string(), Some(part))
            }
            None => (spec.to_string(), None),
        };
        let lower = name.to_ascii_lowercase();
        if part.is_none() && self.find(&name).is_none() {
            // db(v(out)), ph(v(out)), mag(), real(), imag()
            for (f, p) in [
                ("db(", Part::Db),
                ("mag(", Part::Mag),
                ("abs(", Part::Mag),
                ("ph(", Part::Phase),
                ("phase(", Part::Phase),
                ("cph(", Part::Phase),
                ("real(", Part::Real),
                ("re(", Part::Real),
                ("imag(", Part::Imag),
                ("im(", Part::Imag),
            ] {
                if lower.starts_with(f) && lower.ends_with(')') {
                    name = name[f.len()..name.len() - 1].to_string();
                    part = Some(p);
                    break;
                }
            }
        }
        let lower = name.to_ascii_lowercase();
        if part.is_none() && self.find(&name).is_none() {
            // vdb(out), vm(out), vp(out), vr(out), vi(out), idb(...)
            for (pre, p) in [
                ("db", Part::Db),
                ("m", Part::Mag),
                ("p", Part::Phase),
                ("r", Part::Real),
                ("i", Part::Imag),
            ] {
                for q in ["v", "i"] {
                    let f = format!("{q}{pre}(");
                    if lower.starts_with(&f) && lower.ends_with(')') {
                        let inner = &name[f.len()..name.len() - 1];
                        name = format!("{q}({inner})");
                        part = Some(p);
                    }
                }
                if part.is_some() {
                    break;
                }
            }
        }
        let k = self.find(&name).ok_or_else(|| {
            format!(
                "no vector `{name}` in the {} (has: {})",
                self.analysis,
                self.names
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
        let part =
            part.unwrap_or(if self.complex { Part::Db } else { Part::Real });
        if !self.complex && matches!(part, Part::Imag | Part::Phase) {
            return Err(format!(
                "`{spec}`: the {} has real values only",
                self.analysis
            ));
        }
        let base = unit_of(&self.kinds[k]);
        let unit = match part {
            Part::Db => "dB".to_string(),
            Part::Phase => "deg".to_string(),
            _ => base.to_string(),
        };
        let shown = if self.complex || part != Part::Real {
            format!("{} {}", self.names[k], part.suffix())
        } else {
            self.names[k].clone()
        };
        let curves = self
            .segments
            .iter()
            .zip(&self.labels)
            .map(|((a, b), label)| {
                let mut ys: Vec<f64> = (*a..*b)
                    .map(|i| {
                        let re = self.re[k][i];
                        let im = self.im.get(k).map_or(0.0, |v| v[i]);
                        match part {
                            Part::Real => re,
                            Part::Imag => im,
                            Part::Mag => re.hypot(im),
                            Part::Db => 20.0 * re.hypot(im).log10(),
                            Part::Phase => im.atan2(re).to_degrees(),
                        }
                    })
                    .collect();
                if part == Part::Phase {
                    unwrap_deg(&mut ys);
                }
                Curve {
                    label: label.clone(),
                    points: self.x[*a..*b].iter().copied().zip(ys).collect(),
                }
            })
            .collect();
        Ok(Series {
            name: shown,
            unit,
            curves,
        })
    }

    /// The swept range.
    pub fn x_range(&self) -> (f64, f64) {
        self.x
            .iter()
            .filter(|v| v.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
                (l.min(*v), h.max(*v))
            })
    }
}

impl Curve {
    /// The value at `x` (linear between points, in log x when `log_x`).
    pub fn at(&self, x: f64, log_x: bool) -> Option<f64> {
        let f = |v: f64| if log_x { v.log10() } else { v };
        let xf = f(x);
        self.points.windows(2).find_map(|w| {
            let (a, b) = (f(w[0].0), f(w[1].0));
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            (xf >= lo && xf <= hi).then(|| {
                if (b - a).abs() < f64::MIN_POSITIVE {
                    w[0].1
                } else {
                    w[0].1 + (w[1].1 - w[0].1) * (xf - a) / (b - a)
                }
            })
        })
    }
}

/// Options for [`svg`].
#[derive(Clone, Debug)]
pub struct XyOptions {
    pub width: u32,
    pub title: Option<String>,
    /// Limit the x axis (in the swept unit).
    pub x_range: Option<(f64, f64)>,
    pub log_x: Option<bool>,
    /// Cursor lines: x (in the swept unit) and label ("A", "B").
    pub cursors: Vec<(f64, String)>,
}

const COLORS: [&str; 8] = [
    "#0b62a4", "#cf222e", "#1a7f37", "#8250df", "#bf8700", "#0a7ea4",
    "#d63384", "#57606a",
];
const LEFT: f64 = 78.0;
const RIGHT: f64 = 24.0;
const PANEL_H: f64 = 200.0;
const GAP: f64 = 34.0;

/// About `n` round tick values covering `[lo, hi]`.
pub fn nice_ticks(lo: f64, hi: f64, n: usize) -> Vec<f64> {
    let span = (hi - lo).abs().max(1e-300);
    let raw = span / n.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|k| k * mag)
        .find(|s| *s >= raw)
        .unwrap_or(10.0 * mag);
    let mut t = (lo / step).ceil() * step;
    let mut out = Vec::new();
    while t <= hi + step * 1e-9 {
        out.push(if t.abs() < step * 1e-9 { 0.0 } else { t });
        t += step;
    }
    out
}

struct Axis {
    lo: f64,
    hi: f64,
    log: bool,
    x0: f64,
    w: f64,
}

impl Axis {
    fn px(&self, v: f64) -> f64 {
        let f = |v: f64| if self.log { v.max(1e-300).log10() } else { v };
        self.x0
            + (f(v) - f(self.lo)) / (f(self.hi) - f(self.lo)).max(1e-300)
                * self.w
    }
}

/// The geometry the HTML cursor needs.
fn layout(plot: &XyPlot, series: &[Series], o: &XyOptions) -> (Axis, f64, f64) {
    let (mut lo, mut hi) = o.x_range.unwrap_or_else(|| plot.x_range());
    if lo > hi {
        std::mem::swap(&mut lo, &mut hi);
    }
    let log = o.log_x.unwrap_or(plot.log_x) && lo > 0.0;
    if hi <= lo {
        hi = lo + 1.0;
    }
    let width = f64::from(o.width.max(400));
    let top = if o.title.is_some() { 34.0 } else { 14.0 };
    let height = top + series.len() as f64 * (PANEL_H + GAP) + 26.0;
    (
        Axis {
            lo,
            hi,
            log,
            x0: LEFT,
            w: width - LEFT - RIGHT,
        },
        top,
        height,
    )
}

/// Stacked panels (one per series) sharing the x axis.
pub fn svg(plot: &XyPlot, series: &[Series], o: &XyOptions) -> String {
    let (ax, top, height) = layout(plot, series, o);
    let width = f64::from(o.width.max(400));
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\" font-family=\"Helvetica, Arial, sans-serif\" \
         font-size=\"11\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n"
    );
    if let Some(t) = &o.title {
        s += &format!(
            "<text x=\"10\" y=\"20\" font-size=\"13\" font-weight=\"bold\" fill=\"#1f2328\">{}</text>\n",
            esc(t)
        );
    }
    // x ticks: decades (and 2..9 faint) on a log axis, round steps otherwise
    let mut xt: Vec<(f64, bool)> = Vec::new();
    if ax.log {
        let (a, b) =
            (ax.lo.log10().floor() as i32, ax.hi.log10().ceil() as i32);
        for d in a..=b {
            for m in 1..10 {
                let v = f64::from(m) * 10f64.powi(d);
                if v >= ax.lo * 0.9999 && v <= ax.hi * 1.0001 {
                    xt.push((v, m == 1));
                }
            }
        }
    } else {
        xt = nice_ticks(ax.lo, ax.hi, ((ax.w / 90.0) as usize).max(2))
            .into_iter()
            .map(|v| (v, true))
            .collect();
    }
    for (pi, se) in series.iter().enumerate() {
        let y0 = top + pi as f64 * (PANEL_H + GAP);
        let pts = se.curves.iter().flat_map(|c| &c.points);
        let visible: Vec<f64> = pts
            .filter(|(x, y)| *x >= ax.lo && *x <= ax.hi && y.is_finite())
            .map(|p| p.1)
            .collect();
        let (mut ylo, mut yhi) = visible
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
                (l.min(*v), h.max(*v))
            });
        if !ylo.is_finite() {
            (ylo, yhi) = (0.0, 1.0);
        }
        if yhi - ylo < 1e-15 * yhi.abs().max(1e-30) {
            let d = yhi.abs().max(1e-12) * 0.1;
            (ylo, yhi) = (ylo - d, yhi + d);
        }
        // round the range out to whole tick steps, so curves don't touch
        // the frame and both ends have a label
        let first = nice_ticks(ylo, yhi, 5);
        let step = if first.len() > 1 {
            first[1] - first[0]
        } else {
            (yhi - ylo) / 5.0
        };
        if step > 0.0 {
            ylo = (ylo / step + 1e-9).floor() * step;
            yhi = (yhi / step - 1e-9).ceil() * step;
        }
        let yt = nice_ticks(ylo, yhi, 5);
        let py = |v: f64| {
            y0 + 18.0 + (1.0 - (v - ylo) / (yhi - ylo)) * (PANEL_H - 18.0)
        };
        s += &format!(
            "<g class=\"panel\" data-ylo=\"{ylo}\" data-yhi=\"{yhi}\" data-top=\"{}\" data-h=\"{}\">\n",
            y0 + 18.0,
            PANEL_H - 18.0
        );
        s += &format!(
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#d0d7de\"/>\n",
            ax.x0,
            y0 + 18.0,
            ax.w,
            PANEL_H - 18.0
        );
        let unit = if se.unit.is_empty() {
            String::new()
        } else {
            format!(" ({})", se.unit)
        };
        s += &format!(
            "<text x=\"{}\" y=\"{}\" font-weight=\"bold\" fill=\"#1f2328\">{}{}</text>\n",
            ax.x0,
            y0 + 12.0,
            esc(&se.name),
            esc(&unit)
        );
        for (x, major) in &xt {
            let px = ax.px(*x);
            s += &format!(
                "<line x1=\"{px:.1}\" y1=\"{}\" x2=\"{px:.1}\" y2=\"{}\" stroke=\"{}\"/>\n",
                y0 + 18.0,
                y0 + PANEL_H,
                if *major { "#e5e7eb" } else { "#f3f4f6" }
            );
        }
        for v in &yt {
            let y = py(*v);
            s += &format!(
                "<line x1=\"{}\" y1=\"{y:.1}\" x2=\"{}\" y2=\"{y:.1}\" stroke=\"#e5e7eb\"/>\n\
                 <text x=\"{}\" y=\"{:.1}\" text-anchor=\"end\" fill=\"#57606a\">{}</text>\n",
                ax.x0,
                ax.x0 + ax.w,
                ax.x0 - 6.0,
                y + 4.0,
                esc(&si(
                    *v,
                    if se.unit == "dB" || se.unit == "deg" {
                        ""
                    } else {
                        &se.unit
                    }
                ))
            );
        }
        for (ci, c) in se.curves.iter().enumerate() {
            let color = COLORS[ci % COLORS.len()];
            let mut d = String::new();
            let mut pen = false;
            for (x, y) in &c.points {
                if !y.is_finite() || !(ax.lo..=ax.hi).contains(x) {
                    pen = false;
                    continue;
                }
                d += &format!(
                    "{}{:.2},{:.2}",
                    if pen { " L" } else { " M" },
                    ax.px(*x),
                    py(*y)
                );
                pen = true;
            }
            s += &format!(
                "<path class=\"xy\" d=\"{}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"1.5\"/>\n",
                d.trim()
            );
        }
        // legend for a family of curves
        let labelled: Vec<(usize, &String)> = se
            .curves
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.label.as_ref().map(|l| (i, l)))
            .collect();
        if !labelled.is_empty() {
            let wmax = labelled
                .iter()
                .map(|(_, l)| l.chars().count())
                .max()
                .unwrap_or(0) as f64;
            let lw = 30.0 + wmax * 6.5;
            s += &format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{lw:.1}\" height=\"{:.1}\" \
                 fill=\"white\" fill-opacity=\"0.85\" stroke=\"#d0d7de\"/>\n",
                ax.x0 + ax.w - lw - 6.0,
                y0 + 22.0,
                labelled.len() as f64 * 14.0 + 8.0
            );
        }
        let wmax = labelled
            .iter()
            .map(|(_, l)| l.chars().count())
            .max()
            .unwrap_or(0) as f64;
        for (row, (ci, l)) in labelled.iter().enumerate() {
            let y = y0 + 32.0 + row as f64 * 14.0;
            let x = ax.x0 + ax.w - (30.0 + wmax * 6.5);
            s += &format!(
                "<line x1=\"{x}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{}\" stroke-width=\"2\"/>\
                 <text x=\"{}\" y=\"{y}\" fill=\"#1f2328\">{}</text>\n",
                y - 4.0,
                x + 16.0,
                y - 4.0,
                COLORS[ci % COLORS.len()],
                x + 20.0,
                esc(l)
            );
        }
        for (i, (x, label)) in o.cursors.iter().enumerate() {
            if *x < ax.lo || *x > ax.hi || !x.is_finite() {
                continue;
            }
            let color = crate::plot::C_CURSORS[i.min(1)];
            let px = ax.px(*x);
            s += &format!(
                "<line class=\"cursor\" x1=\"{px:.1}\" y1=\"{}\" x2=\"{px:.1}\" y2=\"{}\" stroke=\"{color}\" stroke-width=\"1.5\"/>\n",
                y0 + 18.0,
                y0 + PANEL_H
            );
            if pi == 0 {
                s += &format!(
                    "<text x=\"{:.1}\" y=\"{}\" font-weight=\"bold\" fill=\"{color}\">{}</text>\n",
                    px + 3.0,
                    y0 + 30.0,
                    esc(label)
                );
            }
        }
        s += "</g>\n";
    }
    // the cursors' x values (and their distance) at the right of the header
    let mut summary: Vec<String> = o
        .cursors
        .iter()
        .map(|(x, l)| format!("{l} {}", si(*x, &plot.x_unit)))
        .collect();
    if let [(a, la), (b, lb), ..] = o.cursors.as_slice() {
        summary.push(if ax.log {
            format!("{lb}/{la} = {}", crate::plot::short_num(b / a))
        } else {
            format!("{lb}-{la} = {}", si(b - a, &plot.x_unit))
        });
    }
    if !summary.is_empty() {
        s += &format!(
            "<text x=\"{:.1}\" y=\"20\" text-anchor=\"end\" fill=\"#1f2328\">{}</text>\n",
            ax.x0 + ax.w,
            esc(&summary.join("   "))
        );
    }
    // x labels under the last panel
    let ybase = top + series.len() as f64 * (PANEL_H + GAP) - GAP + 14.0;
    for (x, major) in &xt {
        if *major {
            s += &format!(
                "<text x=\"{:.1}\" y=\"{ybase}\" text-anchor=\"middle\" fill=\"#57606a\">{}</text>\n",
                ax.px(*x),
                esc(&si(*x, &plot.x_unit))
            );
        }
    }
    s += &format!(
        "<text x=\"{}\" y=\"{}\" text-anchor=\"end\" fill=\"#1f2328\">{}</text>\n</svg>\n",
        ax.x0 + ax.w,
        ybase + 16.0,
        esc(&plot.x_name)
    );
    s
}

/// The SVG plus a cursor that reads every curve at the mouse's x.
pub fn html(plot: &XyPlot, series: &[Series], o: &XyOptions) -> String {
    let (ax, _, _) = layout(plot, series, o);
    let svg = svg(plot, series, o);
    let mut data = String::from("[");
    for se in series {
        data += &format!(
            "{{\"name\":{},\"unit\":{},\"curves\":[",
            json_str(&se.name),
            json_str(&se.unit)
        );
        for c in &se.curves {
            data += &format!(
                "{{\"label\":{},\"pts\":[{}]}},",
                json_str(c.label.as_deref().unwrap_or("")),
                c.points
                    .iter()
                    .filter(|p| p.0.is_finite() && p.1.is_finite())
                    .map(|(x, y)| format!("[{x:e},{y:e}]"))
                    .collect::<Vec<_>>()
                    .join(",")
            );
        }
        data = data.trim_end_matches(',').to_string() + "]},";
    }
    data = data.trim_end_matches(',').to_string() + "]";
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>{title}</title>\n\
<style>body{{font:13px Helvetica,Arial,sans-serif;margin:12px}}#wrap{{position:relative;display:inline-block}}\
#cur{{position:absolute;top:0;bottom:0;width:1px;background:#cf222e;display:none;pointer-events:none}}\
#info{{white-space:pre;font-family:monospace;margin-top:6px;min-height:4em}}</style>\n\
<div id=\"wrap\">{svg}<div id=\"cur\"></div></div><div id=\"info\">move the mouse over the plot</div>\n\
<script>\nconst D={data},X0={x0},W={w},LO={lo},HI={hi},LOG={log},XU={xu};\n\
const f=v=>LOG?Math.log10(v):v, inv=p=>LOG?Math.pow(10,p):p;\n\
function at(pts,x){{const xf=f(x);for(let i=1;i<pts.length;i++){{const a=f(pts[i-1][0]),b=f(pts[i][0]);\
if(xf>=Math.min(a,b)&&xf<=Math.max(a,b)){{return b===a?pts[i][1]:pts[i-1][1]+(pts[i][1]-pts[i-1][1])*(xf-a)/(b-a);}}}}return null;}}\n\
function si(v,u){{if(v===null||!isFinite(v))return '-';const a=Math.abs(v);const P=[[1e12,'T'],[1e9,'G'],[1e6,'M'],[1e3,'k'],[1,''],[1e-3,'m'],[1e-6,'µ'],[1e-9,'n'],[1e-12,'p'],[1e-15,'f']];\
let s=[1,''];for(const p of P){{if(a>=p[0]*0.9995){{s=p;break;}}}}if(a===0)s=[1,''];return (+(v/s[0]).toPrecision(5))+' '+s[1]+u;}}\n\
const svg=document.querySelector('svg'),cur=document.getElementById('cur'),info=document.getElementById('info');\n\
svg.addEventListener('mousemove',e=>{{const r=svg.getBoundingClientRect();const px=e.clientX-r.left;\
if(px<X0||px>X0+W){{cur.style.display='none';return;}}cur.style.display='block';cur.style.left=px+'px';\
const x=inv(f(LO)+(px-X0)/W*(f(HI)-f(LO)));let t=XU?si(x,XU):x.toPrecision(5);let out='x = '+t+'\\n';\
for(const s of D){{for(const c of s.curves){{const u=(s.unit==='dB'||s.unit==='deg')?' '+s.unit:s.unit;\
const v=at(c.pts,x);out+=s.name+(c.label?' ['+c.label+']':'')+' = '+((s.unit==='dB'||s.unit==='deg')?(v===null?'-':v.toFixed(3)+u):si(v,u))+'\\n';}}}}\
info.textContent=out;}});\n</script>\n",
        title = esc(o.title.as_deref().unwrap_or(&plot.analysis)),
        x0 = ax.x0,
        w = ax.w,
        lo = ax.lo,
        hi = ax.hi,
        log = ax.log,
        xu = json_str(&plot.x_unit),
    )
}

/// Pick an analysis from a raw file: by name (`ac`, `dc`, `tran`, `noise`,
/// `op`, or part of the plot name), else the first with more than one point.
pub fn pick<'a>(
    plots: &'a [RawPlot],
    want: Option<&str>,
) -> Result<&'a RawPlot, String> {
    let names = || {
        plots
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match want {
        Some(w) => {
            // a number: that analysis of the file, from 1
            if let Some(p) = w
                .parse::<usize>()
                .ok()
                .and_then(|n| plots.get(n.checked_sub(1)?))
            {
                return Ok(p);
            }
            let w = w.to_ascii_lowercase();
            let key = match w.as_str() {
                "tran" | "transient" => "transient",
                "ac" => "ac analysis",
                "dc" => "dc transfer",
                "op" => "operating point",
                other => other,
            };
            plots
                .iter()
                .find(|p| p.name.to_ascii_lowercase().contains(key))
                .ok_or_else(|| {
                    format!(
                        "no `{w}` analysis in the file (found: {})",
                        names()
                    )
                })
        }
        None => plots
            .iter()
            .find(|p| p.len() > 1)
            .or(plots.first())
            .ok_or_else(|| "the raw file has no analysis".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::columns;

    /// v(d) from 0 to 2 for each v(g) and temp.
    fn family() -> XyPlot {
        let mut points = Vec::new();
        for (g, t) in [(1.0, 0.0), (2.0, 0.0), (1.0, 9.0), (2.0, 9.0)] {
            for d in 0..3 {
                let d = f64::from(d);
                points.push(vec![d, g, t, g * d + t]);
            }
        }
        let v = |n: &str, k: &str| (n.to_string(), k.to_string());
        XyPlot::from_raw(&RawPlot {
            title: "t".into(),
            date: String::new(),
            name: "DC transfer characteristic".into(),
            complex: false,
            vars: vec![
                v("v(d)", "voltage"),
                v("v(g)", "voltage"),
                v("temp", "notype"),
                v("i(vd)", "current"),
            ],
            columns: columns(&points),
            imag: Vec::new(),
        })
    }

    #[test]
    fn curves_of_two_sweeps_have_their_own_names() {
        let l = family().curve_labels().to_vec();
        assert_eq!(l[0].as_deref(), Some("v(g)=1 V, temp=0"));
        assert_eq!(l[3].as_deref(), Some("v(g)=2 V, temp=9"));
    }

    /// An analysis with one value for each name keeps its first one, and the
    /// names and units are what they are.
    #[test]
    fn single_values_have_names_and_units() {
        let plot = |name: &str, complex: bool, vars: &[&str]| {
            let values = vec![(1..=vars.len()).map(|k| k as f64).collect()];
            XyPlot::from_raw(&RawPlot {
                title: "t".into(),
                date: String::new(),
                name: name.into(),
                complex,
                vars: vars
                    .iter()
                    .map(|v| (v.to_string(), "voltage".to_string()))
                    .collect(),
                columns: columns(&values),
                imag: if complex {
                    columns(&values)
                } else {
                    Vec::new()
                },
            })
        };
        let of = |p: &XyPlot| -> Vec<(String, f64, f64, &'static str)> {
            p.first_values()
                .map(|(n, a, b, u)| (n.to_string(), a, b, u))
                .collect()
        };
        let op = plot("Operating Point", false, &["v(in)", "v(out)"]);
        assert_eq!(
            of(&op),
            [
                ("v(in)".into(), 1.0, 0.0, "V"),
                ("v(out)".into(), 2.0, 0.0, "V")
            ]
        );
        assert!(op.series("v(in)").is_ok());
        let pz = plot("Pole-Zero Analysis", true, &["v(pole(1))"]);
        assert_eq!(of(&pz), [("pole(1)".into(), 1.0, 1.0, "rad/s")]);
        let tf = plot(
            "Transfer Function",
            false,
            &["v(Transfer_function)", "v(output_impedance_at_V(out))"],
        );
        let units: Vec<_> = of(&tf).into_iter().map(|v| (v.0, v.3)).collect();
        assert_eq!(
            units,
            [
                ("Transfer_function".into(), ""),
                ("output_impedance_at_V(out)".into(), "Ω")
            ]
        );
        // a colon in a name is no view, and the old name still finds it
        let sens = plot("Sensitivity Analysis", false, &["v(c1:cap)"]);
        assert!(sens.series("c1:cap").is_ok());
        assert!(sens.series("v(c1:cap)").is_ok());
    }

    #[test]
    fn a_vector_can_be_the_x_axis() {
        let p = family().versus("i(vd)").unwrap();
        assert_eq!((p.x_name.as_str(), p.x_unit.as_str()), ("i(vd)", "A"));
        let s = p.series("v(d)").unwrap();
        assert_eq!(s.curves.len(), 4);
        assert_eq!(s.curves[1].points, [(0.0, 0.0), (2.0, 1.0), (4.0, 2.0)]);
        assert!(family().versus("v(none)").is_err());
        let opts = XyOptions {
            width: 600,
            title: None,
            x_range: None,
            log_x: None,
            cursors: Vec::new(),
        };
        assert!(svg(&p, &[s], &opts).contains("i(vd)"));
    }

    /// A first-order RC low-pass (R = 1k, C = 1n), as ngspice would write it:
    /// complex, frequency 1 Hz..10 MHz, 10 points per decade.
    fn rc_ac() -> RawPlot {
        let mut points = Vec::new();
        let mut imag = Vec::new();
        for i in 0..=70 {
            let f = 10f64.powf(f64::from(i) / 10.0);
            let w = 2.0 * std::f64::consts::PI * f * 1e-6; // ωRC
            let d = 1.0 + w * w;
            points.push(vec![f, 1.0, 1.0 / d]);
            imag.push(vec![0.0, 0.0, -w / d]);
        }
        RawPlot {
            title: "rc".into(),
            date: String::new(),
            name: "AC Analysis".into(),
            complex: true,
            vars: vec![
                ("frequency".into(), "frequency".into()),
                ("v(in)".into(), "voltage".into()),
                ("v(out)".into(), "voltage".into()),
            ],
            columns: columns(&points),
            imag: columns(&imag),
        }
    }

    /// `.dc v1 0 2 0.5 v2 1 3 1`: i = v1 * v2 / 1k.
    fn family_dc() -> RawPlot {
        let mut points = Vec::new();
        for v2 in [1.0, 2.0, 3.0] {
            for k in 0..=4 {
                let v1 = f64::from(k) * 0.5;
                points.push(vec![v1, v1, v2, -v1 * v2 / 1000.0]);
            }
        }
        RawPlot {
            title: "dc".into(),
            date: String::new(),
            name: "DC transfer characteristic".into(),
            complex: false,
            vars: vec![
                ("v(v-sweep)".into(), "voltage".into()),
                ("v(a)".into(), "voltage".into()),
                ("v(g)".into(), "voltage".into()),
                ("vs#branch".into(), "current".into()),
            ],
            columns: columns(&points),
            imag: Vec::new(),
        }
    }

    #[test]
    fn ac_views_match_the_formula() {
        let p = XyPlot::from_raw(&rc_ac());
        assert!(p.log_x && p.complex);
        assert_eq!(p.x_unit, "Hz");
        let fc = 1.0 / (2.0 * std::f64::consts::PI * 1e-6); // 159.15 kHz
        let db = p.series("v(out)").unwrap();
        assert_eq!(
            (db.name.as_str(), db.unit.as_str()),
            ("v(out) magnitude", "dB")
        );
        let at = db.curves[0].at(fc, true).unwrap();
        assert!((at + 3.0103).abs() < 0.05, "{at}");
        for spec in ["vp(out)", "ph(v(out))", "out:phase", "v(out):phase"] {
            let ph = p.series(spec).unwrap();
            assert_eq!(ph.unit, "deg", "{spec}");
            let v = ph.curves[0].at(fc, true).unwrap();
            assert!((v + 45.0).abs() < 0.5, "{spec}: {v}");
        }
        let m = p.series("vm(out)").unwrap();
        assert!((m.curves[0].at(1.0, true).unwrap() - 1.0).abs() < 1e-6);
        assert_eq!(p.series("vdb(out)").unwrap(), db);
        assert_eq!(p.series("db(v(out))").unwrap(), db);
        assert!(
            p.series("v(nope)")
                .unwrap_err()
                .contains("has: v(in), v(out)")
        );
        assert!(p.series("v(out):foo").unwrap_err().contains(":db"));
    }

    #[test]
    fn dc_families_split_and_label() {
        let p = XyPlot::from_raw(&family_dc());
        assert!(!p.log_x);
        let s = p.series("i(vs)").unwrap();
        assert_eq!(s.unit, "A");
        let labels: Vec<_> =
            s.curves.iter().map(|c| c.label.clone().unwrap()).collect();
        assert_eq!(labels, ["v(g)=1 V", "v(g)=2 V", "v(g)=3 V"]);
        assert_eq!(s.curves[2].points.len(), 5);
        assert!((s.curves[2].at(2.0, false).unwrap() + 0.006).abs() < 1e-12);
        assert!((s.curves[1].at(0.75, false).unwrap() + 0.0015).abs() < 1e-12);
        assert!(p.series("i(vs):phase").unwrap_err().contains("real values"));
        let svg = svg(
            &p,
            &[s],
            &XyOptions {
                width: 800,
                title: Some("t".into()),
                x_range: None,
                log_x: None,
                cursors: Vec::new(),
            },
        );
        assert_eq!(svg.matches("class=\"xy\"").count(), 3);
        assert!(svg.contains("v(g)=2 V"));
    }

    #[test]
    fn numbers_with_units() {
        assert_eq!(si(251188.6, "Hz"), "251.2 kHz");
        assert_eq!(si(0.0003703, "A"), "370.3 µA");
        assert_eq!(si(0.0, "V"), "0 V");
        assert_eq!(si(-17.12, ""), "-17.12");
        assert_eq!(parse_si("10MEG").unwrap(), 1e7);
        assert_eq!(parse_si("1k").unwrap(), 1e3);
        assert_eq!(parse_si("2.5").unwrap(), 2.5);
        assert_eq!(parse_si("1e3").unwrap(), 1e3);
        assert!((parse_si("100mV").unwrap() - 0.1).abs() < 1e-15);
        assert!(parse_si("x").is_err());
    }

    #[test]
    fn picking_analyses() {
        let plots = [family_dc(), rc_ac()];
        assert_eq!(pick(&plots, Some("ac")).unwrap().name, "AC Analysis");
        assert_eq!(
            pick(&plots, None).unwrap().name,
            "DC transfer characteristic"
        );
        assert!(
            pick(&plots, Some("tran"))
                .unwrap_err()
                .contains("found: DC")
        );
    }
}
