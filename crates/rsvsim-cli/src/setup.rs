//! `rsvsim setup`: find and check the C++ compiler and Verilator, ask the user
//! to choose, and save the choice to the user rc file (plan section 2b).

use std::{path::PathBuf, process::ExitCode};

use rsvsim_toolchain::{
    cxx::{self, Candidate, Compiler, CxxKind, InstallHint},
    os,
    rc::{self, Config, LoadContext, Value},
    verilator::{self, Verilator},
};
use serde::Serialize;

use crate::output::{
    CmdResult, ask, interactive, print_json, show_command, warn_all,
};

#[derive(Serialize)]
struct Report<'a> {
    ok: bool,
    compilers: &'a [Compiler],
    chosen: Option<&'a Compiler>,
    verilator: Option<&'a Verilator>,
    verilator_install: Vec<InstallHint>,
    rc_file: Option<PathBuf>,
}

pub fn run(json: bool, yes: bool, cxx_arg: Option<&str>) -> CmdResult {
    let env = rc::process_env;
    let ctx = LoadContext::from_process(&env);
    let config = Config::load(&ctx).map_err(|e| e.to_string())?;
    warn_all(&config.warnings);
    let extra_dirs: Vec<PathBuf> = config
        .get_list("env.path_prepend")
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let ask_user = interactive() && !yes && !json;

    let mut compilers = detect(&config, &extra_dirs, cxx_arg)?;
    if !compilers.iter().any(Compiler::usable) {
        if !json {
            print_compilers(&compilers);
            eprintln!(
                "\nNo working C++ compiler found. rSVsim needs one that supports C++20."
            );
        }
        if !offer_install(&cxx::install_hints(), ask_user, json) {
            if json {
                print_json(&serde_json::json!({
                    "ok": false,
                    "error": "no working C++ compiler",
                    "compilers": compilers,
                    "install": cxx::install_hints(),
                }));
                return Ok(ExitCode::FAILURE);
            }
            return Err("no working C++ compiler; install one (see above) and run `rsvsim setup` again, or let `rsvsim setup --install` install it".into());
        }
        compilers = detect(&config, &extra_dirs, cxx_arg)?;
    }

    if !json {
        print_compilers(&compilers);
    }
    let usable: Vec<&Compiler> =
        compilers.iter().filter(|c| c.usable()).collect();
    if usable.is_empty() {
        return Err("still no working C++ compiler".into());
    }
    let configured = config.get_str("tools.cxx").map(PathBuf::from);
    let default_idx = cxx_arg
        .map(|_| 0)
        .or_else(|| {
            configured
                .as_ref()
                .and_then(|p| usable.iter().position(|c| &c.path == p))
        })
        .unwrap_or(0);

    let mut chosen: Compiler = usable[default_idx].clone();
    if ask_user && usable.len() > 1 {
        loop {
            let answer = ask(&format!(
                "\nChoose a compiler [1-{}], p = enter a path, q = quit (default {}): ",
                usable.len(),
                default_idx + 1
            ));
            let Some(answer) = answer else { break };
            match answer.as_str() {
                "" => break,
                "q" | "Q" => {
                    return Err("setup cancelled; nothing was saved".into());
                }
                "p" | "P" => {
                    let Some(path) = ask("Path to the C++ compiler: ")
                        .filter(|p| !p.is_empty())
                    else {
                        continue;
                    };
                    let c = cxx::check(&Candidate {
                        path: resolve(&path, &extra_dirs),
                        vcvars: None,
                    });
                    if c.usable() {
                        chosen = c;
                        break;
                    }
                    println!(
                        "  can't use it: {}",
                        c.problem.as_deref().unwrap_or("unknown problem")
                    );
                }
                n => match n.parse::<usize>() {
                    Ok(i) if (1..=usable.len()).contains(&i) => {
                        chosen = usable[i - 1].clone();
                        break;
                    }
                    _ => println!("  please answer 1-{}, p or q", usable.len()),
                },
            }
        }
    }

    // Verilator: optional at this stage, reported and saved if found.
    let configured_v = config.get_str("tools.verilator").map(PathBuf::from);
    let root = config.get_str("tools.verilator_root").map(PathBuf::from);
    let v_checked: Vec<Verilator> = verilator::find_candidates(
        configured_v.as_deref(),
        &extra_dirs,
        root.as_deref(),
    )
    .iter()
    .map(|p| verilator::check(p))
    .collect();
    let v_chosen = v_checked
        .iter()
        .find(|v| v.usable() && !v.is_perl_wrapper)
        .or_else(|| v_checked.iter().find(|v| v.usable()));

    let target = rc::write_target(&ctx).map_err(|e| e.to_string())?;
    let updates = tool_updates(&chosen, v_chosen);
    rc::update_file(&target, &updates).map_err(|e| e.to_string())?;

    if json {
        print_json(&Report {
            ok: true,
            compilers: &compilers,
            chosen: Some(&chosen),
            verilator: v_chosen,
            verilator_install: if v_chosen.is_none() {
                verilator::install_hints()
            } else {
                Vec::new()
            },
            rc_file: Some(target),
        });
        return Ok(ExitCode::SUCCESS);
    }

    println!(
        "\nC++ compiler: {} ({})",
        chosen.path.display(),
        chosen.version
    );
    match v_chosen {
        Some(v) => println!(
            "Verilator:    {} ({})",
            v.path.display(),
            v.version.as_deref().unwrap_or("?")
        ),
        None => {
            println!(
                "Verilator:    not found (needed from `rsvsim build`; setup can continue without it)"
            );
            for v in &v_checked {
                println!(
                    "  {}: {}",
                    v.path.display(),
                    v.problem.as_deref().unwrap_or("not usable")
                );
            }
            for h in verilator::install_hints() {
                if h.command.is_empty() {
                    println!("  {}", h.description);
                } else {
                    println!(
                        "  {}: {}",
                        h.description,
                        show_command(&h.command)
                    );
                }
            }
        }
    }
    println!("Saved to {}", target.display());
    Ok(ExitCode::SUCCESS)
}

/// What `.rsvsimrc` gets for a compiler and Verilator on this computer.
pub(crate) fn tool_updates(
    chosen: &Compiler,
    v_chosen: Option<&Verilator>,
) -> Vec<(&'static str, Value)> {
    let mut updates: Vec<(&str, Value)> = vec![
        ("tools.cxx", Value::Str(chosen.path.display().to_string())),
        ("checked.cxx_version", Value::Str(chosen.version.clone())),
        ("checked.cxx_coroutines", Value::Bool(chosen.coroutines)),
        (
            "checked.cxx_coroutine_flags",
            Value::List(chosen.coroutine_flags.clone()),
        ),
        ("checked.date", Value::Str(os::today())),
    ];
    if let Some(kind) = chosen.kind.rc_name() {
        updates.push(("tools.cxx_kind", Value::Str(kind.into())));
    }
    if let Some(v) = &chosen.vcvars {
        updates.push(("msvc.vcvars", Value::Str(v.display().to_string())));
    }
    if let Some(v) = v_chosen {
        updates.push((
            "tools.verilator",
            Value::Str(v.path.display().to_string()),
        ));
        if let Some(ver) = &v.version {
            updates
                .push(("checked.verilator_version", Value::Str(ver.clone())));
        }
    }
    updates
}

/// Find and check compilers; `cxx_arg` (from `--cxx`) and the configured
/// compiler come first.
pub(crate) fn detect(
    config: &Config,
    extra_dirs: &[PathBuf],
    cxx_arg: Option<&str>,
) -> Result<Vec<Compiler>, String> {
    let mut candidates = Vec::new();
    let vcvars = config.get_str("msvc.vcvars").map(PathBuf::from);
    let msvc_kind = config.get_str("tools.cxx_kind") == Some("msvc");
    for p in cxx_arg.into_iter().chain(config.get_str("tools.cxx")) {
        candidates.push(Candidate {
            path: resolve(p, extra_dirs),
            vcvars: if msvc_kind { vcvars.clone() } else { None },
        });
    }
    candidates.extend(cxx::find_candidates(extra_dirs));
    let mut seen = Vec::new();
    candidates.retain(|c| {
        let key =
            std::fs::canonicalize(&c.path).unwrap_or_else(|_| c.path.clone());
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    let checked: Vec<Compiler> = candidates.iter().map(cxx::check).collect();
    if let Some(arg) = cxx_arg
        && let Some(c) = checked.first().filter(|c| !c.usable())
    {
        return Err(format!(
            "--cxx {arg}: can't use it: {}",
            c.problem.as_deref().unwrap_or("unknown problem")
        ));
    }
    Ok(cxx::dedupe_checked(checked))
}

pub(crate) use rsvsim_toolchain::select::resolve_program as resolve;

fn kind_name(k: CxxKind) -> &'static str {
    match k {
        CxxKind::AppleClang => "Apple clang",
        CxxKind::Clang => "clang",
        CxxKind::Gcc => "GCC",
        CxxKind::Msvc => "MSVC",
        CxxKind::Unknown => "unknown",
    }
}

fn print_compilers(compilers: &[Compiler]) {
    println!("C++ compilers found:");
    if compilers.is_empty() {
        println!("  (none)");
    }
    let mut n = 0;
    for c in compilers {
        let shown = match &c.vcvars {
            Some(v) => format!("cl.exe (via {})", v.display()),
            None => c.path.display().to_string(),
        };
        if c.usable() {
            n += 1;
            println!(
                "  [{n}] {shown}\n      {} | {} | C++20 coroutines OK",
                kind_name(c.kind),
                c.version
            );
        } else {
            println!(
                "  [x] {shown}\n      {} | {} | can't use: {}",
                kind_name(c.kind),
                if c.version.is_empty() {
                    "?"
                } else {
                    &c.version
                },
                c.problem
                    .as_deref()
                    .unwrap_or("C++20 coroutines not supported")
            );
        }
    }
}

/// Print install hints; in a terminal, offer to run the first one. Returns
/// true if an install command was run successfully.
fn offer_install(hints: &[InstallHint], ask_user: bool, json: bool) -> bool {
    if json {
        return false;
    }
    eprintln!("To install one:");
    for h in hints {
        if h.command.is_empty() {
            eprintln!("  {}", h.description);
        } else {
            eprintln!("  {}: {}", h.description, show_command(&h.command));
        }
    }
    let Some(first) = hints.iter().find(|h| !h.command.is_empty()) else {
        return false;
    };
    if !ask_user {
        return false;
    }
    let answer = ask(&format!(
        "\nRun `{}` now? [y/N] ",
        show_command(&first.command)
    ))
    .unwrap_or_default();
    if !matches!(answer.as_str(), "y" | "Y" | "yes") {
        return false;
    }
    match std::process::Command::new(&first.command[0])
        .args(&first.command[1..])
        .status()
    {
        Ok(s) if s.success() => {
            println!("Install finished; checking again.");
            true
        }
        Ok(s) => {
            eprintln!("The install command failed ({s}).");
            false
        }
        Err(e) => {
            eprintln!("Can't run it: {e}");
            false
        }
    }
}
