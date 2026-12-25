//! Read module ports and parameters from Verilog/SystemVerilog sources,
//! without `syn` and without panicking. Used by `rsvsim ports` and, later, by
//! `rsvsim-toolchain` to drive models from the CLI.
//!
//! sv-parser parses the file and finds module, parameter and port
//! declaration nodes. This crate then reads each declaration's source text
//! (directions, types, packed dimensions) and evaluates the widths, using the
//! module's parameter defaults or `-G name=value` overrides.
//!
//! Supported: ANSI (`module m(input logic [W-1:0] a, ...)`) and non-ANSI
//! (`module m(a); input [7:0] a;`) ports; `logic/bit/reg/wire/...`,
//! `integer/int/shortint/longint/byte/time`; multiple packed dimensions
//! (flattened); parameters with `+ - * / % ** << >> ?:` and `$clog2`. Ports
//! whose width can't be worked out (user types, interfaces) are listed with a
//! note instead of failing.

mod expr;
mod lex;

/// JSON can't hold integers wider than 64 bits; write those as strings.
mod json_num {
    use serde::Serializer;

    pub fn opt_i128<S: Serializer>(
        v: &Option<i128>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            None => s.serialize_none(),
            Some(x) => match i64::try_from(*x) {
                Ok(small) => s.serialize_i64(small),
                Err(_) => s.serialize_str(&x.to_string()),
            },
        }
    }

    pub fn opt_u128<S: Serializer>(
        v: &Option<u128>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            None => s.serialize_none(),
            Some(x) => match u64::try_from(*x) {
                Ok(small) => s.serialize_u64(small),
                Err(_) => s.serialize_str(&x.to_string()),
            },
        }
    }
}

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    path::{Path, PathBuf},
};

use serde::Serialize;
use sv_parser::{self as sv, RefNode, unwrap_node};

pub use expr::parse_number;
use lex::{Tok, tokenize};

/// Options for [`parse_file`].
#[derive(Clone, Debug, Default)]
pub struct ParseOptions {
    /// Folders searched for `` `include `` files.
    pub include_dirs: Vec<PathBuf>,
    /// `` `define``s: name and optional value (like `+define+NAME=VALUE`).
    pub defines: Vec<(String, Option<String>)>,
    /// Parameter overrides (like Verilator's `-G NAME=VALUE`).
    pub params: BTreeMap<String, i128>,
}

/// A port direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Input,
    Output,
    Inout,
    Ref,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Direction::Input => "input",
            Direction::Output => "output",
            Direction::Inout => "inout",
            Direction::Ref => "ref",
        })
    }
}

/// One module port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Port {
    pub name: String,
    /// `None` only for interface ports.
    pub direction: Option<Direction>,
    /// The declared type, for example `logic [7:0]` or `my_pkg::word_t`.
    pub data_type: String,
    /// Most significant bit, if known (flattened for multiple dimensions).
    #[serde(serialize_with = "json_num::opt_i128")]
    pub msb: Option<i128>,
    /// Least significant bit, if known.
    #[serde(serialize_with = "json_num::opt_i128")]
    pub lsb: Option<i128>,
    /// Width in bits, if known.
    #[serde(serialize_with = "json_num::opt_u128")]
    pub width: Option<u128>,
    /// Unpacked dimensions after the name (`[4]`, `[0:3]`), if any.
    pub unpacked: Option<String>,
    /// Why the width is missing or approximate, if it is.
    pub note: Option<String>,
}

/// One parameter or localparam with its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Parameter {
    pub name: String,
    /// The value used for widths: the override, or the evaluated default.
    #[serde(serialize_with = "json_num::opt_i128")]
    pub value: Option<i128>,
    /// The default value as written.
    pub default: String,
    /// True when `-G` overrode the default.
    pub overridden: bool,
    /// Why the value couldn't be evaluated, if it couldn't.
    pub note: Option<String>,
}

/// One module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Module {
    pub name: String,
    /// `ansi` (ports declared in the header) or `non-ansi`.
    pub style: &'static str,
    pub parameters: Vec<Parameter>,
    pub ports: Vec<Port>,
}

/// A parse or lookup error, with the file and (when known) line and column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

impl Error {
    fn msg(message: impl Into<String>) -> Self {
        Error {
            message: message.into(),
            file: None,
            line: None,
            column: None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line, self.column) {
            (Some(file), Some(l), Some(c)) => {
                write!(f, "{}:{l}:{c}: {}", file.display(), self.message)
            }
            (Some(file), _, _) => {
                write!(f, "{}: {}", file.display(), self.message)
            }
            _ => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Error {}

/// The stack for parsing: sv-parser recurses once per nesting level, and very
/// deep expressions (thousands of nested `?:` or `||`) overflow the default
/// 8 MB main-thread stack.
const PARSE_STACK_BYTES: usize = 512 * 1024 * 1024;

/// Parse `path` and return every module in it, in source order.
pub fn parse_file(
    path: &Path,
    opts: &ParseOptions,
) -> Result<Vec<Module>, Error> {
    let path = path.to_path_buf();
    let opts = opts.clone();
    std::thread::Builder::new()
        .name("rsvsim-hdl-parse".into())
        .stack_size(PARSE_STACK_BYTES)
        .spawn(move || parse_file_inner(&path, &opts))
        .map_err(|e| Error::msg(format!("can't start the parser thread: {e}")))?
        .join()
        .unwrap_or_else(|_| Err(Error::msg("the parser crashed on this file")))
}

fn parse_file_inner(
    path: &Path,
    opts: &ParseOptions,
) -> Result<Vec<Module>, Error> {
    let mut defines: HashMap<String, Option<sv::Define>> = HashMap::new();
    for (name, value) in &opts.defines {
        let text = value.as_ref().map(|v| sv::DefineText::new(v.clone(), None));
        defines.insert(
            name.clone(),
            Some(sv::Define::new(name.clone(), vec![], text)),
        );
    }
    let (ast, _) =
        sv::parse_sv(path, &defines, &opts.include_dirs, false, false)
            .map_err(|e| convert_parse_error(e, path))?;

    let mut modules = Vec::new();
    for node in &ast {
        let (style, module_node) = match node {
            RefNode::ModuleDeclarationAnsi(_) => ("ansi", node),
            RefNode::ModuleDeclarationNonansi(_) => ("non-ansi", node),
            _ => continue,
        };
        modules.push(read_module(&ast, module_node, style, opts)?);
    }
    Ok(modules)
}

/// Pick the module: `top` if given, otherwise the only module in the file.
pub fn select_module<'a>(
    modules: &'a [Module],
    top: Option<&str>,
) -> Result<&'a Module, Error> {
    let names = || {
        modules
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match top {
        Some(top) => modules.iter().find(|m| m.name == top).ok_or_else(|| {
            if modules.is_empty() {
                Error::msg(format!(
                    "module `{top}` not found: the file declares no modules"
                ))
            } else {
                Error::msg(format!(
                    "module `{top}` not found; the file declares: {}",
                    names()
                ))
            }
        }),
        None => match modules {
            [] => Err(Error::msg("the file declares no modules")),
            [only] => Ok(only),
            _ => Err(Error::msg(format!(
                "the file declares {} modules ({}); choose one with --top",
                modules.len(),
                names()
            ))),
        },
    }
}

fn convert_parse_error(e: sv::Error, path: &Path) -> Error {
    let located = |what: &str, loc: Option<(PathBuf, usize)>| {
        let mut err = Error::msg(format!("{what} error"));
        match loc {
            Some((file, offset)) => {
                if let Ok(text) = std::fs::read_to_string(&file) {
                    let (l, c) = line_col(&text, offset);
                    err.line = Some(l);
                    err.column = Some(c);
                }
                err.file = Some(file);
            }
            None => err.file = Some(path.to_path_buf()),
        }
        err
    };
    match e {
        sv::Error::Parse(loc) => located("syntax", loc),
        sv::Error::Preprocess(loc) => located("preprocessor", loc),
        sv::Error::File { path: p, source } => Error {
            message: format!("can't read file: {source}"),
            file: Some(p),
            line: None,
            column: None,
        },
        sv::Error::Include { source } => {
            let mut err = convert_parse_error(*source, path);
            err.message = format!("in an `include: {}", err.message);
            err
        }
        other => Error {
            message: other.to_string(),
            file: Some(path.to_path_buf()),
            line: None,
            column: None,
        },
    }
}

/// 1-based line and column of a byte offset.
fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

fn node_text<'a>(ast: &'a sv::SyntaxTree, node: RefNode<'a>) -> String {
    ast.get_str_trim(sv::RefNodes(vec![node]))
        .unwrap_or_default()
        .to_string()
}

fn identifier(ast: &sv::SyntaxTree, node: RefNode) -> Option<String> {
    let id = unwrap_node!(node, SimpleIdentifier, EscapedIdentifier)?;
    let text = node_text(ast, id);
    Some(text.strip_prefix('\\').map(str::to_string).unwrap_or(text))
}

fn read_module(
    ast: &sv::SyntaxTree,
    module: RefNode,
    style: &'static str,
    opts: &ParseOptions,
) -> Result<Module, Error> {
    let name = unwrap_node!(module.clone(), ModuleIdentifier)
        .and_then(|id| identifier(ast, id))
        .unwrap_or_default();

    let mut parameters = Vec::new();
    let mut values = expr::Params::new();
    let mut port_texts = Vec::new();
    for node in module {
        match node {
            RefNode::ParamAssignment(p) => {
                let param = read_parameter(
                    &node_text(ast, RefNode::ParamAssignment(p)),
                    &values,
                    opts,
                );
                if let Some(v) = param.value {
                    values.insert(param.name.clone(), v);
                }
                parameters.push(param);
            }
            RefNode::AnsiPortDeclaration(p) => {
                port_texts
                    .push(node_text(ast, RefNode::AnsiPortDeclaration(p)));
            }
            RefNode::PortDeclaration(p) => {
                port_texts.push(node_text(ast, RefNode::PortDeclaration(p)));
            }
            _ => {}
        }
    }

    let mut ports = Vec::new();
    let mut prev: Option<Inherited> = None;
    for text in &port_texts {
        let decl =
            parse_declaration(text, &values, prev.as_ref()).map_err(|e| {
                Error::msg(format!(
                    "module `{name}`: port `{}`: {e}",
                    text.trim()
                ))
            })?;
        prev = Some(decl.inherited.clone());
        ports.extend(decl.ports);
    }

    Ok(Module {
        name,
        style,
        parameters,
        ports,
    })
}

fn read_parameter(
    text: &str,
    known: &expr::Params,
    opts: &ParseOptions,
) -> Parameter {
    let (lhs, default) = match text.split_once('=') {
        Some((l, r)) => (l.trim(), r.trim().to_string()),
        None => (text.trim(), String::new()),
    };
    let name = lhs
        .split(['[', ' '])
        .next()
        .unwrap_or(lhs)
        .trim()
        .to_string();
    if let Some(v) = opts.params.get(&name) {
        return Parameter {
            name,
            value: Some(*v),
            default,
            overridden: true,
            note: None,
        };
    }
    let result = if default.is_empty() {
        Err("no default value".to_string())
    } else {
        tokenize(&default).and_then(|t| expr::eval(&t, known))
    };
    match result {
        Ok(v) => Parameter {
            name,
            value: Some(v),
            default,
            overridden: false,
            note: None,
        },
        Err(e) => Parameter {
            name,
            value: None,
            default,
            overridden: false,
            note: Some(e),
        },
    }
}

/// What an ANSI port without its own direction or type takes from the
/// previous one.
#[derive(Clone, Debug)]
struct Inherited {
    direction: Option<Direction>,
    type_words: Vec<String>,
    dims: Vec<(i128, i128)>,
}

struct Declaration {
    ports: Vec<Port>,
    inherited: Inherited,
}

const NET_VAR_WORDS: &[&str] = &[
    "wire",
    "reg",
    "logic",
    "bit",
    "var",
    "signed",
    "unsigned",
    "tri",
    "tri0",
    "tri1",
    "triand",
    "trior",
    "trireg",
    "wand",
    "wor",
    "supply0",
    "supply1",
    "uwire",
    "interconnect",
];

fn atom_width(word: &str) -> Option<u128> {
    Some(match word {
        "integer" | "int" => 32,
        "shortint" => 16,
        "longint" | "time" => 64,
        "byte" => 8,
        _ => return None,
    })
}

fn parse_declaration(
    text: &str,
    params: &expr::Params,
    prev: Option<&Inherited>,
) -> Result<Declaration, String> {
    let toks = tokenize(text)?;
    let mut i = 0;

    let direction = match toks.first() {
        Some(Tok::Ident(w)) => match w.as_str() {
            "input" => Some(Direction::Input),
            "output" => Some(Direction::Output),
            "inout" => Some(Direction::Inout),
            "ref" => Some(Direction::Ref),
            _ => None,
        },
        _ => None,
    };
    if direction.is_some() {
        i += 1;
    }

    // type words, an atom type, or a user/interface type
    let mut type_words: Vec<String> = Vec::new();
    let mut atom: Option<u128> = None;
    let mut user_type: Option<String> = None;
    let mut interface: Option<String> = None;
    while let Some(Tok::Ident(w)) = toks.get(i) {
        if NET_VAR_WORDS.contains(&w.as_str()) {
            type_words.push(w.clone());
            i += 1;
        } else if let Some(width) = atom_width(w) {
            atom = Some(width);
            type_words.push(w.clone());
            i += 1;
        } else {
            // Is this identifier the port name, or a type before the name?
            let mut j = i + 1;
            let mut scoped = w.clone();
            while matches!(toks.get(j), Some(Tok::Punct("::"))) {
                if let Some(Tok::Ident(n)) = toks.get(j + 1) {
                    scoped = format!("{scoped}::{n}");
                    j += 2;
                } else {
                    break;
                }
            }
            if matches!(toks.get(j), Some(Tok::Punct(".")))
                && let Some(Tok::Ident(mp)) = toks.get(j + 1)
            {
                interface = Some(format!("{scoped}.{mp}"));
                i = j + 2;
                break;
            }
            let mut k = j;
            while matches!(toks.get(k), Some(Tok::Punct("["))) {
                k = skip_brackets(&toks, k)?;
            }
            if matches!(toks.get(k), Some(Tok::Ident(_))) {
                user_type = Some(scoped);
                i = j;
            }
            break;
        }
    }

    // packed dimensions
    let mut dims = Vec::new();
    while matches!(toks.get(i), Some(Tok::Punct("["))) {
        let end = skip_brackets(&toks, i)?;
        dims.push(eval_dimension(&toks[i + 1..end - 1], params)?);
        i = end;
    }

    // Inherit from the previous ANSI port when this one omits direction/type.
    let explicit_type =
        !type_words.is_empty() || !dims.is_empty() || user_type.is_some();
    let (direction, type_words, dims) = match (direction, prev) {
        (None, Some(p)) if interface.is_none() => {
            if explicit_type {
                (p.direction, type_words, dims)
            } else {
                (p.direction, p.type_words.clone(), p.dims.clone())
            }
        }
        (d, Some(p))
            if !explicit_type && d == p.direction && interface.is_none() =>
        {
            // same direction, no type: in Verilog this keeps the default type
            (d, type_words, dims)
        }
        (d, _) => (d, type_words, dims),
    };
    let atom = atom.or_else(|| type_words.iter().find_map(|w| atom_width(w)));

    let mut ports = Vec::new();
    while let Some(Tok::Ident(n)) = toks.get(i) {
        let name = n.strip_prefix('\\').unwrap_or(n).to_string();
        i += 1;
        let start_unpacked = i;
        while matches!(toks.get(i), Some(Tok::Punct("["))) {
            i = skip_brackets(&toks, i)?;
        }
        let unpacked =
            (i > start_unpacked).then(|| render(&toks[start_unpacked..i]));
        // skip a default value
        if matches!(toks.get(i), Some(Tok::Punct("="))) {
            let mut depth = 0i32;
            while let Some(t) = toks.get(i) {
                match t {
                    Tok::Punct("(" | "[" | "{") => depth += 1,
                    Tok::Punct(")" | "]" | "}") => depth -= 1,
                    Tok::Punct(",") if depth == 0 => break,
                    _ => {}
                }
                i += 1;
            }
        }

        let mut port = Port {
            name,
            direction,
            data_type: String::new(),
            msb: None,
            lsb: None,
            width: None,
            unpacked,
            note: None,
        };
        if let Some(intf) = &interface {
            port.data_type = intf.clone();
            port.note = Some("interface port: width not applicable".into());
        } else if let Some(t) = &user_type {
            port.data_type = format!("{t}{}", render_dims(&dims));
            port.note =
                Some(format!("user-defined type `{t}`: width not known"));
        } else {
            let base = atom.unwrap_or(1);
            let mut width = base;
            for (msb, lsb) in &dims {
                width = width
                    .checked_mul(msb.abs_diff(*lsb) + 1)
                    .ok_or("width overflow")?;
            }
            let (msb, lsb) = match (dims.as_slice(), atom) {
                ([(m, l)], None) => (*m, *l),
                ([], _) => (width as i128 - 1, 0),
                _ => {
                    port.note = Some("multiple dimensions: flattened".into());
                    (width as i128 - 1, 0)
                }
            };
            let words = if type_words.is_empty() {
                "wire".to_string()
            } else {
                type_words.join(" ")
            };
            port.data_type = format!("{words}{}", render_dims(&dims));
            port.msb = Some(msb);
            port.lsb = Some(lsb);
            port.width = Some(width);
        }
        ports.push(port);

        match toks.get(i) {
            Some(Tok::Punct(",")) => i += 1,
            _ => break,
        }
    }

    if ports.is_empty() {
        return Err("no port name found".into());
    }
    Ok(Declaration {
        ports,
        inherited: Inherited {
            direction,
            type_words,
            dims,
        },
    })
}

/// Index just past the `]` matching the `[` at `start`.
fn skip_brackets(toks: &[Tok], start: usize) -> Result<usize, String> {
    let mut depth = 0;
    for (k, t) in toks.iter().enumerate().skip(start) {
        match t {
            Tok::Punct("[") => depth += 1,
            Tok::Punct("]") => {
                depth -= 1;
                if depth == 0 {
                    return Ok(k + 1);
                }
            }
            _ => {}
        }
    }
    Err("unbalanced `[`".into())
}

fn eval_dimension(
    inner: &[Tok],
    params: &expr::Params,
) -> Result<(i128, i128), String> {
    let mut depth = 0;
    let colon = inner.iter().position(|t| match t {
        Tok::Punct("(" | "[" | "{") => {
            depth += 1;
            false
        }
        Tok::Punct(")" | "]" | "}") => {
            depth -= 1;
            false
        }
        Tok::Punct(":") => depth == 0,
        _ => false,
    });
    match colon {
        Some(c) => Ok((
            expr::eval(&inner[..c], params)?,
            expr::eval(&inner[c + 1..], params)?,
        )),
        None => {
            let n = expr::eval(inner, params)?;
            if n <= 0 {
                return Err(format!("dimension size {n} must be positive"));
            }
            Ok((n - 1, 0))
        }
    }
}

fn render_dims(dims: &[(i128, i128)]) -> String {
    dims.iter()
        .map(|(m, l)| format!(" [{m}:{l}]"))
        .collect::<String>()
}

fn render(toks: &[Tok]) -> String {
    let mut s = String::new();
    for t in toks {
        match t {
            Tok::Ident(x) | Tok::SysIdent(x) | Tok::Number(x) => s.push_str(x),
            Tok::Punct(p) => s.push_str(p),
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(text: &str) -> Vec<Port> {
        let mut p = expr::Params::new();
        p.insert("W".into(), 8);
        parse_declaration(text, &p, None).unwrap().ports
    }

    #[test]
    fn simple_declarations() {
        let p = decl("input logic [W-1:0] data");
        assert_eq!(
            (p[0].msb, p[0].lsb, p[0].width),
            (Some(7), Some(0), Some(8))
        );
        assert_eq!(p[0].data_type, "logic [7:0]");
        let p = decl("output reg q");
        assert_eq!(p[0].width, Some(1));
        let p = decl("input [0:3] a, b");
        assert_eq!(p.len(), 2);
        assert_eq!(
            (p[1].msb, p[1].lsb, p[1].width),
            (Some(0), Some(3), Some(4))
        );
        let p = decl("input int count");
        assert_eq!((p[0].msb, p[0].width), (Some(31), Some(32)));
    }

    #[test]
    fn hard_cases_give_notes_not_errors() {
        let p = decl("input logic [3:0][7:0] bytes");
        assert_eq!(p[0].width, Some(32));
        assert!(p[0].note.as_deref().unwrap().contains("flattened"));
        let p = decl("input my_pkg::word_t w");
        assert_eq!(p[0].width, None);
        assert_eq!(p[0].data_type, "my_pkg::word_t");
        let p = decl("axi_if.master bus");
        assert_eq!(p[0].direction, None);
        assert_eq!(p[0].data_type, "axi_if.master");
        let p = decl("input logic mem [4]");
        assert_eq!(p[0].unpacked.as_deref(), Some("[4]"));
    }

    #[test]
    fn line_and_column() {
        assert_eq!(line_col("ab\ncd\nef", 4), (2, 2));
        assert_eq!(line_col("x", 0), (1, 1));
    }
}
