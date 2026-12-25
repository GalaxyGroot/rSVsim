//! P3a acceptance: a planted bug is found and shrunk to at most 10 cycles,
//! saved as a regression case, replayed on the next run, and traced. Needs
//! Verilator; skipped without it unless RSVSIM_REQUIRE_VERILATOR=1.

use std::{fs, path::Path, process::Command};

use rsvsim_random::{Cycle, RandomTest, RandomTestError};
use rsvsim_verilator::{VerilatorRuntime, VerilatorRuntimeOptions};
use rsvsim_verilog::prelude::*;

#[verilog(src = "tests/data/acc.sv", name = "acc")]
struct Acc;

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

fn runtime(dir: &Path) -> VerilatorRuntime {
    VerilatorRuntime::new2(
        dir.join("artifacts"),
        &["tests/data/acc.sv"],
        &[] as &[&Path],
        [],
        VerilatorRuntimeOptions::default(),
    )
    .unwrap()
}

/// The specification: load wins, else `en` adds 1 (wrapping at 255).
/// `wrap_at_99` describes the buggy design instead.
fn check(
    wrap_at_99: bool,
) -> impl FnMut(&mut u8, &Acc, &Cycle) -> Result<(), String> {
    move |expected, acc, c| {
        *expected = if c["load"] == 1 {
            c["d"] as u8
        } else if c["en"] == 1 {
            if wrap_at_99 && *expected == 99 {
                0
            } else {
                expected.wrapping_add(1)
            }
        } else {
            *expected
        };
        if acc.q == *expected {
            Ok(())
        } else {
            Err(format!("q is {}, expected {expected}", acc.q))
        }
    }
}

#[test]
fn planted_bug_is_found_shrunk_saved_and_traced() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let rt = runtime(d.path());
    let test = RandomTest::new("acc")
        .clock("clk")
        .reset_high("rst")
        .seed(1)
        .cases(2000)
        .dir(d.path().join("random"));

    let err = test.run::<Acc, u8>(&rt, || 0, check(false)).unwrap_err();
    let RandomTestError::Failed(f) = &err else {
        panic!("{err}");
    };
    println!("{err}");
    assert!(!f.from_regression_file);
    assert!(f.sequence.len() <= 10, "not shrunk: {err}");
    assert_eq!(f.inputs, ["en", "load", "d"]);
    // the last cycle counts up from 99 (en=1, load=0)
    let last = f.sequence.last().unwrap();
    assert_eq!((last[0], last[1]), (1, 0), "{err}");
    assert!(f.message.contains("q is 0, expected 100"), "{err}");

    let saved = f.saved.clone().unwrap();
    let json = fs::read_to_string(&saved).unwrap();
    assert!(json.contains("\"load\""), "{json}");
    let vcd = fs::read_to_string(f.trace.as_ref().unwrap()).unwrap();
    assert!(
        vcd.contains("$enddefinitions") && vcd.contains(" q "),
        "{vcd}"
    );
    let txt = fs::read_to_string(f.text_file.as_ref().unwrap()).unwrap();
    assert!(txt.contains("cycle 0:"), "{txt}");

    // the next run replays the saved case first and stops there
    let err = test.run::<Acc, u8>(&rt, || 0, check(false)).unwrap_err();
    let RandomTestError::Failed(f2) = &err else {
        panic!("{err}");
    };
    assert!(f2.from_regression_file, "{err}");
    assert_eq!(f2.sequence, f.sequence);

    // a check that describes the design passes, saved case included
    let report = test
        .clone()
        .cases(64)
        .run::<Acc, u8>(&rt, || 0, check(true))
        .unwrap();
    assert_eq!((report.cases, report.regressions), (64, 1));
}

#[test]
fn unknown_port_is_a_setup_error() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let rt = runtime(d.path());
    let err = RandomTest::new("acc")
        .clock("clock")
        .dir(d.path().join("random"))
        .run::<Acc, u8>(&rt, || 0, check(false))
        .unwrap_err();
    assert!(
        matches!(&err, RandomTestError::Setup(m) if m.contains("`clock` is not an input port")),
        "{err}"
    );
}

#[test]
fn panics_in_the_check_are_failures_too() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let rt = runtime(d.path());
    let err = RandomTest::new("acc_panic")
        .clock("clk")
        .reset_high("rst")
        .seed(2)
        .trace(false)
        .dir(d.path().join("random"))
        .run::<Acc, ()>(
            &rt,
            || (),
            |_, acc: &Acc, _| {
                assert!(acc.q < 50, "q reached {}", acc.q);
                Ok(())
            },
        )
        .unwrap_err();
    let RandomTestError::Failed(f) = &err else {
        panic!("{err}");
    };
    assert!(f.message.contains("q reached"), "{err}");
    assert!(f.trace.is_none());
}
