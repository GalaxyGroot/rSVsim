//! Live debugging (P8d): the window runs `rsvsim debug --machine` (started
//! by `rsvsim debug --gui`) and drives it. The debugger answers with JSON
//! event lines (`ready`, `changes`, `stop`, `say`, `out`, `value`, `reset`,
//! `error`, `done`); every signal's changes are recorded per time slot, so
//! the lanes grow while stepping.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    thread,
};

use rsvsim_wave::{Sig, Val, Zs, history};
use serde_json::Value;

/// What the start-up header says about the console.
pub const HINT: &str = "Type `help` for the list of commands.";

/// One line of the console.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// A command sent to the debugger.
    Cmd,
    /// The debugger's answer.
    Say,
    /// The testbench's own output ($display).
    Out,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub id: u64,
    pub kind: String,
    pub text: String,
}

/// What the debugger said, parsed.
#[derive(Debug)]
pub enum Event {
    Ready {
        top: String,
        unit: Zs,
        time: u64,
        signals: Vec<(String, u32)>,
        sources: Vec<PathBuf>,
    },
    Changes(Vec<(usize, u64, String)>),
    Stop {
        time: u64,
        slot: u64,
        reason: String,
        at: Option<(String, u64)>,
    },
    Say(String),
    Out(String),
    Error(String),
    /// A printed value (the console shows it as text too).
    Value,
    Reset {
        time: u64,
        slot: u64,
    },
    Done {
        time: Option<u64>,
        slot: Option<u64>,
        running: bool,
        points: Option<Vec<Point>>,
    },
    Exited,
}

/// Parse one event line; `None` for lines that aren't events.
pub fn parse_event(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line).ok()?;
    let obj = v.as_object()?;
    let (key, body) = obj.iter().next()?;
    let s = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_string);
    let n = |k: &str| body.get(k).and_then(Value::as_u64);
    Some(match key.as_str() {
        "ready" => Event::Ready {
            top: s("top").unwrap_or_default(),
            unit: s("unit_zs")?.parse().ok()?,
            time: n("time").unwrap_or(0),
            signals: body
                .get("signals")?
                .as_array()?
                .iter()
                .filter_map(|p| {
                    Some((
                        p.get(0)?.as_str()?.to_string(),
                        p.get(1)?.as_u64()? as u32,
                    ))
                })
                .collect(),
            sources: body
                .get("sources")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|p| p.as_str().map(PathBuf::from))
                        .collect()
                })
                .unwrap_or_default(),
        },
        "changes" => Event::Changes(
            body.as_array()?
                .iter()
                .filter_map(|c| {
                    Some((
                        c.get(0)?.as_u64()? as usize,
                        c.get(1)?.as_u64()?,
                        c.get(2)?.as_str()?.to_string(),
                    ))
                })
                .collect(),
        ),
        "stop" => Event::Stop {
            time: n("time")?,
            slot: n("slot").unwrap_or(0),
            reason: s("reason").unwrap_or_default(),
            at: s("file").map(|f| (f, n("line").unwrap_or(0))),
        },
        "say" => Event::Say(body.as_str()?.to_string()),
        "out" => Event::Out(body.as_str()?.to_string()),
        "error" => Event::Error(body.as_str()?.to_string()),
        "value" => Event::Value,
        "reset" => Event::Reset {
            time: n("time")?,
            slot: n("slot").unwrap_or(0),
        },
        "done" => Event::Done {
            time: n("time"),
            slot: n("slot"),
            running: body
                .get("running")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            points: body.get("points").and_then(Value::as_array).map(|a| {
                a.iter()
                    .filter_map(|p| {
                        Some(Point {
                            id: p.get("id")?.as_u64()?,
                            kind: p.get("kind")?.as_str()?.to_string(),
                            text: p.get("text")?.as_str()?.to_string(),
                        })
                    })
                    .collect()
            }),
        },
        _ => return None,
    })
}

/// What a signal did so far: a list, because it grows and is cut back.
pub struct Hist {
    name: String,
    changes: Vec<(Zs, Val)>,
}

impl Hist {
    /// The value at `t`: the last change at or before it.
    pub fn at(&self, t: Zs) -> Option<&Val> {
        let n = self.changes.partition_point(|(ct, _)| *ct <= t);
        self.changes.get(n.checked_sub(1)?).map(|c| &c.1)
    }
}

/// The debugger's state as the window sees it, without the process (so it
/// can be tested with events alone).
pub struct State {
    pub top: String,
    pub unit: Zs,
    pub signals: Vec<(String, u32)>,
    pub sources: Vec<PathBuf>,
    /// Every signal's changes so far, in `signals` order.
    pub hist: Vec<Hist>,
    pub time: u64,
    pub slot: u64,
    pub running: bool,
    pub console: Vec<(Kind, String)>,
    /// How many lines the console ever had (old ones are dropped).
    pub logged: usize,
    pub points: Vec<Point>,
    /// The last stop's reason, and `$stop`'s source location.
    pub reason: String,
    pub stop_at: Option<(String, u64)>,
    /// Set when the history changed (the window reloads its lanes).
    pub dirty: bool,
    /// Set on every stop (the window follows the current time).
    pub stopped: bool,
}

impl State {
    pub fn new(
        top: String,
        unit: Zs,
        time: u64,
        signals: Vec<(String, u32)>,
        sources: Vec<PathBuf>,
    ) -> Self {
        let hist = signals
            .iter()
            .map(|(n, _)| Hist {
                name: n.clone(),
                changes: Vec::new(),
            })
            .collect();
        State {
            top,
            unit: unit.max(1),
            signals,
            sources,
            hist,
            time,
            slot: 0,
            running: true,
            console: Vec::new(),
            logged: 0,
            points: Vec::new(),
            reason: String::new(),
            stop_at: None,
            dirty: true,
            stopped: false,
        }
    }

    /// The signals so far, for the window.
    pub fn sigs(&self) -> Vec<Sig> {
        self.hist
            .iter()
            .map(|h| Sig {
                name: h.name.clone(),
                changes: h.changes.iter().cloned().collect(),
                linear: false,
            })
            .collect()
    }

    pub fn now(&self) -> Zs {
        Zs::from(self.time) * self.unit
    }

    fn log(&mut self, kind: Kind, text: String) {
        self.console.push((kind, text));
        self.logged += 1;
        // keep the console bounded
        if self.console.len() > 5000 {
            self.console.drain(..1000);
        }
    }

    /// The whole console as text: the header, the commands and their output.
    pub fn console_text(&self) -> String {
        let mut out = String::new();
        for line in rsvsim_wave::banner::lines(HINT) {
            out.extend(line.into_iter().map(|(_, t)| t));
            out.push('\n');
        }
        out.push('\n');
        for (kind, text) in &self.console {
            if *kind == Kind::Cmd {
                out.push_str("% ");
            }
            out.push_str(text);
            out.push('\n');
        }
        out
    }

    /// `history`: list the commands typed, or save the console to a file.
    fn history(&mut self, request: Result<history::Request, String>) {
        let commands = || {
            self.console
                .iter()
                .filter(|(k, _)| *k == Kind::Cmd)
                .map(|(_, t)| t.as_str())
        };
        let said = match request {
            Ok(history::Request::List) => Ok(history::list(commands())),
            Ok(history::Request::Save {
                path,
                commands: only,
                force,
            }) => {
                let text = if only {
                    history::script(commands())
                } else {
                    self.console_text()
                };
                history::save(&path, &text, force).map(|s| vec![s])
            }
            Err(e) => Err(e),
        };
        match said {
            Ok(lines) => {
                for l in lines {
                    self.log(Kind::Say, l);
                }
            }
            Err(e) => self.log(Kind::Error, format!("error: {e}")),
        }
    }

    /// Apply one event. Returns true when it ends a command (`done`).
    pub fn apply(&mut self, e: Event) -> bool {
        match e {
            Event::Ready { .. } => {}
            Event::Changes(ch) => {
                for (i, t, bits) in ch {
                    let Some(sig) = self.hist.get_mut(i) else {
                        continue;
                    };
                    let tz = Zs::from(t) * self.unit;
                    let v = Val::Bits(bits.into());
                    match sig.changes.last_mut() {
                        Some(last) if last.0 == tz => last.1 = v,
                        Some(last) if last.0 > tz => {
                            sig.changes.retain(|c| c.0 < tz);
                            sig.changes.push((tz, v));
                        }
                        Some(last) if last.1 == v => {}
                        _ => sig.changes.push((tz, v)),
                    }
                }
                self.dirty = true;
            }
            Event::Stop {
                time,
                slot,
                reason,
                at,
            } => {
                self.time = time;
                self.slot = slot;
                self.reason = reason;
                self.stop_at = at;
                self.stopped = true;
            }
            Event::Say(t) => self.log(Kind::Say, t),
            Event::Out(t) => self.log(Kind::Out, t),
            Event::Error(t) => self.log(Kind::Error, format!("error: {t}")),
            Event::Value => {}
            Event::Reset { time, slot } => {
                let tz = Zs::from(time) * self.unit;
                for s in &mut self.hist {
                    s.changes.retain(|c| c.0 <= tz);
                }
                self.time = time;
                self.slot = slot;
                self.reason = "back".into();
                self.stop_at = None;
                self.dirty = true;
                self.stopped = true;
            }
            Event::Done {
                time,
                slot,
                running,
                points,
            } => {
                if let Some(t) = time {
                    self.time = t;
                }
                if let Some(s) = slot {
                    self.slot = s;
                }
                self.running = running;
                if let Some(p) = points {
                    self.points = p;
                }
                return true;
            }
            Event::Exited => {
                if self.running {
                    self.log(Kind::Error, "the debugger exited".into());
                }
                self.running = false;
                return true;
            }
        }
        false
    }

    /// A short status line: where the simulation is and why it stopped.
    pub fn status(&self) -> String {
        let at = rsvsim_wave::format_time(self.now());
        let why = match self.reason.as_str() {
            "break" => "breakpoint".to_string(),
            "watch" => "watch".to_string(),
            "stop" => match &self.stop_at {
                Some((f, l)) => format!(
                    "$stop at {}:{l}",
                    Path::new(f).file_name().map_or_else(
                        || f.clone(),
                        |n| n.to_string_lossy().into_owned()
                    )
                ),
                None => "$stop".to_string(),
            },
            "finish" => "$finish".to_string(),
            "end" => "nothing left to simulate".to_string(),
            "back" => "stepped back".to_string(),
            _ => String::new(),
        };
        let mut s = format!("at {at} · slot {}", self.slot);
        if !why.is_empty() {
            s.push_str(" · ");
            s.push_str(&why);
        }
        if !self.running {
            s.push_str(" · ended");
        }
        s
    }
}

/// Commands that still run when the debugger has ended.
fn without_debugger(cmd: &str) -> bool {
    cmd.starts_with('!') || history::parse(cmd).is_some()
}

/// A shell command started with `!` in the console: its output lines
/// (stdout as testbench-style output, stderr as plain text) and the end.
struct Shell {
    child: Child,
    rx: Receiver<Option<(Kind, String)>>,
    /// Output streams still open (stdout, stderr).
    open: usize,
}

/// Start `text` in the platform shell, in the current folder.
fn start_shell(text: &str) -> Result<Shell, String> {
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
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't start the shell: {e}"))?;
    let (tx, rx) = channel();
    let out = child.stdout.take().ok_or("no stdout for the shell")?;
    let err = child.stderr.take().ok_or("no stderr for the shell")?;
    let t2 = tx.clone();
    thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(Some((Kind::Out, line))).is_err() {
                return;
            }
        }
        let _ = tx.send(None);
    });
    thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if t2.send(Some((Kind::Say, line))).is_err() {
                return;
            }
        }
        let _ = t2.send(None);
    });
    Ok(Shell { child, rx, open: 2 })
}

/// The running debugger process plus its state.
pub struct Live {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Event>,
    pub state: State,
    /// Commands waiting for the current one to finish.
    queue: VecDeque<String>,
    /// The debugger is working on a command.
    pub busy: bool,
    /// A `!` shell command is running.
    shell: Option<Shell>,
}

impl Live {
    /// Start `cmd` (normally `rsvsim debug --machine ...`) and wait until it
    /// is ready. Its stderr (build messages) goes to the terminal.
    pub fn start(cmd: &[String]) -> Result<Self, String> {
        let (prog, args) = cmd
            .split_first()
            .ok_or("--live needs the debugger command after `--`")?;
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("can't run {prog}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin for the debugger")?;
        let stdout = child.stdout.take().ok_or("no stdout for the debugger")?;
        let (tx, rx) = channel();
        thread::spawn(move || {
            let r = BufReader::new(stdout);
            for line in r.lines() {
                let Ok(line) = line else { break };
                let e = parse_event(&line).unwrap_or(Event::Out(line));
                if tx.send(e).is_err() {
                    return;
                }
            }
            let _ = tx.send(Event::Exited);
        });
        let mut early = Vec::new();
        let state = loop {
            match rx.recv() {
                Ok(Event::Ready {
                    top,
                    unit,
                    time,
                    signals,
                    sources,
                }) => break State::new(top, unit, time, signals, sources),
                Ok(Event::Error(e)) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
                Ok(Event::Exited) | Err(_) => {
                    let _ = child.wait();
                    return Err(
                        "the debugger exited before it was ready (see the messages above)"
                            .into(),
                    );
                }
                Ok(Event::Say(t) | Event::Out(t)) => early.push(t),
                Ok(_) => {}
            }
        };
        let mut live = Live {
            child,
            stdin,
            rx,
            state,
            queue: VecDeque::new(),
            busy: false,
            shell: None,
        };
        for t in early {
            live.state.log(Kind::Out, t);
        }
        Ok(live)
    }

    /// Send a command now, or after the current one finishes. A line that
    /// starts with `!` runs in the shell instead (`!ls`).
    pub fn send(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        if self.busy || self.shell.is_some() {
            self.queue.push_back(cmd.to_string());
            return;
        }
        self.state.log(Kind::Cmd, cmd.to_string());
        // the window has the console, not the debugger
        if let Some(request) = history::parse(cmd) {
            self.state.history(request);
            self.next();
            return;
        }
        if let Some(text) = cmd.strip_prefix('!') {
            let text = text.trim();
            if text.is_empty() {
                self.state.log(
                    Kind::Error,
                    "give a shell command after `!`, e.g. `!ls`".into(),
                );
                return;
            }
            match start_shell(text) {
                Ok(sh) => self.shell = Some(sh),
                Err(e) => self.state.log(Kind::Error, e),
            }
            return;
        }
        if writeln!(self.stdin, "{cmd}")
            .and_then(|_| self.stdin.flush())
            .is_err()
        {
            self.state
                .log(Kind::Error, "the debugger isn't running".into());
            self.state.running = false;
            return;
        }
        self.busy = true;
    }

    /// Take one line of the shell command's output; true when it ended.
    fn shell_line(&mut self, line: Option<(Kind, String)>) -> bool {
        let Some(sh) = self.shell.as_mut() else {
            return true;
        };
        match line {
            Some((kind, text)) => {
                self.state.log(kind, text);
                false
            }
            None => {
                sh.open -= 1;
                if sh.open > 0 {
                    return false;
                }
                let status = sh.child.wait();
                self.shell = None;
                match status {
                    Ok(s) if s.success() => {}
                    Ok(s) => self.state.log(
                        Kind::Error,
                        match s.code() {
                            Some(c) => format!("exit status {c}"),
                            None => "stopped".to_string(),
                        },
                    ),
                    Err(e) => self.state.log(Kind::Error, e.to_string()),
                }
                true
            }
        }
    }

    /// Run the next queued command, if nothing is running.
    fn next(&mut self) {
        if !self.busy
            && self.shell.is_none()
            && let Some(next) = self.queue.pop_front()
        {
            self.send(&next);
        }
    }

    /// Handle what arrived. Returns true when anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(e) = self.rx.try_recv() {
            changed = true;
            if self.state.apply(e) {
                self.busy = false;
                if !self.state.running {
                    self.queue.retain(|c| without_debugger(c));
                }
                self.next();
            }
        }
        while let Some(Ok(line)) =
            self.shell.as_ref().map(|sh| sh.rx.try_recv())
        {
            changed = true;
            if self.shell_line(line) {
                self.next();
            }
        }
        changed
    }

    /// Wait until every queued command has finished (for `--run` with
    /// `--check`/`--screenshot`). Returns false when the debugger exited.
    pub fn settle(&mut self) -> bool {
        while !self.idle() {
            if let Some(sh) = self.shell.as_ref() {
                let line = sh.rx.recv().unwrap_or(None);
                if self.shell_line(line) {
                    self.next();
                }
                continue;
            }
            if !self.busy {
                self.next();
                continue;
            }
            match self.rx.recv() {
                Ok(e) => {
                    if self.state.apply(e) {
                        self.busy = false;
                        if !self.state.running {
                            self.queue.retain(|c| without_debugger(c));
                        }
                        self.next();
                    }
                }
                Err(_) => return false,
            }
        }
        self.poll();
        self.state.running
    }

    pub fn idle(&self) -> bool {
        !self.busy && self.shell.is_none() && self.queue.is_empty()
    }

    pub fn shell_running(&self) -> bool {
        self.shell.is_some()
    }

    /// Stop the running shell command (Stop button, Ctrl+C).
    pub fn stop_shell(&mut self) {
        if let Some(sh) = self.shell.as_mut() {
            let _ = sh.child.kill();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(sh) = self.shell.as_mut() {
            let _ = sh.child.kill();
            let _ = sh.child.wait();
        }
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        // give it a moment to end by itself, then stop it
        for _ in 0..20 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One SV module in a source file.
#[derive(Debug, Clone)]
pub struct Module {
    pub name: String,
    /// Lines (0-based, inclusive) from `module` to `endmodule`.
    pub first: usize,
    pub last: usize,
    pub idents: Vec<String>,
}

/// Identifiers on a line (comments removed).
pub fn idents(line: &str) -> Vec<&str> {
    let code = line.split("//").next().unwrap_or("");
    let mut out = Vec::new();
    let b = code.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            // skip a string literal
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || b[i] == b'_'
                    || b[i] == b'$')
            {
                i += 1;
            }
            // skip sized literals like 8'h1c and the h1c part
            if start > 0 && b[start - 1] == b'\'' {
                continue;
            }
            out.push(&code[start..i]);
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_')
            {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// The modules declared in a source text.
pub fn modules(text: &str) -> Vec<Module> {
    let mut out = Vec::new();
    let mut cur: Option<Module> = None;
    for (n, line) in text.lines().enumerate() {
        let ids = idents(line);
        if let Some(pos) = ids.iter().position(|w| *w == "module")
            && let Some(name) = ids.get(pos + 1)
        {
            cur = Some(Module {
                name: name.to_string(),
                first: n,
                last: n,
                idents: Vec::new(),
            });
        }
        if let Some(m) = cur.as_mut() {
            m.idents.extend(ids.iter().map(|s| s.to_string()));
            m.last = n;
            if ids.contains(&"endmodule") {
                out.extend(cur.take());
            }
        }
    }
    out.extend(cur);
    out
}

/// Which instance scope shows each module's values: the scope named like
/// the module (the top), else the unclaimed scope whose signals best match
/// the module's identifiers (first such instance).
pub fn instance_scopes(
    signals: &[(String, u32)],
    mods: &[Module],
) -> HashMap<String, String> {
    let mut scopes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (n, _) in signals {
        if let Some((scope, leaf)) = n.rsplit_once('.') {
            scopes
                .entry(scope.to_string())
                .or_default()
                .push(leaf.to_string());
        }
    }
    let mut out = HashMap::new();
    let mut claimed = Vec::new();
    for m in mods {
        if let Some(s) = scopes
            .keys()
            .find(|s| s.rsplit('.').next() == Some(m.name.as_str()))
        {
            out.insert(m.name.clone(), s.clone());
            claimed.push(s.clone());
        }
    }
    for m in mods {
        if out.contains_key(&m.name) {
            continue;
        }
        let mut best: Option<(f64, &String)> = None;
        for (s, leaves) in &scopes {
            if claimed.contains(s) {
                continue;
            }
            let hit =
                leaves.iter().filter(|l| m.idents.contains(l)).count() as f64;
            let score = hit / leaves.len().max(1) as f64;
            if score > 0.5 && best.is_none_or(|(b, _)| score > b) {
                best = Some((score, s));
            }
        }
        if let Some((_, s)) = best {
            out.insert(m.name.clone(), s.clone());
            claimed.push(s.clone());
        }
    }
    out
}

/// The signals named on line `n` of a file, as full names, using the
/// instance chosen for the module the line is in.
pub fn line_signals(
    line: &str,
    n: usize,
    mods: &[Module],
    inst: &HashMap<String, String>,
    known: &std::collections::HashSet<String>,
) -> Vec<String> {
    let Some(m) = mods.iter().find(|m| n >= m.first && n <= m.last) else {
        return Vec::new();
    };
    let Some(scope) = inst.get(&m.name) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for id in idents(line) {
        let full = format!("{scope}.{id}");
        if known.contains(&full) && !out.contains(&full) {
            out.push(full);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACC: &str = "module acc(input logic clk, rst, input logic [3:0] in,
           output logic [7:0] sum, output logic big);
  always_ff @(posedge clk) if (rst) sum <= 0; else sum <= sum + in;
  assign big = sum > 20; // big when sum > 20
endmodule
module tb;
  logic [7:0] sum;
  acc dut(.*);
  initial #1 sum = 8'h1c;
endmodule
";

    fn sigs() -> Vec<(String, u32)> {
        [
            "TOP.tb.sum",
            "TOP.tb.clk",
            "TOP.tb.big",
            "TOP.tb.dut.sum",
            "TOP.tb.dut.clk",
            "TOP.tb.dut.in",
            "TOP.tb.dut.rst",
            "TOP.tb.dut.big",
        ]
        .iter()
        .map(|s| (s.to_string(), 1))
        .collect()
    }

    #[test]
    fn modules_map_to_instances() {
        let mods = modules(ACC);
        assert_eq!(mods.len(), 2);
        assert_eq!((mods[0].first, mods[0].last), (0, 4));
        let inst = instance_scopes(&sigs(), &mods);
        assert_eq!(inst["tb"], "TOP.tb");
        assert_eq!(inst["acc"], "TOP.tb.dut");
        let known = sigs().into_iter().map(|s| s.0).collect();
        let line = ACC.lines().nth(3).unwrap();
        assert_eq!(
            line_signals(line, 3, &mods, &inst, &known),
            ["TOP.tb.dut.big", "TOP.tb.dut.sum"]
        );
        // sized literals aren't names; tb's own sum
        let line = ACC.lines().nth(8).unwrap();
        assert_eq!(idents(line), ["initial", "sum"]);
        assert_eq!(
            idents(r#"$display("sum=%0d \" in", in); // big"#),
            ["display", "in"]
        );
        assert_eq!(line_signals(line, 8, &mods, &inst, &known), ["TOP.tb.sum"]);
    }

    #[test]
    fn events_build_history_and_reset() {
        let lines = [
            r#"{"ready":{"top":"tb","unit_zs":"1000000000","time":0,"signals":[["TOP.tb.q",4]],"sources":["/x/tb.sv"]}}"#,
            r#"{"changes":[[0,0,"0000"]]}"#,
            r#"{"changes":[[0,10,"0001"],[0,20,"0010"],[0,30,"0011"]]}"#,
            r#"{"stop":{"time":30,"slot":3,"reason":"break"}}"#,
            r#"{"say":"breakpoint 1 at 30 ps"}"#,
            r#"{"done":{"ok":true,"time":30,"slot":3,"running":true,"points":[{"id":1,"kind":"break","text":"q==3"}]}}"#,
            r#"{"reset":{"time":20,"slot":2}}"#,
            r#"{"changes":[[0,20,"0111"]]}"#,
            r#"{"stop":{"time":20,"slot":2,"reason":"stop","file":"/x/tb.sv","line":7}}"#,
        ];
        let mut evs = lines.iter().map(|l| parse_event(l).unwrap());
        let Some(Event::Ready {
            top,
            unit,
            time,
            signals,
            sources,
        }) = evs.next()
        else {
            panic!("no ready");
        };
        assert_eq!(unit, 1_000_000_000);
        let mut st = State::new(top, unit, time, signals, sources);
        let mut done = 0;
        for e in evs {
            done += usize::from(st.apply(e));
        }
        assert_eq!(done, 1);
        assert_eq!(st.points[0].text, "q==3");
        // the reset dropped 30 ps; the poke at 20 ps replaced its value
        let ch: Vec<(Zs, String)> = st.hist[0]
            .changes
            .iter()
            .map(|(t, v)| (*t, v.show()))
            .collect();
        assert_eq!(ch.len(), 3, "{ch:?}");
        assert_eq!(ch[2].0, 20_000_000_000);
        assert_eq!(
            st.hist[0].at(25_000_000_000),
            Some(&Val::Bits("0111".into()))
        );
        assert_eq!(st.now(), 20_000_000_000);
        assert_eq!(st.status(), "at 20 ps · slot 2 · $stop at tb.sv:7");
        assert_eq!(st.console[0], (Kind::Say, "breakpoint 1 at 30 ps".into()));
        st.log(Kind::Cmd, "step".into());
        st.history(Ok(history::Request::List));
        assert_eq!(
            st.console.last().unwrap(),
            &(Kind::Say, "     1  step".into())
        );
        let text = st.console_text();
        assert!(text.contains(HINT), "{text}");
        assert!(text.ends_with("% step\n     1  step\n"), "{text}");
        assert!(parse_event("not json").is_none());
    }
}
