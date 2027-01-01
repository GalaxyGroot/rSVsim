//! The calculator for DC and AC analyses: formulas and measurements over the
//! swept quantity (`bw(v(out))`, `pm(v(out)/v(in))`, `trip(v(out))`).
//!
//! A nested sweep has several curves; a formula is worked out for each. AC
//! values stay complex until a function needs their size, dB or phase.
//! Between two points, values are read on a straight line, over log f when
//! the sweep is logarithmic.

use std::{cell::RefCell, collections::HashMap};

use crate::xy::{Curve, Part, Series, XyPlot, parse_si, si, unwrap_deg};

/// A group of [`FUNCTIONS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Math,
    Ac,
    Dc,
    Any,
}

impl Kind {
    pub const ALL: [(Kind, &'static str); 4] = [
        (Kind::Ac, "AC measurements (give a number)"),
        (Kind::Dc, "DC measurements (give a number)"),
        (Kind::Any, "Measurements on both (give a number)"),
        (Kind::Math, "Math and curves"),
    ];
}

#[derive(Debug)]
pub struct Function {
    pub name: &'static str,
    /// Fewest and most arguments.
    count: (usize, usize),
    pub kind: Kind,
    pub args: &'static str,
    pub help: &'static str,
}

const fn f(
    name: &'static str,
    count: (usize, usize),
    kind: Kind,
    args: &'static str,
    help: &'static str,
) -> Function {
    Function {
        name,
        count,
        kind,
        args,
        help,
    }
}

const ONE: (usize, usize) = (1, 1);

#[rustfmt::skip]
pub const FUNCTIONS: &[Function] = &[
    f("bw", (1, 2), Kind::Ac, "x[, db]", "bandwidth: where the gain is 3 dB below its low-frequency value; between both edges for a band-pass"),
    f("ugf", ONE, Kind::Ac, "x", "unity-gain frequency: where the gain falls to 1 (0 dB)"),
    f("gbw", ONE, Kind::Ac, "x", "gain at the lowest frequency times bandwidth"),
    f("dcgain", ONE, Kind::Ac, "x", "gain at the lowest frequency, in dB"),
    f("pm", ONE, Kind::Ac, "x", "phase margin of a loop gain; an inverting one counts from 180 deg"),
    f("gm", ONE, Kind::Ac, "x", "gain margin of a loop gain, in dB"),
    f("trip", ONE, Kind::Dc, "x", "switching point: where the output equals the swept input"),
    f("maxslope", ONE, Kind::Dc, "x", "the steepest slope: the DC gain of an amplifier or inverter"),
    f("swing", (1, 2), Kind::Dc, "x[, gain]", "output range where the slope is at least half of the steepest (or `gain`)"),
    f("vil", ONE, Kind::Dc, "x", "highest input read as low (slope 1, first)"),
    f("vih", ONE, Kind::Dc, "x", "lowest input read as high (slope 1, last)"),
    f("vol", ONE, Kind::Dc, "x", "output low level, at slope 1"),
    f("voh", ONE, Kind::Dc, "x", "output high level, at slope 1"),
    f("nml", ONE, Kind::Dc, "x", "low noise margin: vil - vol"),
    f("nmh", ONE, Kind::Dc, "x", "high noise margin: voh - vih"),
    f("value", (2, 2), Kind::Any, "x, at", "the value at a place, e.g. value(db(v(out)), 1meg)"),
    f("cross", (2, 3), Kind::Any, "x, level[, n]", "where x crosses a level for the first (nth) time"),
    f("slope", (2, 2), Kind::Any, "x, at", "the slope at a place"),
    f("ymax", ONE, Kind::Any, "x", "highest value"),
    f("ymin", ONE, Kind::Any, "x", "lowest value"),
    f("pp", ONE, Kind::Any, "x", "highest minus lowest value"),
    f("xmax", ONE, Kind::Any, "x", "where the highest value is"),
    f("xmin", ONE, Kind::Any, "x", "where the lowest value is"),
    f("db", ONE, Kind::Math, "x", "size in dB"),
    f("phase", ONE, Kind::Math, "x", "phase in degrees, without jumps"),
    f("mag", ONE, Kind::Math, "x", "size"),
    f("real", ONE, Kind::Math, "x", "real part"),
    f("imag", ONE, Kind::Math, "x", "imaginary part"),
    f("gdelay", ONE, Kind::Math, "x", "group delay"),
    f("deriv", ONE, Kind::Math, "x", "slope at every point"),
    f("abs", ONE, Kind::Math, "x", "size without sign"),
    f("sqrt", ONE, Kind::Math, "x", "square root"),
    f("exp", ONE, Kind::Math, "x", "e to the power x"),
    f("ln", ONE, Kind::Math, "x", "natural logarithm"),
    f("log10", ONE, Kind::Math, "x", "logarithm to base 10"),
];

/// The measurements of the right-click menu: label and function.
pub const AC_MENU: &[(&str, &str)] = &[
    ("Bandwidth (−3 dB)", "bw"),
    ("Unity-gain frequency", "ugf"),
    ("Phase margin", "pm"),
    ("Gain margin", "gm"),
    ("Gain at the lowest frequency", "dcgain"),
    ("Gain-bandwidth product", "gbw"),
];
pub const DC_MENU: &[(&str, &str)] = &[
    ("Switching point", "trip"),
    ("Gain (steepest slope)", "maxslope"),
    ("Output swing", "swing"),
    ("Low noise margin", "nml"),
    ("High noise margin", "nmh"),
    ("Maximum", "ymax"),
    ("Minimum", "ymin"),
];

fn function(name: &str) -> Option<&'static Function> {
    FUNCTIONS.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

/// A number, and where on the x axis it was found.
#[derive(Clone, Debug, PartialEq)]
pub struct Number {
    pub value: f64,
    pub unit: String,
    pub at: Vec<f64>,
}

impl Number {
    fn new(value: f64, unit: &str, at: &[f64]) -> Self {
        Number {
            value,
            unit: unit.into(),
            at: at.to_vec(),
        }
    }

    pub fn show(&self) -> String {
        match self.unit.as_str() {
            "dB" | "deg" => format!("{:.2} {}", self.value, self.unit),
            u => si(self.value, u),
        }
    }
}

/// A formula's result on one curve.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(Number),
    /// Complex values, one a point.
    Curve(Points),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Points {
    pub y: Vec<(f64, f64)>,
    /// All imaginary parts are 0 and mean nothing.
    pub real: bool,
    pub unit: String,
}

pub struct Row {
    /// The curve of a nested sweep: `v(g)=0.5`.
    pub label: Option<String>,
    pub result: Result<Value, String>,
}

pub struct Evaluation {
    pub rows: Vec<Row>,
    /// The vectors the formula reads.
    pub signals: Vec<String>,
}

#[derive(Clone, Debug)]
enum Node {
    Num(f64),
    /// A vector of the file, or one view of it (`vdb(out)`).
    Signal(String),
    /// The swept quantity.
    X,
    Call(&'static Function, Vec<Node>),
    Bin(char, Box<Node>, Box<Node>),
    Neg(Box<Node>),
}

/// Parentheses and signs inside each other, at most.
const DEPTH: usize = 60;

struct Parser<'a> {
    s: &'a str,
    plot: &'a XyPlot,
    vars: &'a HashMap<String, f64>,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn space(&mut self) {
        self.s = self.s.trim_start();
    }

    fn eat(&mut self, t: &str) -> bool {
        self.space();
        match self.s.strip_prefix(t) {
            Some(r) => {
                self.s = r;
                true
            }
            None => false,
        }
    }

    fn sum(&mut self) -> Result<Node, String> {
        self.depth += 1;
        if self.depth > DEPTH {
            return Err("the formula is nested too deeply".into());
        }
        let mut a = self.product()?;
        loop {
            let op = if self.eat("+") {
                '+'
            } else if self.eat("-") {
                '-'
            } else {
                break;
            };
            a = Node::Bin(op, Box::new(a), Box::new(self.product()?));
        }
        self.depth -= 1;
        Ok(a)
    }

    fn product(&mut self) -> Result<Node, String> {
        let mut a = self.sign()?;
        loop {
            let op = if self.eat("*") {
                '*'
            } else if self.eat("/") {
                '/'
            } else {
                return Ok(a);
            };
            a = Node::Bin(op, Box::new(a), Box::new(self.sign()?));
        }
    }

    fn sign(&mut self) -> Result<Node, String> {
        let mut minus = false;
        loop {
            if self.eat("-") {
                minus = !minus;
            } else if !self.eat("+") {
                break;
            }
        }
        let a = self.power()?;
        Ok(if minus { Node::Neg(Box::new(a)) } else { a })
    }

    fn power(&mut self) -> Result<Node, String> {
        let a = self.atom()?;
        if !self.eat("**") {
            return Ok(a);
        }
        self.depth += 1;
        if self.depth > DEPTH {
            return Err("the formula is nested too deeply".into());
        }
        let b = self.sign()?;
        self.depth -= 1;
        Ok(Node::Bin('^', Box::new(a), Box::new(b)))
    }

    fn atom(&mut self) -> Result<Node, String> {
        if self.eat("(") {
            let a = self.sum()?;
            if !self.eat(")") {
                return Err("a `)` is missing".into());
            }
            return Ok(a);
        }
        if self.eat("\"") {
            let (name, rest) =
                self.s.split_once('"').ok_or("a `\"` is missing")?;
            self.s = rest;
            return self.signal(name);
        }
        let Some(c) = self.s.chars().next() else {
            return Err("the formula is not complete".into());
        };
        if c.is_ascii_digit() || c == '.' {
            return self.number();
        }
        let end = self
            .s
            .find(|c: char| !(c.is_alphanumeric() || "_.$#[]".contains(c)))
            .unwrap_or(self.s.len());
        if end == 0 {
            return Err(format!("`{c}` is not expected here"));
        }
        let (word, rest) = self.s.split_at(end);
        if !rest.starts_with('(') {
            self.s = rest;
            if let Some(v) = self.vars.get(word) {
                return Ok(Node::Num(*v));
            }
            if self.plot.vector_series(word).is_ok() {
                return self.signal(word);
            }
            return match word {
                "pi" => Ok(Node::Num(std::f64::consts::PI)),
                "x" => Ok(Node::X),
                w if w.eq_ignore_ascii_case(&self.plot.x_name) => Ok(Node::X),
                w => self.signal(w),
            };
        }
        if let Some(f) = function(word) {
            self.s = &rest[1..];
            let mut args = Vec::new();
            if !self.eat(")") {
                loop {
                    args.push(self.sum()?);
                    if self.eat(")") {
                        break;
                    }
                    if !self.eat(",") {
                        return Err(format!("{word}( needs a `)`"));
                    }
                }
            }
            if args.len() < f.count.0 || args.len() > f.count.1 {
                return Err(format!("write {}({})", f.name, f.args));
            }
            return Ok(Node::Call(f, args));
        }
        // v(out), i(v1), vdb(out)
        let close = rest.find(')').ok_or("a `)` is missing")?;
        let name = &self.s[..end + close + 1];
        self.s = &rest[close + 1..];
        self.signal(name)
    }

    fn number(&mut self) -> Result<Node, String> {
        let b = self.s.as_bytes();
        let digits = |mut i: usize| {
            while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
                i += 1;
            }
            i
        };
        let mut end = digits(0);
        if matches!(b.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
            if b.get(end + 1 + sign).is_some_and(u8::is_ascii_digit) {
                end = digits(end + 1 + sign);
            }
        }
        // the scale and unit: 10k, 1meg, 100Hz, 2µ
        end += self.s[end..]
            .find(|c: char| !c.is_alphabetic())
            .unwrap_or(self.s.len() - end);
        let (n, rest) = self.s.split_at(end);
        self.s = rest;
        parse_si(n).map(Node::Num)
    }

    fn signal(&mut self, name: &str) -> Result<Node, String> {
        let mut spec = name.to_string();
        if let Some(rest) = self.s.strip_prefix(':') {
            let end = rest
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(rest.len());
            spec = format!("{name}:{}", &rest[..end]);
            self.s = &rest[end..];
        }
        match self.plot.vector_series(&spec) {
            Ok(_) => Ok(Node::Signal(spec)),
            Err(e) => match name.split_once('(') {
                Some((f, _))
                    if !f.eq_ignore_ascii_case("v")
                        && !f.eq_ignore_ascii_case("i") =>
                {
                    Err(format!(
                        "`{f}` is neither a function for DC and AC results \
                         nor a vector of this analysis"
                    ))
                }
                _ => Err(e),
            },
        }
    }
}

/// One curve of the sweep, while a formula is worked out on it.
struct Eval<'a> {
    plot: &'a XyPlot,
    segment: usize,
    x: &'a [f64],
    log: bool,
    signals: &'a RefCell<Vec<String>>,
}

fn times(a: &str, b: &str) -> String {
    match (a, b) {
        ("", u) | (u, "") => u.into(),
        ("V", "A") | ("A", "V") => "W".into(),
        _ => String::new(),
    }
}

fn per(a: &str, b: &str) -> String {
    match (a, b) {
        (a, b) if a == b => String::new(),
        (a, "") => a.into(),
        ("V", "A") => "Ω".into(),
        ("A", "V") => "S".into(),
        (a @ ("dB" | "deg"), _) => a.into(),
        (a, b) if !a.is_empty() => format!("{a}/{b}"),
        _ => String::new(),
    }
}

fn arith(op: char, a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    match op {
        '+' => (a.0 + b.0, a.1 + b.1),
        '-' => (a.0 - b.0, a.1 - b.1),
        '*' => (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0),
        '/' if a.1 == 0.0 && b.1 == 0.0 => (a.0 / b.0, 0.0),
        '/' => {
            let d = b.0 * b.0 + b.1 * b.1;
            ((a.0 * b.0 + a.1 * b.1) / d, (a.1 * b.0 - a.0 * b.1) / d)
        }
        // the power of a complex number, to a real one
        _ if a.1 == 0.0 => (a.0.powf(b.0), 0.0),
        _ => {
            let m = a.0.hypot(a.1).powf(b.0);
            let p = a.1.atan2(a.0) * b.0;
            (m * p.cos(), m * p.sin())
        }
    }
}

impl Points {
    fn real(y: Vec<f64>, unit: &str) -> Points {
        Points {
            y: y.into_iter().map(|v| (v, 0.0)).collect(),
            real: true,
            unit: unit.into(),
        }
    }

    /// Real values; the size of complex ones.
    fn plain(&self) -> Vec<f64> {
        self.y
            .iter()
            .map(|v| if self.real { v.0 } else { v.0.hypot(v.1) })
            .collect()
    }

    fn db(&self) -> Vec<f64> {
        if self.real && self.unit == "dB" {
            return self.plain();
        }
        self.y
            .iter()
            .map(|v| 20.0 * v.0.hypot(v.1).log10())
            .collect()
    }

    fn phase(&self) -> Result<Vec<f64>, String> {
        if self.real && self.unit == "deg" {
            return Ok(self.plain());
        }
        if self.real {
            return Err("the phase needs AC values, not dB or a size: \
                        use v(out) itself"
                .into());
        }
        let mut p: Vec<f64> =
            self.y.iter().map(|v| v.1.atan2(v.0).to_degrees()).collect();
        unwrap_deg(&mut p);
        Ok(p)
    }

    /// One view, as a plot shows it.
    fn part(&self, part: Part) -> Result<Points, String> {
        Ok(match part {
            Part::Db => Points::real(self.db(), "dB"),
            Part::Phase => Points::real(self.phase()?, "deg"),
            Part::Mag => Points::real(
                self.plain().iter().map(|v| v.abs()).collect(),
                &self.unit,
            ),
            Part::Real => {
                Points::real(self.y.iter().map(|v| v.0).collect(), &self.unit)
            }
            Part::Imag => {
                Points::real(self.y.iter().map(|v| v.1).collect(), &self.unit)
            }
        })
    }
}

/// The steep part of a DC transfer curve.
struct Steep {
    /// Where the slope passes the limit, before and after the steepest.
    x: (f64, f64),
    y: (f64, f64),
}

impl Eval<'_> {
    fn f(&self, x: f64) -> f64 {
        if self.log { x.log10() } else { x }
    }

    /// The place between points `i` and `i + 1` where `y` is at `level`.
    fn between(&self, y: &[f64], i: usize, level: f64) -> f64 {
        let k = (level - y[i]) / (y[i + 1] - y[i]);
        let (a, b) = (self.f(self.x[i]), self.f(self.x[i + 1]));
        let u = a + k * (b - a);
        if self.log { 10f64.powf(u) } else { u }
    }

    /// Every crossing of `level`: place, whether it rises, and the point
    /// before it.
    fn crossings(&self, y: &[f64], level: f64) -> Vec<(f64, bool, usize)> {
        (0..y.len().min(self.x.len()).saturating_sub(1))
            .filter(|i| y[*i].is_finite() && y[i + 1].is_finite())
            .filter(|i| (y[*i] >= level) != (y[i + 1] >= level))
            .map(|i| (self.between(y, i, level), y[i + 1] >= level, i))
            .collect()
    }

    fn at(&self, y: &[f64], x: f64) -> Result<f64, String> {
        let points = self.x.iter().copied().zip(y.iter().copied());
        let c = Curve {
            label: None,
            points: points.collect(),
        };
        // sweeps stop a rounding error before their end
        let ends = [c.points.first(), c.points.last()];
        let near = |p: &&(f64, f64)| (p.0 - x).abs() <= 1e-9 * x.abs();
        c.at(x, self.log)
            .or_else(|| ends.into_iter().flatten().find(near).map(|p| p.1))
            .filter(|v| v.is_finite())
            .ok_or_else(|| {
                let (lo, hi) = self.ends();
                let u = &self.plot.x_unit;
                format!(
                    "{} is outside the sweep, {} to {}",
                    si(x, u),
                    si(lo, u),
                    si(hi, u)
                )
            })
    }

    fn ends(&self) -> (f64, f64) {
        let a = self.x.first().copied().unwrap_or(0.0);
        let b = self.x.last().copied().unwrap_or(0.0);
        (a.min(b), a.max(b))
    }

    /// The slope at every point.
    fn slopes(&self, y: &[f64]) -> Result<Vec<f64>, String> {
        let n = y.len();
        if n < 2 {
            return Err("a slope needs two points".into());
        }
        Ok((0..n)
            .map(|i| {
                let (a, b) = (i.saturating_sub(1), (i + 1).min(n - 1));
                (y[b] - y[a]) / (self.x[b] - self.x[a])
            })
            .collect())
    }

    /// The highest value: its point.
    fn peak(y: &[f64]) -> Result<usize, String> {
        (0..y.len())
            .filter(|i| y[*i].is_finite())
            .reduce(|a, b| if y[b] > y[a] { b } else { a })
            .ok_or_else(|| "there are no values".into())
    }

    fn bandwidth(&self, p: &Points, drop: f64) -> Result<Number, String> {
        let db = p.db();
        let top = Self::peak(&db)?;
        let u = &self.plot.x_unit;
        let low = db[0];
        let level = if low >= db[top] - drop { low } else { db[top] } - drop;
        let c = self.crossings(&db, level);
        if low > level {
            // low-pass
            return c
                .iter()
                .find(|c| !c.1)
                .map(|c| Number::new(c.0, u, &[c.0]))
                .ok_or_else(|| {
                    format!(
                        "the gain does not fall {drop:.3} dB up to {}",
                        si(self.ends().1, u)
                    )
                });
        }
        let from = c.iter().rev().find(|c| c.1 && c.2 < top).map(|c| c.0);
        let to = c.iter().find(|c| !c.1 && c.2 >= top).map(|c| c.0);
        match (from, to) {
            (Some(a), Some(b)) => Ok(Number::new(b - a, u, &[a, b])),
            (Some(a), None) => Err(format!(
                "a high-pass: the gain is there from {} to the end of the \
                 sweep",
                si(a, u)
            )),
            _ => Err("the gain has no bandwidth in this sweep".into()),
        }
    }

    fn unity(&self, p: &Points) -> Result<f64, String> {
        let db = p.db();
        let c = self.crossings(&db, 0.0);
        c.iter().find(|c| !c.1).map(|c| c.0).ok_or_else(|| {
            if db.iter().all(|v| *v < 0.0) {
                "the gain is below 1 (0 dB) everywhere".into()
            } else {
                format!(
                    "the gain is still above 1 (0 dB) at {}",
                    si(self.ends().1, &self.plot.x_unit)
                )
            }
        })
    }

    /// The phase, from 0 for a gain that inverts at the start.
    fn loop_phase(p: &Points) -> Result<Vec<f64>, String> {
        let mut ph = p.phase()?;
        let first = ph
            .iter()
            .copied()
            .find(|v| v.is_finite())
            .ok_or("there are no values")?;
        let start = first - 360.0 * (first / 360.0).round();
        let zero = if start.abs() > 135.0 {
            180.0 * start.signum()
        } else {
            0.0
        };
        ph.iter_mut().for_each(|v| *v += start - first - zero);
        Ok(ph)
    }

    /// Around the steepest point: where the slope is at least `limit`
    /// (none: half of the steepest).
    fn steep(&self, y: &[f64], limit: Option<f64>) -> Result<Steep, String> {
        let s: Vec<f64> = self.slopes(y)?.iter().map(|v| v.abs()).collect();
        let top = Self::peak(&s)?;
        let limit = limit.unwrap_or(s[top] / 2.0);
        if s[top] <= limit {
            return Err(format!(
                "the slope is nowhere above {}, at most {}",
                si(limit, ""),
                si(s[top], "")
            ));
        }
        let c = self.crossings(&s, limit);
        let (first, last) = (self.x[0], self.x[self.x.len() - 1]);
        let a = c.iter().rev().find(|c| c.2 < top).map_or(first, |c| c.0);
        let b = c.iter().find(|c| c.2 >= top).map_or(last, |c| c.0);
        Ok(Steep {
            x: (a, b),
            y: (self.at(y, a)?, self.at(y, b)?),
        })
    }

    fn node(&self, n: &Node) -> Result<Value, String> {
        Ok(match n {
            Node::Num(v) => Value::Number(Number::new(*v, "", &[])),
            Node::X => {
                Value::Curve(Points::real(self.x.to_vec(), &self.plot.x_unit))
            }
            Node::Signal(spec) => Value::Curve(self.signal(spec)?),
            Node::Neg(a) => match self.node(a)? {
                Value::Number(mut n) => {
                    n.value = -n.value;
                    Value::Number(n)
                }
                Value::Curve(mut p) => {
                    p.y.iter_mut().for_each(|v| *v = (-v.0, -v.1));
                    Value::Curve(p)
                }
            },
            Node::Bin(op, a, b) => {
                self.bin(*op, self.node(a)?, self.node(b)?)?
            }
            Node::Call(f, args) => self.call(f, args)?,
        })
    }

    fn signal(&self, spec: &str) -> Result<Points, String> {
        if let Some((name, y, unit)) = self.plot.vector(spec, self.segment) {
            let mut s = self.signals.borrow_mut();
            if !s.contains(&name) {
                s.push(name);
            }
            return Ok(Points {
                y,
                real: !self.plot.complex,
                unit,
            });
        }
        let s = self.plot.vector_series(spec)?;
        let c = s.curves.get(self.segment).ok_or("no such curve")?;
        if let Some(name) = s.name.split(' ').next() {
            self.signals.borrow_mut().push(name.to_string());
        }
        let y = c.points.iter().map(|p| p.1).collect();
        Ok(Points::real(y, &s.unit))
    }

    fn bin(&self, op: char, a: Value, b: Value) -> Result<Value, String> {
        let unit = |a: &str, b: &str| match op {
            '+' | '-' if a.is_empty() => b.to_string(),
            '+' | '-' if b.is_empty() || a == b => a.to_string(),
            '*' => times(a, b),
            '/' => per(a, b),
            _ => String::new(),
        };
        Ok(match (a, b) {
            (Value::Number(a), Value::Number(b)) => Value::Number(Number {
                value: arith(op, (a.value, 0.0), (b.value, 0.0)).0,
                unit: unit(&a.unit, &b.unit),
                at: Vec::new(),
            }),
            (Value::Curve(p), Value::Number(n)) => Value::Curve(Points {
                unit: unit(&p.unit, &n.unit),
                real: p.real,
                y: p.y.iter().map(|v| arith(op, *v, (n.value, 0.0))).collect(),
            }),
            (Value::Number(n), Value::Curve(p)) => {
                if op == '^' && !p.real {
                    return Err("a power needs real numbers".into());
                }
                Value::Curve(Points {
                    unit: unit(&n.unit, &p.unit),
                    real: p.real,
                    y: p.y
                        .iter()
                        .map(|v| arith(op, (n.value, 0.0), *v))
                        .collect(),
                })
            }
            (Value::Curve(a), Value::Curve(b)) => {
                if op == '^' && !b.real {
                    return Err("a power needs real numbers".into());
                }
                Value::Curve(Points {
                    unit: unit(&a.unit, &b.unit),
                    real: a.real && b.real,
                    y: a.y
                        .iter()
                        .zip(&b.y)
                        .map(|(a, b)| arith(op, *a, *b))
                        .collect(),
                })
            }
        })
    }

    fn number(&self, n: &Node, what: &str) -> Result<f64, String> {
        match self.node(n)? {
            Value::Number(n) if n.value.is_finite() => Ok(n.value),
            _ => Err(format!("{what} must be a number")),
        }
    }

    fn call(&self, f: &Function, args: &[Node]) -> Result<Value, String> {
        let first = self.node(args.first().ok_or("an argument is missing")?)?;
        let p = match (first, f.kind) {
            (Value::Curve(p), _) => p,
            (Value::Number(n), Kind::Math) => {
                let v = n.value;
                let (v, unit) = match f.name {
                    "db" => (20.0 * v.abs().log10(), "dB"),
                    "mag" | "abs" => (v.abs(), n.unit.as_str()),
                    "real" => (v, n.unit.as_str()),
                    "sqrt" => (v.sqrt(), ""),
                    "exp" => (v.exp(), ""),
                    "ln" => (v.ln(), ""),
                    "log10" => (v.log10(), ""),
                    _ => return Err(format!("{}() needs a curve", f.name)),
                };
                return Ok(Value::Number(Number::new(v, unit, &[])));
            }
            _ => return Err(format!("{}() needs a curve", f.name)),
        };
        if p.y.is_empty() || p.y.len() != self.x.len() {
            return Err("there are no values".into());
        }
        if f.kind == Kind::Ac && !self.plot.complex {
            return Err(format!("{}() is for AC results", f.name));
        }
        if f.kind == Kind::Dc && self.plot.complex {
            return Err(format!("{}() is for DC results", f.name));
        }
        let xu = self.plot.x_unit.as_str();
        let u = p.unit.as_str();
        let each = |g: fn(f64) -> f64, unit: &str| {
            Points::real(p.plain().into_iter().map(g).collect(), unit)
        };
        let num = |v: f64, unit: &str, at: &[f64]| {
            Ok(Value::Number(Number::new(v, unit, at)))
        };
        let y = p.plain();
        let curve = match f.name {
            "db" => p.part(Part::Db)?,
            "phase" => p.part(Part::Phase)?,
            "mag" | "abs" => p.part(Part::Mag)?,
            "real" => p.part(Part::Real)?,
            "imag" => p.part(Part::Imag)?,
            "sqrt" => each(f64::sqrt, ""),
            "exp" => each(f64::exp, ""),
            "ln" => each(f64::ln, ""),
            "log10" => each(f64::log10, ""),
            "deriv" => Points::real(self.slopes(&y)?, &per(u, xu)),
            "gdelay" => {
                // −dφ/dω, φ in degrees and ω = 2πf
                let s = self.slopes(&p.phase()?)?;
                Points::real(s.iter().map(|v| -v / 360.0).collect(), "s")
            }
            "bw" => {
                let half = -20.0 * std::f64::consts::FRAC_1_SQRT_2.log10();
                let drop = match args.get(1) {
                    Some(n) => self.number(n, "the drop in dB")?,
                    None => half,
                };
                if drop <= 0.0 {
                    return Err("the drop in dB must be above 0".into());
                }
                return Ok(Value::Number(self.bandwidth(&p, drop)?));
            }
            "ugf" => {
                let x = self.unity(&p)?;
                return num(x, xu, &[x]);
            }
            "dcgain" => return num(p.db()[0], "dB", &[self.x[0]]),
            "gbw" => {
                let drop = 20.0 * std::f64::consts::SQRT_2.log10();
                let b = self.bandwidth(&p, drop)?;
                let gain = 10f64.powf(p.db()[0] / 20.0);
                return num(gain * b.value, xu, &b.at);
            }
            "pm" => {
                let ph = Self::loop_phase(&p)?;
                let x = self.unity(&p)?;
                return num(180.0 + self.at(&ph, x)?, "deg", &[x]);
            }
            "gm" => {
                let ph = Self::loop_phase(&p)?;
                let x = self
                    .crossings(&ph, -180.0)
                    .iter()
                    .find(|c| !c.1)
                    .map(|c| c.0)
                    .ok_or(
                        "the phase does not reach -180 deg: no limit in \
                         this sweep",
                    )?;
                return num(-self.at(&p.db(), x)?, "dB", &[x]);
            }
            "trip" => {
                let d: Vec<f64> =
                    y.iter().zip(self.x).map(|(y, x)| y - x).collect();
                let x = self
                    .crossings(&d, 0.0)
                    .first()
                    .map(|c| c.0)
                    .ok_or("the output is never equal to the input")?;
                return num(x, xu, &[x]);
            }
            "maxslope" => {
                let s = self.slopes(&y)?;
                let size: Vec<f64> = s.iter().map(|v| v.abs()).collect();
                let i = Self::peak(&size)?;
                return num(s[i], &per(u, xu), &[self.x[i]]);
            }
            "swing" => {
                let g = args
                    .get(1)
                    .map(|n| self.number(n, "the gain"))
                    .transpose()?;
                let s = self.steep(&y, g.map(f64::abs))?;
                return num((s.y.0 - s.y.1).abs(), u, &[s.x.0, s.x.1]);
            }
            "vil" | "vih" | "vol" | "voh" | "nml" | "nmh" => {
                let s = self.steep(&y, Some(1.0))?;
                let (il, ih) = (s.x.0.min(s.x.1), s.x.0.max(s.x.1));
                let (ol, oh) = (s.y.0.min(s.y.1), s.y.0.max(s.y.1));
                let falls = (s.y.0 > s.y.1) == (s.x.0 < s.x.1);
                let (at_low, at_high) = if falls { (ih, il) } else { (il, ih) };
                return match f.name {
                    "vil" => num(il, xu, &[il]),
                    "vih" => num(ih, xu, &[ih]),
                    "vol" => num(ol, u, &[at_low]),
                    "voh" => num(oh, u, &[at_high]),
                    "nml" => num(il - ol, u, &[il, at_low]),
                    _ => num(oh - ih, u, &[ih, at_high]),
                };
            }
            "value" => {
                let x = self.number(&args[1], "the place")?;
                return num(self.at(&y, x)?, u, &[x]);
            }
            "slope" => {
                let x = self.number(&args[1], "the place")?;
                let s = self.slopes(&y)?;
                return num(self.at(&s, x)?, &per(u, xu), &[x]);
            }
            "cross" => {
                let level = self.number(&args[1], "the level")?;
                let n = match args.get(2) {
                    Some(n) => self.number(n, "n")?.max(0.0) as usize,
                    None => 1,
                };
                let c = self.crossings(&y, level);
                let x = n
                    .checked_sub(1)
                    .and_then(|n| c.get(n))
                    .map(|c| c.0)
                    .ok_or(format!(
                        "it crosses {} {} time(s)",
                        si(level, u),
                        c.len()
                    ))?;
                return num(x, xu, &[x]);
            }
            "ymax" | "xmax" | "ymin" | "xmin" | "pp" => {
                let low: Vec<f64> = y.iter().map(|v| -v).collect();
                let (hi, lo) = (Self::peak(&y)?, Self::peak(&low)?);
                let (xh, xl) = (self.x[hi], self.x[lo]);
                return match f.name {
                    "ymax" => num(y[hi], u, &[xh]),
                    "xmax" => num(xh, xu, &[xh]),
                    "ymin" => num(y[lo], u, &[xl]),
                    "xmin" => num(xl, xu, &[xl]),
                    _ => num(y[hi] - y[lo], u, &[xl, xh]),
                };
            }
            n => return Err(format!("{n}() is not a function")),
        };
        Ok(Value::Curve(curve))
    }
}

/// Work out `text` on every curve of `plot`. `vars`: saved numbers.
pub fn evaluate(
    plot: &XyPlot,
    text: &str,
    vars: &HashMap<String, f64>,
) -> Result<Evaluation, String> {
    let expanded = crate::func::expand(text)?;
    let mut p = Parser {
        s: &expanded,
        plot,
        vars,
        depth: 0,
    };
    let node = p.sum()?;
    p.space();
    if !p.s.is_empty() {
        return Err(format!("`{}` is not expected here", p.s));
    }
    let signals = RefCell::new(Vec::new());
    let rows: Vec<Row> = plot
        .curves()
        .enumerate()
        .map(|(segment, (x, label))| {
            let e = Eval {
                plot,
                segment,
                x,
                log: plot.log_x,
                signals: &signals,
            };
            let result = e.node(&node).and_then(|v| match v {
                Value::Number(n) if !n.value.is_finite() => {
                    Err("the result is not a finite number".into())
                }
                v => Ok(v),
            });
            Row {
                label: label.cloned(),
                result,
            }
        })
        .collect();
    // wrong everywhere: one message
    if let Some(Err(e)) = rows.first().map(|r| &r.result)
        && rows.iter().all(|r| r.result.is_err())
    {
        return Err(e.clone());
    }
    if rows.is_empty() {
        return Err("the analysis has no points".into());
    }
    Ok(Evaluation {
        rows,
        signals: signals.into_inner(),
    })
}

/// A formula as a plot's series; AC values as `part` (dB without one).
pub fn series(
    plot: &XyPlot,
    text: &str,
    part: Option<Part>,
) -> Result<Series, String> {
    let e = evaluate(plot, text, &HashMap::new())?;
    let mut unit = String::new();
    let mut curves = Vec::new();
    for ((x, label), row) in plot.curves().zip(e.rows) {
        let p = match row.result? {
            Value::Curve(p) => p,
            Value::Number(n) => {
                return Err(format!(
                    "`{text}` is a number, {}, not a curve",
                    n.show()
                ));
            }
        };
        let p = match part {
            Some(part) => p.part(part)?,
            None if p.real => p,
            None => p.part(Part::Db)?,
        };
        unit.clone_from(&p.unit);
        curves.push(Curve {
            label: label.cloned(),
            points: x.iter().copied().zip(p.plain()).collect(),
        });
    }
    let shown = match part {
        Some(p) => format!("{text} {}", p.suffix()),
        None => text.to_string(),
    };
    Ok(Series {
        name: shown,
        unit,
        curves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::{RawPlot, columns};

    /// An AC analysis, 20 points a decade from 1 Hz to 1 GHz; `h` gives
    /// v(out) for v(in) = 1.
    fn ac(h: impl Fn(f64) -> (f64, f64)) -> XyPlot {
        let f: Vec<f64> =
            (0..=180).map(|k| 10f64.powf(k as f64 / 20.0)).collect();
        XyPlot::from_raw(&RawPlot {
            title: "t".into(),
            date: String::new(),
            name: "AC Analysis".into(),
            complex: true,
            vars: vec![
                ("frequency".into(), "frequency".into()),
                ("v(out)".into(), "voltage".into()),
                ("v(in)".into(), "voltage".into()),
            ],
            columns: vec![
                f.clone().into(),
                f.iter().map(|f| h(*f).0).collect::<Vec<_>>().into(),
                vec![1.0; f.len()].into(),
            ],
            imag: vec![
                vec![0.0; f.len()].into(),
                f.iter().map(|f| h(*f).1).collect::<Vec<_>>().into(),
                vec![0.0; f.len()].into(),
            ],
        })
    }

    /// `gain` with poles at these frequencies.
    fn poles(gain: f64, p: &[f64]) -> impl Fn(f64) -> (f64, f64) {
        let p = p.to_vec();
        move |f| {
            p.iter()
                .fold((gain, 0.0), |h, p| arith('/', h, (1.0, f / p)))
        }
    }

    fn dc(points: &[(f64, f64)]) -> XyPlot {
        XyPlot::from_raw(&RawPlot {
            title: "t".into(),
            date: String::new(),
            name: "DC transfer characteristic".into(),
            complex: false,
            vars: vec![
                ("v-sweep".into(), "voltage".into()),
                ("v(out)".into(), "voltage".into()),
                ("i(v1)".into(), "current".into()),
            ],
            columns: columns(
                &points
                    .iter()
                    .map(|p| vec![p.0, p.1, 1e-3])
                    .collect::<Vec<_>>(),
            ),
            imag: Vec::new(),
        })
    }

    fn num(p: &XyPlot, text: &str) -> Number {
        let e = evaluate(p, text, &HashMap::new())
            .unwrap_or_else(|e| panic!("{text}: {e}"));
        match e.rows.into_iter().next().unwrap().result.unwrap() {
            Value::Number(n) => n,
            v => panic!("{text}: {v:?}"),
        }
    }

    fn close(p: &XyPlot, text: &str, want: f64, rel: f64) {
        let got = num(p, text).value;
        assert!(
            (got - want).abs() <= rel * want.abs(),
            "{text}: got {got}, want {want}"
        );
    }

    #[test]
    fn an_amplifier_with_two_poles() {
        // 80 dB, 1 kHz and 10 MHz: |H| = 1 where
        // (1 + (f/1k)²)(1 + (f/10M)²) = 1e8
        let p = ac(poles(1e4, &[1e3, 1e7]));
        let (a, b) = (1e-6f64, 1e-14f64);
        let q = a + b;
        let ugf = ((-q + (q * q + 4.0 * a * b * (1e8 - 1.0)).sqrt())
            / (2.0 * a * b))
            .sqrt();
        let pm = 180.0
            - (ugf / 1e3).atan().to_degrees()
            - (ugf / 1e7).atan().to_degrees();
        close(&p, "dcgain(v(out))", 80.0, 1e-4);
        close(&p, "bw(v(out))", 1e3, 2e-3);
        close(&p, "bw(v(out), 3)", 997.6, 2e-3);
        close(&p, "ugf(v(out))", ugf, 2e-3);
        close(&p, "gbw(v(out))", 1e7, 2e-3);
        close(&p, "pm(v(out)/v(in))", pm, 2e-3);
        assert_eq!(num(&p, "ugf(db(v(out)))").at.len(), 1);
        // the same amplifier, inverting
        close(&p, "pm(-v(out))", pm, 2e-3);
        // group delay at low frequency: the sum of the time constants
        let tau = (1e-3 + 1e-7) / std::f64::consts::TAU;
        close(&p, "value(gdelay(v(out)), 10)", tau, 1e-2);
        let e = evaluate(&p, "gm(v(out))", &HashMap::new());
        assert!(e.err().unwrap().contains("-180"));
        assert_eq!(num(&p, "pm(v(out))").unit, "deg");
        assert!(num(&p, "ugf(v(out))").show().ends_with("MHz"));
    }

    #[test]
    fn three_poles_have_a_gain_margin() {
        // equal poles: -180 deg at √3 f0, where the gain is 1/8
        let p = ac(poles(4.0, &[1e5, 1e5, 1e5]));
        close(&p, "gm(v(out))", 20.0 * 2f64.log10(), 1e-2);
        close(&p, "gm(-v(out))", 20.0 * 2f64.log10(), 1e-2);
        let at = num(&p, "gm(v(out))").at[0];
        assert!((at / (3f64.sqrt() * 1e5) - 1.0).abs() < 5e-3, "{at}");
    }

    #[test]
    fn band_pass_and_high_pass() {
        // f/(f + f0) times a low-pass at 1 MHz
        let hp = |f: f64| arith('/', (0.0, f / 1e3), (1.0, f / 1e3));
        let p = ac(move |f| arith('/', hp(f), (1.0, f / 1e6)));
        close(&p, "bw(v(out))", 1e6 - 1e3, 5e-3);
        assert_eq!(num(&p, "bw(v(out))").at.len(), 2);
        let e = evaluate(&ac(hp), "bw(v(out))", &HashMap::new());
        assert!(e.err().unwrap().starts_with("a high-pass"));
        let e = evaluate(&ac(hp), "ugf(v(out))", &HashMap::new());
        assert!(e.err().unwrap().contains("below 1"));
    }

    /// v(out) falls from 1.8 V to 0 V around 0.9 V, slope -9 between.
    fn inverter() -> XyPlot {
        dc(&(0..=180)
            .map(|k| {
                let x = k as f64 / 100.0;
                (x, (0.9 - 9.0 * (x - 0.9)).clamp(0.0, 1.8))
            })
            .collect::<Vec<_>>())
    }

    #[test]
    fn an_inverter() {
        let p = inverter();
        close(&p, "trip(v(out))", 0.9, 1e-6);
        close(&p, "maxslope(v(out))", -9.0, 1e-6);
        close(&p, "swing(v(out))", 1.8, 2e-2);
        close(&p, "vil(v(out))", 0.8, 2e-2);
        close(&p, "vih(v(out))", 1.0, 2e-2);
        close(&p, "nml(v(out))", 0.8, 4e-2);
        close(&p, "nmh(v(out))", 0.8, 4e-2);
        close(&p, "cross(v(out), 1.35)", 0.85, 1e-6);
        close(&p, "value(v(out), 0.85) + 1", 2.35, 1e-6);
        close(&p, "xmin(v(out))", 1.0, 2e-2);
        close(&p, "ymax(v(out)/i(v1))", 1800.0, 1e-6);
        assert_eq!(num(&p, "ymax(v(out)/i(v1))").show(), "1.8 kΩ");
        assert_eq!(num(&p, "ymax(v(out)*i(v1))").unit, "W");
        assert_eq!(num(&p, "maxslope(v(out))").unit, "");
        // a buffer has no point with more slope than 1
        let q = dc(&[(0.0, 0.0), (1.0, 0.9), (2.0, 1.8)]);
        assert!(evaluate(&q, "nml(v(out))", &HashMap::new()).is_err());
    }

    #[test]
    fn a_nested_sweep_gives_a_row_for_each_curve() {
        let mut points = Vec::new();
        for g in [1.0, 2.0] {
            points.extend((0..5).map(|k| vec![k as f64, g * k as f64, g]));
        }
        let p = XyPlot::from_raw(&RawPlot {
            title: "t".into(),
            date: String::new(),
            name: "DC transfer characteristic".into(),
            complex: false,
            vars: vec![
                ("v-sweep".into(), "voltage".into()),
                ("i(vd)".into(), "current".into()),
                ("v(g)".into(), "voltage".into()),
            ],
            columns: columns(&points),
            imag: Vec::new(),
        });
        let e = evaluate(&p, "cross(i(vd), 5)", &HashMap::new()).unwrap();
        assert_eq!(e.signals, ["i(vd)"]);
        assert_eq!(e.rows.len(), 2);
        // the first curve ends at 4 A
        assert!(e.rows[0].result.is_err());
        assert_eq!(e.rows[1].label.as_deref(), Some("v(g)=2 V"));
        assert!(matches!(&e.rows[1].result,
            Ok(Value::Number(n)) if n.value == 2.5));
        let s = p.series("i(vd) * 2").unwrap();
        assert_eq!(s.curves[1].points[4], (4.0, 16.0));
        assert_eq!(s.unit, "A");
    }

    #[test]
    fn formulas_plot_like_vectors() {
        let p = ac(poles(10.0, &[1e3]));
        let s = p.series("v(out)/v(in)").unwrap();
        assert_eq!((s.name.as_str(), s.unit.as_str()), ("v(out)/v(in)", "dB"));
        assert!((s.curves[0].points[0].1 - 20.0).abs() < 1e-3);
        let s = p.series("v(out)/v(in):phase").unwrap();
        assert_eq!(s.name, "v(out)/v(in) phase");
        let last = s.curves[0].points.last().unwrap().1;
        assert!((last + 90.0).abs() < 1e-2, "{last}");
        // as before
        assert_eq!(p.series("vdb(out)").unwrap().name, "v(out) magnitude");
        let e = p.series("v(no)").unwrap_err();
        assert!(e.starts_with("no vector `v(no)`"), "{e}");
        assert!(p.series("bw(v(out))").unwrap_err().contains("a number"));
        assert_eq!(num(&p, "ymax(vdb(out))").unit, "dB");
        close(&p, "value(out:phase, 1k)", -45.0, 1e-3);
        close(&p, "2**3 + -1.5k / 1000 + pi - pi", 6.5, 1e-9);
        close(&p, "value(x, 100Hz)", 100.0, 1e-9);
    }

    #[test]
    fn wrong_formulas_are_errors() {
        let (a, d) = (ac(poles(10.0, &[1e3])), inverter());
        for t in [
            "",
            "(",
            "bw(",
            "bw()",
            "bw(v(out)",
            "bw(1)",
            "v(out",
            "1 +",
            "foo(v(out))",
            "v(out))",
            "\"v(out)",
            "trip(v(out))",
            "é",
            "pm(db(v(out)))",
            "bw(v(out), 0)",
            "value(v(out), 1)x",
            "cross(v(out), 1, -4)",
            "2**v(out)",
            "1/0",
            "v(out):no",
            "value(v(out), 1t)",
            "ln(0-1)",
            "bw(v(out), v(in))",
        ] {
            assert!(evaluate(&a, t, &HashMap::new()).is_err(), "{t}");
        }
        assert!(evaluate(&d, "bw(v(out))", &HashMap::new()).is_err());
        assert!(evaluate(&d, "phase(v(out))", &HashMap::new()).is_err());
        for deep in ["(".repeat(5000), "abs(".repeat(5000), "2**".repeat(5000)]
        {
            assert!(evaluate(&a, &deep, &HashMap::new()).is_err());
        }
        // empty and one-point analyses
        for n in 0..3 {
            let p = dc(&vec![(1.0, f64::NAN); n]);
            for f in FUNCTIONS {
                let _ = evaluate(
                    &p,
                    &format!("{}(v(out), 1)", f.name),
                    &HashMap::new(),
                );
                let _ = evaluate(
                    &p,
                    &format!("{}(v(out))", f.name),
                    &HashMap::new(),
                );
            }
        }
    }
}
