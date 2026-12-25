//! Shrinking random tests for `#[verilog]` models (F3, plan P3a).
//!
//! [`RandomTest`] drives a model with random input values, one set per clock
//! cycle, and calls your check after every cycle. When a check fails,
//! [proptest](https://docs.rs/proptest) shrinks the input sequence to the
//! shortest failing one (fewer cycles, smaller values). That minimal case is
//! then:
//!
//! - saved in `<dir>/<name>.json` and replayed first on every later run
//!   (commit the file to keep the regression case);
//! - replayed once more with tracing on, to write `<dir>/<name>.vcd`;
//! - written readably to `<dir>/<name>.txt` and returned in the error.
//!
//! ```no_run
//! # use rsvsim_random::RandomTest;
//! # use rsvsim_verilator::{AsDynamicVerilatedModel, AsVerilatedModel, VerilatorRuntime, tracing::OpenTrace};
//! # fn demo<'ctx, Acc>(runtime: &'ctx VerilatorRuntime, q: fn(&Acc) -> u8) -> Result<(), rsvsim_random::RandomTestError>
//! # where Acc: AsVerilatedModel<'ctx> + AsDynamicVerilatedModel<'ctx> + OpenTrace<'ctx> {
//! RandomTest::new("acc")
//!     .clock("clk")
//!     .reset_high("rst")
//!     .run::<Acc, u8>(runtime, || 0, |expected, acc, cycle| {
//!         *expected = if cycle["load"] == 1 {
//!             cycle["d"] as u8
//!         } else {
//!             expected.wrapping_add(cycle["en"] as u8)
//!         };
//!         if q(acc) == *expected {
//!             Ok(())
//!         } else {
//!             Err(format!("q is {}, expected {expected}", q(acc)))
//!         }
//!     })?;
//! # Ok(()) }
//! ```
//!
//! Each test case runs on a fresh model, so no state carries over between
//! cases. Input ports wider than 64 bits aren't randomized yet: hold them
//! with [`RandomTest::hold`] (they stay 0).

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    ops::{Index, RangeInclusive},
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
};

use proptest::{
    collection::vec,
    test_runner::{
        Config, RngAlgorithm, TestCaseError, TestError, TestRng, TestRunner,
    },
};
use rsvsim_verilator::{
    AsDynamicVerilatedModel, AsVerilatedModel, PortDirection,
    VerilatedModelConfig, VerilatorRuntime,
    dynamic::VerilatorValue,
    tracing::{OpenTrace, TraceWrite, Waveform},
};

/// One cycle's input values, passed to the check.
pub struct Cycle<'a> {
    /// 0 for the first cycle after reset.
    pub index: usize,
    names: &'a [String],
    values: &'a [u64],
}

impl Cycle<'_> {
    /// The value driven on input `port` in this cycle, if it is randomized.
    pub fn get(&self, port: &str) -> Option<u64> {
        self.names
            .iter()
            .position(|n| n == port)
            .map(|i| self.values[i])
    }

    /// The randomized inputs and their values, in port order.
    pub fn inputs(&self) -> impl Iterator<Item = (&str, u64)> {
        self.names
            .iter()
            .map(String::as_str)
            .zip(self.values.iter().copied())
    }
}

impl Index<&str> for Cycle<'_> {
    type Output = u64;

    /// # Panics
    /// If `port` is not a randomized input (like indexing a map).
    fn index(&self, port: &str) -> &u64 {
        match self.names.iter().position(|n| n == port) {
            Some(i) => &self.values[i],
            None => panic!(
                "`{port}` is not a randomized input (randomized: {})",
                self.names.join(", ")
            ),
        }
    }
}

/// A finished run with no failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Random cases run (shrinking runs not counted).
    pub cases: u32,
    /// Saved regression cases replayed first.
    pub regressions: usize,
}

/// A failing input sequence, shrunk.
#[derive(Clone, PartialEq, Eq)]
pub struct Failure {
    /// The test's name.
    pub name: String,
    /// The check's message (with the cycle it failed in).
    pub message: String,
    /// Names of the randomized inputs.
    pub inputs: Vec<String>,
    /// One value per input for each cycle, up to the failing one.
    pub sequence: Vec<Vec<u64>>,
    /// True when a saved regression case failed (no new search was run).
    pub from_regression_file: bool,
    /// The regression file holding this case.
    pub saved: Option<PathBuf>,
    /// The VCD trace of this case, when tracing worked.
    pub trace: Option<PathBuf>,
    /// The readable copy of this report.
    pub text_file: Option<PathBuf>,
}

impl Failure {
    /// The input sequence, one line per cycle.
    pub fn sequence_text(&self) -> String {
        let mut s = String::new();
        for (i, values) in self.sequence.iter().enumerate() {
            let parts: Vec<String> = self
                .inputs
                .iter()
                .zip(values)
                .map(|(n, v)| format!("{n}={v}"))
                .collect();
            s.push_str(&format!("  cycle {i}: {}\n", parts.join(" ")));
        }
        s
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.sequence.len();
        let what = if self.from_regression_file {
            "a saved regression case"
        } else {
            "shrunk to"
        };
        writeln!(
            f,
            "random test `{}` failed ({what} {n} cycle{}): {}",
            self.name,
            if n == 1 { "" } else { "s" },
            self.message
        )?;
        writeln!(f, "inputs after reset:")?;
        write!(f, "{}", self.sequence_text())?;
        if let Some(p) = &self.saved {
            writeln!(
                f,
                "saved in {} (replayed first on every run; commit it to keep it)",
                p.display()
            )?;
        }
        if let Some(p) = &self.trace {
            writeln!(f, "trace: {}", p.display())?;
        }
        Ok(())
    }
}

/// Why a random test stopped.
#[derive(Clone, PartialEq, Eq)]
pub enum RandomTestError {
    /// Bad options or a model that can't be built.
    Setup(String),
    /// The check failed; the minimal case is inside.
    Failed(Box<Failure>),
}

impl fmt::Display for RandomTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(m) => write!(f, "random test setup: {m}"),
            Self::Failed(x) => x.fmt(f),
        }
    }
}

/// Same as `Display`, so a test returning `Result<_, RandomTestError>`
/// prints the readable report.
impl fmt::Debug for RandomTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for RandomTestError {}

#[derive(Clone)]
struct Reset {
    port: String,
    active: u64,
}

/// Options for one random test. See the [crate docs](crate).
#[derive(Clone)]
pub struct RandomTest {
    name: String,
    clock: Option<String>,
    reset: Option<Reset>,
    reset_cycles: usize,
    hold: BTreeSet<String>,
    cycles: RangeInclusive<usize>,
    cases: u32,
    seed: Option<u64>,
    dir: PathBuf,
    trace: bool,
    config: VerilatedModelConfig,
}

impl RandomTest {
    /// `name` names the saved files (`<dir>/<name>.json`, `.vcd`, `.txt`).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            clock: None,
            reset: None,
            reset_cycles: 1,
            hold: BTreeSet::new(),
            cycles: 1..=50,
            cases: 256,
            seed: None,
            dir: PathBuf::from("random-tests"),
            trace: true,
            config: VerilatedModelConfig::default(),
        }
    }

    /// The clock input: each cycle sets the inputs, then evaluates with the
    /// clock at 0 and at 1, then calls the check. Without a clock each cycle
    /// is one evaluation (combinational designs).
    pub fn clock(mut self, port: impl Into<String>) -> Self {
        self.clock = Some(port.into());
        self
    }

    /// An active-high reset, held for [`reset_cycles`](Self::reset_cycles)
    /// cycles (inputs at 0) before the random cycles start.
    pub fn reset_high(mut self, port: impl Into<String>) -> Self {
        self.reset = Some(Reset {
            port: port.into(),
            active: 1,
        });
        self
    }

    /// An active-low reset (see [`reset_high`](Self::reset_high)).
    pub fn reset_low(mut self, port: impl Into<String>) -> Self {
        self.reset = Some(Reset {
            port: port.into(),
            active: 0,
        });
        self
    }

    /// Reset cycles before the random ones (default 1).
    pub fn reset_cycles(mut self, n: usize) -> Self {
        self.reset_cycles = n;
        self
    }

    /// Keep this input at 0 instead of randomizing it.
    pub fn hold(mut self, port: impl Into<String>) -> Self {
        self.hold.insert(port.into());
        self
    }

    /// Number of random cycles per case (default `1..=50`).
    pub fn cycles(mut self, range: RangeInclusive<usize>) -> Self {
        self.cycles = range;
        self
    }

    /// Random cases to run (default 256; `PROPTEST_CASES` is ignored).
    pub fn cases(mut self, n: u32) -> Self {
        self.cases = n;
        self
    }

    /// Fix the random seed, for a run that is the same every time.
    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = Some(seed);
        self
    }

    /// Folder for the regression file, trace and report (default
    /// `random-tests`, relative to the current folder).
    pub fn dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = dir.into();
        self
    }

    /// Write a VCD trace of the minimal case (default on). The model is then
    /// built with tracing.
    pub fn trace(mut self, on: bool) -> Self {
        self.trace = on;
        self
    }

    /// Model options (include folders, compiler, ...). Tracing is set by
    /// [`trace`](Self::trace).
    pub fn model_config(mut self, config: VerilatedModelConfig) -> Self {
        self.config = config;
        self
    }

    fn regression_file(&self) -> PathBuf {
        self.dir.join(format!("{}.json", self.name))
    }

    /// Run the saved regression cases, then `cases` random ones. `init`
    /// makes the check's state for each case (for example a reference
    /// model); `check` is called after every cycle and returns `Err` with a
    /// message when the design is wrong. A panic in `check` counts as a
    /// failure too.
    pub fn run<'ctx, M, S>(
        &self,
        runtime: &'ctx VerilatorRuntime,
        init: impl Fn() -> S,
        check: impl FnMut(&mut S, &M, &Cycle) -> Result<(), String>,
    ) -> Result<Report, RandomTestError>
    where
        M: AsVerilatedModel<'ctx>
            + AsDynamicVerilatedModel<'ctx>
            + OpenTrace<'ctx>,
    {
        let plan = self.plan(M::ports())?;
        let mut config = self.config.clone();
        config.enable_tracing = self.trace.then_some(Waveform::Vcd);
        // build (or load) the model once, so build errors are reported as such
        let first = runtime.create_model::<M>(&config).map_err(|e| {
            RandomTestError::Setup(format!("can't create the model: {e}"))
        })?;
        runtime.destroy_model(first);

        let sim = Sim {
            runtime,
            config: &config,
            plan: &plan,
            init: &init,
            check: RefCell::new(check),
        };

        let saved = load_regressions(&self.regression_file(), &plan.inputs)
            .map_err(RandomTestError::Setup)?;
        for seq in &saved {
            if let Err(message) = sim.run_case::<M>(seq, None) {
                return Err(self.failure(&sim, message, seq.clone(), true));
            }
        }

        let mut runner = self.runner();
        let strategy = vec(
            plan.widths
                .iter()
                .map(|&w| 0..=mask(w))
                .collect::<Vec<RangeInclusive<u64>>>(),
            self.cycles.clone(),
        );
        match runner.run(&strategy, |seq| {
            sim.run_case::<M>(&seq, None).map_err(TestCaseError::fail)
        }) {
            Ok(()) => Ok(Report {
                cases: self.cases,
                regressions: saved.len(),
            }),
            Err(TestError::Fail(reason, seq)) => {
                // the check's message for the minimal case (proptest's
                // reason adds its own wording)
                let message = sim
                    .run_case::<M>(&seq, None)
                    .err()
                    .unwrap_or_else(|| reason.to_string());
                Err(self.failure(&sim, message, seq, false))
            }
            Err(TestError::Abort(reason)) => {
                Err(RandomTestError::Setup(format!("stopped: {reason}")))
            }
        }
    }

    fn runner(&self) -> TestRunner {
        let config = Config {
            cases: self.cases,
            failure_persistence: None,
            ..Config::default()
        };
        match self.seed {
            Some(seed) => {
                let mut bytes = [0u8; 32];
                bytes[..8].copy_from_slice(&seed.to_le_bytes());
                TestRunner::new_with_rng(
                    config,
                    TestRng::from_seed(RngAlgorithm::ChaCha, &bytes),
                )
            }
            None => TestRunner::new(config),
        }
    }

    /// Check the port names and pick the inputs to randomize.
    fn plan(
        &self,
        ports: &[(&str, usize, usize, PortDirection)],
    ) -> Result<Plan, RandomTestError> {
        let all: BTreeMap<&str, usize> = ports
            .iter()
            .filter(|p| p.3 == PortDirection::Input)
            .map(|&(n, msb, lsb, _)| (n, msb + 1 - lsb))
            .collect();
        let mut named: Vec<&str> =
            self.hold.iter().map(String::as_str).collect();
        named.extend(self.clock.as_deref());
        named.extend(self.reset.as_ref().map(|r| r.port.as_str()));
        for n in named {
            if !all.contains_key(n) {
                let list: Vec<&str> = all.keys().copied().collect();
                return Err(RandomTestError::Setup(format!(
                    "`{n}` is not an input port (inputs: {})",
                    list.join(", ")
                )));
            }
        }
        if self.cycles.is_empty() {
            return Err(RandomTestError::Setup(
                "the cycle range is empty".into(),
            ));
        }
        let mut plan = Plan {
            clock: self.clock.clone(),
            reset: self.reset.clone(),
            reset_cycles: self.reset_cycles,
            widths_by_name: all
                .iter()
                .map(|(n, w)| (n.to_string(), *w))
                .collect(),
            inputs: Vec::new(),
            widths: Vec::new(),
        };
        let mut wide = Vec::new();
        for &(n, msb, lsb, dir) in ports {
            let w = msb + 1 - lsb;
            if dir != PortDirection::Input
                || self.hold.contains(n)
                || self.clock.as_deref() == Some(n)
                || self.reset.as_ref().is_some_and(|r| r.port == n)
            {
                continue;
            }
            if w > 64 {
                wide.push(n);
                continue;
            }
            plan.inputs.push(n.to_string());
            plan.widths.push(w);
        }
        if !wide.is_empty() {
            return Err(RandomTestError::Setup(format!(
                "inputs wider than 64 bits aren't randomized yet: hold them with \
                 .hold(..) ({})",
                wide.join(", ")
            )));
        }
        Ok(plan)
    }

    fn failure<'ctx, M, S, F>(
        &self,
        sim: &Sim<'_, 'ctx, S, F>,
        message: String,
        sequence: Vec<Vec<u64>>,
        from_regression_file: bool,
    ) -> RandomTestError
    where
        M: AsVerilatedModel<'ctx>
            + AsDynamicVerilatedModel<'ctx>
            + OpenTrace<'ctx>,
        F: FnMut(&mut S, &M, &Cycle) -> Result<(), String>,
    {
        let mut f = Failure {
            name: self.name.clone(),
            message,
            inputs: sim.plan.inputs.clone(),
            sequence,
            from_regression_file,
            saved: None,
            trace: None,
            text_file: None,
        };
        let dir_ok = fs::create_dir_all(&self.dir).is_ok();
        if dir_ok {
            let file = self.regression_file();
            if from_regression_file
                || save_regression(&file, &f.inputs, &f.sequence).is_ok()
            {
                f.saved = Some(file);
            }
            if self.trace {
                let vcd = self.dir.join(format!("{}.vcd", self.name));
                let _ = sim.run_case::<M>(&f.sequence, Some(&vcd));
                if vcd.is_file() {
                    f.trace = Some(vcd);
                }
            }
            let txt = self.dir.join(format!("{}.txt", self.name));
            if fs::write(&txt, f.to_string()).is_ok() {
                f.text_file = Some(txt);
            }
        }
        RandomTestError::Failed(Box::new(f))
    }
}

/// Resolved ports.
struct Plan {
    clock: Option<String>,
    reset: Option<Reset>,
    reset_cycles: usize,
    widths_by_name: BTreeMap<String, usize>,
    inputs: Vec<String>,
    widths: Vec<usize>,
}

fn mask(width: usize) -> u64 {
    if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

struct Sim<'a, 'ctx, S, F> {
    runtime: &'ctx VerilatorRuntime,
    config: &'a VerilatedModelConfig,
    plan: &'a Plan,
    init: &'a dyn Fn() -> S,
    check: RefCell<F>,
}

impl<'ctx, S, F> Sim<'_, 'ctx, S, F> {
    /// [`run_case`](Self::run_case), with a panic in the check turned into
    /// an error.
    fn run_case<M>(
        &self,
        seq: &[Vec<u64>],
        trace: Option<&Path>,
    ) -> Result<(), String>
    where
        M: AsVerilatedModel<'ctx>
            + AsDynamicVerilatedModel<'ctx>
            + OpenTrace<'ctx>,
        F: FnMut(&mut S, &M, &Cycle) -> Result<(), String>,
    {
        panic::catch_unwind(AssertUnwindSafe(|| {
            self.run_case_unguarded::<M>(seq, trace)
        }))
        .unwrap_or_else(|p| {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "the check panicked".into());
            Err(format!("panicked: {msg}"))
        })
    }

    /// Reset, then the cycles of `seq`; stops at the first failing check.
    fn run_case_unguarded<M>(
        &self,
        seq: &[Vec<u64>],
        trace: Option<&Path>,
    ) -> Result<(), String>
    where
        M: AsVerilatedModel<'ctx>
            + AsDynamicVerilatedModel<'ctx>
            + OpenTrace<'ctx>,
        F: FnMut(&mut S, &M, &Cycle) -> Result<(), String>,
    {
        let mut model = self
            .runtime
            .create_model::<M>(self.config)
            .map_err(|e| format!("can't create the model: {e}"))?;
        let mut tf = trace.map(|p| model.open_trace(p));
        let result = self.drive(&mut model, seq, &mut tf);
        if let Some(t) = tf {
            t.close();
        }
        self.runtime.destroy_model(model);
        result
    }

    fn drive<M>(
        &self,
        model: &mut M,
        seq: &[Vec<u64>],
        trace: &mut Option<M::Trace>,
    ) -> Result<(), String>
    where
        M: AsVerilatedModel<'ctx>
            + AsDynamicVerilatedModel<'ctx>
            + OpenTrace<'ctx>,
        F: FnMut(&mut S, &M, &Cycle) -> Result<(), String>,
    {
        let plan = self.plan;
        let mut time = 0u64;
        let mut step = |model: &mut M| -> Result<(), String> {
            match &plan.clock {
                Some(clk) => {
                    for level in [0, 1] {
                        pin(model, plan, clk, level)?;
                        AsDynamicVerilatedModel::eval(model);
                        if let Some(t) = trace.as_mut() {
                            t.dump(time);
                        }
                        time += 1;
                    }
                }
                None => {
                    AsDynamicVerilatedModel::eval(model);
                    if let Some(t) = trace.as_mut() {
                        t.dump(time);
                    }
                    time += 1;
                }
            }
            Ok(())
        };
        if let Some(r) = &plan.reset {
            pin(model, plan, &r.port, r.active)?;
            for _ in 0..plan.reset_cycles.max(1) {
                step(model)?;
            }
            pin(model, plan, &r.port, r.active ^ 1)?;
        }
        let mut state = (self.init)();
        let mut check = self.check.borrow_mut();
        for (index, values) in seq.iter().enumerate() {
            for (name, &v) in plan.inputs.iter().zip(values) {
                pin(model, plan, name, v)?;
            }
            step(model)?;
            let cycle = Cycle {
                index,
                names: &plan.inputs,
                values,
            };
            (*check)(&mut state, model, &cycle)
                .map_err(|m| format!("cycle {index}: {m}"))?;
        }
        Ok(())
    }
}

/// Set an input with the value type its width needs.
fn pin<'ctx, M: AsDynamicVerilatedModel<'ctx>>(
    model: &mut M,
    plan: &Plan,
    port: &str,
    value: u64,
) -> Result<(), String> {
    let width = plan.widths_by_name.get(port).copied().unwrap_or(64);
    let v = value & mask(width);
    let value: VerilatorValue<'ctx> = if width <= 8 {
        VerilatorValue::CData(v as u8)
    } else if width <= 16 {
        VerilatorValue::SData(v as u16)
    } else if width <= 32 {
        VerilatorValue::IData(v as u32)
    } else {
        VerilatorValue::QData(v)
    };
    model
        .pin(port, value)
        .map_err(|e| format!("can't set `{port}`: {e}"))
}

/// Saved cases: `{"cases": [[{"port": value, ...}, ...], ...]}`. Ports are
/// matched by name, so adding or removing a port keeps old cases usable
/// (missing ports are 0).
fn load_regressions(
    file: &Path,
    inputs: &[String],
) -> Result<Vec<Vec<Vec<u64>>>, String> {
    let text = match fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(e) => return Err(format!("can't read {}: {e}", file.display())),
    };
    let bad = || format!("{} is not a regression file", file.display());
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", bad()))?;
    let cases = v.get("cases").and_then(|c| c.as_array()).ok_or_else(bad)?;
    let mut out = Vec::new();
    for case in cases {
        let cycles = case.as_array().ok_or_else(bad)?;
        let mut seq = Vec::new();
        for cycle in cycles {
            let map = cycle.as_object().ok_or_else(bad)?;
            seq.push(
                inputs
                    .iter()
                    .map(|n| map.get(n).and_then(|x| x.as_u64()).unwrap_or(0))
                    .collect(),
            );
        }
        out.push(seq);
    }
    Ok(out)
}

fn save_regression(
    file: &Path,
    inputs: &[String],
    seq: &[Vec<u64>],
) -> Result<(), String> {
    let mut v = match fs::read_to_string(file) {
        Ok(t) => serde_json::from_str::<serde_json::Value>(&t)
            .map_err(|e| e.to_string())?,
        Err(_) => serde_json::json!({ "cases": [] }),
    };
    let case: Vec<serde_json::Value> = seq
        .iter()
        .map(|values| {
            let m: serde_json::Map<String, serde_json::Value> = inputs
                .iter()
                .zip(values)
                .map(|(n, &x)| (n.clone(), x.into()))
                .collect();
            serde_json::Value::Object(m)
        })
        .collect();
    let cases = v
        .get_mut("cases")
        .and_then(|c| c.as_array_mut())
        .ok_or("no `cases` list")?;
    let case = serde_json::Value::Array(case);
    if !cases.contains(&case) {
        cases.push(case);
    }
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    fs::write(file, text + "\n").map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        assert_eq!(mask(1), 1);
        assert_eq!(mask(8), 255);
        assert_eq!(mask(64), u64::MAX);
    }

    #[test]
    fn regression_file_round_trip_matches_ports_by_name() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("t.json");
        let inputs = vec!["a".to_string(), "b".to_string()];
        assert!(load_regressions(&f, &inputs).unwrap().is_empty());
        save_regression(&f, &inputs, &[vec![1, 2], vec![3, 4]]).unwrap();
        save_regression(&f, &inputs, &[vec![1, 2], vec![3, 4]]).unwrap();
        assert_eq!(
            load_regressions(&f, &inputs).unwrap(),
            [vec![vec![1, 2], vec![3, 4]]]
        );
        // a new port `c` reads as 0; order follows the current ports
        let now = vec!["c".to_string(), "b".to_string(), "a".to_string()];
        assert_eq!(
            load_regressions(&f, &now).unwrap(),
            [vec![vec![0, 2, 1], vec![0, 4, 3]]]
        );
        fs::write(&f, "[]").unwrap();
        assert!(load_regressions(&f, &inputs).is_err());
    }

    #[test]
    fn report_lists_each_cycle() {
        let f = Failure {
            name: "acc".into(),
            message: "cycle 1: q is 0, expected 100".into(),
            inputs: vec!["d".into(), "load".into()],
            sequence: vec![vec![99, 1], vec![0, 0]],
            from_regression_file: false,
            saved: Some("random-tests/acc.json".into()),
            trace: None,
            text_file: None,
        };
        let s = f.to_string();
        assert!(s.contains("shrunk to 2 cycles"), "{s}");
        assert!(
            s.contains("  cycle 0: d=99 load=1\n  cycle 1: d=0 load=0\n"),
            "{s}"
        );
        assert!(s.contains("saved in random-tests/acc.json"), "{s}");
    }
}
