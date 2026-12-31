//! End-to-end tests of `rsvsim run`, `build`, `lint`, `init`, `clean` and
//! `--watch` (P2). Each test works in its own temporary folder with RSVSIM_RC
//! pointing at a temporary file.
//!
//! Tests that need Verilator and a C++ compiler are skipped (with a message)
//! when Verilator isn't found, unless RSVSIM_REQUIRE_VERILATOR=1 is set.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn cmd(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_rsvsim"));
    c.args(args)
        .current_dir(dir)
        .env("RSVSIM_RC", dir.join("test.rsvsimrc"))
        .env("NO_COLOR", "1")
        .env_remove("RSVSIM_BACKEND")
        .env_remove("VERILATOR_ROOT");
    c
}

fn rsvsim(dir: &Path, args: &[&str]) -> Output {
    cmd(dir, args).output().expect("run rsvsim")
}

fn text(o: &Output) -> (String, String) {
    (slashes(&o.stdout), slashes(&o.stderr))
}

/// Output as text, with `/` in Windows paths so the tests can compare them.
fn slashes(out: &[u8]) -> String {
    let s = String::from_utf8_lossy(out);
    if cfg!(windows) {
        // `\\` in JSON is one separator too
        s.replace("\\\\", "/").replace('\\', "/")
    } else {
        s.into_owned()
    }
}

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
        if std::env::var_os("RSVSIM_REQUIRE_VERILATOR").is_some() {
            panic!("Verilator not found (RSVSIM_REQUIRE_VERILATOR is set)");
        }
        eprintln!("skipped: Verilator not found");
    }
    found
}

fn sv(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/sv")
        .join(name)
}

const FAILING_TB: &str = "module tb_fail;\n  initial begin\n    #10;\n    $fatal(1, \"broken on purpose\");\n  end\nendmodule\n";

#[test]
fn run_example_needs_no_files() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    for word in ["wrote", "using"] {
        let o = rsvsim(d.path(), &["run", "--example"]);
        let (out, err) = text(&o);
        assert!(o.status.success(), "{out}\n{err}");
        assert!(out.contains("PASS"), "{out}");
        assert!(err.contains(word) && err.contains("rsvsim vision"), "{err}");
    }
    assert!(d.path().join("counter/counter.vcd").is_file());
}

#[test]
fn run_passes_and_returns_the_simulation_exit_code() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    fs::copy(sv("hello_timing.sv"), d.path().join("hello_timing.sv")).unwrap();
    let o = rsvsim(d.path(), &["run", "hello_timing.sv"]);
    let (out, err) = text(&o);
    assert!(o.status.success(), "{out}\n{err}");
    assert!(out.contains("ticks=10") && out.contains("PASS"), "{out}");
    // +verilator+quiet drops the end-of-run report unless --verbose
    assert!(!out.contains("S i m u l a t i o n"), "{out}");
    let o = rsvsim(d.path(), &["--verbose", "run", "hello_timing.sv"]);
    assert!(text(&o).0.contains("S i m u l a t i o n"), "{}", text(&o).0);
    assert!(
        err.contains("running build/hello_timing/Vhello_timing"),
        "{err}"
    );
    assert!(d.path().join("build/.rsvsim-build").is_file());

    // second run: nothing to compile
    let o = rsvsim(d.path(), &["--json", "run", "hello_timing.sv"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["exit_code"], 0);
    assert_eq!(v["build"]["compiled"], 0);
    assert!(v["stdout"].as_str().unwrap().contains("PASS"));

    fs::write(d.path().join("tb_fail.sv"), FAILING_TB).unwrap();
    let o = rsvsim(d.path(), &["run", "tb_fail.sv"]);
    let (out, err) = text(&o);
    assert!(!o.status.success());
    assert!(
        format!("{out}{err}").contains("broken on purpose"),
        "{out}\n{err}"
    );
    assert!(err.contains("simulation exited with code"), "{err}");
}

#[test]
fn syntax_error_shows_the_source_line_with_the_column_marked() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("bad.sv"),
        "module bad;\n  logic [3:0] a;\n  initial begin\n    a = ;\n  end\nendmodule\n",
    )
    .unwrap();
    let o = rsvsim(d.path(), &["build", "bad.sv"]);
    let (_, err) = text(&o);
    assert_eq!(o.status.code(), Some(1));
    let want = "\
error: syntax error, unexpected ';', expecting IDENTIFIER-for-type
 --> bad.sv:4:9
  |
4 |     a = ;
  |         ^
  = hint: ";
    assert!(err.contains(want), "{err}");

    let o = rsvsim(d.path(), &["--json", "build", "bad.sv"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["diagnostics"][0]["line"], 4);
    assert_eq!(v["diagnostics"][0]["column"], 9);
}

#[test]
fn lint_reports_errors_and_warnings() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("sem.sv"),
        "module sem;\n  logic [3:0] a;\n  logic [7:0] w = 0;\n  sub u();\n  initial a = w;\nendmodule\n",
    )
    .unwrap();
    let o = rsvsim(d.path(), &["--json", "lint", "sem.sv"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["errors"], 1);
    assert_eq!(v["diagnostics"][0]["code"], "MODMISSING");
    assert!(v["warnings"].as_u64().unwrap() >= 1);

    fs::copy(sv("hello_timing.sv"), d.path().join("hello_timing.sv")).unwrap();
    let o = rsvsim(d.path(), &["lint", "hello_timing.sv"]);
    assert!(o.status.success(), "{}", text(&o).1);
}

const TB_COUNTER: &str = "`timescale 1ns/1ps
module tb_counter;
  bit clk, rst = 1;
  logic [7:0] q;
  counter #(.W(8)) dut(.clk, .reset(rst), .value(q));
  always #5 clk = ~clk;
  initial begin
    #12 rst = 0;
    #100;
    if (q != 10) $fatal(1, \"expected 10, got %0d\", q);
    $display(\"PASS\");
    $finish;
  end
endmodule
";

fn counter_project(d: &Path) {
    fs::create_dir_all(d.join("rtl")).unwrap();
    fs::create_dir_all(d.join("tb")).unwrap();
    fs::copy(sv("counter.sv"), d.join("rtl/counter.sv")).unwrap();
    fs::write(d.join("tb/tb_counter.sv"), TB_COUNTER).unwrap();
}

#[test]
fn init_run_and_clean_a_project() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    counter_project(d.path());
    let o = rsvsim(d.path(), &["init"]);
    assert!(o.status.success(), "{}", text(&o).1);
    let toml = fs::read_to_string(d.path().join("rsvsim.toml")).unwrap();
    assert!(toml.contains("top = \"tb_counter\""), "{toml}");
    assert!(
        !rsvsim(d.path(), &["init"]).status.success(),
        "init must not overwrite"
    );

    // from a subfolder: rsvsim.toml is found in the parent
    let o = rsvsim(&d.path().join("tb"), &["run"]);
    let (out, err) = text(&o);
    assert!(o.status.success(), "{out}\n{err}");
    assert!(out.contains("PASS"), "{out}");
    // the TIMESCALEMOD warning is shown but doesn't stop the build
    assert!(err.contains("warning[TIMESCALEMOD]"), "{err}");

    let o = rsvsim(d.path(), &["clean"]);
    assert!(o.status.success());
    assert!(!d.path().join("build").exists());

    fs::create_dir(d.path().join("build")).unwrap();
    let o = rsvsim(d.path(), &["clean"]);
    assert!(
        !o.status.success(),
        "must refuse a build folder rSVsim didn't make"
    );
    assert!(d.path().join("build").exists());
}

#[test]
fn watch_reruns_after_a_save() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    counter_project(d.path());
    fs::write(
        d.path().join("rsvsim.toml"),
        "top = \"tb_counter\"\nsources = [\"rtl/*.sv\", \"tb/*.sv\"]\n",
    )
    .unwrap();
    let mut child = cmd(d.path(), &["run", "--watch"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let log = Arc::new(Mutex::new(String::new()));
    let mut readers = Vec::new();
    for mut pipe in [
        Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>,
        Box::new(child.stderr.take().unwrap()),
    ] {
        let log = Arc::clone(&log);
        readers.push(std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                log.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        }));
    }
    let wait_for = |needle: &str, count: usize| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(120) {
            if log.lock().unwrap().matches(needle).count() >= count {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    };
    let first = wait_for("watching", 1);
    if first {
        let tb = d.path().join("tb/tb_counter.sv");
        let t = fs::read_to_string(&tb)
            .unwrap()
            .replace("\"PASS\"", "\"PASS after edit\"");
        fs::write(&tb, t).unwrap();
    }
    let second =
        first && wait_for("PASS after edit", 1) && wait_for("watching", 2);
    let _ = child.kill();
    let _ = child.wait();
    let log = slashes(log.lock().unwrap().as_bytes());
    assert!(first, "never started watching:\n{log}");
    assert!(second, "didn't rerun after the edit:\n{log}");
    assert!(
        log.contains("tb/tb_counter.sv changed; running again"),
        "{log}"
    );
}

#[test]
fn without_project_or_files_the_error_says_what_to_do() {
    let d = tempfile::tempdir().unwrap();
    let o = rsvsim(d.path(), &["run"]);
    let (_, err) = text(&o);
    assert!(!o.status.success());
    assert!(err.contains("rsvsim init"), "{err}");

    fs::write(
        d.path().join("rsvsim.toml"),
        "sources = [\"a.sv\"]\ntpo = \"x\"\n",
    )
    .unwrap();
    let o = rsvsim(d.path(), &["build"]);
    let (_, err) = text(&o);
    assert!(err.contains("rsvsim.toml:2:"), "{err}");
    assert!(err.contains("tpo"), "{err}");

    let o = rsvsim(d.path(), &["run", "--watch", "--json", "x.sv"]);
    assert!(!o.status.success());
}

#[test]
fn missing_module_hint_names_the_file_that_declares_it() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    counter_project(d.path());
    fs::write(
        d.path().join("rsvsim.toml"),
        "top = \"tb_counter\"\nsources = [\"tb/*.sv\"]\n",
    )
    .unwrap();

    // project mode: add the file to `sources`
    let o = rsvsim(d.path(), &["lint"]);
    let err = text(&o).1;
    assert!(!o.status.success());
    assert!(
        err.contains(
            "hint: `counter` is declared in rtl/counter.sv: add it to `sources` in rsvsim.toml"
        ),
        "{err}"
    );
    assert!(!err.contains("is not used"), "{err}");

    // named files: a note that rsvsim.toml is skipped, and the full command
    let o = rsvsim(d.path(), &["lint", "tb/tb_counter.sv"]);
    let err = text(&o).1;
    assert!(
        err.contains("note: using only the files named on the command line; rsvsim.toml is not used"),
        "{err}"
    );
    assert!(
        err.contains(
            "name it too: `rsvsim lint rtl/counter.sv tb/tb_counter.sv`"
        ),
        "{err}"
    );

    // --json: no note on stderr, the hint is in the diagnostics
    let o = rsvsim(d.path(), &["--json", "lint", "tb/tb_counter.sv"]);
    let (out, err) = text(&o);
    assert!(!err.contains("note:"), "{err}");
    assert!(out.contains("declared in rtl/counter.sv"), "{out}");
}

#[test]
fn docker_backend_without_docker_says_so() {
    // needs no Verilator and no Docker: `tools.docker` points nowhere
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("t.sv"), "module t; endmodule\n").unwrap();
    fs::write(
        d.path().join("test.rsvsimrc"),
        format!(
            "[tools]\ndocker = \"{}\"\n",
            d.path()
                .join("no-docker")
                .display()
                .to_string()
                .replace('\\', "/")
        ),
    )
    .unwrap();
    for args in [
        &["run", "--backend", "docker", "t.sv"][..],
        &["lint", "--backend", "docker", "t.sv"][..],
    ] {
        let o = rsvsim(d.path(), args);
        let err = text(&o).1;
        assert!(!o.status.success());
        assert!(
            err.contains("can't run") && err.contains("no-docker"),
            "{err}"
        );
    }
    assert!(!d.path().join("build").exists(), "nothing built");
}

#[test]
fn cov_summarizes_and_annotates() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    counter_project(d.path());
    assert!(rsvsim(d.path(), &["init"]).status.success());
    let o = rsvsim(d.path(), &["cov", "--show", "5"]);
    let (out, err) = text(&o);
    assert!(o.status.success(), "{out}\n{err}");
    assert!(out.contains("PASS"), "{out}");
    assert!(err.contains("coverage: "), "{err}");
    assert!(err.contains("rtl/counter.sv"), "{err}");
    // toggles of one signal on one line
    assert!(err.contains("toggle value: "), "{err}");
    let ann = d.path().join("build/tb_counter/cov/annotated/counter.sv");
    assert!(ann.is_file(), "{err}");
    // the normal build is separate
    assert!(!d.path().join("build/tb_counter/obj").exists());

    let o = rsvsim(d.path(), &["--json", "cov"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], true);
    let total = &v["coverage"]["total"];
    assert!(total["total"].as_u64().unwrap() > 10, "{v}");
    assert!(total["covered"].as_u64().unwrap() > 0, "{v}");
}

#[test]
fn wave_finds_the_trace_or_says_how_to_make_one() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("t.sv"), "module t; endmodule\n").unwrap();
    let o = rsvsim(d.path(), &["wave"]);
    assert!(!o.status.success());
    assert!(text(&o).1.contains("--trace vcd"), "{}", text(&o).1);

    fs::write(d.path().join("run.vcd"), "$enddefinitions $end\n").unwrap();
    // a viewer that doesn't exist: the error names it (no real viewer starts)
    fs::write(
        d.path().join("test.rsvsimrc"),
        format!(
            "[tools]\nwave_viewer = \"{}\"\n",
            d.path()
                .join("no-viewer")
                .display()
                .to_string()
                .replace('\\', "/")
        ),
    )
    .unwrap();
    let o = rsvsim(d.path(), &["wave"]);
    let err = text(&o).1;
    assert!(!o.status.success());
    assert!(
        err.contains("can't run") && err.contains("no-viewer"),
        "{err}"
    );
}

const TB_SUITE: &str = r#"`timescale 1ns/1ps
module tb_suite;
  string test;
  initial begin
    if (!$value$plusargs("TEST=%s", test)) test = "pass";
    #10;
    case (test)
      "fatal":   $fatal(1, "fatal on purpose");
      "error":   begin $error("error on purpose"); $finish; end
      "pattern": begin $display("UVM_ERROR @ 10: pattern on purpose"); $finish; end
      "hang":    forever #10;
      default:   begin $display("PASS %s", test); $finish; end
    endcase
  end
endmodule
"#;

/// P5a "done when": 20 testbenches (some failing, one hanging) in parallel
/// with the right summary, JUnit, and `--rerun-failed`.
#[test]
fn test_sv_runs_twenty_tests_in_parallel() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("tb_suite.sv"), TB_SUITE).unwrap();
    let mut toml = String::from(
        "top = \"tb_suite\"\nsources = [\"tb_suite.sv\"]\n\n[tests]\ntimeout = 20\n\
         fail_patterns = [\"UVM_ERROR\"]\n",
    );
    for i in 1..=16 {
        toml += &format!(
            "\n[[tests.case]]\nname = \"pass{i}\"\nargs = [\"+TEST=pass{i}\"]\n"
        );
    }
    for t in ["fatal", "error", "pattern"] {
        toml += &format!(
            "\n[[tests.case]]\nname = \"{t}\"\nargs = [\"+TEST={t}\"]\n"
        );
    }
    toml += "\n[[tests.case]]\nname = \"hang\"\nargs = [\"+TEST=hang\"]\ntimeout = 2\n";
    fs::write(d.path().join("rsvsim.toml"), toml).unwrap();

    let start = Instant::now();
    let o = rsvsim(d.path(), &["test-sv", "--junit", "build/junit.xml"]);
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}\n{err}");
    assert!(
        err.contains("20 tests: 16 passed, 3 failed, 1 timed out"),
        "{err}"
    );
    assert!(
        err.contains("FAIL  fatal") && err.contains("TIME  hang"),
        "{err}"
    );
    assert!(err.contains("matched fail pattern `UVM_ERROR`"), "{err}");
    assert!(err.contains("Assertion failed"), "{err}");
    // the hang is cut at 2 s; the rest runs in parallel
    assert!(
        start.elapsed() < Duration::from_secs(60),
        "{:?}",
        start.elapsed()
    );

    let junit = fs::read_to_string(d.path().join("build/junit.xml")).unwrap();
    assert!(
        junit.contains("tests=\"20\" failures=\"4\" errors=\"0\""),
        "{junit}"
    );
    assert!(junit.contains("type=\"timeout\""), "{junit}");
    assert!(junit.contains("<testcase name=\"pass1\""), "{junit}");

    // --rerun-failed runs only the four failures
    let o = rsvsim(d.path(), &["--json", "test-sv", "--rerun-failed"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["tests"].as_array().unwrap().len(), 4, "{v}");
    assert_eq!(v["timed_out"], 1);
    assert_eq!(v["ok"], false);

    // seeds: one test three times, all passing
    let o = rsvsim(
        d.path(),
        &["--json", "test-sv", "--filter", "pass2", "--seeds", "3"],
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let ids: Vec<&str> = v["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["pass2@1", "pass2@2", "pass2@3"], "{v}");
    assert_eq!(v["ok"], true);
    // the filtered run kept the other failures for --rerun-failed
    let o = rsvsim(
        d.path(),
        &["--json", "test-sv", "--rerun-failed", "--filter", "pattern"],
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["tests"].as_array().unwrap().len(), 1, "{v}");
}

const ACC: &str = "module acc(input logic clk, rst, input logic [3:0] in,
           output logic [7:0] sum, output logic big);
  always_ff @(posedge clk) if (rst) sum <= 0; else sum <= sum + in;
  assign big = sum > 20;
endmodule
";

const TB_ACC: &str = r#"`timescale 1ns/1ps
module tb;
  bit clk, rst = 1;
  logic [3:0] in = 0;
  logic [7:0] sum;
  logic big;
  string f;
  acc dut(.*);
  always #5 clk = ~clk;
  initial begin
    if (!$value$plusargs("DUMP=%s", f)) f = "wave.vcd";
    $dumpfile(f);
    $dumpvars;
    #12 rst = 0;
    repeat (12) begin @(negedge clk); in = in + 1; end
    #1 $display("sum=%0d at %0t", sum, $time);
    $finish;
  end
endmodule
"#;

/// P5b acceptance: `wave diff` finds the first difference between the
/// traces of a design before and after a one-line change, and `wave query`
/// agrees with what the simulation printed.
#[test]
fn wave_query_and_diff_on_real_traces() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(p.join("acc.sv"), ACC).unwrap();
    fs::write(p.join("tb.sv"), TB_ACC).unwrap();
    fs::write(
        p.join("rsvsim.toml"),
        "top = \"tb\"\nsources = [\"acc.sv\", \"tb.sv\"]\n[build]\ntiming = true\ntrace = \"vcd\"\n",
    )
    .unwrap();
    let o = rsvsim(p, &["run"]);
    assert!(o.status.success(), "{:?}", text(&o));
    assert!(text(&o).0.contains("sum=66 at 131000"), "{:?}", text(&o));
    fs::rename(p.join("wave.vcd"), p.join("before.vcd")).unwrap();

    // query agrees with $display, and finds when a condition first holds
    let o = rsvsim(
        p,
        &[
            "--json",
            "wave",
            "query",
            "sum",
            "--file",
            "before.vcd",
            "--at",
            "131ns",
        ],
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["signal"], "tb.sum", "{v}");
    assert_eq!(v["value"]["value"], "66", "{v}");
    let o = rsvsim(
        p,
        &[
            "wave",
            "query",
            "--file",
            "before.vcd",
            "--first",
            "dut.sum>=28 && big",
        ],
    );
    let out = text(&o).0;
    assert!(out.contains("first true at 85 ns"), "{out}");
    assert!(out.contains("tb.dut.sum = 8'h1c (28)"), "{out}");
    let o = rsvsim(
        p,
        &[
            "wave",
            "query",
            "in",
            "--file",
            "before.vcd",
            "--from",
            "70ns",
            "--to",
            "100ns",
        ],
    );
    let out = text(&o).0;
    assert!(
        out.contains("70 ns  4'h6 (6)") && out.contains("100 ns  4'h9 (9)"),
        "{out}"
    );
    assert!(!out.contains("110 ns"), "{out}");
    let o = rsvsim(
        p,
        &[
            "wave",
            "query",
            "sum",
            "--file",
            "before.vcd",
            "--first",
            "sum==200",
        ],
    );
    assert!(!o.status.success());
    assert!(text(&o).0.contains("never true"), "{:?}", text(&o));

    // the one-line change: add 1 more when in == 7 (first used at 85 ns)
    fs::write(
        p.join("acc.sv"),
        ACC.replace("sum + in;", "sum + in + (in == 7);"),
    )
    .unwrap();
    let o = rsvsim(p, &["run", "--trace", "fst", "--", "+DUMP=after.fst"]);
    assert!(o.status.success(), "{:?}", text(&o));
    assert!(text(&o).0.contains("sum=67"), "{:?}", text(&o));

    let o = rsvsim(p, &["wave", "diff", "before.vcd", "after.fst"]);
    let out = text(&o).0;
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.starts_with("first difference at 85 ns"), "{out}");
    assert!(
        out.contains("tb.dut.sum  8'h1c (28)  |  8'h1d (29)"),
        "{out}"
    );
    assert!(out.contains("tb.sum"), "{out}");
    assert!(!out.contains("tb.big"), "{out}");

    let o = rsvsim(p, &["--json", "wave", "diff", "before.vcd", "after.fst"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["first_time"], "85 ns", "{v}");
    assert_eq!(v["first_time_fs"], 85_000_000, "{v}");
    let names: Vec<&str> = v["at_first"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["signal"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["tb.dut.sum", "tb.sum"], "{v}");
    assert_eq!(v["differing"], 2, "{v}");

    // a window before the change, or ignoring sum, sees no difference
    let o = rsvsim(
        p,
        &["wave", "diff", "before.vcd", "after.fst", "--to", "84ns"],
    );
    assert!(o.status.success(), "{:?}", text(&o));
    assert!(text(&o).0.starts_with("same:"), "{:?}", text(&o));
    let o = rsvsim(
        p,
        &["wave", "diff", "before.vcd", "after.fst", "--ignore", "sum"],
    );
    assert!(o.status.success(), "{:?}", text(&o));
}

const TB_DEBUG: &str = r#"`timescale 1ns/1ps
module tb;
  bit clk, rst = 1;
  logic [3:0] in = 0;
  logic [7:0] sum;
  logic big;
  acc dut(.*);
  always #5 clk = ~clk;
  initial begin
    #12 rst = 0;
    repeat (12) begin @(negedge clk); in = in + 1; end
    $display("before stop sum=%0d", sum);
    $stop;
    #1 $display("after stop sum=%0d", sum);
    $finish;
  end
endmodule
"#;

fn debug_session(p: &Path, script: &str, extra: &[&str]) -> (bool, String) {
    let mut args = vec!["debug"];
    args.extend(extra);
    let mut child = cmd(p, &args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    let (out, err) = text(&o);
    (o.status.success(), format!("{out}\n--- stderr\n{err}"))
}

/// P7 acceptance (SV testbench): step, break on a signal condition, watch,
/// peek/poke internal signals, step back (with the poke replayed), $stop
/// drops into the prompt, $finish is reported.
#[test]
fn debug_steps_breaks_peeks_pokes_and_steps_back() {
    if have_verilator() {
        steps_and_breaks(&[]);
    }
}

/// The debugger in Docker: only where `RSVSIM_TEST_DOCKER` is set.
#[test]
fn debug_works_in_docker() {
    if std::env::var_os("RSVSIM_TEST_DOCKER").is_some() {
        steps_and_breaks(&["--backend", "docker"]);
        speaks_json(&["--machine", "--backend", "docker"]);
    }
}

/// A testbench with `$dumpvars` writes its trace in the debugger too.
#[test]
fn debug_writes_a_trace() {
    let docker: &[&str] = &["--backend", "docker"];
    for (run, extra) in [
        (have_verilator(), &[][..]),
        (std::env::var_os("RSVSIM_TEST_DOCKER").is_some(), docker),
    ] {
        if !run {
            continue;
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("my design");
        fs::create_dir(&p).unwrap();
        fs::write(
            p.join("t.sv"),
            "module t; bit c; always #5 c = !c;\n\
             initial begin $dumpfile(\"t.vcd\"); $dumpvars; #22 $finish; end\n\
             endmodule\n",
        )
        .unwrap();
        let args = [&["--trace", "vcd", "t.sv"], extra].concat();
        let (ok, out) = debug_session(&p, "c\nq\n", &args);
        assert!(ok && out.contains("$finish at 22"), "{out}");
        let vcd = fs::read_to_string(p.join("t.vcd")).unwrap();
        assert!(vcd.contains("#20"), "{vcd}");
    }
}

fn steps_and_breaks(extra: &[&str]) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(p.join("acc.sv"), ACC).unwrap();
    fs::write(p.join("tb.sv"), TB_DEBUG).unwrap();
    fs::write(
        p.join("rsvsim.toml"),
        "top = \"tb\"\nsources = [\"acc.sv\", \"tb.sv\"]\n[build]\ntiming = true\n",
    )
    .unwrap();
    let script = "step 3\np sum\nb sum>=28 && big\nc\np dut.sum\nback 2\np sum\n\
                  d\nw dut.sum\nc\nd\nset dut.sum 0x40\np sum\nstep 2\np sum\nback 1\np sum\n\
                  c\np sum\nc\nc\nq\n";
    let (ok, out) = debug_session(p, script, extra);
    assert!(ok, "{out}");
    for want in [
        "rsvsim debug: tb at 0 (10 signals)",
        "at 12 ns",
        "breakpoint 1 (`sum>=28 && big`) at 85 ns",
        "tb.dut.sum = 8'h1c (28)",
        "back at 75 ns (time slot 16)",
        "tb.sum = 8'h15 (21)",
        "watch 2: tb.dut.sum 8'h15 (21) -> 8'h1c (28) at 85 ns",
        // set, then the next add (in = 8 at 95 ns) builds on it
        "tb.dut.sum = 8'h40 (64)",
        "tb.sum = 8'h48 (72)",
        // stepping back replays the poke
        "before stop sum=",
        "$stop at tb.sv:13, 130 ns",
        "after stop sum=",
        "$finish at 131 ns",
    ] {
        assert!(out.contains(want), "missing `{want}` in:\n{out}");
    }
    // `back 1` after the poke and two steps: still the poked value path
    let after_back = out.split("(rsvsim) back 1").nth(1).unwrap_or("");
    assert!(after_back.contains("tb.sum = 8'h40 (64)"), "{out}");
    // the testbench's output shows once (replays are silent)
    assert_eq!(out.matches("before stop sum=").count(), 1, "{out}");

    // a command file runs first; an error in a script fails the command
    fs::write(p.join("cmds.txt"), "# comment\nuntil 50ns\np nope\n").unwrap();
    let (ok, out) =
        debug_session(p, "q\n", &[&["-x", "cmds.txt"], extra].concat());
    assert!(!ok, "{out}");
    assert!(out.contains("at 50 ns"), "{out}");
    assert!(out.contains("error: no signal `nope`"), "{out}");
}

/// (data-t, data-v) of every segment in a plot lane.
fn lane_segments(svg: &str, signal: &str) -> Vec<(String, String)> {
    let start = svg
        .find(&format!("data-signal=\"{signal}\""))
        .unwrap_or_else(|| panic!("no lane {signal}"));
    let lane =
        &svg[start..svg[start..].find("</g>").map_or(svg.len(), |e| start + e)];
    lane.split("class=\"seg\" ")
        .skip(1)
        .map(|s| {
            let attr = |name: &str| {
                let a = s.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
                s[a..a + s[a..].find('"').unwrap()].replace("&apos;", "'")
            };
            (attr("data-t"), attr("data-v"))
        })
        .collect()
}

/// P8a acceptance: plots of a VCD, an FST and a CSV file as SVG, PNG and
/// HTML; every bus segment in the SVG matches `wave query`.
#[test]
fn plot_matches_wave_query() {
    if !have_verilator() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(p.join("acc.sv"), ACC).unwrap();
    fs::write(p.join("tb.sv"), TB_ACC).unwrap();
    fs::write(
        p.join("rsvsim.toml"),
        "top = \"tb\"\nsources = [\"acc.sv\", \"tb.sv\"]\n[build]\ntiming = true\ntrace = \"vcd\"\n",
    )
    .unwrap();
    assert!(rsvsim(p, &["run"]).status.success());
    let o = rsvsim(p, &["run", "--trace", "fst", "--", "+DUMP=wave.fst"]);
    assert!(o.status.success(), "{:?}", text(&o));

    for file in ["wave.vcd", "wave.fst"] {
        let o = rsvsim(
            p,
            &[
                "plot",
                "--file",
                file,
                "clk",
                "dut.*",
                "sum:analog",
                "-o",
                "p.svg",
            ],
        );
        assert!(o.status.success(), "{:?}", text(&o));
        assert!(
            text(&o).1.contains("wrote p.svg: 7 lanes"),
            "{:?}",
            text(&o)
        );
        let svg = fs::read_to_string(p.join("p.svg")).unwrap();
        let q =
            rsvsim(p, &["--json", "wave", "query", "--file", file, "dut.sum"]);
        let v: serde_json::Value = serde_json::from_slice(&q.stdout).unwrap();
        let want: Vec<(String, String)> = v["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["time"].as_str().unwrap().to_string(),
                    c["value"]["text"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert!(want.len() > 10, "{v}");
        assert_eq!(lane_segments(&svg, "tb.dut.sum"), want, "{file}");
        assert!(svg.contains("class=\"analog\""), "{file}");
    }

    // a window, PNG and HTML
    let o = rsvsim(
        p,
        &[
            "plot", "sum", "--from", "80ns", "--to", "100ns", "-o", "w.svg",
        ],
    );
    assert!(o.status.success(), "{:?}", text(&o));
    let svg = fs::read_to_string(p.join("w.svg")).unwrap();
    let segs = lane_segments(&svg, "tb.sum");
    assert_eq!(
        segs.first().map(|s| s.0.as_str()),
        Some("80 ns"),
        "{segs:?}"
    );
    assert!(
        segs.iter().any(|s| s.0 == "85 ns" && s.1 == "8'h1c (28)"),
        "{segs:?}"
    );
    let o = rsvsim(p, &["plot", "clk", "sum", "-o", "out/p.png"]);
    assert!(o.status.success(), "{:?}", text(&o));
    assert_eq!(&fs::read(p.join("out/p.png")).unwrap()[1..4], b"PNG");
    // vector PDF and PostScript (EPS), text kept as text
    let o = rsvsim(p, &["plot", "clk", "sum", "-o", "p.pdf"]);
    assert!(o.status.success(), "{:?}", text(&o));
    let pdf = fs::read(p.join("p.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-1.4"));
    assert!(String::from_utf8_lossy(&pdf).contains("sum) Tj"));
    let o = rsvsim(p, &["plot", "clk", "sum", "-o", "p.eps"]);
    assert!(o.status.success(), "{:?}", text(&o));
    let eps = fs::read_to_string(p.join("p.eps")).unwrap();
    assert!(eps.starts_with("%!PS-Adobe-3.0 EPSF-3.0"));
    assert!(eps.contains("sum) show"));
    let o = rsvsim(p, &["--json", "plot", "clk", "sum:dec", "-o", "p.html"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["format"], "html", "{v}");
    let html = fs::read_to_string(p.join("p.html")).unwrap();
    assert!(html.contains("const lanes = [") && html.contains("8'h1c (28)"));

    // CSV (e.g. from $fwrite or ngspice): analog lanes, unit from the header
    fs::write(
        p.join("v.csv"),
        "time_us,v(out),i(r1)\n0,0,0.001\n1,1.2,0.002\n2,0.6,0.0015\n",
    )
    .unwrap();
    let o = rsvsim(
        p,
        &[
            "--json", "plot", "--file", "v.csv", "v(out)", "i(r1)", "-o",
            "v.svg",
        ],
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["to"], "2 us", "{v}");
    let svg = fs::read_to_string(p.join("v.svg")).unwrap();
    assert_eq!(svg.matches("class=\"analog\"").count(), 2);

    // errors say what to do
    let o = rsvsim(p, &["plot", "nope", "-o", "x.svg"]);
    assert!(text(&o).1.contains("no signal `nope`"), "{:?}", text(&o));
    let o = rsvsim(p, &["plot", "sum", "-o", "x.jpg"]);
    assert!(
        text(&o).1.contains(".svg, .pdf, .ps, .eps, .png or .html"),
        "{:?}",
        text(&o)
    );
}

/// P8d: `rsvsim debug --machine` (what `rsvsim debug --gui` runs under the
/// window) answers with JSON events: every signal's changes per time slot,
/// stops, breakpoints in `done`, and `reset` after stepping back.
#[test]
fn debug_machine_mode_speaks_json() {
    if have_verilator() {
        speaks_json(&["--machine"]);
    }
}

fn speaks_json(extra: &[&str]) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(p.join("acc.sv"), ACC).unwrap();
    fs::write(p.join("tb.sv"), TB_DEBUG).unwrap();
    fs::write(
        p.join("rsvsim.toml"),
        "top = \"tb\"\nsources = [\"acc.sv\", \"tb.sv\"]\n[build]\ntiming = true\n",
    )
    .unwrap();
    let script = "b sum>=28 && big\nc\nback 2\nset dut.sum 0x40\nc\nnope\n!echo shell-hi\nls\nq\n";
    let (ok, out) = debug_session(p, script, extra);
    assert!(ok, "{out}");
    let events: Vec<serde_json::Value> = out
        .split("\n--- stderr")
        .next()
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            serde_json::from_str(l)
                .unwrap_or_else(|e| panic!("not JSON ({e}): {l}\n{out}"))
        })
        .collect();
    let first = |key: &str| {
        events
            .iter()
            .find(|e| e.get(key).is_some())
            .unwrap_or_else(|| panic!("no {key} event in:\n{out}"))[key]
            .clone()
    };
    let ready = first("ready");
    assert_eq!(ready["top"], "tb");
    assert_eq!(ready["unit_zs"], "1000000000"); // 1 ps
    let sigs = ready["signals"].as_array().unwrap();
    assert_eq!(sigs.len(), 10);
    let sum = sigs
        .iter()
        .position(|s| s[0] == "TOP.tb.sum")
        .expect("TOP.tb.sum");
    assert!(ready["sources"][1].as_str().unwrap().ends_with("tb.sv"));
    // sum's history up to the breakpoint: ..., 21 at 75 ns, 28 at 85 ns
    let mut hist = Vec::new();
    for e in &events {
        if let Some(ch) = e.get("changes") {
            for c in ch.as_array().unwrap() {
                if c[0] == sum {
                    hist.push((c[1].as_u64().unwrap(), c[2].as_str().unwrap()));
                }
            }
        }
        if e.get("reset").is_some() {
            break;
        }
    }
    assert!(hist.contains(&(75_000, "00010101")), "{hist:?}");
    assert_eq!(hist.last(), Some(&(85_000, "00011100")), "{hist:?}");
    let stops: Vec<&serde_json::Value> =
        events.iter().filter_map(|e| e.get("stop")).collect();
    assert_eq!(stops[0]["reason"], "break");
    assert_eq!(stops[0]["time"], 85_000);
    assert_eq!(first("reset")["time"], 75_000);
    // the poke after `back` comes as a change at 75 ns
    assert!(
        out.contains(&format!("[{sum},75000,\"01000000\"]")),
        "{out}"
    );
    let done: Vec<&serde_json::Value> =
        events.iter().filter_map(|e| e.get("done")).collect();
    assert_eq!(done[0]["points"][0]["text"], "sum>=28 && big");
    assert!(
        events
            .iter()
            .any(|e| e["error"].as_str().is_some_and(|t| t.contains("nope"))),
        "{out}"
    );
    assert!(
        events.iter().any(|e| e.get("say").is_some()),
        "human text comes as say events: {out}"
    );
    // `!` runs a shell command; a bare shell word points to `!`
    assert!(events.iter().any(|e| e["out"] == "shell-hi"), "{out}");
    assert!(
        events.iter().any(|e| e["error"].as_str().is_some_and(
            |t| t.contains("shell commands start with `!` (`!ls`)")
        )),
        "{out}"
    );
}
