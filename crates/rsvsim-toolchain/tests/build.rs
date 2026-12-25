//! Build-driver tests with the real Verilator and C++ compiler (P1c).

mod common;

use std::fs;

use common::{data, exe_request, run, sv, tools};
use rsvsim_toolchain::driver::{self, BuildError, Output};

fn quiet(_: &driver::Event) {}

#[test]
fn hello_example_builds_runs_and_rebuilds_only_when_needed() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("top.v");
    fs::copy(data("hello_top.v"), &src).unwrap();
    let req = exe_request(t, dir.path(), vec![src.clone()], "top");

    let r = driver::build(&req, &quiet).unwrap();
    assert!(r.compiled >= 5, "compiled {}", r.compiled);
    assert_eq!(r.up_to_date, 0);
    assert!(r.linked);
    let (ok, out) = run(&r.output);
    assert!(ok, "{out}");
    assert!(out.contains("Hello World!"), "{out}");

    // Nothing changed: nothing is compiled or linked again.
    let r = driver::build(&req, &quiet).unwrap();
    assert_eq!(r.compiled, 0, "second build recompiled");
    assert!(!r.linked);

    // Change the design: only Verilator's output is recompiled, not the
    // runtime library.
    let text = fs::read_to_string(&src)
        .unwrap()
        .replace("Hello World!", "Hello again!");
    fs::write(&src, text).unwrap();
    let r = driver::build(&req, &quiet).unwrap();
    assert!(r.compiled > 0 && r.up_to_date > 0, "{r:?}");
    assert!(r.linked);
    let (ok, out) = run(&r.output);
    assert!(ok && out.contains("Hello again!"), "{out}");
}

#[test]
fn an_edit_that_keeps_the_size_is_noticed() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let inc = dir.path().join("k.svh");
    let src = dir.path().join("top.sv");
    fs::write(&inc, "localparam int K = 3;\n").unwrap();
    fs::write(
        &src,
        "module top;\n  `include \"k.svh\"\n  initial begin $display(\"K=%0d\", K); $finish; end\nendmodule\n",
    )
    .unwrap();
    let mut req = exe_request(t, dir.path(), vec![src], "top");
    req.verilator_args = vec![format!("-I{}", dir.path().display())];
    let r = driver::build(&req, &quiet).unwrap();
    assert!(run(&r.output).1.contains("K=3"));
    fs::write(&inc, "localparam int K = 5;\n").unwrap();
    let r = driver::build(&req, &quiet).unwrap();
    let out = run(&r.output).1;
    assert!(out.contains("K=5"), "{out}");
}

#[test]
fn timing_testbench_passes() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let req =
        exe_request(t, dir.path(), vec![sv("hello_timing.sv")], "hello_timing");
    let r = driver::build(&req, &quiet).unwrap();
    assert!(r.json.options.use_timing);
    let (ok, out) = run(&r.output);
    assert!(ok, "{out}");
    assert!(out.contains("ticks=10") && out.contains("PASS"), "{out}");
}

#[test]
fn shared_library_for_rust_test_mode() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join(driver::shared_lib_name("Vcounter"));
    let mut req = exe_request(t, dir.path(), vec![sv("counter.sv")], "counter");
    req.main = false;
    req.timing = false;
    req.output = Output::SharedLib(lib.clone());
    let r = driver::build(&req, &quiet).unwrap();
    assert!(!r.json.options.use_timing);
    assert!(lib.is_file(), "{} missing", lib.display());
}

#[test]
fn fst_tracing_links() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut req =
        exe_request(t, dir.path(), vec![sv("hello_timing.sv")], "hello_timing");
    req.verilator_args = vec!["--trace-fst".into()];
    let r = driver::build(&req, &quiet).unwrap();
    assert!(r.json.options.trace_fst);
    let (ok, out) = run(&r.output);
    assert!(ok && out.contains("PASS"), "{out}");
}

#[test]
fn verilator_errors_are_reported() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("bad.sv");
    fs::write(
        &src,
        "module bad;\n  initial begin\n    x = ;\n  end\nendmodule\n",
    )
    .unwrap();
    let req = exe_request(t, dir.path(), vec![src], "bad");
    match driver::build(&req, &quiet) {
        Err(BuildError::Verilator { output, .. }) => {
            assert!(output.contains("%Error"), "{output}");
            assert!(output.contains("bad.sv:3"), "{output}");
        }
        other => panic!("expected a Verilator error, got {other:?}"),
    }
}

#[test]
fn cxx_errors_name_the_file() {
    let Some(t) = tools() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("top.v");
    fs::copy(data("hello_top.v"), &src).unwrap();
    let bad = dir.path().join("broken.cpp");
    fs::write(&bad, "int f() { return missing_name; }\n").unwrap();
    let mut req = exe_request(t, dir.path(), vec![src], "top");
    req.extra_cxx.push(bad.clone());
    match driver::build(&req, &quiet) {
        Err(BuildError::Compile { source, output, .. }) => {
            assert_eq!(source, bad);
            assert!(output.contains("missing_name"), "{output}");
        }
        other => panic!("expected a compile error, got {other:?}"),
    }
}
