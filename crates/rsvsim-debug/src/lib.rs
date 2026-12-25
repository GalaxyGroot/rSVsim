//! An interactive step-through debugger for Rust-test models (P7, plan 4a).
//!
//! It wraps a dynamic model (`VerilatorRuntime::create_dyn_model`) and gives
//! it the same commands as `rsvsim debug` has for SV testbenches, at clock
//! cycle level: `tick`, `set`/`print` ports, breakpoints on port conditions,
//! watches, and `back` (the model is rebuilt from its factory and the
//! history is replayed; Verilator is deterministic).
//!
//! ```no_run
//! # use rsvsim_debug::ModelDebugger;
//! # use rsvsim_verilator::{PortDirection, VerilatedModelConfig, VerilatorRuntime};
//! # fn f(runtime: &VerilatorRuntime) -> Result<(), String> {
//! let ports = [
//!     ("clk", 0, 0, PortDirection::Input),
//!     ("en", 0, 0, PortDirection::Input),
//!     ("q", 7, 0, PortDirection::Output),
//! ];
//! let mut dbg = ModelDebugger::new(
//!     || {
//!         runtime
//!             .create_dyn_model("acc", "acc.sv", &ports, VerilatedModelConfig::default())
//!             .map_err(|e| e.to_string())
//!     },
//!     &ports,
//! )?
//! .clock("clk");
//! dbg.repl(); // or dbg.run_script("set en 1\nbreak q==5\ntick 100\nprint q")
//! # Ok(()) }
//! ```
//!
//! Only ports can be read and set: internal signals of a Rust-test model are
//! not reachable (the SV debugger reaches them through VPI).

use std::{
    collections::BTreeMap,
    io::{self, BufRead, IsTerminal, Write},
};

use rsvsim_cond::{Expr, parse_expr, parse_number};
use rsvsim_verilator::{
    AsDynamicVerilatedModel, PortDirection, dynamic::VerilatorValue,
};

/// A port: name, width in bits, direction.
#[derive(Clone, Debug)]
pub struct Port {
    pub name: String,
    pub width: usize,
    pub direction: PortDirection,
}

#[derive(Clone, Debug)]
enum Act {
    Set(String, u128),
    Eval,
    Tick,
}

enum Point {
    Break(String, Expr),
    Watch(String, Option<u128>),
}

/// The debugger. `F` rebuilds the model (used at start and by `back`).
pub struct ModelDebugger<'ctx, M, F>
where
    M: AsDynamicVerilatedModel<'ctx>,
    F: FnMut() -> Result<M, String>,
{
    make: F,
    model: M,
    ports: Vec<Port>,
    clock: Option<String>,
    inputs: BTreeMap<String, u128>,
    cycle: u64,
    history: Vec<Act>,
    points: BTreeMap<u32, Point>,
    next_point: u32,
    _ctx: std::marker::PhantomData<&'ctx ()>,
}

/// `1`, or `8'h2a (42)`.
pub fn show(width: usize, v: u128) -> String {
    if width == 1 {
        v.to_string()
    } else {
        format!("{width}'h{v:x} ({v})")
    }
}

fn value_u128(v: &VerilatorValue<'_>) -> Option<u128> {
    match v {
        VerilatorValue::CData(x) => Some(u128::from(*x)),
        VerilatorValue::SData(x) => Some(u128::from(*x)),
        VerilatorValue::IData(x) => Some(u128::from(*x)),
        VerilatorValue::QData(x) => Some(u128::from(*x)),
        VerilatorValue::WDataInP(w) => words_u128(w),
        VerilatorValue::WDataOutP(w) => words_u128(w),
    }
}

fn words_u128(w: &[u32]) -> Option<u128> {
    if w.iter().skip(4).any(|x| *x != 0) {
        return None;
    }
    Some(
        w.iter()
            .take(4)
            .enumerate()
            .fold(0u128, |acc, (i, x)| acc | (u128::from(*x) << (32 * i))),
    )
}

const HELP: &str = "\
commands (one cycle = clock low, eval, clock high, eval):
  tick|s [N]          run N clock cycles (default 1); stops at breakpoints
  eval                evaluate without a clock edge
  set PORT VALUE      set an input (42, 0x2a, 8'h2a)
  print|p PORT...     show values (inputs: the last value set)
  ports               list the ports
  break|b COND        stop when COND holds after a cycle, e.g. b q>=5 && done
  watch|w PORT        stop when an output changes
  delete|d [ID]       delete a breakpoint/watch (all without ID)
  info|i              list breakpoints and watches
  cycle|t             the current cycle
  back [N]            go back N cycles (rebuilds the model and replays)
  quit|q              leave";

impl<'ctx, M, F> ModelDebugger<'ctx, M, F>
where
    M: AsDynamicVerilatedModel<'ctx>,
    F: FnMut() -> Result<M, String>,
{
    /// Build the model with `make`; `ports` as given to `create_dyn_model`.
    pub fn new(
        mut make: F,
        ports: &[(&str, usize, usize, PortDirection)],
    ) -> Result<Self, String> {
        let model = make()?;
        Ok(Self {
            make,
            model,
            ports: ports
                .iter()
                .map(|(n, hi, lo, d)| Port {
                    name: n.to_string(),
                    width: hi + 1 - lo,
                    direction: *d,
                })
                .collect(),
            clock: None,
            inputs: BTreeMap::new(),
            cycle: 0,
            history: Vec::new(),
            points: BTreeMap::new(),
            next_point: 1,
            _ctx: std::marker::PhantomData,
        })
    }

    /// The clock input `tick` toggles.
    pub fn clock(mut self, port: &str) -> Self {
        self.clock = Some(port.to_string());
        self
    }

    pub fn cycle(&self) -> u64 {
        self.cycle
    }

    fn port(&self, name: &str) -> Result<&Port, String> {
        self.ports
            .iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("no port `{name}`; `ports` lists them"))
    }

    fn pin(&mut self, name: &str, v: u128) -> Result<(), String> {
        let p = self.port(name)?.clone();
        if !matches!(p.direction, PortDirection::Input | PortDirection::Inout) {
            return Err(format!("{name} is an output; only inputs can be set"));
        }
        if p.width < 128 && v >> p.width != 0 {
            return Err(format!(
                "{v} doesn't fit in {name} ({} bits)",
                p.width
            ));
        }
        let r = match p.width {
            0..=8 => self.model.pin(name, v as u8),
            9..=16 => self.model.pin(name, v as u16),
            17..=32 => self.model.pin(name, v as u32),
            33..=64 => self.model.pin(name, v as u64),
            _ => {
                return Err(format!(
                    "{name} is wider than 64 bits; set it from Rust"
                ));
            }
        };
        r.map_err(|e| e.to_string())?;
        self.inputs.insert(name.to_string(), v);
        Ok(())
    }

    /// The value of a port: outputs are read, inputs are the last value set.
    pub fn value(&self, name: &str) -> Result<Option<u128>, String> {
        let p = self.port(name)?;
        if matches!(p.direction, PortDirection::Input) {
            return Ok(self.inputs.get(name).copied());
        }
        let v = self.model.read(name).map_err(|e| e.to_string())?;
        Ok(value_u128(&v))
    }

    fn apply(&mut self, act: &Act) -> Result<(), String> {
        match act {
            Act::Set(n, v) => self.pin(n, *v),
            Act::Eval => {
                self.model.eval();
                Ok(())
            }
            Act::Tick => {
                let clk = self.clock.clone().ok_or(
                    "no clock: create the debugger with .clock(\"clk\")",
                )?;
                self.pin(&clk, 0)?;
                self.model.eval();
                self.pin(&clk, 1)?;
                self.model.eval();
                self.cycle += 1;
                Ok(())
            }
        }
    }

    fn act(&mut self, act: Act) -> Result<(), String> {
        self.apply(&act)?;
        self.history.push(act);
        Ok(())
    }

    /// A reason to stop after a cycle, if any (updates watches).
    fn check(&mut self) -> Result<Option<String>, String> {
        let mut why = None;
        let keys: Vec<u32> = self.points.keys().copied().collect();
        for k in keys {
            match self.points.get(&k) {
                Some(Point::Break(text, expr)) => {
                    let (text, expr) = (text.clone(), expr.clone());
                    // ports were checked when the breakpoint was set
                    let hit = expr.eval(&|s| self.value(s).ok().flatten());
                    if hit && why.is_none() {
                        why = Some(format!("breakpoint {k} (`{text}`)"));
                    }
                }
                Some(Point::Watch(name, last)) => {
                    let (name, last) = (name.clone(), *last);
                    let now = self.value(&name)?;
                    if now != last {
                        let w = self.port(&name)?.width;
                        let s = |v: Option<u128>| {
                            v.map_or_else(|| "?".into(), |v| show(w, v))
                        };
                        if why.is_none() {
                            why = Some(format!(
                                "watch {k}: {name} {} -> {}",
                                s(last),
                                s(now)
                            ));
                        }
                        self.points.insert(k, Point::Watch(name, now));
                    }
                }
                None => {}
            }
        }
        Ok(why)
    }

    fn back(&mut self, n: u64) -> Result<String, String> {
        let target = self.cycle.saturating_sub(n);
        let model = (self.make)()?;
        self.model = model;
        self.inputs.clear();
        self.cycle = 0;
        let old = std::mem::take(&mut self.history);
        for act in old {
            if matches!(act, Act::Tick) && self.cycle == target {
                break;
            }
            self.apply(&act)?;
            self.history.push(act);
        }
        // watches compare against the values here
        let keys: Vec<u32> = self.points.keys().copied().collect();
        for k in keys {
            if let Some(Point::Watch(name, _)) = self.points.get(&k) {
                let name = name.clone();
                let now = self.value(&name)?;
                self.points.insert(k, Point::Watch(name, now));
            }
        }
        Ok(format!("back at cycle {}", self.cycle))
    }

    /// Run one command; returns what to print. `Ok(None)`: quit.
    pub fn command(&mut self, line: &str) -> Result<Option<String>, String> {
        let line = line.trim();
        let (cmd, rest) =
            line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let count = |d: u64| -> Result<u64, String> {
            if rest.is_empty() {
                Ok(d)
            } else {
                rest.parse().map_err(|_| format!("`{rest}` is not a count"))
            }
        };
        let out = match cmd {
            "" => String::new(),
            "help" | "h" | "?" => HELP.to_string(),
            "tick" | "s" | "step" => {
                let n = count(1)?;
                let mut why = None;
                for _ in 0..n {
                    self.act(Act::Tick)?;
                    why = self.check()?;
                    if why.is_some() {
                        break;
                    }
                }
                match why {
                    Some(w) => format!("{w} at cycle {}", self.cycle),
                    None => format!("at cycle {}", self.cycle),
                }
            }
            "eval" => {
                self.act(Act::Eval)?;
                String::from("ok")
            }
            "set" | "poke" => {
                let (name, value) = rest
                    .split_once(char::is_whitespace)
                    .ok_or("set needs a port and a value, e.g. `set en 1`")?;
                let v = parse_number(value)?;
                self.act(Act::Set(name.to_string(), v))?;
                self.model.eval();
                format!("{name} = {}", show(self.port(name)?.width, v))
            }
            "print" | "p" => {
                if rest.is_empty() {
                    return Err("print needs a port".into());
                }
                let mut lines = Vec::new();
                for name in rest.split_whitespace() {
                    let w = self.port(name)?.width;
                    let v = self.value(name)?;
                    lines.push(format!(
                        "{name} = {}",
                        v.map_or_else(|| "(not set)".into(), |v| show(w, v))
                    ));
                }
                lines.join("\n")
            }
            "ports" => self
                .ports
                .iter()
                .map(|p| {
                    format!(
                        "  {:<16} {:>3} bit{}  {:?}",
                        p.name,
                        p.width,
                        if p.width == 1 { " " } else { "s" },
                        p.direction
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            "break" | "b" => {
                let expr = parse_expr(rest)?;
                for s in expr.signals() {
                    self.port(&s)?;
                }
                let k = self.next_point;
                self.next_point += 1;
                self.points.insert(k, Point::Break(rest.to_string(), expr));
                format!("breakpoint {k}: {rest}")
            }
            "watch" | "w" => {
                let now = self.value(rest)?;
                let k = self.next_point;
                self.next_point += 1;
                self.points.insert(k, Point::Watch(rest.to_string(), now));
                format!("watch {k}: {rest}")
            }
            "delete" | "d" => {
                if rest.is_empty() {
                    self.points.clear();
                } else {
                    let k: u32 = rest
                        .parse()
                        .map_err(|_| format!("`{rest}` is not an id"))?;
                    self.points
                        .remove(&k)
                        .ok_or(format!("no breakpoint or watch {k}"))?;
                }
                String::new()
            }
            "info" | "i" => {
                if self.points.is_empty() {
                    "no breakpoints or watches".into()
                } else {
                    self.points
                        .iter()
                        .map(|(k, p)| match p {
                            Point::Break(t, _) => format!("  {k}  break  {t}"),
                            Point::Watch(n, _) => format!("  {k}  watch  {n}"),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            "cycle" | "t" | "time" => format!("cycle {}", self.cycle),
            "back" => self.back(count(1)?)?,
            "quit" | "q" | "exit" => return Ok(None),
            other => {
                return Err(format!(
                    "unknown command `{other}`; `help` lists them"
                ));
            }
        };
        Ok(Some(out))
    }

    /// Run commands (one per line) and return the transcript, as the REPL
    /// would print it. Stops at `quit`.
    pub fn run_script(&mut self, script: &str) -> String {
        let mut out = String::new();
        for line in script.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            out.push_str(&format!("(rsvsim) {line}\n"));
            match self.command(line) {
                Ok(Some(text)) if !text.is_empty() => {
                    out.push_str(&text);
                    out.push('\n');
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => out.push_str(&format!("error: {e}\n")),
            }
        }
        out
    }

    /// Read commands from stdin (with a prompt on a terminal) until `quit`
    /// or end of input.
    pub fn repl(&mut self) {
        let tty = io::stdin().is_terminal();
        println!(
            "rsvsim model debugger at cycle {}; `help` lists the commands",
            self.cycle
        );
        let mut last = String::new();
        loop {
            if tty {
                print!("(rsvsim) ");
                let _ = io::stdout().flush();
            }
            let mut line = String::new();
            match io::stdin().lock().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let mut line = line.trim().to_string();
            if line.is_empty() {
                if !matches!(
                    last.split_whitespace().next(),
                    Some("tick" | "s" | "step")
                ) {
                    continue;
                }
                line = last.clone();
            }
            match self.command(&line) {
                Ok(Some(t)) if !t.is_empty() => println!("{t}"),
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => println!("error: {e}"),
            }
            last = line;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_show_and_combine() {
        assert_eq!(show(1, 1), "1");
        assert_eq!(show(8, 42), "8'h2a (42)");
        assert_eq!(words_u128(&[1, 2]), Some(1 | (2 << 32)));
        assert_eq!(words_u128(&[0, 0, 0, 0, 1]), None);
        assert_eq!(value_u128(&VerilatorValue::CData(7)), Some(7));
    }
}
