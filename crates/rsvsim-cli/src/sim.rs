//! `rsvsim build`, `run`, `lint`, `clean`, and `--watch` (F2).

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{Duration, SystemTime},
};

use rsvsim_project::{BUILD_MARKER, Project, Trace as ProjectTrace};
use rsvsim_toolchain::{
    coverage,
    diag::{self, Diagnostic},
    docker::{self, DockerBuild, DockerRun},
    driver::{self, BuildError, BuildReport, BuildRequest, Event, Output},
    os,
    rc::{Config, LoadContext, Value, process_env},
};
use serde::Serialize;
use serde_json::json;

use crate::{
    cli::{Backend, BuildArgs, DesignArgs, Purpose, Trace},
    output::{CmdResult, print_json, warn_all},
    render::{Style, render_all},
    toolchain,
};

/// `--json` and `--verbose`.
#[derive(Clone, Copy)]
pub struct Global {
    pub json: bool,
    pub verbose: bool,
}

fn cwd() -> Result<PathBuf, String> {
    std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))
}

pub(crate) fn load_config() -> Result<Config, String> {
    let env = process_env;
    let ctx = LoadContext::from_process(&env);
    let config = Config::load(&ctx).map_err(|e| e.to_string())?;
    warn_all(&config.warnings);
    Ok(config)
}

/// Files on the command line, else `rsvsim.toml` found from here upwards.
/// With files and an `rsvsim.toml` nearby, prints a note (unless `quiet`)
/// that the project file is not used.
pub fn load_project(
    design: &DesignArgs,
    quiet: bool,
) -> Result<Project, String> {
    let cwd = cwd()?;
    if !design.files.is_empty() {
        if !quiet && let Some(file) = rsvsim_project::find(&cwd) {
            eprintln!(
                "note: using only the files named on the command line; {} is \
                 not used (run without files to use it)",
                show(&file, &cwd)
            );
        }
        return Project::from_files(&cwd, &design.files, design.top.clone());
    }
    let Some(file) = rsvsim_project::find(&cwd) else {
        return Err(
            "no rsvsim.toml here or in a parent folder; run `rsvsim init`, or name the files \
             (`rsvsim run tb.sv`)"
                .into(),
        );
    };
    let mut p = Project::load(&file).map_err(|e| e.to_string())?;
    if design.top.is_some() {
        p.top = design.top.clone();
    }
    Ok(p)
}

/// `--backend`, else `build.backend` in `.rsvsimrc` (default native).
pub(crate) fn use_docker(config: &Config, flag: Option<Backend>) -> bool {
    match flag {
        Some(b) => b == Backend::Docker,
        None => config.get_str("build.backend") == Some("docker"),
    }
}

/// The `docker` program: `tools.docker`, else on PATH.
pub fn docker_program(config: &Config) -> PathBuf {
    config
        .get_str("tools.docker")
        .map(|p| crate::setup::resolve(p, &toolchain::extra_dirs(config)))
        .or_else(|| os::find_in("docker", &os::search_dirs(&[])))
        .unwrap_or_else(|| "docker".into())
}

/// The image: `docker.image`, else the pinned default.
pub fn docker_image(config: &Config) -> String {
    config
        .get_str("docker.image")
        .unwrap_or(docker::DEFAULT_IMAGE)
        .to_string()
}

/// How to run the Docker backend for a project.
#[derive(Clone)]
pub struct DockerCtx {
    pub(crate) docker: PathBuf,
    pub(crate) run: DockerRun,
}

/// Docker and the image to use; pulls the image on first use.
pub(crate) fn docker_ready(
    config: &Config,
    json: bool,
) -> Result<(PathBuf, String), String> {
    let docker = docker_program(config);
    let image = docker_image(config);
    if !docker::image_present(&docker, &image)? {
        if !json {
            eprintln!("pulling {image} (first use of the docker backend)");
        }
        let mut pull = Command::new(&docker);
        pull.args(["pull", &image]);
        if json {
            pull.stdout(Stdio::null()).stderr(Stdio::null());
        } else {
            pull.stdout(Stdio::from(std::io::stderr()));
        }
        let ok = pull
            .status()
            .map_err(|e| format!("can't run {}: {e}", docker.display()))?
            .success();
        if !ok {
            return Err(format!("`docker pull {image}` failed"));
        }
    }
    Ok((docker, image))
}

/// Find Docker and the image for `project`; pull the image on first use.
fn docker_ctx(
    config: &Config,
    project: &Project,
    json: bool,
) -> Result<DockerCtx, String> {
    let (docker, image) = docker_ready(config, json)?;
    Ok(DockerCtx {
        docker,
        run: DockerRun {
            image,
            host_root: project.root.to_string_lossy().into_owned(),
            workdir: String::new(),
            user: docker::host_user(),
            network: false,
            entrypoint: None,
            name: None,
        },
    })
}

/// Verilator's extra options from `.rsvsimrc` and the project, in that order.
fn user_verilator_flags(config: &Config, project: &Project) -> Vec<String> {
    let mut a = config.get_list("build.verilator_flags");
    a.extend(project.verilator_flags.iter().cloned());
    a
}

/// `build/<name>/V<name>`, or in the purpose's folder (`cov/`, `test/`).
fn exe_path(project: &Project, purpose: Purpose) -> PathBuf {
    let name = project.name();
    let dir = project.build_dir.join(&name);
    let dir = match purpose.exe_dir() {
        Some(d) => dir.join(d),
        None => dir,
    };
    dir.join(os::exe_name(&format!("V{name}")))
}

fn build_request(
    config: &Config,
    project: &Project,
    tools: &toolchain::Tools,
    args: &BuildArgs,
) -> BuildRequest {
    let (vargs, jobs) = build_flags(config, project, args);
    BuildRequest {
        verilator: tools.verilator.clone(),
        compiler: tools.compiler.clone(),
        sources: project.sources.clone(),
        top: project.top.clone(),
        verilator_args: vargs,
        mdir: project
            .build_dir
            .join(project.name())
            .join(args.purpose.obj_dir()),
        output: Output::Exe(exe_path(project, args.purpose)),
        main: args.purpose != Purpose::Debug,
        timing: project.timing,
        extra_cxx: if args.purpose == Purpose::Debug {
            vec![crate::debug::main_cpp_path(project)]
        } else {
            Vec::new()
        },
        jobs,
        cache: rsvsim_toolchain::os::cache_dir(),
    }
}

/// The same build in the container: its own folder (Linux objects and
/// program), `build/<name>/docker/V<name>`.
fn docker_build(
    config: &Config,
    project: &Project,
    ctx: &DockerCtx,
    args: &BuildArgs,
) -> DockerBuild {
    let (vargs, jobs) = build_flags(config, project, args);
    let name = project.name();
    DockerBuild {
        docker: ctx.docker.clone(),
        run: ctx.run.clone(),
        sources: project.sources.clone(),
        top: project.top.clone(),
        verilator_args: vargs,
        mdir: project
            .build_dir
            .join(&name)
            .join(args.purpose.docker_dir()),
        prefix: format!("V{name}"),
        main: (args.purpose == Purpose::Debug)
            .then(|| crate::debug::main_cpp_path(project)),
        timing: project.timing,
        jobs,
    }
}

/// Verilator options and the job count, shared by both backends.
fn build_flags(
    config: &Config,
    project: &Project,
    args: &BuildArgs,
) -> (Vec<String>, usize) {
    let mut vargs = project.verilator_design_args();
    // Show warnings but keep building (Verilator stops on them by default);
    // `rsvsim lint` stays strict. User flags come after, so -Werror-X works.
    vargs.push("-Wno-fatal".into());
    if args.purpose == Purpose::Coverage {
        vargs.push("--coverage".into());
    }
    if args.purpose == Purpose::Debug {
        // rsvsim's main loop (debug.rs) instead of Verilator's --main; VPI
        // reaches every signal; $stop pauses instead of ending the run.
        vargs.extend(
            [
                "--exe",
                "--vpi",
                "--public-flat-rw",
                "-CFLAGS",
                "-DVL_USER_STOP",
            ]
            .map(String::from),
        );
    }
    vargs.extend(user_verilator_flags(config, project));
    let trace = match args.trace {
        Some(Trace::Vcd) => Some(ProjectTrace::Vcd),
        Some(Trace::Fst) => Some(ProjectTrace::Fst),
        // tests run in parallel in one folder: their traces would collide
        None if args.purpose == Purpose::Test => None,
        None => project.trace,
    };
    match trace {
        Some(ProjectTrace::Vcd) => vargs.push("--trace".into()),
        Some(ProjectTrace::Fst) => vargs.push("--trace-fst".into()),
        None => {}
    }
    let mut cflags = config.get_list("build.cxx_flags");
    cflags.extend(project.cxx_flags.iter().cloned());
    for f in cflags {
        vargs.extend(["-CFLAGS".into(), f]);
    }
    let jobs = args.jobs.unwrap_or(match config.get("build.jobs") {
        Some(Value::Int(n)) if *n > 0 => *n as usize,
        _ => 0,
    });
    (vargs, jobs)
}

fn mark_build_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir)
        .map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let marker = dir.join(BUILD_MARKER);
    if !marker.exists() {
        fs::write(
            &marker,
            "Created by rSVsim; `rsvsim clean` removes this folder.\n",
        )
        .map_err(|e| format!("can't write {}: {e}", marker.display()))?;
    }
    Ok(())
}

/// Files to watch: the project file, the sources, every file Verilator read
/// (includes), and the files in the include folders.
pub(crate) fn watch_list(
    project: Option<&Project>,
    report: Option<&BuildReport>,
) -> Vec<PathBuf> {
    let mut set = BTreeSet::new();
    if let Ok(cwd) = cwd()
        && let Some(f) = rsvsim_project::find(&cwd)
    {
        set.insert(f);
    }
    if let Some(p) = project {
        set.extend(p.sources.iter().cloned());
        for d in &p.include_dirs {
            for e in fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_file() {
                    set.insert(e.path());
                }
            }
        }
    }
    if let Some(r) = report {
        let root = PathBuf::from(&r.json.system.verilator_root);
        for d in &r.json.sources.deps {
            let in_verilator = d.starts_with(&root)
                || d.file_name().is_some_and(|n| {
                    n.to_string_lossy().starts_with("verilator")
                });
            if !in_verilator {
                set.insert(d.clone());
            }
        }
    }
    set.into_iter().collect()
}

#[derive(Serialize)]
struct BuildJson<'a> {
    output: &'a Path,
    compiled: usize,
    up_to_date: usize,
    linked: bool,
    seconds: driver::Seconds,
    warnings: &'a [Diagnostic],
}

/// What `build_once` runs.
enum Job {
    Native(BuildRequest),
    Docker(DockerBuild),
}

/// A finished build: the project, the report, Verilator's warnings, and the
/// Docker setup when the docker backend built it.
pub(crate) type Built =
    (Project, BuildReport, Vec<Diagnostic>, Option<DockerCtx>);

/// Build; on failure, print the diagnostics and return the error text. Also
/// returns the files `--watch` should watch.
/// Build an already-loaded project (`test-sv` builds one top at a time).
pub(crate) fn build_loaded(
    g: Global,
    config: &Config,
    p: Project,
    args: &BuildArgs,
    verb: &str,
) -> Result<Built, String> {
    let docker = if use_docker(config, args.backend) {
        Some(docker_ctx(config, &p, g.json)?)
    } else {
        None
    };
    let job = match &docker {
        Some(ctx) => Job::Docker(docker_build(config, &p, ctx, args)),
        None => {
            let tools = toolchain::find(config, args.cxx.as_deref())?;
            if !g.json {
                warn_all(&tools.notes);
            }
            Job::Native(build_request(config, &p, &tools, args))
        }
    };
    mark_build_dir(&p.build_dir)?;
    if args.purpose == Purpose::Debug {
        crate::debug::write_main_cpp(&p)?;
    }
    let n = p.sources.len();
    let (json, verbose) = (g.json, g.verbose);
    let here = cwd()?;
    let on_event = move |e: &Event| {
        if json {
            return;
        }
        match e {
            Event::Verilating { command } => {
                if verbose {
                    eprintln!("$ {command}");
                } else {
                    eprintln!(
                        "verilating {n} file{}",
                        if n == 1 { "" } else { "s" }
                    );
                }
            }
            Event::UpToDate { count } if verbose => {
                eprintln!("{count} C++ files up to date");
            }
            Event::Compiling {
                source,
                index,
                total,
            } => {
                if *index == 1 {
                    eprintln!(
                        "compiling {total} C++ file{}",
                        if *total == 1 { "" } else { "s" }
                    );
                }
                if verbose {
                    eprintln!("  [{index}/{total}] {}", source.display());
                }
            }
            Event::Linking { output } => {
                eprintln!("linking {}", show(output, &here))
            }
            _ => {}
        }
    };
    let base = cwd()?;
    let built = match &job {
        Job::Native(req) => driver::build(req, &on_event),
        Job::Docker(b) => docker::build(b, &on_event),
    };
    match built {
        Ok(report) => {
            let warnings = diag::parse_verilator(&report.verilator_output);
            if !g.json && !warnings.is_empty() {
                eprintln!("{}", render_all(&warnings, &base, &Style::stderr()));
            }
            Ok((p, report, warnings, docker))
        }
        Err(BuildError::Verilator {
            output, command, ..
        }) => {
            let mut diags = diag::parse_verilator(&output);
            module_hints(&mut diags, &p, verb, &base);
            let (e, w) = diag::counts(&diags);
            if g.json {
                print_json(&json!({
                    "ok": false, "error": "verilator", "diagnostics": diags,
                }));
                return Err(String::new());
            }
            if diags.is_empty() {
                return Err(format!(
                    "Verilator failed:\n{}",
                    output.trim_end()
                ));
            }
            eprintln!("{}", render_all(&diags, &base, &Style::stderr()));
            if verbose {
                eprintln!("command: {command}");
            }
            Err(format!(
                "Verilator found {e} error{} and {w} warning{}",
                if e == 1 { "" } else { "s" },
                if w == 1 { "" } else { "s" }
            ))
        }
        Err(other @ (BuildError::Compile { .. } | BuildError::Link { .. })) => {
            let cmd = match &other {
                BuildError::Compile { command, .. }
                | BuildError::Link { command, .. } => command.clone(),
                _ => String::new(),
            };
            if verbose {
                Err(format!("{other}\ncommand: {cmd}"))
            } else {
                Err(other.to_string())
            }
        }
        Err(other) => Err(other.to_string()),
    }
}

fn build_once(
    g: Global,
    args: &BuildArgs,
    verb: &str,
) -> (Result<Built, String>, Vec<PathBuf>) {
    let mut project = None;
    let result = (|| {
        let config = load_config()?;
        let p = load_project(&args.design, g.json)?;
        project = Some(p.clone());
        build_loaded(g, &config, p, args, verb)
    })();
    let report = result.as_ref().ok().map(|(_, r, _, _)| r);
    let files = watch_list(project.as_ref(), report);
    (result, files)
}

/// At most this many `.sv`/`.v` files are read when looking for a module.
const MODULE_SEARCH_LIMIT: usize = 2000;

/// For "Cannot find file containing module: 'X'", look for a file under the
/// project folder that declares `X` and name it in the hint.
fn module_hints(
    diags: &mut [Diagnostic],
    project: &Project,
    verb: &str,
    base: &Path,
) {
    let mut files: Option<Vec<PathBuf>> = None;
    for d in diags.iter_mut() {
        let Some(name) = d
            .message
            .strip_prefix("Cannot find file containing module: '")
            .and_then(|r| r.strip_suffix('\''))
        else {
            continue;
        };
        let files = files.get_or_insert_with(|| {
            let mut v = Vec::new();
            for pat in ["**/*.sv", "**/*.v"] {
                v.extend(
                    rsvsim_project::expand(&project.root, pat)
                        .unwrap_or_default(),
                );
            }
            v.truncate(MODULE_SEARCH_LIMIT);
            v
        });
        let Some(found) = files
            .iter()
            .find(|f| !project.sources.contains(f) && declares_module(f, name))
        else {
            continue;
        };
        let rel = show(found, base);
        d.hint = Some(match &project.file {
            Some(toml) => format!(
                "`{name}` is declared in {rel}: add it to `sources` in {}",
                show(toml, base)
            ),
            None => {
                let mut names = vec![rel.clone()];
                names.extend(project.sources.iter().map(|s| show(s, base)));
                format!(
                    "`{name}` is declared in {rel}: name it too: `rsvsim {verb} {}`",
                    names.join(" ")
                )
            }
        });
    }
}

/// Does `file` declare `module name` (or `macromodule`/`interface`/`program`)?
fn declares_module(file: &Path, name: &str) -> bool {
    let Ok(text) = fs::read_to_string(file) else {
        return false;
    };
    text.lines().any(|line| {
        let mut words = line
            .split(|c: char| c.is_whitespace() || "#(;".contains(c))
            .filter(|w| !w.is_empty());
        if !matches!(
            words.next(),
            Some("module" | "macromodule" | "interface" | "program")
        ) {
            return false;
        }
        let mut w = words.next();
        if matches!(w, Some("automatic" | "static")) {
            w = words.next();
        }
        w == Some(name)
    })
}

fn show(p: &Path, base: &Path) -> String {
    crate::render::display_path(p, base)
}

/// Build times. A Docker build is one step (Verilator runs make in the
/// container), so it has one time.
fn seconds_text(s: &driver::Seconds, docker: bool) -> String {
    if docker {
        return format!("in Docker, {:.1} s", s.verilate);
    }
    format!(
        "verilate {:.1} s, compile {:.1} s, link {:.1} s",
        s.verilate, s.compile, s.link
    )
}

fn report_failure(g: Global, message: &str) -> ExitCode {
    if !message.is_empty() {
        let _ = crate::output::report_error(g.json, message);
    }
    ExitCode::FAILURE
}

fn build_one(g: Global, args: &BuildArgs) -> (ExitCode, Vec<PathBuf>) {
    let (result, files) = build_once(g, args, "build");
    let code = match result {
        Ok((_, r, warnings, docker)) => {
            if g.json {
                print_json(&json!({
                    "ok": true,
                    "build": BuildJson {
                        output: &r.output, compiled: r.compiled, up_to_date: r.up_to_date,
                        linked: r.linked, seconds: r.seconds, warnings: &warnings,
                    },
                }));
            } else if r.compiled == 0 && !r.linked {
                eprintln!(
                    "up to date: {}",
                    show(&r.output, &cwd().unwrap_or_default())
                );
            } else {
                eprintln!(
                    "built {} ({})",
                    show(&r.output, &cwd().unwrap_or_default()),
                    seconds_text(&r.seconds, docker.is_some())
                );
            }
            ExitCode::SUCCESS
        }
        Err(m) => report_failure(g, &m),
    };
    (code, files)
}

fn exit_code(code: Option<i32>) -> ExitCode {
    match code {
        Some(0) => ExitCode::SUCCESS,
        Some(c) => ExitCode::from(
            u8::try_from(c).ok().filter(|c| *c != 0).unwrap_or(1),
        ),
        None => ExitCode::FAILURE,
    }
}

fn run_one(
    g: Global,
    args: &BuildArgs,
    sim_args: &[String],
) -> (ExitCode, Vec<PathBuf>) {
    let coverage = args.purpose == Purpose::Coverage;
    let verb = if coverage { "cov" } else { "run" };
    let (result, files) = build_once(g, args, verb);
    let (project, report, warnings, docker) = match result {
        Ok(x) => x,
        Err(m) => return (report_failure(g, &m), files),
    };
    // Verilator 5.024+ prints a summary report at exit; `--verbose` keeps it.
    let mut all_args: Vec<String> = if g.verbose {
        Vec::new()
    } else {
        vec!["+verilator+quiet".into()]
    };
    all_args.extend(project.run_args.iter().cloned());
    // coverage data goes to build/<name>/cov/coverage.dat (in the
    // container: the same file through the mount)
    let cov_dat = project
        .build_dir
        .join(project.name())
        .join("cov")
        .join("coverage.dat");
    if coverage {
        if let Some(dir) = cov_dat.parent()
            && let Err(e) = fs::create_dir_all(dir)
        {
            return (
                report_failure(
                    g,
                    &format!("can't create {}: {e}", dir.display()),
                ),
                files,
            );
        }
        let _ = fs::remove_file(&cov_dat);
        let path = match &docker {
            None => Some(cov_dat.to_string_lossy().into_owned()),
            Some(ctx) => docker::to_container(
                &ctx.run.host_root,
                &cov_dat.to_string_lossy(),
            ),
        };
        if let Some(p) = path {
            all_args.push(format!("+verilator+coverage+file+{p}"));
        }
    }
    all_args.extend(sim_args.iter().cloned());
    let mut cmd = match &docker {
        None => {
            let mut c = Command::new(&report.output);
            c.args(&all_args);
            c
        }
        Some(ctx) => match ctx.run.program(&report.output, &all_args) {
            Ok(a) => {
                let mut c = Command::new(&ctx.docker);
                c.args(a);
                c
            }
            Err(m) => return (report_failure(g, &m), files),
        },
    };
    cmd.current_dir(&project.root);
    if g.json {
        let out = match cmd.output() {
            Ok(o) => o,
            Err(e) => {
                return (
                    report_failure(
                        g,
                        &format!("can't run {}: {e}", report.output.display()),
                    ),
                    files,
                );
            }
        };
        let coverage =
            coverage.then(|| match read_coverage(&cov_dat, docker.as_ref()) {
                Ok(s) => json!(s),
                Err(m) => json!({ "error": m }),
            });
        print_json(&json!({
            "ok": out.status.success(),
            "exit_code": out.status.code(),
            "stdout": String::from_utf8_lossy(&out.stdout),
            "stderr": String::from_utf8_lossy(&out.stderr),
            "build": BuildJson {
                output: &report.output, compiled: report.compiled, up_to_date: report.up_to_date,
                linked: report.linked, seconds: report.seconds, warnings: &warnings,
            },
            "coverage": coverage,
        }));
        return (exit_code(out.status.code()), files);
    }
    if report.compiled > 0 || report.linked {
        eprintln!(
            "built ({})",
            seconds_text(&report.seconds, docker.is_some())
        );
    }
    if g.verbose {
        eprintln!("$ {}", driver::show_command(&report.output, &all_args));
    }
    eprintln!(
        "running {}",
        crate::render::display_path(&report.output, &cwd().unwrap_or_default())
    );
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            return (
                report_failure(
                    g,
                    &format!("can't run {}: {e}", report.output.display()),
                ),
                files,
            );
        }
    };
    match status.code() {
        Some(0) => {}
        Some(c) => eprintln!("simulation exited with code {c}"),
        None => eprintln!("simulation was stopped by a signal"),
    }
    if coverage {
        let code =
            coverage_report(&cov_dat, docker.as_ref(), args.show_uncovered);
        if status.success() {
            return (code, files);
        }
    }
    (exit_code(status.code()), files)
}

/// Read `coverage.dat`; Docker runs record `/work/...` paths, mapped back.
fn read_coverage(
    dat: &Path,
    docker: Option<&DockerCtx>,
) -> Result<coverage::Summary, String> {
    let text = fs::read_to_string(dat).map_err(|e| {
        format!(
            "no coverage data ({}: {e}); did the simulation end with $finish?",
            dat.display()
        )
    })?;
    let mut points = coverage::parse(&text)?;
    if let Some(ctx) = docker {
        for p in &mut points {
            p.file = docker::to_host_text(&ctx.run.host_root, &p.file);
        }
    }
    Ok(coverage::summarize(&points))
}

/// Print the coverage summary and write annotated sources next to the data.
fn coverage_report(
    dat: &Path,
    docker: Option<&DockerCtx>,
    show_uncovered: usize,
) -> ExitCode {
    let base = cwd().unwrap_or_default();
    let s = match read_coverage(dat, docker) {
        Ok(s) => s,
        Err(m) => {
            eprintln!("error: {m}");
            return ExitCode::FAILURE;
        }
    };
    let rel = |f: &str| show(Path::new(f), &base);
    let pct = |t: &coverage::Tally| format!("{:5.1}%", t.percent());
    eprintln!(
        "\ncoverage: {}/{} points ({})",
        s.total.covered,
        s.total.total,
        pct(&s.total).trim()
    );
    let kinds: Vec<&str> = coverage::KINDS
        .iter()
        .copied()
        .filter(|k| s.by_kind.contains_key(*k))
        .collect();
    let width = s
        .by_file
        .keys()
        .map(|f| rel(f).len())
        .max()
        .unwrap_or(4)
        .max(4);
    let mut header = format!("  {:width$}", "file");
    for k in &kinds {
        header.push_str(&format!(" {k:>14}"));
    }
    eprintln!("{header}");
    for (file, per) in &s.by_file {
        let mut line = format!("  {:width$}", rel(file));
        for k in &kinds {
            let cell = per
                .get(*k)
                .map(|t| format!("{}/{} {}", t.covered, t.total, pct(t).trim()))
                .unwrap_or_else(|| "-".into());
            line.push_str(&format!(" {cell:>14}"));
        }
        eprintln!("{line}");
    }
    let mut line = format!("  {:width$}", "total");
    for k in &kinds {
        let t = &s.by_kind[*k];
        line.push_str(&format!(
            " {:>14}",
            format!("{}/{} {}", t.covered, t.total, pct(t).trim())
        ));
    }
    eprintln!("{line}");
    let uncovered = coverage::uncovered_for_display(&s);
    if show_uncovered > 0 && !uncovered.is_empty() {
        eprintln!("not covered:");
        for u in uncovered.iter().take(show_uncovered) {
            eprintln!(
                "  {}:{}  {:<6} {}  ({})",
                rel(&u.file),
                u.line,
                u.kind,
                u.what,
                u.instance
            );
        }
        if uncovered.len() > show_uncovered {
            eprintln!(
                "  ... and {} more (--show N lists more)",
                uncovered.len() - show_uncovered
            );
        }
    }
    let out = dat.with_file_name("annotated");
    match annotate(dat, &out, docker) {
        Ok(()) => eprintln!(
            "annotated sources: {} (lines starting with % were not fully covered)",
            show(&out, &base)
        ),
        Err(m) => eprintln!("warning: no annotated sources: {m}"),
    }
    ExitCode::SUCCESS
}

/// `verilator_coverage --annotate`: natively (`verilator_coverage_bin` next
/// to `verilator_bin`, no Perl) or in the container.
fn annotate(
    dat: &Path,
    out: &Path,
    docker: Option<&DockerCtx>,
) -> Result<(), String> {
    let _ = fs::remove_dir_all(out);
    let args: Vec<String> = vec![
        "--annotate".into(),
        out.to_string_lossy().into_owned(),
        dat.to_string_lossy().into_owned(),
    ];
    let mut cmd = match docker {
        Some(ctx) => {
            let mut c = Command::new(&ctx.docker);
            c.args(ctx.run.tool("verilator_coverage", &args));
            c
        }
        None => {
            let config = load_config()?;
            let v = toolchain::verilator(&config, None, &mut Vec::new())?;
            let dir = v.bin.parent().map(Path::to_path_buf).unwrap_or_default();
            let tool = dir.join(os::exe_name("verilator_coverage_bin"));
            if !tool.is_file() {
                return Err(format!("{} not found", tool.display()));
            }
            let mut c = Command::new(tool);
            c.args(&args).env("VERILATOR_ROOT", &v.root);
            c
        }
    };
    let o = cmd.output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// Rerun `once` whenever one of the files it returns changes (Ctrl-C stops).
/// Polls modification times: no extra dependency, works the same on every
/// OS and on network folders.
pub(crate) fn watch_loop(
    g: Global,
    mut once: impl FnMut() -> (ExitCode, Vec<PathBuf>),
) -> CmdResult {
    if g.json {
        return Err("--watch can't be combined with --json".into());
    }
    loop {
        let (_, files) = once();
        eprintln!(
            "\nwatching {} file{} for changes (Ctrl-C to stop)",
            files.len(),
            if files.len() == 1 { "" } else { "s" }
        );
        let changed = wait_for_change(&files);
        let base = cwd().unwrap_or_default();
        eprintln!(
            "\n--- {} changed; running again ---\n",
            show(&changed, &base)
        );
    }
}

fn stamps(files: &[PathBuf]) -> Vec<Option<SystemTime>> {
    files
        .iter()
        .map(|f| fs::metadata(f).and_then(|m| m.modified()).ok())
        .collect()
}

fn wait_for_change(files: &[PathBuf]) -> PathBuf {
    let before = stamps(files);
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let now = stamps(files);
        if let Some(i) = (0..files.len()).find(|&i| now[i] != before[i]) {
            // let an editor finish writing (save = truncate + write)
            std::thread::sleep(Duration::from_millis(200));
            return files[i].clone();
        }
    }
}

pub fn build(g: Global, args: &BuildArgs) -> CmdResult {
    Ok(build_one(g, args).0)
}

pub fn cov(
    g: Global,
    args: &BuildArgs,
    sim_args: &[String],
    show: usize,
) -> CmdResult {
    let mut args = args.clone();
    args.purpose = Purpose::Coverage;
    args.show_uncovered = show;
    Ok(run_one(g, &args, sim_args).0)
}

pub fn run(
    g: Global,
    args: &BuildArgs,
    sim_args: &[String],
    watch: bool,
) -> CmdResult {
    if watch {
        return watch_loop(g, || run_one(g, args, sim_args));
    }
    Ok(run_one(g, args, sim_args).0)
}

fn lint_one(
    g: Global,
    design: &DesignArgs,
    backend: Option<Backend>,
) -> (ExitCode, Vec<PathBuf>) {
    let mut project = None;
    let result = (|| -> Result<ExitCode, String> {
        let config = load_config()?;
        let p = load_project(design, g.json)?;
        project = Some(p.clone());
        let mut a: Vec<String> = vec!["--lint-only".into(), "-Wall".into()];
        if p.timing {
            a.push("--timing".into());
        }
        if let Some(t) = &p.top {
            a.extend(["--top-module".into(), t.clone()]);
        }
        a.extend(p.verilator_design_args());
        a.extend(user_verilator_flags(&config, &p));
        // (program, its arguments, the Docker project root, VERILATOR_ROOT)
        let (program, args, host_root, root) = if use_docker(&config, backend) {
            let ctx = docker_ctx(&config, &p, g.json)?;
            let args = ctx.run.verilator(&a, &p.sources)?;
            (ctx.docker, args, Some(ctx.run.host_root), None)
        } else {
            let mut notes = Vec::new();
            let v = toolchain::verilator(&config, None, &mut notes)?;
            if !g.json {
                warn_all(&notes);
            }
            a.extend(
                p.sources.iter().map(|s| s.to_string_lossy().into_owned()),
            );
            (v.bin, a, None, Some(v.root))
        };
        if g.verbose && !g.json {
            eprintln!("$ {}", driver::show_command(&program, &args));
        }
        let mut cmd = Command::new(&program);
        cmd.args(&args);
        if let Some(root) = &root {
            cmd.env("VERILATOR_ROOT", root);
        }
        let out = cmd
            .output()
            .map_err(|e| format!("can't run {}: {e}", program.display()))?;
        let raw = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let text = match &host_root {
            Some(r) => docker::to_host_text(r, &raw),
            None => raw,
        };
        let mut diags = diag::parse_verilator(&text);
        module_hints(&mut diags, &p, "lint", &cwd()?);
        let (e, w) = diag::counts(&diags);
        let clean = out.status.success() && diags.is_empty();
        if g.json {
            print_json(&json!({
                "ok": clean, "errors": e, "warnings": w, "diagnostics": diags,
            }));
        } else {
            if !diags.is_empty() {
                eprintln!("{}", render_all(&diags, &cwd()?, &Style::stderr()));
            } else if !out.status.success() {
                eprintln!("{}", text.trim_end());
            }
            if clean {
                eprintln!(
                    "lint: no warnings ({} file{})",
                    p.sources.len(),
                    if p.sources.len() == 1 { "" } else { "s" }
                );
            } else {
                eprintln!(
                    "lint: {e} error{}, {w} warning{}",
                    if e == 1 { "" } else { "s" },
                    if w == 1 { "" } else { "s" }
                );
            }
        }
        Ok(if clean {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    })();
    let code = match result {
        Ok(c) => c,
        Err(m) => report_failure(g, &m),
    };
    (code, watch_list(project.as_ref(), None))
}

pub fn lint(
    g: Global,
    design: &DesignArgs,
    watch: bool,
    backend: Option<Backend>,
) -> CmdResult {
    if watch {
        return watch_loop(g, || lint_one(g, design, backend));
    }
    Ok(lint_one(g, design, backend).0)
}

pub fn clean(g: Global) -> CmdResult {
    let cwd = cwd()?;
    let dir = match rsvsim_project::find(&cwd) {
        Some(f) => Project::load(&f).map_err(|e| e.to_string())?.build_dir,
        None => cwd.join(rsvsim_project::DEFAULT_BUILD_DIR),
    };
    let removed = if dir.exists() {
        if !dir.join(BUILD_MARKER).is_file() {
            return Err(format!(
                "{} was not created by rSVsim (no {BUILD_MARKER} file); not removing it",
                dir.display()
            ));
        }
        fs::remove_dir_all(&dir)
            .map_err(|e| format!("can't remove {}: {e}", dir.display()))?;
        true
    } else {
        false
    };
    if g.json {
        print_json(&json!({ "ok": true, "removed": removed, "dir": dir }));
    } else if removed {
        eprintln!("removed {}", dir.display());
    } else {
        eprintln!("nothing to clean ({} doesn't exist)", dir.display());
    }
    Ok(ExitCode::SUCCESS)
}
