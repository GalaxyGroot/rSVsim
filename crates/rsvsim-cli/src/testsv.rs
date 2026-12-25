//! `rsvsim test-sv` (F4, plan P5a): build each testbench once, run every
//! test (and seed) in parallel with a timeout, decide pass or fail, print a
//! summary, and optionally write JUnit XML.
//!
//! Tests come from `[[tests.case]]` in rsvsim.toml; without any, every module
//! in `sources` named like a testbench (`tb_*`, `*_tb`, `test_*`, `*_test`)
//! is one test, else the project's `top`.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

use rsvsim_project::{Project, TestCase, declared_modules, is_testbench_name};
use serde::Serialize;
use serde_json::json;

use crate::{
    cli::{BuildArgs, Purpose},
    output::{CmdResult, print_json},
    sim::{self, DockerCtx, Global},
};

/// `rsvsim test-sv` options besides the build ones.
#[derive(Clone, Debug, Default)]
pub struct Opts {
    pub seeds: Option<u32>,
    pub junit: Option<PathBuf>,
    pub rerun_failed: bool,
    pub filter: Option<String>,
    pub timeout: Option<f64>,
    pub parallel: Option<usize>,
}

/// One run: a test, maybe with a seed.
#[derive(Clone, Debug)]
struct Run {
    id: String,
    case: TestCase,
    seed: Option<u32>,
    timeout: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pass,
    Fail,
    Timeout,
    /// The testbench didn't build (or couldn't start).
    Error,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Fail => "FAIL",
            Status::Timeout => "TIME",
            Status::Error => "ERR ",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RunResult {
    pub id: String,
    pub name: String,
    pub top: String,
    pub seed: Option<u32>,
    pub status: Status,
    pub seconds: f64,
    /// Why it failed (empty when it passed).
    pub reason: String,
    pub log: Option<PathBuf>,
    #[serde(skip)]
    pub output: String,
}

/// Pass or fail from the exit status and the output: a non-zero exit, a
/// Verilator `%Error`/`%Fatal` line (`$error` with a raised error limit
/// exits 0), or a line containing one of `fail_patterns`.
pub fn verdict(
    exit: Option<i32>,
    output: &str,
    fail_patterns: &[String],
) -> (Status, String) {
    let first_error = output
        .lines()
        .map(str::trim)
        .find(|l| l.contains("%Error") || l.contains("%Fatal"));
    if exit != Some(0) {
        let how = match exit {
            Some(c) => format!("exit {c}"),
            None => "stopped by a signal".into(),
        };
        return (
            Status::Fail,
            match first_error {
                Some(l) => format!("{how}: {l}"),
                None => how,
            },
        );
    }
    if let Some(l) = first_error {
        return (Status::Fail, l.to_string());
    }
    for line in output.lines() {
        if let Some(p) = fail_patterns
            .iter()
            .find(|p| !p.is_empty() && line.contains(p.as_str()))
        {
            return (
                Status::Fail,
                format!("matched fail pattern `{p}`: {}", line.trim()),
            );
        }
    }
    (Status::Pass, String::new())
}

/// The tests to run: `[[tests.case]]`, else testbench-named modules, else
/// the project's top.
fn cases(project: &Project) -> Result<Vec<TestCase>, String> {
    if !project.tests.cases.is_empty() {
        return Ok(project.tests.cases.clone());
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for src in &project.sources {
        let text = fs::read_to_string(src).unwrap_or_default();
        for m in declared_modules(&text) {
            if is_testbench_name(&m) && seen.insert(m.clone()) {
                out.push(TestCase {
                    name: m.clone(),
                    top: m,
                    args: Vec::new(),
                    timeout: None,
                });
            }
        }
    }
    if out.is_empty()
        && let Some(top) = &project.top
    {
        out.push(TestCase {
            name: top.clone(),
            top: top.clone(),
            args: Vec::new(),
            timeout: None,
        });
    }
    if out.is_empty() {
        return Err(
            "no tests: add [[tests.case]] entries to rsvsim.toml, or name testbench modules \
             tb_* / *_tb / test_* / *_test"
                .into(),
        );
    }
    Ok(out)
}

fn file_name_for(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_.-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn results_dir(project: &Project) -> PathBuf {
    project.build_dir.join("test-sv")
}

/// Failed test ids from the last run (`build/test-sv/last.json`).
fn last_failed(project: &Project) -> Vec<String> {
    let path = results_dir(project).join("last.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v.get("failed")?.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// How a test's program is started.
#[derive(Clone)]
struct Program {
    exe: PathBuf,
    docker: Option<DockerCtx>,
}

fn run_one(
    project: &Project,
    program: &Program,
    run: &Run,
    index: usize,
    log_dir: &Path,
    fail_patterns: &[String],
) -> RunResult {
    let mut args: Vec<String> = vec!["+verilator+quiet".into()];
    args.extend(project.run_args.iter().cloned());
    args.extend(run.case.args.iter().cloned());
    if let Some(s) = run.seed {
        args.push(format!("+verilator+seed+{s}"));
    }
    let log = log_dir.join(format!("{}.log", file_name_for(&run.id)));
    let mut result = RunResult {
        id: run.id.clone(),
        name: run.case.name.clone(),
        top: run.case.top.clone(),
        seed: run.seed,
        status: Status::Error,
        seconds: 0.0,
        reason: String::new(),
        log: Some(log.clone()),
        output: String::new(),
    };
    let container = format!("rsvsim-{}-{index}", std::process::id());
    let mut cmd = match &program.docker {
        None => {
            let mut c = Command::new(&program.exe);
            c.args(&args);
            c
        }
        Some(ctx) => {
            let mut r = ctx.run.clone();
            r.name = Some(container.clone());
            match r.program(&program.exe, &args) {
                Ok(a) => {
                    let mut c = Command::new(&ctx.docker);
                    c.args(a);
                    c
                }
                Err(m) => {
                    result.reason = m;
                    return result;
                }
            }
        }
    };
    let file = match fs::File::create(&log) {
        Ok(f) => f,
        Err(e) => {
            result.reason = format!("can't write {}: {e}", log.display());
            return result;
        }
    };
    let (out, err) = match (file.try_clone(), file.try_clone()) {
        (Ok(a), Ok(b)) => (a, b),
        _ => {
            result.reason = format!("can't write {}", log.display());
            return result;
        }
    };
    cmd.current_dir(&project.root)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    let start = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            result.reason = format!("can't run {}: {e}", program.exe.display());
            return result;
        }
    };
    let limit = Duration::from_secs_f64(run.timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= limit => {
                if let Some(ctx) = &program.docker {
                    let _ = Command::new(&ctx.docker)
                        .args(["kill", &container])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                result.reason = format!("lost the simulation: {e}");
                return result;
            }
        }
    };
    result.seconds = start.elapsed().as_secs_f64();
    result.output = fs::read_to_string(&log).unwrap_or_default();
    match status {
        None => {
            result.status = Status::Timeout;
            result.reason = format!("timed out after {} s", run.timeout);
        }
        Some(s) => {
            let (st, reason) = verdict(s.code(), &result.output, fail_patterns);
            result.status = st;
            result.reason = reason;
        }
    }
    result
}

/// The last `n` lines of `text`.
fn tail(text: &str, n: usize) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => o.push(c),
        }
    }
    o
}

fn cdata(s: &str) -> String {
    let clean: String = s
        .chars()
        .filter(|&c| (c as u32) >= 0x20 || matches!(c, '\t' | '\n' | '\r'))
        .collect();
    format!("<![CDATA[{}]]>", clean.replace("]]>", "]]]]><![CDATA[>"))
}

/// JUnit XML (the dialect GitHub Actions test reporters read).
pub fn junit_xml(suite: &str, results: &[RunResult]) -> String {
    let count = |s: Status| results.iter().filter(|r| r.status == s).count();
    let failures = count(Status::Fail) + count(Status::Timeout);
    let errors = count(Status::Error);
    let time: f64 = results.iter().map(|r| r.seconds).sum();
    let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    x.push_str(&format!(
        "<testsuites name=\"rsvsim\" tests=\"{}\" failures=\"{failures}\" errors=\"{errors}\" time=\"{time:.3}\">\n",
        results.len()
    ));
    x.push_str(&format!(
        "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{failures}\" errors=\"{errors}\" skipped=\"0\" time=\"{time:.3}\">\n",
        xml_escape(suite),
        results.len()
    ));
    for r in results {
        x.push_str(&format!(
            "    <testcase name=\"{}\" classname=\"{}.{}\" time=\"{:.3}\"",
            xml_escape(&r.id),
            xml_escape(suite),
            xml_escape(&r.top),
            r.seconds
        ));
        let body = tail(&r.output, 50).join("\n");
        match r.status {
            Status::Pass => x.push_str("/>\n"),
            Status::Fail | Status::Timeout | Status::Error => {
                let (tag, kind) = match r.status {
                    Status::Error => ("error", "error"),
                    Status::Timeout => ("failure", "timeout"),
                    _ => ("failure", "fail"),
                };
                x.push_str(">\n");
                x.push_str(&format!(
                    "      <{tag} message=\"{}\" type=\"{kind}\">{}</{tag}>\n",
                    xml_escape(&r.reason),
                    cdata(&body)
                ));
                x.push_str("    </testcase>\n");
            }
        }
    }
    x.push_str("  </testsuite>\n</testsuites>\n");
    x
}

/// One `rsvsim test-sv`; returns the exit code and the files to watch.
pub fn once(
    g: Global,
    args: &BuildArgs,
    opts: &Opts,
) -> (ExitCode, Vec<PathBuf>) {
    let mut watch = Vec::new();
    let result = (|| -> CmdResult {
        let config = sim::load_config()?;
        let project = sim::load_project(&args.design, g.json)?;
        watch = sim::watch_list(Some(&project), None);
        let all = cases(&project)?;

        let mut runs: Vec<Run> = Vec::new();
        for case in all {
            if let Some(f) = &opts.filter
                && !case.name.contains(f.as_str())
            {
                continue;
            }
            let timeout = opts
                .timeout
                .or(case.timeout)
                .unwrap_or(project.tests.timeout);
            let seeds: Vec<Option<u32>> = match opts.seeds {
                Some(n) if n > 0 => (1..=n).map(Some).collect(),
                _ => vec![None],
            };
            for seed in seeds {
                let id = match seed {
                    Some(s) => format!("{}@{s}", case.name),
                    None => case.name.clone(),
                };
                runs.push(Run {
                    id,
                    case: case.clone(),
                    seed,
                    timeout,
                });
            }
        }
        if opts.rerun_failed {
            let failed = last_failed(&project);
            if failed.is_empty() {
                if !g.json {
                    eprintln!("no failed tests in the last run");
                }
                if g.json {
                    print_json(&json!({ "ok": true, "tests": [] }));
                }
                return Ok(ExitCode::SUCCESS);
            }
            runs.retain(|r| failed.contains(&r.id));
        }
        if runs.is_empty() {
            return Err("no test matches".into());
        }

        // build each testbench once
        let mut tops: Vec<String> = Vec::new();
        for r in &runs {
            if !tops.contains(&r.case.top) {
                tops.push(r.case.top.clone());
            }
        }
        let mut build_args = args.clone();
        build_args.purpose = Purpose::Test;
        let mut programs: Vec<(String, Result<Program, String>)> = Vec::new();
        for top in &tops {
            if !g.json {
                eprintln!("building {top}");
            }
            let mut p = project.clone();
            p.top = Some(top.clone());
            let built =
                sim::build_loaded(g, &config, p, &build_args, "test-sv").map(
                    |(_, report, _, docker)| Program {
                        exe: report.output,
                        docker,
                    },
                );
            if let Err(m) = &built
                && !g.json
                && !m.is_empty()
            {
                eprintln!("error: {m}");
            }
            programs.push((top.clone(), built));
        }

        let log_dir = results_dir(&project).join("logs");
        fs::create_dir_all(&log_dir)
            .map_err(|e| format!("can't create {}: {e}", log_dir.display()))?;
        let parallel = opts
            .parallel
            .filter(|n| *n > 0)
            .unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(4, |n| n.get())
            })
            .min(runs.len());
        if !g.json {
            eprintln!(
                "running {} test{} ({parallel} at a time)",
                runs.len(),
                if runs.len() == 1 { "" } else { "s" }
            );
        }
        let width = runs.iter().map(|r| r.id.len()).max().unwrap_or(4);
        let next = Mutex::new(0usize);
        let results: Mutex<Vec<(usize, RunResult)>> = Mutex::new(Vec::new());
        let started = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..parallel {
                scope.spawn(|| {
                    loop {
                        let i = {
                            let Ok(mut n) = next.lock() else { return };
                            let i = *n;
                            *n += 1;
                            i
                        };
                        let Some(run) = runs.get(i) else { return };
                        let program = programs
                            .iter()
                            .find(|(t, _)| *t == run.case.top)
                            .map(|(_, p)| p);
                        let r = match program {
                            Some(Ok(prog)) => run_one(
                                &project,
                                prog,
                                run,
                                i,
                                &log_dir,
                                &project.tests.fail_patterns,
                            ),
                            _ => RunResult {
                                id: run.id.clone(),
                                name: run.case.name.clone(),
                                top: run.case.top.clone(),
                                seed: run.seed,
                                status: Status::Error,
                                seconds: 0.0,
                                reason: format!(
                                    "{} didn't build",
                                    run.case.top
                                ),
                                log: None,
                                output: String::new(),
                            },
                        };
                        if !g.json {
                            let reason = if r.reason.is_empty() {
                                String::new()
                            } else {
                                format!("  {}", r.reason)
                            };
                            eprintln!(
                                "  {}  {:width$}  {:6.2} s{reason}",
                                r.status.label(),
                                r.id,
                                r.seconds
                            );
                        }
                        if let Ok(mut v) = results.lock() {
                            v.push((i, r));
                        }
                    }
                });
            }
        });
        let mut results: Vec<(usize, RunResult)> =
            results.into_inner().unwrap_or_default();
        results.sort_by_key(|(i, _)| *i);
        let results: Vec<RunResult> =
            results.into_iter().map(|(_, r)| r).collect();
        let elapsed = started.elapsed().as_secs_f64();

        let count =
            |s: Status| results.iter().filter(|r| r.status == s).count();
        let (passed, failed, timed_out, errors) = (
            count(Status::Pass),
            count(Status::Fail),
            count(Status::Timeout),
            count(Status::Error),
        );
        let failed_ids: Vec<&str> = results
            .iter()
            .filter(|r| r.status != Status::Pass)
            .map(|r| r.id.as_str())
            .collect();
        // keep failures of tests this run didn't include (--filter)
        let mut remembered: Vec<String> = last_failed(&project)
            .into_iter()
            .filter(|id| !results.iter().any(|r| &r.id == id))
            .collect();
        remembered.extend(failed_ids.iter().map(|s| s.to_string()));
        let _ = fs::write(
            results_dir(&project).join("last.json"),
            serde_json::to_string_pretty(&json!({ "failed": remembered }))
                .unwrap_or_default(),
        );
        if let Some(path) = &opts.junit {
            let xml = junit_xml(&project.name(), &results);
            if let Some(dir) =
                path.parent().filter(|d| !d.as_os_str().is_empty())
            {
                let _ = fs::create_dir_all(dir);
            }
            fs::write(path, xml)
                .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        }
        let ok = failed_ids.is_empty();
        if g.json {
            print_json(&json!({
                "ok": ok,
                "passed": passed,
                "failed": failed,
                "timed_out": timed_out,
                "errors": errors,
                "seconds": elapsed,
                "tests": results,
                "junit": opts.junit,
            }));
        } else {
            let base = std::env::current_dir().unwrap_or_default();
            for r in results
                .iter()
                .filter(|r| r.status != Status::Pass && !r.output.is_empty())
            {
                eprintln!("\n--- {} ({}) ---", r.id, r.reason);
                for l in tail(&r.output, 15) {
                    eprintln!("  {l}");
                }
                if let Some(log) = &r.log {
                    eprintln!(
                        "  (full log: {})",
                        crate::render::display_path(log, &base)
                    );
                }
            }
            let mut parts = vec![format!("{passed} passed")];
            if failed > 0 {
                parts.push(format!("{failed} failed"));
            }
            if timed_out > 0 {
                parts.push(format!("{timed_out} timed out"));
            }
            if errors > 0 {
                parts.push(format!("{errors} didn't build"));
            }
            eprintln!(
                "\n{} test{}: {} ({elapsed:.1} s)",
                results.len(),
                if results.len() == 1 { "" } else { "s" },
                parts.join(", ")
            );
            if let Some(p) = &opts.junit {
                eprintln!(
                    "JUnit report: {}",
                    crate::render::display_path(p, &base)
                );
            }
            if !ok {
                eprintln!(
                    "rerun the failures with: rsvsim test-sv --rerun-failed"
                );
            }
        }
        Ok(if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    })();
    let code = match result {
        Ok(c) => c,
        Err(m) => crate::output::report_error(g.json, &m),
    };
    (code, watch)
}

pub fn run(g: Global, args: &BuildArgs, opts: &Opts, watch: bool) -> CmdResult {
    if watch {
        return sim::watch_loop(g, || once(g, args, opts));
    }
    Ok(once(g, args, opts).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts() {
        let pats = vec!["UVM_ERROR".to_string()];
        assert_eq!(verdict(Some(0), "PASS\n", &pats).0, Status::Pass);
        let (s, r) =
            verdict(Some(1), "[0] %Error: t.sv:3: Assertion failed\n", &pats);
        assert_eq!(s, Status::Fail);
        assert!(r.starts_with("exit 1: [0] %Error: t.sv:3"), "{r}");
        assert_eq!(verdict(None, "", &pats).1, "stopped by a signal");
        // $error with a raised limit exits 0
        assert_eq!(verdict(Some(0), "%Error: x\n", &pats).0, Status::Fail);
        let (s, r) = verdict(Some(0), "ok\nUVM_ERROR @ 10: bad\n", &pats);
        assert_eq!(s, Status::Fail);
        assert!(r.contains("`UVM_ERROR`"), "{r}");
        assert_eq!(verdict(Some(0), "UVM_ERROR\n", &[]).0, Status::Pass);
    }

    fn result(id: &str, status: Status, output: &str) -> RunResult {
        RunResult {
            id: id.into(),
            name: id.into(),
            top: "tb".into(),
            seed: None,
            status,
            seconds: 0.25,
            reason: if status == Status::Pass {
                String::new()
            } else {
                "exit 1 <&>".into()
            },
            log: None,
            output: output.into(),
        }
    }

    #[test]
    fn junit_report() {
        let x = junit_xml(
            "proj",
            &[
                result("a", Status::Pass, ""),
                result("b", Status::Fail, "bad ]]> end\x07"),
                result("c", Status::Timeout, ""),
                result("d", Status::Error, ""),
            ],
        );
        assert!(x.contains("tests=\"4\" failures=\"2\" errors=\"1\""), "{x}");
        assert!(
            x.contains(
                "<testcase name=\"a\" classname=\"proj.tb\" time=\"0.250\"/>"
            ),
            "{x}"
        );
        assert!(
            x.contains("message=\"exit 1 &lt;&amp;&gt;\" type=\"fail\""),
            "{x}"
        );
        assert!(x.contains("<![CDATA[bad ]]]]><![CDATA[> end]]>"), "{x}");
        assert!(x.contains("type=\"timeout\""), "{x}");
        assert!(x.contains("<error message="), "{x}");
    }

    #[test]
    fn log_names_are_safe() {
        assert_eq!(file_name_for("reset@3"), "reset_3");
        assert_eq!(file_name_for("a/b c"), "a_b_c");
    }
}
