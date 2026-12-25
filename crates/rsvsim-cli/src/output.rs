//! Output helpers shared by the commands: text vs `--json`, errors.

use std::{
    io::{self, BufRead, IsTerminal, Write},
    process::ExitCode,
};

use serde::Serialize;

/// The result of a command: success, or an error message for the user.
pub type CmdResult = Result<ExitCode, String>;

/// Print a JSON value on stdout.
pub fn print_json<T: Serialize>(value: &T) {
    match serde_json::to_string_pretty(value) {
        Ok(s) => println!("{s}"),
        Err(e) => eprintln!("rsvsim: can't write JSON: {e}"),
    }
}

/// Report an error in the format the user asked for.
pub fn report_error(json: bool, message: &str) -> ExitCode {
    if json {
        print_json(&serde_json::json!({ "ok": false, "error": message }));
    } else {
        eprintln!("error: {message}");
    }
    ExitCode::FAILURE
}

/// Print warnings on stderr (never mixed into `--json` stdout).
pub fn warn_all(warnings: &[String]) {
    for w in warnings {
        eprintln!("warning: {w}");
    }
}

/// True when both stdin and stdout are terminals, so prompts make sense.
pub fn interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Ask a question on the terminal and return the trimmed answer.
/// `None` on end of input.
pub fn ask(question: &str) -> Option<String> {
    print!("{question}");
    io::stdout().flush().ok()?;
    let mut line = String::new();
    match io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

/// Quote a command for display.
pub fn show_command(cmd: &[String]) -> String {
    cmd.iter()
        .map(|a| {
            if a.contains(' ') {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
