//! Change one value of an ngspice netlist, for parameter sweeps: a
//! `.param`, a part (`r1`), a size (`m1.w`), the temperature or the corner
//! of a `.lib` line.

use std::ops::Range;

use crate::xy::parse_si;

/// The most points of a sweep.
pub const MOST: usize = 10_000;

/// One quantity and its values, as typed: `r1=1k,2k`, `temp=-40:125:33`,
/// `cl=1p:1n:dec5`.
#[derive(Clone, Debug, PartialEq)]
pub struct Sweep {
    pub name: String,
    pub values: Vec<String>,
    /// The values as numbers; words (`tt`, `ss`) are counted from 0.
    pub numbers: Vec<f64>,
    pub words: bool,
    /// Steps of a decade.
    pub log: bool,
}

impl Sweep {
    pub fn parse(text: &str) -> Result<Sweep, String> {
        let bad = || {
            format!(
                "`{text}`: write name=1k,2k,5k or name=FROM:TO:STEP, where \
                 STEP can also be lin11 (points) or dec5 (points a decade)"
            )
        };
        let (name, list) = text.split_once('=').ok_or_else(bad)?;
        let (name, list) = (name.trim(), list.trim());
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(bad());
        }
        let parts: Vec<&str> = list.split(':').collect();
        let mut log = false;
        let values: Vec<String> = match parts.as_slice() {
            [_] => list.split(',').map(|v| v.trim().to_string()).collect(),
            [from, to, step] => {
                let number =
                    |t: &str| parse_si(t).map_err(|e| format!("{name}: {e}"));
                let (a, b) = (number(from)?, number(to)?);
                let step = step.trim().to_ascii_lowercase();
                let count = |t: &str| {
                    t.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(bad)
                };
                let v = if let Some(n) = step.strip_prefix("lin") {
                    let n = count(n)?;
                    line(a, b, n.saturating_sub(1).max(1) as f64)?
                } else if let Some(n) = step.strip_prefix("dec") {
                    let n = count(n)? as f64;
                    if !(a > 0.0 && b > 0.0) {
                        return Err(format!(
                            "{name}: decades need values above 0"
                        ));
                    }
                    log = true;
                    let k = n * (b / a).log10();
                    let mut v: Vec<f64> = line(0.0, k, k.abs().ceil())?;
                    v = v.iter().map(|k| a * 10f64.powf(k / n)).collect();
                    v
                } else {
                    let step = number(&step)?.abs();
                    let n = (b - a).abs() / step;
                    if !n.is_finite() {
                        return Err(bad());
                    }
                    // the last step can be shorter: it is left out
                    let n = (n + 1e-9).floor();
                    line(a, a + n * step * (b - a).signum(), n)?
                };
                v.iter().map(|v| short(*v)).collect()
            }
            _ => return Err(bad()),
        };
        if values.iter().any(String::is_empty) {
            return Err(bad());
        }
        if values.len() > MOST {
            return Err(format!("{name}: more than {MOST} values"));
        }
        for (i, v) in values.iter().enumerate() {
            if values[..i].contains(v) {
                return Err(format!("{name}: `{v}` is there twice"));
            }
            // it goes into the netlist
            if v.contains(char::is_control) {
                return Err(bad());
            }
        }
        let numbers: Option<Vec<f64>> =
            values.iter().map(|v| parse_si(v).ok()).collect();
        let words = numbers.is_none() || is_corner(name);
        let numbers = match numbers {
            Some(n) if !words => n,
            _ => (0..values.len()).map(|i| i as f64).collect(),
        };
        Ok(Sweep {
            name: name.to_string(),
            values,
            numbers,
            words,
            log,
        })
    }
}

/// `n` even steps from `a` to `b`.
fn line(a: f64, b: f64, n: f64) -> Result<Vec<f64>, String> {
    if n > MOST as f64 {
        return Err(format!("a sweep has at most {MOST} values"));
    }
    let k = n as usize;
    if k == 0 {
        return Ok(vec![a]);
    }
    Ok((0..=k).map(|i| a + (b - a) * i as f64 / n).collect())
}

/// Without rounding noise: 0.30000000000000004 is 0.3.
fn short(v: f64) -> String {
    let r: f64 = format!("{v:.9e}").parse().unwrap_or(v);
    if r != 0.0 && !(1e-3..1e9).contains(&r.abs()) {
        format!("{r:e}")
    } else {
        r.to_string()
    }
}

fn is_corner(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "lib" | "corner") || n.starts_with("lib:")
}

/// Where a line's comment starts.
fn comment(l: &str) -> usize {
    let mut end = l.find(';').unwrap_or(l.len());
    for p in [" $", "\t$"] {
        end = end.min(l.find(p).unwrap_or(end));
    }
    end
}

/// The words of a line: at spaces outside quotes, braces and parentheses.
fn words(l: &str) -> Vec<Range<usize>> {
    let (mut depth, mut quote) = (0i32, None);
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut start = None;
    for (i, c) in l.char_indices() {
        if depth <= 0 && quote.is_none() && c.is_whitespace() {
            if let Some(s) = start.take() {
                out.push(s..i);
            }
            continue;
        }
        start.get_or_insert(i);
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '\'' | '"' => quote = Some(c),
            '(' | '{' => depth += 1,
            ')' | '}' => depth -= 1,
            _ => {}
        }
    }
    out.extend(start.map(|s| s..l.len()));
    out
}

/// Where the value of `key = value` is.
fn value_of(l: &str, key: &str) -> Option<Range<usize>> {
    let b = l.as_bytes();
    let mut from = 0;
    while let Some(i) = l[from..].find(key).map(|i| i + from) {
        from = i + key.len();
        let part = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'.';
        if i > 0 && part(b[i - 1]) {
            continue;
        }
        let rest = &l[from..];
        let Some(v) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let at = l.len() - v.trim_start().len();
        let end = words(&l[at..]).first()?.end;
        // a=1,b=2
        let end = l[at..at + end].find(',').unwrap_or(end);
        return Some(at..at + end);
    }
    None
}

/// Where the value of a part is: `r1 a b 1k`, `v1 a b dc 1.8`; an empty
/// range is a place for `dc `.
fn part_value(l: &str) -> Option<Range<usize>> {
    let w = words(l);
    let word = |k: usize| w.get(k).map(|r| &l[r.clone()]);
    let numeric = |t: &str| {
        t.starts_with(|c: char| {
            c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | '{' | '\'')
        })
    };
    let kind = l.chars().next()?;
    match (kind, word(3)) {
        ('r' | 'c' | 'l', Some(t)) if numeric(t) => w.get(3).cloned(),
        ('r' | 'c' | 'l', _) => {
            let key = kind.to_string();
            value_of(&l[w.get(2)?.end..], &key).map(|r| {
                let o = w[2].end;
                r.start + o..r.end + o
            })
        }
        ('v' | 'i', Some("dc")) => w.get(4).cloned(),
        ('v' | 'i', Some(t)) if numeric(t) => w.get(3).cloned(),
        ('v' | 'i', _) => w.get(2).map(|r| r.end..r.end),
        ('e' | 'g', Some(_)) => {
            w.get(5).filter(|r| numeric(&l[(*r).clone()])).cloned()
        }
        _ => None,
    }
}

/// A netlist line with its continuations.
struct Line {
    /// The lines of the file.
    at: Range<usize>,
    /// Without comments, in one line.
    text: String,
    /// The same in lower case, for searching.
    lower: String,
}

fn lines(all: &[&str]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut control = false;
    // the first line is the title
    for (i, l) in all.iter().enumerate().skip(1) {
        let t = l[..comment(l)].trim();
        if t.is_empty() || t.starts_with(['*', '$', '#']) {
            continue;
        }
        let low = t.to_ascii_lowercase();
        control |= low.starts_with(".control");
        if control {
            control = !low.starts_with(".endc");
            continue;
        }
        if let Some(more) = t.strip_prefix('+') {
            if let Some(last) = out.last_mut() {
                last.at.end = i + 1;
                last.text.push(' ');
                last.text.push_str(more);
                last.lower = last.text.to_ascii_lowercase();
            }
            continue;
        }
        out.push(Line {
            at: i..i + 1,
            text: t.to_string(),
            lower: low,
        });
    }
    out
}

/// `netlist` with the value `value` for `name`.
pub fn set(netlist: &str, name: &str, value: &str) -> Result<String, String> {
    let all: Vec<&str> = netlist.lines().collect();
    let lines = lines(&all);
    let key = name.to_ascii_lowercase();
    // (line, place, new text)
    let mut edits: Vec<(&Line, Range<usize>, String)> = Vec::new();
    let mut extra = String::new();
    if key == "temp" {
        for l in &lines {
            if words(&l.lower)
                .first()
                .is_some_and(|w| &l.lower[w.clone()] == ".temp")
            {
                edits.push((l, 0..l.text.len(), String::new()));
            } else if l.lower.starts_with(".opt")
                && let Some(r) = value_of(&l.lower, "temp")
            {
                edits.push((l, r, value.into()));
            }
        }
        extra = format!(".temp {value}");
    } else if is_corner(&key) {
        corner(&lines, &key, value, &mut edits)?;
    } else {
        // only parameters of the whole circuit
        let mut depth = 0;
        let mut params: Vec<&Line> = Vec::new();
        for l in &lines {
            depth += i32::from(l.lower.starts_with(".subckt"));
            depth -= i32::from(l.lower.starts_with(".ends"));
            if depth > 0 {
                continue;
            }
            let part = l.lower.split_whitespace().next();
            if l.lower.starts_with(".param") {
                params.push(l);
                if let Some(r) = value_of(&l.lower, &key) {
                    edits.push((l, r, value.into()));
                }
            } else if part == Some(key.as_str()) {
                let r = part_value(&l.lower).ok_or_else(|| {
                    format!(
                        "{name}: there is no value to change in `{}`; use a \
                         .param",
                        l.text
                    )
                })?;
                let v = if r.is_empty() {
                    format!(" dc {value}")
                } else {
                    value.into()
                };
                edits.push((l, r, v));
            } else if let Some((p, k)) = key.split_once('.')
                && part == Some(p)
                && let Some(r) = value_of(&l.lower, k)
            {
                edits.push((l, r, value.into()));
            }
        }
        if edits.is_empty() {
            let known: Vec<&str> = params
                .iter()
                .flat_map(|l| {
                    l.text.match_indices('=').filter_map(|(i, _)| {
                        l.text[..i].split_whitespace().next_back()
                    })
                })
                .collect();
            let known = if known.is_empty() {
                "it has no .param lines".into()
            } else {
                format!("its parameters: {}", known.join(", "))
            };
            return Err(format!(
                "the circuit has no parameter or part `{name}` ({known}); \
                 also: r1, m1.w, temp, corner"
            ));
        }
    }
    let mut out: Vec<String> = all.iter().map(ToString::to_string).collect();
    for (l, r, v) in edits {
        let mut t = l.text.clone();
        t.replace_range(r, &v);
        out[l.at.start] = t;
        for more in &mut out[l.at.start + 1..l.at.end] {
            *more = "*".into();
        }
    }
    if !extra.is_empty() {
        let end = out
            .iter()
            .rposition(|l| l.trim().eq_ignore_ascii_case(".end"))
            .unwrap_or(out.len());
        out.insert(end, extra);
    }
    Ok(out.join("\n") + "\n")
}

/// `.lib file tt`: the section. Which one: `lib:mos_tt`, or the only one.
fn corner<'a>(
    lines: &'a [Line],
    key: &str,
    value: &str,
    edits: &mut Vec<(&'a Line, Range<usize>, String)>,
) -> Result<(), String> {
    let libs: Vec<(&Line, Range<usize>)> = lines
        .iter()
        .filter(|l| l.lower.starts_with(".lib"))
        .filter_map(|l| Some((l, words(&l.lower).get(2)?.clone())))
        .collect();
    let section = |(l, r): &(&'a Line, Range<usize>)| &l.lower[r.clone()];
    let mut names: Vec<&str> = libs.iter().map(section).collect();
    names.sort_unstable();
    names.dedup();
    let old = match (key.strip_prefix("lib:"), names.as_slice()) {
        (_, []) => {
            return Err("the circuit has no `.lib file section` line".into());
        }
        (Some(k), _) => names.iter().find(|n| **n == k).ok_or_else(|| {
            format!("no .lib line uses `{k}` (there is {})", names.join(", "))
        })?,
        (None, [one]) => one,
        (None, _) => {
            return Err(format!(
                "the .lib lines use several sections; write \
                 lib:{}=... (there is {})",
                names[0],
                names.join(", ")
            ));
        }
    };
    for (l, r) in libs.iter().filter(|l| section(l) == *old) {
        edits.push((l, r.clone(), value.into()));
    }
    Ok(())
}

/// Every combination: which value of each sweep. The first sweep changes
/// fastest.
pub fn combinations(sweeps: &[Sweep]) -> Result<Vec<Vec<usize>>, String> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new()];
    for s in sweeps {
        if out.len() * s.values.len() > MOST {
            return Err(format!("more than {MOST} runs"));
        }
        out = (0..s.values.len())
            .flat_map(|k| {
                out.iter().map(move |o| {
                    let mut o = o.clone();
                    o.push(k);
                    o
                })
            })
            .collect();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET: &str = "r1 1k title 5\n\
        .PARAM rl = 1k cl=10p ; load\n\
        .param w='2*3'\n\
        +  vdd={1.8}\n\
        V1 in 0 pulse(0 1 0 1n 1n)\n\
        v2 a 0 dc 1.8 ac 1\n\
        Vdd b 0 {vdd}\n\
        R1 in out {rl} ; r1\n\
        c1 out 0 c=1p\n\
        M1 d g s b nmos W=1u L=0.18u\n\
        .lib \"My Models.lib\" tt\n\
        .subckt x a\n.param rl=5\nr1 a 0 7\n.ends\n\
        .control\nlet rl=3\n.endc\n\
        .tran 1n 1u\n.end";

    fn line(name: &str, value: &str, k: usize) -> String {
        set(NET, name, value)
            .unwrap()
            .lines()
            .nth(k)
            .unwrap()
            .to_string()
    }

    #[test]
    fn values_are_replaced() {
        assert_eq!(line("RL", "2k", 1), ".PARAM rl = 2k cl=10p");
        assert_eq!(line("cl", "1p", 1), ".PARAM rl = 1k cl=1p");
        assert_eq!(line("w", "4", 2), ".param w=4   vdd={1.8}");
        assert_eq!(line("vdd", "1.6", 6), "Vdd b 0 1.6");
        assert_eq!(line("v1", "3", 4), "V1 in 0 dc 3 pulse(0 1 0 1n 1n)");
        assert_eq!(line("v2", "3", 5), "v2 a 0 dc 3 ac 1");
        assert_eq!(line("r1", "9", 7), "R1 in out 9");
        assert_eq!(line("c1", "2p", 8), "c1 out 0 c=2p");
        assert_eq!(line("m1.w", "2u", 9), "M1 d g s b nmos W=2u L=0.18u");
        assert_eq!(line("m1.l", "1u", 9), "M1 d g s b nmos W=1u L=1u");
        assert_eq!(line("corner", "ss", 10), ".lib \"My Models.lib\" ss");
        assert_eq!(line("lib:tt", "ff", 10), ".lib \"My Models.lib\" ff");
        // the title and a subcircuit stay
        let t = set(NET, "r1", "9").unwrap();
        assert!(t.starts_with("r1 1k title 5\n") && t.contains("r1 a 0 7"));
        let t = set(NET, "temp", "125").unwrap();
        assert!(t.ends_with(".temp 125\n.end\n"), "{t}");
        let t = set(&t, "temp", "-40").unwrap();
        assert!(!t.contains("125") && t.contains(".temp -40"));
        let e = set(NET, "rx", "1").unwrap_err();
        assert!(e.contains("rl, cl, w, vdd"), "{e}");
        assert!(set("t\nr1 a b rmod\n", "r1", "1").is_err());
        assert!(set("t\n", "corner", "tt").is_err());
    }

    #[test]
    fn lists_and_ranges() {
        let v = |t: &str| Sweep::parse(t).unwrap().values;
        assert_eq!(v("r=1k, 2k"), ["1k", "2k"]);
        assert_eq!(v("t=-40:125:55"), ["-40", "15", "70", "125"]);
        assert_eq!(v("v=0:0.3:0.1"), ["0", "0.1", "0.2", "0.3"]);
        assert_eq!(v("v=1:0:lin3"), ["1", "0.5", "0"]);
        assert_eq!(v("c=1p:100p:dec1"), ["1e-12", "1e-11", "1e-10"]);
        assert_eq!(v("v=1:1:1"), ["1"]);
        let s = Sweep::parse("corner=tt,ss").unwrap();
        assert!(s.words && s.numbers == [0.0, 1.0]);
        for bad in [
            "r",
            "r=",
            "=1",
            "r=1,,2",
            "r=1:2",
            "r=0:1:0",
            "r=0:1:dec3",
            "r=0:1:1e-9",
            "r=1,1",
            "r=1:2:lin0",
            "r=1:2:x",
        ] {
            assert!(Sweep::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_first_sweep_is_the_fastest() {
        let s = |t: &str| Sweep::parse(t).unwrap();
        let c = combinations(&[s("a=1,2"), s("b=3,4,5")]).unwrap();
        assert_eq!(c.len(), 6);
        assert_eq!(c[..3], [vec![0, 0], vec![1, 0], vec![0, 1]]);
        let many = s("a=0:9999:1");
        assert!(combinations(&[many, s("b=1,2")]).is_err());
    }
}
