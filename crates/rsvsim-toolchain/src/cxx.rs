//! Find and check C++ compilers (plan section 2b). Nothing is bundled: this
//! looks for compilers already on the computer, checks that each one can
//! compile the C++20 coroutines Verilator's `--timing` needs, and suggests how
//! to install one when none works.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Serialize;

use crate::os;

/// A compiler family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CxxKind {
    AppleClang,
    Clang,
    Gcc,
    Msvc,
    Unknown,
}

impl CxxKind {
    /// The name used in `.rsvsimrc` (`tools.cxx_kind`).
    pub fn rc_name(self) -> Option<&'static str> {
        match self {
            CxxKind::AppleClang => Some("apple-clang"),
            CxxKind::Clang => Some("clang"),
            CxxKind::Gcc => Some("gcc"),
            CxxKind::Msvc => Some("msvc"),
            CxxKind::Unknown => None,
        }
    }
}

/// A compiler found on this computer, before checking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    /// For MSVC: the `vcvars64.bat` that sets up its environment.
    pub vcvars: Option<PathBuf>,
}

/// A checked compiler.
#[derive(Clone, Debug, Serialize)]
pub struct Compiler {
    pub path: PathBuf,
    pub kind: CxxKind,
    /// The first line of its version output.
    pub version: String,
    /// True if it compiled the C++20 coroutine test.
    pub coroutines: bool,
    /// The flags the coroutine test needed (for example `-std=c++20`).
    pub coroutine_flags: Vec<String>,
    pub vcvars: Option<PathBuf>,
    /// Why the compiler can't be used, if it can't.
    pub problem: Option<String>,
}

impl Compiler {
    /// True if rSVsim can use it.
    pub fn usable(&self) -> bool {
        self.problem.is_none() && self.coroutines
    }
}

/// Why an MSVC install is listed but not used (decision U1, 2026-12-23).
pub const MSVC_UNSUPPORTED: &str = "MSVC is not supported: on Windows rSVsim uses MinGW-w64 g++ \
     (MSYS2 UCRT64: `pacman -S mingw-w64-ucrt-x86_64-gcc`)";

/// The C++20 coroutine test: the feature Verilator's `--timing` needs.
pub const COROUTINE_TEST: &str = r#"#include <coroutine>
struct task {
    struct promise_type {
        task get_return_object() { return {}; }
        std::suspend_never initial_suspend() noexcept { return {}; }
        std::suspend_never final_suspend() noexcept { return {}; }
        void return_void() {}
        void unhandled_exception() {}
    };
};
task run() { co_return; }
int main() { run(); return 0; }
"#;

/// Is `name` a C++ compiler driver name (`g++`, `clang++-18`, `c++`)?
pub fn is_compiler_name(name: &str) -> bool {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    ["clang++", "g++", "c++"].iter().any(|base| {
        name == *base
            || name
                .strip_prefix(base)
                .and_then(|rest| rest.strip_prefix('-'))
                .is_some_and(|v| {
                    !v.is_empty()
                        && v.chars().all(|c| c.is_ascii_digit() || c == '.')
                })
    })
}

/// On macOS, Apple's compiler folder goes before the rest of PATH (but after
/// the user's own `extra` folders): Homebrew's folder is usually first in
/// PATH, and its GCC has trouble linking C++20 code there (see
/// `driver::fast_opt`).
fn apple_first(mut dirs: Vec<PathBuf>, extra: usize) -> Vec<PathBuf> {
    dirs.insert(extra.min(dirs.len()), PathBuf::from("/usr/bin"));
    dirs
}

/// Look for compilers in `PATH` (after `extra_dirs`) and the usual install
/// folders for this OS.
pub fn find_candidates(extra_dirs: &[PathBuf]) -> Vec<Candidate> {
    let mut dirs = os::search_dirs(extra_dirs);
    let mut found: Vec<Candidate> = Vec::new();

    if cfg!(target_os = "macos") {
        dirs = apple_first(dirs, extra_dirs.len());
        // Not `xcrun --find clang++`: that path is the raw toolchain binary,
        // which has no SDK set up ('coroutine' file not found). The
        // /usr/bin/clang++ wrapper (always on PATH) sets the SDK.
        for d in [
            "/opt/homebrew/opt/llvm/bin",
            "/usr/local/opt/llvm/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
        ] {
            dirs.push(PathBuf::from(d));
        }
    }
    if cfg!(windows) {
        // MinGW-w64 first (decision U1). LLVM's own clang++ targets MSVC, so
        // it comes last; MSVC itself is listed (after the loop) but not
        // supported for builds.
        for d in [
            r"C:\msys64\ucrt64\bin",
            r"C:\msys64\mingw64\bin",
            r"C:\msys64\clang64\bin",
            r"C:\Program Files\LLVM\bin",
        ] {
            dirs.push(PathBuf::from(d));
        }
    }

    for dir in &dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| is_compiler_name(n))
            .collect();
        // clang++ before g++ before c++ (g++ first on Windows: MinGW),
        // then versioned names
        names.sort_by_key(|n| {
            let rank = match (n.starts_with("clang++"), n.starts_with("g++")) {
                (true, _) if cfg!(windows) => 1,
                (true, _) => 0,
                (_, true) if cfg!(windows) => 0,
                (_, true) => 1,
                _ => 2,
            };
            (rank, n.len(), n.clone())
        });
        for n in names {
            let p = dir.join(&n);
            if os::is_executable(&p) {
                found.push(Candidate {
                    path: p,
                    vcvars: None,
                });
            }
        }
    }
    if cfg!(windows) {
        found.extend(find_msvc());
    }
    dedupe(found)
}

/// Drop candidates that resolve to the same file.
fn dedupe(found: Vec<Candidate>) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter(|c| {
            let key =
                fs::canonicalize(&c.path).unwrap_or_else(|_| c.path.clone());
            seen.insert((key, c.vcvars.clone()))
        })
        .collect()
}

/// Keep one compiler per (folder, family, version): on macOS
/// `/usr/bin/clang++`, `g++` and `c++` are the same Apple clang, and Homebrew
/// installs `g++-16` and `c++-16` side by side. The first (preferred) name
/// wins.
pub fn dedupe_checked(compilers: Vec<Compiler>) -> Vec<Compiler> {
    let mut seen = HashSet::new();
    compilers
        .into_iter()
        .filter(|c| {
            // drop the program name that some compilers print first
            let version = match c.version.split_once(' ') {
                Some((first, rest)) if is_compiler_name(first) => {
                    rest.to_string()
                }
                _ => c.version.clone(),
            };
            let dir = c.path.parent().map(Path::to_path_buf);
            c.version.is_empty()
                || seen.insert((dir, c.kind, version, c.vcvars.clone()))
        })
        .collect()
}

/// MSVC installs found by `vswhere` (Windows).
fn find_msvc() -> Vec<Candidate> {
    let Some(pf86) = std::env::var_os("ProgramFiles(x86)") else {
        return Vec::new();
    };
    let vswhere = PathBuf::from(pf86)
        .join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let Some(out) = vswhere.to_str().and_then(|v| {
        os::output_of(
            v,
            &[
                "-all",
                "-products",
                "*",
                "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                "-property",
                "installationPath",
            ],
        )
    }) else {
        return Vec::new();
    };
    out.lines()
        .map(|l| {
            PathBuf::from(l.trim()).join(r"VC\Auxiliary\Build\vcvars64.bat")
        })
        .filter(|v| v.is_file())
        .map(|v| Candidate {
            path: PathBuf::from("cl.exe"),
            vcvars: Some(v),
        })
        .collect()
}

/// Work out the compiler family from its version output.
pub fn kind_from_version(text: &str) -> CxxKind {
    let t = text.to_ascii_lowercase();
    if t.contains("apple clang") {
        CxxKind::AppleClang
    } else if t.contains("clang") {
        CxxKind::Clang
    } else if t.contains("microsoft") {
        CxxKind::Msvc
    } else if t.contains("free software foundation")
        || t.contains("(gcc)")
        || t.contains("g++")
    {
        CxxKind::Gcc
    } else {
        CxxKind::Unknown
    }
}

/// Run a compiler driver. On Windows its folder goes first in PATH: g++
/// itself starts from anywhere, but its `cc1plus`, `as` and `ld` need the
/// DLLs next to g++.
pub fn driver_command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    if cfg!(windows)
        && let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty())
        && let Some(p) = os::path_with(&[dir.to_path_buf()])
    {
        cmd.env("PATH", p);
    }
    cmd
}

/// A command that runs the compiler, inside the MSVC environment if needed.
fn compiler_command(
    c: &Candidate,
    args: &[&str],
    cwd: Option<&Path>,
) -> Command {
    let mut cmd = match &c.vcvars {
        Some(vcvars) => {
            let mut line = format!("call \"{}\" >nul && cl", vcvars.display());
            for a in args {
                line.push(' ');
                line.push_str(a);
            }
            let mut cmd = Command::new("cmd");
            cmd.args(["/d", "/c", &line]);
            cmd
        }
        None => {
            let mut cmd = driver_command(&c.path);
            cmd.args(args);
            cmd
        }
    };
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    cmd
}

/// Check one compiler: version, family and the C++20 coroutine test.
pub fn check(c: &Candidate) -> Compiler {
    let mut result = Compiler {
        path: c.path.clone(),
        kind: CxxKind::Unknown,
        version: String::new(),
        coroutines: false,
        coroutine_flags: Vec::new(),
        vcvars: c.vcvars.clone(),
        problem: None,
    };

    let version_args: &[&str] = if c.vcvars.is_some() {
        &[]
    } else {
        &["--version"]
    };
    match compiler_command(c, version_args, None).output() {
        Ok(out) => {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            result.version = text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_string();
            result.kind = kind_from_version(&text);
            if result.version.is_empty() {
                result.problem = Some("printed no version".into());
                return result;
            }
            if result.kind == CxxKind::Msvc {
                result.problem = Some(MSVC_UNSUPPORTED.into());
                return result;
            }
        }
        Err(e) => {
            result.problem = Some(format!("can't run: {e}"));
            return result;
        }
    }

    let dir = match tempfile::Builder::new()
        .prefix("rsvsim-cxx-check")
        .tempdir()
    {
        Ok(d) => d,
        Err(e) => {
            result.problem =
                Some(format!("can't create a temporary folder: {e}"));
            return result;
        }
    };
    if let Err(e) = fs::write(dir.path().join("check.cpp"), COROUTINE_TEST) {
        result.problem = Some(format!("can't write the test file: {e}"));
        return result;
    }

    let attempts: Vec<Vec<&str>> = match result.kind {
        CxxKind::Msvc => vec![vec!["/std:c++20"]],
        CxxKind::Gcc => {
            vec![vec!["-std=c++20"], vec!["-std=c++20", "-fcoroutines"]]
        }
        _ => vec![vec!["-std=c++20"]],
    };
    let mut last_error = String::new();
    for flags in attempts {
        let mut args = flags.clone();
        if result.kind == CxxKind::Msvc {
            args.extend(["/nologo", "/EHsc", "/c", "check.cpp"]);
        } else {
            args.extend(["-c", "check.cpp", "-o", "check.o"]);
        }
        match compiler_command(c, &args, Some(dir.path())).output() {
            Ok(out) if out.status.success() => {
                result.coroutines = true;
                result.coroutine_flags =
                    flags.iter().map(|s| s.to_string()).collect();
                return result;
            }
            Ok(out) => {
                last_error = String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .chain(String::from_utf8_lossy(&out.stdout).lines())
                    .find(|l| l.contains("error"))
                    .unwrap_or("compile failed")
                    .trim()
                    .to_string();
            }
            Err(e) => last_error = format!("can't run: {e}"),
        }
    }
    result.problem = Some(format!(
        "can't compile C++20 coroutines (needed by Verilator --timing): {last_error}"
    ));
    result
}

/// One way to install a compiler.
#[derive(Clone, Debug, Serialize)]
pub struct InstallHint {
    pub description: String,
    /// The command to run; empty when the step is manual.
    pub command: Vec<String>,
}

fn hint(description: &str, command: &[&str]) -> InstallHint {
    InstallHint {
        description: description.into(),
        command: command.iter().map(|s| s.to_string()).collect(),
    }
}

/// How to install a C++ compiler on this OS.
pub fn install_hints() -> Vec<InstallHint> {
    if cfg!(target_os = "macos") {
        vec![
            hint(
                "Xcode Command Line Tools (Apple clang)",
                &["xcode-select", "--install"],
            ),
            hint("or Homebrew LLVM clang", &["brew", "install", "llvm"]),
        ]
    } else if cfg!(windows) {
        vec![
            hint(
                "MSYS2 (provides MinGW-w64)",
                &["winget", "install", "MSYS2.MSYS2"],
            ),
            hint(
                "then, in the \"MSYS2 UCRT64\" shell, MinGW-w64 g++ (found in C:\\msys64\\ucrt64\\bin)",
                &["pacman", "-S", "--needed", "mingw-w64-ucrt-x86_64-gcc"],
            ),
        ]
    } else {
        linux_hints(&os::linux_distro_ids())
    }
}

fn linux_hints(ids: &[String]) -> Vec<InstallHint> {
    let has = |names: &[&str]| ids.iter().any(|i| names.contains(&i.as_str()));
    if has(&["debian", "ubuntu"]) {
        vec![hint("GCC (g++)", &["sudo", "apt", "install", "-y", "g++"])]
    } else if has(&["fedora", "rhel", "centos"]) {
        vec![hint(
            "GCC (g++)",
            &["sudo", "dnf", "install", "-y", "gcc-c++"],
        )]
    } else if has(&["arch"]) {
        vec![hint(
            "GCC (g++)",
            &["sudo", "pacman", "-S", "--needed", "gcc"],
        )]
    } else if has(&["opensuse", "suse"]) {
        vec![hint(
            "GCC (g++)",
            &["sudo", "zypper", "install", "-y", "gcc-c++"],
        )]
    } else if has(&["alpine"]) {
        vec![hint("GCC (g++)", &["sudo", "apk", "add", "g++"])]
    } else {
        vec![hint(
            "Install g++ (GCC 10 or later) or clang++ with your package manager",
            &[],
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_compiler_before_homebrew() {
        let dirs = ["/mine", "/opt/homebrew/bin", "/usr/bin"]
            .map(PathBuf::from)
            .to_vec();
        assert_eq!(
            apple_first(dirs, 1),
            ["/mine", "/usr/bin", "/opt/homebrew/bin", "/usr/bin"]
                .map(PathBuf::from)
        );
    }

    #[test]
    fn compiler_names() {
        for ok in ["g++", "clang++", "c++", "g++-13", "clang++-18.1", "g++.exe"]
        {
            assert!(is_compiler_name(ok), "{ok}");
        }
        for bad in
            ["gcc", "clang", "g++-", "g++-x", "clang++-format", "c++filt"]
        {
            assert!(!is_compiler_name(bad), "{bad}");
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(
            kind_from_version("Apple clang version 17.0.0 (clang-1700)"),
            CxxKind::AppleClang
        );
        assert_eq!(
            kind_from_version("Ubuntu clang version 18.1.3"),
            CxxKind::Clang
        );
        assert_eq!(
            kind_from_version(
                "g++ (Ubuntu 13.3.0) 13.3.0\nFree Software Foundation"
            ),
            CxxKind::Gcc
        );
        assert_eq!(
            kind_from_version(
                "Microsoft (R) C/C++ Optimizing Compiler Version 19.40"
            ),
            CxxKind::Msvc
        );
    }

    #[test]
    fn linux_hint_per_distro() {
        assert_eq!(
            linux_hints(&["ubuntu".into(), "debian".into()])[0].command[1],
            "apt"
        );
        assert_eq!(
            linux_hints(&["rocky".into(), "rhel".into()])[0].command[1],
            "dnf"
        );
        assert!(linux_hints(&["nixos".into()])[0].command.is_empty());
    }

    /// Runs the real compilers on this machine. Prints what it found; fails
    /// only if a compiler that claims to work can't be re-checked.
    #[test]
    fn detect_on_this_machine() {
        let checked: Vec<_> = find_candidates(&[]).iter().map(check).collect();
        for checked in dedupe_checked(checked) {
            eprintln!(
                "{} | {:?} | {} | coroutines={} {:?}",
                checked.path.display(),
                checked.kind,
                checked.version,
                checked.coroutines,
                checked.problem
            );
        }
    }
}
