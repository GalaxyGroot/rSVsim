//! `rsvsim doctor`: check every tool and print the fix for what is missing.

use std::{path::PathBuf, process::Command, process::ExitCode};

use rsvsim_toolchain::{
    cxx::{self, Compiler},
    docker, os,
    rc::{self, Config, LoadContext, Value, process_env},
    verilator::{self, Verilator},
};
use serde::Serialize;

use crate::{
    output::{CmdResult, ask, interactive, print_json},
    setup, sim, spice, toolchain,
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

/// Where a tool runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Here,
    Docker,
}

/// What was found of one tool (Verilator with its C++ compiler, or ngspice).
struct Tool {
    name: &'static str,
    /// The one on this computer that works, for people.
    here: Option<String>,
    /// `.rsvsimrc` names that one.
    saved: bool,
    /// The one in the Docker image; `None` when that isn't known.
    docker: Option<Option<String>>,
    /// Where it runs with the present settings.
    now: Place,
}

impl Tool {
    fn has(&self, p: Place) -> bool {
        match p {
            Place::Here => self.here.is_some(),
            Place::Docker => matches!(self.docker, Some(Some(_))),
        }
    }

    /// The places to offer, the best first; empty when there is nothing to
    /// change (or, with `choose`, nothing to choose from).
    fn offers(&self, choose: bool) -> Vec<Place> {
        let other = match self.now {
            Place::Here => Place::Docker,
            Place::Docker => Place::Here,
        };
        // Docker isn't running: no reason to give up on it
        if self.now == Place::Docker && self.docker.is_none() {
            return Vec::new();
        }
        let settled =
            self.has(self.now) && (self.now == Place::Docker || self.saved);
        if settled && !(choose && self.has(other)) {
            return Vec::new();
        }
        [self.now, other]
            .into_iter()
            .filter(|p| self.has(*p))
            .collect()
    }

    fn describe(&self, p: Place, image: &str) -> String {
        match (p, &self.here, &self.docker) {
            (Place::Here, Some(t), _) => format!("this computer: {t}"),
            (Place::Docker, _, Some(Some(v))) => {
                format!("Docker: {image} ({v})")
            }
            _ => "not found".into(),
        }
    }

    /// Ask where to run it. `None`: leave it as it is.
    fn ask(
        &self,
        offers: &[Place],
        image: &str,
        ask: &mut dyn FnMut(&str) -> Option<String>,
    ) -> Option<Place> {
        let first = *offers.first()?;
        if offers.len() == 1 {
            let q = format!(
                "\n{} was found on {}\nUse and save it? [y/N] ",
                self.name,
                self.describe(first, image)
            );
            return matches!(ask(&q)?.as_str(), "y" | "Y" | "yes")
                .then_some(first);
        }
        let mut q = format!("\nWhere should {} run?\n", self.name);
        for (i, p) in offers.iter().enumerate() {
            q.push_str(&format!(
                "  [{}] {}\n",
                i + 1,
                self.describe(*p, image)
            ));
        }
        q.push_str("Choose 1 or 2 (Enter = 1, s = skip): ");
        loop {
            match ask(&q)?.as_str() {
                "" | "1" => return Some(first),
                "2" => return offers.get(1).copied(),
                "s" | "S" => return None,
                _ => {}
            }
        }
    }
}

/// The Docker side: does it answer, and what is in the image?
struct Image {
    program: PathBuf,
    name: String,
    /// The server's version, or why there is none.
    server: Result<String, String>,
    pulled: bool,
    verilator: Option<String>,
    ngspice: Option<String>,
}

impl Image {
    fn look(config: &Config) -> Self {
        let mut i = Image {
            program: sim::docker_program(config),
            name: sim::docker_image(config),
            server: Err(String::new()),
            pulled: false,
            verilator: None,
            ngspice: None,
        };
        i.server = match Command::new(&i.program)
            .args(["version", "--format", "{{.Server.Version}}"])
            .output()
        {
            Ok(o) if o.status.success() => {
                Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
            }
            Ok(o) => Err(format!(
                "installed, but it doesn't answer: {}",
                String::from_utf8_lossy(&o.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
            )),
            Err(_) => Err("not installed".into()),
        };
        i.pulled = i.server.is_ok()
            && docker::image_present(&i.program, &i.name).unwrap_or(false);
        if i.pulled
            && let Ok(o) = Command::new(&i.program)
                .args(["run", "--rm", "--network", "none"])
                .args(["--entrypoint", "sh", &i.name, "-c"])
                .arg("verilator --version; ngspice --version")
                .output()
        {
            let text = String::from_utf8_lossy(&o.stdout);
            i.verilator = verilator_line(&text);
            i.ngspice = spice::version_line(&text);
        }
        i
    }

    /// A tool in the image; `None` when that isn't known.
    fn tool(&self, version: &Option<String>) -> Option<Option<String>> {
        self.pulled.then(|| version.clone())
    }

    fn check(&self) -> Check {
        let program = self.program.display();
        let (status, detail, fix) = match &self.server {
            Ok(v) => (
                "ok",
                format!(
                    "{program} (server {v}); image {}: {}",
                    self.name,
                    if self.pulled {
                        "pulled"
                    } else {
                        "not pulled yet (pulled on first use)"
                    }
                ),
                vec![],
            ),
            Err(e) => (
                "info",
                format!("{e} (optional: for tools that run in Docker)"),
                vec![],
            ),
        };
        Check {
            name: "Docker",
            status,
            detail,
            fix,
        }
    }

    /// The check of a tool that is set to run in Docker.
    fn tool_check(
        &self,
        name: &'static str,
        version: &Option<String>,
        key: &str,
    ) -> Check {
        let (status, detail, fix) = match (&self.server, version) {
            (Err(e), _) => (
                "problem",
                format!("set to run in Docker, but Docker is {e}"),
                vec![
                    "start Docker (Docker Desktop, or the Docker service)"
                        .to_string(),
                    format!(
                        "or run it on this computer: `rsvsim config set {key} native`"
                    ),
                ],
            ),
            (Ok(_), Some(v)) => {
                ("ok", format!("in Docker: {} ({v})", self.name), vec![])
            }
            (Ok(_), None) if self.pulled => (
                "problem",
                format!("the Docker image {} has no {name}", self.name),
                vec![format!(
                    "an image with Verilator and ngspice: `rsvsim config set docker.image {FULL_IMAGE}`"
                )],
            ),
            (Ok(_), None) => (
                "ok",
                format!("in Docker: {} (pulled on first use)", self.name),
                vec![],
            ),
        };
        Check {
            name,
            status,
            detail,
            fix,
        }
    }
}

/// The image that has both tools.
const FULL_IMAGE: &str = "ghcr.io/galaxygroot/asic-tools";

/// `Verilator 5.054` of `verilator --version`.
fn verilator_line(text: &str) -> Option<String> {
    let l = text.lines().find(|l| l.starts_with("Verilator "))?;
    Some(l.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
}

/// The new values for `tool` in `place`, without those already in `config`.
fn updates(
    config: &Config,
    place: Place,
    key: &'static str,
    here: Vec<(&'static str, Value)>,
) -> Vec<(&'static str, Value)> {
    let docker = place == Place::Docker;
    let mut all = Vec::new();
    if docker != (config.get_str(key) == Some("docker")) {
        let name = if docker { "docker" } else { "native" };
        all.push((key, Value::Str(name.into())));
    }
    if !docker {
        all.extend(here);
    }
    all.retain(|(k, v)| config.get(k) != Some(v));
    all
}

fn shown(v: &Value) -> String {
    match v {
        Value::Str(s) => s.clone(),
        v => format!("{v:?}"),
    }
}

/// Lines for people: not the notes `setup` keeps for itself.
fn visible(all: &[(&'static str, Value)]) -> Vec<(&'static str, String)> {
    all.iter()
        .filter(|(k, _)| !k.starts_with("checked."))
        .map(|(k, v)| (*k, shown(v)))
        .collect()
}

/// Show the lines, ask, save them.
fn save(
    ctx: &LoadContext,
    config: &Config,
    all: &[(&'static str, Value)],
) -> Result<(), String> {
    let target = rc::write_target(ctx).map_err(|e| e.to_string())?;
    println!("\nTo save in {}:", target.display());
    for (k, v) in visible(all) {
        let was = config
            .get(k)
            .map_or(String::new(), |w| format!("   (was {})", shown(w)));
        println!("  {k} = {v}{was}");
    }
    if !matches!(ask("Save? [y/N] ").as_deref(), Some("y" | "Y" | "yes")) {
        println!("Nothing was saved.");
        return Ok(());
    }
    rc::update_file(&target, all).map_err(|e| e.to_string())?;
    println!("Saved.");
    // a project's file or the environment may say something else
    let now = Config::load(ctx).map_err(|e| e.to_string())?;
    for (k, v) in all {
        if now.get(k) != Some(v)
            && let Some((w, source)) = now.get_with_source(k)
        {
            println!(
                "But {k} = {} from {} is used here.",
                shown(w),
                source.short()
            );
        }
    }
    Ok(())
}

pub fn run(json: bool, choose: bool) -> CmdResult {
    let mut checks: Vec<Check> = Vec::new();
    let env = process_env;
    let ctx = LoadContext::from_process(&env);

    let mut readable = true;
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
            readable = false;
            Config::default()
        }
    };

    let image = Image::look(&config);
    let dirs = toolchain::extra_dirs(&config);

    // Verilator, with the C++ compiler it needs
    let in_docker = sim::use_docker(&config, None);
    let mut notes = Vec::new();
    let compiler = toolchain::compiler(&config, None, &mut notes);
    let cxx_notes = std::mem::take(&mut notes);
    let bin = toolchain::verilator(&config, None, &mut notes);
    // the saved one is gone: is there another?
    let other_cxx: Option<Compiler> = match &compiler {
        Ok(c) => Some(c.clone()),
        Err(_) => setup::detect(&config, &dirs, None)?
            .into_iter()
            .find(Compiler::usable),
    };
    let other_bin: Option<Verilator> = match &bin {
        Ok(v) => Some(verilator::check(&v.bin)),
        Err(_) => verilator::find_candidates(None, &dirs, None)
            .iter()
            .map(|p| verilator::check(p))
            .find(Verilator::usable),
    };
    let simulator = Tool {
        name: "Verilator",
        here: other_cxx.as_ref().and(other_bin.as_ref()).map(|v| {
            format!(
                "{} ({})",
                v.path.display(),
                v.version.as_deref().unwrap_or("?")
            )
        }),
        saved: compiler.is_ok()
            && bin.is_ok()
            && config.get_str("tools.cxx").is_some()
            && config.get_str("tools.verilator").is_some(),
        docker: image.tool(&image.verilator),
        now: if in_docker {
            Place::Docker
        } else {
            Place::Here
        },
    };
    if in_docker {
        checks.push(image.tool_check(
            "Verilator",
            &image.verilator,
            "build.backend",
        ));
    } else {
        checks.push(match &compiler {
            Ok(c) => Check {
                name: "C++ compiler",
                status: "ok",
                detail: format!(
                    "{} ({}; C++20 coroutines {})",
                    c.path.display(),
                    c.version,
                    if c.coroutines { "OK" } else { "missing" }
                ),
                fix: cxx_notes,
            },
            Err(e) => Check {
                name: "C++ compiler",
                status: "missing",
                detail: e.clone(),
                fix: hints(cxx::install_hints()),
            },
        });
        checks.push(match &bin {
            Ok(v) => Check {
                name: "Verilator",
                status: "ok",
                detail: format!(
                    "{} ({}; root {})",
                    v.bin.display(),
                    verilator::check(&v.bin).version.unwrap_or_default(),
                    v.root.display()
                ),
                fix: notes,
            },
            Err(e) => Check {
                name: "Verilator",
                status: "missing",
                detail: e.clone(),
                fix: hints(verilator::install_hints()),
            },
        });
    }

    // ngspice
    let in_docker = spice::use_docker(&config, None);
    let found = spice::find_ngspice(&config);
    let saved = found.as_ref().is_some_and(|p| p.is_file())
        && config.get_str("tools.ngspice").is_some();
    let ngspice = found
        .clone()
        .filter(|p| p.is_file())
        .or_else(|| spice::detect_ngspice(&config));
    let here = ngspice.as_ref().map(|p| match spice::version(p) {
        Some(v) => format!("{} ({v})", p.display()),
        None => p.display().to_string(),
    });
    checks.push(if in_docker {
        image.tool_check("ngspice", &image.ngspice, "spice.backend")
    } else if let (Some(p), false) =
        (&found, found.as_ref().is_some_and(|p| p.is_file()))
    {
        Check {
            name: "ngspice",
            status: "problem",
            detail: format!(
                "tools.ngspice names {}, which is not there",
                p.display()
            ),
            fix: vec!["`rsvsim config set tools.ngspice <path>`".into()],
        }
    } else if let Some(t) = &here {
        Check {
            name: "ngspice",
            status: "ok",
            detail: t.clone(),
            fix: vec![],
        }
    } else {
        Check {
            name: "ngspice",
            status: "info",
            detail: "not found (optional: only for `rsvsim spice`)".into(),
            fix: vec![
                "install ngspice, or `rsvsim config set tools.ngspice <path>`"
                    .into(),
            ],
        }
    });
    let spice_tool = Tool {
        name: "ngspice",
        here,
        saved,
        docker: image.tool(&image.ngspice),
        now: if in_docker {
            Place::Docker
        } else {
            Place::Here
        },
    };
    checks.push(image.check());

    // rSVsim's own window; other viewers are the user's choice
    checks.push(match crate::wave::find_vision(&os::search_dirs(&dirs)) {
        Some(v) => Check {
            name: "Wave viewer",
            status: "ok",
            detail: v.display().to_string(),
            fix: vec![],
        },
        None => Check {
            name: "Wave viewer",
            status: "info",
            detail: "rsvsim-vision not found (optional: only for `rsvsim vision` and `debug --gui`)".into(),
            fix: vec![crate::wave::VISION_MISSING.into()],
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
    // what to change in .rsvsimrc, for a tool in a place
    let changes = |tool: &Tool, place: Place| {
        if tool.name == "ngspice" {
            let path = ngspice.iter().map(|p| {
                ("tools.ngspice", Value::Str(p.display().to_string()))
            });
            updates(&config, place, "spice.backend", path.collect())
        } else {
            let here = other_cxx
                .as_ref()
                .map(|c| setup::tool_updates(c, other_bin.as_ref()));
            updates(&config, place, "build.backend", here.unwrap_or_default())
        }
    };
    let mut asked: Vec<(&Tool, Vec<Place>)> = Vec::new();
    if readable {
        for t in [&simulator, &spice_tool] {
            let offers = t.offers(choose);
            if !offers.is_empty() {
                asked.push((t, offers));
            }
        }
    }
    let suggested: Vec<(&'static str, Value)> = asked
        .iter()
        .flat_map(|(t, offers)| changes(t, offers[0]))
        .collect();

    if json {
        let map: serde_json::Map<String, serde_json::Value> =
            visible(&suggested)
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.into()))
                .collect();
        print_json(
            &serde_json::json!({ "ok": ok, "checks": checks, "updates": map }),
        );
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
        if interactive() {
            let mut all = Vec::new();
            for (t, offers) in &asked {
                if let Some(p) = t.ask(offers, &image.name, &mut |q| ask(q)) {
                    all.extend(changes(t, p));
                }
            }
            if !visible(&all).is_empty() {
                save(&ctx, &config, &all)?;
            } else if choose && asked.is_empty() {
                println!("Each tool was found in one place only.");
            }
        } else if !suggested.is_empty() {
            println!(
                "\nTo save in .rsvsimrc (or run `rsvsim doctor` in a terminal to choose):"
            );
            for (k, v) in visible(&suggested) {
                println!("  rsvsim config set {k} \"{v}\"");
            }
        }
    }
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(here: bool, saved: bool, docker: Option<bool>, now: Place) -> Tool {
        Tool {
            name: "ngspice",
            here: here.then(|| "/usr/bin/ngspice (ngspice-45)".into()),
            saved,
            docker: docker.map(|d| d.then(|| "ngspice-47".into())),
            now,
        }
    }

    #[test]
    fn asks_only_when_something_changes() {
        use Place::{Docker, Here};
        let offers = |here, saved, docker, now, choose| {
            tool(here, saved, docker, now).offers(choose)
        };
        // saved, or in Docker as set: nothing to ask
        assert!(offers(true, true, Some(true), Here, false).is_empty());
        assert!(offers(true, false, Some(true), Docker, false).is_empty());
        // unless asked to; one place leaves no choice
        let both = offers(true, true, Some(true), Docker, true);
        assert_eq!(both, [Docker, Here]);
        assert!(offers(true, true, Some(false), Here, true).is_empty());
        // found, not saved yet
        let both = offers(true, false, Some(true), Here, false);
        assert_eq!(both, [Here, Docker]);
        assert_eq!(offers(true, false, None, Here, false), [Here]);
        // the chosen one is missing, the other is there
        assert_eq!(offers(false, false, Some(true), Here, false), [Docker]);
        assert_eq!(offers(true, false, Some(false), Docker, false), [Here]);
        // Docker isn't running: keep the choice
        assert!(offers(true, false, None, Docker, true).is_empty());
        assert!(offers(false, false, Some(false), Here, true).is_empty());
    }

    #[test]
    fn answers() {
        use Place::{Docker, Here};
        let t = tool(true, false, Some(true), Here);
        let answer = |offers: &[Place], lines: &[&str]| {
            let mut lines = lines.iter().map(|l| l.to_string());
            t.ask(offers, "eda:1", &mut |_| lines.next())
        };
        let both = [Here, Docker];
        assert_eq!(answer(&both, &[""]), Some(Here));
        assert_eq!(answer(&both, &["7", "2"]), Some(Docker));
        assert_eq!(answer(&both, &["s"]), None);
        assert_eq!(answer(&both, &[]), None); // end of input
        assert_eq!(answer(&[Docker], &["y"]), Some(Docker));
        assert_eq!(answer(&[Docker], &[""]), None);
    }

    #[test]
    fn only_new_values_are_saved() {
        let config = Config::default();
        let path = || vec![("tools.ngspice", Value::Str("/n".into()))];
        let u = updates(&config, Place::Docker, "spice.backend", path());
        assert_eq!(u, [("spice.backend", Value::Str("docker".into()))]);
        // native is the default
        let u = updates(&config, Place::Here, "spice.backend", path());
        assert_eq!(u, path());
    }

    #[test]
    fn versions_in_the_image() {
        let text = "Verilator 5.054 2026-11-01 rev v5.054\n******\n** ngspice-47 : Circuit\n";
        assert_eq!(verilator_line(text).as_deref(), Some("Verilator 5.054"));
        assert_eq!(spice::version_line(text).as_deref(), Some("ngspice-47"));
        assert_eq!(verilator_line("sh: verilator: not found"), None);
    }
}
