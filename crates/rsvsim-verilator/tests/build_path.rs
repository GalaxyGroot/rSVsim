// rSVsim test (not from Marlin): the runtime builds through rSVsim's driver,
// and an edit to an `include`d file triggers a rebuild (Marlin only looked at
// the source files and the obj_dir folder's time). Needs Verilator; skipped
// without it unless RSVSIM_REQUIRE_VERILATOR=1.

use std::{fs, process::Command, time::Duration};

use rsvsim_verilator::{
    AsDynamicVerilatedModel, PortDirection, VerilatedModelConfig,
    VerilatorRuntime, VerilatorRuntimeOptions, dynamic::VerilatorValue,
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

fn output_for(dir: &std::path::Path, input: u8) -> u8 {
    let top = dir.join("top.sv");
    let runtime = VerilatorRuntime::new2(
        dir.join("artifacts"),
        &[&top],
        &[dir],
        [],
        VerilatorRuntimeOptions::default(),
    )
    .unwrap();
    let mut model = runtime
        .create_dyn_model(
            "top",
            top.to_str().unwrap(),
            &[
                ("a", 7, 0, PortDirection::Input),
                ("y", 7, 0, PortDirection::Output),
            ],
            VerilatedModelConfig::default(),
        )
        .unwrap();
    model.pin("a", input).unwrap();
    model.eval();
    match model.read("y").unwrap() {
        VerilatorValue::CData(v) => v,
        other => panic!("unexpected value {other:?}"),
    }
}

#[test]
fn include_change_rebuilds_the_model() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    fs::write(dir.join("k.svh"), "localparam logic [7:0] K = 8'd3;\n").unwrap();
    fs::write(
        dir.join("top.sv"),
        "module top(input logic [7:0] a, output logic [7:0] y);\n  `include \"k.svh\"\n  assign y = a + K;\nendmodule\n",
    )
    .unwrap();
    assert_eq!(output_for(dir, 1), 4);

    std::thread::sleep(Duration::from_millis(50));
    fs::write(dir.join("k.svh"), "localparam logic [7:0] K = 8'd5;\n").unwrap();
    assert_eq!(output_for(dir, 1), 6, "the include edit was not picked up");

    let lib = fs::read_dir(dir.join("artifacts"))
        .unwrap()
        .flatten()
        .find(|e| e.path().is_dir())
        .unwrap()
        .path()
        .join("obj_dir");
    assert!(
        lib.join("rsvsim-obj").is_dir(),
        "not built by the rSVsim driver"
    );
}
