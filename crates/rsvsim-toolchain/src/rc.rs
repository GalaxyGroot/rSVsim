//! `.rsvsimrc`: the user configuration file (plan section 2c).
//!
//! Settings are merged from several layers, later ones winning key by key:
//! detected values, `~/.rsvsimrc`, a project `.rsvsimrc` (the nearest one in
//! the current folder or a parent), environment variables, and command-line
//! flags. `RSVSIM_RC=<file>` replaces both rc files. Every value remembers
//! where it came from, for `rsvsim config show`.
//!
//! The file uses TOML syntax. Writing goes through `toml_edit`, so comments
//! and the user's layout are kept.

use std::{
    collections::BTreeMap,
    fmt, fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
use toml_edit::{DocumentMut, Item, Value as TomlValue};

/// The file name.
pub const RC_FILE_NAME: &str = ".rsvsimrc";
/// The environment variable that names an rc file to use instead.
pub const RC_ENV_VAR: &str = "RSVSIM_RC";

/// The kind of value a key holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Str,
    /// A path: `~` and `${VAR}` are expanded.
    Path,
    /// One of a fixed set of words.
    Choice(&'static [&'static str]),
    Int,
    Bool,
    StrList,
    PathList,
    Map,
}

/// One known key.
#[derive(Debug)]
pub struct KeySpec {
    pub key: &'static str,
    pub kind: Kind,
    pub help: &'static str,
}

/// Every key `.rsvsimrc` understands.
pub const KEYS: &[KeySpec] = &[
    KeySpec {
        key: "tools.cxx",
        kind: Kind::Path,
        help: "C++ compiler (clang++, g++, or cl.exe)",
    },
    KeySpec {
        key: "tools.cxx_kind",
        kind: Kind::Choice(&["apple-clang", "clang", "gcc", "msvc"]),
        help: "compiler family (detected if omitted)",
    },
    KeySpec {
        key: "tools.verilator",
        kind: Kind::Path,
        help: "verilator_bin (or verilator) executable",
    },
    KeySpec {
        key: "tools.verilator_root",
        kind: Kind::Path,
        help: "VERILATOR_ROOT (derived if omitted)",
    },
    KeySpec {
        key: "tools.docker",
        kind: Kind::Path,
        help: "docker executable",
    },
    KeySpec {
        key: "tools.wave_viewer",
        kind: Kind::Path,
        help: "another waveform viewer for `rsvsim wave` (default rsvsim-vision)",
    },
    KeySpec {
        key: "tools.ngspice",
        kind: Kind::Path,
        help: "ngspice executable for `rsvsim spice` (optional)",
    },
    KeySpec {
        key: "env.path_prepend",
        kind: Kind::PathList,
        help: "folders added in front of PATH for every tool",
    },
    KeySpec {
        key: "env.vars",
        kind: Kind::Map,
        help: "extra environment variables for the compiler and simulator",
    },
    KeySpec {
        key: "build.backend",
        kind: Kind::Choice(&["native", "docker"]),
        help: "where Verilator runs",
    },
    KeySpec {
        key: "build.jobs",
        kind: Kind::Int,
        help: "parallel compile jobs (0 = number of CPUs)",
    },
    KeySpec {
        key: "build.cxx_flags",
        kind: Kind::StrList,
        help: "added to every C++ compile",
    },
    KeySpec {
        key: "build.verilator_flags",
        kind: Kind::StrList,
        help: "added to every Verilator run",
    },
    KeySpec {
        key: "docker.image",
        kind: Kind::Str,
        help: "Docker image for --backend docker",
    },
    KeySpec {
        key: "docker.pdk",
        kind: Kind::Path,
        help: "folder with your PDKs, for `rsvsim spice --backend docker`",
    },
    KeySpec {
        key: "spice.backend",
        kind: Kind::Choice(&["native", "docker"]),
        help: "where `rsvsim spice` runs ngspice: native (default), or docker (docker.image)",
    },
    KeySpec {
        key: "msvc.vcvars",
        kind: Kind::Path,
        help: "vcvars64.bat of the MSVC install (Windows)",
    },
    KeySpec {
        key: "vision.theme",
        kind: Kind::Choice(&["light", "dark", "classic", "system"]),
        help: "rsvsim-vision colours (default light)",
    },
    KeySpec {
        key: "vision.icon",
        kind: Kind::Choice(&["indigo", "teal", "light"]),
        help: "rsvsim-vision icon colour (default indigo)",
    },
    KeySpec {
        key: "vision.names",
        kind: Kind::Int,
        help: "width of rsvsim-vision's name column (default 0: fits the names)",
    },
    KeySpec {
        key: "checked.cxx_version",
        kind: Kind::Str,
        help: "written by rsvsim setup",
    },
    KeySpec {
        key: "checked.cxx_coroutines",
        kind: Kind::Bool,
        help: "written by rsvsim setup",
    },
    KeySpec {
        key: "checked.cxx_coroutine_flags",
        kind: Kind::StrList,
        help: "written by rsvsim setup",
    },
    KeySpec {
        key: "checked.verilator_version",
        kind: Kind::Str,
        help: "written by rsvsim setup",
    },
    KeySpec {
        key: "checked.date",
        kind: Kind::Str,
        help: "written by rsvsim setup",
    },
];

/// Look up a key's spec.
pub fn spec(key: &str) -> Option<&'static KeySpec> {
    KEYS.iter().find(|k| k.key == key)
}

/// An example value for a key, as written in the file.
fn example(spec: &KeySpec) -> String {
    let os = |windows: &str, other: &str| {
        let p = if cfg!(windows) { windows } else { other };
        format!("\"{p}\"")
    };
    match spec.key {
        "tools.cxx" => os("C:/msys64/ucrt64/bin/g++.exe", "/usr/bin/g++"),
        "tools.verilator" => os(
            "C:/msys64/ucrt64/bin/verilator_bin.exe",
            "/usr/local/bin/verilator_bin",
        ),
        "tools.verilator_root" => os(
            "C:/msys64/ucrt64/share/verilator",
            "/usr/local/share/verilator",
        ),
        "tools.docker" => os(
            "C:/Program Files/Docker/Docker/resources/bin/docker.exe",
            "/usr/bin/docker",
        ),
        "tools.wave_viewer" => os("C:/tools/viewer.exe", "/usr/bin/viewer"),
        "tools.ngspice" => {
            os("C:/ngspice/bin/ngspice_con.exe", "/usr/bin/ngspice")
        }
        "docker.image" => "\"ghcr.io/galaxygroot/asic-tools\"".into(),
        "docker.pdk" => "\"~/pdk\"".into(),
        "msvc.vcvars" => "\"C:/path/to/vcvars64.bat\"".into(),
        "build.cxx_flags" => "[\"-O2\"]".into(),
        "build.verilator_flags" => "[\"-Wno-fatal\"]".into(),
        _ => match spec.kind {
            Kind::Str | Kind::Path => "\"\"".into(),
            Kind::Choice(words) => {
                format!("\"{}\"", words.first().unwrap_or(&""))
            }
            Kind::Int => "0".into(),
            Kind::Bool => "true".into(),
            Kind::StrList => "[]".into(),
            Kind::PathList => "[\"~/bin\"]".into(),
            Kind::Map => "{ NAME = \"value\" }".into(),
        },
    }
}

/// A `.rsvsimrc` for one project, with every setting commented out: it
/// changes nothing until a line is uncommented.
pub fn project_template() -> String {
    let mut out = String::from(
        "# rSVsim settings for this project only.\n\
         #\n\
         # Every line is off. Remove the # in front of a setting to use it\n\
         # here instead of the one in the .rsvsimrc of your home folder.\n\
         # `rsvsim config show` tells where each value comes from.\n\
         # In Windows paths write / or \\\\, not a single \\.\n\n\
         version = 1\n",
    );
    let mut table = "";
    for spec in KEYS {
        let Some((t, name)) = spec.key.split_once('.') else {
            continue;
        };
        if t == "checked" {
            continue; // rsvsim setup's own notes
        }
        if t != table {
            out.push_str(&format!("\n[{t}]\n"));
            table = t;
        }
        out.push_str(&format!("# {}", spec.help));
        if let Kind::Choice(words) = spec.kind {
            out.push_str(&format!(": {}", words.join(", ")));
        }
        out.push_str(&format!("\n#{name} = {}\n", example(spec)));
    }
    out
}

/// A setting value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<String>),
    Map(BTreeMap<String, String>),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Str(s) => f.write_str(s),
            Value::Int(i) => write!(f, "{i}"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::List(l) => write!(f, "[{}]", l.join(", ")),
            Value::Map(m) => {
                let parts: Vec<_> =
                    m.iter().map(|(k, v)| format!("{k}={v}")).collect();
                write!(f, "{{{}}}", parts.join(", "))
            }
        }
    }
}

/// Where a value came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "kebab-case")]
pub enum Source {
    Detected,
    UserRc(PathBuf),
    ProjectRc(PathBuf),
    /// The file named by `RSVSIM_RC`.
    EnvRc(PathBuf),
    /// An environment variable.
    Env(String),
    /// A command-line flag.
    Flag(String),
}

impl Source {
    /// A short name for tables; the file paths are listed separately.
    pub fn short(&self) -> String {
        match self {
            Source::Detected => "detected".into(),
            Source::UserRc(_) => "user rc".into(),
            Source::ProjectRc(_) => "project rc".into(),
            Source::EnvRc(_) => RC_ENV_VAR.into(),
            Source::Env(v) => format!("env {v}"),
            Source::Flag(f) => format!("flag {f}"),
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Detected => f.write_str("detected"),
            Source::UserRc(p) => write!(f, "user rc ({})", p.display()),
            Source::ProjectRc(p) => write!(f, "project rc ({})", p.display()),
            Source::EnvRc(p) => write!(f, "RSVSIM_RC ({})", p.display()),
            Source::Env(v) => write!(f, "environment ({v})"),
            Source::Flag(fl) => write!(f, "flag ({fl})"),
        }
    }
}

/// An error in an rc file, with the file and line when known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcError {
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
    pub message: String,
}

impl fmt::Display for RcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(p), Some(l)) => {
                write!(f, "{}:{l}: {}", p.display(), self.message)
            }
            (Some(p), None) => write!(f, "{}: {}", p.display(), self.message),
            _ => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for RcError {}

/// What [`Config::load`] needs to know, so tests can supply fake values.
pub struct LoadContext<'a> {
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// Command-line overrides: key, value, flag name.
    pub flags: Vec<(&'static str, Value, &'static str)>,
    /// Detected values (lowest precedence).
    pub detected: Vec<(&'static str, Value)>,
}

impl<'a> LoadContext<'a> {
    /// A context for the real process: current folder, home, environment.
    pub fn from_process(env: &'a dyn Fn(&str) -> Option<String>) -> Self {
        LoadContext {
            cwd: std::env::current_dir().unwrap_or_default(),
            home: crate::os::home_dir(),
            env,
            flags: Vec::new(),
            detected: Vec::new(),
        }
    }
}

/// The real process environment, for [`LoadContext::from_process`].
pub fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The merged settings.
#[derive(Debug, Default)]
pub struct Config {
    values: BTreeMap<&'static str, (Value, Source)>,
    /// The rc files that were read, in order.
    pub files: Vec<(PathBuf, Source)>,
    /// Non-fatal problems: unknown keys, missing `RSVSIM_RC` file.
    pub warnings: Vec<String>,
}

/// One row of `rsvsim config show`.
#[derive(Debug, Serialize)]
pub struct Entry<'a> {
    pub key: &'static str,
    pub value: &'a Value,
    pub source: &'a Source,
}

impl Config {
    /// Merge every layer.
    pub fn load(ctx: &LoadContext) -> Result<Self, RcError> {
        let mut cfg = Config::default();
        for (key, value) in &ctx.detected {
            cfg.values.insert(key, (value.clone(), Source::Detected));
        }

        for (path, source) in rc_files(ctx) {
            if !path.exists() {
                continue;
            }
            let text = fs::read_to_string(&path).map_err(|e| RcError {
                file: Some(path.clone()),
                line: None,
                message: format!("can't read: {e}"),
            })?;
            let parsed = parse_rc(&text, &path, ctx.env, ctx.home.as_deref())?;
            cfg.warnings.extend(parsed.warnings);
            for (key, value) in parsed.values {
                cfg.values.insert(key, (value, source.clone()));
            }
            cfg.files.push((path, source));
        }

        let env_keys: [(&str, &'static str); 3] = [
            ("CXX", "tools.cxx"),
            ("VERILATOR_ROOT", "tools.verilator_root"),
            ("RSVSIM_BACKEND", "build.backend"),
        ];
        for (var, key) in env_keys {
            if let Some(raw) = (ctx.env)(var) {
                let value =
                    parse_value_str(key, &raw).map_err(|message| RcError {
                        file: None,
                        line: None,
                        message: format!(
                            "environment variable {var}: {message}"
                        ),
                    })?;
                cfg.values
                    .insert(key, (value, Source::Env(var.to_string())));
            }
        }

        for (key, value, flag) in &ctx.flags {
            cfg.values.insert(
                key,
                (value.clone(), Source::Flag((*flag).to_string())),
            );
        }
        Ok(cfg)
    }

    /// The value of `key`, if set anywhere.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key).map(|(v, _)| v)
    }

    /// The value and its source.
    pub fn get_with_source(&self, key: &str) -> Option<(&Value, &Source)> {
        self.values.get(key).map(|(v, s)| (v, s))
    }

    /// A string or path value.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A list value (empty if unset).
    pub fn get_list(&self, key: &str) -> Vec<String> {
        match self.get(key) {
            Some(Value::List(l)) => l.clone(),
            _ => Vec::new(),
        }
    }

    /// Every set value with its source, in key order.
    pub fn entries(&self) -> Vec<Entry<'_>> {
        KEYS.iter()
            .filter_map(|spec| {
                self.values.get(spec.key).map(|(value, source)| Entry {
                    key: spec.key,
                    value,
                    source,
                })
            })
            .collect()
    }
}

/// The rc files to read, lowest precedence first.
pub fn rc_files(ctx: &LoadContext) -> Vec<(PathBuf, Source)> {
    if let Some(p) = (ctx.env)(RC_ENV_VAR) {
        let p = PathBuf::from(expand_path(&p, ctx.env, ctx.home.as_deref()));
        return vec![(p.clone(), Source::EnvRc(p))];
    }
    let user = ctx.home.as_ref().map(|h| h.join(RC_FILE_NAME));
    let mut files = Vec::new();
    if let Some(u) = &user {
        files.push((u.clone(), Source::UserRc(u.clone())));
    }
    let mut dir = Some(ctx.cwd.as_path());
    while let Some(d) = dir {
        let candidate = d.join(RC_FILE_NAME);
        if Some(&candidate) != user.as_ref() && candidate.is_file() {
            files.push((candidate.clone(), Source::ProjectRc(candidate)));
            break;
        }
        dir = d.parent();
    }
    files
}

/// The file `rsvsim setup` and `rsvsim config set/edit` write to:
/// `RSVSIM_RC` if set, otherwise `~/.rsvsimrc`.
pub fn write_target(ctx: &LoadContext) -> Result<PathBuf, RcError> {
    if let Some(p) = (ctx.env)(RC_ENV_VAR) {
        return Ok(PathBuf::from(expand_path(
            &p,
            ctx.env,
            ctx.home.as_deref(),
        )));
    }
    ctx.home.as_ref().map(|h| h.join(RC_FILE_NAME)).ok_or_else(|| RcError {
        file: None,
        line: None,
        message: format!(
            "no home folder (HOME/USERPROFILE is not set); set {RC_ENV_VAR} to choose the rc file"
        ),
    })
}

struct Parsed {
    values: Vec<(&'static str, Value)>,
    warnings: Vec<String>,
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

fn parse_rc(
    text: &str,
    path: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Result<Parsed, RcError> {
    let doc =
        toml_edit::Document::parse(text.to_string()).map_err(|e| RcError {
            file: Some(path.to_path_buf()),
            line: e.span().map(|s| line_of(text, s.start)),
            message: format!("not valid TOML: {}", e.message()),
        })?;
    let mut out = Parsed {
        values: Vec::new(),
        warnings: Vec::new(),
    };
    let at = |item: &Item| -> String {
        match item.span() {
            Some(s) => format!("{}:{}", path.display(), line_of(text, s.start)),
            None => path.display().to_string(),
        }
    };
    for (table_name, item) in doc.as_table().iter() {
        if table_name == "version" {
            match item.as_integer() {
                Some(1) => {}
                _ => out.warnings.push(format!(
                    "{}: unsupported `version` (this rsvsim understands version = 1)",
                    at(item)
                )),
            }
            continue;
        }
        let Some(table) = item.as_table_like() else {
            out.warnings
                .push(format!("{}: unknown key `{table_name}`", at(item)));
            continue;
        };
        for (k, v) in table.iter() {
            let key = format!("{table_name}.{k}");
            let Some(spec) = spec(&key) else {
                out.warnings
                    .push(format!("{}: unknown key `{key}` (ignored)", at(v)));
                continue;
            };
            let value = convert_item(spec, v).map_err(|message| RcError {
                file: Some(path.to_path_buf()),
                line: v.span().map(|s| line_of(text, s.start)),
                message: format!("`{key}` {message}"),
            })?;
            out.values
                .push((spec.key, expand(spec.kind, value, env, home)));
        }
    }
    Ok(out)
}

fn convert_item(spec: &KeySpec, item: &Item) -> Result<Value, String> {
    let value = item.as_value().ok_or("must be a value, not a table")?;
    convert_value(spec.kind, value)
}

fn convert_value(kind: Kind, value: &TomlValue) -> Result<Value, String> {
    match kind {
        Kind::Str | Kind::Path => value
            .as_str()
            .map(|s| Value::Str(s.to_string()))
            .ok_or_else(|| "must be a string".into()),
        Kind::Choice(choices) => {
            let s = value.as_str().ok_or("must be a string")?;
            if choices.contains(&s) {
                Ok(Value::Str(s.to_string()))
            } else {
                Err(format!("must be one of: {}", choices.join(", ")))
            }
        }
        Kind::Int => value
            .as_integer()
            .filter(|i| *i >= 0)
            .map(Value::Int)
            .ok_or_else(|| "must be a non-negative integer".into()),
        Kind::Bool => value
            .as_bool()
            .map(Value::Bool)
            .ok_or_else(|| "must be true or false".into()),
        Kind::StrList | Kind::PathList => {
            let arr = value.as_array().ok_or("must be a list of strings")?;
            arr.iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
                .map(Value::List)
                .ok_or_else(|| "must be a list of strings".into())
        }
        Kind::Map => {
            let t = value
                .as_inline_table()
                .ok_or("must be a table like { NAME = \"value\" }")?;
            t.iter()
                .map(|(k, v)| {
                    v.as_str().map(|s| (k.to_string(), s.to_string()))
                })
                .collect::<Option<BTreeMap<_, _>>>()
                .map(Value::Map)
                .ok_or_else(|| "values must be strings".into())
        }
    }
}

fn expand(
    kind: Kind,
    value: Value,
    env: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Value {
    match (kind, value) {
        (Kind::Path, Value::Str(s)) => Value::Str(expand_path(&s, env, home)),
        (Kind::PathList, Value::List(l)) => {
            Value::List(l.iter().map(|s| expand_path(s, env, home)).collect())
        }
        (_, v) => v,
    }
}

/// Expand a leading `~` and every `${VAR}`.
pub fn expand_path(
    s: &str,
    env: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> String {
    let mut out = String::new();
    let rest = if let (Some(stripped), Some(h)) = (s.strip_prefix('~'), home) {
        if stripped.is_empty()
            || stripped.starts_with('/')
            || stripped.starts_with('\\')
        {
            out.push_str(&h.display().to_string());
            stripped
        } else {
            s
        }
    } else {
        s
    };
    let mut chars = rest;
    while let Some(start) = chars.find("${") {
        out.push_str(&chars[..start]);
        let after = &chars[start + 2..];
        match after.find('}') {
            Some(end) => {
                out.push_str(&env(&after[..end]).unwrap_or_default());
                chars = &after[end + 1..];
            }
            None => {
                out.push_str(&chars[start..]);
                chars = "";
            }
        }
    }
    out.push_str(chars);
    out
}

/// Parse a value given on the command line (`rsvsim config set`) or in an
/// environment variable.
pub fn parse_value_str(key: &str, raw: &str) -> Result<Value, String> {
    let spec = spec(key).ok_or_else(|| unknown_key_message(key))?;
    let raw = raw.trim();
    match spec.kind {
        Kind::Str | Kind::Path => Ok(Value::Str(raw.to_string())),
        Kind::Choice(_) | Kind::Int | Kind::Bool => {
            let toml_text = match spec.kind {
                Kind::Choice(_) => format!("{raw:?}"),
                _ => raw.to_string(),
            };
            let v: TomlValue =
                toml_text.parse().map_err(|_| expected(spec.kind))?;
            convert_value(spec.kind, &v)
        }
        Kind::StrList | Kind::PathList => {
            if raw.starts_with('[') {
                let v: TomlValue =
                    raw.parse().map_err(|_| expected(spec.kind))?;
                convert_value(spec.kind, &v)
            } else if raw.is_empty() {
                Ok(Value::List(Vec::new()))
            } else {
                Ok(Value::List(
                    raw.split(',').map(|s| s.trim().to_string()).collect(),
                ))
            }
        }
        Kind::Map => {
            if raw.starts_with('{') {
                let v: TomlValue =
                    raw.parse().map_err(|_| expected(spec.kind))?;
                convert_value(spec.kind, &v)
            } else {
                raw.split(',')
                    .filter(|p| !p.trim().is_empty())
                    .map(|p| {
                        p.split_once('=')
                            .map(|(k, v)| {
                                (k.trim().to_string(), v.trim().to_string())
                            })
                            .ok_or_else(|| expected(spec.kind))
                    })
                    .collect::<Result<BTreeMap<_, _>, _>>()
                    .map(Value::Map)
            }
        }
    }
}

fn expected(kind: Kind) -> String {
    match kind {
        Kind::Choice(c) => format!("must be one of: {}", c.join(", ")),
        Kind::Int => "must be a non-negative integer".into(),
        Kind::Bool => "must be true or false".into(),
        Kind::StrList | Kind::PathList => {
            "must be a list: a,b or [\"a\", \"b\"]".into()
        }
        Kind::Map => {
            "must be NAME=value,NAME2=value2 or { NAME = \"value\" }".into()
        }
        Kind::Str | Kind::Path => "must be a string".into(),
    }
}

fn unknown_key_message(key: &str) -> String {
    let known: Vec<_> = KEYS.iter().map(|k| k.key).collect();
    format!("unknown key `{key}`; known keys: {}", known.join(", "))
}

fn to_toml(value: &Value) -> TomlValue {
    match value {
        Value::Str(s) => s.as_str().into(),
        Value::Int(i) => (*i).into(),
        Value::Bool(b) => (*b).into(),
        Value::List(l) => {
            let mut a = toml_edit::Array::new();
            for s in l {
                a.push(s.as_str());
            }
            TomlValue::Array(a)
        }
        Value::Map(m) => {
            let mut t = toml_edit::InlineTable::new();
            for (k, v) in m {
                t.insert(k, v.as_str().into());
            }
            TomlValue::InlineTable(t)
        }
    }
}

/// The commented file `rsvsim setup` creates. The keys are listed in the
/// header comment; tables are added when a key is first set.
pub fn template() -> String {
    let mut s = String::from(
        "# rSVsim user configuration (TOML syntax).\n\
         # Created by `rsvsim setup`; safe to edit. `rsvsim config show` prints the\n\
         # effective settings and where each value came from;\n\
         # `rsvsim config set <key> <value>` changes one key and keeps comments.\n\
         #\n\
         # Keys ([table] key):\n",
    );
    for spec in KEYS.iter().filter(|k| !k.key.starts_with("checked.")) {
        s.push_str(&format!("#   {:24} {}\n", spec.key, spec.help));
    }
    s.push_str("#   checked.*                written by rsvsim setup; don't edit\n\nversion = 1\n");
    s
}

/// Set keys in an rc file, creating it from the template if needed, and keep
/// everything else (comments included) as it was.
pub fn update_file(
    path: &Path,
    updates: &[(&str, Value)],
) -> Result<(), RcError> {
    let err = |message: String| RcError {
        file: Some(path.to_path_buf()),
        line: None,
        message,
    };
    let text = if path.exists() {
        fs::read_to_string(path).map_err(|e| err(format!("can't read: {e}")))?
    } else {
        template()
    };
    let mut doc: DocumentMut =
        text.parse().map_err(|e: toml_edit::TomlError| RcError {
            file: Some(path.to_path_buf()),
            line: e.span().map(|s| line_of(&text, s.start)),
            message: format!("not valid TOML: {}", e.message()),
        })?;
    for (key, value) in updates {
        let spec = spec(key).ok_or_else(|| err(unknown_key_message(key)))?;
        let (t, k) = spec.key.split_once('.').unwrap_or(("", spec.key));
        if !doc.contains_table(t) {
            let mut table = toml_edit::Table::new();
            if t == "checked" {
                table
                    .decor_mut()
                    .set_prefix("\n# written by rsvsim setup; don't edit\n");
            } else {
                table.decor_mut().set_prefix("\n");
            }
            doc[t] = Item::Table(table);
        }
        doc[t][k] = Item::Value(to_toml(value));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| err(format!("can't create folder: {e}")))?;
    }
    fs::write(path, doc.to_string())
        .map_err(|e| err(format!("can't write: {e}")))
}

/// Create the rc file from the template if it doesn't exist. Returns true if
/// it was created.
pub fn ensure_file(path: &Path) -> Result<bool, RcError> {
    if path.exists() {
        return Ok(false);
    }
    update_file(path, &[])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env_of(
        map: HashMap<&'static str, String>,
    ) -> impl Fn(&str) -> Option<String> {
        move |k| map.get(k).cloned()
    }

    #[test]
    fn project_template_is_off_until_uncommented() {
        let env = env_of(HashMap::new());
        let parse = |t: &str| parse_rc(t, Path::new("rc"), &env, None);
        let text = project_template();
        let off = parse(&text).unwrap();
        assert!(off.values.is_empty() && off.warnings.is_empty());
        // settings are `#name = value`, remarks `# text`
        let on: String = text
            .lines()
            .map(|l| match l.strip_prefix('#') {
                Some(r) if !r.is_empty() && !r.starts_with(' ') => r,
                _ => l,
            })
            .flat_map(|l| [l, "\n"])
            .collect();
        let on = parse(&on).unwrap();
        assert!(on.warnings.is_empty(), "{:?}", on.warnings);
        let own = KEYS.iter().filter(|k| !k.key.starts_with("checked."));
        assert_eq!(on.values.len(), own.count());
    }

    #[test]
    fn layers_and_sources() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let proj = home.join("work/proj");
        fs::create_dir_all(proj.join("sub")).unwrap();
        fs::write(
            home.join(RC_FILE_NAME),
            "version = 1\n[tools]\ncxx = \"~/bin/clang++\"\n[build]\njobs = 4\n",
        )
        .unwrap();
        fs::write(
            proj.join(RC_FILE_NAME),
            "[build]\njobs = 8\nbackend = \"docker\"\n",
        )
        .unwrap();
        let env =
            env_of(HashMap::from([("RSVSIM_BACKEND", "native".to_string())]));
        let ctx = LoadContext {
            cwd: proj.join("sub"),
            home: Some(home.clone()),
            env: &env,
            flags: vec![("tools.cxx", Value::Str("/flag/g++".into()), "--cxx")],
            detected: vec![("tools.docker", Value::Str("docker".into()))],
        };
        let cfg = Config::load(&ctx).unwrap();
        assert_eq!(cfg.get("build.jobs"), Some(&Value::Int(8)));
        assert!(matches!(
            cfg.get_with_source("build.jobs").unwrap().1,
            Source::ProjectRc(_)
        ));
        assert_eq!(cfg.get_str("build.backend"), Some("native"));
        assert_eq!(
            cfg.get_with_source("build.backend").unwrap().1,
            &Source::Env("RSVSIM_BACKEND".into())
        );
        assert_eq!(cfg.get_str("tools.cxx"), Some("/flag/g++"));
        assert_eq!(
            cfg.get_with_source("tools.docker").unwrap().1,
            &Source::Detected
        );
        assert_eq!(cfg.files.len(), 2);
    }

    #[test]
    fn tilde_and_vars_expand() {
        let env = env_of(HashMap::from([("TOOLS", "/opt/t".to_string())]));
        let home = PathBuf::from("/home/u");
        assert_eq!(expand_path("~/x", &env, Some(&home)), "/home/u/x");
        assert_eq!(
            expand_path("${TOOLS}/bin", &env, Some(&home)),
            "/opt/t/bin"
        );
        assert_eq!(expand_path("~user/x", &env, Some(&home)), "~user/x");
        assert_eq!(expand_path("${MISSING}a", &env, Some(&home)), "a");
    }

    #[test]
    fn bad_value_reports_line_and_unknown_key_warns() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, "[build]\nbackend = \"docker\"\njobs = \"many\"\n[tools]\ncc = \"x\"\n").unwrap();
        let env =
            env_of(HashMap::from([(RC_ENV_VAR, rc.display().to_string())]));
        let ctx = LoadContext {
            cwd: dir.path().into(),
            home: None,
            env: &env,
            flags: vec![],
            detected: vec![],
        };
        let e = Config::load(&ctx).unwrap_err();
        assert_eq!(e.line, Some(3));
        assert!(
            e.message
                .contains("`build.jobs` must be a non-negative integer"),
            "{e}"
        );

        fs::write(&rc, "[tools]\ncc = \"x\"\n").unwrap();
        let cfg = Config::load(&ctx).unwrap();
        assert!(
            cfg.warnings[0].contains("unknown key `tools.cc`"),
            "{:?}",
            cfg.warnings
        );
    }

    #[test]
    fn update_keeps_comments() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join(RC_FILE_NAME);
        assert!(ensure_file(&rc).unwrap());
        update_file(
            &rc,
            &[("tools.cxx", Value::Str("/usr/bin/clang++".into()))],
        )
        .unwrap();
        fs::write(&rc, fs::read_to_string(&rc).unwrap() + "# my note\n")
            .unwrap();
        update_file(
            &rc,
            &[
                ("build.jobs", Value::Int(2)),
                ("checked.cxx_coroutines", Value::Bool(true)),
            ],
        )
        .unwrap();
        let text = fs::read_to_string(&rc).unwrap();
        assert!(text.contains("# my note"));
        assert!(text.contains("cxx = \"/usr/bin/clang++\""));
        assert!(text.contains("jobs = 2"));
        assert!(text.contains("# rSVsim user configuration"));
    }

    #[test]
    fn parse_cli_values() {
        assert_eq!(parse_value_str("build.jobs", "3"), Ok(Value::Int(3)));
        assert!(parse_value_str("build.jobs", "-1").is_err());
        assert!(
            parse_value_str("build.backend", "podman")
                .unwrap_err()
                .contains("native, docker")
        );
        assert_eq!(
            parse_value_str("build.cxx_flags", "-O2, -g"),
            Ok(Value::List(vec!["-O2".into(), "-g".into()]))
        );
        assert_eq!(
            parse_value_str("env.vars", "A=1,B=2"),
            Ok(Value::Map(BTreeMap::from([
                ("A".into(), "1".into()),
                ("B".into(), "2".into())
            ])))
        );
        assert!(
            parse_value_str("tools.nope", "x")
                .unwrap_err()
                .contains("known keys")
        );
    }
}
