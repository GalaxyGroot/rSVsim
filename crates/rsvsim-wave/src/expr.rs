//! Derived signals (P8c): an expression over other signals, evaluated at
//! every change of its inputs, gives a new [`Sig`] that can be plotted,
//! searched and compared like any other.
//!
//! Syntax (Verilog-like): numbers `12`, `0x1f`, `8'hff`, `'b101`, `1.5e-3`;
//! signal names (any end of the full name, as elsewhere; `v(out)` and
//! `"odd name"` work too); slices `q[3:0]`, `q[2]`; operators, lowest
//! binding first: `?:`, `||`, `&&`, `|`, `^`, `&`, `== !=`, `< <= > >=`,
//! `<< >>`, `+ -`, `* / %`, unary `- ~ !`, `**` (power); the functions of
//! [`FUNCTIONS`]; the constant `pi`. Decimal numbers may have a SPICE scale
//! and a unit: `10k`, `2meg`, `5ns`, `0.5V`.
//!
//! Integer results take the widest operand's width and wrap like Verilog;
//! comparisons are 1 bit; an unsized number is as wide as its value
//! (`0x10` is 5 bits). A real operand makes the result real. An unknown
//! (`x`/`z`) input bit makes the result unknown. Plain decimal numbers among
//! themselves are ordinary math instead: `1/3` is 0.333, `2*8` is 16.
//!
//! A measurement (`avg(x)`, `rise(x)`, ...) reads its signal over a time
//! range and is a number, which can be used like any other:
//! `v(out) - avg(v(out))` is a signal, `rms(v(out)) * 2` a number.

use std::{cell::Cell, collections::HashMap};

use crate::{
    Bits, Sig, Val, Zs, convert, eye, func, measure,
    measure::Wave,
    plot::{unit_of, value_at},
    resolve_name, spectrum,
};

/// What a function works on (also its group in the calculator).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Each value by itself.
    Math,
    /// A signal over a time range, giving a number.
    Measure,
    /// A signal, giving a signal.
    Signal,
}

/// A function: name, fewest and most arguments, kind, arguments, meaning.
pub struct Function {
    pub name: &'static str,
    min: usize,
    max: usize,
    pub kind: Kind,
    pub args: &'static str,
    pub help: &'static str,
}

const fn f(
    name: &'static str,
    (min, max): (usize, usize),
    kind: Kind,
    args: &'static str,
    help: &'static str,
) -> Function {
    Function {
        name,
        min,
        max,
        kind,
        args,
        help,
    }
}

/// Every function, for the parser, the help and the calculator's buttons.
#[rustfmt::skip]
pub const FUNCTIONS: &[Function] = {
    use Kind::{Math as M, Measure as R, Signal as S};
    const ONE: (usize, usize) = (1, 1);
    const TWO: (usize, usize) = (2, 2);
    &[
        f("abs", ONE, M, "x", "without its sign"),
        f("sqrt", ONE, M, "x", "square root"),
        f("pow", TWO, M, "x, y", "x to the power y, as x**y"),
        f("exp", ONE, M, "x", "e to the power x"),
        f("ln", ONE, M, "x", "natural logarithm"),
        f("log10", ONE, M, "x", "logarithm to base 10"),
        f("log2", ONE, M, "x", "logarithm to base 2"),
        f("db", ONE, M, "x", "decibels of a voltage or current: 20*log10(abs(x))"),
        f("db10", ONE, M, "x", "decibels of a power: 10*log10(abs(x))"),
        f("sin", ONE, M, "x", "sine, x in radians"),
        f("cos", ONE, M, "x", "cosine, x in radians"),
        f("tan", ONE, M, "x", "tangent, x in radians"),
        f("asin", ONE, M, "x", "arcsine, in radians"),
        f("acos", ONE, M, "x", "arccosine, in radians"),
        f("atan", ONE, M, "x", "arctangent, in radians"),
        f("atan2", TWO, M, "y, x", "the angle of the point (x, y), in radians"),
        f("sinh", ONE, M, "x", "hyperbolic sine"),
        f("cosh", ONE, M, "x", "hyperbolic cosine"),
        f("tanh", ONE, M, "x", "hyperbolic tangent"),
        f("deg", ONE, M, "x", "radians to degrees"),
        f("rad", ONE, M, "x", "degrees to radians"),
        f("floor", ONE, M, "x", "round down"),
        f("ceil", ONE, M, "x", "round up"),
        f("round", ONE, M, "x", "round to the nearest whole number"),
        f("sign", ONE, M, "x", "-1, 0 or 1"),
        f("min", TWO, M, "a, b", "the lower of two (over time: ymin)"),
        f("max", TWO, M, "a, b", "the higher of two (over time: ymax)"),
        f("fact", ONE, M, "n", "factorial"),
        f("ncr", TWO, M, "n, r", "ways to choose r of n"),
        f("npr", TWO, M, "n, r", "ways to arrange r of n"),
        f("gcd", TWO, M, "a, b", "greatest common divisor"),
        f("lcm", TWO, M, "a, b", "least common multiple"),
        f("signed", ONE, M, "bits", "a bus as a two's complement number"),
        f("real", ONE, M, "bits", "a bus as a number that doesn't wrap"),
        f("avg", ONE, R, "x", "average over time"),
        f("rms", ONE, R, "x", "root mean square"),
        f("stddev", ONE, R, "x", "RMS without the average (AC part)"),
        f("ymin", ONE, R, "x", "lowest value"),
        f("ymax", ONE, R, "x", "highest value"),
        f("pp", ONE, R, "x", "peak to peak"),
        f("freq", ONE, R, "x", "average frequency"),
        f("period", ONE, R, "x", "average period"),
        f("duty", ONE, R, "x", "duty cycle in %"),
        f("rise", (1, 3), R, "x[, from, to]", "time of the first rising edge, 10% to 90% or between two levels"),
        f("fall", (1, 3), R, "x[, from, to]", "time of the first falling edge, 90% to 10% or between two levels"),
        f("slew", ONE, R, "x", "slope of the first rising edge, 10% to 90%"),
        f("overshoot", ONE, R, "x", "peak above the high level, in % of the height"),
        f("delay", TWO, R, "a, b", "from the first edge of a to the next edge of b, at 50%"),
        f("cross", (2, 3), R, "x, level[, n]", "time of the first (nth) crossing of a level"),
        f("value", TWO, R, "x, time", "the value at a time, e.g. value(x, 5ns)"),
        f("integ", ONE, R, "x", "area under x"),
        f("thd", (1, 2), R, "x[, freq]", "total harmonic distortion in %; with the frequency, over whole periods"),
        f("snr", (1, 2), R, "x[, freq]", "signal to noise in dB, without the harmonics"),
        f("sndr", (1, 2), R, "x[, freq]", "signal to noise and distortion in dB"),
        f("sfdr", (1, 2), R, "x[, freq]", "the tone to the largest other line of the spectrum, in dB"),
        f("enob", (1, 2), R, "x[, freq]", "effective number of bits, from sndr"),
        f("jitter", (1, 2), R, "x[, rate]", "RMS jitter of the edges against an even clock; rate: bits per second, or the time of a bit"),
        f("jitterpp", (1, 2), R, "x[, rate]", "the same, peak to peak"),
        f("pjitter", ONE, R, "clock", "RMS jitter of a clock's period"),
        f("ccjitter", ONE, R, "clock", "RMS jitter from one period of a clock to the next"),
        f("eyeh", (1, 2), R, "x[, rate]", "height of the eye diagram's opening"),
        f("eyew", (1, 2), R, "x[, rate]", "width of the eye diagram's opening"),
        f("deriv", ONE, S, "x", "slope of an analog signal"),
        f("iinteg", ONE, S, "x", "running integral"),
        f("dac", (1, 3), S, "bus[, lo, hi]", "a bus as an analog signal: all zeros is lo (0), all ones is hi (1)"),
        f("adc", (4, 4), S, "x, bits, lo, hi", "an analog signal as a bus of this many bits"),
        f("logic", (1, 2), S, "x[, level]", "an analog signal as 0 and 1; level: the middle"),
        f("bus", (1, 128), S, "msb, ..., lsb", "signals joined to a bus, analog ones too"),
        f("sample", TWO, S, "x, clock", "the value at each rising edge of a clock, held"),
        f("clip", (3, 3), S, "x, from, to", "only this time range, e.g. clip(x, 1us, 3us)"),
    ]
};

/// The function of this name.
pub fn function(name: &str) -> Option<&'static Function> {
    FUNCTIONS.iter().find(|f| f.name == name)
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    /// Sized or with a base (`8'd5`, `0x1f`): Verilog arithmetic.
    Int(u128, u32),
    /// A decimal whole number without a size: ordinary arithmetic with
    /// other plain numbers.
    Plain(u128),
    Real(f64),
    Sig(String),
    Slice(Box<Node>, u32, u32),
    Un(char, Box<Node>),
    Bin(&'static str, Box<Node>, Box<Node>),
    Cond(Box<Node>, Box<Node>, Box<Node>),
    Call(&'static str, Vec<Node>),
}

/// A value while evaluating.
#[derive(Clone, Copy, Debug, PartialEq)]
enum V {
    Int(u128, u32),
    Real(f64),
    X(u32),
}

fn mask(w: u32) -> u128 {
    if w >= 128 {
        u128::MAX
    } else {
        (1u128 << w) - 1
    }
}

fn bits_needed(v: u128) -> u32 {
    (128 - v.leading_zeros()).max(1)
}

impl V {
    fn width(self) -> u32 {
        match self {
            V::Int(_, w) | V::X(w) => w,
            V::Real(_) => 64,
        }
    }
    fn f64(self) -> Option<f64> {
        match self {
            V::Int(v, _) => Some(v as f64),
            V::Real(r) => Some(r),
            V::X(_) => None,
        }
    }
    fn truth(self) -> Option<bool> {
        match self {
            V::Int(v, _) => Some(v != 0),
            V::Real(r) => Some(r != 0.0),
            V::X(_) => None,
        }
    }
    fn from_val(v: Option<&Val>) -> V {
        match v {
            Some(Val::Real(r)) => V::Real(*r),
            Some(b @ Val::Bits(s)) => match b.as_u128() {
                Some(n) => V::Int(n, s.len() as u32),
                None => V::X((s.len() as u32).max(1)),
            },
            _ => V::X(1),
        }
    }
    fn to_val(self) -> Val {
        match self {
            V::Int(v, w) => {
                Val::Bits(format!("{v:0w$b}", w = w as usize).into())
            }
            // 1/0, ln(-1): undefined
            V::Real(r) if !r.is_finite() => Val::Bits("x".into()),
            V::Real(r) => Val::Real(r),
            V::X(w) => Val::Bits("x".repeat(w as usize).into()),
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    text: &'a str,
    i: usize,
    names: Vec<String>,
}

const LEVELS: &[&[&str]] = &[
    &["||"],
    &["&&"],
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn err(&self, what: &str) -> String {
        format!("{what} at column {} of `{}`", self.i + 1, self.text)
    }
    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err(&format!("expected `{}`", c as char)))
        }
    }
    /// Take operator `op` if it is next (and not the start of a longer
    /// one: `<` is not `<<` or `<=`, `&` is not `&&`).
    fn eat_op(&mut self, op: &str) -> bool {
        self.ws();
        let rest = &self.s[self.i..];
        if !rest.starts_with(op.as_bytes()) {
            return false;
        }
        let next = rest.get(op.len()).copied();
        let longer = match op {
            "<" => matches!(next, Some(b'<' | b'=')),
            ">" => matches!(next, Some(b'>' | b'=')),
            "&" => next == Some(b'&'),
            "|" => next == Some(b'|'),
            "!" => next == Some(b'='),
            "*" => next == Some(b'*'),
            _ => false,
        };
        if longer {
            return false;
        }
        self.i += op.len();
        true
    }

    fn expr(&mut self) -> Result<Node, String> {
        let c = self.binary(0)?;
        if self.eat_op("?") {
            let a = self.expr()?;
            self.expect(b':')?;
            let b = self.expr()?;
            return Ok(Node::Cond(Box::new(c), Box::new(a), Box::new(b)));
        }
        Ok(c)
    }

    fn binary(&mut self, level: usize) -> Result<Node, String> {
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        'outer: loop {
            for op in LEVELS[level] {
                if self.eat_op(op) {
                    let right = self.binary(level + 1)?;
                    left = Node::Bin(op, Box::new(left), Box::new(right));
                    continue 'outer;
                }
            }
            return Ok(left);
        }
    }

    fn unary(&mut self) -> Result<Node, String> {
        for op in ['-', '~', '!'] {
            if self.eat_op(&op.to_string()) {
                return Ok(Node::Un(op, Box::new(self.unary()?)));
            }
        }
        if self.eat_op("+") {
            return self.unary();
        }
        let mut n = self.primary()?;
        while self.peek() == Some(b'[') {
            self.i += 1;
            let hi = self.index()?;
            let lo = if self.peek() == Some(b':') {
                self.i += 1;
                self.index()?
            } else {
                hi
            };
            self.expect(b']')?;
            if hi < lo || hi - lo >= 128 {
                return Err(
                    self.err("write slices as [high:low], at most 128 bits")
                );
            }
            n = Node::Slice(Box::new(n), hi, lo);
        }
        if self.eat_op("**") {
            let power = self.unary()?;
            n = Node::Bin("**", Box::new(n), Box::new(power));
        }
        Ok(n)
    }

    fn index(&mut self) -> Result<u32, String> {
        self.ws();
        let start = self.i;
        while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
            self.i += 1;
        }
        self.text[start..self.i]
            .parse()
            .map_err(|_| self.err("expected a bit number"))
    }

    fn primary(&mut self) -> Result<Node, String> {
        let Some(c) = self.peek() else {
            return Err(self.err("expression ends early"));
        };
        if c == b'(' {
            self.i += 1;
            let n = self.expr()?;
            self.expect(b')')?;
            return Ok(n);
        }
        if c == b'"' {
            self.i += 1;
            let start = self.i;
            while self.i < self.s.len() && self.s[self.i] != b'"' {
                self.i += 1;
            }
            let name = self.text[start..self.i].to_string();
            self.expect(b'"')?;
            return Ok(self.sig(name));
        }
        if c.is_ascii_digit() || c == b'\'' || c == b'.' {
            return self.number();
        }
        if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            let start = self.i;
            while self.i < self.s.len()
                && (self.s[self.i].is_ascii_alphanumeric()
                    || matches!(self.s[self.i], b'_' | b'$' | b'.'))
            {
                self.i += 1;
            }
            let id = self.text[start..self.i].to_string();
            if self.s.get(self.i) == Some(&b'(') {
                if let Some(f) = function(&id) {
                    self.i += 1;
                    let mut args = vec![self.expr()?];
                    while self.peek() == Some(b',') {
                        self.i += 1;
                        args.push(self.expr()?);
                    }
                    self.expect(b')')?;
                    if args.len() < f.min || args.len() > f.max {
                        let n = if f.min == f.max {
                            f.min.to_string()
                        } else {
                            format!("{} to {}", f.min, f.max)
                        };
                        return Err(format!(
                            "{id}() takes {n} argument(s): {id}({})",
                            f.args
                        ));
                    }
                    return Ok(Node::Call(f.name, args));
                }
                if id == "log" {
                    return Err("write ln(x), log10(x) or log2(x)".into());
                }
                // ngspice-style names: v(out), i(v1)
                let open = self.i;
                let close = self.text[open..]
                    .find(')')
                    .ok_or_else(|| self.err("missing `)`"))?;
                self.i = open + close + 1;
                return Ok(self.sig(self.text[start..self.i].to_string()));
            }
            return Ok(self.sig(id));
        }
        Err(self.err(&format!("unexpected `{}`", c as char)))
    }

    fn sig(&mut self, name: String) -> Node {
        self.names.push(name.clone());
        Node::Sig(name)
    }

    fn number(&mut self) -> Result<Node, String> {
        let start = self.i;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            let exp_sign = matches!(c, b'+' | b'-')
                && self.i > start
                && matches!(self.s[self.i - 1], b'e' | b'E')
                && !self.text[start..self.i].contains('\'')
                && !self.text[start..self.i].starts_with("0x");
            if c.is_ascii_alphanumeric()
                || matches!(c, b'_' | b'.' | b'\'')
                || matches!(c, 0xc2 | 0xb5) // µ
                || exp_sign
            {
                self.i += 1;
            } else {
                break;
            }
        }
        while !self.text.is_char_boundary(self.i) {
            self.i += 1;
        }
        let t = self.text[start..self.i].replace('_', "");
        let lower = t.to_ascii_lowercase();
        if !lower.contains('\'')
            && !lower.starts_with("0x")
            && !lower.starts_with("0b")
            && (lower.contains('.') || lower.contains('e'))
            && let Ok(v) = lower.parse::<f64>()
        {
            return Ok(Node::Real(v));
        }
        let bad = || self.err(&format!("can't read the number `{t}`"));
        if let Some(n) = scaled(&t) {
            return n.map(Node::Real).map_err(|e| self.err(&e));
        }
        if let Some((size, rest)) = lower.split_once('\'') {
            let (radix, digits) = match rest.chars().next() {
                Some('h') => (16, &rest[1..]),
                Some('b') => (2, &rest[1..]),
                Some('o') => (8, &rest[1..]),
                Some('d') => (10, &rest[1..]),
                _ => return Err(bad()),
            };
            let v = u128::from_str_radix(digits, radix).map_err(|_| bad())?;
            let w = if size.is_empty() {
                bits_needed(v)
            } else {
                size.parse::<u32>().map_err(|_| bad())?.clamp(1, 128)
            };
            return Ok(Node::Int(v & mask(w), w));
        }
        let v = if let Some(h) = lower.strip_prefix("0x") {
            u128::from_str_radix(h, 16)
        } else if let Some(b) = lower.strip_prefix("0b") {
            u128::from_str_radix(b, 2)
        } else {
            return lower.parse().map(Node::Plain).map_err(|_| bad());
        }
        .map_err(|_| bad())?;
        Ok(Node::Int(v, bits_needed(v)))
    }
}

/// `10k`, `2meg`, `5ns`, `0.5V`: a decimal number with a scale, a unit or
/// both. `None`: it has neither.
fn scaled(t: &str) -> Option<Result<f64, String>> {
    if t.contains('\'') || t.starts_with("0x") || t.starts_with("0b") {
        return None;
    }
    let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    // an exponent belongs to the number: 1e-3V
    let after = &t[end..];
    let exp = after.strip_prefix(['e', 'E']).map_or(0, |r| {
        let sign = usize::from(r.starts_with(['+', '-']));
        let n = r[sign..].bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 { 0 } else { 1 + sign + n }
    });
    let (num, suffix) = t.split_at(end + exp);
    let v: f64 = num.parse().ok()?;
    let lower = suffix.to_lowercase();
    if lower.is_empty() {
        return None;
    }
    let unit = |u: &str| {
        matches!(u, "" | "s" | "v" | "a" | "w" | "f" | "h" | "hz" | "ohm")
    };
    if let Some(u) = lower.strip_prefix("meg") {
        return unit(u).then_some(Ok(v * 1e6));
    }
    let exp = match lower.chars().next()? {
        't' => 12,
        'g' => 9,
        'k' => 3,
        'm' => -3,
        'u' | 'µ' => -6,
        'n' => -9,
        'p' => -12,
        'f' => -15,
        _ => return unit(&lower).then_some(Ok(v)),
    };
    let first = suffix.chars().next().map_or(1, char::len_utf8);
    if !unit(&lower[lower.chars().next()?.len_utf8()..]) {
        return None;
    }
    if suffix.starts_with('M') {
        let u = &suffix[first..];
        return Some(Err(format!(
            "`{t}`: write {num}meg{u} (million) or {num}m{u} (thousandth)"
        )));
    }
    // through text, so that 5n is exactly 5e-9
    Some(format!("{v:e}").split_once('e').map_or(Ok(v), |(m, e)| {
        let e: i32 = e.parse().unwrap_or(0) + exp;
        format!("{m}e{e}").parse().map_err(|_| t.to_string())
    }))
}

const XOR: &str = "`^` is XOR of bits; for a power write x**2 or pow(x, 2)";

/// Ordinary arithmetic for operators between plain numbers.
fn fold(n: Node) -> Result<Node, String> {
    use Node::{Plain, Real};
    let b = |n: Box<Node>| fold(*n).map(Box::new);
    let num = |n: &Node| match n {
        Plain(v) => Some(*v as f64),
        Real(r) => Some(*r),
        _ => None,
    };
    Ok(match n {
        Node::Call(f, args) => {
            let args: Result<Vec<Node>, _> =
                args.into_iter().map(fold).collect();
            let args: Vec<Node> = args?;
            let math = function(f).is_some_and(|f| f.kind == Kind::Math);
            if !math || args.iter().any(|a| num(a).is_none()) {
                return Ok(Node::Call(f, args));
            }
            // a whole result stays a plain number
            match eval(&Node::Call(f, args.clone()), &|_| None) {
                V::Int(v, _) => Plain(v),
                _ => Node::Call(f, args),
            }
        }
        Node::Slice(a, hi, lo) => Node::Slice(b(a)?, hi, lo),
        Node::Cond(c, x, y) => Node::Cond(b(c)?, b(x)?, b(y)?),
        Node::Un('-', a) => {
            let a = fold(*a)?;
            match num(&a) {
                Some(v) if v != 0.0 => Real(-v),
                Some(_) => a,
                None => Node::Un('-', Box::new(a)),
            }
        }
        Node::Un(op, a) => Node::Un(op, b(a)?),
        Node::Bin(op, x, y) => {
            let (x, y) = (fold(*x)?, fold(*y)?);
            let real = matches!(x, Real(_)) || matches!(y, Real(_));
            let (Some(a), Some(c)) = (num(&x), num(&y)) else {
                if op == "^" && real {
                    return Err(XOR.into());
                }
                return Ok(Node::Bin(op, Box::new(x), Box::new(y)));
            };
            let whole = if let (Plain(i), Plain(j)) = (&x, &y) {
                match op {
                    "+" => i.checked_add(*j),
                    "-" => i.checked_sub(*j),
                    "*" => i.checked_mul(*j),
                    "/" if *j != 0 && i % j == 0 => Some(i / j),
                    "%" => i.checked_rem(*j),
                    "**" => {
                        u32::try_from(*j).ok().and_then(|j| i.checked_pow(j))
                    }
                    "<<" if *j < 128 => i.checked_mul(1 << j),
                    ">>" => Some(if *j < 128 { i >> j } else { 0 }),
                    "&" => Some(i & j),
                    "|" => Some(i | j),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(v) = whole {
                return Ok(Plain(v));
            }
            match op {
                "^" => return Err(XOR.into()),
                "+" => Real(a + c),
                "-" => Real(a - c),
                "*" => Real(a * c),
                "/" => Real(a / c),
                "%" => Real(a % c),
                "**" => Real(a.powf(c)),
                "<<" => Real(a * c.exp2()),
                ">>" => Real((a / c.exp2()).floor()),
                "==" => Plain((a == c).into()),
                "!=" => Plain((a != c).into()),
                "<" => Plain((a < c).into()),
                "<=" => Plain((a <= c).into()),
                ">" => Plain((a > c).into()),
                ">=" => Plain((a >= c).into()),
                _ => Node::Bin(op, Box::new(x), Box::new(y)),
            }
        }
        n => n,
    })
}

fn rename(n: &mut Node, map: &HashMap<String, Node>) {
    match n {
        Node::Sig(s) => {
            if let Some(new) = map.get(s) {
                *n = new.clone();
            }
        }
        Node::Slice(a, ..) | Node::Un(_, a) => rename(a, map),
        Node::Bin(_, a, b) => {
            rename(a, map);
            rename(b, map);
        }
        Node::Cond(a, b, c) => {
            rename(a, map);
            rename(b, map);
            rename(c, map);
        }
        Node::Call(_, args) => args.iter_mut().for_each(|a| rename(a, map)),
        Node::Int(..) | Node::Plain(_) | Node::Real(_) => {}
    }
}

fn slice_bits(b: &Bits, hi: u32, lo: u32) -> Val {
    let out: String = (lo..=hi)
        .rev()
        .map(|i| b.bit(i as usize).unwrap_or('0'))
        .collect();
    Val::Bits(out.into())
}

fn eval(n: &Node, get: &dyn Fn(&str) -> Option<Val>) -> V {
    match n {
        Node::Int(v, w) => V::Int(*v, *w),
        Node::Plain(v) => V::Int(*v, bits_needed(*v)),
        Node::Real(r) => V::Real(*r),
        Node::Sig(s) => V::from_val(get(s).as_ref()),
        Node::Slice(inner, hi, lo) => {
            // slicing a signal keeps known bits known even if others are x
            if let Node::Sig(s) = inner.as_ref()
                && let Some(Val::Bits(b)) = get(s)
            {
                return V::from_val(Some(&slice_bits(&b, *hi, *lo)));
            }
            let w = hi - lo + 1;
            match eval(inner, get) {
                V::Int(v, _) => {
                    let v = if *lo >= 128 { 0 } else { v >> lo };
                    V::Int(v & mask(w), w)
                }
                _ => V::X(w),
            }
        }
        Node::Un(op, a) => match (op, eval(a, get)) {
            ('!', v) => {
                v.truth().map_or(V::X(1), |t| V::Int(u128::from(!t), 1))
            }
            (_, V::X(w)) => V::X(w),
            ('-', V::Int(v, w)) => V::Int(v.wrapping_neg() & mask(w), w),
            ('-', V::Real(r)) => V::Real(-r),
            ('~', V::Int(v, w)) => V::Int(!v & mask(w), w),
            _ => V::X(1),
        },
        Node::Cond(c, a, b) => match eval(c, get).truth() {
            Some(true) => eval(a, get),
            Some(false) => eval(b, get),
            None => V::X(eval(a, get).width().max(eval(b, get).width())),
        },
        Node::Call(f, args) => {
            let a = eval(&args[0], get);
            call(f, a, args.get(1).map(|b| eval(b, get)))
        }
        Node::Bin(op, a, b) => bin(op, eval(a, get), eval(b, get)),
    }
}

/// `n!`, or the `r` factors of it from the top.
fn falling(n: u128, r: u128) -> Option<u128> {
    (0..r).try_fold(1u128, |p, i| p.checked_mul(n - i))
}

fn choose(n: u128, r: u128) -> Option<u128> {
    (0..r.min(n - r))
        .try_fold(1u128, |p, i| Some(p.checked_mul(n - i)? / (i + 1)))
}

fn gcd(a: u128, b: u128) -> u128 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn call(f: &str, a: V, b: Option<V>) -> V {
    match (f, a) {
        ("abs", V::Int(..)) => return a,
        ("signed", V::Int(v, w)) => {
            let neg = w < 128 && w > 0 && v >> (w - 1) & 1 == 1;
            let v = v as f64;
            return V::Real(if neg { v - (1u128 << w) as f64 } else { v });
        }
        _ => {}
    }
    let Some(x) = a.f64() else {
        return V::X(if f == "abs" { a.width() } else { 1 });
    };
    if let Some(b) = b {
        let Some(y) = b.f64() else { return V::X(1) };
        if matches!(f, "min" | "max") {
            let pick = if (x <= y) == (f == "min") { a } else { b };
            return match (a, b) {
                (V::Int(..), V::Int(..)) => pick,
                _ => pick.f64().map_or(V::X(1), V::Real),
            };
        }
        let whole = |v: V| match v {
            V::Int(i, _) => Some(i),
            V::Real(r) if r >= 0.0 && r.fract() == 0.0 && r < 1e38 => {
                Some(r as u128)
            }
            _ => None,
        };
        if matches!(f, "ncr" | "npr" | "gcd" | "lcm") {
            let (Some(n), Some(r)) = (whole(a), whole(b)) else {
                return V::X(1);
            };
            let v = match f {
                "gcd" => Some(gcd(n, r)),
                "lcm" if n == 0 || r == 0 => Some(0),
                "lcm" => (n / gcd(n, r)).checked_mul(r),
                _ if r > n => Some(0),
                "npr" => falling(n, r),
                _ => choose(n, r),
            };
            return v.map_or(V::X(1), |v| V::Int(v, bits_needed(v)));
        }
        return V::Real(match f {
            "pow" => x.powf(y),
            _ => x.atan2(y), // atan2
        });
    }
    if f == "fact" {
        if x < 0.0 || x.fract() != 0.0 || x > 170.0 {
            return V::X(1);
        }
        return match falling(x as u128, x as u128) {
            Some(v) => V::Int(v, bits_needed(v)),
            None => V::Real((1..=x as u32).map(f64::from).product()),
        };
    }
    V::Real(match f {
        "abs" => x.abs(),
        "sqrt" => x.sqrt(),
        "exp" => x.exp(),
        "ln" => x.ln(),
        "log10" => x.log10(),
        "log2" => x.log2(),
        "db" => 20.0 * x.abs().log10(),
        "db10" => 10.0 * x.abs().log10(),
        "sin" => x.sin(),
        "cos" => x.cos(),
        "tan" => x.tan(),
        "asin" => x.asin(),
        "acos" => x.acos(),
        "atan" => x.atan(),
        "sinh" => x.sinh(),
        "cosh" => x.cosh(),
        "tanh" => x.tanh(),
        "deg" => x.to_degrees(),
        "rad" => x.to_radians(),
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "round" => x.round(),
        "sign" if x == 0.0 => 0.0,
        "sign" => x.signum(),
        _ => x, // real, signed
    })
}

fn bin(op: &str, a: V, b: V) -> V {
    let cmp = |o: std::cmp::Ordering| {
        use std::cmp::Ordering::*;
        let t = match op {
            "==" => o == Equal,
            "!=" => o != Equal,
            "<" => o == Less,
            "<=" => o != Greater,
            ">" => o == Greater,
            _ => o != Less,
        };
        V::Int(u128::from(t), 1)
    };
    match op {
        "&&" | "||" => {
            return match (a.truth(), b.truth()) {
                (Some(x), Some(y)) => V::Int(
                    u128::from(if op == "&&" { x && y } else { x || y }),
                    1,
                ),
                (Some(false), None) | (None, Some(false)) if op == "&&" => {
                    V::Int(0, 1)
                }
                (Some(true), None) | (None, Some(true)) if op == "||" => {
                    V::Int(1, 1)
                }
                _ => V::X(1),
            };
        }
        _ => {}
    }
    let is_cmp = matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=");
    match (a, b) {
        (V::X(_), _) | (_, V::X(_)) => {
            V::X(if is_cmp { 1 } else { a.width().max(b.width()) })
        }
        (V::Int(x, wa), V::Int(y, wb)) => {
            if is_cmp {
                return cmp(x.cmp(&y));
            }
            if op == "**" {
                return V::Real((x as f64).powf(y as f64));
            }
            let w = wa.max(wb).min(128);
            let m = mask(w);
            match op {
                "+" => V::Int(x.wrapping_add(y) & m, w),
                "-" => V::Int(x.wrapping_sub(y) & m, w),
                "*" => V::Int(x.wrapping_mul(y) & m, w),
                "/" if y == 0 => V::X(w),
                "/" => V::Int(x / y, w),
                "%" if y == 0 => V::X(w),
                "%" => V::Int(x % y, w),
                "&" => V::Int(x & y, w),
                "|" => V::Int(x | y, w),
                "^" => V::Int(x ^ y, w),
                "<<" => {
                    V::Int(if y >= 128 { 0 } else { (x << y) & mask(wa) }, wa)
                }
                ">>" => V::Int(if y >= 128 { 0 } else { x >> y }, wa),
                _ => V::X(w),
            }
        }
        _ => {
            let (Some(x), Some(y)) = (a.f64(), b.f64()) else {
                return V::X(1);
            };
            if is_cmp {
                return x.partial_cmp(&y).map_or(V::X(1), cmp);
            }
            match op {
                "+" => V::Real(x + y),
                "-" => V::Real(x - y),
                "*" => V::Real(x * y),
                "/" => V::Real(x / y),
                "%" => V::Real(x % y),
                "**" => V::Real(x.powf(y)),
                _ => V::X(1),
            }
        }
    }
}

/// A named expression over signals of one file.
#[derive(Clone, Debug)]
pub struct Derived {
    pub name: String,
    pub text: String,
    root: Node,
    inputs: Vec<String>,
    /// Units of inputs whose name doesn't tell (derived signals).
    pub units: HashMap<String, String>,
}

impl Derived {
    /// Parse `text`; signal names are looked up in `names` (any end of the
    /// full name, as for `wave query`).
    pub fn parse(
        name: &str,
        text: &str,
        names: &[String],
    ) -> Result<Self, String> {
        Self::parse_with(name, text, names, &HashMap::new())
    }

    /// Like [`Derived::parse`], with variables of the calculator.
    pub fn parse_with(
        name: &str,
        text: &str,
        names: &[String],
        vars: &HashMap<String, Num>,
    ) -> Result<Self, String> {
        let expanded = func::expand(text)?;
        let mut p = Parser {
            s: expanded.as_bytes(),
            text: &expanded,
            i: 0,
            names: Vec::new(),
        };
        let mut root = p.expr()?;
        if p.peek().is_some() {
            return Err(p.err("unexpected text"));
        }
        let mut map = HashMap::new();
        let mut inputs = Vec::new();
        for n in &p.names {
            if let Some(v) = vars.get(n) {
                map.insert(n.clone(), v.node());
                continue;
            }
            let full = match resolve_name(names.iter().map(String::as_str), n) {
                Ok(full) => full,
                Err(_) if n == "pi" => {
                    let pi = Node::Real(std::f64::consts::PI);
                    map.insert(n.clone(), pi);
                    continue;
                }
                Err(e) => return Err(format!("{e} (in `{text}`)")),
            };
            if !inputs.contains(&full) {
                inputs.push(full.clone());
            }
            map.insert(n.clone(), Node::Sig(full));
        }
        rename(&mut root, &map);
        let root = fold(root)?;
        Ok(Derived {
            name: name.to_string(),
            text: text.to_string(),
            root,
            inputs,
            units: HashMap::new(),
        })
    }

    /// The full names of the signals it reads.
    pub fn inputs(&self) -> &[String] {
        &self.inputs
    }

    /// Whether it has a function that reads a time range.
    pub fn measures(&self) -> bool {
        fn any(n: &Node) -> bool {
            match n {
                Node::Call(f, a) => {
                    function(f).is_some_and(|f| f.kind == Kind::Measure)
                        || a.iter().any(any)
                }
                Node::Slice(a, ..) | Node::Un(_, a) => any(a),
                Node::Bin(_, a, b) => any(a) || any(b),
                Node::Cond(a, b, c) => any(a) || any(b) || any(c),
                _ => false,
            }
        }
        any(&self.root)
    }

    /// Its value at every change of an input. `get` returns loaded inputs;
    /// measurements read `range`. A number is a constant signal.
    pub fn compute<'a>(
        &'a self,
        get: &dyn Fn(&str) -> Option<&'a Sig>,
        range: (Zs, Zs),
    ) -> Result<Sig, String> {
        let (root, scope, _) = self.lower(get, range)?;
        Ok(scope.wave(&root, &self.name))
    }

    /// Its result: a number when no signal is left after the measurements.
    pub fn answer<'a>(
        &'a self,
        get: &dyn Fn(&str) -> Option<&'a Sig>,
        range: (Zs, Zs),
    ) -> Result<Answer, String> {
        let (root, scope, unit) = self.lower(get, range)?;
        if has_signal(&root) {
            return Ok(Answer::Wave(scope.wave(&root, &self.name), unit));
        }
        let value = match eval(&root, &|_| None) {
            V::Int(v, _) => Num::Int(v),
            V::Real(r) if r.is_finite() => Num::Real(r),
            _ => {
                return Err(
                    "the result is not defined (like 1/0 or ln(-1)), or too large"
                        .into(),
                );
            }
        };
        Ok(Answer::Number(value, unit))
    }

    fn lower<'a>(
        &'a self,
        get: &dyn Fn(&str) -> Option<&'a Sig>,
        range: (Zs, Zs),
    ) -> Result<(Node, Scope<'a>, String), String> {
        let mut scope = Scope {
            sigs: self.inputs.iter().filter_map(|n| get(n)).collect(),
            made: Vec::new(),
            units: &self.units,
            range,
        };
        let (root, unit) = scope.lower(&self.root)?;
        Ok((root, scope, unit))
    }
}

/// A number of the calculator: whole ones are exact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Int(u128),
    Real(f64),
}

impl Num {
    fn node(self) -> Node {
        match self {
            Num::Int(v) => Node::Plain(v),
            Num::Real(r) => Node::Real(r),
        }
    }

    pub fn f64(self) -> f64 {
        match self {
            Num::Int(v) => v as f64,
            Num::Real(r) => r,
        }
    }

    /// For reading: `1.234 mV`, `50 %`, `0.3333333333`.
    pub fn show(self, unit: &str) -> String {
        match (self, unit) {
            (Num::Int(v), "") => v.to_string(),
            (_, "") => digits(self.f64()),
            (_, "%" | "dB" | "°" | "bits") => {
                format!("{} {unit}", digits6(self.f64()))
            }
            _ => crate::xy::si6(self.f64(), unit),
        }
    }
}

impl std::fmt::Display for Num {
    /// Exact, as it can be typed again.
    fn fmt(&self, o: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Num::Int(v) => write!(o, "{v}"),
            Num::Real(r) if *r != 0.0 && !(1e-4..1e15).contains(&r.abs()) => {
                write!(o, "{r:e}")
            }
            Num::Real(r) => write!(o, "{r}"),
        }
    }
}

fn rounded(v: f64, places: usize) -> String {
    let short: f64 = format!("{v:.places$e}").parse().unwrap_or(v);
    Num::Real(short).to_string()
}

fn digits(v: f64) -> String {
    rounded(v, 11)
}

fn digits6(v: f64) -> String {
    rounded(v, 5)
}

/// The result of an expression, with its unit.
#[derive(Clone, Debug)]
pub enum Answer {
    Number(Num, String),
    Wave(Sig, String),
}

fn has_signal(n: &Node) -> bool {
    match n {
        Node::Sig(_) => true,
        Node::Slice(a, ..) | Node::Un(_, a) => has_signal(a),
        Node::Bin(_, a, b) => has_signal(a) || has_signal(b),
        Node::Cond(a, b, c) => has_signal(a) || has_signal(b) || has_signal(c),
        Node::Call(_, a) => a.iter().any(has_signal),
        Node::Int(..) | Node::Plain(_) | Node::Real(_) => false,
    }
}

/// The signals an expression reads, and those its functions made.
/// Reads a signal at later and later times without searching each of them.
struct Walk<'a> {
    sig: &'a Sig,
    /// How many changes the last time had passed, and the time of the next.
    passed: Cell<usize>,
    next: Cell<Option<Zs>>,
    /// False if the times of a file go back.
    sorted: bool,
}

impl<'a> Walk<'a> {
    fn new(sig: &'a Sig) -> Self {
        Walk {
            sig,
            passed: Cell::new(0),
            next: Cell::new(sig.changes.time(0)),
            sorted: sig.changes.times().is_sorted(),
        }
    }

    /// The value at `t`, as [`value_at`] or [`Sig::at`] gives it. `t` must
    /// not be before the last one.
    fn at(&self, t: Zs) -> Option<Val> {
        if !self.sorted {
            return if self.sig.linear {
                value_at(self.sig, t).map(Val::Real)
            } else {
                self.sig.at(t)
            };
        }
        let changes = &self.sig.changes;
        while self.next.get().is_some_and(|next| next <= t) {
            self.passed.set(self.passed.get() + 1);
            self.next.set(changes.time(self.passed.get()));
        }
        let k = self.passed.get();
        let v = changes.value(k.checked_sub(1)?)?;
        if !self.sig.linear {
            return Some(v);
        }
        let v0 = v.as_f64()?;
        if let Some(t1) = self.next.get()
            && let Some(v1) = changes.value(k).and_then(|v| v.as_f64())
            && v0 != v1
        {
            let t0 = changes.time(k - 1)?;
            let part = if t == t0 {
                0.0
            } else {
                (t - t0) as f64 / (t1 - t0) as f64
            };
            return Some(Val::Real(v0 + (v1 - v0) * part));
        }
        Some(Val::Real(v0))
    }
}

struct Scope<'a> {
    sigs: Vec<&'a Sig>,
    made: Vec<(Sig, String)>,
    units: &'a HashMap<String, String>,
    range: (Zs, Zs),
}

impl Scope<'_> {
    fn sig(&self, name: &str) -> Option<&Sig> {
        self.made
            .iter()
            .map(|(s, _)| s)
            .find(|s| s.name == name)
            .or_else(|| self.sigs.iter().find(|s| s.name == name).copied())
    }

    /// `n` (without measurements) at every change of its signals.
    fn wave(&self, n: &Node, name: &str) -> Sig {
        fn names<'n>(n: &'n Node, out: &mut Vec<&'n str>) {
            match n {
                Node::Sig(s) => out.push(s),
                Node::Slice(a, ..) | Node::Un(_, a) => names(a, out),
                Node::Bin(_, a, b) => {
                    names(a, out);
                    names(b, out);
                }
                Node::Cond(a, b, c) => {
                    names(a, out);
                    names(b, out);
                    names(c, out);
                }
                Node::Call(_, a) => a.iter().for_each(|a| names(a, out)),
                Node::Int(..) | Node::Plain(_) | Node::Real(_) => {}
            }
        }
        let mut used = Vec::new();
        names(n, &mut used);
        used.sort_unstable();
        used.dedup();
        let inputs: Vec<(&str, Walk)> = used
            .into_iter()
            .filter_map(|n| Some((n, Walk::new(self.sig(n)?))))
            .collect();
        let analog = inputs.iter().any(|(_, w)| w.sig.linear);
        let mut times: Vec<Zs> = Vec::new();
        for (i, (_, w)) in inputs.iter().enumerate() {
            // the signals of a raw file share their times
            let same = |(_, o): &(&str, Walk)| {
                o.sig.changes.id()[0] == w.sig.changes.id()[0]
            };
            if !inputs[..i].iter().any(same) {
                times.extend(w.sig.changes.times());
            }
        }
        if !analog {
            times.push(0);
        }
        times.sort_unstable();
        times.dedup();
        let mut changes: Vec<(Zs, Val)> = Vec::new();
        for t in times {
            let v = eval(n, &|n| {
                inputs.iter().find(|(name, _)| *name == n)?.1.at(t)
            })
            .to_val();
            // equal samples of an analog signal are its flat parts
            if analog || changes.last().is_none_or(|(_, last)| *last != v) {
                changes.push((t, v));
            }
        }
        let linear =
            analog && changes.iter().any(|(_, v)| matches!(v, Val::Real(_)));
        if !linear {
            changes.dedup_by(|b, a| a.1 == b.1);
        }
        Sig {
            name: name.to_string(),
            changes: changes.into(),
            linear,
        }
    }

    /// Replace the measurements in `n` by their results, and the functions
    /// that make signals by those; also the unit of the result.
    fn lower(&mut self, n: &Node) -> Result<(Node, String), String> {
        let none = String::new;
        Ok(match n {
            Node::Int(..) | Node::Plain(_) | Node::Real(_) => {
                (n.clone(), none())
            }
            Node::Sig(s) => {
                let unit = self.units.get(s).map(String::as_str);
                (n.clone(), unit.unwrap_or(unit_of(s)).to_string())
            }
            Node::Slice(a, hi, lo) => {
                let a = self.lower(a)?.0;
                (Node::Slice(Box::new(a), *hi, *lo), none())
            }
            Node::Un(op, a) => {
                let (a, u) = self.lower(a)?;
                let u = if *op == '-' { u } else { none() };
                (Node::Un(*op, Box::new(a)), u)
            }
            Node::Cond(c, a, b) => {
                let c = self.lower(c)?.0;
                let ((a, ua), (b, ub)) = (self.lower(a)?, self.lower(b)?);
                (
                    Node::Cond(Box::new(c), Box::new(a), Box::new(b)),
                    unit_bin("+", &ua, &ub),
                )
            }
            Node::Bin(op, a, b) => {
                let ((a, ua), (b, ub)) = (self.lower(a)?, self.lower(b)?);
                if *op == "^" && (self.is_real(&a) || self.is_real(&b)) {
                    return Err(XOR.into());
                }
                let u = match (*op, &b) {
                    ("**", Node::Plain(2)) => unit_bin("*", &ua, &ua),
                    _ => unit_bin(op, &ua, &ub),
                };
                (Node::Bin(op, Box::new(a), Box::new(b)), u)
            }
            Node::Call(f, args) => match function(f).map(|f| f.kind) {
                Some(Kind::Math) => {
                    let mut unit = none();
                    let mut new = Vec::new();
                    for a in args {
                        let (a, u) = self.lower(a)?;
                        if unit.is_empty() {
                            unit = u;
                        }
                        new.push(a);
                    }
                    let unit = match *f {
                        "abs" | "min" | "max" | "floor" | "ceil" | "round" => {
                            unit
                        }
                        "sqrt" if unit == "V²" => "V".into(),
                        "sqrt" if unit == "A²" => "A".into(),
                        "db" | "db10" => "dB".into(),
                        "deg" => "°".into(),
                        _ => none(),
                    };
                    (Node::Call(f, new), unit)
                }
                Some(Kind::Measure) => {
                    let (v, unit) = self.measure(f, args)?;
                    (Node::Real(v), unit)
                }
                _ => self.signal(f, args)?,
            },
        })
    }

    fn is_real(&self, n: &Node) -> bool {
        match n {
            Node::Real(_) => true,
            Node::Sig(s) => self.sig(s).is_some_and(|s| {
                s.changes.iter().any(|(_, v)| matches!(v, Val::Real(_)))
            }),
            _ => false,
        }
    }

    /// The signal argument of function `f`.
    fn argument(&mut self, f: &str, n: &Node) -> Result<(Sig, String), String> {
        let (n, unit) = self.lower(n)?;
        if !has_signal(&n) {
            return Err(format!("{f}() needs a signal, not a number"));
        }
        if let Node::Sig(s) = &n
            && let Some(sig) = self.sig(s)
        {
            let sig = sig.clone();
            let made = self.made.iter().find(|(m, _)| m.name == *s);
            let unit = made.map_or(unit, |(_, u)| u.clone());
            return Ok((sig, unit));
        }
        Ok((self.wave(&n, "the signal"), unit))
    }

    /// A number argument of function `f`.
    fn number(&mut self, f: &str, n: &Node) -> Result<f64, String> {
        let n = self.lower(n)?.0;
        if has_signal(&n) {
            return Err(format!(
                "{f}(): the arguments after the signal must be numbers"
            ));
        }
        eval(&n, &|_| None)
            .f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{f}(): an argument is not defined"))
    }

    fn time(&mut self, f: &str, n: &Node) -> Result<Zs, String> {
        let t = self.number(f, n)?;
        measure::zs(t).ok_or_else(|| format!("{f}(): times start at 0"))
    }

    fn measure(
        &mut self,
        f: &str,
        args: &[Node],
    ) -> Result<(f64, String), String> {
        let (sig, unit) = self.argument(f, &args[0])?;
        let (from, to) = self.range;
        if f == "value" {
            let t = self.time(f, &args[1])?;
            let v = value_at(&sig, t)
                .filter(|v| v.is_finite())
                .ok_or("the signal has no known value at this time")?;
            return Ok((v, unit));
        }
        if matches!(
            f,
            "jitter" | "jitterpp" | "pjitter" | "ccjitter" | "eyeh" | "eyew"
        ) {
            let rate = args.get(1).map(|a| self.number(f, a)).transpose()?;
            let o = eye::Options {
                bit: rate.map(eye::bit_time).transpose()?,
                level: None,
            };
            let e = eye::of_signal(&sig, None, (from, to), &o)?;
            let clock = || {
                e.clock.as_ref().ok_or(
                    "the signal is not a clock: it needs an edge every half \
                     period",
                )
            };
            return Ok(match f {
                "jitter" => (e.rms, "s".into()),
                "jitterpp" => (e.pp, "s".into()),
                "pjitter" => (clock()?.rms, "s".into()),
                "ccjitter" => (clock()?.cycle_rms, "s".into()),
                "eyeh" => (e.opening()?.height, unit),
                _ => (e.width(), "s".into()),
            });
        }
        if matches!(f, "thd" | "snr" | "sndr" | "sfdr" | "enob") {
            let freq = args.get(1).map(|a| self.number(f, a)).transpose()?;
            let o = spectrum::Options {
                freq,
                ..Default::default()
            };
            let r = spectrum::of_signal(&sig, (from, to), &o)?.reading?;
            let (v, unit) = match f {
                "thd" => (100.0 * r.thd, "%"),
                "snr" => (r.snr, "dB"),
                "sndr" => (r.sndr, "dB"),
                "sfdr" => (r.sfdr, "dB"),
                _ => (r.enob, "bits"),
            };
            return Ok((v, unit.into()));
        }
        let w = Wave::new(&sig, from, to)?;
        let levels = match (f, args.len()) {
            ("rise" | "fall", 3) => {
                Some((self.number(f, &args[1])?, self.number(f, &args[2])?))
            }
            ("rise" | "fall", 2) => {
                return Err(format!("{f}() needs both levels, or none"));
            }
            _ => None,
        };
        let s = || "s".to_string();
        Ok(match f {
            "avg" => (w.average(), unit),
            "rms" => (w.rms(), unit),
            "stddev" => (w.stddev(), unit),
            "ymin" => (w.min(), unit),
            "ymax" => (w.max(), unit),
            "pp" => (w.max() - w.min(), unit),
            "period" => (w.period()?, s()),
            "freq" => (1.0 / w.period()?, "Hz".into()),
            "duty" => (w.duty()?, "%".into()),
            "rise" => (w.rise(levels)?, s()),
            "fall" => (w.fall(levels)?, s()),
            "slew" => (w.slew()?, unit_bin("/", &unit, "s")),
            "overshoot" => (w.overshoot()?, "%".into()),
            "integ" => (w.integral(), unit_bin("*", &unit, "s")),
            "cross" => {
                let level = self.number(f, &args[1])?;
                let n = match args.get(2) {
                    Some(n) => self.number(f, n)?,
                    None => 1.0,
                };
                (w.cross(level, n.max(0.0) as usize)?, s())
            }
            _ => {
                // delay
                let other = self.argument(f, &args[1])?.0;
                (w.delay(&Wave::new(&other, from, to)?)?, s())
            }
        })
    }

    /// The functions that make a signal.
    fn signal(
        &mut self,
        f: &str,
        args: &[Node],
    ) -> Result<(Node, String), String> {
        let (sig, unit) = self.argument(f, &args[0])?;
        let name = format!("{f}#{}", self.made.len()); // `#`: never typed
        let (sig, unit) = match f {
            "dac" => {
                let (lo, hi) = match args {
                    [_, lo, hi] => (self.number(f, lo)?, self.number(f, hi)?),
                    [_] => (0.0, 1.0),
                    _ => {
                        return Err(
                            "dac() needs both ends: dac(q, 0, 1.8)".into()
                        );
                    }
                };
                (convert::dac(&sig, lo, hi, &name)?, "V".into())
            }
            "adc" => {
                let bits = self.number(f, &args[1])?;
                let ends =
                    (self.number(f, &args[2])?, self.number(f, &args[3])?);
                (convert::adc(&sig, bits, ends, &name)?, String::new())
            }
            "logic" => {
                let level =
                    args.get(1).map(|a| self.number(f, a)).transpose()?;
                (convert::logic(&sig, level, &name)?, String::new())
            }
            "bus" => {
                let mut all = vec![sig];
                for a in &args[1..] {
                    all.push(self.argument(f, a)?.0);
                }
                (convert::bus(&all, &name)?, String::new())
            }
            "sample" => {
                let clock = self.argument(f, &args[1])?.0;
                (convert::sample(&sig, &clock, &name)?, unit)
            }
            "deriv" => {
                (measure::derivative(&sig, &name)?, unit_bin("/", &unit, "s"))
            }
            "iinteg" => {
                let end = sig.changes.last().map_or(0, |c| c.0);
                let w = Wave::new(&sig, 0, self.range.1.max(end))?;
                (w.running_integral(&name), unit_bin("*", &unit, "s"))
            }
            _ => {
                let (a, b) = (self.time(f, &args[1])?, self.time(f, &args[2])?);
                if a >= b {
                    return Err(
                        "clip(): the range must end after it starts".into()
                    );
                }
                let at = |t: Zs| {
                    if sig.linear {
                        value_at(&sig, t).map(Val::Real)
                    } else {
                        sig.at(t)
                    }
                };
                let last = sig.changes.last().map_or(0, |c| c.0);
                let mut changes: Vec<(Zs, Val)> = Vec::new();
                changes.extend(at(a).map(|v| (a, v)));
                changes.extend(
                    sig.changes.iter().filter(|(t, _)| *t > a && *t < b),
                );
                if !sig.linear || last >= b {
                    changes.extend(at(b).map(|v| (b, v)));
                    changes.push((b + 1, Val::Bits("x".into())));
                }
                let linear = sig.linear;
                (
                    Sig {
                        name: name.clone(),
                        changes: changes.into(),
                        linear,
                    },
                    unit,
                )
            }
        };
        self.made.push((sig, unit.clone()));
        Ok((Node::Sig(name), unit))
    }
}

/// The unit of `a op b`; empty when there is none to show.
fn unit_bin(op: &str, a: &str, b: &str) -> String {
    match (op, a, b) {
        ("+" | "-" | "%", a, b) if a == b || b.is_empty() => a,
        ("+" | "-", "", b) => b,
        ("*", a, "") => a,
        ("*", "", b) => b,
        ("*", "V", "A") | ("*", "A", "V") => "W",
        ("*", "V", "V") => "V²",
        ("*", "A", "A") => "A²",
        ("*", "A", "Ω") | ("*", "Ω", "A") => "V",
        ("*", "A", "s") | ("*", "s", "A") => "C",
        ("*", "V", "s") | ("*", "s", "V") => "V·s",
        ("*", "W", "s") | ("*", "s", "W") => "J",
        ("/", a, "") => a,
        ("/", "", "s") => "Hz",
        ("/", "", "Hz") => "s",
        ("/", "V", "A") => "Ω",
        ("/", "A", "V") => "S",
        ("/", "V", "Ω") | ("/", "W", "V") => "A",
        ("/", "W", "A") => "V",
        ("/", "V", "s") => "V/s",
        ("/", "A", "s") => "A/s",
        ("/", "C", "s") => "A",
        _ => "",
    }
    .to_string()
}

/// Split `NAME=EXPR` (the first `=` that isn't part of `==`, `!=`, `<=`,
/// `>=`).
pub fn parse_named(spec: &str) -> Result<(String, String), String> {
    let b = spec.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'='
            && b.get(i + 1) != Some(&b'=')
            && (i == 0 || !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>'))
        {
            let (name, expr) = (spec[..i].trim(), spec[i + 1..].trim());
            let ok = !name.is_empty()
                && name.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$')
                });
            if ok && !expr.is_empty() {
                return Ok((name.to_string(), expr.to_string()));
            }
            break;
        }
    }
    Err(format!(
        "`{spec}`: write a derived signal as NAME=EXPR, e.g. diff=a-b or low=q[3:0]"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_gives_the_values_a_search_gives() {
        let real = |v: f64| Val::Real(v);
        let x = || Val::Bits("x".into());
        let changes = [
            vec![(5, real(1.0)), (9, real(4.0)), (9, real(-0.0)), (20, x())],
            vec![(0, real(-0.0)), (7, real(3.5)), (8, real(3.5))],
            vec![(3, real(1.0)), (4, real(f64::INFINITY)), (30, real(2.0))],
            vec![(2, Val::Bits("0101".into())), (11, x()), (12, real(0.1))],
            Vec::new(),
        ];
        for c in changes {
            for linear in [true, false] {
                let sig = Sig {
                    name: "a".into(),
                    changes: c.clone().into(),
                    linear,
                };
                let walk = Walk::new(&sig);
                for t in [0, 0, 1, 2, 5, 6, 7, 8, 9, 9, 10, 15, 20, 25, 30, 40]
                {
                    let want = if linear {
                        value_at(&sig, t).map(Val::Real)
                    } else {
                        sig.at(t)
                    };
                    // (as text: NaN is not equal to itself, -0 is to 0)
                    let (got, want) = (walk.at(t), want);
                    assert_eq!(format!("{got:?}"), format!("{want:?}"), "{t}");
                }
            }
        }
    }

    fn sig(name: &str, ch: &[(Zs, &str)]) -> Sig {
        Sig {
            name: name.into(),
            changes: ch
                .iter()
                .map(|(t, v)| {
                    let v = match v.parse::<f64>() {
                        Ok(r) if v.contains('.') => Val::Real(r),
                        _ => Val::Bits((*v).into()),
                    };
                    (*t, v)
                })
                .collect(),
            linear: false,
        }
    }

    fn run(text: &str, sigs: &[Sig]) -> Result<Sig, String> {
        let names: Vec<String> = sigs.iter().map(|s| s.name.clone()).collect();
        let d = Derived::parse("d", text, &names)?;
        d.compute(&|n| sigs.iter().find(|s| s.name == n), (0, 20))
    }

    fn at(s: &Sig, t: Zs) -> String {
        match s.at(t) {
            Some(Val::Bits(b)) => b.to_string(),
            Some(Val::Real(r)) => r.to_string(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn arithmetic_widths_and_wrapping() {
        let s = [
            sig("tb.a", &[(0, "0011"), (10, "1111")]),
            sig("tb.b", &[(0, "0001"), (5, "0100")]),
        ];
        let d = run("a + b", &s).unwrap();
        assert_eq!(at(&d, 0), "0100");
        assert_eq!(at(&d, 5), "0111");
        assert_eq!(at(&d, 10), "0011", "wraps at 4 bits");
        assert_eq!(d.changes.len(), 3);
        assert_eq!(at(&run("b - a", &s).unwrap(), 0), "1110");
        assert_eq!(at(&run("signed(b - a)", &s).unwrap(), 0), "-2");
        assert_eq!(at(&run("a[3:2]", &s).unwrap(), 10), "11");
        assert_eq!(at(&run("a[0] & ~b[0]", &s).unwrap(), 5), "1");
        assert_eq!(at(&run("a == 15 || b > 3", &s).unwrap(), 5), "1");
        assert_eq!(at(&run("a == 15 && b > 3", &s).unwrap(), 5), "0");
        assert_eq!(at(&run("(a << 1) | 8'h80", &s).unwrap(), 0), "10000110");
        assert_eq!(at(&run("b != 0 ? a / b : 0", &s).unwrap(), 5), "0000");
        assert_eq!(at(&run("a % 0", &s).unwrap(), 0), "xxxx");
        assert_eq!(at(&run("max(a, b)", &s).unwrap(), 5), "0100");
        assert_eq!(at(&run("0x10 - 1", &s).unwrap(), 0), "01111");
    }

    #[test]
    fn reals_unknowns_and_names() {
        let s = [
            sig("v(out)", &[(0, "0.5"), (10, "1.5")]),
            sig("i(v1)", &[(0, "0.25")]),
            sig("tb.q", &[(0, "1x01"), (10, "1101")]),
        ];
        let d = run("v(out) * 2 - i(v1)", &s).unwrap();
        assert_eq!(at(&d, 0), "0.75");
        assert_eq!(at(&d, 10), "2.75");
        assert_eq!(at(&run("abs(1.0 - v(out)) > 0.4", &s).unwrap(), 0), "1");
        assert_eq!(at(&run("\"tb.q\" + 1", &s).unwrap(), 0), "xxxx");
        assert_eq!(
            at(&run("q[1:0]", &s).unwrap(), 0),
            "01",
            "known bits stay known"
        );
        assert_eq!(at(&run("q[3:0] + 1", &s).unwrap(), 10), "1110");
        assert_eq!(at(&run("1.5e-1 * 2", &s).unwrap(), 0), "0.3");
        assert!(
            run("nosuch + 1", &s)
                .unwrap_err()
                .contains("no signal `nosuch`")
        );
        assert!(run("q +", &s).unwrap_err().contains("ends early"));
        assert!(run("q[1:2]", &s).unwrap_err().contains("[high:low]"));
        assert!(run("q q", &s).unwrap_err().contains("unexpected text"));
        assert!(run("min(q)", &s).unwrap_err().contains("2 argument"));
    }

    fn calc(text: &str) -> Result<String, String> {
        match Derived::parse("calc", text, &[])?.answer(&|_| None, (0, 0))? {
            Answer::Number(v, u) => Ok(v.show(&u)),
            Answer::Wave(..) => Err("a wave".into()),
        }
    }

    #[test]
    fn a_calculator_without_signals() {
        for (text, want) in [
            ("1/3", "0.333333333333"),
            ("2*8", "16"),
            ("2-3", "-1"),
            ("7/2 + 1", "4.5"),
            ("6/3", "2"),
            ("-2**2", "-4"),
            ("2**-1", "0.5"),
            ("2**3**2", "512"),
            ("2**100", "1267650600228229401496703205376"),
            ("1 << 10", "1024"),
            ("(2 > 1) * 8 + 8", "16"),
            ("20*log10(2)", "6.02059991328"),
            ("db(0.5)", "-6.0206 dB"),
            ("sin(pi/6)", "0.5"),
            ("deg(atan2(1, 1))", "45 °"),
            ("fact(20) / fact(18)", "380"),
            ("fact(5) + 0", "120"),
            ("ncr(52, 5)", "2598960"),
            ("npr(5, 2)", "20"),
            ("gcd(12, 18) + lcm(4, 6)", "18"),
            ("1/(2*pi*10k*5n)", "3183.09886184"),
            ("2meg / 1e3", "2000"),
            ("5ns * 1e9", "5"),
            ("3.3µs", "3.3e-6"),
            ("1e-3V + 1mV", "0.002"),
            ("0.1 + 0.2", "0.3"),
            ("min(3, 2.5)", "2.5"),
        ] {
            assert_eq!(calc(text).as_deref(), Ok(want), "{text}");
        }
        for (text, want) in [
            ("1/0", "not defined"),
            ("ln(-1)", "not defined"),
            ("fact(2.5)", "not defined"),
            ("2^10", "x**2"),
            ("10M", "10meg"),
            ("10MHz", "10megHz"),
            ("log(10)", "log10"),
            ("5q", "can't read the number"),
            ("sqrt()", "at column"),
            ("avg(3)", "needs a signal"),
            ("x + 1", "no signal `x`"),
        ] {
            let e = calc(text).unwrap_err();
            assert!(e.contains(want), "{text}: {e}");
        }
        let mut vars = HashMap::new();
        vars.insert("ans".to_string(), Num::Int(21));
        let d = Derived::parse_with("d", "ans*2", &[], &vars).unwrap();
        let Answer::Number(v, _) = d.answer(&|_| None, (0, 0)).unwrap() else {
            panic!();
        };
        assert_eq!(v, Num::Int(42));
    }

    #[test]
    fn measurements_mix_with_math() {
        const US: Zs = 1_000_000_000_000_000;
        let line = |name: &str, p: &[(Zs, f64)]| Sig {
            name: name.into(),
            changes: p.iter().map(|(t, v)| (*t * US, Val::Real(*v))).collect(),
            linear: true,
        };
        let s = [
            line("v(a)", &[(0, 0.0), (1, 0.0), (2, 2.0), (4, 2.0)]),
            line("i(r)", &[(0, 0.5), (4, 0.5)]),
        ];
        let names: Vec<String> = s.iter().map(|s| s.name.clone()).collect();
        let answer = |text: &str, range: (Zs, Zs)| {
            Derived::parse("d", text, &names).and_then(|d| {
                d.answer(
                    &|n| s.iter().find(|s| s.name == n),
                    (range.0 * US, range.1 * US),
                )
            })
        };
        let num = |text: &str, range| match answer(text, range) {
            Ok(Answer::Number(v, u)) => v.show(&u),
            other => format!("{other:?}"),
        };
        assert_eq!(num("avg(v(a))", (0, 4)), "1.25 V");
        assert_eq!(num("avg(v(a))", (2, 4)), "2 V");
        assert_eq!(num("avg(v(a) * i(r))", (2, 4)), "1 W");
        assert_eq!(num("avg(v(a)) / avg(i(r))", (2, 4)), "4 Ω");
        assert_eq!(num("rise(v(a), 0.5, 1.5)", (0, 4)), "500 ns");
        assert_eq!(num("cross(v(a), 1V)", (0, 4)), "1.5 µs");
        assert_eq!(num("value(v(a), 1.25us)", (0, 4)), "500 mV");
        assert_eq!(num("integ(i(r))", (0, 4)), "2 µC");
        assert_eq!(num("avg(clip(v(a), 2us, 3us))", (0, 4)), "2 V");
        assert_eq!(num("ymax(iinteg(i(r)))", (0, 4)), "2 µC");
        assert_eq!(num("ymax(v(a) - avg(v(a)))", (0, 4)), "750 mV");
        assert_eq!(num("db(ymax(v(a)))", (0, 4)), "6.0206 dB");
        // a flat part stays flat: 0 until 1 us, not a ramp to 2 us
        let Ok(Answer::Wave(w, u)) = answer("v(a) / 2", (0, 4)) else {
            panic!();
        };
        assert_eq!((value_at(&w, US), u.as_str()), (Some(0.0), "V"));
        assert_eq!(w.changes.len(), 4);
        assert!(answer("v(a)^2", (0, 4)).unwrap_err().contains("**"));
        assert!(answer("cross(v(a), v(a))", (0, 4)).is_err());
        assert!(answer("rise(v(a), 1)", (0, 4)).is_err());
        let d = Derived::parse("d", "2*avg(v(a))", &names).unwrap();
        assert!(d.measures());
    }

    #[test]
    fn named_specs() {
        assert_eq!(parse_named("d=a-b").unwrap(), ("d".into(), "a-b".into()));
        assert_eq!(
            parse_named("eq = a==b").unwrap(),
            ("eq".into(), "a==b".into())
        );
        assert!(parse_named("a==b").is_err());
        assert!(parse_named("a<=b").is_err());
        assert!(parse_named("x y=1").is_err());
    }
}
