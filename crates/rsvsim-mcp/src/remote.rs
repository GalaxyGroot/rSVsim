//! The tools of an open window: a call goes from the connection's thread to
//! the window, which runs it between frames ([`Call`]), and the reply comes
//! back. `run_command` runs on the connection's thread, so the window stays
//! usable.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::Backend;
use crate::tools::{self, ToolDef, ToolResult};

/// How long the window may take to start on a call.
const START: Duration = Duration::from_secs(20);

const WAITING: u8 = 0;
const TAKEN: u8 = 1;
const GIVEN_UP: u8 = 2;

/// A tool call for the window.
pub struct Call {
    pub name: String,
    pub args: Map<String, Value>,
    state: Arc<AtomicU8>,
    gone: Arc<AtomicBool>,
    reply: Sender<ToolResult>,
}

fn change(state: &AtomicU8, to: u8) -> bool {
    state
        .compare_exchange(WAITING, to, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

impl Call {
    /// Take the call to run it; `false` if the client no longer waits.
    pub fn take(&self) -> bool {
        change(&self.state, TAKEN)
    }

    /// The client is gone: nobody waits for the reply.
    pub fn gone(&self) -> bool {
        self.gone.load(Ordering::Relaxed)
    }

    pub fn answer(self, r: ToolResult) {
        let _ = self.reply.send(r);
    }
}

/// The connection's end of a window: sends calls and wakes the window up.
#[derive(Clone)]
pub struct Window {
    calls: Sender<Call>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Window {
    /// A window that `wake` wakes up, and the calls it has to answer.
    pub fn new(
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (Window, Receiver<Call>) {
        let (calls, rx) = mpsc::channel();
        let wake = Arc::new(wake);
        (Window { calls, wake }, rx)
    }
}

/// The tools of one client of a window.
pub struct Remote {
    window: Window,
    defs: Vec<ToolDef>,
    gone: Arc<AtomicBool>,
}

impl Remote {
    /// `gone` is set when the server stops or the client disconnects.
    pub fn new(window: Window, gone: Arc<AtomicBool>) -> Remote {
        Remote {
            window,
            defs: tools::window_defs(),
            gone,
        }
    }

    fn ask(&self, name: &str, args: &Map<String, Value>) -> ToolResult {
        const CLOSED: &str = "the rsvsim vision window was closed";
        let (reply, answer) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(WAITING));
        let call = Call {
            name: name.to_string(),
            args: args.clone(),
            state: state.clone(),
            gone: self.gone.clone(),
            reply,
        };
        self.window.calls.send(call).map_err(|_| CLOSED)?;
        (self.window.wake)();
        let start = Instant::now();
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Ok(r) => return r,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(CLOSED.into());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.gone.load(Ordering::Relaxed) {
                change(&state, GIVEN_UP);
                return Err("the MCP server was stopped".into());
            }
            if start.elapsed() > START && change(&state, GIVEN_UP) {
                return Err("the rsvsim vision window did not answer: it may \
                            be hidden, busy, or waiting for the user in a \
                            file dialog"
                    .into());
            }
        }
    }
}

impl Backend for Remote {
    fn instructions(&self) -> &'static str {
        "Works in the rsvsim vision window (waveforms, plots, debugger) the \
         user has open: every change shows there at once. The user may be \
         working in it too, so look first (vision_status, window_image). \
         run_command runs rsvsim command lines (run, lint, spice, plot, ...) \
         apart from the window; after a new simulation, open_file reads the \
         file again."
    }

    fn defs(&self) -> &[ToolDef] {
        &self.defs
    }

    fn call(&mut self, name: &str, args: &Map<String, Value>) -> ToolResult {
        if name == tools::RUN_COMMAND {
            tools::run_command(args, &|| self.gone.load(Ordering::Relaxed))
        } else {
            self.ask(name, args)
        }
    }
}
