//! `rsvsim doctor`: check every tool and print the fix for what is missing.

use std::{path::PathBuf, process::Command, process::ExitCode};

use rsvsim_toolchain::{
    cxx,
    rc::{Config, LoadContext, process_env},
    verilator,
};
use serde::Serialize;

use crate::{
    output::{CmdResult, print_json},
    toolchain,
};

#[derive(Serialize)]
struct Check {
    name: &'static str,
    /// "ok", "missing", "problem" or "info".
    status: &'static str,
    detail: String,
    fix: Vec<String>,
}

fn hints(h: Vec<cxx::InstallHint>) -> Vec<String> {
    h.into_iter()
        .map(|h| format!("{}: {}", h.description, h.command.join(" ")))
        .collect()
}

pub fn run(json: bool) -> CmdResult {
    let mut checks: Vec<Check> = Vec::new();
    let env = process_env;
    let ctx = LoadContext::from_process(&env);

    let config = match Config::load(&ctx) {
        Ok(c) => {
            let files: Vec<String> = c
                .files
                .iter()
                .map(|(p, _)| p.display().to_string())
                .collect();
            checks.push(Check {
                name: "config",
                status: "ok",
                detail: if files.is_empty() {
                    "no .rsvsimrc yet (`rsvsim setup` writes one)".into()
                } else {
                    files.join(", ")
                },
                fix: vec![],
            });
            c
        }
        Err(e) => {
            checks.push(Check {
                name: "config",
                status: "problem",
                detail: e.to_string(),
                fix: vec!["fix the file, or run `rsvsim config edit`".into()],
            });
            Config::default()
        }
    };

    let mut notes = Vec::new();
    match toolchain::compiler(&config, None, &mut notes) {
        Ok(c) => checks.push(Check {
            name: "C++ compiler",
            status: "ok",
            detail: format!(
                "{} ({}; C++20 coroutines {})",
                c.path.display(),
                c.version,
                if c.coroutines { "OK" } else { "missing" }
            ),
            fix: std::mem::take(&mut notes),
        }),
        Err(e) => checks.push(Check {
            name: "C++ compiler",
            status: "missing",
            detail: e,
            fix: hints(cxx::install_hints()),
        }),
    }

    match toolchain::verilator(&config, None, &mut notes) {
        Ok(v) => {
            let version = verilator::check(&v.bin).version.unwrap_or_default();
            checks.push(Check {
                name: "Verilator",
                status: "ok",
                detail: format!(
                    "{} ({version}; root {})",
                    v.bin.display(),
                    v.root.display()
                ),
                fix: std::mem::take(&mut notes),
            });
        }
        Err(e) => checks.push(Check {
            name: "Verilator",
            status: "missing",
            detail: e,
            fix: hints(verilator::install_hints()),
        }),
    }

    let docker: PathBuf = crate::sim::docker_program(&config);
    let image = crate::sim::docker_image(&config);
    let docker_check = match Command::new(&docker)
        .args(["version", "--format", "{{.Server.Version}}"])
        .output()
    {
        Ok(o) if o.status.success() => Check {
            name: "Docker",
            status: "ok",
            detail: format!(
                "{} (server {}); image {image}: {}",
                docker.display(),
                String::from_utf8_lossy(&o.stdout).trim(),
                match rsvsim_toolchain::docker::image_present(&docker, &image) {
                    Ok(true) => "pulled",
                    Ok(false) => "not pulled yet (pulled on first use)",
                    Err(_) => "unknown",
                }
            ),
            fix: vec![],
        },
        Ok(o) => Check {
            name: "Docker",
            status: "info",
            detail: format!(
                "installed, but the daemon isn't reachable: {}",
                String::from_utf8_lossy(&o.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
            ),
            fix: vec![
                "start Docker Desktop (optional: only for --backend docker)"
                    .into(),
            ],
        },
        Err(_) => Check {
            name: "Docker",
            status: "info",
            detail: "not installed (optional: only for --backend docker)"
                .into(),
            fix: vec![],
        },
    };
    checks.push(docker_check);

    checks.push(match crate::wave::find_viewer(&config) {
        Some(v) => Check {
            name: "Wave viewer",
            status: "ok",
            detail: v.display().to_string(),
            fix: vec![],
        },
        None => Check {
            name: "Wave viewer",
            status: "info",
            detail: "none found (optional: only for `rsvsim wave`)".into(),
            fix: vec![
                "install Surfer (https://surfer-project.org) or GTKWave, or set tools.wave_viewer"
                    .into(),
            ],
        },
    });

    let in_docker = crate::spice::use_docker(&config, None);
    checks.push(match crate::spice::find_ngspice(&config) {
        _ if in_docker => Check {
            name: "ngspice",
            status: "info",
            detail: format!(
                "in the Docker image {} (spice.backend = docker)",
                crate::sim::docker_image(&config)
            ),
            fix: vec![],
        },
        Some(p) => Check {
            name: "ngspice",
            status: "ok",
            detail: match crate::spice::version(&p) {
                Some(v) => format!("{} ({v})", p.display()),
                None => p.display().to_string(),
            },
            fix: vec![],
        },
        None => Check {
            name: "ngspice",
            status: "info",
            detail: "not found (optional: only for `rsvsim spice`)".into(),
            fix: vec![
                "install ngspice, or `rsvsim config set tools.ngspice <path>`"
                    .into(),
            ],
        },
    });

    if let Ok(cwd) = std::env::current_dir() {
        match rsvsim_project::find(&cwd) {
            Some(f) => match rsvsim_project::Project::load(&f) {
                Ok(p) => checks.push(Check {
                    name: "project",
                    status: "ok",
                    detail: format!(
                        "{} ({} source file{}, top {})",
                        f.display(),
                        p.sources.len(),
                        if p.sources.len() == 1 { "" } else { "s" },
                        p.top.as_deref().unwrap_or("not set")
                    ),
                    fix: vec![],
                }),
                Err(e) => checks.push(Check {
                    name: "project",
                    status: "problem",
                    detail: e.to_string(),
                    fix: vec![],
                }),
            },
            None => checks.push(Check {
                name: "project",
                status: "info",
                detail: "no rsvsim.toml here".into(),
                fix: vec!["`rsvsim init` creates one".into()],
            }),
        }
    }

    let ok = !checks
        .iter()
        .any(|c| c.status == "missing" || c.status == "problem");
    if json {
        print_json(&serde_json::json!({ "ok": ok, "checks": checks }));
    } else {
        for c in &checks {
            let mark = match c.status {
                "ok" => "ok     ",
                "info" => "info   ",
                "missing" => "MISSING",
                _ => "PROBLEM",
            };
            println!("{mark} {:<13} {}", c.name, c.detail);
            for f in &c.fix {
                println!("        {:<13} -> {f}", "");
            }
        }
        println!(
            "\n{}",
            if ok {
                "Everything needed for `rsvsim run` is in place."
            } else {
                "Fix the items marked MISSING or PROBLEM, then run `rsvsim doctor` again."
            }
        );
    }
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
