//! Evaluate constant integer expressions in packed dimensions and parameter
//! values: numbers, parameters, `+ - * / % ** << >>`, unary `- + ~ !`,
//! parentheses, the ternary `?:`, comparisons and `$clog2`.

use std::collections::BTreeMap;

use crate::lex::Tok;

pub type Params = BTreeMap<String, i128>;

/// Evaluate a whole token slice as one expression.
pub fn eval(toks: &[Tok], params: &Params) -> Result<i128, String> {
    let mut p = Parser {
        toks,
        pos: 0,
        params,
    };
    let v = p.ternary()?;
    if p.pos != toks.len() {
        return Err(format!(
            "unexpected `{}` in constant expression",
            show(&toks[p.pos])
        ));
    }
    Ok(v)
}

/// Parse a number literal: `32`, `8'hFF`, `'b1010`, `4'sd3`, `1_000`.
pub fn parse_number(text: &str) -> Result<i128, String> {
    let clean: String = text
        .chars()
        .filter(|c| *c != '_' && !c.is_whitespace())
        .collect();
    if clean.contains('.') {
        return Err(format!("real number `{text}` is not a valid width"));
    }
    let digits_and_radix = match clean.find('\'') {
        None => (clean.as_str(), 10),
        Some(q) => {
            let rest = clean[q + 1..].trim_start_matches(['s', 'S']);
            let (base, digits) = rest.split_at(rest.len().min(1));
            let radix = match base {
                "h" | "H" => 16,
                "d" | "D" => 10,
                "b" | "B" => 2,
                "o" | "O" => 8,
                _ => return Err(format!("bad number `{text}`")),
            };
            (digits, radix)
        }
    };
    let (digits, radix) = digits_and_radix;
    if digits
        .chars()
        .any(|c| matches!(c, 'x' | 'X' | 'z' | 'Z' | '?'))
    {
        return Err(format!("number `{text}` has x/z bits"));
    }
    i128::from_str_radix(digits, radix)
        .map_err(|_| format!("bad number `{text}`"))
}

struct Parser<'a> {
    toks: &'a [Tok],
    pos: usize,
    params: &'a Params,
}

fn show(t: &Tok) -> String {
    match t {
        Tok::Ident(s) | Tok::SysIdent(s) | Tok::Number(s) => s.clone(),
        Tok::Punct(p) => (*p).to_string(),
    }
}

impl Parser<'_> {
    fn peek_punct(&self, p: &str) -> bool {
        matches!(self.toks.get(self.pos), Some(Tok::Punct(q)) if *q == p)
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.peek_punct(p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, p: &str) -> Result<(), String> {
        if self.eat(p) {
            Ok(())
        } else {
            Err(format!("expected `{p}` in constant expression"))
        }
    }

    fn ternary(&mut self) -> Result<i128, String> {
        let cond = self.compare()?;
        if self.eat("?") {
            let a = self.ternary()?;
            self.expect(":")?;
            let b = self.ternary()?;
            Ok(if cond != 0 { a } else { b })
        } else {
            Ok(cond)
        }
    }

    fn compare(&mut self) -> Result<i128, String> {
        let mut v = self.shift()?;
        loop {
            // `<`/`>` followed by `=`, and `==`/`!=`, arrive as two tokens
            let op =
                match (self.toks.get(self.pos), self.toks.get(self.pos + 1)) {
                    (Some(Tok::Punct("<")), Some(Tok::Punct("="))) => "<=",
                    (Some(Tok::Punct(">")), Some(Tok::Punct("="))) => ">=",
                    (Some(Tok::Punct("=")), Some(Tok::Punct("="))) => "==",
                    (Some(Tok::Punct("!")), Some(Tok::Punct("="))) => "!=",
                    (Some(Tok::Punct("<")), _) => "<",
                    (Some(Tok::Punct(">")), _) => ">",
                    _ => return Ok(v),
                };
            self.pos += if op.len() == 2 { 2 } else { 1 };
            let r = self.shift()?;
            v = i128::from(match op {
                "<=" => v <= r,
                ">=" => v >= r,
                "==" => v == r,
                "!=" => v != r,
                "<" => v < r,
                _ => v > r,
            });
        }
    }

    fn shift(&mut self) -> Result<i128, String> {
        let mut v = self.additive()?;
        loop {
            if self.eat("<<") || self.eat("<<<") {
                let r = self.additive()?;
                v = v
                    .checked_shl(u32::try_from(r).map_err(|_| "bad shift")?)
                    .ok_or("shift overflow")?;
            } else if self.eat(">>") || self.eat(">>>") {
                let r = self.additive()?;
                v = v
                    .checked_shr(u32::try_from(r).map_err(|_| "bad shift")?)
                    .ok_or("shift overflow")?;
            } else {
                return Ok(v);
            }
        }
    }

    fn additive(&mut self) -> Result<i128, String> {
        let mut v = self.term()?;
        loop {
            if self.eat("+") {
                v = v.checked_add(self.term()?).ok_or("overflow")?;
            } else if self.eat("-") {
                v = v.checked_sub(self.term()?).ok_or("overflow")?;
            } else {
                return Ok(v);
            }
        }
    }

    fn term(&mut self) -> Result<i128, String> {
        let mut v = self.power()?;
        loop {
            if self.eat("*") {
                v = v.checked_mul(self.power()?).ok_or("overflow")?;
            } else if self.eat("/") {
                let r = self.power()?;
                v = v.checked_div(r).ok_or("division by zero")?;
            } else if self.eat("%") {
                let r = self.power()?;
                v = v.checked_rem(r).ok_or("division by zero")?;
            } else {
                return Ok(v);
            }
        }
    }

    fn power(&mut self) -> Result<i128, String> {
        let base = self.unary()?;
        if self.eat("**") {
            let exp = self.power()?;
            let exp = u32::try_from(exp).map_err(|_| "bad exponent")?;
            return base.checked_pow(exp).ok_or_else(|| "overflow".into());
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<i128, String> {
        if self.eat("-") {
            return Ok(-self.unary()?);
        }
        if self.eat("+") {
            return self.unary();
        }
        if self.eat("!") {
            return Ok(i128::from(self.unary()? == 0));
        }
        if self.eat("~") {
            return Ok(!self.unary()?);
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<i128, String> {
        let tok = self
            .toks
            .get(self.pos)
            .ok_or("constant expression ends early")?
            .clone();
        self.pos += 1;
        match tok {
            Tok::Number(n) => parse_number(&n),
            Tok::Punct("(") => {
                let v = self.ternary()?;
                self.expect(")")?;
                Ok(v)
            }
            Tok::Ident(name) => {
                // package-scoped names (pkg::NAME) use the last part
                let mut name = name;
                while self.eat("::") {
                    match self.toks.get(self.pos) {
                        Some(Tok::Ident(n)) => {
                            name = n.clone();
                            self.pos += 1;
                        }
                        _ => return Err("bad scoped name".into()),
                    }
                }
                self.params.get(&name).copied().ok_or_else(|| {
                    format!("unknown parameter `{name}` (set it with -G {name}=<value>)")
                })
            }
            Tok::SysIdent(f) if f == "$clog2" => {
                self.expect("(")?;
                let v = self.ternary()?;
                self.expect(")")?;
                Ok(clog2(v))
            }
            Tok::SysIdent(f) => {
                Err(format!("system function `{f}` is not supported here"))
            }
            other => Err(format!(
                "unexpected `{}` in constant expression",
                show(&other)
            )),
        }
    }
}

/// `$clog2`: ceiling of log2, with `$clog2(0) = 0` and `$clog2(1) = 0`.
fn clog2(v: i128) -> i128 {
    if v <= 1 {
        return 0;
    }
    let mut n = 0;
    let mut x = v - 1;
    while x > 0 {
        x >>= 1;
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lex::tokenize;

    fn ev(s: &str) -> Result<i128, String> {
        let mut p = Params::new();
        p.insert("W".into(), 8);
        p.insert("DEPTH".into(), 16);
        eval(&tokenize(s).unwrap(), &p)
    }

    #[test]
    fn arithmetic() {
        assert_eq!(ev("W-1"), Ok(7));
        assert_eq!(ev("2*W+1"), Ok(17));
        assert_eq!(ev("(W+2)/2"), Ok(5));
        assert_eq!(ev("2**4-1"), Ok(15));
        assert_eq!(ev("1<<3"), Ok(8));
        assert_eq!(ev("-1+W"), Ok(7));
        assert_eq!(ev("W > 4 ? 1 : 0"), Ok(1));
        assert_eq!(ev("W == 8"), Ok(1));
    }

    #[test]
    fn numbers() {
        assert_eq!(ev("8'hFF"), Ok(255));
        assert_eq!(ev("'b1010"), Ok(10));
        assert_eq!(ev("32'd1_000"), Ok(1000));
        assert_eq!(ev("4'sd 3"), Ok(3));
        assert!(ev("4'bx1").is_err());
        assert!(ev("1.5").is_err());
    }

    #[test]
    fn clog2_and_params() {
        assert_eq!(ev("$clog2(DEPTH)"), Ok(4));
        assert_eq!(ev("$clog2(17)"), Ok(5));
        assert_eq!(ev("$clog2(1)"), Ok(0));
        let e = ev("N-1").unwrap_err();
        assert!(e.contains("unknown parameter `N`"), "{e}");
    }

    #[test]
    fn errors_not_panics() {
        assert!(ev("W/0").is_err());
        assert!(ev("(W").is_err());
        assert!(ev("$bits(W)").is_err());
        assert!(ev("2**200").is_err());
    }
}
