//! P1c "done when": Verilator's `make_hello_binary` example builds and runs
//! with no make and no Perl on PATH.
//!
//! The tools are found first; then PATH is set, for the whole build, to one
//! folder with links to every program on the normal PATH *except* make, Perl
//! and the `verilator` Perl wrapper. (An empty PATH is too strict: GCC runs
//! `as` by name, and Xcode's `as` is a shell script that needs `dirname`.)
//! On Windows the plain empty PATH is used. This file holds a single test, so
//! changing the process environment can't race with other tests.

mod common;

use std::fs;

use common::{data, exe_request, run, tools};
use rsvsim_toolchain::driver;

#[test]
fn hello_builds_without_make_or_perl_on_path() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path_dir = dir.path().join("path");
    fs::create_dir(&path_dir).unwrap();
    #[cfg_attr(not(unix), allow(unused_variables))]
    let old_path = std::env::var_os("PATH").unwrap_or_default();
    #[cfg_attr(not(unix), allow(unused_variables))]
    let banned = |name: &str| {
        name.contains("make") || name.starts_with("perl") || name == "verilator"
    };
    #[cfg(unix)]
    for d in std::env::split_paths(&old_path) {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name();
            let link = path_dir.join(&name);
            if !banned(&name.to_string_lossy()) && !link.exists() {
                let _ = std::os::unix::fs::symlink(e.path(), link);
            }
        }
    }
    for name in ["make", "gmake", "perl", "verilator"] {
        assert!(!path_dir.join(name).exists(), "{name} is on PATH");
    }
    let src = dir.path().join("top.v");
    fs::copy(data("hello_top.v"), &src).unwrap();
    let req = exe_request(t, dir.path(), vec![src], "top");

    // SAFETY: the only test in this binary; no other threads read the
    // environment while it is changed.
    unsafe { std::env::set_var("PATH", &path_dir) };
    let result = driver::build(&req, &|_| {});
    let (ok, out) = match &result {
        Ok(r) => run(&r.output),
        Err(_) => (false, String::new()),
    };

    let r = result.unwrap_or_else(|e| panic!("build failed: {e}"));
    assert!(r.linked);
    assert!(ok && out.contains("Hello World!"), "{out}");
}
