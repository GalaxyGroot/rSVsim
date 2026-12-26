//! `rsvsim calc`: math on numbers and on the signals of a waveform file.
//! Without a formula it is a prompt with variables.

use std::{
    collections::HashMap,
    io::{self, BufRead, IsTerminal, Write},
    path::Path,
    process::ExitCode,
};

use serde_json::json;

use crate::{
    cli::Window,
    output::{CmdResult, print_json},
    sim::Global,
    wave::{trace_path, window},
    wavedata::{
        self, Source, Zs,
        expr::{Answer, Derived, FUNCTIONS, Kind, Num, parse_named},
        format_time,
    },
};

pub struct CalcOpts<'a> {
    pub args: &'a [String],
    pub file: Option<&'a str>,
    pub time_unit: &'a str,
    pub list: bool,
    pub window: &'a Window,
}

struct Calc<'a> {
    source: Option<Source>,
    names: Vec<String>,
    range: (Zs, Zs),
    vars: HashMap<String, Num>,
    window: &'a Window,
    csv_unit: Zs,
}

/// Whether an argument names a waveform file rather than a formula.
fn is_wave_file(arg: &str) -> bool {
    Path::new(arg).extension().is_some_and(|e| {
        ["vcd", "fst", "csv", "raw"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

impl Calc<'_> {
    fn open(&mut self, path: &Path) -> Result<(), String> {
        let source = Source::open(path, self.csv_unit)?;
        self.names = source.names();
        self.range =
            window(self.window, source.unit(self.csv_unit), source.end())?;
        self.source = Some(source);
        Ok(())
    }

    fn eval(&mut self, text: &str) -> Result<Answer, String> {
        let parse =
            |c: &Self| Derived::parse_with("result", text, &c.names, &c.vars);
        let d = match parse(self) {
            // signals without a file: the newest trace, as for `rsvsim plot`
            Err(e) if self.source.is_none() && e.starts_with("no signal") => {
                let cwd = std::env::current_dir()
                    .map_err(|e| format!("can't read the folder: {e}"))?;
                let Ok(path) = trace_path(&cwd, None) else {
                    return Err(format!(
                        "{e}; to use signals, name a waveform file first: \
                         rsvsim calc sim.vcd \"{text}\""
                    ));
                };
                self.open(&path)?;
                parse(self)?
            }
            d => d?,
        };
        let sigs = match &mut self.source {
            Some(s) => s.load(d.inputs()),
            None => Vec::new(),
        };
        d.answer(&|n| sigs.iter().find(|s| s.name == n), self.range)
    }

    /// One formula, or `name = formula`; the answer is also `ans`.
    fn run(&mut self, text: &str) -> Result<Answer, String> {
        let (name, formula) = match parse_named(text) {
            Ok((n, f)) => (Some(n), f),
            Err(_) => (None, text.to_string()),
        };
        if let Some(n) = &name
            && !n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        {
            return Err(format!("`{n}` can't be a name: start with a letter"));
        }
        let a = self.eval(&formula)?;
        match (&a, name) {
            (Answer::Number(v, _), name) => {
                self.vars.insert("ans".into(), *v);
                if let Some(n) = name {
                    self.vars.insert(n, *v);
                }
            }
            (Answer::Wave(..), Some(n)) => {
                return Err(format!(
                    "`{n}` would be a signal; only numbers can be saved. \
                     To draw it: rsvsim plot --expr \"{n}={formula}\" {n}"
                ));
            }
            _ => {}
        }
        Ok(a)
    }
}

/// An answer as text; `text` is its formula.
fn show(a: &Answer, text: &str) -> String {
    match a {
        Answer::Number(v, unit) => v.show(unit),
        Answer::Wave(sig, unit) => {
            let v: Vec<f64> =
                sig.changes.iter().filter_map(|(_, v)| v.as_f64()).collect();
            let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let range = if v.is_empty() {
                String::new()
            } else {
                format!(
                    ", {} to {}",
                    Num::Real(lo).show(unit),
                    Num::Real(hi).show(unit)
                )
            };
            format!(
                "a signal ({} points{range}). For a number use avg(), rms(), \
                 ymax(), ...; to draw it: rsvsim plot --expr \"x={text}\" x",
                sig.changes.len()
            )
        }
    }
}

fn to_json(a: &Answer, text: &str) -> serde_json::Value {
    match a {
        Answer::Number(v, unit) => json!({
            "expr": text,
            "value": v.f64(),
            "unit": unit,
            "text": v.show(unit),
        }),
        Answer::Wave(sig, unit) => json!({
            "expr": text,
            "signal": true,
            "points": sig.changes.len(),
            "unit": unit,
        }),
    }
}

/// Every function with its arguments and meaning.
fn functions() -> String {
    let mut out = String::new();
    for (kind, title) in [
        (Kind::Math, "Math (numbers and signals)"),
        (Kind::Measure, "Measure a signal (gives a number)"),
        (Kind::Signal, "Signals (gives a signal)"),
    ] {
        out.push_str(&format!("{title}:\n"));
        for f in FUNCTIONS.iter().filter(|f| f.kind == kind) {
            let call = format!("{}({})", f.name, f.args);
            out.push_str(&format!("  {call:<22} {}\n", f.help));
        }
        out.push('\n');
    }
    out.push_str(
        "Operators: + - * / % ** (power), compare == != < <= > >=, bits & | ^ ~ << >>,\n\
         c ? a : b, bus slices q[3:0]. Constant: pi. Numbers: 10k, 2meg, 5n, 5ns, 1e-9.",
    );
    out
}

pub fn calc(g: Global, o: CalcOpts) -> CmdResult {
    if o.list {
        println!("{}", functions());
        return Ok(ExitCode::SUCCESS);
    }
    let csv_unit = wavedata::csv::unit_zs(o.time_unit).ok_or_else(|| {
        format!("--time-unit {}: use s, ms, us, ns, ps or fs", o.time_unit)
    })?;
    let mut c = Calc {
        source: None,
        names: Vec::new(),
        range: (0, 0),
        vars: HashMap::new(),
        window: o.window,
        csv_unit,
    };
    let (file, formulas) = match (o.file, o.args) {
        (None, [first, rest @ ..]) if is_wave_file(first) => {
            (Some(first.as_str()), rest)
        }
        (file, args) => (file, args),
    };
    if let Some(f) = file {
        let cwd = std::env::current_dir()
            .map_err(|e| format!("can't read the current folder: {e}"))?;
        c.open(&trace_path(&cwd, Some(f))?)?;
    }
    if formulas.is_empty() {
        return prompt(&mut c);
    }
    let mut results = Vec::new();
    for text in formulas {
        let a = c.run(text).map_err(|e| match formulas.len() {
            1 => e,
            _ => format!("{text}: {e}"),
        })?;
        if g.json {
            results.push(to_json(&a, text));
        } else if formulas.len() == 1 {
            println!("{}", show(&a, text));
        } else if parse_named(text).is_ok() {
            println!("{text} -> {}", show(&a, text));
        } else {
            println!("{text} = {}", show(&a, text));
        }
    }
    if g.json {
        print_json(&json!({ "ok": true, "results": results }));
    }
    Ok(ExitCode::SUCCESS)
}

const PROMPT_HELP: &str = "\
Type a formula: 2**10, 20*log10(3), rms(v(out)). `a = 5` saves a number,
`ans` is the last one. Commands: functions, signals, help, quit.";

fn prompt(c: &mut Calc) -> CmdResult {
    let terminal = io::stdin().is_terminal();
    if terminal {
        println!("rsvsim calculator. {PROMPT_HELP}");
        if let Some(s) = &c.source {
            println!(
                "File: {} ({} signals, {} to {})",
                s.path().display(),
                c.names.len(),
                format_time(c.range.0),
                format_time(c.range.1)
            );
        }
    }
    let mut failed = false;
    let mut line = String::new();
    loop {
        if terminal {
            print!("calc> ");
            let _ = io::stdout().flush();
        }
        line.clear();
        let n = io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("can't read the input: {e}"))?;
        if n == 0 {
            break;
        }
        match line.trim() {
            "" => {}
            t if t.starts_with('#') => {}
            "quit" | "exit" | "q" if !c.vars.contains_key(line.trim()) => {
                break;
            }
            "help" => println!("{PROMPT_HELP}"),
            "functions" => println!("{}", functions()),
            "signals" if c.names.is_empty() => {
                println!("no file is open: start with rsvsim calc FILE");
            }
            "signals" => println!("{}", c.names.join("\n")),
            text => match c.run(text) {
                Ok(a) => println!("{}", show(&a, text)),
                Err(e) => {
                    failed = true;
                    eprintln!("error: {e}");
                }
            },
        }
    }
    // a script fed through a pipe should notice errors
    Ok(if failed && !terminal {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
