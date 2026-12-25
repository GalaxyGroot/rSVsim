//! Signal conditions and numbers, shared by `rsvsim wave query --first`,
//! `rsvsim debug` breakpoints and the Rust-test debugger (`rsvsim-debug`).
//!
//! A condition is `signal op number` comparisons joined by `&&` (binds
//! tighter) and `||`; a bare signal means `signal != 0`. Numbers are `42`,
//! `0x2a`, `0b101`, `8'h2a` or `'d42`.

/// Parse a number: `42`, `0x2a`, `0b101`, `8'h2a`, `'d42`.
pub fn parse_number(text: &str) -> Result<u128, String> {
    let t = text.trim().replace('_', "");
    let bad = || format!("can't read the number `{text}`");
    let (radix, digits) = if let Some(i) = t.find('\'') {
        let rest = &t[i + 1..];
        let rest = rest.strip_prefix(['s', 'S']).unwrap_or(rest);
        let mut chars = rest.chars();
        let radix = match chars.next().map(|c| c.to_ascii_lowercase()) {
            Some('h') => 16,
            Some('d') => 10,
            Some('b') => 2,
            Some('o') => 8,
            _ => return Err(bad()),
        };
        (radix, chars.as_str().to_string())
    } else if let Some(h) =
        t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
    {
        (16, h.to_string())
    } else if let Some(b) =
        t.strip_prefix("0b").or_else(|| t.strip_prefix("0B"))
    {
        (2, b.to_string())
    } else {
        (10, t.clone())
    };
    u128::from_str_radix(&digits, radix).map_err(|_| bad())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Op {
    pub fn text(self) -> &'static str {
        match self {
            Op::Eq => "==",
            Op::Ne => "!=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
        }
    }
}

/// `signal op number`; a bare signal means `signal != 0`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cmp {
    pub signal: String,
    pub op: Op,
    pub value: u128,
}

impl Cmp {
    /// Whether the comparison holds for value `v`; an unknown (x/z) or
    /// missing value (`None`) never satisfies a comparison.
    pub fn holds(&self, v: Option<u128>) -> bool {
        let Some(n) = v else {
            return false;
        };
        match self.op {
            Op::Eq => n == self.value,
            Op::Ne => n != self.value,
            Op::Lt => n < self.value,
            Op::Le => n <= self.value,
            Op::Gt => n > self.value,
            Op::Ge => n >= self.value,
        }
    }
}

/// A condition: comparisons joined by `&&` (binds tighter) and `||`.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub any_of: Vec<Vec<Cmp>>,
}

pub fn parse_expr(text: &str) -> Result<Expr, String> {
    let mut any_of = Vec::new();
    for alt in text.split("||") {
        let mut all = Vec::new();
        for part in alt.split("&&") {
            all.push(parse_cmp(part.trim(), text)?);
        }
        any_of.push(all);
    }
    Ok(Expr { any_of })
}

fn parse_cmp(part: &str, whole: &str) -> Result<Cmp, String> {
    if part.is_empty() {
        return Err(format!("`{whole}` has an empty condition"));
    }
    const OPS: [(&str, Op); 6] = [
        ("==", Op::Eq),
        ("!=", Op::Ne),
        ("<=", Op::Le),
        (">=", Op::Ge),
        ("<", Op::Lt),
        (">", Op::Gt),
    ];
    for (s, op) in OPS {
        if let Some((l, r)) = part.split_once(s) {
            let signal = l.trim();
            if signal.is_empty() || r.contains(['=', '<', '>', '!']) {
                break;
            }
            return Ok(Cmp {
                signal: signal.to_string(),
                op,
                value: parse_number(r)?,
            });
        }
    }
    if part.contains(['=', '<', '>', '!', ' ', '(', ')']) {
        return Err(format!(
            "can't read `{part}`; write conditions like `top.err==1 && top.count>=8`"
        ));
    }
    Ok(Cmp {
        signal: part.to_string(),
        op: Op::Ne,
        value: 0,
    })
}

impl Expr {
    pub fn signals(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .any_of
            .iter()
            .flatten()
            .map(|c| c.signal.clone())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn rename(&mut self, f: impl Fn(&str) -> String) {
        for c in self.any_of.iter_mut().flatten() {
            c.signal = f(&c.signal);
        }
    }

    /// Evaluate with `value(signal)`: the signal's value as a number, or
    /// `None` when it is unknown.
    pub fn eval(&self, value: &dyn Fn(&str) -> Option<u128>) -> bool {
        self.any_of
            .iter()
            .any(|all| all.iter().all(|c| c.holds(value(&c.signal))))
    }

    /// The text form, as `parse_expr` reads it.
    pub fn to_text(&self) -> String {
        self.any_of
            .iter()
            .map(|all| {
                all.iter()
                    .map(|c| format!("{}{}{}", c.signal, c.op.text(), c.value))
                    .collect::<Vec<_>>()
                    .join(" && ")
            })
            .collect::<Vec<_>>()
            .join(" || ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(parse_number("8'h2A"), Ok(42));
        assert_eq!(parse_number("'d42"), Ok(42));
        assert_eq!(parse_number("0b1_01"), Ok(5));
        assert_eq!(parse_number("0x10"), Ok(16));
        assert_eq!(parse_number("7"), Ok(7));
        assert!(parse_number("8'q1").is_err());
        assert!(parse_number("").is_err());
    }

    #[test]
    fn conditions() {
        let e = parse_expr("a==3 && b || c >= 0x2").unwrap();
        assert_eq!(e.any_of.len(), 2);
        assert_eq!(e.any_of[0][1].op, Op::Ne);
        assert_eq!(e.signals(), ["a", "b", "c"]);
        assert_eq!(e.to_text(), "a==3 && b!=0 || c>=2");
        assert_eq!(parse_expr(&e.to_text()), Ok(e.clone()));
        assert!(parse_expr("a = 3").is_err());
        assert!(parse_expr("a== ").is_err());
        assert!(parse_expr("a && ").is_err());

        let v = |a: Option<u128>, b: u128| {
            move |s: &str| match s {
                "a" => a,
                "b" => Some(b),
                _ => Some(0),
            }
        };
        assert!(e.eval(&v(Some(3), 1)));
        assert!(!e.eval(&v(Some(3), 0)));
        // unknown values never match, even for !=
        assert!(!parse_expr("a!=1").unwrap().eval(&v(None, 0)));
    }
}
