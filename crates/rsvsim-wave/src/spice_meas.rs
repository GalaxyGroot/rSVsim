//! ngspice `.meas` lines on a finished run: the netlist's measurements,
//! worked out from the saved file without simulating again. The math on a
//! signal for the calculator is in `measure`.

use std::collections::HashMap;

use crate::{
    expr::{Answer, Derived, Num},
    xy::parse_si,
};

type Points = Vec<(f64, f64)>;

/// The analysis a measurement belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Tran,
    Ac,
    Dc,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Tran => "tran",
            Kind::Ac => "ac",
            Kind::Dc => "dc",
        }
    }

    fn parse(word: &str) -> Option<Kind> {
        [Kind::Tran, Kind::Ac, Kind::Dc]
            .into_iter()
            .find(|k| k.name() == word)
    }
}

/// One `.meas` line.
#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    pub kind: Kind,
    pub name: String,
    /// In the netlist, from 1.
    pub line: usize,
    words: Vec<Word>,
}

/// `rise=2` or `v(out)`.
#[derive(Clone, Debug, PartialEq)]
struct Word {
    key: String,
    value: Option<String>,
}

/// The measurements and parameters of a netlist.
#[derive(Clone, Debug, Default)]
pub struct Netlist {
    pub statements: Vec<Statement>,
    params: Vec<(String, String)>,
}

/// Split at spaces outside parentheses, quotes and braces; `a = b` is one
/// word.
fn words(text: &str) -> Vec<Word> {
    let mut out: Vec<String> = vec![String::new()];
    let (mut depth, mut quote) = (0i32, false);
    let mut joined = false; // the last thing was `=`
    for c in text.chars() {
        let free = depth <= 0 && !quote;
        if free && (c.is_whitespace() || c == ',') {
            if !joined && out.last().is_some_and(|w| !w.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        match c {
            '\'' => quote = !quote,
            '(' | '{' if !quote => depth += 1,
            ')' | '}' if !quote => depth -= 1,
            _ => {}
        }
        if free && c == '=' {
            // back to the word before the spaces
            if out.last().is_some_and(String::is_empty) && out.len() > 1 {
                out.pop();
            }
        }
        joined = free && c == '=';
        if let Some(w) = out.last_mut() {
            w.push(c);
        }
    }
    out.into_iter()
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut depth = 0;
            let at = w.char_indices().find(|(_, c)| {
                depth += i32::from(matches!(c, '(' | '{'))
                    - i32::from(matches!(c, ')' | '}'));
                *c == '=' && depth == 0
            });
            match at {
                Some((i, _)) => Word {
                    key: w[..i].into(),
                    value: Some(w[i + 1..].into()),
                },
                None => Word {
                    key: w,
                    value: None,
                },
            }
        })
        .collect()
}

impl Netlist {
    /// Read the `.meas` and `.param` lines of `text`. The first line of a
    /// netlist is its title, unless it is a `.meas` or `.param` line itself.
    pub fn parse(text: &str) -> Result<Netlist, String> {
        // comments out, continuation lines joined
        let mut lines: Vec<(usize, String)> = Vec::new();
        for (i, l) in text.lines().enumerate() {
            let l = l.split(';').next().unwrap_or("");
            let l = match l.find(" $") {
                Some(k) => &l[..k],
                None => l,
            };
            let l = l.trim().to_lowercase();
            if l.is_empty() || l.starts_with(['*', '$', '#']) {
                continue;
            }
            if let Some(more) = l.strip_prefix('+') {
                if let Some(last) = lines.last_mut() {
                    last.1.push(' ');
                    last.1.push_str(more);
                }
                continue;
            }
            lines.push((i + 1, l));
        }
        let mut out = Netlist::default();
        let mut control = false;
        for (line, l) in lines {
            let (first, rest) =
                l.split_once(char::is_whitespace).unwrap_or((&l, ""));
            match first {
                ".control" => control = true,
                ".endc" => control = false,
                ".param" | ".params" | ".parameter" => {
                    out.params.extend(
                        words(rest)
                            .into_iter()
                            .filter_map(|w| Some((w.key, w.value?))),
                    );
                }
                ".meas" | ".measure" => {
                    out.statements.push(statement(line, rest)?);
                }
                "meas" | "measure" if control => {
                    out.statements.push(statement(line, rest)?);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Whether some measurement is for `kind`.
    pub fn has(&self, kind: Kind) -> bool {
        self.statements.iter().any(|s| s.kind == kind)
    }

    /// Run the measurements of `kind`, in order. `get` gives a vector's
    /// points.
    pub fn run(
        &self,
        kind: Kind,
        get: &dyn Fn(&str) -> Result<Points, String>,
    ) -> Vec<(&Statement, Result<Found, String>)> {
        let mut vars: HashMap<String, Num> = HashMap::new();
        // parameters may use later ones: a few rounds
        for _ in 0..8 {
            let before = vars.len();
            for (n, v) in &self.params {
                if !vars.contains_key(n)
                    && let Ok(v) = value(v, &vars)
                {
                    vars.insert(n.clone(), Num::Real(v));
                }
            }
            if vars.len() == before {
                break;
            }
        }
        let mut out = Vec::new();
        for s in self.statements.iter().filter(|s| s.kind == kind) {
            let r = Run { get, vars: &vars }.measure(&s.words);
            if let Ok(f) = &r {
                vars.insert(s.name.clone(), Num::Real(f.value));
            }
            out.push((s, r));
        }
        out
    }
}

fn statement(line: usize, rest: &str) -> Result<Statement, String> {
    let mut w = words(rest).into_iter();
    let kind = w.next().map(|k| k.key).unwrap_or_default();
    let kind = Kind::parse(&kind).ok_or_else(|| {
        format!("line {line}: .meas {kind}: only tran, ac and dc are known")
    })?;
    let name = w
        .next()
        .map(|n| n.key)
        .ok_or_else(|| format!("line {line}: .meas without a name"))?;
    Ok(Statement {
        kind,
        name,
        line,
        words: w.collect(),
    })
}

/// A measured value, and where it is on the x axis if that tells more.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub value: f64,
    pub at: Option<f64>,
}

/// A number, `{vdd/2}`, `'vdd/2'` or the name of a parameter.
fn value(text: &str, vars: &HashMap<String, Num>) -> Result<f64, String> {
    let t = text.trim();
    let inner = t
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .or_else(|| t.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        .unwrap_or(t);
    // `10n`, but not `2*x`
    let plain =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-');
    if inner.chars().all(plain)
        && let Ok(v) = parse_si(inner)
    {
        // not `3-1`
        let sign = |(i, c): (usize, char)| {
            matches!(c, '+' | '-') && i > 0 && !inner[..i].ends_with(['e', 'E'])
        };
        if !inner.char_indices().any(sign) {
            return Ok(v);
        }
    }
    let d = Derived::parse_with("", &inner.replace('^', "**"), &[], vars)?;
    match d.answer(&|_| None, (0, 0))? {
        Answer::Number(n, _) => Ok(n.f64()),
        Answer::Wave(..) => Err(format!("`{t}` is not a number")),
    }
}

/// Which crossing: the n-th, or the last.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Nth {
    N(usize),
    Last,
}

/// When a signal reaches a level or another signal.
struct Event {
    signal: String,
    target: Target,
    /// `Some(true)`: rising only.
    rising: Option<bool>,
    nth: Nth,
}

enum Target {
    Level(f64),
    Signal(String),
}

struct Run<'a> {
    get: &'a dyn Fn(&str) -> Result<Points, String>,
    vars: &'a HashMap<String, Num>,
}

/// `p` at `x`, between its points; nothing outside them.
fn at(p: &Points, x: f64) -> Option<f64> {
    let (first, last) = (p.first()?, p.last()?);
    let near = 1e-9 * (last.0 - first.0).abs();
    if x < first.0 - near || x > last.0 + near {
        return None;
    }
    let i = p.partition_point(|q| q.0 <= x);
    let (Some(a), Some(b)) = (p.get(i.wrapping_sub(1)), p.get(i)) else {
        return Some(if i == 0 { first.1 } else { last.1 });
    };
    Some(if b.0 > a.0 {
        a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0)
    } else {
        b.1
    })
}

/// `p` from `lo` to `hi`, with points at both ends.
fn part(p: &Points, lo: f64, hi: f64) -> Points {
    let mut out: Points = Vec::new();
    out.extend(at(p, lo).map(|y| (lo, y)));
    out.extend(p.iter().filter(|q| q.0 > lo && q.0 < hi));
    out.extend(at(p, hi).filter(|_| hi > lo).map(|y| (hi, y)));
    out
}

/// The sum over the straight pieces of `f(y0, y1) * width`.
fn area(p: &Points, f: impl Fn(f64, f64) -> f64) -> f64 {
    p.iter()
        .zip(p.iter().skip(1))
        .map(|(a, b)| f(a.1, b.1) * (b.0 - a.0))
        .sum()
}

impl Run<'_> {
    fn number(&self, text: &str) -> Result<f64, String> {
        value(text, self.vars)
    }

    fn points(&self, name: &str) -> Result<Points, String> {
        if name.starts_with("par(") {
            return Err(format!("{name}: par() is not supported"));
        }
        let mut p = (self.get)(name)?;
        // a sweep may go down
        if p.first().zip(p.last()).is_some_and(|(a, b)| a.0 > b.0) {
            p.reverse();
        }
        p.retain(|q| q.0.is_finite() && q.1.is_finite());
        if p.is_empty() {
            return Err(format!("{name} has no values"));
        }
        Ok(p)
    }

    /// The options of `words` by name; what is not known is an error, so a
    /// result is never silently wrong.
    fn options(
        &self,
        words: &[Word],
        known: &[&str],
    ) -> Result<HashMap<String, String>, String> {
        let mut out = HashMap::new();
        for w in words {
            let Some(v) = &w.value else {
                return Err(format!("`{}` is not understood", w.key));
            };
            if ["goal", "minval", "weight"].contains(&w.key.as_str()) {
                continue; // for optimizers
            }
            if !known.contains(&w.key.as_str()) {
                return Err(format!("`{}=` is not understood here", w.key));
            }
            out.insert(w.key.clone(), v.clone());
        }
        Ok(out)
    }

    fn option(
        &self,
        o: &HashMap<String, String>,
        key: &str,
    ) -> Result<Option<f64>, String> {
        o.get(key).map(|v| self.number(v)).transpose()
    }

    fn direction(
        &self,
        o: &HashMap<String, String>,
    ) -> Result<(Option<bool>, Nth), String> {
        for (key, rising) in
            [("rise", Some(true)), ("fall", Some(false)), ("cross", None)]
        {
            if let Some(v) = o.get(key) {
                if v == "last" {
                    return Ok((rising, Nth::Last));
                }
                let n = self.number(v)?;
                if !(1.0..1e9).contains(&n) {
                    return Err(format!("{key}={v}: count from 1"));
                }
                return Ok((rising, Nth::N(n as usize)));
            }
        }
        Ok((None, Nth::N(1)))
    }

    /// The x of an event at or after `from`.
    fn event(&self, e: &Event, from: f64, to: f64) -> Result<f64, String> {
        let p = self.points(&e.signal)?;
        let (d, what): (Points, String) = match &e.target {
            Target::Level(v) => {
                (p.iter().map(|q| (q.0, q.1 - v)).collect(), format!("{v}"))
            }
            Target::Signal(s) => {
                let other = self.points(s)?;
                let d = p
                    .iter()
                    .filter_map(|q| Some((q.0, q.1 - at(&other, q.0)?)));
                (d.collect(), s.clone())
            }
        };
        let (mut n, mut last) = (0, None);
        for (a, b) in d.iter().zip(d.iter().skip(1)) {
            let up = a.1 < 0.0 && b.1 >= 0.0;
            let down = a.1 > 0.0 && b.1 <= 0.0;
            let hit = match e.rising {
                Some(true) => up,
                Some(false) => down,
                None => up || down,
            };
            if !hit {
                continue;
            }
            let x = a.0 + (b.0 - a.0) * (a.1 / (a.1 - b.1));
            if x < from || x > to {
                continue;
            }
            n += 1;
            last = Some(x);
            if e.nth == Nth::N(n) {
                return Ok(x);
            }
        }
        let way = match e.rising {
            Some(true) => "rises through",
            Some(false) => "falls through",
            None => "crosses",
        };
        match (e.nth, last) {
            (Nth::Last, Some(x)) => Ok(x),
            (Nth::N(k), _) if n > 0 => Err(format!(
                "{} {way} {what} only {n} time{}, not {k}",
                e.signal,
                if n == 1 { "" } else { "s" }
            )),
            _ => Err(format!("{} never {way} {what}", e.signal)),
        }
    }

    /// `v(out) val=0.5 rise=1 td=1n`, or `at=1n`.
    fn trig(&self, words: &[Word]) -> Result<f64, String> {
        let first = words.first().ok_or("TRIG or TARG without a signal")?;
        if first.key == "at" {
            let v = first.value.as_deref().unwrap_or("");
            return self.number(v);
        }
        if first.value.is_some() {
            return Err(format!("`{}=`: a signal comes first", first.key));
        }
        let o = self.options(
            words.get(1..).unwrap_or(&[]),
            &["val", "td", "rise", "fall", "cross"],
        )?;
        let (rising, nth) = self.direction(&o)?;
        let e = Event {
            signal: first.key.clone(),
            target: Target::Level(
                self.option(&o, "val")?.ok_or("VAL= is missing")?,
            ),
            rising,
            nth,
        };
        let td = self.option(&o, "td")?.unwrap_or(f64::NEG_INFINITY);
        self.event(&e, td, f64::INFINITY)
    }

    /// The x of `at=1n`, or of `when v(out)=0.5 rise=1`.
    fn place(&self, words: &[Word]) -> Result<f64, String> {
        let first = words.first().ok_or("AT= or WHEN is missing")?;
        if first.key == "at" {
            return self.number(first.value.as_deref().unwrap_or(""));
        }
        if first.key != "when" {
            return Err(format!("`{}`: AT= or WHEN is missing", first.key));
        }
        let cond = words.get(1).ok_or("WHEN without a condition")?;
        let target = cond.value.as_deref().ok_or("WHEN needs signal=value")?;
        let o = self.options(
            words.get(2..).unwrap_or(&[]),
            &["td", "from", "to", "rise", "fall", "cross"],
        )?;
        let (rising, nth) = self.direction(&o)?;
        let e = Event {
            signal: cond.key.clone(),
            // a level, or another signal
            target: match self.number(target) {
                Ok(v) => Target::Level(v),
                Err(_) if target.contains('(') => {
                    Target::Signal(target.to_string())
                }
                Err(e) => return Err(e),
            },
            rising,
            nth,
        };
        let from = self.option(&o, "td")?.or(self.option(&o, "from")?);
        self.event(
            &e,
            from.unwrap_or(f64::NEG_INFINITY),
            self.option(&o, "to")?.unwrap_or(f64::INFINITY),
        )
    }

    fn measure(&self, words: &[Word]) -> Result<Found, String> {
        let only = |value: f64| Found { value, at: None };
        let first = words.first().ok_or("nothing to measure")?;
        let rest = words.get(1..).unwrap_or(&[]);
        if first.key == "param" {
            let v = first.value.as_deref().unwrap_or("");
            return self.number(v).map(only);
        }
        match first.key.as_str() {
            "trig" => {
                let k = rest
                    .iter()
                    .position(|w| w.key == "targ")
                    .ok_or("TRIG without TARG")?;
                let t0 = self.trig(rest.get(..k).unwrap_or(&[]))?;
                let t1 = self.trig(rest.get(k + 1..).unwrap_or(&[]))?;
                return Ok(only(t1 - t0));
            }
            "when" => return self.place(words).map(only),
            _ => {}
        }
        let signal = rest
            .first()
            .filter(|w| w.value.is_none())
            .ok_or_else(|| format!("{} without a signal", first.key))?;
        let rest = rest.get(1..).unwrap_or(&[]);
        match first.key.as_str() {
            "find" => {
                let x = self.place(rest)?;
                let p = self.points(&signal.key)?;
                let value = at(&p, x)
                    .ok_or_else(|| format!("{x:e} is outside the run"))?;
                return Ok(Found { value, at: Some(x) });
            }
            "deriv" | "derivative" => {
                let x = self.place(rest)?;
                let p = self.points(&signal.key)?;
                let k = p
                    .partition_point(|q| q.0 <= x)
                    .clamp(1, p.len().saturating_sub(1).max(1));
                let (Some(a), Some(b)) = (p.get(k - 1), p.get(k)) else {
                    return Err("too few points".into());
                };
                return Ok(Found {
                    value: (b.1 - a.1) / (b.0 - a.0),
                    at: Some(x),
                });
            }
            _ => {}
        }
        let o = self.options(rest, &["from", "to", "td"])?;
        let p = self.points(&signal.key)?;
        let ends = p.first().zip(p.last()).ok_or("no values")?;
        let (first_x, last_x) = (ends.0.0, ends.1.0);
        let from = self.option(&o, "from")?.or(self.option(&o, "td")?);
        let (lo, hi) = (
            from.unwrap_or(first_x).max(first_x),
            self.option(&o, "to")?.unwrap_or(last_x).min(last_x),
        );
        if hi < lo {
            return Err("FROM and TO leave nothing to measure".into());
        }
        let p = part(&p, lo, hi);
        let end = |larger: bool| {
            p.iter()
                .copied()
                .reduce(|a, b| {
                    if (b.1 > a.1) == larger && b.1 != a.1 {
                        b
                    } else {
                        a
                    }
                })
                .ok_or_else(|| "no values".to_string())
        };
        let width = hi - lo;
        let mean = |sum: f64| {
            if width > 0.0 {
                Ok(only(sum / width))
            } else {
                Err("FROM and TO are the same".to_string())
            }
        };
        match first.key.as_str() {
            "max" => end(true).map(|(x, y)| Found {
                value: y,
                at: Some(x),
            }),
            "min" => end(false).map(|(x, y)| Found {
                value: y,
                at: Some(x),
            }),
            "max_at" => end(true).map(|p| only(p.0)),
            "min_at" => end(false).map(|p| only(p.0)),
            "pp" => Ok(only(end(true)?.1 - end(false)?.1)),
            "avg" => mean(area(&p, |a, b| (a + b) / 2.0)),
            "rms" => mean(area(&p, |a, b| (a * a + a * b + b * b) / 3.0))
                .map(|f| only(f.value.max(0.0).sqrt())),
            "integ" | "integral" => Ok(only(area(&p, |a, b| (a + b) / 2.0))),
            other => Err(format!("`{other}` is not supported")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// v(a): 0 to 1 in 10, back in 10, twice; v(b): 0.25 all the time.
    fn get(name: &str) -> Result<Points, String> {
        match name {
            "v(a)" => Ok(vec![
                (0.0, 0.0),
                (10.0, 1.0),
                (20.0, 0.0),
                (30.0, 1.0),
                (40.0, 0.0),
            ]),
            "v(b)" => Ok(vec![(0.0, 0.25), (40.0, 0.25)]),
            _ => Err(format!("no vector {name}")),
        }
    }

    fn results(text: &str) -> Vec<(String, Result<f64, String>)> {
        let n = Netlist::parse(text).unwrap();
        n.run(Kind::Tran, &get)
            .into_iter()
            .map(|(s, r)| (s.name.clone(), r.map(|f| f.value)))
            .collect()
    }

    fn one(line: &str) -> Result<f64, String> {
        let text = format!("title\n.param Vdd=1 half={{vdd/2}}\n{line}\n");
        results(&text).pop().unwrap().1
    }

    fn is(line: &str, want: f64) {
        let got = one(line).unwrap();
        assert!((got - want).abs() < 1e-9, "{line}: {got}, not {want}");
    }

    #[test]
    fn every_kind_of_measurement() {
        is(
            ".meas tran x TRIG v(a) VAL=0.2 RISE=1 TARG v(a) VAL=0.8 RISE=1",
            6.0,
        );
        is(
            ".meas tran x trig at=1 targ v(a) val={half} fall=last",
            34.0,
        );
        is(
            ".meas tran x trig v(a) val=half td=12 cross=1 targ at = 20",
            5.0,
        );
        is(".measure tran x WHEN v(a)=0.5 CROSS=3", 25.0);
        is(".meas tran x when v(a)=v(b) fall=1", 17.5);
        is(".meas tran x when v(a)=0.5 rise=1 from=11", 25.0);
        is(".meas tran x FIND v(a) AT=12.5", 0.75);
        is(".meas tran x find v(b) when v(a)=0.5", 0.25);
        is(".meas tran x deriv v(a) at=15", -0.1);
        is(".meas tran x avg v(a) from=0 to=10", 0.5);
        is(".meas tran x rms v(a)", (1.0f64 / 3.0).sqrt());
        is(".meas tran x integ v(a) from=5 to=10", 3.75);
        is(".meas tran x max v(a) from=12 to=18", 0.8);
        is(".meas tran x min v(a) from=12 to=18 goal=3", 0.2);
        is(".meas tran x min_at v(a) from=12 to=28", 20.0);
        is(".meas tran x pp v(a)", 1.0);
        is(".meas tran x param='(vdd+3)^2/half'", 32.0);
    }

    #[test]
    fn netlists_are_read_like_ngspice_does() {
        let r = results(
            "* title\n.meas tran t1 TRIG v(a) VAL = 0.2 RISE = 1 ; note\n\
             * a comment\n+ TARG v(a) VAL=0.8 RISE=1 $ more\n\
             r1 a 0 1k\n.meas ac other max vdb(a)\n\
             .meas tran twice param='2*t1'\n.meas tran bad find v(q) at=1\n\
             .meas tran late param='bad+1'\n\
             .control\nmeas tran inside max v(a)\n.endc\n",
        );
        let names: Vec<&str> = r.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(names, ["t1", "twice", "bad", "late", "inside"]);
        assert!((r[1].1.clone().unwrap() - 12.0).abs() < 1e-9);
        assert!(r[2].1.is_err() && r[3].1.is_err());
        assert!(Netlist::parse(".meas noise x max v(a)").is_err());
        assert!(Netlist::parse(".meas tran").is_err());
    }

    #[test]
    fn what_is_not_understood_is_an_error() {
        for bad in [
            ".meas tran x",
            ".meas tran x when v(a)=2",
            ".meas tran x when v(a)=0.5 rise=9",
            ".meas tran x when v(a)=0.5 rise=0",
            ".meas tran x trig v(a) val=0.5",
            ".meas tran x trig v(a) targ v(a)",
            ".meas tran x find v(a) at=99",
            ".meas tran x max v(a) frm=1",
            ".meas tran x max v(a) from=9 to=1",
            ".meas tran x avg v(a) from=3 to=3",
            ".meas tran x max par('v(a)*2')",
            ".meas tran x sum v(a)",
            ".meas tran x param='1/0'",
            ".meas tran x = = (",
        ] {
            assert!(one(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn no_text_crashes_it() {
        let mut seed = 7u64;
        let bits = [
            ".meas", " tran", " x", " v(a)", "=", "0.5", " trig", " targ",
            " at", "(", ")", "'", "{", "}", " find", " when", "\n+", ",", "é",
            " rise", " last", " max", "-", "\n.param", " $", ";",
        ];
        for _ in 0..20_000 {
            let mut t = String::from(".meas tran x");
            for _ in 0..8 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                t.push_str(bits[(seed >> 33) as usize % bits.len()]);
            }
            if let Ok(n) = Netlist::parse(&t) {
                n.run(Kind::Tran, &get);
            }
        }
    }
}
