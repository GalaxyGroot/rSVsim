//! P7 acceptance (Rust-test mode): step a dynamic model by clock cycles,
//! break on a port condition, watch, set/print ports, step back. Needs
//! Verilator; skipped without it unless RSVSIM_REQUIRE_VERILATOR=1.

use std::{path::Path, process::Command};

use rsvsim_debug::ModelDebugger;
use rsvsim_verilator::{
    PortDirection, VerilatedModelConfig, VerilatorRuntime,
    VerilatorRuntimeOptions,
};

fn have_verilator() -> bool {
    let found = [
        "verilator_bin",
        "/opt/homebrew/bin/verilator_bin",
        "/usr/local/bin/verilator_bin",
    ]
    .iter()
    .any(|v| {
        Command::new(v)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    if !found {
        assert!(
            std::env::var_os("RSVSIM_REQUIRE_VERILATOR").is_none(),
            "Verilator not found (RSVSIM_REQUIRE_VERILATOR is set)"
        );
        eprintln!("skipped: Verilator not found");
    }
    found
}

const PORTS: [(&str, usize, usize, PortDirection); 7] = [
    ("clk", 0, 0, PortDirection::Input),
    ("rst", 0, 0, PortDirection::Input),
    ("en", 0, 0, PortDirection::Input),
    ("load", 0, 0, PortDirection::Input),
    ("d", 7, 0, PortDirection::Input),
    ("q", 7, 0, PortDirection::Output),
    ("done", 0, 0, PortDirection::Output),
];

#[test]
fn model_debugger_steps_breaks_and_goes_back() {
    if !have_verilator() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let runtime = VerilatorRuntime::new2(
        dir.path().join("artifacts"),
        &["tests/data/acc.sv"],
        &[] as &[&Path],
        [],
        VerilatorRuntimeOptions::default(),
    )
    .unwrap();
    let make = || {
        runtime
            .create_dyn_model(
                "acc",
                "tests/data/acc.sv",
                &PORTS,
                VerilatedModelConfig::default(),
            )
            .map_err(|e| e.to_string())
    };
    let mut dbg = ModelDebugger::new(make, &PORTS).unwrap().clock("clk");
    let out = dbg.run_script(
        "set rst 1\ntick\nset rst 0\nset en 1\nb done\nw q\ntick 3\nd 2\n\
         tick 100\np q done en\nback 4\np q\nset load 1\nset d 0x40\ntick\np q\n\
         set q 1\np nope\nback 2\np q\ninfo\n",
    );
    for want in [
        "at cycle 1",
        "watch 2: q 8'h0 (0) -> 8'h1 (1) at cycle 2",
        "breakpoint 1 (`done`) at cycle 11",
        "q = 8'ha (10)\ndone = 1\nen = 1",
        "back at cycle 7",
        "q = 8'h6 (6)",
        "q = 8'h40 (64)",
        "error: q is an output; only inputs can be set",
        "error: no port `nope`",
        // back 2 from cycle 8 replays to cycle 6, before load
        "back at cycle 6",
        "q = 8'h5 (5)",
        "1  break  done",
    ] {
        assert!(out.contains(want), "missing `{want}` in:\n{out}");
    }
    assert_eq!(dbg.cycle(), 6);
}
