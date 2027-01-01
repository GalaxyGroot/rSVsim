//! The build driver (P1c): runs `verilator_bin` directly (no Perl wrapper)
//! with `--make json`, then compiles and links the generated C++ itself
//! (no make). Flags follow Verilator's `include/verilated.mk`.
//!
//! Steps: [`verilate`] → [`plan_compiles`] → [`compile_all`] → [`link`];
//! [`build`] runs all four. Compiles run in parallel and are skipped when the
//! object is newer than every file in its `-MMD` dependency list and was made
//! with the same command (`<obj>.cmd`).

use std::{
    collections::HashSet,
    fmt, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Instant, SystemTime},
};

use crate::{
    cxx::{Compiler, CxxKind},
    makejson::{MakeJson, SourceGroup},
    runtime::Runtime,
    verilator::Verilator,
};

/// What to link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// A program (testbench mode, `rsvsim run`).
    Exe(PathBuf),
    /// A shared library (`.so` / `.dylib`; `.dll` in P4) for Rust-test mode.
    SharedLib(PathBuf),
}

impl Output {
    pub fn path(&self) -> &Path {
        match self {
            Output::Exe(p) | Output::SharedLib(p) => p,
        }
    }
}

/// `verilator_bin` and its root, found without the Perl wrapper.
#[derive(Clone, Debug)]
pub struct VerilatorBin {
    pub bin: PathBuf,
    pub root: PathBuf,
}

impl VerilatorBin {
    /// From a checked [`Verilator`]: if it is the Perl `verilator` wrapper,
    /// use the `verilator_bin` next to it or in `<root>/bin`.
    pub fn from_checked(v: &Verilator) -> Result<Self, BuildError> {
        if let Some(p) = &v.problem {
            return Err(BuildError::Setup(format!(
                "Verilator at {} can't be used: {p}",
                v.path.display()
            )));
        }
        let exe = crate::os::exe_name("verilator_bin");
        let bin = if v.is_perl_wrapper {
            let mut options = Vec::new();
            if let Some(dir) = v.path.parent() {
                options.push(dir.join(&exe));
            }
            if let Some(root) = &v.root {
                options.push(root.join("bin").join(&exe));
            }
            options
                .into_iter()
                .find(|p| crate::os::is_executable(p))
                .ok_or_else(|| {
                    BuildError::Setup(format!(
                        "{} is the Perl wrapper and no {exe} was found next to it \
                         or in VERILATOR_ROOT/bin",
                        v.path.display()
                    ))
                })?
        } else {
            v.path.clone()
        };
        let root = match &v.root {
            Some(r) => r.clone(),
            None => {
                let out = Command::new(&bin)
                    .args(["--getenv", "VERILATOR_ROOT"])
                    .output()
                    .map_err(|e| {
                        BuildError::Setup(format!(
                            "can't run {}: {e}",
                            bin.display()
                        ))
                    })?;
                // (empty from Fedora's package: `usable_root` then looks
                // in the share folder next to it)
                let r = String::from_utf8_lossy(&out.stdout).trim().to_string();
                PathBuf::from(r)
            }
        };
        let Some(root) = usable_root(&root, &bin) else {
            return Err(BuildError::Setup(format!(
                "VERILATOR_ROOT {} has no include/verilated.cpp (nor has {}); set \
                 tools.verilator_root in .rsvsimrc",
                if root.as_os_str().is_empty() {
                    "(not reported)".into()
                } else {
                    root.display().to_string()
                },
                bin.parent()
                    .and_then(Path::parent)
                    .map(|p| p.join("share").join("verilator"))
                    .unwrap_or_default()
                    .display()
            )));
        };
        Ok(Self { bin, root })
    }
}

/// Everything one build needs.
#[derive(Clone, Debug)]
pub struct BuildRequest {
    pub verilator: VerilatorBin,
    pub compiler: Compiler,
    /// HDL sources (`.sv`, `.v`, `.vlt`).
    pub sources: Vec<PathBuf>,
    pub top: Option<String>,
    /// More Verilator options (`-I`, `-D`, `-G`, `--trace`, `-Wall` ...).
    pub verilator_args: Vec<String>,
    /// Verilator's output folder; objects go to `<mdir>/rsvsim-obj`.
    pub mdir: PathBuf,
    pub output: Output,
    /// Let Verilator write `main()` (`--main`): a plain SV testbench.
    pub main: bool,
    /// Pass `--timing` (`#delay`, `@event` in testbenches).
    pub timing: bool,
    /// More C++ files to compile and link (e.g. Marlin's `ffi.cpp`).
    pub extra_cxx: Vec<PathBuf>,
    /// Parallel compiles; 0 means one per CPU.
    pub jobs: usize,
    /// Where projects share Verilator's compiled runtime; None: nowhere.
    pub cache: Option<PathBuf>,
}

/// Progress, for the CLI to print.
#[derive(Clone, Debug)]
pub enum Event {
    Verilating {
        command: String,
    },
    Compiling {
        source: PathBuf,
        index: usize,
        total: usize,
    },
    UpToDate {
        count: usize,
    },
    Linking {
        output: PathBuf,
    },
}

/// What a build did.
#[derive(Clone, Debug)]
pub struct BuildReport {
    pub json: MakeJson,
    pub json_path: PathBuf,
    /// Verilator's warnings (its stderr), shown even when it succeeds.
    pub verilator_output: String,
    pub compiled: usize,
    pub up_to_date: usize,
    pub linked: bool,
    pub output: PathBuf,
    pub seconds: Seconds,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Seconds {
    pub verilate: f64,
    pub compile: f64,
    pub link: f64,
}

#[derive(Debug)]
pub enum BuildError {
    /// Missing tool, bad option, unsupported compiler.
    Setup(String),
    Verilator {
        command: String,
        status: Option<i32>,
        output: String,
    },
    Compile {
        source: PathBuf,
        command: String,
        output: String,
        /// How many other files also failed.
        more_failures: usize,
    },
    Link {
        command: String,
        output: String,
    },
    Io(String),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::Setup(m) | BuildError::Io(m) => write!(f, "{m}"),
            BuildError::Verilator { status, output, .. } => {
                let s = status.map_or("a signal".into(), |c| c.to_string());
                write!(f, "Verilator failed (exit {s})")?;
                if !output.trim().is_empty() {
                    write!(f, ":\n{}", output.trim_end())?;
                }
                Ok(())
            }
            BuildError::Compile {
                source,
                output,
                more_failures,
                ..
            } => {
                write!(f, "C++ compile failed: {}", source.display())?;
                if *more_failures > 0 {
                    write!(f, " (and {more_failures} more)")?;
                }
                if !output.trim().is_empty() {
                    write!(f, ":\n{}", output.trim_end())?;
                }
                Ok(())
            }
            BuildError::Link { output, .. } => {
                write!(f, "link failed")?;
                if !output.trim().is_empty() {
                    write!(f, ":\n{}", output.trim_end())?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for BuildError {}

fn io_err(what: &str, path: &Path, e: std::io::Error) -> BuildError {
    BuildError::Io(format!("can't {what} {}: {e}", path.display()))
}

/// Quote a command line for messages (not for a shell).
pub fn show_command(program: &Path, args: &[String]) -> String {
    let q = |s: &str| {
        if s.is_empty() || s.contains([' ', '"', '\'']) {
            format!("\"{}\"", s.replace('"', "\\\""))
        } else {
            s.to_string()
        }
    };
    std::iter::once(q(&program.to_string_lossy()))
        .chain(args.iter().map(|a| q(a)))
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------- verilate

/// The Verilator command line for a request (without the program).
pub fn verilator_args(req: &BuildRequest) -> Result<Vec<String>, BuildError> {
    for bad in ["--binary", "--build", "--make"] {
        if req.verilator_args.iter().any(|a| a == bad) {
            return Err(BuildError::Setup(format!(
                "don't pass {bad}: rSVsim runs the build itself \
                 (it uses --make json, which Verilator can't combine with --build)"
            )));
        }
    }
    let mut a: Vec<String> = Vec::new();
    a.push("--cc".into());
    if req.main {
        a.extend(["--exe".into(), "--main".into()]);
    }
    if req.timing {
        a.push("--timing".into());
    }
    if let Some(top) = &req.top {
        a.extend(["--top-module".into(), top.clone()]);
    }
    a.extend(req.verilator_args.iter().cloned());
    a.extend([
        "--make".into(),
        "json".into(),
        "--Mdir".into(),
        req.mdir.to_string_lossy().into_owned(),
    ]);
    a.extend(req.sources.iter().map(|s| s.to_string_lossy().into_owned()));
    Ok(a)
}

/// What Verilator read last time, one `size time path` line per file.
fn inputs_text(deps: &[PathBuf]) -> String {
    let mut s = String::new();
    for d in deps {
        let m = fs::metadata(d).ok();
        let size = m.as_ref().map(|m| m.len());
        let time = m.and_then(|m| m.modified().ok());
        s.push_str(&format!("{size:?} {time:?} {}\n", d.display()));
    }
    s
}

/// Make Verilator read the design again if a file it read last time has
/// changed. It has its own check (`--skip-identical`), but on Windows
/// (5.054) that misses an edit that keeps the file's size.
fn forget_if_edited(json_path: &Path) {
    let Ok(json) = MakeJson::read(json_path) else {
        return;
    };
    let saved = fs::read_to_string(json_path.with_extension("inputs")).ok();
    if saved.as_deref() != Some(inputs_text(&json.sources.deps).as_str())
        && let Some(stem) = json_path.file_stem()
    {
        let name = format!("{}__verFiles.dat", stem.to_string_lossy());
        let _ = fs::remove_file(json_path.with_file_name(name));
    }
}

/// Run `verilator_bin` and read the JSON it writes.
pub fn verilate(
    req: &BuildRequest,
    on_event: &(dyn Fn(&Event) + Sync),
) -> Result<(MakeJson, PathBuf, String), BuildError> {
    let args = verilator_args(req)?;
    let command = show_command(&req.verilator.bin, &args);
    on_event(&Event::Verilating {
        command: command.clone(),
    });
    fs::create_dir_all(&req.mdir)
        .map_err(|e| io_err("create", &req.mdir, e))?;
    if HostOs::current() == HostOs::Windows
        && let Ok(previous) = find_json(req)
    {
        forget_if_edited(&previous);
    }
    let out = Command::new(&req.verilator.bin)
        .args(&args)
        .env("VERILATOR_ROOT", &req.verilator.root)
        .output()
        .map_err(|e| {
            BuildError::Setup(format!(
                "can't run {}: {e}",
                req.verilator.bin.display()
            ))
        })?;
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        return Err(BuildError::Verilator {
            command,
            status: out.status.code(),
            output,
        });
    }
    let json_path = find_json(req)?;
    let json = MakeJson::read(&json_path).map_err(BuildError::Io)?;
    if HostOs::current() == HostOs::Windows {
        let inputs = json_path.with_extension("inputs");
        fs::write(&inputs, inputs_text(&json.sources.deps))
            .map_err(|e| io_err("write", &inputs, e))?;
    }
    if !json.submodules.is_empty() {
        return Err(BuildError::Setup(
            "--hierarchical builds are not supported yet".into(),
        ));
    }
    Ok((json, json_path, output))
}

/// `<mdir>/<prefix>.json`: from `--prefix`, else `V<top>`, else the newest
/// JSON file in the folder.
fn find_json(req: &BuildRequest) -> Result<PathBuf, BuildError> {
    let prefix = req
        .verilator_args
        .iter()
        .position(|a| a == "--prefix")
        .and_then(|i| req.verilator_args.get(i + 1).cloned())
        .or_else(|| req.top.as_ref().map(|t| format!("V{t}")));
    if let Some(p) = prefix {
        let path = req.mdir.join(format!("{p}.json"));
        if path.is_file() {
            return Ok(path);
        }
    }
    let entries =
        fs::read_dir(&req.mdir).map_err(|e| io_err("read", &req.mdir, e))?;
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "json")
            && let Ok(m) = e.metadata().and_then(|m| m.modified())
            && best.as_ref().is_none_or(|(t, _)| m > *t)
        {
            best = Some((m, p));
        }
    }
    match best {
        Some((_, p)) => Ok(p),
        None => Err(BuildError::Io(format!(
            "Verilator wrote no .json file in {}",
            req.mdir.display()
        ))),
    }
}

// ----------------------------------------------------------------- compile

/// One C++ compile.
#[derive(Clone, Debug, PartialEq)]
pub struct CompileJob {
    pub source: PathBuf,
    pub object: PathBuf,
    pub group: SourceGroup,
    pub args: Vec<String>,
}

/// The OS a build is for: always this computer's, but passed around so the
/// unit tests cover every OS's flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    MacOS,
    Linux,
    /// MinGW-w64 (g++ or clang++ from MSYS2); MSVC is not supported (U1).
    Windows,
}

impl HostOs {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOS
        } else {
            Self::Linux
        }
    }
}

fn is_clang(kind: CxxKind) -> bool {
    matches!(kind, CxxKind::Clang | CxxKind::AppleClang)
}

/// Extra include and library folders for FST tracing (lz4, zlib).
fn fst_dirs() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut inc = Vec::new();
    let mut lib = Vec::new();
    if let Some(p) = std::env::var_os("LZ4_INCLUDE_PATH") {
        inc.push(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os("LZ4_LIBRARY_PATH") {
        lib.push(PathBuf::from(p));
    }
    if cfg!(target_os = "macos") {
        for prefix in ["/opt/homebrew", "/usr/local"] {
            let p = Path::new(prefix);
            if p.join("include/lz4.h").is_file() {
                inc.push(p.join("include"));
                lib.push(p.join("lib"));
            }
        }
    }
    (inc, lib)
}

/// The optimisation for runtime and per-cycle code: `-Os` as in
/// `verilated.mk`, except GCC on macOS and Windows.
fn fast_opt(kind: CxxKind, os: HostOs) -> &'static str {
    // rSVsim: GCC 16 can't link `-std=gnu++20 -Os` code that moves a
    // std::string (undefined `basic_string(basic_string&&)`; -O0..-O3 work).
    // Seen 2026-12 with Homebrew's 16.1 and MSYS2's 16.2, not on Linux
    // (16.2); recheck with newer GCC.
    if kind == CxxKind::Gcc && os != HostOs::Linux {
        "-O2"
    } else {
        "-Os"
    }
}

/// `reported` if it holds `include/verilated.cpp`, else the install layout
/// next to `bin` (`<prefix>/share/verilator`, then `<prefix>`). MSYS2's
/// Verilator reports an MSYS path (`/ucrt64/share/verilator`) that Windows
/// programs can't open.
fn usable_root(reported: &Path, bin: &Path) -> Option<PathBuf> {
    let prefix = bin.parent().and_then(Path::parent);
    std::iter::once(reported.to_path_buf())
        .filter(|r| !r.as_os_str().is_empty())
        .chain(prefix.map(|p| p.join("share").join("verilator")))
        .chain(prefix.map(Path::to_path_buf))
        .find(|r| r.join("include").join("verilated.cpp").is_file())
}

/// The compile commands, one per C++ file (pure: nothing runs).
pub fn plan_compiles(
    req: &BuildRequest,
    json: &MakeJson,
) -> Result<Vec<CompileJob>, BuildError> {
    plan_compiles_for(req, json, HostOs::current())
}

/// [`plan_compiles`] for a given OS.
pub fn plan_compiles_for(
    req: &BuildRequest,
    json: &MakeJson,
    os: HostOs,
) -> Result<Vec<CompileJob>, BuildError> {
    let kind = req.compiler.kind;
    if kind == CxxKind::Msvc {
        return Err(BuildError::Setup(
            "MSVC is not supported: on Windows rSVsim uses MinGW-w64 g++ (MSYS2 UCRT64); \
             choose it with `rsvsim setup`"
                .into(),
        ));
    }
    let o = &json.options;
    let root = &req.verilator.root;
    let shared = matches!(req.output, Output::SharedLib(_));
    let vpi = req.verilator_args.iter().any(|a| a == "--vpi");
    let b = |x: bool| if x { "1" } else { "0" };

    let mut common: Vec<String> = Vec::new();
    if o.use_timing {
        common.push("-std=gnu++20".into());
        // e.g. `-fcoroutines` for older gcc, found by `rsvsim setup`'s check
        common.extend(
            req.compiler
                .coroutine_flags
                .iter()
                .filter(|f| !f.starts_with("-std="))
                .cloned(),
        );
    } else {
        common.push("-std=gnu++17".into());
    }
    for dir in [
        req.mdir.clone(),
        root.join("include"),
        root.join("include/vltstd"),
    ] {
        common.push(format!("-I{}", dir.to_string_lossy()));
    }
    if o.trace_fst {
        for dir in fst_dirs().0 {
            common.push(format!("-I{}", dir.to_string_lossy()));
        }
    }
    common.extend([
        "-DVERILATOR=1".to_string(),
        format!("-DVM_COVERAGE={}", b(o.coverage)),
        format!("-DVM_SC={}", b(o.system_c)),
        format!("-DVM_TIMING={}", b(o.use_timing)),
        format!("-DVM_TRACE={}", b(o.trace)),
        format!("-DVM_TRACE_FST={}", b(o.trace_fst)),
        format!("-DVM_TRACE_VCD={}", b(o.trace_vcd)),
        format!("-DVM_TRACE_SAIF={}", b(o.trace_saif)),
        format!("-DVM_VPI={}", b(vpi)),
        "-faligned-new".to_string(),
    ]);
    if is_clang(kind) {
        common.extend([
            "-fbracket-depth=4096".into(),
            "-Qunused-arguments".into(),
        ]);
    }
    if os == HostOs::Windows {
        // MinGW: generated files can exceed the 2^16 sections of a plain
        // COFF object. Code is always position independent there (no -fPIC).
        common.push("-Wa,-mbig-obj".into());
        // Without `--main` Verilator expects the user to define
        // sc_time_stamp(). It may stay undefined on Linux and macOS, but not
        // in a Windows program or DLL: take the time from the context there.
        let time = "-DVL_TIME_CONTEXT";
        if !o.cflags.iter().any(|f| f == time) {
            common.push(time.into());
        }
        // The VPI and DPI headers expect these functions in a DLL; here they
        // are linked in with Verilator's runtime.
        common.push("-DPLI_DLLISPEC=".into());
        common.push("-DDPI_DLLISPEC=".into());
    } else if shared {
        common.push("-fPIC".into());
    }
    common.extend(o.cflags.iter().cloned());

    let obj_dir = req.mdir.join("rsvsim-obj");
    let mut used = HashSet::new();
    let mut units = json.compile_units();
    units.extend(req.extra_cxx.iter().map(|p| (p.clone(), SourceGroup::User)));
    let mut jobs = Vec::new();
    for (source, group) in units {
        let stem = source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "source".into());
        let mut name = stem.clone();
        let mut n = 1;
        while !used.insert(name.clone()) {
            n += 1;
            name = format!("{stem}_{n}");
        }
        let object = obj_dir.join(format!("{name}.o"));
        let mut args = Vec::new();
        // OPT_GLOBAL / OPT_FAST are -Os in verilated.mk; OPT_SLOW is empty.
        if matches!(group, SourceGroup::Global | SourceGroup::Fast) {
            args.push(fast_opt(kind, os).to_string());
        }
        args.extend(common.iter().cloned());
        if group != SourceGroup::User {
            // Generated code and the runtime: warnings are noise for users.
            args.push("-w".into());
        }
        args.extend([
            "-MMD".into(),
            "-MF".into(),
            object.with_extension("d").to_string_lossy().into_owned(),
            "-c".into(),
            source.to_string_lossy().into_owned(),
            "-o".into(),
            object.to_string_lossy().into_owned(),
        ]);
        jobs.push(CompileJob {
            source,
            object,
            group,
            args,
        });
    }
    Ok(jobs)
}

/// Parse a make-style dependency file (`obj: a.cpp b.h \` ...).
pub fn parse_depfile(text: &str) -> Vec<PathBuf> {
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut out = Vec::new();
    for line in joined.lines() {
        // The target ends at the first ": " (a Windows drive "C:\" has no
        // space after the colon).
        let Some(i) = line
            .find(": ")
            .or_else(|| line.strip_suffix(':').map(|s| s.len()))
        else {
            continue;
        };
        let mut cur = String::new();
        let mut chars = line[i + 1..].chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&' ') => {
                    cur.push(' ');
                    chars.next();
                }
                ' ' | '\t' => {
                    if !cur.is_empty() {
                        out.push(PathBuf::from(std::mem::take(&mut cur)));
                    }
                }
                _ => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(PathBuf::from(cur));
        }
    }
    out
}

fn mtime(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

pub(crate) fn stamp_text(program: &Path, args: &[String]) -> String {
    let mut s = program.to_string_lossy().into_owned();
    for a in args {
        s.push('\n');
        s.push_str(a);
    }
    s.push('\n');
    s
}

/// True when the object exists, was made by the same command and is newer
/// than every file in its dependency list.
pub fn is_up_to_date(job: &CompileJob, compiler: &Path) -> bool {
    let Some(obj_time) = mtime(&job.object) else {
        return false;
    };
    let stamp = job.object.with_extension("cmd");
    if fs::read_to_string(&stamp).ok().as_deref()
        != Some(stamp_text(compiler, &job.args).as_str())
    {
        return false;
    }
    let Ok(deps) = fs::read_to_string(job.object.with_extension("d")) else {
        return false;
    };
    let deps = parse_depfile(&deps);
    !deps.is_empty()
        && deps.iter().all(|d| mtime(d).is_some_and(|t| t <= obj_time))
}

/// Run the compiles that are out of date, `jobs` at a time; those that
/// `runtime` has are copied. Returns (compiled, up to date).
pub fn compile_all(
    compiler: &Compiler,
    jobs: &[CompileJob],
    parallel: usize,
    runtime: Option<&Runtime>,
    on_event: &(dyn Fn(&Event) + Sync),
) -> Result<(usize, usize), BuildError> {
    if let Some(dir) = jobs.first().and_then(|j| j.object.parent()) {
        fs::create_dir_all(dir).map_err(|e| io_err("create", dir, e))?;
    }
    let todo: Vec<&CompileJob> = jobs
        .iter()
        .filter(|j| !is_up_to_date(j, &compiler.path))
        .filter(|j| !runtime.is_some_and(|r| r.fetch(compiler, j)))
        .collect();
    let fresh = jobs.len() - todo.len();
    if fresh > 0 {
        on_event(&Event::UpToDate { count: fresh });
    }
    let workers = if parallel == 0 {
        std::thread::available_parallelism().map_or(4, |n| n.get())
    } else {
        parallel
    }
    .clamp(1, todo.len().max(1));

    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let failures: Mutex<Vec<(usize, BuildError)>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    if failed.load(Ordering::Relaxed) {
                        return;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = todo.get(i) else { return };
                    on_event(&Event::Compiling {
                        source: job.source.clone(),
                        index: i + 1,
                        total: todo.len(),
                    });
                    match compile_one(compiler, job) {
                        Ok(()) => {
                            if let Some(r) = runtime {
                                r.keep(compiler, job);
                            }
                        }
                        Err(e) => {
                            failed.store(true, Ordering::Relaxed);
                            if let Ok(mut f) = failures.lock() {
                                f.push((i, e));
                            }
                        }
                    }
                }
            });
        }
    });
    let mut failures = failures.into_inner().unwrap_or_default();
    failures.sort_by_key(|(i, _)| *i);
    let more = failures.len().saturating_sub(1);
    if let Some((_, mut e)) = failures.into_iter().next() {
        if let BuildError::Compile { more_failures, .. } = &mut e {
            *more_failures = more;
        }
        return Err(e);
    }
    Ok((todo.len(), fresh))
}

fn compile_one(
    compiler: &Compiler,
    job: &CompileJob,
) -> Result<(), BuildError> {
    let stamp = job.object.with_extension("cmd");
    let _ = fs::remove_file(&stamp);
    let out = crate::cxx::driver_command(&compiler.path)
        .args(&job.args)
        .output()
        .map_err(|e| {
            BuildError::Setup(format!(
                "can't run {}: {e}",
                compiler.path.display()
            ))
        })?;
    if !out.status.success() {
        return Err(BuildError::Compile {
            source: job.source.clone(),
            command: show_command(&compiler.path, &job.args),
            output: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            more_failures: 0,
        });
    }
    fs::write(&stamp, stamp_text(&compiler.path, &job.args))
        .map_err(|e| io_err("write", &stamp, e))
}

// -------------------------------------------------------------------- link

/// The link command line (pure).
pub fn link_args(
    req: &BuildRequest,
    json: &MakeJson,
    objects: &[PathBuf],
) -> Vec<String> {
    link_args_for(req, json, objects, HostOs::current())
}

/// [`link_args`] for a given OS.
pub fn link_args_for(
    req: &BuildRequest,
    json: &MakeJson,
    objects: &[PathBuf],
    os: HostOs,
) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    if matches!(req.output, Output::SharedLib(_)) {
        a.push("-shared".into());
    }
    a.extend(objects.iter().map(|o| o.to_string_lossy().into_owned()));
    a.extend([
        "-o".into(),
        req.output.path().to_string_lossy().into_owned(),
    ]);
    a.extend(json.options.ldflags.iter().cloned());
    if json.options.trace_fst {
        for dir in fst_dirs().1 {
            a.push(format!("-L{}", dir.to_string_lossy()));
        }
        a.extend(["-llz4".into(), "-lz".into()]);
    }
    a.push("-pthread".into());
    if os == HostOs::Linux {
        a.push("-lpthread".into());
    }
    if os == HostOs::Windows {
        // Link libstdc++, libgcc and winpthreads in, so the simulator (or
        // the DLL a Rust test loads) runs without MinGW's DLLs on PATH.
        a.push("-static".into());
    }
    if os == HostOs::MacOS {
        // From verilated.mk: these may be defined by the user, or not at all.
        a.push(
            "-Wl,-U,__Z15vl_time_stamp64v,-U,__Z13sc_time_stampv,-U,_vlog_startup_routines"
                .into(),
        );
    }
    a
}

/// Link unless the output is newer than every object and was linked with the
/// same command. Returns whether it linked.
pub fn link(
    req: &BuildRequest,
    json: &MakeJson,
    jobs: &[CompileJob],
    on_event: &(dyn Fn(&Event) + Sync),
) -> Result<bool, BuildError> {
    let out = req.output.path();
    let objects: Vec<PathBuf> = jobs.iter().map(|j| j.object.clone()).collect();
    let args = link_args(req, json, &objects);
    let stamp = req.mdir.join("rsvsim-obj").join("link.cmd");
    let text = stamp_text(&req.compiler.path, &args);
    if let Some(t) = mtime(out)
        && fs::read_to_string(&stamp).ok().as_deref() == Some(text.as_str())
        && objects.iter().all(|o| mtime(o).is_some_and(|m| m <= t))
    {
        return Ok(false);
    }
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|e| io_err("create", dir, e))?;
    }
    on_event(&Event::Linking {
        output: out.to_path_buf(),
    });
    let _ = fs::remove_file(&stamp);
    // Windows limits a command line to 32767 characters; long link lines
    // (many objects, deep folders) go through a response file instead.
    let rsp = req.mdir.join("rsvsim-obj").join("link.rsp");
    let run_args = if HostOs::current() == HostOs::Windows
        && args.iter().map(|a| a.len() + 3).sum::<usize>() > 8000
    {
        fs::write(&rsp, response_file(&args))
            .map_err(|e| io_err("write", &rsp, e))?;
        vec![format!("@{}", rsp.to_string_lossy())]
    } else {
        args.clone()
    };
    let res = crate::cxx::driver_command(&req.compiler.path)
        .args(&run_args)
        .output()
        .map_err(|e| {
            BuildError::Setup(format!(
                "can't run {}: {e}",
                req.compiler.path.display()
            ))
        })?;
    if !res.status.success() {
        return Err(BuildError::Link {
            command: show_command(&req.compiler.path, &args),
            output: format!(
                "{}{}",
                String::from_utf8_lossy(&res.stdout),
                String::from_utf8_lossy(&res.stderr)
            ),
        });
    }
    fs::write(&stamp, text).map_err(|e| io_err("write", &stamp, e))?;
    Ok(true)
}

/// A GCC/clang response file: one quoted argument per line, with `\\` and
/// `"` escaped (Windows paths keep their backslashes).
pub fn response_file(args: &[String]) -> String {
    let mut s = String::new();
    for a in args {
        s.push('"');
        for c in a.chars() {
            if c == '\\' || c == '"' {
                s.push('\\');
            }
            s.push(c);
        }
        s.push_str("\"\n");
    }
    s
}

/// Verilate, compile and link.
pub fn build(
    req: &BuildRequest,
    on_event: &(dyn Fn(&Event) + Sync),
) -> Result<BuildReport, BuildError> {
    if req.sources.is_empty() {
        return Err(BuildError::Setup("no HDL source files given".into()));
    }
    if let Some(p) = &req.compiler.problem {
        return Err(BuildError::Setup(format!(
            "C++ compiler {} can't be used: {p}",
            req.compiler.path.display()
        )));
    }
    let mut seconds = Seconds::default();
    let t = Instant::now();
    let (json, json_path, verilator_output) = verilate(req, on_event)?;
    seconds.verilate = t.elapsed().as_secs_f64();
    if json.options.use_timing && !req.compiler.coroutines {
        return Err(BuildError::Setup(format!(
            "the design uses timing, which needs C++20 coroutines, and {} failed \
             that check; choose another compiler with `rsvsim setup`",
            req.compiler.path.display()
        )));
    }
    let jobs = plan_compiles(req, &json)?;
    let t = Instant::now();
    let runtime = req.cache.as_ref().map(|dir| Runtime::new(dir, &req.mdir));
    let (compiled, up_to_date) = compile_all(
        &req.compiler,
        &jobs,
        req.jobs,
        runtime.as_ref(),
        on_event,
    )?;
    seconds.compile = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let linked = link(req, &json, &jobs, on_event)?;
    seconds.link = t.elapsed().as_secs_f64();
    Ok(BuildReport {
        json,
        json_path,
        verilator_output,
        compiled,
        up_to_date,
        linked,
        output: req.output.path().to_path_buf(),
        seconds,
    })
}

/// The shared-library file name for this OS (`libX.so`, `libX.dylib`,
/// `X.dll`).
pub fn shared_lib_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{name}.dylib")
    } else {
        format!("lib{name}.so")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(kind: CxxKind, output: Output) -> BuildRequest {
        BuildRequest {
            verilator: VerilatorBin {
                bin: "/v/bin/verilator_bin".into(),
                root: "/v".into(),
            },
            compiler: Compiler {
                path: "/usr/bin/c++".into(),
                kind,
                version: String::new(),
                coroutines: true,
                coroutine_flags: vec![
                    "-std=c++20".into(),
                    "-fcoroutines".into(),
                ],
                vcvars: None,
                problem: None,
            },
            sources: vec!["tb.sv".into()],
            top: Some("tb".into()),
            verilator_args: vec!["-Wall".into()],
            mdir: "/m".into(),
            output,
            main: true,
            timing: true,
            extra_cxx: vec!["/u/ffi.cpp".into(), "/u/x/Vtb.cpp".into()],
            jobs: 0,
            cache: None,
        }
    }

    fn json(timing: bool) -> MakeJson {
        let mut j = MakeJson::parse(r#"{"version": 1}"#).unwrap();
        j.options.use_timing = timing;
        j.options.cflags = vec!["-DVL_TIME_CONTEXT".into()];
        j.sources.global = vec!["/v/include/verilated.cpp".into()];
        j.sources.classes_fast = vec!["/m/Vtb.cpp".into()];
        j.sources.classes_slow = vec!["/m/Vtb__Slow.cpp".into()];
        j
    }

    #[test]
    fn verilator_command_line() {
        let r = request(CxxKind::Gcc, Output::Exe("/o/tb".into()));
        let a = verilator_args(&r).unwrap().join(" ");
        assert_eq!(
            a,
            "--cc --exe --main --timing --top-module tb -Wall --make json --Mdir /m tb.sv"
        );
        let mut bad = r.clone();
        bad.verilator_args.push("--binary".into());
        assert!(
            verilator_args(&bad)
                .unwrap_err()
                .to_string()
                .contains("--binary")
        );
    }

    #[test]
    fn no_os_for_gcc_on_macos_and_windows() {
        assert_eq!(fast_opt(CxxKind::Gcc, HostOs::Linux), "-Os");
        assert_eq!(fast_opt(CxxKind::Gcc, HostOs::MacOS), "-O2");
        assert_eq!(fast_opt(CxxKind::Gcc, HostOs::Windows), "-O2");
        assert_eq!(fast_opt(CxxKind::AppleClang, HostOs::MacOS), "-Os");
    }

    #[test]
    fn compile_flags_follow_verilated_mk() {
        let r = request(CxxKind::Gcc, Output::Exe("/o/tb".into()));
        let jobs = plan_compiles(&r, &json(true)).unwrap();
        assert_eq!(jobs.len(), 5);
        // Windows joins paths with `\`
        let fast = jobs[1].args.join(" ").replace('\\', "/");
        let opt = if cfg!(target_os = "linux") {
            "-Os"
        } else {
            "-O2"
        };
        assert!(
            fast.starts_with(&format!("{opt} -std=gnu++20 -fcoroutines -I/m ")),
            "{fast}"
        );
        for f in [
            "-I/v/include ",
            "-I/v/include/vltstd ",
            "-DVM_TIMING=1 ",
            "-DVM_TRACE=0 ",
            "-DVERILATOR=1 ",
            "-DVL_TIME_CONTEXT ",
            " -w ",
        ] {
            assert!(fast.contains(f), "missing {f:?} in {fast}");
        }
        assert!(fast.ends_with(
            "-MMD -MF /m/rsvsim-obj/Vtb.d -c /m/Vtb.cpp -o /m/rsvsim-obj/Vtb.o"
        ));
        assert!(!fast.contains("-fPIC") && !fast.contains("bracket-depth"));
        // slow: no -Os; user C++: warnings stay on
        assert!(!jobs[2].args.iter().any(|a| a.starts_with("-O")));
        assert_eq!(jobs[3].group, SourceGroup::User);
        assert!(!jobs[3].args.contains(&"-w".to_string()));
        // two files named Vtb.cpp get different objects
        assert_eq!(jobs[4].object, PathBuf::from("/m/rsvsim-obj/Vtb_2.o"));
    }

    #[test]
    fn compile_flags_clang_shared_and_no_timing() {
        let r = request(
            CxxKind::AppleClang,
            Output::SharedLib("/o/libx.dylib".into()),
        );
        let jobs = plan_compiles(&r, &json(false)).unwrap();
        let a = jobs[0].args.join(" ");
        assert!(
            a.contains("-std=gnu++17 ") && !a.contains("-fcoroutines"),
            "{a}"
        );
        assert!(
            a.contains("-fbracket-depth=4096")
                && a.contains("-fPIC") != cfg!(windows),
            "{a}"
        );
        assert!(a.contains("-DVM_TIMING=0"));
        let msvc = request(CxxKind::Msvc, Output::Exe("x".into()));
        assert!(plan_compiles(&msvc, &json(false)).is_err());
    }

    #[test]
    fn root_falls_back_to_the_install_next_to_the_binary() {
        let d = tempfile::tempdir().unwrap();
        let share = d.path().join("ucrt64/share/verilator");
        fs::create_dir_all(share.join("include")).unwrap();
        fs::write(share.join("include/verilated.cpp"), "").unwrap();
        let bin = d.path().join("ucrt64/bin/verilator_bin.exe");
        assert_eq!(
            usable_root(Path::new("/ucrt64/share/verilator"), &bin),
            Some(share.clone())
        );
        // nothing reported (Fedora)
        assert_eq!(usable_root(Path::new(""), &bin), Some(share.clone()));
        assert_eq!(usable_root(&share, Path::new("/x/bin/v")), Some(share));
        assert_eq!(
            usable_root(Path::new("/nope"), Path::new("/x/bin/v")),
            None
        );
    }

    #[test]
    fn mingw_flags() {
        let r = request(CxxKind::Gcc, Output::SharedLib("C:/o/x.dll".into()));
        let jobs =
            plan_compiles_for(&r, &json(false), HostOs::Windows).unwrap();
        let a = jobs[0].args.join(" ");
        assert!(a.contains("-Wa,-mbig-obj") && !a.contains("-fPIC"), "{a}");
        assert!(a.starts_with("-O2 "), "{a}");
        assert_eq!(a.matches("-DVL_TIME_CONTEXT").count(), 1, "{a}");
        assert!(a.contains("-DPLI_DLLISPEC= "), "{a}");
        let l =
            link_args_for(&r, &json(false), &["a.o".into()], HostOs::Windows);
        assert!(l.contains(&"-static".to_string()), "{l:?}");
        assert!(!l.contains(&"-lpthread".to_string()), "{l:?}");
        assert!(!l.iter().any(|x| x.starts_with("-Wl,-U")), "{l:?}");
        let mac =
            link_args_for(&r, &json(false), &["a.o".into()], HostOs::MacOS);
        assert!(!mac.contains(&"-static".to_string()));
        let linux = plan_compiles_for(&r, &json(false), HostOs::Linux).unwrap();
        assert!(linux[0].args.contains(&"-fPIC".to_string()));
    }

    #[test]
    fn response_file_quotes_and_escapes() {
        let args = [r"C:\m dir\a.o".to_string(), "-DX=\"y\"".into()];
        assert_eq!(
            response_file(&args),
            "\"C:\\\\m dir\\\\a.o\"\n\"-DX=\\\"y\\\"\"\n"
        );
    }

    #[test]
    fn link_command_line() {
        let r = request(CxxKind::Gcc, Output::SharedLib("/o/libx.so".into()));
        let a = link_args(&r, &json(true), &["/m/a.o".into(), "/m/b.o".into()]);
        assert_eq!(
            &a[..5],
            ["-shared", "/m/a.o", "/m/b.o", "-o", "/o/libx.so"]
        );
        assert!(a.contains(&"-pthread".to_string()));
        assert!(!a.contains(&"-llz4".to_string()));
    }

    #[test]
    fn depfile_parsing() {
        let d = "/m/o/Vtb.o: /m/Vtb.cpp /v/include/verilated.h \\\n  /m/Vtb.h /p/with\\ space.h\n";
        assert_eq!(
            parse_depfile(d),
            [
                "/m/Vtb.cpp",
                "/v/include/verilated.h",
                "/m/Vtb.h",
                "/p/with space.h"
            ]
            .map(PathBuf::from)
        );
        let w = "C:\\m\\a.o: C:\\m\\a.cpp C:\\v\\x.h\n";
        assert_eq!(
            parse_depfile(w),
            ["C:\\m\\a.cpp", "C:\\v\\x.h"].map(PathBuf::from)
        );
        assert!(parse_depfile("").is_empty());
    }

    #[test]
    fn shared_library_names() {
        let n = shared_lib_name("Vtop");
        assert!(n == "libVtop.so" || n == "libVtop.dylib" || n == "Vtop.dll");
    }
}
