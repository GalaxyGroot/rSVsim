//! Find Verilator (the same way as the C++ compiler) and read its version.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use serde::Serialize;

use crate::{cxx::InstallHint, os};

/// The oldest Verilator rSVsim supports: the first with `--make json`, which
/// the build driver reads. (Marlin 0.21.1 alone would take 5.025.)
pub const MINIMUM_VERSION: (u32, u32) = (5, 36);

/// A Verilator found on this computer.
#[derive(Clone, Debug, Serialize)]
pub struct Verilator {
    pub path: PathBuf,
    /// For example `5.054`.
    pub version: Option<String>,
    /// The first line of `--version`.
    pub version_line: String,
    /// `VERILATOR_ROOT`, from `--getenv VERILATOR_ROOT`.
    pub root: Option<PathBuf>,
    /// True for the Perl `verilator` wrapper rather than `verilator_bin`.
    pub is_perl_wrapper: bool,
    pub problem: Option<String>,
}

impl Verilator {
    pub fn usable(&self) -> bool {
        self.problem.is_none()
    }
}

/// Parse `Verilator 5.054 2026-11-01 rev ...` into `(5, 54)`.
pub fn parse_version(line: &str) -> Option<(u32, u32)> {
    let rest = line.trim().strip_prefix("Verilator ")?;
    let v = rest.split_whitespace().next()?;
    let (major, minor) = v.split_once('.')?;
    let minor: String =
        minor.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Where `rsvsim setup --install` puts a Verilator it builds itself.
pub fn own_prefix() -> Option<PathBuf> {
    Some(os::home_dir()?.join(".local/opt/verilator"))
}

/// Candidate executables: `tools.verilator` from the config first, then
/// `verilator_bin` and `verilator` on PATH and in the usual folders.
pub fn find_candidates(
    configured: Option<&Path>,
    extra_dirs: &[PathBuf],
    verilator_root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = configured {
        out.push(p.to_path_buf());
    }
    let mut dirs = Vec::new();
    if let Some(root) = verilator_root {
        dirs.push(root.join("bin"));
    }
    dirs.extend(os::search_dirs(extra_dirs));
    if cfg!(target_os = "macos") {
        dirs.push("/opt/homebrew/bin".into());
        dirs.push("/usr/local/bin".into());
    }
    dirs.extend(own_prefix().map(|p| p.join("bin")));
    if cfg!(windows) {
        for d in [r"C:\msys64\ucrt64\bin", r"C:\msys64\mingw64\bin"] {
            dirs.push(d.into());
        }
    }
    for name in ["verilator_bin", "verilator"] {
        for d in &dirs {
            let p = d.join(os::exe_name(name));
            if os::is_executable(&p) && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Check one Verilator executable.
pub fn check(path: &Path) -> Verilator {
    let is_perl_wrapper = path.file_name().is_some_and(|n| {
        n.to_string_lossy().starts_with("verilator")
            && !n.to_string_lossy().contains("_bin")
    });
    let mut v = Verilator {
        path: path.to_path_buf(),
        version: None,
        version_line: String::new(),
        root: None,
        is_perl_wrapper,
        problem: None,
    };
    let out = match Command::new(path).arg("--version").output() {
        Ok(o) => o,
        Err(e) => {
            v.problem = Some(format!("can't run: {e}"));
            return v;
        }
    };
    v.version_line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    match parse_version(&v.version_line) {
        Some((major, minor)) => {
            v.version = Some(format!("{major}.{minor:03}"));
            if (major, minor) < MINIMUM_VERSION {
                v.problem = Some(format!(
                    "Verilator {major}.{minor:03} is too old; rSVsim needs {}.{:03} or later",
                    MINIMUM_VERSION.0, MINIMUM_VERSION.1
                ));
            }
        }
        None => {
            v.problem = Some(format!(
                "unexpected --version output: {:?}",
                v.version_line
            ))
        }
    }
    if let Ok(o) = Command::new(path)
        .args(["--getenv", "VERILATOR_ROOT"])
        .output()
    {
        let root = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if o.status.success() && !root.is_empty() {
            v.root = Some(PathBuf::from(root));
        }
    }
    v
}

/// How to install Verilator on this OS.
pub fn install_hints() -> Vec<InstallHint> {
    let h = |d: &str, c: &[&str]| InstallHint {
        description: d.into(),
        command: c.iter().map(|s| s.to_string()).collect(),
    };
    let mut hints = vec![h(
        "rSVsim installs it for you",
        &["rsvsim", "setup", "--install"],
    )];
    hints.extend(if cfg!(target_os = "macos") {
        vec![h("Homebrew", &["brew", "install", "verilator"])]
    } else if cfg!(windows) {
        vec![
            h(
                "MSYS2's package, in the \"MSYS2 UCRT64\" shell (rSVsim needs 5.036 or newer; `rsvsim doctor` checks)",
                &[
                    "pacman",
                    "-S",
                    "--needed",
                    "mingw-w64-ucrt-x86_64-verilator",
                    // for FST traces
                    "mingw-w64-ucrt-x86_64-lz4",
                ],
            ),
            h("otherwise use `--backend docker`", &[]),
        ]
    } else {
        vec![
            h(
                "Your distribution's package, if it is 5.036 or newer (Ubuntu 26.04 and Debian 13 ship 5.032: too old)",
                &["sudo", "apt", "install", "-y", "verilator"],
            ),
            h(
                "otherwise use `--backend docker`, or build from source (see verilator.org)",
                &[],
            ),
        ]
    });
    hints
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(
            parse_version("Verilator 5.054 2026-11-01 rev v5.054"),
            Some((5, 54))
        );
        assert_eq!(parse_version("Verilator 5.025"), Some((5, 25)));
        assert_eq!(parse_version("Verilator 6.000 devel"), Some((6, 0)));
        assert_eq!(parse_version("verilator 5.0"), None);
        assert!((5, 32) < MINIMUM_VERSION);
        assert!((6, 0) > MINIMUM_VERSION);
    }
}
