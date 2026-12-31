//! `rsvsim init`: write `rsvsim.toml` for the `.sv`/`.v` files in this folder
//! and guess the top module (a module without ports, preferring testbench
//! names).

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

use rsvsim_hdl::{ParseOptions, parse_file};
use rsvsim_project::{PROJECT_FILE_NAME, expand, init_text};

use rsvsim_toolchain::rc::{RC_ENV_VAR, RC_FILE_NAME, project_template};

use crate::output::{CmdResult, print_json};

/// Pick the top module from (name, number of ports) pairs. Returns the
/// choice and a note when it is a guess.
pub fn guess_top(
    modules: &[(String, usize)],
) -> (Option<String>, Option<String>) {
    let portless: Vec<&String> = modules
        .iter()
        .filter(|(_, n)| *n == 0)
        .map(|(m, _)| m)
        .collect();
    let looks_like_tb = |m: &&String| {
        let l = m.to_lowercase();
        l.starts_with("tb")
            || l.ends_with("tb")
            || l.contains("test")
            || l.contains("bench")
    };
    let preferred: Vec<&String> =
        portless.iter().copied().filter(looks_like_tb).collect();
    match (preferred.as_slice(), portless.as_slice()) {
        ([one], _) => (Some((*one).clone()), None),
        (_, [one]) => (Some((*one).clone()), None),
        ([first, ..], all) | ([], all @ [first, ..]) => (
            Some((*first).clone()),
            Some(format!(
                "several modules could be the top ({}); check `top`",
                all.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        ),
        _ => (
            None,
            Some(
                "no module without ports found; set `top` to your testbench"
                    .into(),
            ),
        ),
    }
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Write the project's `.rsvsimrc`; one that exists stays as it is.
fn write_rc(root: &Path) -> Result<PathBuf, String> {
    let path = root.join(RC_FILE_NAME);
    fs::File::create_new(&path)
        .and_then(|mut f| f.write_all(project_template().as_bytes()))
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(path)
}

fn say_rc(path: &Path) {
    println!(
        "wrote {} (every setting is off; remove a # to use one here)",
        path.display()
    );
    if std::env::var_os(RC_ENV_VAR).is_some() {
        println!("note: {RC_ENV_VAR} is set, so this file is not read");
    }
}

pub fn run(json: bool, force: bool, rc: bool) -> CmdResult {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let target = root.join(PROJECT_FILE_NAME);
    let rc_file = root.join(RC_FILE_NAME);
    if rc && rc_file.exists() {
        return Err(format!(
            "{} already exists; edit it, or delete it first",
            rc_file.display()
        ));
    }
    if rc && target.exists() && !force {
        // a project already: only the settings are missing
        let path = write_rc(&root)?;
        if json {
            print_json(&serde_json::json!({ "ok": true, "rc": path }));
        } else {
            say_rc(&path);
        }
        return Ok(ExitCode::SUCCESS);
    }
    if target.exists() && !force {
        return Err(format!(
            "{} already exists (use --force to replace it)",
            target.display()
        ));
    }
    let mut files = expand(&root, "**/*.sv")?;
    files.extend(expand(&root, "**/*.v")?);
    if files.is_empty() {
        return Err("no .sv or .v files in this folder or below".into());
    }
    // Files declaring packages go first: Verilator needs them before use.
    let mut with_pkg = Vec::new();
    let mut others = Vec::new();
    let mut modules = Vec::new();
    let mut unreadable = Vec::new();
    for f in &files {
        let text = fs::read_to_string(f).unwrap_or_default();
        if text.lines().any(|l| l.trim_start().starts_with("package ")) {
            with_pkg.push(f);
        } else {
            others.push(f);
        }
        match parse_file(f, &ParseOptions::default()) {
            Ok(ms) => {
                modules.extend(ms.into_iter().map(|m| (m.name, m.ports.len())))
            }
            Err(_) => unreadable.push(rel(&root, f)),
        }
    }
    let sources: Vec<String> = with_pkg
        .iter()
        .chain(&others)
        .map(|f| rel(&root, f))
        .collect();
    let (top, mut note) = guess_top(&modules);
    if !unreadable.is_empty() {
        let n = format!(
            "rSVsim couldn't read the modules in: {} (they are still listed)",
            unreadable.join(", ")
        );
        note = Some(match note {
            Some(x) => format!("{x}\n{n}"),
            None => n,
        });
    }
    fs::write(
        &target,
        init_text(top.as_deref(), &sources, note.as_deref()),
    )
    .map_err(|e| format!("can't write {}: {e}", target.display()))?;
    let rc = if rc { Some(write_rc(&root)?) } else { None };
    if json {
        print_json(&serde_json::json!({
            "ok": true, "file": target, "top": top, "sources": sources, "note": note,
            "rc": rc,
        }));
    } else {
        println!(
            "wrote {} ({} source file{}, top {})",
            target.display(),
            sources.len(),
            if sources.len() == 1 { "" } else { "s" },
            top.as_deref().unwrap_or("not set")
        );
        if let Some(n) = note {
            println!("note: {n}");
        }
        if let Some(p) = &rc {
            say_rc(p);
        }
        println!("next: `rsvsim run`");
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::guess_top;

    fn m(v: &[(&str, usize)]) -> Vec<(String, usize)> {
        v.iter().map(|(a, b)| (a.to_string(), *b)).collect()
    }

    #[test]
    fn top_guessing() {
        assert_eq!(
            guess_top(&m(&[("fifo", 5), ("tb", 0)])).0.as_deref(),
            Some("tb")
        );
        let (t, note) = guess_top(&m(&[("fifo_tb", 0), ("helper", 0)]));
        assert_eq!(t.as_deref(), Some("fifo_tb"));
        assert!(note.is_none());
        let (t, note) = guess_top(&m(&[("a", 0), ("b", 0)]));
        assert_eq!(t.as_deref(), Some("a"));
        assert!(note.unwrap().contains("a, b"));
        let (t, note) = guess_top(&m(&[("fifo", 3)]));
        assert!(t.is_none() && note.is_some());
    }
}
