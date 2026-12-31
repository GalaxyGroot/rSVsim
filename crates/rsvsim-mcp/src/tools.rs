//! The tools: what they are called, what they take, and `run_command`. The
//! window's own tools run in `rsvsim-vision` (its `mcp.rs`).

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::command;

/// Part of a reply.
pub enum Content {
    Text(String),
    /// A PNG picture.
    Png(Vec<u8>),
}

/// `Err`: the tool failed, with the reason.
pub type ToolResult = Result<Vec<Content>, String>;

/// A reply of one text.
pub fn text(s: impl Into<String>) -> ToolResult {
    Ok(vec![Content::Text(s.into())])
}

impl Content {
    pub fn to_json(&self) -> Value {
        match self {
            Content::Text(t) => json!({ "type": "text", "text": t }),
            Content::Png(b) => json!({
                "type": "image", "mimeType": "image/png", "data": base64(b),
            }),
        }
    }
}

pub fn base64(data: &[u8]) -> String {
    const SET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let at = |i: usize| u32::from(c.get(i).copied().unwrap_or(0));
        let n = at(0) << 16 | at(1) << 8 | at(2);
        for k in 0..4 {
            s.push(if k <= c.len() {
                char::from(SET[(n >> (18 - 6 * k)) as usize & 63])
            } else {
                '='
            });
        }
    }
    s
}

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    /// A JSON schema: an object whose properties are strings, numbers,
    /// integers, booleans or lists of strings.
    pub schema: Value,
}

impl ToolDef {
    fn new(
        name: &'static str,
        description: &'static str,
        properties: Value,
        required: &[&str],
    ) -> ToolDef {
        let schema = json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        });
        ToolDef {
            name,
            description,
            schema,
        }
    }

    /// Whether `args` are what the schema says.
    pub fn check(&self, args: &Map<String, Value>) -> Result<(), String> {
        let props = &self.schema["properties"];
        for (k, v) in args {
            let Some(p) = props.get(k) else {
                let known: Vec<&str> = props
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.as_str())
                    .collect();
                return Err(format!(
                    "{}: no argument `{k}` (it takes: {})",
                    self.name,
                    known.join(", ")
                ));
            };
            let kind = p["type"].as_str().unwrap_or_default();
            let ok = match kind {
                "string" => v.is_string(),
                "boolean" => v.is_boolean(),
                "number" => v.is_number(),
                "integer" => v.is_i64() || v.is_u64(),
                _ => {
                    v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
                }
            };
            if !ok {
                let kind = match kind {
                    "array" => "a list of strings",
                    "integer" => "a whole number",
                    k => k,
                };
                return Err(format!("{}: `{k}` must be {kind}", self.name));
            }
        }
        for k in self.schema["required"].as_array().into_iter().flatten() {
            if let Some(k) = k.as_str()
                && !args.contains_key(k)
            {
                return Err(format!("{}: `{k}` is missing", self.name));
            }
        }
        Ok(())
    }
}

/// The text argument `k`.
pub fn str_arg<'a>(a: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

/// The list argument `k`; empty when it is not given.
pub fn list_arg(a: &Map<String, Value>, k: &str) -> Vec<String> {
    a.get(k)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

pub fn bool_arg(a: &Map<String, Value>, k: &str) -> bool {
    a.get(k).and_then(Value::as_bool) == Some(true)
}

pub const RUN_COMMAND: &str = "run_command";
pub const WINDOW_IMAGE: &str = "window_image";

pub fn run_command_def() -> ToolDef {
    ToolDef::new(
        RUN_COMMAND,
        "Run any rsvsim command line and return what it prints: help, setup, \
         doctor, config, init, lint, build, run, debug, clean, test-sv, cov, \
         test, wave, plot, calc, vision, spice, ports. args is the command \
         line without `rsvsim`, one item each: [\"run\", \"tb.sv\", \
         \"--top\", \"tb\"]. [\"help\"] lists the commands and [\"help\", \
         \"run\"] explains one; --json before the command gives JSON. Commands that open a \
         window (vision, debug --gui, spice --vision) return when it is open. \
         Not possible: config edit (use config set) and --watch.",
        json!({
            "args": {
                "type": "array", "items": { "type": "string" },
                "description": "The arguments, e.g. [\"wave\", \"query\", \"q\", \"--at\", \"112ns\"]",
            },
            "dir": {
                "type": "string",
                "description": "The folder to run in (the project's); default: the server's",
            },
            "input": {
                "type": "string",
                "description": "Lines to type to a command that reads them: debugger commands for debug, formulas for calc, answers for setup",
            },
            "timeout_s": {
                "type": "integer", "minimum": 1, "maximum": command::TIMEOUT.1,
                "description": "Stop it after this many seconds (default 300)",
            },
        }),
        &["args"],
    )
}

pub fn run_command(
    a: &Map<String, Value>,
    cancelled: &dyn Fn() -> bool,
) -> ToolResult {
    let program = command::program().ok_or(
        "the rsvsim program was not found: it ships next to rsvsim-vision",
    )?;
    let secs = a
        .get("timeout_s")
        .and_then(Value::as_u64)
        .unwrap_or(command::TIMEOUT.0)
        .clamp(1, command::TIMEOUT.1);
    text(command::run(
        &program,
        &command::Line {
            args: &list_arg(a, "args"),
            dir: str_arg(a, "dir").map(Path::new),
            input: str_arg(a, "input"),
            timeout: Duration::from_secs(secs),
        },
        cancelled,
    )?)
}

/// The tools of an open window, `run_command` included.
pub fn window_defs() -> Vec<ToolDef> {
    let window = json!({
        "type": "integer", "minimum": 1,
        "description": "Which window of the tab, from 1 (default: the framed one); it becomes the framed one",
    });
    let signals = |what: &str| {
        json!({
            "type": "array", "items": { "type": "string" },
            "description": what,
        })
    };
    vec![
        ToolDef::new(
            "vision_status",
            "What the rsvsim vision window shows: files, tabs, the windows \
             (panes) of the tab in front with their zoom, cursors, signals \
             and values at the cursors, and the debugger's state. Times are \
             like 112ns, x values of DC/AC plots like 1k.",
            json!({}),
            &[],
        ),
        ToolDef::new(
            WINDOW_IMAGE,
            "A picture (PNG) of the rsvsim vision window as the user sees \
             it. Panels in windows of their own are not in it.",
            json!({}),
            &[],
        ),
        ToolDef::new(
            "open_file",
            "Open a VCD, FST, CSV or ngspice .raw file in a tab, or go to \
             its tab and read the file again.",
            json!({
                "file": { "type": "string", "description": "The path" },
                "analysis": {
                    "type": "string",
                    "description": "Of a raw file: tran, dc, ac, noise or part of its name",
                },
            }),
            &["file"],
        ),
        ToolDef::new(
            "show_tab",
            "Bring a tab to the front, or close it.",
            json!({
                "tab": { "type": "integer", "minimum": 1, "description": "Its number in vision_status" },
                "close": { "type": "boolean", "description": "Close it; the file stays listed" },
            }),
            &["tab"],
        ),
        ToolDef::new(
            "list_signals",
            "The signals of the file in front (full names).",
            json!({
                "filter": { "type": "string", "description": "Only names that contain this" },
                "limit": { "type": "integer", "minimum": 1, "description": "Most names to return (default 200)" },
            }),
            &[],
        ),
        ToolDef::new(
            "add_signals",
            "Show signals in the tab in front.",
            json!({
                "signals": signals("Any end of a name (dut.count), scope.*, or with a style: q:hex, q:dec, q:bin, q:analog, q:digital. DC/AC plots: v(out), vdb(out), v(out):phase"),
                "window": window,
            }),
            &["signals"],
        ),
        ToolDef::new(
            "remove_signals",
            "Take signals away from a window of the tab in front; the file \
             keeps them.",
            json!({
                "signals": signals("Names as vision_status shows them"),
                "all": { "type": "boolean", "description": "All signals of the window" },
                "window": window,
            }),
            &[],
        ),
        ToolDef::new(
            "zoom",
            "Choose the visible range: from and to, or without them all of it.",
            json!({
                "from": { "type": "string", "description": "e.g. 100ns; DC/AC: 1k" },
                "to": { "type": "string", "description": "e.g. 2.5us; DC/AC: 1MEG" },
                "window": window,
            }),
            &[],
        ),
        ToolDef::new(
            "set_cursors",
            "Put cursor A or B at a time (DC/AC: an x value); \"none\" takes \
             it away, one that is not given stays. Returns the values there.",
            json!({
                "a": { "type": "string", "description": "e.g. 112ns, or none" },
                "b": { "type": "string", "description": "e.g. 1.5us, or none" },
                "window": window,
            }),
            &[],
        ),
        ToolDef::new(
            "read_values",
            "The values of signals at a time (DC/AC: at an x value), without \
             changing the window.",
            json!({
                "at": { "type": "string", "description": "e.g. 112ns; DC/AC: 10k" },
                "signals": signals("As for add_signals (default: the shown ones)"),
            }),
            &["at"],
        ),
        ToolDef::new(
            "calculate",
            "The calculator: math and measurements on signals. Time plots: \
             rms(v(out)), freq(clk), v(a) - v(b). AC: bw(v(out)), \
             pm(v(out)/v(in)), gm(...), ugf(...). DC: trip(v(out)), \
             swing(v(out)), cross(v(out), 0.9). `rsvsim calc --functions` (run_command) lists the functions.",
            json!({
                "formula": { "type": "string", "description": "The formula; ans is the last result" },
                "between_cursors": { "type": "boolean", "description": "Measure between the cursors, not the whole run" },
                "plot_as": { "type": "string", "description": "Also draw it, as a signal of this name (DC/AC: under its formula)" },
            }),
            &["formula"],
        ),
        ToolDef::new(
            "spectrum",
            "The spectrum of a signal over time, shown in the window: tone, \
             harmonics, THD, SNR, SNDR, SFDR and ENOB.",
            json!({
                "signal": { "type": "string", "description": "The signal" },
                "freq": { "type": "string", "description": "The frequency of the tone, e.g. 1k or 2.5meg; only whole periods are used then (default: the largest line)" },
                "clock": { "type": "string", "description": "For the data of a converter: sample at the rising edges of this signal" },
                "window": { "type": "string", "description": "rect, hann, hamming, blackman, harris or flattop (default: chosen)" },
                "band": { "type": "string", "description": "Only this part counts, e.g. 20,20k" },
                "between_cursors": { "type": "boolean", "description": "Only the time between the cursors: leave out the start, before the circuit has settled" },
            }),
            &["signal"],
        ),
        ToolDef::new(
            "eye",
            "The eye diagram of a data signal, shown in the window: height, \
             width, Q factor, and the jitter of the edges; for a clock its \
             period and cycle-to-cycle jitter.",
            json!({
                "signal": { "type": "string", "description": "The signal; for a differential pair calculate its difference with plot_as first" },
                "rate": { "type": "string", "description": "Bits per second (10G), or the time of one bit (100ps); default: found from the edges" },
                "clock": { "type": "string", "description": "Cut the bits at the rising edges of this signal" },
                "level": { "type": "string", "description": "The value that decides 0 or 1 (default: the middle)" },
                "between_cursors": { "type": "boolean", "description": "Only the time between the cursors" },
            }),
            &["signal"],
        ),
        ToolDef::new(
            "xy_plot",
            "Draw signals over another signal instead of time, shown in the \
             window; returns the ranges.",
            json!({
                "x": { "type": "string", "description": "The signal on the x axis" },
                "y": { "type": "array", "items": { "type": "string" }, "description": "The signals drawn over it" },
                "between_cursors": { "type": "boolean", "description": "Only the time between the cursors" },
            }),
            &["x", "y"],
        ),
        ToolDef::new(
            "define_function",
            "Define a function for formulas until the window closes, e.g. \
             vov(g, s) = v(g) - v(s) - 0.45. To keep it: rsvsim calc --define.",
            json!({
                "definition": { "type": "string", "description": "name(a, b) = formula" },
            }),
            &["definition"],
        ),
        ToolDef::new(
            "compare_file",
            "Compare the file in front with another one: differences are \
             marked in red, and the largest one of each analog signal is \
             returned.",
            json!({
                "file": { "type": "string", "description": "The other file" },
                "tolerance": { "type": "string", "description": "How far analog values may be off: 1% (of the largest value), 10mV, or 10mV,1uA (default 0.1%)" },
                "time_tolerance": { "type": "string", "description": "How far edges may move, e.g. 50ps (default 0)" },
            }),
            &["file"],
        ),
        ToolDef::new(
            "export_waves",
            "Write the framed window's plot to a file; the ending chooses \
             the format: .pdf, .svg, .eps, .ps or .png for a picture, .csv \
             for the numbers, .pwl for ngspice sources that play them back.",
            json!({
                "file": { "type": "string", "description": "The file to write" },
                "all": { "type": "boolean", "description": "The whole run, not only the visible range" },
                "title": { "type": "string", "description": "A title above the plot" },
                "width": { "type": "integer", "minimum": 200, "maximum": 8000, "description": "In pixels (default 1200)" },
                "high": { "type": "string", "description": ".pwl: the voltage of a digital 1 (default 1)" },
                "overwrite": { "type": "boolean", "description": "Replace a file that exists" },
            }),
            &["file"],
        ),
        ToolDef::new(
            "run_menu",
            "Choose an entry of the menus, e.g. \"View/New window\", \
             \"View/Merge analog signals\", \"View/Analysis panel\", \
             \"File/Save session\", \"Debug/Step\". Without entry: the list, \
             with what is on and what can be chosen now.",
            json!({ "entry": { "type": "string", "description": "Menu/Entry" } }),
            &[],
        ),
        ToolDef::new(
            "debug_command",
            "Type a command in the console of the debugger (a window opened \
             by `rsvsim debug --gui`) and return what it prints: step 5, \
             continue, break count==9, print q, back, help.",
            json!({
                "command": { "type": "string", "description": "The command" },
                "timeout_s": { "type": "integer", "minimum": 1, "maximum": 3600, "description": "How long to wait for its end (default 60); it goes on after that" },
            }),
            &["command"],
        ),
        run_command_def(),
    ]
}
