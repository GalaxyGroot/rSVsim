//! `run_command`: an `rsvsim` command line in a process of its own, so a
//! long one does not stop the window, with its output returned.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rsvsim_toolchain::os;

/// Seconds a command may take: when none are given, and at most.
pub const TIMEOUT: (u64, u64) = (300, 3600);
/// Most bytes of each output stream that are kept.
const MAX_STREAM: usize = 1 << 20;
/// How long to wait for the last output of a command that has ended.
const DRAIN: Duration = Duration::from_secs(2);
/// A window that opens may still fail to read its file.
const WINDOW_GRACE: Duration = Duration::from_millis(1500);
/// What rsvsim prints when it starts `rsvsim-vision`.
const OPENING: &str = "in rsvsim-vision";

/// The `rsvsim` program: this one, else next to it (on macOS next to the
/// `.app` it is in), else on PATH.
pub fn program() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let name = os::exe_name("rsvsim");
    if me.file_name().is_some_and(|f| f == name.as_str()) {
        return Some(me);
    }
    // rsvsim-vision.app/Contents/MacOS/rsvsim-vision
    let up = if cfg!(target_os = "macos") { 4 } else { 1 };
    me.ancestors()
        .skip(1)
        .take(up)
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
        .or_else(|| os::find_in("rsvsim", &os::search_dirs(&[])))
}

/// What to run, and how.
pub struct Line<'a> {
    pub args: &'a [String],
    pub dir: Option<&'a Path>,
    /// Its standard input; none: empty.
    pub input: Option<&'a str>,
    pub timeout: Duration,
}

/// An output stream, read to its end on a thread; the first [`MAX_STREAM`]
/// bytes are kept.
struct Output {
    kept: Arc<Mutex<Vec<u8>>>,
    thread: JoinHandle<()>,
}

impl Output {
    fn read(mut from: impl Read + Send + 'static) -> Output {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let to = kept.clone();
        let thread = thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = from.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Ok(mut k) = to.lock() {
                    let keep = n.min(MAX_STREAM - k.len());
                    k.extend_from_slice(&buf[..keep]);
                }
            }
        });
        Output { kept, thread }
    }

    fn so_far(&self) -> String {
        let Ok(k) = self.kept.lock() else {
            return String::new();
        };
        let mut s = String::from_utf8_lossy(&k).into_owned();
        if k.len() >= MAX_STREAM {
            s.push_str("\n[output cut here]");
        }
        s
    }

    /// Everything, or what there is at `until` (a program it left running
    /// may keep the stream open).
    fn all(&self, until: Instant) -> String {
        while !self.thread.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        self.so_far()
    }
}

/// No console window flashes up on Windows.
fn hide(c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = c;
}

/// End a command and what it started (the simulation, a compiler).
fn kill(child: &mut Child) {
    #[cfg(windows)]
    let mut c = {
        let mut c = Command::new("taskkill");
        c.args(["/T", "/F", "/PID", &child.id().to_string()]);
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        // it leads a process group of its own
        let mut c = Command::new("kill");
        c.args(["-KILL", "--", &format!("-{}", child.id())]);
        c
    };
    hide(&mut c);
    let _ = c
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

/// Whether the command opens a window that stays. An error for a command
/// that cannot run here.
fn check(args: &[String]) -> Result<bool, String> {
    // what follows `--` is for the simulator
    let mine: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .take_while(|a| *a != "--")
        .collect();
    let has = |f: &str| mine.contains(&f);
    let mut words = mine.iter().filter(|a| !a.starts_with('-'));
    let command = words.next().copied();
    if has("--help") || has("-h") {
        return Ok(false);
    }
    match command {
        None if !has("--version") && !has("-V") => {
            return Err("give a command, e.g. [\"help\"]".into());
        }
        Some("mcp") => {
            return Err(
                "mcp is this server: a client starts it, it can't run \
                        as a command"
                    .into(),
            );
        }
        Some("config") if words.next() == Some(&"edit") => {
            return Err("config edit opens an editor and waits for it: use \
                        config show and config set"
                .into());
        }
        _ if has("--watch") => {
            return Err(
                "--watch never ends: run the command again after each \
                        change instead"
                    .into(),
            );
        }
        _ => {}
    }
    let shot = mine
        .iter()
        .any(|a| *a == "--screenshot" || a.starts_with("--screenshot="));
    let window = match command {
        Some("vision") => !shot,
        Some("debug") => has("--gui"),
        Some("spice" | "sweep") => has("--vision"),
        _ => false,
    };
    if window && has("--json") {
        return Err("leave --json out for a command that opens a window".into());
    }
    Ok(window)
}

/// Run `program line.args`. The reply is the output, an error if the command
/// failed. `cancelled` is asked while it runs: the client is gone.
pub fn run(
    program: &Path,
    line: &Line,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, String> {
    let window = check(line.args)?;
    let shown = format!("rsvsim {}", line.args.join(" "));
    let mut c = Command::new(program);
    c.args(line.args)
        .stdin(match line.input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = line.dir {
        if !d.is_dir() {
            return Err(format!("no such folder: {}", d.display()));
        }
        c.current_dir(d);
    }
    hide(&mut c);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("can't run {}: {e}", program.display()))?;
    if let (Some(mut to), Some(input)) = (child.stdin.take(), line.input) {
        let input = format!("{}\n", input.trim_end());
        // on a thread: it may not read all of it
        thread::spawn(move || to.write_all(input.as_bytes()));
    }
    let out = child.stdout.take().map(Output::read);
    let err = child.stderr.take().map(Output::read);
    let text = |until: Option<Instant>| {
        let get = |o: &Option<Output>| match (o, until) {
            (Some(o), Some(t)) => o.all(t),
            (Some(o), None) => o.so_far(),
            (None, _) => String::new(),
        };
        let (mut text, errors) = (get(&out), get(&err));
        if !errors.trim().is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&errors);
        }
        text.trim_end().to_string()
    };
    let start = Instant::now();
    let mut opened: Option<Instant> = None;
    let mut last_look = start;
    let (why, status): (Option<String>, Option<ExitStatus>) = loop {
        match child.try_wait() {
            Ok(Some(s)) => break (None, Some(s)),
            Ok(None) => {}
            Err(e) => {
                kill(&mut child);
                break (Some(format!("can't wait for it: {e}")), None);
            }
        }
        if window && opened.is_none() && last_look.elapsed().as_millis() >= 100
        {
            last_look = Instant::now();
            if text(None).contains(OPENING) {
                opened = Some(last_look);
            }
        }
        if opened.is_some_and(|t| t.elapsed() >= WINDOW_GRACE) {
            let id = child.id();
            thread::spawn(move || child.wait());
            return Ok(format!(
                "{}\nThe window is open (process {id}).",
                text(None)
            ));
        }
        let why = if start.elapsed() >= line.timeout {
            format!("stopped after {} s", line.timeout.as_secs())
        } else if cancelled() {
            "stopped: the client disconnected".into()
        } else {
            thread::sleep(Duration::from_millis(15));
            continue;
        };
        kill(&mut child);
        break (Some(why), None);
    };
    let text = text(Some(Instant::now() + DRAIN));
    match (why, status) {
        (None, Some(s)) if s.success() => Ok(if text.is_empty() {
            format!("{shown}: done")
        } else {
            text
        }),
        (why, s) => {
            let why = why.unwrap_or_else(|| match s.and_then(|s| s.code()) {
                Some(c) => format!("exit status {c}"),
                None => "ended by a signal".into(),
            });
            Err(format!("{shown}: {why}\n{text}").trim_end().to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(line: &str) -> Result<bool, String> {
        let args: Vec<String> =
            line.split_whitespace().map(str::to_string).collect();
        check(&args)
    }

    #[test]
    fn commands_that_wait_are_known() {
        for (line, window) in [
            ("vision a.vcd", true),
            ("-v vision a.vcd --mcp-serve", true),
            ("vision a.vcd --screenshot a.png", false),
            ("vision --help", false),
            ("debug --gui", true),
            ("debug -x c.txt -- --gui", false),
            ("spice rc.cir --vision", true),
            ("help mcp", false),
            ("mcp --help", false),
            ("config show", false),
            ("run -- --watch", false),
            ("--version", false),
        ] {
            assert_eq!(ok(line), Ok(window), "{line}");
        }
        for line in [
            "",
            "mcp",
            "--json mcp --attach",
            "config edit",
            "run --watch",
            "--json vision a.vcd",
        ] {
            assert!(ok(line).is_err(), "{line}");
        }
    }
}
