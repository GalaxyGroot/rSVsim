//! Derived signals (P8c): an expression over other signals, evaluated at
//! every change of its inputs, gives a new [`Sig`] that can be plotted,
//! searched and compared like any other.
//!
//! Syntax (Verilog-like): numbers `12`, `0x1f`, `8'hff`, `'b101`, `1.5e-3`;
//! signal names (any end of the full name, as elsewhere; `v(out)` and
//! `"odd name"` work too); slices `q[3:0]`, `q[2]`; operators, lowest
//! binding first: `?:`, `||`, `&&`, `|`, `^`, `&`, `== !=`, `< <= > >=`,
//! `<< >>`, `+ -`, `* / %`, unary `- ~ !`; functions `abs(x)`, `signed(x)`
//! (two's complement, as a real), `real(x)`, `min(a, b)`, `max(a, b)`.
//!
//! Integer results take the widest operand's width and wrap like Verilog;
//! comparisons are 1 bit; an unsized number is as wide as its value
//! (`0x10` is 5 bits). A real operand makes the result real. An unknown
//! (`x`/`z`) input bit makes the result unknown.

use std::collections::HashMap;

use crate::{Sig, Val, Zs, resolve_name};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Func {
    Abs,
    Signed,
    Real,
    Min,
    Max,
}

impl Func {
    fn from_name(n: &str) -> Option<(Func, usize)> {
        Some(match n {
            "abs" => (Func::Abs, 1),
            "signed" => (Func::Signed, 1),
            "real" => (Func::Real, 1),
            "min" => (Func::Min, 2),
            "max" => (Func::Max, 2),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Int(u128, u32),
    Real(f64),
    Sig(String),
    Slice(Box<Node>, u32, u32),
    Un(char, Box<Node>),
    Bin(&'static str, Box<Node>, Box<Node>),
    Cond(Box<Node>, Box<Node>, Box<Node>),
    Call(Func, Vec<Node>),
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
            V::Int(v, w) => Val::Bits(format!("{v:0w$b}", w = w as usize)),
            V::Real(r) => Val::Real(r),
            V::X(w) => Val::Bits("x".repeat(w as usize)),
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
                if let Some((f, n)) = Func::from_name(&id) {
                    self.i += 1;
                    let mut args = vec![self.expr()?];
                    while self.peek() == Some(b',') {
                        self.i += 1;
                        args.push(self.expr()?);
                    }
                    self.expect(b')')?;
                    if args.len() != n {
                        return Err(format!("{id}() takes {n} argument(s)"));
                    }
                    return Ok(Node::Call(f, args));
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
                || exp_sign
            {
                self.i += 1;
            } else {
                break;
            }
        }
        let t = self.text[start..self.i].replace('_', "");
        let lower = t.to_ascii_lowercase();
        if !lower.contains('\'')
            && !lower.starts_with("0x")
            && !lower.starts_with("0b")
            && (lower.contains('.') || lower.contains('e'))
        {
            return lower.parse::<f64>().map(Node::Real).map_err(|_| {
                self.err(&format!("can't read the number `{t}`"))
            });
        }
        let bad = || self.err(&format!("can't read the number `{t}`"));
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
            lower.parse()
        }
        .map_err(|_| bad())?;
        Ok(Node::Int(v, bits_needed(v)))
    }
}

fn rename(n: &mut Node, map: &HashMap<String, String>) {
    match n {
        Node::Sig(s) => {
            if let Some(full) = map.get(s) {
                *s = full.clone();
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
        Node::Int(..) | Node::Real(_) => {}
    }
}

fn slice_bits(b: &str, hi: u32, lo: u32) -> Val {
    let len = b.len() as u32;
    let mut out = String::new();
    for i in (lo..=hi).rev() {
        out.push(if i < len {
            b.as_bytes()[(len - 1 - i) as usize] as char
        } else {
            '0'
        });
    }
    Val::Bits(out)
}

fn eval(n: &Node, get: &dyn Fn(&str) -> Option<Val>) -> V {
    match n {
        Node::Int(v, w) => V::Int(*v, *w),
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
            match f {
                Func::Abs => match a {
                    V::Real(r) => V::Real(r.abs()),
                    v => v,
                },
                Func::Real => a.f64().map_or(V::X(1), V::Real),
                Func::Signed => match a {
                    V::Int(v, w)
                        if w < 128 && w > 0 && v >> (w - 1) & 1 == 1 =>
                    {
                        V::Real(v as f64 - (1u128 << w) as f64)
                    }
                    V::Int(v, _) => V::Real(v as f64),
                    v => v,
                },
                Func::Min | Func::Max => {
                    let b = eval(&args[1], get);
                    let pick_a = match (a, b) {
                        (V::Int(x, _), V::Int(y, _)) => {
                            (x <= y) == (*f == Func::Min)
                        }
                        _ => match (a.f64(), b.f64()) {
                            (Some(x), Some(y)) => (x <= y) == (*f == Func::Min),
                            _ => return V::X(1),
                        },
                    };
                    match (pick_a, a, b) {
                        (_, V::Int(..), V::Int(..)) => {
                            if pick_a {
                                a
                            } else {
                                b
                            }
                        }
                        _ => V::Real(
                            if pick_a { a.f64() } else { b.f64() }
                                .unwrap_or(0.0),
                        ),
                    }
                }
            }
        }
        Node::Bin(op, a, b) => bin(op, eval(a, get), eval(b, get)),
    }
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
}

impl Derived {
    /// Parse `text`; signal names are looked up in `names` (any end of the
    /// full name, as for `wave query`).
    pub fn parse(
        name: &str,
        text: &str,
        names: &[String],
    ) -> Result<Self, String> {
        let mut p = Parser {
            s: text.as_bytes(),
            text,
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
            let full = resolve_name(names.iter().map(String::as_str), n)
                .map_err(|e| format!("{e} (in `{text}`)"))?;
            if !inputs.contains(&full) {
                inputs.push(full.clone());
            }
            map.insert(n.clone(), full);
        }
        rename(&mut root, &map);
        Ok(Derived {
            name: name.to_string(),
            text: text.to_string(),
            root,
            inputs,
        })
    }

    /// The full names of the signals it reads.
    pub fn inputs(&self) -> &[String] {
        &self.inputs
    }

    /// Its value at every change of an input. `get` returns loaded inputs.
    pub fn compute<'a>(&self, get: &dyn Fn(&str) -> Option<&'a Sig>) -> Sig {
        let sigs: Vec<&Sig> =
            self.inputs.iter().filter_map(|n| get(n)).collect();
        let mut times: Vec<Zs> = sigs
            .iter()
            .flat_map(|s| s.changes.iter().map(|c| c.0))
            .collect();
        times.push(0);
        times.sort_unstable();
        times.dedup();
        let by_name: HashMap<&str, &Sig> =
            sigs.iter().map(|s| (s.name.as_str(), *s)).collect();
        let mut changes: Vec<(Zs, Val)> = Vec::new();
        for t in times {
            let v = eval(&self.root, &|n| {
                by_name.get(n).and_then(|s| s.at(t)).cloned()
            })
            .to_val();
            if changes.last().is_none_or(|(_, last)| *last != v) {
                changes.push((t, v));
            }
        }
        let linear = sigs.iter().any(|s| s.linear)
            && changes.iter().any(|(_, v)| matches!(v, Val::Real(_)));
        Sig {
            name: self.name.clone(),
            changes,
            linear,
        }
    }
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

    fn sig(name: &str, ch: &[(Zs, &str)]) -> Sig {
        Sig {
            name: name.into(),
            changes: ch
                .iter()
                .map(|(t, v)| {
                    let v = match v.parse::<f64>() {
                        Ok(r) if v.contains('.') => Val::Real(r),
                        _ => Val::Bits(v.to_string()),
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
        Ok(d.compute(&|n| sigs.iter().find(|s| s.name == n)))
    }

    fn at(s: &Sig, t: Zs) -> String {
        match s.at(t) {
            Some(Val::Bits(b)) => b.clone(),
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
