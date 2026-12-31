//! The user's own functions: `overdrive(g, s) = v(g) - v(s) - 0.45`.
//!
//! A call is replaced by its text before a formula is read, so they work for
//! time signals and for DC and AC analyses. They are kept in a text file,
//! `~/.rsvsim_functions`, one a line.

use std::{
    path::PathBuf,
    sync::{PoisonError, RwLock},
};

use crate::{expr, sweep};

pub const FILE_NAME: &str = ".rsvsim_functions";
/// Names another file.
pub const ENV_VAR: &str = "RSVSIM_FUNCTIONS";

/// Functions that use functions, and the text they may grow to.
const DEPTH: usize = 30;
const LONGEST: usize = 20_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: String,
    pub args: Vec<String>,
    pub body: String,
}

impl std::fmt::Display for Function {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}({}) = {}", self.name, self.args.join(", "), self.body)
    }
}

static OWN: RwLock<Vec<Function>> = RwLock::new(Vec::new());

/// The functions formulas know now.
pub fn list() -> Vec<Function> {
    OWN.read().unwrap_or_else(PoisonError::into_inner).clone()
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$')
}

fn is_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether `name` is a function of the calculator.
fn built_in(name: &str) -> bool {
    expr::function(name).is_some()
        || sweep::FUNCTIONS
            .iter()
            .any(|f| f.name.eq_ignore_ascii_case(name))
}

/// Read `name(a, b) = formula`; none if the text is no definition.
pub fn parse(text: &str) -> Option<Result<Function, String>> {
    let (head, body) = text.split_once('=')?;
    if body.starts_with('=') || head.ends_with(['!', '<', '>']) {
        return None;
    }
    let (name, args) = head.trim().strip_suffix(')')?.split_once('(')?;
    Some(checked(name.trim(), args, body.trim()))
}

fn checked(name: &str, args: &str, body: &str) -> Result<Function, String> {
    if !is_name(name) {
        return Err(format!(
            "`{name}` can't name a function: use letters, digits and _"
        ));
    }
    let lower = name.to_ascii_lowercase();
    // v(out), vdb(out), i(v1) are signals
    let spice = ["v", "i"].iter().any(|k| {
        lower
            .strip_prefix(k)
            .is_some_and(|r| matches!(r, "" | "db" | "m" | "p" | "r" | "i"))
    });
    if built_in(name)
        || spice
        || matches!(&*lower, "ph" | "cph" | "re" | "im" | "log" | "par")
    {
        return Err(format!("`{name}` exists already: choose another name"));
    }
    let args: Vec<String> =
        args.split(',').map(|a| a.trim().to_string()).collect();
    for (i, a) in args.iter().enumerate() {
        if !is_name(a) {
            return Err(format!("{name}(): `{a}` can't name an argument"));
        }
        if args[..i].contains(a) {
            return Err(format!("{name}(): `{a}` is there twice"));
        }
    }
    if body.is_empty() || body.contains(['\n', '\r']) {
        return Err(format!("{name}(): write a formula after the `=`"));
    }
    let f = Function {
        name: name.into(),
        args,
        body: body.into(),
    };
    let args: Vec<String> = f.args.clone();
    f.call(&args)?;
    if calls(body, name) {
        return Err(format!("{name}() can't use itself"));
    }
    Ok(f)
}

/// A piece of a formula.
enum Part<'a> {
    /// A name, and whether a `(` follows.
    Name(&'a str, bool),
    /// Numbers, quoted names, operators.
    Other(&'a str),
}

fn parts(text: &str) -> Vec<Part<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let run = |s: &str| s.find(|c| !is_word(c)).unwrap_or(s.len());
        let (end, name) = if c == '"' {
            (rest[1..].find('"').map_or(rest.len(), |i| i + 2), false)
        } else if c == '\'' {
            // 8'hff
            (1 + run(&rest[1..]), false)
        } else if is_word(c) {
            (run(rest), c.is_ascii_alphabetic() || c == '_')
        } else {
            (c.len_utf8(), false)
        };
        let (word, after) = rest.split_at(end);
        out.push(if name {
            Part::Name(word, after.starts_with('('))
        } else {
            Part::Other(word)
        });
        rest = after;
    }
    out
}

fn calls(body: &str, name: &str) -> bool {
    parts(body)
        .iter()
        .any(|p| matches!(p, Part::Name(n, true) if *n == name))
}

impl Function {
    /// The formula with these arguments.
    fn call(&self, args: &[String]) -> Result<String, String> {
        if args.len() != self.args.len() {
            return Err(format!(
                "{}() takes {} argument(s): {}({})",
                self.name,
                self.args.len(),
                self.name,
                self.args.join(", ")
            ));
        }
        let value = |n: &str| {
            let k = self.args.iter().position(|a| a == n)?;
            Some(args[k].trim())
        };
        let parts = parts(&self.body);
        let mut out = String::from("(");
        for (i, p) in parts.iter().enumerate() {
            let text = match p {
                Part::Name(n, false) => match value(n) {
                    Some(v) => {
                        let plain = !v.is_empty() && v.chars().all(is_word);
                        // v(node): a node's name, not a formula
                        let node = i.checked_sub(2).and_then(|k| {
                            match (&parts[k], &parts[i - 1]) {
                                (Part::Name(f, true), Part::Other("("))
                                    if !built_in(f)
                                        && !list()
                                            .iter()
                                            .any(|o| o.name == *f) =>
                                {
                                    Some(*f)
                                }
                                _ => None,
                            }
                        });
                        if let Some(f) = node.filter(|_| !plain) {
                            return Err(format!(
                                "{}(): `{n}` is used as {f}({n}), so give \
                                 the name of a node, not `{v}`",
                                self.name
                            ));
                        }
                        if plain {
                            v.to_string()
                        } else {
                            format!("({v})")
                        }
                    }
                    None => (*n).to_string(),
                },
                Part::Name(n, true) => (*n).to_string(),
                Part::Other(t) => (*t).to_string(),
            };
            out.push_str(&text);
        }
        out.push(')');
        Ok(out)
    }
}

/// The arguments of a call, from after its `(`, and the text after its `)`.
fn arguments(text: &str) -> Result<(Vec<String>, &str), String> {
    let (mut depth, mut quoted, mut from) = (0, false, 0);
    let mut out = Vec::new();
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '[' => depth += 1,
            ')' if depth == 0 => {
                out.push(text[from..i].trim().to_string());
                return Ok((out, &text[i + 1..]));
            }
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(text[from..i].trim().to_string());
                from = i + 1;
            }
            _ => {}
        }
    }
    Err("a `)` is missing".into())
}

/// `text` with the calls of the user's functions replaced.
pub fn expand(text: &str) -> Result<String, String> {
    let own = list();
    if own.is_empty() {
        return Ok(text.to_string());
    }
    expand_with(text, &own, 0)
}

fn expand_with(
    text: &str,
    own: &[Function],
    depth: usize,
) -> Result<String, String> {
    let find = |n: &str| own.iter().find(|f| f.name == n);
    let mut out = String::new();
    let mut rest = text;
    'text: while !rest.is_empty() {
        let mut at = 0;
        for p in parts(rest) {
            let word = match p {
                Part::Name(w, _) | Part::Other(w) => w,
            };
            if let Part::Name(n, true) = p
                && let Some(f) = find(n)
            {
                if depth >= DEPTH {
                    return Err(format!("{n}() uses itself"));
                }
                out.push_str(&rest[..at]);
                let (args, after) = arguments(&rest[at + n.len() + 1..])
                    .map_err(|e| format!("{n}(): {e}"))?;
                let args = args
                    .iter()
                    .map(|a| expand_with(a, own, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                out.push_str(&expand_with(&f.call(&args)?, own, depth + 1)?);
                if out.len() > LONGEST {
                    return Err(format!("{n}() makes the formula too long"));
                }
                rest = after;
                continue 'text;
            }
            at += word.len();
        }
        out.push_str(rest);
        break;
    }
    Ok(out)
}

/// Where the functions are kept.
pub fn file() -> Option<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty());
    if let Some(f) = var(ENV_VAR) {
        return Some(f.into());
    }
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    Some(PathBuf::from(var(home)?).join(FILE_NAME))
}

/// Read the file; returns what is wrong in it.
pub fn load() -> Vec<String> {
    let Some(path) = file() else {
        return Vec::new();
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Vec::new();
        }
        Err(e) => return vec![format!("can't read {}: {e}", path.display())],
    };
    let mut problems = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        match parse(l) {
            Some(Ok(f)) => define(f),
            Some(Err(e)) => {
                problems.push(format!("{}:{}: {e}", path.display(), i + 1));
            }
            None => problems.push(format!(
                "{}:{}: write name(a, b) = formula",
                path.display(),
                i + 1
            )),
        }
    }
    problems
}

/// Know a function until the program ends; it replaces one of its name.
pub fn define(f: Function) {
    let mut own = OWN.write().unwrap_or_else(PoisonError::into_inner);
    match own.iter_mut().find(|o| o.name == f.name) {
        Some(o) => *o = f,
        None => own.push(f),
    }
}

/// The file's text with `f` in place of `name`; other lines, comments too,
/// stay as they are.
fn edited(text: &str, name: &str, f: Option<&Function>) -> String {
    let mut out = String::new();
    let mut new = f.map(ToString::to_string);
    for l in text.lines() {
        let this = !l.trim_start().starts_with('#')
            && l.split_once('(').is_some_and(|(n, _)| n.trim() == name);
        if !this {
            out.push_str(l);
            out.push('\n');
        } else if let Some(n) = new.take() {
            out.push_str(&n);
            out.push('\n');
        }
    }
    if let Some(n) = new {
        out.push_str(&n);
        out.push('\n');
    }
    out
}

fn write(name: &str, f: Option<&Function>) -> Result<PathBuf, String> {
    let path = file().ok_or("there is no home folder to save it in")?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::from(
            "# Functions for rsvsim formulas, one a line: name(a, b) = formula\n",
        ),
        Err(e) => return Err(format!("can't read {}: {e}", path.display())),
    };
    std::fs::write(&path, edited(&text, name, f))
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(path)
}

/// Define a function and keep it in the file.
pub fn save(f: Function) -> Result<PathBuf, String> {
    let path = write(&f.name, Some(&f))?;
    define(f);
    Ok(path)
}

/// Forget a function, in the file too.
pub fn remove(name: &str) -> Result<PathBuf, String> {
    if !list().iter().any(|f| f.name == name) {
        return Err(format!("there is no function {name}()"));
    }
    let path = write(name, None)?;
    OWN.write()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|f| f.name != name);
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(lines: &[&str]) -> Vec<Function> {
        lines.iter().map(|l| parse(l).unwrap().unwrap()).collect()
    }

    #[test]
    fn calls_become_formulas() {
        let own = own(&[
            "vov(g, s) = v(g) - v(s) - 0.45",
            "twice(x) = 2*x",
            "four(x) = twice(twice(x))",
        ]);
        let f = |t: &str| expand_with(t, &own, 0);
        assert_eq!(f("vov(in, 0)").unwrap(), "(v(in) - v(0) - 0.45)");
        assert_eq!(f("1+twice(a+b)").unwrap(), "1+(2*(a+b))");
        assert_eq!(f("four(q)").unwrap(), "((2*((2*q))))");
        assert_eq!(f("max(twice(a), b)").unwrap(), "max((2*a), b)");
        // names, numbers and quotes that look alike
        assert_eq!(f("top.twice + 8'hff").unwrap(), "top.twice + 8'hff");
        assert_eq!(f("\"twice(x)\"").unwrap(), "\"twice(x)\"");
        assert!(f("vov(a+b, 0)").unwrap_err().contains("node"));
        assert!(f("twice(a, b)").unwrap_err().contains("1 argument"));
        assert!(f("twice(a").unwrap_err().contains(")"));
    }

    #[test]
    fn definitions_are_checked() {
        for bad in [
            "avg(x) = x",
            "v(x) = x",
            "vdb(x) = x",
            "a b(x) = x",
            "f(x, x) = x",
            "f() = 1",
            "f(x) =",
            "f(x) = f(x)",
            "BW(x) = x",
        ] {
            assert!(parse(bad).unwrap().is_err(), "{bad}");
        }
        for other in ["a = 5", "avg(x) == 2", "avg(x)", "f(x) <= 2"] {
            assert!(parse(other).is_none(), "{other}");
        }
        // two that use each other, and one that explodes
        let round = own(&["fa(x) = fb(x)", "fb(x) = fa(x)"]);
        assert!(expand_with("fa(1)", &round, 0).is_err());
        let text = format!("fc(x) = {}", vec!["x"; 200].join("+"));
        let big = own(&[&text]);
        assert!(expand_with("fc(fc(fc(fc(1))))", &big, 0).is_err());
    }

    #[test]
    fn the_file_keeps_its_other_lines() {
        let f = parse("b(x) = 3*x").unwrap().unwrap();
        let t = "# mine\na(x) = x\nb(x) = 2*x\n";
        let new = edited(t, "b", Some(&f));
        assert_eq!(new, "# mine\na(x) = x\nb(x) = 3*x\n");
        assert_eq!(edited(&new, "a", None), "# mine\nb(x) = 3*x\n");
        assert!(edited("", "b", Some(&f)).starts_with("b(x)"));
    }

    #[test]
    fn formulas_use_them() {
        define(
            parse("test_gain(o, i) = pp(v(o)) / pp(v(i))")
                .unwrap()
                .unwrap(),
        );
        let sig = |name: &str, k: f64| crate::Sig {
            name: name.into(),
            changes: (0..5)
                .map(|i| (i, crate::Val::Real(k * f64::from(i as u32))))
                .collect(),
            linear: true,
        };
        let sigs = [sig("v(out)", 6.0), sig("v(in)", 2.0)];
        let names: Vec<String> = sigs.iter().map(|s| s.name.clone()).collect();
        let d =
            expr::Derived::parse("r", "test_gain(out, in)", &names).unwrap();
        let get = |n: &str| sigs.iter().find(|s| s.name == n);
        match d.answer(&get, (0, 4)).unwrap() {
            expr::Answer::Number(v, _) => {
                assert!((v.f64() - 3.0).abs() < 1e-9);
            }
            a @ expr::Answer::Wave(..) => panic!("{a:?}"),
        }
    }
}
