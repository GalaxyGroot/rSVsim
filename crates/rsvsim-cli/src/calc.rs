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
        format_time, func, raw,
        sweep::{self, Evaluation, Value},
        xy::{self, XyPlot},
    },
};

pub struct CalcOpts<'a> {
    pub args: &'a [String],
    pub file: Option<&'a str>,
    pub time_unit: &'a str,
    /// Which analysis of a raw file.
    pub analysis: Option<&'a str>,
    pub list: bool,
    /// Functions to keep, and to forget.
    pub define: &'a [String],
    pub undefine: &'a [String],
    pub window: &'a Window,
}

/// A formula's number and unit, or why there is none.
pub type Number = Result<(f64, String), String>;

/// The number each formula gives on a waveform file, with its unit.
pub fn numbers(
    file: &Path,
    analysis: Option<&str>,
    formulas: &[&str],
) -> Result<Vec<Number>, String> {
    let window = Window::default();
    let mut c = Calc {
        source: None,
        sweep: None,
        analysis,
        names: Vec::new(),
        range: (0, 0),
        vars: HashMap::new(),
        window: &window,
        csv_unit: 1_000_000_000_000,
    };
    c.open(file)?;
    let number = |o: Out| match o {
        Out::Time(Answer::Number(v, u)) => Ok((v.f64(), u)),
        Out::Time(Answer::Wave(..)) => {
            Err("gives a signal; use avg(), ymax(), cross(), ...".to_string())
        }
        Out::Sweep(mut e) => match (e.rows.pop(), e.rows.is_empty()) {
            (Some(r), true) => match r.result? {
                Value::Number(n) => Ok((n.value, n.unit)),
                Value::Curve(_) => {
                    Err("gives a curve; use value(), ymax(), cross(), ..."
                        .into())
                }
            },
            _ => Err("gives a number for each curve of the sweep in the \
                      circuit"
                .into()),
        },
    };
    Ok(formulas.iter().map(|f| c.run(f).and_then(number)).collect())
}

/// The answer to a formula.
enum Out {
    Time(Answer),
    /// On a DC or AC analysis: a result for each curve.
    Sweep(Evaluation),
}

struct Calc<'a> {
    source: Option<Source>,
    /// A DC or AC analysis instead of `source`.
    sweep: Option<XyPlot>,
    analysis: Option<&'a str>,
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
        let is_raw = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("raw"));
        if is_raw && self.open_sweep(path)? {
            return Ok(());
        }
        let source = Source::open(path, self.csv_unit)?;
        self.names = source.names();
        self.range =
            window(self.window, source.unit(self.csv_unit), source.end())?;
        self.source = Some(source);
        Ok(())
    }

    /// Open a raw file's DC or AC analysis; false when it is the transient
    /// one that is wanted.
    fn open_sweep(&mut self, path: &Path) -> Result<bool, String> {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        let plots = raw::parse(&bytes)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if self.analysis.is_none() && plots.iter().any(|p| p.is_transient()) {
            return Ok(false);
        }
        let p = xy::pick(&plots, self.analysis)?;
        if p.is_transient() {
            return Ok(false);
        }
        if self.window.from.is_some() || self.window.to.is_some() {
            return Err("--from and --to are times; for DC and AC use \
                        value(x, at) or cross(x, level)"
                .into());
        }
        let plot = XyPlot::from_raw(p);
        self.names = plot.names().to_vec();
        self.sweep = Some(plot);
        Ok(true)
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
    fn run(&mut self, text: &str) -> Result<Out, String> {
        let (name, formula) = match parse_named(text) {
            Ok((n, f)) => (Some(n), f),
            Err(_) => (None, text.to_string()),
        };
        if let Some(n) = &name
            && !n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        {
            return Err(format!("`{n}` can't be a name: start with a letter"));
        }
        if let Some(plot) = &self.sweep {
            let vars = self
                .vars
                .iter()
                .map(|(n, v)| (n.clone(), v.f64()))
                .collect();
            let e = sweep::evaluate(plot, &formula, &vars)?;
            // a number can be saved, not a family of them
            if let [row] = e.rows.as_slice()
                && let Ok(Value::Number(n)) = &row.result
            {
                self.vars.insert("ans".into(), Num::Real(n.value));
                if let Some(name) = name {
                    self.vars.insert(name, Num::Real(n.value));
                }
            } else if let Some(name) = name {
                return Err(format!(
                    "`{name}` would not be one number; only that can be saved"
                ));
            }
            return Ok(Out::Sweep(e));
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
        Ok(Out::Time(a))
    }
}

/// A sweep's result as text: one line, or one for each curve.
fn show_sweep(e: &Evaluation, text: &str) -> String {
    let lines: Vec<String> = e
        .rows
        .iter()
        .map(|r| {
            let v = match &r.result {
                Ok(Value::Number(n)) => n.show(),
                Ok(Value::Curve(p)) => format!(
                    "a curve ({} points). For a number use ymax(), value(), \
                     cross(), ...; to draw it: rsvsim plot \"{text}\"",
                    p.y.len()
                ),
                Err(e) => format!("- ({e})"),
            };
            match &r.label {
                Some(l) => format!("\n  {l}: {v}"),
                None => v,
            }
        })
        .collect();
    lines.concat()
}

fn sweep_json(e: &Evaluation, text: &str) -> serde_json::Value {
    let rows: Vec<_> = e
        .rows
        .iter()
        .map(|r| {
            let mut v = match &r.result {
                Ok(Value::Number(n)) => json!({
                    "value": n.value,
                    "unit": n.unit,
                    "text": n.show(),
                    "at": n.at,
                }),
                Ok(Value::Curve(p)) => json!({
                    "curve": true,
                    "points": p.y.len(),
                    "unit": p.unit,
                }),
                Err(e) => json!({ "error": e }),
            };
            if let Some(l) = &r.label {
                v["curve_of"] = json!(l);
            }
            v
        })
        .collect();
    match rows.as_slice() {
        [one] => {
            let mut v = one.clone();
            v["expr"] = json!(text);
            v
        }
        _ => json!({ "expr": text, "curves": rows }),
    }
}

/// An answer as text; `text` is its formula.
fn show(a: &Out, text: &str) -> String {
    let a = match a {
        Out::Time(a) => a,
        Out::Sweep(e) => return show_sweep(e, text),
    };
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

fn to_json(a: &Out, text: &str) -> serde_json::Value {
    let a = match a {
        Out::Time(a) => a,
        Out::Sweep(e) => return sweep_json(e, text),
    };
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
    let own = func::list();
    if !own.is_empty() {
        out.push_str("Your own:\n");
        for f in own {
            out.push_str(&format!("  {f}\n"));
        }
        out.push('\n');
    }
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
         c ? a : b, bus slices q[3:0]. Constant: pi. Numbers: 10k, 2meg, 5n, 5ns, 1e-9.\n\n\
         For DC and AC analyses of a raw file (+ - * / ** and these):\n\n",
    );
    for (kind, title) in sweep::Kind::ALL {
        out.push_str(&format!("{title}:\n"));
        for f in sweep::FUNCTIONS.iter().filter(|f| f.kind == kind) {
            let call = format!("{}({})", f.name, f.args);
            out.push_str(&format!("  {call:<22} {}\n", f.help));
        }
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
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
    let changed = !o.define.is_empty() || !o.undefine.is_empty();
    for text in o.define {
        let f = func::parse(text).unwrap_or_else(|| {
            Err(format!("`{text}`: write name(a, b) = formula"))
        })?;
        let shown = f.to_string();
        let path = func::save(f)?;
        if !g.json {
            eprintln!("saved {shown} in {}", path.display());
        }
    }
    for name in o.undefine {
        let path = func::remove(name.trim_end_matches("()"))?;
        if !g.json {
            eprintln!("removed {name} from {}", path.display());
        }
    }
    let mut c = Calc {
        source: None,
        sweep: None,
        analysis: o.analysis,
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
    if formulas.is_empty() && !changed {
        return prompt(&mut c);
    }
    let mut results = Vec::new();
    for text in formulas {
        if let Some(f) = func::parse(text) {
            func::define(f?);
            continue;
        }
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
`ans` is the last one, `f(x) = 2*x` a function until you quit. Commands: functions, signals, help, quit.";

fn prompt(c: &mut Calc) -> CmdResult {
    let terminal = io::stdin().is_terminal();
    if terminal {
        println!("rsvsim calculator. {PROMPT_HELP}");
        if let Some(p) = &c.sweep {
            println!("{}, {} vectors", p.about, c.names.len());
        }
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
            text if func::parse(text).is_some() => {
                match func::parse(text).transpose() {
                    Ok(f) => f.into_iter().for_each(func::define),
                    Err(e) => {
                        failed = true;
                        eprintln!("error: {e}");
                    }
                }
            }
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
