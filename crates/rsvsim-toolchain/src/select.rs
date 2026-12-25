//! Pick the tools for a build: an explicit choice first, then `.rsvsimrc`
//! (what `rsvsim setup` saved), then detection. Shared by the CLI and the
//! Marlin runtime (`rsvsim-verilator`).

use std::{path::PathBuf, process::Command};

use crate::{
    cxx::{self, Candidate, Compiler, CxxKind},
    driver::VerilatorBin,
    os,
    rc::{Config, Value},
    verilator,
};

/// A bare name (`g++-13`) is looked up on PATH (plus `extra_dirs`); anything
/// else is taken as a path.
pub fn resolve_program(p: &str, extra_dirs: &[PathBuf]) -> PathBuf {
    let path = PathBuf::from(p);
    if path.components().count() == 1 {
        os::find_in(p, &os::search_dirs(extra_dirs)).unwrap_or(path)
    } else {
        path
    }
}

/// The tools for one build.
pub struct Tools {
    pub compiler: Compiler,
    pub verilator: VerilatorBin,
    /// e.g. "no compiler saved; detected /usr/bin/clang++".
    pub notes: Vec<String>,
}

pub fn extra_dirs(config: &Config) -> Vec<PathBuf> {
    config
        .get_list("env.path_prepend")
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

fn kind_from_rc(name: &str) -> Option<CxxKind> {
    [
        CxxKind::AppleClang,
        CxxKind::Clang,
        CxxKind::Gcc,
        CxxKind::Msvc,
    ]
    .into_iter()
    .find(|k| k.rc_name() == Some(name))
}

/// The first line of `--version`, the way `cxx::check` records it.
fn version_line(path: &std::path::Path) -> Option<String> {
    let out = Command::new(path).arg("--version").output().ok()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

/// The C++ compiler: `--cxx`, else `tools.cxx` (trusting `setup`'s saved
/// check while the version is unchanged), else the first that works.
pub fn compiler(
    config: &Config,
    cxx_arg: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Compiler, String> {
    let dirs = extra_dirs(config);
    let msvc = config.get_str("tools.cxx_kind") == Some("msvc");
    let vcvars = if msvc {
        config.get_str("msvc.vcvars").map(PathBuf::from)
    } else {
        None
    };
    let configured = cxx_arg.or_else(|| config.get_str("tools.cxx"));
    if let Some(p) = configured {
        let path = resolve_program(p, &dirs);
        if cxx_arg.is_none()
            && !msvc
            && let Some(saved) = config.get_str("checked.cxx_version")
            && let Some(Value::Bool(coroutines)) =
                config.get("checked.cxx_coroutines")
            && version_line(&path).as_deref() == Some(saved)
        {
            return Ok(Compiler {
                kind: config
                    .get_str("tools.cxx_kind")
                    .and_then(kind_from_rc)
                    .unwrap_or_else(|| cxx::kind_from_version(saved)),
                path,
                version: saved.to_string(),
                coroutines: *coroutines,
                coroutine_flags: config.get_list("checked.cxx_coroutine_flags"),
                vcvars,
                problem: None,
            });
        }
        let c = cxx::check(&Candidate { path, vcvars });
        return match &c.problem {
            None => Ok(c),
            Some(p) => Err(format!(
                "C++ compiler {} can't be used: {p}\nRun `rsvsim setup` to choose another.",
                c.path.display()
            )),
        };
    }
    let found = cxx::find_candidates(&dirs)
        .iter()
        .map(cxx::check)
        .find(Compiler::usable)
        .ok_or(
            "no working C++ compiler found; run `rsvsim setup` (it shows how to install one)",
        )?;
    notes.push(format!(
        "no compiler saved in .rsvsimrc; using {} (run `rsvsim setup` to choose and save one)",
        found.path.display()
    ));
    Ok(found)
}

/// `verilator_bin` and its root: `explicit` (a path or a name on PATH), else
/// `tools.verilator`, else detection. The Perl `verilator` wrapper is never
/// run: its `verilator_bin` is used instead.
pub fn verilator(
    config: &Config,
    explicit: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<VerilatorBin, String> {
    let dirs = extra_dirs(config);
    let root = config.get_str("tools.verilator_root").map(PathBuf::from);
    let configured = explicit
        .or_else(|| config.get_str("tools.verilator"))
        .map(|p| resolve_program(p, &dirs));
    let checked = match &configured {
        Some(p) => verilator::check(p),
        None => {
            let candidates =
                verilator::find_candidates(None, &dirs, root.as_deref());
            let found = candidates
                .iter()
                .map(|p| verilator::check(p))
                .find(|v| v.usable())
                .ok_or(
                    "Verilator not found; run `rsvsim doctor` for how to install it",
                )?;
            notes.push(format!(
                "no Verilator saved in .rsvsimrc; using {}",
                found.path.display()
            ));
            found
        }
    };
    let mut bin =
        VerilatorBin::from_checked(&checked).map_err(|e| e.to_string())?;
    if let Some(r) = root {
        bin.root = r;
    }
    Ok(bin)
}

/// Both tools; `cxx_arg` is an explicit compiler choice.
pub fn find(config: &Config, cxx_arg: Option<&str>) -> Result<Tools, String> {
    let mut notes = Vec::new();
    let compiler = compiler(config, cxx_arg, &mut notes)?;
    let verilator = verilator(config, None, &mut notes)?;
    Ok(Tools {
        compiler,
        verilator,
        notes,
    })
}
