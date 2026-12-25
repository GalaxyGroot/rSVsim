//! `rsvsim config show|edit|set`: the `.rsvsimrc` settings (plan 2c).

use std::process::{Command, ExitCode};

use rsvsim_toolchain::rc::{self, Config, LoadContext};
use serde::Serialize;

use crate::output::{CmdResult, print_json, warn_all};

#[derive(Serialize)]
struct ShowReport<'a> {
    ok: bool,
    files: Vec<String>,
    write_target: Option<String>,
    settings: Vec<rc::Entry<'a>>,
    warnings: &'a [String],
}

pub fn show(json: bool) -> CmdResult {
    let env = rc::process_env;
    let ctx = LoadContext::from_process(&env);
    let config = Config::load(&ctx).map_err(|e| e.to_string())?;
    let target = rc::write_target(&ctx).ok();
    if json {
        print_json(&ShowReport {
            ok: true,
            files: config
                .files
                .iter()
                .map(|(p, _)| p.display().to_string())
                .collect(),
            write_target: target.map(|t| t.display().to_string()),
            settings: config.entries(),
            warnings: &config.warnings,
        });
        return Ok(ExitCode::SUCCESS);
    }
    warn_all(&config.warnings);
    if config.files.is_empty() {
        println!("No .rsvsimrc found.");
    } else {
        println!("Read (later files win):");
        for (p, source) in &config.files {
            println!("  {:10}  {}", source.short(), p.display());
        }
    }
    if let Some(t) = &target {
        println!("rsvsim setup / config set write to: {}", t.display());
    }
    let entries = config.entries();
    if entries.is_empty() {
        println!("\nNo settings yet. Run `rsvsim setup`.");
        return Ok(ExitCode::SUCCESS);
    }
    let kw = entries.iter().map(|e| e.key.len()).max().unwrap_or(0);
    let values: Vec<String> =
        entries.iter().map(|e| e.value.to_string()).collect();
    let vw = values.iter().map(String::len).max().unwrap_or(0).min(48);
    println!();
    for (e, v) in entries.iter().zip(&values) {
        println!("  {:kw$}  {:vw$}  {}", e.key, v, e.source.short());
    }
    Ok(ExitCode::SUCCESS)
}

pub fn set(json: bool, key: &str, raw: &str) -> CmdResult {
    let value =
        rc::parse_value_str(key, raw).map_err(|e| format!("{key}: {e}"))?;
    let env = rc::process_env;
    let ctx = LoadContext::from_process(&env);
    let target = rc::write_target(&ctx).map_err(|e| e.to_string())?;
    rc::update_file(&target, &[(key, value.clone())])
        .map_err(|e| e.to_string())?;
    if json {
        print_json(&serde_json::json!({
            "ok": true, "key": key, "value": value, "rc_file": target,
        }));
    } else {
        println!("Set {key} = {value} in {}", target.display());
    }
    Ok(ExitCode::SUCCESS)
}

pub fn edit(json: bool) -> CmdResult {
    if json {
        return Err(
            "`config edit` is interactive; use `config set` with --json".into(),
        );
    }
    let env = rc::process_env;
    let ctx = LoadContext::from_process(&env);
    let target = rc::write_target(&ctx).map_err(|e| e.to_string())?;
    if rc::ensure_file(&target).map_err(|e| e.to_string())? {
        println!("Created {}", target.display());
    }
    let editor = rc::process_env("VISUAL")
        .or_else(|| rc::process_env("EDITOR"))
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".into()
            } else {
                "vi".into()
            }
        });
    // EDITOR may hold arguments, for example "code --wait"
    let mut parts = editor.split_whitespace();
    let program = parts.next().unwrap_or("vi");
    let status = Command::new(program)
        .args(parts)
        .arg(&target)
        .status()
        .map_err(|e| {
            format!(
                "can't start the editor `{editor}`: {e} (set VISUAL or EDITOR)"
            )
        })?;
    if !status.success() {
        return Err(format!("the editor exited with {status}"));
    }
    // check what was saved
    match Config::load(&ctx) {
        Ok(cfg) => {
            warn_all(&cfg.warnings);
            println!("{} is valid.", target.display());
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => Err(format!("the file has a problem: {e}")),
    }
}
