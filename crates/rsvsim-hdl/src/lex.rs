//! A small tokenizer for the declaration text that sv-parser locates: port
//! declarations, packed dimensions and parameter expressions. sv-parser does
//! the real parsing and finds the nodes. This only splits their source text.

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    /// An identifier or keyword. Escaped identifiers keep their leading `\`.
    Ident(String),
    /// A system function name such as `$clog2`.
    SysIdent(String),
    /// A number literal, as written (for example `8'hFF`, `32`, `'b1`).
    Number(String),
    /// Punctuation and operators.
    Punct(&'static str),
}

const PUNCTS: &[&str] = &[
    "<<<", ">>>", "**", "<<", ">>", "::", "[", "]", "(", ")", "{", "}", ":",
    ",", ";", "=", "+", "-", "*", "/", "%", "~", "!", "&", "|", "^", ".", "#",
    "?", "<", ">", "'",
];

/// Split `text` into tokens, skipping whitespace and comments.
pub fn tokenize(text: &str) -> Result<Vec<Tok>, String> {
    let bytes = text.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if text[i..].starts_with("//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if text[i..].starts_with("/*") {
            match text[i + 2..].find("*/") {
                Some(end) => i += 2 + end + 2,
                None => return Err("unterminated /* comment".into()),
            }
        } else if c == b'(' && text[i..].starts_with("(*") {
            // attribute instance (* ... *): skip
            match text[i + 2..].find("*)") {
                Some(end) => i += 2 + end + 2,
                None => return Err("unterminated (* attribute".into()),
            }
        } else if c == b'\\' {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            toks.push(Tok::Ident(text[start..i].to_string()));
        } else if c == b'$' {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            toks.push(Tok::SysIdent(text[start..i].to_string()));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            toks.push(Tok::Ident(text[start..i].to_string()));
        } else if c.is_ascii_digit() || is_based_start(&text[i..]) {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit() || bytes[i] == b'_')
            {
                i += 1;
            }
            // optional base: 'h, 'sd, 'b, ...
            if i < bytes.len() && bytes[i] == b'\'' {
                let mut j = i + 1;
                if j < bytes.len() && matches!(bytes[j], b's' | b'S') {
                    j += 1;
                }
                if j < bytes.len()
                    && matches!(
                        bytes[j],
                        b'h' | b'H' | b'd' | b'D' | b'b' | b'B' | b'o' | b'O'
                    )
                {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    while j < bytes.len()
                        && (bytes[j].is_ascii_alphanumeric()
                            || bytes[j] == b'_'
                            || bytes[j] == b'?')
                    {
                        j += 1;
                    }
                    i = j;
                }
            } else if i < bytes.len() && bytes[i] == b'.' {
                // real number: keep it whole so it can be rejected clearly
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            toks.push(Tok::Number(text[start..i].to_string()));
        } else {
            match PUNCTS.iter().find(|p| text[i..].starts_with(**p)) {
                Some(p) => {
                    toks.push(Tok::Punct(p));
                    i += p.len();
                }
                None => {
                    let ch = text[i..].chars().next().unwrap_or('?');
                    return Err(format!("unexpected character `{ch}`"));
                }
            }
        }
    }
    Ok(toks)
}

fn is_ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// An unsized based literal such as `'hFF` or `'b1`.
fn is_based_start(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2
        && b[0] == b'\''
        && matches!(
            b[1],
            b'h' | b'H' | b'd' | b'D' | b'b' | b'B' | b'o' | b'O' | b's' | b'S'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_skip_comments() {
        let t =
            tokenize("input logic [W-1:0] /* data */ d, // tail\n").unwrap();
        assert_eq!(
            t,
            vec![
                Tok::Ident("input".into()),
                Tok::Ident("logic".into()),
                Tok::Punct("["),
                Tok::Ident("W".into()),
                Tok::Punct("-"),
                Tok::Number("1".into()),
                Tok::Punct(":"),
                Tok::Number("0".into()),
                Tok::Punct("]"),
                Tok::Ident("d".into()),
                Tok::Punct(","),
            ]
        );
    }

    #[test]
    fn based_numbers_and_sysfuncs() {
        let t = tokenize("8'hFF + 'b1 + $clog2(16) + 4'sd 3").unwrap();
        assert_eq!(t[0], Tok::Number("8'hFF".into()));
        assert_eq!(t[2], Tok::Number("'b1".into()));
        assert_eq!(t[4], Tok::SysIdent("$clog2".into()));
        assert_eq!(t.last(), Some(&Tok::Number("4'sd 3".into())));
    }
}
