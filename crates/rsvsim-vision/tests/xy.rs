//! The DC/AC sweep view of `rsvsim-vision` through `--check` (no display):
//! which analysis opens, no panels until signals are picked, specs, and values at the cursors.

use std::{fs, path::Path, process::Command};

fn vision(args: &[&str], dir: &Path) -> (bool, serde_json::Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rsvsim-vision"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run rsvsim-vision");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    (
        out.status.success(),
        serde_json::from_str(&stdout).unwrap_or(serde_json::Value::Null),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// An RC low pass, v(out) = 1/(1+jf/10k), at 1k, 10k, 100k, 1MEG.
const AC: &str = "Title: * lp\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 3\n\
    No. Points: 4\nVariables:\n\t0\tfrequency\tfrequency grid=3\n\t1\tv(in)\tvoltage\n\
    \t2\tv(out)\tvoltage\nValues:\n\
    0\t1e3,0\n\t1,0\n\t0.990099,-0.0990099\n\
    1\t1e4,0\n\t1,0\n\t0.5,-0.5\n\
    2\t1e5,0\n\t1,0\n\t0.00990099,-0.0990099\n\
    3\t1e6,0\n\t1,0\n\t0.000099990001,-0.0099990001\n";

/// `.dc v1 0 2 1 v2 1 2 1`: i(vs) = -v1*v2/1k, plus a flat leakage current.
fn dc() -> String {
    let mut s = String::from(
        "Title: dc\nPlotname: DC transfer characteristic\nFlags: real\nNo. Variables: 5\n\
         No. Points: 6\nVariables:\n\t0\tv(v-sweep)\tvoltage\n\t1\tv(a)\tvoltage\n\
         \t2\tv(g)\tvoltage\n\t3\tvs#branch\tcurrent\n\t4\tvb#branch\tcurrent\nValues:\n",
    );
    let mut i = 0;
    for v2 in [1.0, 2.0] {
        for v1 in [0.0, 1.0, 2.0] {
            let leak = 1e-12 * (1.0 + v1);
            s += &format!(
                "{i}\t{v1}\n\t{v1}\n\t{v2}\n\t{}\n\t{leak}\n",
                -v1 * v2 / 1000.0
            );
            i += 1;
        }
    }
    s
}

#[test]
fn ac_opens_as_a_bode_view() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("ac.raw"), AC).unwrap();
    // nothing is plotted until the user picks signals
    let (ok, v, err) = vision(&["ac.raw", "--check"], d.path());
    assert!(ok, "{err}");
    assert_eq!(v["panels"], serde_json::json!([]));
    // the output voltage as dB and phase, on a log axis
    let (ok, v, err) = vision(
        &[
            "ac.raw",
            "--add",
            "v(out)",
            "--add",
            "v(out):phase",
            "--cursors",
            "10k,100k",
            "--check",
        ],
        d.path(),
    );
    assert!(ok, "{err}");
    assert_eq!(v["analysis"], "AC Analysis");
    assert_eq!(v["log_x"], true);
    assert_eq!(v["x_unit"], "Hz");
    let specs: Vec<&str> = v["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["spec"].as_str().unwrap())
        .collect();
    assert_eq!(specs, ["v(out)", "v(out):phase"]);
    let db = v["panels"][0]["at_a"][0].as_f64().unwrap();
    assert!((db + 3.0103).abs() < 1e-3, "{db}");
    let ph = v["panels"][1]["at_a"][0].as_f64().unwrap();
    assert!((ph + 45.0).abs() < 1e-3, "{ph}");
    let ph_b = v["panels"][1]["at_b"][0].as_f64().unwrap();
    assert!((ph_b + 84.29).abs() < 0.01, "{ph_b}");

    // ngspice-style specs and an x value between points (log interpolation)
    let (ok, v, err) = vision(
        &[
            "ac.raw",
            "--add",
            "vm(out)",
            "--add",
            "vr(out)",
            "--cursors",
            "1k",
            "--check",
        ],
        d.path(),
    );
    assert!(ok, "{err}");
    assert_eq!(v["panels"][0]["unit"], "V");
    assert!(
        (v["panels"][1]["at_a"][0].as_f64().unwrap() - 0.990099).abs() < 1e-9
    );

    // errors
    let (ok, _, err) =
        vision(&["ac.raw", "--add", "v(nope)", "--check"], d.path());
    assert!(!ok && err.contains("no vector `v(nope)`"), "{err}");
    let (ok, _, err) =
        vision(&["ac.raw", "--cursors", "soon", "--check"], d.path());
    assert!(!ok && err.contains("--cursors"), "{err}");
    let (ok, _, err) =
        vision(&["ac.raw", "--analysis", "tran", "--check"], d.path());
    assert!(!ok && err.contains("no `tran` analysis"), "{err}");
}

#[test]
fn dc_families() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("dc.raw"), dc()).unwrap();
    let (ok, v, err) = vision(
        &["dc.raw", "--add", "i(vs)", "--cursors", "1,2", "--check"],
        d.path(),
    );
    assert!(ok, "{err}");
    assert_eq!(v["log_x"], false);
    let panels = v["panels"].as_array().unwrap();
    assert_eq!(panels.len(), 1, "{v}");
    assert_eq!(panels[0]["spec"], "i(vs)");
    assert_eq!(
        panels[0]["curves"],
        serde_json::json!(["v(g)=1 V", "v(g)=2 V"])
    );
    assert_eq!(panels[0]["at_a"], serde_json::json!([-0.001, -0.002]));
    // the sweep's end point reads, even past a rounding error
    assert_eq!(panels[0]["at_b"], serde_json::json!([-0.002, -0.004]));

    let (ok, v, err) =
        vision(&["dc.raw", "--add", "i(vb)", "--check"], d.path());
    assert!(ok, "{err}");
    assert_eq!(v["panels"][0]["spec"], "i(vb)");
    let (ok, _, err) =
        vision(&["dc.raw", "--add", "i(vs):phase", "--check"], d.path());
    assert!(!ok && err.contains("real values only"), "{err}");
}

#[test]
fn transient_raw_and_other_files_keep_the_time_view() {
    let d = tempfile::tempdir().unwrap();
    let tran = "Title: t\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\n\
                No. Points: 2\nVariables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\nValues:\n\
                0\t0\n\t0\n1\t1e-6\n\t1\n";
    // a file with a transient and an AC analysis opens the transient one
    fs::write(d.path().join("both.raw"), format!("{tran}{AC}")).unwrap();
    let (ok, v, err) = vision(&["both.raw", "--check"], d.path());
    assert!(ok, "{err}");
    assert!(v.get("lanes").is_some(), "time view expected: {v}");
    let (ok, v, err) =
        vision(&["both.raw", "--analysis", "ac", "--check"], d.path());
    assert!(ok, "{err}");
    assert_eq!(v["analysis"], "AC Analysis");
    // --analysis only means something for raw files
    fs::write(d.path().join("s.csv"), "time_us,v\n0,0\n1,1\n").unwrap();
    let (ok, _, err) =
        vision(&["s.csv", "--analysis", "ac", "--check"], d.path());
    assert!(
        !ok && err.contains("--analysis is for ngspice .raw files"),
        "{err}"
    );
}

/// `--export` of the sweep view: a vector PDF with the panel titles as text.
#[test]
fn ac_exports_as_pdf() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("ac.raw"), AC).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rsvsim-vision"))
        .args(["ac.raw", "--export", "bode.pdf"])
        .current_dir(d.path())
        .output()
        .expect("run rsvsim-vision");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pdf = fs::read(d.path().join("bode.pdf")).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/BaseFont /Helvetica"));
    assert!(
        text.contains("(v\\(out\\) magnitude \\(dB\\)) Tj"),
        "{text}"
    );
}

/// The sweep view's export draws the cursors in every panel; on a log axis
/// the header gives their ratio.
#[test]
fn ac_export_shows_cursors() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("ac.raw"), AC).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rsvsim-vision"))
        .args(["ac.raw", "--cursors", "10k,100k", "--export", "c.svg"])
        .current_dir(d.path())
        .output()
        .expect("run rsvsim-vision");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let svg = fs::read_to_string(d.path().join("c.svg")).unwrap();
    // magnitude and phase panels, two cursors each
    assert_eq!(svg.matches("class=\"cursor\"").count(), 4, "{svg}");
    assert!(svg.contains("B/A = 10"), "{svg}");
}

#[test]
fn an_analysis_is_picked_by_number() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("m.raw"), format!("{AC}{}", dc())).unwrap();
    for (n, name) in [("1", "AC Analysis"), ("2", "DC transfer characteristic")]
    {
        let (ok, v, err) =
            vision(&["m.raw", "--analysis", n, "--check"], d.path());
        assert!(ok, "{err}");
        assert_eq!(v["analysis"], name);
    }
    let (ok, _, err) =
        vision(&["m.raw", "--analysis", "3", "--check"], d.path());
    assert!(!ok && err.contains("found"), "{err}");
}
