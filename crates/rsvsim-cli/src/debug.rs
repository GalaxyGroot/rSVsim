//! `rsvsim debug` (P7): an interactive step-through debugger for SV
//! testbenches, at time-slot level.
//!
//! The testbench is built with VPI and public signals and linked with
//! rsvsim's own main loop (`debug_main.cpp`). That program advances one time
//! slot at a time and answers commands on stdin; its replies are stdout lines
//! marked with "\x1e@rsv ", so the testbench's own output passes through.
//!
//! Stepping back restarts the simulation and replays it to the earlier time
//! slot (with the same pokes): Verilator is deterministic, and its
//! `--savable` snapshots can't be used with `--timing`.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitCode, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

use rsvsim_project::Project;
use rsvsim_toolchain::docker;
use rsvsim_wave::history;

use crate::{
    cli::{BuildArgs, Purpose},
    output::CmdResult,
    sim::{self, Global},
    wave,
    wavedata::{self, Expr, Val, Zs, format_time, parse_number, parse_time},
};

const MAIN_CPP: &str = include_str!("debug_main.cpp");
const MARK: &str = "\x1e@rsv ";

/// One line of output: plain text, or a JSON event `{"say": text}` in
/// `--machine` mode (what `rsvsim-vision --live` reads).
macro_rules! say {
    ($s:expr, $($arg:tt)*) => { $s.say(&format!($($arg)*)) };
}

/// Write one JSON event line (machine mode).
fn emit(v: serde_json::Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

pub fn main_cpp_path(p: &Project) -> PathBuf {
    p.build_dir
        .join(p.name())
        .join(Purpose::Debug.obj_dir())
        .join("rsvsim_debug_main.cpp")
}

/// Write the main loop for this top (only when it changed, so a rebuild
/// doesn't recompile it).
pub fn write_main_cpp(p: &Project) -> Result<(), String> {
    let path = main_cpp_path(p);
    let text = MAIN_CPP.replace("@TOP@", &p.name());
    if fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)
            .map_err(|e| format!("can't create {}: {e}", d.display()))?;
    }
    fs::write(&path, text)
        .map_err(|e| format!("can't write {}: {e}", path.display()))
}

/// How to start the simulation: the program itself, or in its container.
struct Program {
    exe: PathBuf,
    args: Vec<String>,
    docker: Option<sim::DockerCtx>,
}

impl Program {
    fn command(&self) -> Result<Command, String> {
        Ok(match &self.docker {
            None => {
                let mut c = Command::new(&self.exe);
                c.args(&self.args);
                c
            }
            Some(ctx) => {
                let mut c = Command::new(&ctx.docker);
                c.args(ctx.run.interactive(&self.exe, &self.args)?);
                c
            }
        })
    }
}

/// How long a simulation that has ended may take to close its files.
const CLOSING: Duration = Duration::from_secs(30);

/// One running simulation.
struct Sim {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<String>,
    /// While true, the testbench's output is hidden (replaying).
    quiet: Arc<AtomicBool>,
}

impl Sim {
    fn start(
        program: &Program,
        machine: bool,
    ) -> Result<(Self, Vec<String>), String> {
        let mut command = program.command()?;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!("can't run {}: {e}", command.get_program().display())
            })?;
        let stdin = child.stdin.take().ok_or("no stdin for the simulation")?;
        let stdout =
            child.stdout.take().ok_or("no stdout for the simulation")?;
        let (tx, replies) = channel();
        let quiet = Arc::new(AtomicBool::new(false));
        let q = quiet.clone();
        // file names from the container become this computer's
        let root = program.docker.as_ref().map(|ctx| ctx.run.host_root.clone());
        thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match r.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let mut line = String::from_utf8_lossy(&buf);
                if let Some(root) = &root {
                    line = docker::to_host_text(root, &line).into();
                }
                let line = line.trim_end_matches(['\n', '\r']);
                let (text, reply) = match line.find(MARK) {
                    Some(i) => (&line[..i], Some(&line[i + MARK.len()..])),
                    None => (line, None),
                };
                if !q.load(Ordering::SeqCst)
                    && (reply.is_none() || !text.is_empty())
                {
                    if machine {
                        emit(serde_json::json!({ "out": text }));
                    } else {
                        let mut out = io::stdout().lock();
                        let _ = writeln!(out, "{text}");
                        let _ = out.flush();
                    }
                }
                if let Some(rep) = reply
                    && tx.send(rep.to_string()).is_err()
                {
                    break;
                }
            }
        });
        let sim = Self {
            child,
            stdin,
            replies,
            quiet,
        };
        let ready = sim.recv()?;
        let words: Vec<String> =
            ready.split_whitespace().map(String::from).collect();
        if words.first().map(String::as_str) != Some("ready") {
            return Err(format!("the simulation didn't start: {ready}"));
        }
        Ok((sim, words))
    }

    fn recv(&self) -> Result<String, String> {
        self.replies
            .recv()
            .map_err(|_| "the simulation exited".to_string())
    }

    /// Send one command and return its reply.
    fn ask(&mut self, cmd: &str) -> Result<String, String> {
        writeln!(self.stdin, "{cmd}")
            .and_then(|_| self.stdin.flush())
            .map_err(|_| "the simulation exited".to_string())?;
        let r = self.recv()?;
        match r.strip_prefix("error ") {
            Some(e) => Err(e.to_string()),
            None => Ok(r),
        }
    }

    fn stop(mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        let _ = self.recv();
        // it still has to write the end of its trace
        let end = Instant::now() + CLOSING;
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < end
        {
            thread::sleep(Duration::from_millis(1));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

enum Point {
    Break { text: String, cpp: Vec<u32> },
    Watch { signal: String, cpp: u32 },
}

struct Session {
    sim: Option<Sim>,
    program: Program,
    /// Zeptoseconds per simulation time unit (the time precision).
    unit: Zs,
    signals: Vec<(String, u32)>,
    points: BTreeMap<u32, Point>,
    next_point: u32,
    next_cpp: u32,
    /// Pokes so far, with the time slot they were made at (for `back`).
    pokes: Vec<(u64, String, String)>,
    slot: u64,
    time: u64,
    trace_root: PathBuf,
    /// `--machine`: JSON events for `rsvsim-vision --live`, and every
    /// signal's changes recorded (probed).
    machine: bool,
    /// The commands so far, for `history`.
    typed: Vec<String>,
}

/// A stop the simulation reported: `stopped TIME SLOT REASON...`.
struct Stopped {
    time: u64,
    slot: u64,
    reason: Vec<String>,
}

fn parse_stopped(r: &str) -> Result<Stopped, String> {
    // the file of a `$stop` may have spaces in its name
    let w: Vec<&str> = match r.splitn(5, ' ').collect::<Vec<_>>() {
        w if w.get(3) == Some(&"stop") => w,
        _ => r.split_whitespace().collect(),
    };
    match w.as_slice() {
        ["stopped", t, s, reason @ ..] => Ok(Stopped {
            time: t.parse().map_err(|_| format!("bad reply {r}"))?,
            slot: s.parse().map_err(|_| format!("bad reply {r}"))?,
            reason: reason.iter().map(|s| s.to_string()).collect(),
        }),
        _ => Err(format!("unexpected reply from the simulation: {r}")),
    }
}

pub const HELP: &str = "\
commands (time slot = one simulation time step with activity):
  step|s [N]          advance N time slots (default 1)
  until|u TIME        run up to TIME (1200ns, 1.5us, or simulation units)
  continue|c          run to the next breakpoint, watch, $stop or the end
  break|b COND        stop when COND holds, e.g. b dut.count>=8 && err
  watch|w SIGNAL      stop when SIGNAL changes
  delete|d [ID]       delete a breakpoint/watch (all without ID)
  info|i              list breakpoints and watches
  print|p SIGNAL...   show values
  set SIGNAL VALUE    set a signal (42, 0x2a, 8'h2a), at its driver
  signals [TEXT]      list the signals (names containing TEXT)
  time|t              the current time
  back [N]            step back N time slots (replays from the start)
  wave                open the trace (with --trace) in the waveform viewer
  history             list the commands typed
  history save FILE   save them (-commands) or, in rsvsim-vision, the whole
                      console to FILE; -force replaces a file
  !COMMAND            run a shell command, e.g. !ls (Windows: cmd /C)
  quit|q              end the simulation
An empty line repeats step/continue. Signal names may be any end of the full
name; the shallowest match wins.";

impl Session {
    fn say(&self, text: &str) {
        if self.machine {
            emit(serde_json::json!({ "say": text }));
        } else {
            println!("{text}");
        }
    }

    /// Probe every signal (machine mode), so the window gets their changes.
    fn probe_all(&mut self) -> Result<(), String> {
        if !self.machine {
            return Ok(());
        }
        let names: Vec<String> =
            self.signals.iter().map(|(n, _)| n.clone()).collect();
        for (i, n) in names.iter().enumerate() {
            self.sim()?.ask(&format!("probe {i} {n}"))?;
        }
        Ok(())
    }

    /// The recorded changes since the last call: (signal index, time, bits).
    fn drain(&mut self) -> Result<Vec<(usize, u64, String)>, String> {
        let sim = self.sim()?;
        writeln!(sim.stdin, "changes")
            .and_then(|_| sim.stdin.flush())
            .map_err(|_| "the simulation exited".to_string())?;
        let mut out = Vec::new();
        loop {
            let r = sim.recv()?;
            if r == "end" {
                break;
            }
            let w: Vec<&str> = r.split_whitespace().collect();
            if let ["chg", i, t, b] = w.as_slice()
                && let (Ok(i), Ok(t)) = (i.parse(), t.parse())
            {
                out.push((i, t, b.to_string()));
            }
        }
        Ok(out)
    }

    /// Send the recorded changes to the window (machine mode).
    fn send_changes(&mut self) -> Result<(), String> {
        if !self.machine {
            return Ok(());
        }
        let ch = self.drain()?;
        if !ch.is_empty() {
            emit(serde_json::json!({ "changes": ch }));
        }
        Ok(())
    }

    fn points_json(&self) -> serde_json::Value {
        self.points
            .iter()
            .map(|(k, p)| match p {
                Point::Break { text, .. } => {
                    serde_json::json!({ "id": k, "kind": "break", "text": text })
                }
                Point::Watch { signal, .. } => serde_json::json!({
                    "id": k, "kind": "watch", "text": self.short(signal)
                }),
            })
            .collect()
    }

    fn sim(&mut self) -> Result<&mut Sim, String> {
        self.sim
            .as_mut()
            .ok_or_else(|| "the simulation has ended".to_string())
    }

    fn now(&self) -> String {
        format_time(Zs::from(self.time) * self.unit)
    }

    fn resolve(&self, name: &str) -> Result<String, String> {
        let full = wavedata::resolve_name(
            self.signals.iter().map(|(n, _)| n.as_str()),
            name,
        )?;
        Ok(full)
    }

    fn width(&self, full: &str) -> u32 {
        self.signals
            .iter()
            .find(|(n, _)| n == full)
            .map_or(0, |(_, w)| *w)
    }

    fn peek(&mut self, full: &str) -> Result<Val, String> {
        let r = self.sim()?.ask(&format!("peek {full}"))?;
        let w: Vec<&str> = r.split_whitespace().collect();
        match w.as_slice() {
            ["value", _, bits] => Ok(Val::Bits((*bits).into())),
            _ => Err(format!("unexpected reply: {r}")),
        }
    }

    fn short(&self, full: &str) -> String {
        full.strip_prefix("TOP.").unwrap_or(full).to_string()
    }

    fn report(&mut self, s: Stopped) -> Result<(), String> {
        self.time = s.time;
        self.slot = s.slot;
        if self.machine {
            let r = &s.reason;
            let kind = r.first().map_or("step", String::as_str);
            let mut ev = serde_json::json!({
                "time": s.time, "slot": s.slot, "reason": kind,
            });
            if kind == "stop"
                && let Some((file, line)) =
                    r.get(1).and_then(|w| w.rsplit_once(':'))
            {
                ev["file"] = file.into();
                ev["line"] = line.parse::<u64>().unwrap_or(0).into();
            }
            emit(serde_json::json!({ "stop": ev }));
        }
        let at = self.now();
        let r: Vec<&str> = s.reason.iter().map(String::as_str).collect();
        let cpp_owner = |id: u32, pts: &BTreeMap<u32, Point>| {
            pts.iter().find_map(|(k, p)| match p {
                Point::Break { cpp, .. } if cpp.contains(&id) => Some(*k),
                Point::Watch { cpp, .. } if *cpp == id => Some(*k),
                _ => None,
            })
        };
        match r.as_slice() {
            ["break", id] => {
                let id: u32 = id.parse().unwrap_or(0);
                match cpp_owner(id, &self.points)
                    .and_then(|k| self.points.get(&k).map(|p| (k, p)))
                {
                    Some((k, Point::Break { text, .. })) => {
                        say!(self, "breakpoint {k} (`{text}`) at {at}")
                    }
                    _ => say!(self, "breakpoint at {at}"),
                }
            }
            ["watch", id, old, new] => {
                let id: u32 = id.parse().unwrap_or(0);
                let k = cpp_owner(id, &self.points).unwrap_or(0);
                let name = match self.points.get(&k) {
                    Some(Point::Watch { signal, .. }) => self.short(signal),
                    _ => "?".into(),
                };
                say!(
                    self,
                    "watch {k}: {name} {} -> {} at {at}",
                    Val::Bits((*old).into()).show(),
                    Val::Bits((*new).into()).show()
                );
            }
            ["stop", where_] => {
                let shown =
                    match (where_.rsplit_once(':'), std::env::current_dir()) {
                        (Some((file, line)), Ok(cwd)) => format!(
                            "{}:{line}",
                            crate::render::display_path(Path::new(file), &cwd)
                        ),
                        _ => where_.to_string(),
                    };
                say!(self, "$stop at {shown}, {at}");
            }
            ["finish"] => {
                say!(
                    self,
                    "$finish at {at}; you can still print signals, go back, or quit"
                )
            }
            ["end"] => say!(self, "nothing left to simulate at {at}"),
            _ => say!(self, "at {at}"),
        }
        Ok(())
    }

    fn go(&mut self, cmd: &str) -> Result<(), String> {
        let r = self.sim()?.ask(cmd)?;
        let s = parse_stopped(&r)?;
        self.send_changes()?;
        self.report(s)
    }

    /// A condition as lines for the simulation's `break` command, one per
    /// `||` alternative: `NAME OP VALUE & NAME OP VALUE`.
    fn break_lines(&self, text: &str) -> Result<Vec<String>, String> {
        let expr: Expr = wavedata::parse_expr(text)?;
        let mut lines = Vec::new();
        for all in &expr.any_of {
            let mut parts = Vec::new();
            for c in all {
                let full = self.resolve(&c.signal)?;
                if self.width(&full) > 64 {
                    return Err(format!(
                        "{} is wider than 64 bits",
                        self.short(&full)
                    ));
                }
                let v = u64::try_from(c.value).map_err(|_| {
                    format!("{} is too large (64 bits at most)", c.value)
                })?;
                let op = c.op.text();
                parts.push(format!("{full} {op} {v}"));
            }
            lines.push(parts.join(" & "));
        }
        Ok(lines)
    }

    /// Send a condition to the simulation; returns its ids there.
    fn arm_break(&mut self, text: &str) -> Result<Vec<u32>, String> {
        let mut cpp = Vec::new();
        for line in self.break_lines(text)? {
            let id = self.next_cpp;
            self.next_cpp += 1;
            self.sim()?.ask(&format!("break {id} {line}"))?;
            cpp.push(id);
        }
        Ok(cpp)
    }

    fn add_break(&mut self, text: &str) -> Result<(), String> {
        let cpp = self.arm_break(text)?;
        let k = self.next_point;
        self.next_point += 1;
        say!(self, "breakpoint {k}: {text}");
        self.points.insert(
            k,
            Point::Break {
                text: text.to_string(),
                cpp,
            },
        );
        Ok(())
    }

    fn add_watch(&mut self, name: &str) -> Result<(), String> {
        let full = self.resolve(name)?;
        let id = self.next_cpp;
        self.next_cpp += 1;
        self.sim()?.ask(&format!("watch {id} {full}"))?;
        let k = self.next_point;
        self.next_point += 1;
        say!(self, "watch {k}: {}", self.short(&full));
        self.points.insert(
            k,
            Point::Watch {
                signal: full,
                cpp: id,
            },
        );
        Ok(())
    }

    fn delete(&mut self, id: Option<u32>) -> Result<(), String> {
        let keys: Vec<u32> = match id {
            Some(k) if self.points.contains_key(&k) => vec![k],
            Some(k) => return Err(format!("no breakpoint or watch {k}")),
            None => self.points.keys().copied().collect(),
        };
        for k in keys {
            if let Some(p) = self.points.remove(&k) {
                let ids = match p {
                    Point::Break { cpp, .. } => cpp,
                    Point::Watch { cpp, .. } => vec![cpp],
                };
                for i in ids {
                    self.sim()?.ask(&format!("delete {i}"))?;
                }
            }
        }
        Ok(())
    }

    /// Re-create breakpoints and watches in a fresh simulation.
    fn rearm(&mut self) -> Result<(), String> {
        let old = std::mem::take(&mut self.points);
        for (k, p) in old {
            match &p {
                Point::Break { text, .. } => {
                    let cpp = self.arm_break(text)?;
                    self.points.insert(
                        k,
                        Point::Break {
                            text: text.clone(),
                            cpp,
                        },
                    );
                }
                Point::Watch { signal, .. } => {
                    let id = self.next_cpp;
                    self.next_cpp += 1;
                    self.sim()?.ask(&format!("watch {id} {signal}"))?;
                    self.points.insert(
                        k,
                        Point::Watch {
                            signal: signal.clone(),
                            cpp: id,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    fn back(&mut self, n: u64) -> Result<(), String> {
        let target = self.slot.saturating_sub(n);
        if let Some(s) = self.sim.take() {
            s.stop();
        }
        let (mut sim, _) = Sim::start(&self.program, self.machine)?;
        sim.quiet.store(true, Ordering::SeqCst);
        self.pokes.retain(|(s, _, _)| *s <= target);
        let mut slot = 0u64;
        let mut time = 0u64;
        for (s, name, hex) in self.pokes.clone() {
            if s > slot {
                let st =
                    parse_stopped(&sim.ask(&format!("skip {}", s - slot))?)?;
                (slot, time) = (st.slot, st.time);
            }
            sim.ask(&format!("poke {name} {hex}"))?;
        }
        if target > slot {
            let st =
                parse_stopped(&sim.ask(&format!("skip {}", target - slot))?)?;
            (slot, time) = (st.slot, st.time);
        }
        sim.quiet.store(false, Ordering::SeqCst);
        self.sim = Some(sim);
        self.slot = slot;
        self.time = time;
        self.rearm()?;
        if self.machine {
            // the window keeps its history up to here; the new run's
            // replayed changes are dropped
            self.probe_all()?;
            self.drain()?;
            emit(
                serde_json::json!({ "reset": { "time": time, "slot": slot } }),
            );
        }
        say!(self, "back at {} (time slot {slot})", self.now());
        Ok(())
    }

    /// `!COMMAND`: run a shell command in the current folder. In the
    /// terminal it gets the terminal (interactive programs work); in
    /// machine mode its output comes back as `out` events. (The window runs
    /// `!` commands itself, so it can stream and stop them.)
    fn shell(&mut self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Err("give a shell command after `!`, e.g. `!ls`".into());
        }
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(text);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.arg("-c").arg(text);
            c
        };
        let status = if self.machine {
            let o = cmd
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("can't start the shell: {e}"))?;
            for line in String::from_utf8_lossy(&o.stdout)
                .lines()
                .chain(String::from_utf8_lossy(&o.stderr).lines())
            {
                emit(serde_json::json!({ "out": line }));
            }
            o.status
        } else {
            cmd.status()
                .map_err(|e| format!("can't start the shell: {e}"))?
        };
        match status.code() {
            Some(0) => Ok(()),
            Some(c) => Err(format!("exit status {c}")),
            None => Err("the shell command was stopped".into()),
        }
    }

    /// `history` in a terminal, which has the output itself.
    fn history(&self, request: history::Request) -> Result<(), String> {
        let typed = self.typed.iter().map(String::as_str);
        match request {
            history::Request::List => {
                for l in history::list(typed) {
                    say!(self, "{l}");
                }
            }
            history::Request::Save {
                path,
                commands: true,
                force,
            } => {
                let text = history::script(typed);
                say!(self, "{}", history::save(&path, &text, force)?);
            }
            history::Request::Save { .. } => {
                return Err("the terminal has the output, not rsvsim; save the commands with `history save -commands FILE`".into());
            }
        }
        Ok(())
    }

    /// Run one command line. `Ok(false)` ends the session.
    fn command(&mut self, line: &str) -> Result<bool, String> {
        let line = line.trim();
        let (cmd, rest) =
            line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        if let Some(text) = line.strip_prefix('!') {
            self.shell(text.trim())?;
            return Ok(true);
        }
        if let Some(request) = history::parse(line) {
            self.history(request?)?;
            return Ok(true);
        }
        let count = |default: u64| -> Result<u64, String> {
            if rest.is_empty() {
                Ok(default)
            } else {
                rest.parse().map_err(|_| format!("`{rest}` is not a count"))
            }
        };
        match cmd {
            "" => {}
            "help" | "h" | "?" => say!(self, "{HELP}"),
            "step" | "s" => {
                let n = count(1)?;
                self.go(&format!("step {n}"))?;
            }
            "until" | "u" => {
                if rest.is_empty() {
                    return Err(
                        "until needs a time, e.g. `until 1200ns`".into()
                    );
                }
                let t = parse_time(rest, self.unit)? / self.unit;
                let t = u64::try_from(t)
                    .map_err(|_| "time too large".to_string())?;
                self.go(&format!("until {t}"))?;
            }
            "continue" | "c" | "cont" => self.go("cont")?,
            "break" | "b" => {
                if rest.is_empty() {
                    return Err(
                        "break needs a condition, e.g. `b dut.count==8`".into(),
                    );
                }
                self.add_break(rest)?;
            }
            "watch" | "w" => self.add_watch(rest)?,
            "delete" | "d" => {
                let id = if rest.is_empty() {
                    None
                } else {
                    Some(
                        rest.parse()
                            .map_err(|_| format!("`{rest}` is not an id"))?,
                    )
                };
                self.delete(id)?;
            }
            "info" | "i" => {
                if self.points.is_empty() {
                    say!(self, "no breakpoints or watches");
                }
                for (k, p) in &self.points {
                    match p {
                        Point::Break { text, .. } => {
                            say!(self, "  {k}  break  {text}")
                        }
                        Point::Watch { signal, .. } => {
                            say!(self, "  {k}  watch  {}", self.short(signal))
                        }
                    }
                }
            }
            "print" | "p" => {
                if rest.is_empty() {
                    return Err("print needs a signal".into());
                }
                for name in rest.split_whitespace() {
                    let full = self.resolve(name)?;
                    let v = self.peek(&full)?;
                    if self.machine
                        && let Val::Bits(b) = &v
                    {
                        emit(serde_json::json!({
                            "value": { "name": full, "bits": b.to_string() }
                        }));
                    }
                    say!(self, "{} = {}", self.short(&full), v.show());
                }
            }
            "set" | "poke" => {
                let (name, value) = rest
                    .split_once(char::is_whitespace)
                    .ok_or("set needs a signal and a value, e.g. `set dut.count 5`")?;
                let full = self.resolve(name)?;
                let n = parse_number(value)?;
                let hex = format!("{n:x}");
                self.sim()?.ask(&format!("poke {full} {hex}"))?;
                self.pokes.push((self.slot, full.clone(), hex));
                self.send_changes()?;
                let v = self.peek(&full)?;
                say!(self, "{} = {}", self.short(&full), v.show());
            }
            "signals" | "list" => {
                for (n, w) in &self.signals {
                    if rest.is_empty() || n.contains(rest) {
                        say!(
                            self,
                            "  {:<40} {w} bit{}",
                            self.short(n),
                            if *w == 1 { "" } else { "s" }
                        );
                    }
                }
            }
            "time" | "t" => {
                say!(self, "{} (time slot {})", self.now(), self.slot)
            }
            "back" => {
                let n = count(1)?;
                self.back(n)?;
            }
            "wave" => match wave::latest_trace(&self.trace_root) {
                Some(f) => {
                    let config = sim::load_config()?;
                    let v = wave::find_viewer(&config)
                        .ok_or(wave::VISION_MISSING)?;
                    let (program, args) = wave::viewer_command(&v, &f);
                    Command::new(&program)
                        .args(&args)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map_err(|e| {
                            format!("can't run {}: {e}", program.display())
                        })?;
                    say!(
                        self,
                        "opened {} (written up to about {}; the end may still be buffered)",
                        f.display(),
                        self.now()
                    );
                }
                None => {
                    return Err("no trace: start with `rsvsim debug --trace vcd` and $dumpfile/$dumpvars in the testbench".into());
                }
            },
            "quit" | "q" | "exit" => return Ok(false),
            other => {
                return Err(format!(
                    "unknown command `{other}`; `help` lists them; shell commands start with `!` (`!{other}`)"
                ));
            }
        }
        Ok(true)
    }
}

/// `rsvsim debug --gui`: build here (errors show in the terminal), then
/// open `rsvsim-vision --live`, which runs `rsvsim debug --machine` with the
/// same arguments and drives it.
pub fn gui(g: Global, build: &BuildArgs, mcp: Option<u16>) -> CmdResult {
    let config = sim::load_config()?;
    let mut args = build.clone();
    args.purpose = Purpose::Debug;
    let p = sim::load_project(&args.design, g.json)?;
    sim::build_loaded(g, &config, p, &args, "debug")?;
    let dirs = rsvsim_toolchain::os::search_dirs(
        &crate::toolchain::extra_dirs(&config),
    );
    let program = wave::find_vision(&dirs).ok_or(wave::VISION_MISSING)?;
    let me = std::env::current_exe()
        .map_err(|e| format!("can't find the rsvsim program: {e}"))?;
    let child_args = machine_args(std::env::args().skip(1));
    if !g.json {
        eprintln!("opening the debugger in rsvsim-vision");
    }
    let status = Command::new(&program)
        .arg("--live")
        .args(mcp.map(wave::serve_arg))
        .arg("--")
        .arg(&me)
        .args(&child_args)
        .status()
        .map_err(|e| format!("can't run {}: {e}", program.display()))?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// This command line with `--gui` replaced by `--machine` (simulator
/// arguments after `--` are left alone).
fn machine_args(args: impl Iterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut sim_part = false;
    for a in args {
        if !sim_part && a == "--" {
            sim_part = true;
        }
        if sim_part || !(a == "--gui" || a.starts_with("--mcp-serve")) {
            out.push(a);
        } else if a == "--gui" {
            out.push("--machine".to_string());
        }
    }
    out
}

pub fn run(
    g: Global,
    build: &BuildArgs,
    commands: Option<&Path>,
    sim_args: &[String],
    machine: bool,
) -> CmdResult {
    let config = sim::load_config()?;
    let script = match commands {
        Some(f) => fs::read_to_string(f)
            .map_err(|e| format!("can't read {}: {e}", f.display()))?,
        None => String::new(),
    };
    let mut args = build.clone();
    args.purpose = Purpose::Debug;
    let p = sim::load_project(&args.design, g.json)?;
    let (project, report, _, docker) =
        sim::build_loaded(g, &config, p, &args, "debug")?;
    let mut run_args = vec!["+verilator+quiet".to_string()];
    run_args.extend(project.run_args.iter().cloned());
    run_args.extend(sim_args.iter().cloned());

    let program = Program {
        exe: report.output,
        args: run_args,
        docker,
    };
    let (mut sim, ready) = Sim::start(&program, machine)?;
    let precision: i32 =
        ready.get(2).and_then(|s| s.parse().ok()).unwrap_or(-12);
    let unit = 10u128.pow((precision + 21).max(0) as u32);
    let mut signals = Vec::new();
    writeln!(sim.stdin, "list")
        .and_then(|_| sim.stdin.flush())
        .map_err(|_| "the simulation exited".to_string())?;
    loop {
        let r = sim.recv()?;
        if r == "end" {
            break;
        }
        if let Some(rest) = r.strip_prefix("sig ")
            && let Some((w, name)) = rest.split_once(' ')
        {
            signals.push((name.to_string(), w.parse().unwrap_or(0)));
        }
    }
    let trace_root = project
        .build_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut s = Session {
        sim: Some(sim),
        program,
        unit,
        signals,
        points: BTreeMap::new(),
        next_point: 1,
        next_cpp: 1,
        pokes: Vec::new(),
        slot: 0,
        time: 0,
        trace_root,
        machine,
        typed: Vec::new(),
    };
    let tty = !machine && io::stdin().is_terminal();
    if machine {
        s.probe_all()?;
        let sources: Vec<PathBuf> = project
            .sources
            .iter()
            .map(|f| fs::canonicalize(f).unwrap_or_else(|_| f.clone()))
            .collect();
        emit(serde_json::json!({ "ready": {
            "top": project.name(),
            "unit_zs": s.unit.to_string(),
            "time": s.time,
            "signals": s.signals,
            "sources": sources,
        }}));
        s.send_changes()?;
    } else {
        if tty {
            rsvsim_wave::banner::print();
        }
        println!(
            "rsvsim debug: {} at {} ({} signals); `help` lists the commands",
            project.name(),
            s.now(),
            s.signals.len()
        );
    }
    let lines: Box<dyn Iterator<Item = String>> = Box::new(
        script
            .lines()
            .map(String::from)
            .collect::<Vec<_>>()
            .into_iter()
            .chain(StdinLines { tty }),
    );
    let mut last = String::new();
    let mut failed = false;
    for line in lines {
        let mut line = line.trim().to_string();
        if line.starts_with('#') {
            continue;
        }
        if line.is_empty() {
            let repeat = last.split_whitespace().next().unwrap_or("");
            if !matches!(repeat, "step" | "s" | "continue" | "c" | "cont") {
                continue;
            }
            line = last.clone();
        } else if !tty && !machine {
            println!("(rsvsim) {line}");
        }
        s.typed.push(line.clone());
        let result = s.command(&line);
        match &result {
            Ok(true) => {}
            Ok(false) => {
                if machine {
                    emit(
                        serde_json::json!({ "done": { "ok": true, "quit": true } }),
                    );
                }
                break;
            }
            Err(e) => {
                if machine {
                    emit(serde_json::json!({ "error": e }));
                } else {
                    println!("error: {e}");
                }
                failed = true;
                if e == "the simulation exited" {
                    s.sim = None;
                }
            }
        }
        if machine {
            emit(serde_json::json!({ "done": {
                "ok": result.is_ok(),
                "time": s.time,
                "slot": s.slot,
                "running": s.sim.is_some(),
                "points": s.points_json(),
            }}));
        }
        last = line;
    }
    if let Some(sim) = s.sim.take() {
        sim.stop();
    }
    // A script (no terminal) with a failed command fails, so CI notices;
    // the window (--machine) gets errors as events instead.
    Ok(if failed && !tty && !machine {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Lines from stdin, with a prompt on a terminal.
struct StdinLines {
    tty: bool,
}

impl Iterator for StdinLines {
    type Item = String;
    fn next(&mut self) -> Option<String> {
        if self.tty {
            print!("(rsvsim) ");
            let _ = io::stdout().flush();
        }
        let mut line = String::new();
        match io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_replies_parse() {
        let s = parse_stopped("stopped 85000 18 break 1").unwrap();
        assert_eq!((s.time, s.slot), (85000, 18));
        assert_eq!(s.reason, ["break", "1"]);
        let s = parse_stopped(r"stopped 1 2 stop D:\my work\tb.sv:13").unwrap();
        assert_eq!(s.reason, ["stop", r"D:\my work\tb.sv:13"]);
        assert!(parse_stopped("value 8 0101").is_err());
    }

    #[test]
    fn gui_becomes_machine_but_not_after_dashes() {
        let args = [
            "debug",
            "--gui",
            "--mcp-serve=8123",
            "-x",
            "c.txt",
            "--",
            "--gui",
        ]
        .map(String::from);
        assert_eq!(
            machine_args(args.into_iter()),
            ["debug", "--machine", "-x", "c.txt", "--", "--gui"]
        );
    }

    #[test]
    fn main_cpp_names_the_top() {
        let text = MAIN_CPP.replace("@TOP@", "tb");
        assert!(text.contains("#include \"Vtb.h\""));
        assert!(text.contains("new Vtb{ctx.get()}"));
        assert!(!text.contains("@TOP@"));
    }
}
