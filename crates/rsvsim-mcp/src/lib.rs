//! An MCP (Model Context Protocol) server, so Claude Code and other MCP
//! clients can use rsvsim: JSON-RPC 2.0, one message a line, over
//!
//! - stdio (`rsvsim mcp`): the tool `run_command`, which runs any `rsvsim`
//!   command line ([`command`]);
//! - local TCP ([`tcp`]): an open `rsvsim-vision` window, which the user
//!   starts to serve (File ▸ MCP Server); its tools ([`tools`]) work on what
//!   the user sees ([`remote`]). `rsvsim mcp --attach` bridges stdio to it.
//!
//! Messages are untrusted: lines have a limit, arguments are checked against
//! the tools' schemas, and nothing panics.

pub mod command;
pub mod remote;
pub mod tcp;
pub mod tools;

#[cfg(test)]
mod tests;

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{Map, Value, json};
use tools::{Content, ToolDef, ToolResult};

/// Protocol versions understood; the client's is used if listed, else the
/// first.
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Longest message line, in bytes.
const MAX_LINE: usize = 4 << 20;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Where open windows write their connection files: `~/.rsvsim/mcp`.
pub fn info_dir() -> Result<PathBuf, String> {
    rsvsim_toolchain::os::home_dir()
        .map(|h| h.join(".rsvsim").join("mcp"))
        .ok_or_else(|| "no home folder (HOME or USERPROFILE)".into())
}

/// What a server offers: its tools, and who runs them.
pub trait Backend {
    /// Told to the client when it connects.
    fn instructions(&self) -> &'static str;
    fn defs(&self) -> &[ToolDef];
    /// Run a tool of `defs`; the arguments are checked.
    fn call(&mut self, name: &str, args: &Map<String, Value>) -> ToolResult;
}

/// `rsvsim mcp`: the commands, without a window.
pub struct Commands {
    defs: Vec<ToolDef>,
}

impl Commands {
    pub fn new() -> Commands {
        Commands {
            defs: vec![tools::run_command_def()],
        }
    }
}

impl Default for Commands {
    fn default() -> Self {
        Commands::new()
    }
}

impl Backend for Commands {
    fn instructions(&self) -> &'static str {
        "Runs rsvsim: Verilog/SystemVerilog simulation with Verilator, \
         ngspice circuits, waveform queries, plots and measurements. Start \
         with run_command args [\"help\"], and [\"help\", \"run\"] for one \
         command. To see waves as the user does, `rsvsim vision FILE \
         --screenshot out.png` writes a picture; `rsvsim mcp --attach` is \
         the server that works in a window the user has open."
    }

    fn defs(&self) -> &[ToolDef] {
        &self.defs
    }

    fn call(&mut self, _: &str, args: &Map<String, Value>) -> ToolResult {
        tools::run_command(args, &|| false)
    }
}

fn response(id: Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn error(id: Value, code: i64, message: impl Into<String>) -> String {
    let message: String = message.into();
    json!({
        "jsonrpc": "2.0", "id": id,
        "error": { "code": code, "message": message },
    })
    .to_string()
}

/// Handle one message. Returns the reply, or nothing for a notification.
pub fn handle(tools: &mut dyn Backend, line: &str) -> Option<String> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(m) => m,
        Err(e) => {
            return Some(error(Value::Null, PARSE_ERROR, e.to_string()));
        }
    };
    let bad = |id: Option<&Value>, why: &str| {
        let id = id.cloned().unwrap_or(Value::Null);
        Some(error(
            id,
            INVALID_REQUEST,
            format!("invalid request: {why}"),
        ))
    };
    let Some(msg) = msg.as_object() else {
        return bad(None, "expected a JSON-RPC object");
    };
    let id = msg.get("id");
    if id.is_some_and(|i| !i.is_string() && !i.is_number()) {
        return bad(None, "id must be a string or a number");
    }
    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return bad(id, "jsonrpc must be \"2.0\"");
    }
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // a reply (this server asks nothing) or garbage
        let reply = msg.contains_key("result") || msg.contains_key("error");
        return if reply { None } else { bad(id, "no method") };
    };
    // without an id: a notification
    let id = id?.clone();
    let none = Map::new();
    let params = match msg.get("params") {
        None | Some(Value::Null) => &none,
        Some(Value::Object(p)) => p,
        Some(_) => {
            return Some(error(id, INVALID_PARAMS, "params must be an object"));
        }
    };
    Some(request(tools, id, method, params))
}

fn request(
    tools: &mut dyn Backend,
    id: Value,
    method: &str,
    params: &Map<String, Value>,
) -> String {
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            response(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": {
                        "name": "rsvsim",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": tools.instructions(),
                }),
            )
        }
        "ping" => response(id, json!({})),
        "tools/list" => {
            let list: Vec<Value> = tools
                .defs()
                .iter()
                .map(|d| {
                    json!({
                        "name": d.name,
                        "description": d.description,
                        "inputSchema": d.schema,
                    })
                })
                .collect();
            response(id, json!({ "tools": list }))
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return error(id, INVALID_PARAMS, "name must be a string");
            };
            let none = Map::new();
            let args = match params.get("arguments") {
                None | Some(Value::Null) => &none,
                Some(Value::Object(a)) => a,
                Some(_) => {
                    let why = "arguments must be an object";
                    return error(id, INVALID_PARAMS, why);
                }
            };
            let Some(def) = tools.defs().iter().find(|d| d.name == name) else {
                let why = format!("unknown tool `{name}`");
                return error(id, INVALID_PARAMS, why);
            };
            let r = def.check(args).and_then(|()| tools.call(name, args));
            let (content, failed) = match r {
                Ok(c) => (c, false),
                Err(e) => (vec![Content::Text(e)], true),
            };
            let content: Vec<Value> =
                content.iter().map(Content::to_json).collect();
            response(id, json!({ "content": content, "isError": failed }))
        }
        _ => error(id, METHOD_NOT_FOUND, format!("no method `{method}`")),
    }
}

/// Read a line of at most `max` bytes. `None` at the end of the input; an
/// inner error for a line that is too long (its rest is skipped) or not
/// UTF-8.
fn read_line(
    input: &mut dyn BufRead,
    max: usize,
) -> io::Result<Option<Result<String, String>>> {
    let (mut buf, mut any, mut too_long) = (Vec::new(), false, false);
    loop {
        let chunk = match input.fill_buf() {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            if !any {
                return Ok(None);
            }
            break;
        }
        any = true;
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        too_long |= buf.len() + part.len() > max;
        if !too_long {
            buf.extend_from_slice(part);
        }
        let used = end.map_or(chunk.len(), |i| i + 1);
        input.consume(used);
        if end.is_some() {
            break;
        }
    }
    Ok(Some(if too_long {
        Err(format!("a message of more than {max} bytes"))
    } else {
        String::from_utf8(buf).map_err(|_| "not UTF-8".to_string())
    }))
}

/// Serve MCP until the input ends.
pub fn serve(
    tools: &mut dyn Backend,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> io::Result<()> {
    while let Some(line) = read_line(input, MAX_LINE)? {
        let reply = match line {
            Ok(l) if l.trim().is_empty() => continue,
            Ok(l) => handle(tools, &l),
            Err(e) => Some(error(Value::Null, PARSE_ERROR, e)),
        };
        if let Some(mut r) = reply {
            r.push('\n');
            output.write_all(r.as_bytes())?;
            output.flush()?;
        }
    }
    Ok(())
}
