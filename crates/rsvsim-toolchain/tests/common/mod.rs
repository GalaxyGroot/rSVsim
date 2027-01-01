//! Shared helpers for the build-driver tests. They need a real Verilator and
//! C++ compiler; without them the tests are skipped (printed), unless
//! `RSVSIM_REQUIRE_VERILATOR=1` is set (CI), which makes that a failure.
//! `RSVSIM_TEST_CXX=<path>` picks the C++ compiler.

#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use rsvsim_toolchain::{
    cxx::{self, Compiler},
    driver::{BuildRequest, Output, VerilatorBin},
    verilator,
};

pub struct Tools {
    pub verilator: VerilatorBin,
    pub compiler: Compiler,
}

fn find() -> Result<Tools, String> {
    let v = verilator::find_candidates(None, &[], None)
        .iter()
        .map(|p| verilator::check(p))
        .find(|v| v.usable())
        .ok_or("no usable Verilator found")?;
    let verilator =
        VerilatorBin::from_checked(&v).map_err(|e| e.to_string())?;
    // RSVSIM_TEST_CXX=/path/to/g++ tests another compiler.
    let candidates =
        match std::env::var_os("RSVSIM_TEST_CXX").filter(|p| !p.is_empty()) {
            Some(p) => vec![cxx::Candidate {
                path: p.into(),
                vcvars: None,
            }],
            None => cxx::find_candidates(&[]),
        };
    let compiler = candidates
        .iter()
        .map(cxx::check)
        .find(|c| c.usable() && c.kind != cxx::CxxKind::Msvc)
        .ok_or("no usable clang++/g++ found")?;
    Ok(Tools {
        verilator,
        compiler,
    })
}

/// The tools, found once per test binary; `None` means skip.
pub fn tools() -> Option<&'static Tools> {
    static TOOLS: OnceLock<Result<Tools, String>> = OnceLock::new();
    match TOOLS.get_or_init(find) {
        Ok(t) => Some(t),
        Err(e) => {
            if std::env::var_os("RSVSIM_REQUIRE_VERILATOR").is_some() {
                panic!("{e} (RSVSIM_REQUIRE_VERILATOR is set)");
            }
            eprintln!("skipped: {e}");
            None
        }
    }
}

pub fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

/// `rSVsim/tests/sv/<name>`.
pub fn sv(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/sv")
        .join(name)
}

pub fn exe_request(
    t: &Tools,
    dir: &Path,
    sources: Vec<PathBuf>,
    top: &str,
) -> BuildRequest {
    BuildRequest {
        verilator: t.verilator.clone(),
        compiler: t.compiler.clone(),
        sources,
        top: Some(top.into()),
        verilator_args: Vec::new(),
        mdir: dir.join("obj"),
        output: Output::Exe(
            dir.join(format!("{top}{}", std::env::consts::EXE_SUFFIX)),
        ),
        main: true,
        timing: true,
        extra_cxx: Vec::new(),
        jobs: 0,
        cache: None,
    }
}

pub fn run(exe: &Path) -> (bool, String) {
    let out = std::process::Command::new(exe)
        .output()
        .unwrap_or_else(|e| panic!("can't run {}: {e}", exe.display()));
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}
