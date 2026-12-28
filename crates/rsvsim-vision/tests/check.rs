//! `rsvsim-vision --check` loads files, sessions and signal specs without a
//! window, so it runs in CI (no display needed).

use std::{fs, path::Path, process::Command};

fn vision(args: &[&str], dir: &Path) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rsvsim-vision"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run rsvsim-vision");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const VCD: &str = "$timescale 1ns $end
$scope module tb $end
$var wire 1 ! clk $end
$var wire 4 \" q [3:0] $end
$upscope $end
$enddefinitions $end
#0
0!
b0000 \"
#5
1!
b0001 \"
#10
0!
b0010 \"
#15
1!
";

#[test]
fn check_loads_specs_sessions_and_csv() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("t.vcd"), VCD).unwrap();

    // nothing is plotted until the user picks signals
    let (ok, out, err) = vision(&["t.vcd", "--check"], d.path());
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["signals"], 2);
    assert_eq!(v["end"], "15 ns");
    assert_eq!(v["lanes"].as_array().unwrap().len(), 0);

    // the same signal twice in two styles: two lanes
    let (ok, out, err) = vision(
        &[
            "t.vcd",
            "--add",
            "q",
            "--add",
            "q:analog",
            "--cursors",
            "5ns,10ns",
            "--check",
        ],
        d.path(),
    );
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let styles: Vec<&str> = v["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["style"].as_str().unwrap())
        .collect();
    assert_eq!(styles, ["hex", "analog"]);

    // a session next to the trace is loaded automatically
    fs::write(
        d.path().join("t.vcd.vision.toml"),
        "cursor_a = 5.0\n[[lane]]\nname = \"tb.clk\"\nstyle = \"auto\"\ncolor = 3\n\n\
         [[lane]]\nname = \"tb.gone\"\n",
    )
    .unwrap();
    let (ok, out, err) = vision(&["t.vcd", "--check"], d.path());
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["lanes"].as_array().unwrap().len(), 1);
    assert_eq!(v["lanes"][0]["name"], "tb.clk");

    // CSV with a unit in the time header
    fs::write(d.path().join("s.csv"), "time_us,v\n0,0\n1,0.5\n2,1\n").unwrap();
    let (ok, out, err) = vision(&["s.csv", "--add", "v", "--check"], d.path());
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["end"], "2 us");
    assert_eq!(v["lanes"][0]["style"], "analog");

    // errors: a missing signal, a bad cursor, a missing file
    let (ok, _, err) =
        vision(&["t.vcd", "--add", "nosuch", "--check"], d.path());
    assert!(!ok && err.contains("nosuch"), "{err}");
    let (ok, _, err) =
        vision(&["t.vcd", "--cursors", "soon", "--check"], d.path());
    assert!(!ok && err.contains("--cursors"), "{err}");
    let (ok, _, err) = vision(&["none.vcd", "--check"], d.path());
    assert!(!ok && err.starts_with("error:"), "{err}");
}

#[test]
fn check_reports_derived_compare_and_markers() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.vcd"), VCD).unwrap();
    // B: q is 3 instead of 1 from 5 ns to 10 ns
    fs::write(d.path().join("b.vcd"), VCD.replace("b0001", "b0011")).unwrap();
    fs::write(
        d.path().join("run.log"),
        "[7] %Warning: tb.sv:3: tb: odd\n[20] %Error: tb.sv:4: Assertion failed in tb: bad\n",
    )
    .unwrap();
    let (ok, out, err) = vision(
        &[
            "a.vcd",
            "--add",
            "q",
            "--expr",
            "q2=q*2",
            "--expr",
            "hi=q[1]",
            "--compare",
            "b.vcd",
            "--log",
            "run.log",
            "--check",
        ],
        d.path(),
    );
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let lanes = v["lanes"].as_array().unwrap();
    assert_eq!(lanes.len(), 3);
    assert_eq!(lanes[1]["name"], "q2");
    assert_eq!(lanes[1]["expr"], "q*2");
    // q, q2 and q[1] all differ in 5..10 ns
    assert_eq!(v["compare"]["differences"], 3);
    assert_eq!(v["compare"]["first_difference"], "5 ns");
    let m = v["markers"].as_array().unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(
        (m[1]["time"].as_str(), m[1]["level"].as_str()),
        (Some("20 ns"), Some("error"))
    );
    // the error after the trace's end stretches the time range
    assert_eq!(v["end"], "20 ns");

    let (ok, _, err) = vision(&["a.vcd", "--expr", "q2", "--check"], d.path());
    assert!(!ok && err.contains("NAME=EXPR"), "{err}");
    let (ok, _, err) =
        vision(&["a.vcd", "--expr", "clk=q", "--check"], d.path());
    assert!(!ok && err.contains("already a signal"), "{err}");
    let (ok, _, err) =
        vision(&["a.vcd", "--compare", "nope.vcd", "--check"], d.path());
    assert!(!ok && err.contains("--compare nope.vcd"), "{err}");
    let (ok, _, err) =
        vision(&["a.vcd", "--log", "nope.log", "--check"], d.path());
    assert!(!ok && err.contains("nope.log"), "{err}");
}

/// `--export` (File ▸ Export waves… without a window): the shown lanes as
/// vector PDF/EPS/SVG, text kept as text.
#[test]
fn export_writes_vector_plots() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("t.vcd"), VCD).unwrap();
    let (ok, out, err) = vision(
        &["t.vcd", "--expr", "low=q[0]", "--export", "w.pdf"],
        d.path(),
    );
    assert!(ok && out.contains("wrote w.pdf"), "{err}");
    let pdf = fs::read(d.path().join("w.pdf")).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(pdf.starts_with(b"%PDF-1.4"));
    assert!(
        text.contains("(tb.clk) Tj") && text.contains("(low) Tj"),
        "{text}"
    );

    let (ok, _, err) = vision(&["t.vcd", "--export", "w.eps"], d.path());
    assert!(ok, "{err}");
    let eps = fs::read_to_string(d.path().join("w.eps")).unwrap();
    assert!(eps.starts_with("%!PS-Adobe-3.0 EPSF-3.0"));
    assert!(eps.contains("(tb.q) show"));

    let (ok, _, err) = vision(&["t.vcd", "--export", "w.svg"], d.path());
    assert!(ok, "{err}");
    assert!(
        fs::read_to_string(d.path().join("w.svg"))
            .unwrap()
            .starts_with("<svg")
    );

    let (ok, _, err) = vision(&["t.vcd", "--export", "w.jpg"], d.path());
    assert!(
        !ok && err.contains(".svg, .pdf, .ps, .eps or .png"),
        "{err}"
    );
}

/// `--theme` takes one of the four themes; anything else is refused before
/// the file is read.
#[test]
fn theme_must_be_known() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("t.vcd"), VCD).unwrap();
    let (ok, _, err) =
        vision(&["t.vcd", "--theme", "classic", "--check"], d.path());
    assert!(ok, "{err}");
    let (ok, _, err) =
        vision(&["t.vcd", "--theme", "pink", "--check"], d.path());
    assert!(
        !ok && err.contains("light, dark, classic or system"),
        "{err}"
    );
}

/// Export with cursors: two coloured lines and their distance in the header,
/// in the SVG and as text in the PDF.
#[test]
fn export_shows_cursors() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("t.vcd"), VCD).unwrap();
    let (ok, _, err) = vision(
        &["t.vcd", "--cursors", "5ns,10ns", "--export", "c.svg"],
        d.path(),
    );
    assert!(ok, "{err}");
    let svg = fs::read_to_string(d.path().join("c.svg")).unwrap();
    assert_eq!(svg.matches("class=\"cursor\"").count(), 2, "{svg}");
    assert!(svg.contains("A 5 ns   B 10 ns   B-A = 5 ns"), "{svg}");
    let (ok, _, err) = vision(
        &["t.vcd", "--cursors", "5ns,10ns", "--export", "c.pdf"],
        d.path(),
    );
    assert!(ok, "{err}");
    let pdf =
        String::from_utf8_lossy(&fs::read(d.path().join("c.pdf")).unwrap())
            .into_owned();
    assert!(pdf.contains("(A 5 ns   B 10 ns   B-A = 5 ns) Tj"), "{pdf}");
}
