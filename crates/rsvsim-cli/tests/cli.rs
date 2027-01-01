//! End-to-end tests of the `rsvsim` binary. Every test points RSVSIM_RC at a
//! temporary file, so the user's ~/.rsvsimrc is never read or written.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn rsvsim(rc: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rsvsim"))
        .args(args)
        .env("RSVSIM_RC", rc)
        .env_remove("CXX")
        .env_remove("RSVSIM_BACKEND")
        .env_remove("VERILATOR_ROOT")
        .output()
        .expect("run rsvsim")
}

fn data(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rsvsim-hdl/tests/data")
        .join(name)
        .display()
        .to_string()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn ports_text_and_json() {
    let dir = tempfile::tempdir().unwrap();
    let rc = dir.path().join("rc");
    let o = rsvsim(
        &rc,
        &["ports", &data("fifo.sv"), "--top", "fifo", "-G", "W=16"],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("module fifo (8 ports, ansi)"), "{out}");
    assert!(out.contains("W=16 (-G)"), "{out}");
    assert!(out.contains("[15:0]"), "{out}");

    let o = rsvsim(
        &rc,
        &["--json", "ports", &data("fifo.sv"), "--top", "counter"],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["module"]["style"], "non-ansi");
    assert_eq!(v["module"]["ports"][2]["width"], 8);
}

#[test]
fn ports_errors_are_reported_not_crashes() {
    let dir = tempfile::tempdir().unwrap();
    let rc = dir.path().join("rc");
    let o = rsvsim(&rc, &["ports", &data("fifo.sv")]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("choose one with --top"),
        "{}",
        stderr(&o)
    );

    let o = rsvsim(&rc, &["--json", "ports", &data("bad.sv")]);
    assert_eq!(o.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("syntax error"));

    let o = rsvsim(
        &rc,
        &["ports", &data("fifo.sv"), "--top", "fifo", "-G", "W"],
    );
    assert!(stderr(&o).contains("expected NAME=VALUE"), "{}", stderr(&o));
}

#[test]
fn config_set_show_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let rc = dir.path().join("sub/rc");
    let o = rsvsim(&rc, &["config", "set", "build.jobs", "6"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let o = rsvsim(
        &rc,
        &["config", "set", "build.verilator_flags", "-Wall,-Wno-fatal"],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let text = std::fs::read_to_string(&rc).unwrap();
    assert!(text.contains("jobs = 6"), "{text}");
    assert!(
        text.contains(r#"verilator_flags = ["-Wall", "-Wno-fatal"]"#),
        "{text}"
    );

    let o = rsvsim(&rc, &["config", "set", "build.backend", "podman"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("native, docker"));
    let o = rsvsim(&rc, &["config", "set", "tools.compiler", "x"]);
    assert!(stderr(&o).contains("unknown key"));

    let o = rsvsim(&rc, &["--json", "config", "show"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let jobs = v["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == "build.jobs")
        .unwrap();
    assert_eq!(jobs["value"], 6);
    assert_eq!(jobs["source"]["kind"], "env-rc");
}

#[test]
fn bad_rc_file_names_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let rc = dir.path().join("rc");
    std::fs::write(&rc, "version = 1\n[build]\njobs = -2\n").unwrap();
    let o = rsvsim(&rc, &["config", "show"]);
    assert_eq!(o.status.code(), Some(1));
    let err = stderr(&o);
    assert!(err.contains(":3:") && err.contains("build.jobs"), "{err}");
}

/// Uses the real compilers on the machine. Either a compiler is found and
/// saved, or a structured "no working C++ compiler" error comes back.
#[test]
fn setup_non_interactive() {
    let dir = tempfile::tempdir().unwrap();
    let rc = dir.path().join("rc");
    let o = rsvsim(&rc, &["--json", "setup", "--yes"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    if v["ok"] == true {
        assert!(o.status.success());
        let text = std::fs::read_to_string(&rc).unwrap();
        assert!(
            text.contains("[tools]") && text.contains("cxx = "),
            "{text}"
        );
        assert!(text.contains("cxx_coroutines = true"), "{text}");
        assert!(v["chosen"]["coroutines"] == true);
    } else {
        assert_eq!(v["error"], "no working C++ compiler");
        assert!(!rc.exists());
    }
}

#[test]
fn test_outside_a_cargo_crate_says_what_to_do() {
    // run in an empty folder: from the crate folder it would run its tests
    let dir = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_rsvsim"))
        .arg("test")
        .current_dir(dir.path())
        .env("RSVSIM_RC", dir.path().join("rc"))
        .output()
        .expect("run rsvsim");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("rsvsim test-sv"), "{}", stderr(&o));
}

/// An RC step response (tau = 1 us) as an ngspice raw file, ASCII or binary.
fn rc_raw(binary: bool) -> Vec<u8> {
    let n = 200;
    let mut b = format!(
        "Title: * rc\nDate: today\nPlotname: Transient Analysis\nFlags: real\n\
         No. Variables: 3\nNo. Points: {n}\nVariables:\n\t0\ttime\ttime\n\
         \t1\tv(out)\tvoltage\n\t2\tv1#branch\tcurrent\n{}\n",
        if binary { "Binary:" } else { "Values:" }
    )
    .into_bytes();
    for i in 0..n {
        let t = i as f64 * 25e-9;
        let v = 1.0 - (-t / 1e-6).exp();
        let row = [t, v, -(1.0 - v) * 1e-3];
        if binary {
            for x in row {
                b.extend_from_slice(&x.to_le_bytes());
            }
        } else {
            b.extend_from_slice(
                format!(
                    " {i}\t{:e}\n\t{:e}\n\t{:e}\n\n",
                    row[0], row[1], row[2]
                )
                .as_bytes(),
            );
        }
    }
    b
}

/// P8e (transient part): ngspice raw files, ASCII and binary, plot the same.
#[test]
fn plot_reads_ngspice_raw_files() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(p.join("ascii.raw"), rc_raw(false)).unwrap();
    fs::write(p.join("bin.raw"), rc_raw(true)).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(p)
            .env("RSVSIM_RC", p.join("rc"))
            .output()
            .expect("run rsvsim")
    };
    let mut svgs = Vec::new();
    for f in ["ascii.raw", "bin.raw"] {
        let out = format!("{f}.svg");
        let o = run(&[
            "--json", "plot", "--file", f, "v(out)", "i(v1)", "-o", &out,
        ]);
        assert!(o.status.success(), "{}", stderr(&o));
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(v["to"], "4975 ns", "{v}");
        let svg = fs::read_to_string(p.join(&out)).unwrap();
        assert_eq!(svg.matches("class=\"analog\"").count(), 2);
        assert!(svg.contains(">v(out)<") && svg.contains("time (us)"));
        svgs.push(svg.replace("ascii.raw", "").replace("bin.raw", ""));
    }
    assert_eq!(svgs[0], svgs[1], "ASCII and binary raw give the same plot");

    let o = run(&[
        "plot", "--file", "bin.raw", "v(out)", "-o", "rc.png", "--to", "2us",
    ]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(&fs::read(p.join("rc.png")).unwrap()[1..4], b"PNG");

    // a wrong name lists the vectors; an AC-only file says what is supported
    let o = run(&["plot", "--file", "bin.raw", "vout", "-o", "x.svg"]);
    assert!(
        stderr(&o).contains("bin.raw has: v(out), i(v1)"),
        "{}",
        stderr(&o)
    );
    fs::write(p.join("ac.raw"), AC_RAW).unwrap();
    // DC/AC analyses are drawn over their swept quantity (P8e)
    let o = run(&[
        "plot", "--file", "ac.raw", "v(out)", "vp(out)", "-o", "x.svg",
    ]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("2 panels of the AC Analysis, 1 kHz to 100 kHz"),
        "{}",
        stderr(&o)
    );
    let svg = fs::read_to_string(p.join("x.svg")).unwrap();
    assert!(svg.contains("v(out) magnitude") && svg.contains("v(out) phase"));
    let o = run(&[
        "plot",
        "--file",
        "ac.raw",
        "v(out)",
        "--analysis",
        "tran",
        "-o",
        "y.svg",
    ]);
    assert!(
        stderr(&o)
            .contains("no `tran` analysis in the file (found: AC Analysis)"),
        "{}",
        stderr(&o)
    );
}

/// A three-point AC analysis (v(out) = 1/(1+jf/10k)).
const AC_RAW: &str = "Title: x\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 2\n\
    No. Points: 3\nVariables:\n\t0\tfrequency\tfrequency\n\t1\tv(out)\tvoltage\nValues:\n\
    0\t1e3,0\n\t0.990099,-0.0990099\n1\t1e4,0\n\t0.5,-0.5\n2\t1e5,0\n\t0.00990099,-0.0990099\n";

#[cfg(unix)]
#[test]
fn spice_runs_ngspice_from_the_rc_file() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let rc = p.join("rc");
    fs::write(&rc, "version = 1\n").unwrap();
    fs::write(p.join("lp.cir"), "* low pass\n.ac dec 1 1k 100k\n.end\n")
        .unwrap();

    // not configured and not on PATH: say how to set it
    let o = Command::new(env!("CARGO_BIN_EXE_rsvsim"))
        .args(["spice", "lp.cir"])
        .current_dir(p)
        .env("RSVSIM_RC", &rc)
        .env("PATH", "/nonexistent")
        .output()
        .unwrap();
    assert!(
        stderr(&o).contains("rsvsim config set tools.ngspice <path>"),
        "{}",
        stderr(&o)
    );

    // a stand-in ngspice: `-b -r RAW -o LOG CIR` writes the raw file
    let fake = p.join("my ngspice");
    fs::write(p.join("ac.raw.src"), AC_RAW).unwrap();
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in -r) raw=\"$2\"; shift;; \
             -o) log=\"$2\"; shift;; esac; shift; done\n\
             case \"$raw\" in *bad*) echo 'Error: unknown device' > \"$log\"; exit 1;; esac\n\
             echo ok > \"$log\"; cp '{}' \"$raw\"\n",
            p.join("ac.raw.src").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let o = rsvsim(
        &rc,
        &["config", "set", "tools.ngspice", fake.to_str().unwrap()],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let o = Command::new(env!("CARGO_BIN_EXE_rsvsim"))
        .args(["spice", "lp.cir", "--plot", "vdb(out)", "-o", "bode.svg"])
        .current_dir(p)
        .env("RSVSIM_RC", &rc)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(p.join("lp.raw").is_file() && p.join("lp.log").is_file());
    assert!(
        stderr(&o).contains("1 panel of the AC Analysis"),
        "{}",
        stderr(&o)
    );
    assert!(p.join("bode.svg").is_file());

    // a failing run names the log and its error lines
    fs::write(p.join("bad.cir"), "* bad\n.end\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_rsvsim"))
        .args(["spice", "bad.cir"])
        .current_dir(p)
        .env("RSVSIM_RC", &rc)
        .output()
        .unwrap();
    assert!(!o.status.success());
    let e = stderr(&o);
    assert!(
        e.contains("ngspice failed (exit 1)")
            && e.contains("Error: unknown device"),
        "{e}"
    );
}

/// A stand-in `docker`: the image has ngspice unless its name says otherwise.
#[cfg(unix)]
#[test]
fn spice_runs_ngspice_in_docker() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().canonicalize().unwrap();
    let rc = p.join("rc");
    let fake = p.join("docker");
    fs::write(p.join("ac.raw.src"), AC_RAW).unwrap();
    fs::write(p.join("lp.cir"), "* low pass\n.ac dec 1 1k 100k\n.end\n")
        .unwrap();
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\n[ \"$1\" = image ] && exit 0\necho \"$*\" > '{0}/args'\n\
             case \"$*\" in *without*) exit 127;; esac\n\
             cp '{0}/ac.raw.src' '{0}/lp.raw'\n",
            p.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let write_rc = |image: &str, spice: &str| {
        fs::write(
            &rc,
            format!(
                "version = 1\n[tools]\ndocker = '{}'\n[docker]\nimage = '{image}'\n{spice}",
                fake.display()
            ),
        )
        .unwrap();
    };
    let run = |args: &[&str]| {
        let _ = fs::remove_file(p.join("args"));
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(&p)
            .env("RSVSIM_RC", &rc)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
    };
    let docker = "[spice]\nbackend = 'docker'\n";

    // for one run
    write_rc("eda:1", "");
    let o = run(&["spice", "lp.cir", "--backend", "docker"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stderr(&o).contains("ngspice in Docker (eda:1)"));
    let args = fs::read_to_string(p.join("args")).unwrap();
    assert!(
        args.contains(&format!("-v {}:/work", p.display()))
            && args.contains(
                "--entrypoint ngspice eda:1 -b -r /work/lp.raw -o /work/lp.log /work/lp.cir"
            ),
        "{args}"
    );

    // from the settings, and back for one run
    write_rc("eda:1", docker);
    let o = run(&["spice", "lp.cir", "--ascii"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let args = fs::read_to_string(p.join("args")).unwrap();
    assert!(args.contains("--env SPICE_ASCIIRAWFILE=1"), "{args}");
    run(&["spice", "lp.cir", "--backend", "native"]);
    assert!(!p.join("args").exists(), "Docker was used");

    // a folder with PDKs, at the same path in the container
    let pdks = p.join("pdks");
    let set = format!("pdk = '{}'\n{docker}", pdks.display());
    write_rc("eda:1", &set);
    let o = run(&["spice", "lp.cir"]);
    assert!(stderr(&o).contains("docker.pdk: there is no folder"));
    fs::create_dir(&pdks).unwrap();
    let o = run(&["spice", "lp.cir"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let args = fs::read_to_string(p.join("args")).unwrap();
    assert!(
        args.contains(&format!(
            "-v {0}:{0}:ro --env PDK_ROOT={0}",
            pdks.display()
        )),
        "{args}"
    );
    write_rc("eda:1", docker);

    // the raw file must be in a folder the container sees
    let o = run(&["spice", "lp.cir", "-r", "/elsewhere/x.raw"]);
    assert!(
        stderr(&o).contains("with Docker the raw file"),
        "{}",
        stderr(&o)
    );

    // an image without ngspice
    write_rc("without:1", docker);
    let o = run(&["spice", "lp.cir"]);
    assert!(
        stderr(&o).contains("no ngspice in the Docker image without:1"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn plot_draws_derived_signals() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let rc = p.join("rc");
    fs::write(&rc, "version = 1\n").unwrap();
    fs::write(p.join("s.csv"), "time_ns,a,b\n0,1,0.5\n10,2,0.5\n20,4,1\n")
        .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(p)
            .env("RSVSIM_RC", &rc)
            .output()
            .unwrap()
    };
    let o = run(&[
        "--json",
        "plot",
        "--file",
        "s.csv",
        "--expr",
        "d=a-b",
        "--expr",
        "big=d > 1",
        "d",
        "big",
        "a",
        "-o",
        "x.svg",
    ]);
    assert!(o.status.success(), "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["lanes"], serde_json::json!(["d", "big", "a"]));
    assert!(
        fs::read_to_string(p.join("x.svg"))
            .unwrap()
            .contains(">big<")
    );

    let o = run(&[
        "plot", "--file", "s.csv", "--expr", "a=b", "a", "-o", "y.svg",
    ]);
    assert!(stderr(&o).contains("already a signal"), "{}", stderr(&o));
    let o = run(&[
        "plot", "--file", "s.csv", "--expr", "d=a-", "d", "-o", "y.svg",
    ]);
    assert!(stderr(&o).contains("--expr d=a-:"), "{}", stderr(&o));
    let o = run(&[
        "plot", "--file", "s.csv", "--expr", "a-b", "a", "-o", "y.svg",
    ]);
    assert!(stderr(&o).contains("NAME=EXPR"), "{}", stderr(&o));
    fs::write(p.join("ac.raw"), AC_RAW).unwrap();
    let o = run(&[
        "plot",
        "--file",
        "ac.raw",
        "--expr",
        "d=v(out)*2",
        "v(out)",
        "-o",
        "y.svg",
    ]);
    assert!(
        stderr(&o).contains("--expr works on time-domain data"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn calc_numbers_signals_and_prompt() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let rc = p.join("rc");
    fs::write(&rc, "version = 1\n").unwrap();
    fs::write(p.join("s.csv"), "time_us,v(a),i(r)\n0,0,2\n10,4,2\n").unwrap();
    let run = |args: &[&str], input: &str| {
        use std::io::Write;
        let mut c = Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(p)
            .env("RSVSIM_RC", &rc)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
        c.wait_with_output().unwrap()
    };
    assert_eq!(stdout(&run(&["calc", "2*8"], "")).trim(), "16");
    let o = run(&["calc", "a=10k", "1/(2*pi*a*1n)"], "");
    assert_eq!(
        stdout(&o).lines().collect::<Vec<_>>(),
        ["a=10k -> 10000", "1/(2*pi*a*1n) = 15915.4943092"]
    );
    let o = run(&["calc", "s.csv", "avg(v(a))"], "");
    assert_eq!(stdout(&o).trim(), "2 V", "{}", stderr(&o));
    let o = run(
        &["--json", "calc", "s.csv", "avg(v(a)*i(r))", "--from", "5us"],
        "",
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["results"][0]["value"], 6.0);
    assert_eq!(v["results"][0]["unit"], "W");
    let o = run(&["calc", "s.csv", "v(a)*2"], "");
    assert!(stdout(&o).contains("a signal"), "{}", stdout(&o));

    let o = run(&["calc", "s.csv"], "b = pp(v(a))\nb/2\nans+1\nquit\n9\n");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o).lines().collect::<Vec<_>>(), ["4 V", "2", "3"]);
    let o = run(&["calc"], "1/0\n1+1\n");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("not defined"));
    assert_eq!(stdout(&o).trim(), "2");

    let o = run(&["calc", "rms(v(x))"], "");
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("name a waveform file"),
        "{}",
        stderr(&o)
    );
    let o = run(&["calc", "--functions"], "");
    assert!(stdout(&o).contains("overshoot(x)"));
}

/// An MCP client on stdio: command lines run in their folder, and their
/// failures are tool errors.
#[test]
fn mcp_runs_command_lines() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    fs::copy(data("fifo.sv"), dir.path().join("fifo.sv")).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_rsvsim"))
        .arg("mcp")
        .env("RSVSIM_RC", dir.path().join("rc"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let calls = [
        serde_json::json!({
            "args": ["--json", "ports", "fifo.sv", "--top", "fifo"],
            "dir": dir.path(),
        }),
        serde_json::json!({ "args": ["calc"], "input": "2+3\nans*2" }),
        serde_json::json!({ "args": ["ports", "none.sv"], "dir": dir.path() }),
        serde_json::json!({ "args": ["run", "--watch"] }),
        serde_json::json!({ "args": ["help"], "dir": "no/such/folder" }),
    ];
    let mut to = c.stdin.take().unwrap();
    for (i, a) in calls.iter().enumerate() {
        let m = serde_json::json!({
            "jsonrpc": "2.0", "id": i, "method": "tools/call",
            "params": { "name": "run_command", "arguments": a },
        });
        writeln!(to, "{m}").unwrap();
    }
    drop(to);
    let o = c.wait_with_output().unwrap();
    let replies: Vec<(bool, String)> = stdout(&o)
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let r = &v["result"];
            let text = r["content"][0]["text"].as_str().unwrap().to_string();
            (r["isError"] == false, text)
        })
        .collect();
    assert_eq!(replies.len(), calls.len());
    for (r, (ok, says)) in replies.iter().zip([
        (true, "\"module\""),
        (true, "10"),
        (false, "none.sv"),
        (false, "never ends"),
        (false, "no such folder"),
    ]) {
        assert_eq!(r.0, ok, "{r:?}");
        assert!(r.1.contains(says), "{r:?}");
    }
}

#[test]
fn calc_measures_dc_and_ac() {
    let d = tempfile::tempdir().unwrap();
    // an inverter with a gain of -9, and a low-pass at 1 kHz
    let mut raw = String::from(
        "Title: t\nDate: d\nPlotname: DC transfer characteristic\n\
         Flags: real\nNo. Variables: 2\nNo. Points: 19\nVariables:\n\
         \t0\tv-sweep\tvoltage\n\t1\tv(out)\tvoltage\nValues:\n",
    );
    for k in 0..19 {
        let x = f64::from(k) / 10.0;
        let y = (0.9 - 9.0 * (x - 0.9)).clamp(0.0, 1.8);
        raw += &format!("{k}\t{x}\n\t{y}\n");
    }
    raw += "Title: t\nDate: d\nPlotname: AC Analysis\nFlags: complex\n\
            No. Variables: 2\nNo. Points: 101\nVariables:\n\
            \t0\tfrequency\tfrequency\n\t1\tv(out)\tvoltage\nValues:\n";
    for k in 0..101 {
        let f = 10f64.powf(f64::from(k) / 20.0);
        let r = f / 1e3;
        let m = 10.0 / (1.0 + r * r);
        raw += &format!("{k}\t{f},0\n\t{m},{}\n", -m * r);
    }
    std::fs::write(d.path().join("t.raw"), raw).unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(d.path())
            .output()
            .unwrap()
    };
    let out = |args: &[&str]| {
        let o = run(args);
        assert!(o.status.success(), "{args:?}: {o:?}");
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    };
    assert_eq!(out(&["calc", "t.raw", "trip(v(out))"]), "900 mV");
    let ac = |f: &[&str]| {
        let mut a = vec!["calc", "t.raw", "--analysis", "ac"];
        a.extend(f);
        out(&a)
    };
    assert_eq!(ac(&["pm(v(out))"]), "95.74 deg");
    let t = ac(&["a = ugf(v(out))", "a / 1k"]);
    assert!(t.ends_with("a / 1k = 9.95"), "{t}");
    let j = out(&["--json", "calc", "t.raw", "--analysis", "ac", "bw(v(out))"]);
    let j: serde_json::Value = serde_json::from_str(&j).unwrap();
    let bw = j["results"][0]["value"].as_f64().unwrap();
    assert!((bw / 1e3 - 1.0).abs() < 0.01, "{bw}");
    for bad in [
        &["calc", "t.raw", "bw(v(out))"][..],
        &["calc", "t.raw", "trip(v(out))", "--from", "1ns"],
        &["calc", "t.raw", "--analysis", "tran", "1"],
    ] {
        assert!(!run(bad).status.success(), "{bad:?}");
    }
}

#[test]
fn init_can_add_settings_for_one_project() {
    let home = tempfile::tempdir().unwrap();
    let d = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(d.path())
            .env_remove("RSVSIM_RC")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .output()
            .unwrap()
    };
    let rc = d.path().join(".rsvsimrc");
    let toml = d.path().join("rsvsim.toml");
    fs::write(home.path().join(".rsvsimrc"), "[build]\njobs = 3\n").unwrap();
    fs::write(d.path().join("tb.sv"), "module tb; endmodule\n").unwrap();
    // without --rc: only the project file
    assert!(run(&["init"]).status.success());
    assert!(toml.is_file() && !rc.exists());
    // a project already: --rc adds the settings and keeps rsvsim.toml
    fs::write(&toml, "# mine\n").unwrap();
    let o = run(&["init", "--rc"]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(fs::read_to_string(&toml).unwrap(), "# mine\n");
    // all off: the home file still counts, until a line is uncommented
    let shown = || stdout(&run(&["--json", "config", "show"]));
    assert!(shown().contains("user-rc") && !shown().contains("project-rc"));
    let text = fs::read_to_string(&rc).unwrap();
    assert!(text.contains("\n#jobs = 0\n"), "{text}");
    fs::write(&rc, text.replace("\n#jobs = 0\n", "\njobs = 5\n")).unwrap();
    assert!(shown().contains("project-rc"), "{}", shown());
    // never replaced, even with --force
    assert!(!run(&["init", "--rc", "--force"]).status.success());
    assert!(fs::read_to_string(&rc).unwrap().contains("\njobs = 5\n"));
    // both at once in a new project
    fs::remove_file(&rc).unwrap();
    fs::remove_file(&toml).unwrap();
    assert!(run(&["init", "--rc"]).status.success());
    assert!(toml.is_file() && rc.is_file());
}

/// Two runs of one circuit with other time steps, a wrong one, and what is
/// written from them.
#[test]
fn wave_compares_exports_and_measures_analog_results() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(p)
            .env("RSVSIM_RC", p.join("rc"))
            .output()
            .unwrap()
    };
    fs::write(p.join("rc"), "version = 1\n").unwrap();
    let raw = |name: &str, points: &[(f64, f64)]| {
        let mut t = format!(
            "Title: t\nDate: d\nPlotname: Transient Analysis\nFlags: real\n\
             No. Variables: 2\nNo. Points: {}\nVariables:\n\
             \t0\ttime\ttime\n\t1\tv(out)\tvoltage\nValues:\n",
            points.len()
        );
        for (k, (x, y)) in points.iter().enumerate() {
            t += &format!("{k}\t{x:e}\n\t{y:e}\n");
        }
        fs::write(p.join(name), t).unwrap();
    };
    raw("a.raw", &[(0.0, 0.0), (1e-6, 1.0), (4e-6, 1.0)]);
    raw(
        "b.raw",
        &[(0.0, 0.0), (3e-7, 0.3), (1e-6, 1.0), (4e-6, 1.0)],
    );
    raw("c.raw", &[(0.0, 0.0), (1e-6, 1.02), (4e-6, 1.02)]);
    raw("short.raw", &[(0.0, 0.0), (1e-6, 1.0), (2e-6, 1.0)]);
    let o = run(&["wave", "diff", "a.raw", "b.raw"]);
    assert!(o.status.success(), "{o:?}");
    assert!(stdout(&o).contains("within 0.1%"), "{}", stdout(&o));
    let o = run(&["wave", "diff", "a.raw", "c.raw"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("at most 20 mV off"), "{}", stdout(&o));
    let o = run(&["wave", "diff", "a.raw", "c.raw", "--tol", "30mV"]);
    assert!(o.status.success(), "{o:?}");
    let o = run(&["--json", "wave", "diff", "a.raw", "c.raw", "--tol", "5mV"]);
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["same"], false);
    let by = j["at_first"][0]["largest"]["difference"].as_f64().unwrap();
    assert!((by - 0.02).abs() < 1e-9, "{j}");
    let o = run(&["wave", "diff", "a.raw", "short.raw"]);
    assert!(stdout(&o).contains("were not compared"), "{}", stdout(&o));
    assert!(
        !run(&["wave", "diff", "a.raw", "b.raw", "--tol", "x"])
            .status
            .success()
    );

    // a table that compares equal, and one to the terminal
    let o = run(&["wave", "export", "--file", "a.raw", "-o", "a.csv"]);
    assert!(o.status.success(), "{o:?}");
    assert!(run(&["wave", "diff", "a.raw", "a.csv"]).status.success());
    let o = run(&[
        "wave", "export", "v(out)", "--file", "a.raw", "--step", "1us",
    ]);
    assert_eq!(stdout(&o).lines().count(), 6, "{o:?}");
    let o = run(&["wave", "export", "--file", "a.raw", "-o", "a.raw"]);
    assert!(!o.status.success());

    // sources; a netlist of the user stays
    let pwl = ["wave", "export", "--file", "a.raw", "-o"];
    let to = |f: &'static str| run(&[&pwl[..], &[f]].concat());
    assert!(to("w.cir").status.success());
    assert!(to("w.cir").status.success(), "its own file may be replaced");
    let text = fs::read_to_string(p.join("w.cir")).unwrap();
    assert!(text.contains("V_out out 0 PWL("), "{text}");
    fs::write(p.join("mine.cir"), "* mine\n").unwrap();
    assert!(!to("mine.cir").status.success());
    assert_eq!(fs::read_to_string(p.join("mine.cir")).unwrap(), "* mine\n");
    assert!(!to("a.png").status.success());

    // .meas lines, on the raw file and on the table
    fs::write(
        p.join("rc.cir"),
        "* rc\n.param half=0.5\n.meas tran t WHEN v(out)=half\n\
         .meas tran big MAX v(out)\n",
    )
    .unwrap();
    for f in ["a.raw", "a.csv"] {
        let o = run(&["--json", "wave", "meas", "rc.cir", f]);
        assert!(o.status.success(), "{o:?}");
        let j: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        let t = j["results"][0]["value"].as_f64().unwrap();
        assert!((t - 5e-7).abs() < 1e-15, "{j}");
        assert_eq!(j["results"][1]["value"], 1.0);
    }
    fs::write(p.join("bad.cir"), "* x\n.meas ac x MAX v(out)\n").unwrap();
    let o = run(&["wave", "meas", "bad.cir", "a.raw"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("no ac analysis"), "{}", stdout(&o));
}

#[test]
fn wave_spectrum_reads_a_converter() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(p)
            .env("RSVSIM_RC", p.join("rc"))
            .output()
            .unwrap()
    };
    fs::write(p.join("rc"), "version = 1\n").unwrap();
    // 1024 samples of an 8-bit two's complement converter at 1 MHz
    let mut vcd = String::from(
        "$timescale 1ns $end\n$scope module t $end\n\
         $var wire 1 ! clk $end\n$var wire 8 # code [7:0] $end\n\
         $upscope $end\n$enddefinitions $end\n#0\n0!\nb0 #\n",
    );
    for i in 0..1024u32 {
        let x = std::f64::consts::TAU * 101.0 * f64::from(i) / 1024.0;
        let code = (127.0 * x.sin()).round() as i8;
        let t = 1000 * (i + 1);
        vcd += &format!("#{}\nb{:08b} #\n", t - 200, code as u8);
        vcd += &format!("#{t}\n1!\n#{}\n0!\n", t + 500);
    }
    fs::write(p.join("adc.vcd"), vcd).unwrap();
    let o = run(&[
        "--json",
        "wave",
        "spectrum",
        "--file",
        "adc.vcd",
        "--expr",
        "s=signed(code)",
        "s",
        "--clock",
        "clk",
        "-o",
        "s.raw",
    ]);
    assert!(o.status.success(), "{o:?}");
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let s = &v["signals"][0];
    assert_eq!(s["samples"], 1024);
    let near = |v: &serde_json::Value, want: f64, by: f64| {
        let v = v.as_f64().unwrap();
        assert!((v - want).abs() < by, "{v} is not {want}");
    };
    near(&s["enob"], 8.0, 0.2);
    near(&s["freq"], 101.0 / 1024.0 * 1e6, 20.0);
    near(&s["amplitude"], 127.0, 0.5);
    // the result is an analysis like any other
    let o = run(&["calc", "s.raw", "ymax(s)"]);
    assert!(stdout(&o).starts_with("126.") || stdout(&o).starts_with("127"));
    let o = run(&[
        "wave", "spectrum", "--file", "adc.vcd", "code", "-o", "adc.vcd",
    ]);
    assert!(stderr(&o).contains("the file it reads"), "{o:?}");
    let o = run(&[
        "wave", "spectrum", "--file", "adc.vcd", "code", "--window", "x",
    ]);
    assert!(stderr(&o).contains("blackman"), "{o:?}");
}

#[test]
fn wave_eye_reads_a_clock_and_data() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(p)
            .env("RSVSIM_RC", p.join("rc"))
            .output()
            .unwrap()
    };
    fs::write(p.join("rc"), "version = 1\n").unwrap();
    // a 100 MHz clock whose rising edges are 0 and 100 ps late in turn
    let mut vcd = String::from(
        "$timescale 1ps $end\n$scope module t $end\n\
         $var wire 1 ! clk $end\n$upscope $end\n$enddefinitions $end\n#0\n0!\n",
    );
    for i in 0..200 {
        let t = 10_000 * (i + 1);
        vcd += &format!("#{}\n1!\n#{}\n0!\n", t + 100 * (i % 2), t + 5000);
    }
    fs::write(p.join("clk.vcd"), vcd).unwrap();
    let o = run(&["--json", "wave", "eye", "--file", "clk.vcd", "clk"]);
    assert!(o.status.success(), "{o:?}");
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let c = &v["signals"][0]["clock"];
    let near = |v: &serde_json::Value, want: f64, by: f64| {
        let v = v.as_f64().unwrap();
        assert!((v - want).abs() < by, "{v} is not {want}");
    };
    near(&c["period_s"], 10e-9, 2e-12);
    near(&c["period_jitter_rms_s"], 100e-12, 1e-12);
    near(&c["cycle_to_cycle_max_s"], 200e-12, 1e-12);
    let o = run(&["calc", "clk.vcd", "ccjitter(clk)"]);
    assert!(stdout(&o).starts_with("200 ps"), "{o:?}");
    let o = run(&[
        "wave", "eye", "--file", "clk.vcd", "clk", "--rate", "200meg", "-o",
        "eye.csv",
    ]);
    assert!(stdout(&o).contains("Period jitter"), "{o:?}");
    let t = fs::read_to_string(p.join("eye.csv")).unwrap();
    // the last edge is the end of the file
    assert_eq!(t.lines().count(), 400);
    let o = run(&["wave", "eye", "--file", "clk.vcd", "clk", "-o", "a.txt"]);
    assert!(stderr(&o).contains(".svg"), "{o:?}");
}

/// A folder with its own settings and functions, and rsvsim in it.
fn bench() -> (tempfile::TempDir, impl Fn(&[&str]) -> std::process::Output) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().to_path_buf();
    fs::write(p.join("rc"), "version = 1\n").unwrap();
    let run = move |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(&p)
            .env("RSVSIM_RC", p.join("rc"))
            .env("RSVSIM_FUNCTIONS", p.join("functions"))
            .output()
            .unwrap()
    };
    (d, run)
}

#[test]
fn own_functions_are_kept() {
    let (d, run) = bench();
    let o = run(&["calc", "--define", "half(x) = x / 2"]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(stdout(&run(&["calc", "half(half(10))"])).trim(), "2.5");
    assert!(stdout(&run(&["calc", "--functions"])).contains("half(x) = x / 2"));
    // one for this command only
    let o = run(&["calc", "twice(x) = 2*x", "twice(4)"]);
    assert!(stdout(&o).contains('8'), "{o:?}");
    assert!(!run(&["calc", "twice(4)"]).status.success());
    assert!(!run(&["calc", "--define", "avg(x) = x"]).status.success());
    assert!(run(&["calc", "--undefine", "half"]).status.success());
    assert!(!run(&["calc", "half(1)"]).status.success());
    // a wrong line in the file is said, and stops nothing
    fs::write(d.path().join("functions"), "nonsense\nok(x) = x\n").unwrap();
    let o = run(&["calc", "ok(3)"]);
    assert_eq!(stdout(&o).trim(), "3");
    assert!(stderr(&o).contains("functions:1"), "{o:?}");
}

#[test]
fn a_signal_is_drawn_over_another() {
    let (d, run) = bench();
    fs::write(
        d.path().join("a.csv"),
        "time (ns),x,y\n0,0,0\n1,1,3\n2,2,1\n3,0,0\n",
    )
    .unwrap();
    let o = run(&["plot", "--file", "a.csv", "y", "--vs", "x", "-o", "a.svg"]);
    assert!(o.status.success(), "{o:?}");
    let t = fs::read_to_string(d.path().join("a.svg")).unwrap();
    assert!(t.contains(">x</text>") && t.contains(">y</text>"));
    let o = run(&["plot", "--file", "a.csv", "y", "--vs", "z"]);
    assert!(!o.status.success());
}

#[test]
fn a_sweep_measures_every_run() {
    let (d, run) = bench();
    let net = "* rc\n.param rl=1k\nv1 in 0 pulse(0 1 1u 1n 1n 50u 100u)\n\
               r1 in out {rl}\nc1 out 0 1n\n.tran 10n 30u\n\
               .meas tran tr trig v(out) val=0.1 rise=1 \
               targ v(out) val=0.9 rise=1\n.end\n";
    fs::write(d.path().join("rc.cir"), net).unwrap();
    // mistakes show without ngspice
    for bad in [
        &["sweep", "rc.cir", "-p", "rx=1,2"][..],
        &["sweep", "rc.cir", "-p", "rl=1:2"],
        &["sweep", "rc.cir", "-p", "rl=1,2", "-p", "RL=3"],
        &["sweep", "rc.cir", "-p", "rl=1,2", "-o", "a.txt"],
        &["sweep", "rc.cir", "-p", "rl=1,2", "-o", "rc.raw"],
        &["sweep", "rc.cir", "-p", "rl=1,2", "--vision"],
    ] {
        assert!(!run(bad).status.success(), "{bad:?}");
    }
    let Ok(ngspice) = std::env::var("RSVSIM_TEST_NGSPICE") else {
        eprintln!("skipped: RSVSIM_TEST_NGSPICE is not set");
        return;
    };
    let rc = format!("version = 1\ntools.ngspice = '{ngspice}'\n");
    fs::write(d.path().join("rc"), rc).unwrap();
    let o = run(&[
        "--json",
        "sweep",
        "rc.cir",
        "-p",
        "rl=1k,2k",
        "-p",
        "c1=1n,3n",
        "-m",
        "top=ymax(v(out))",
        "-o",
        "out/r.raw",
    ]);
    assert!(o.status.success(), "{o:?}");
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let runs = v["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 4);
    for (r, tau) in runs.iter().zip([1e-6, 2e-6, 3e-6, 6e-6]) {
        // ln(9) time constants
        let tr = r["measured"]["tr"]["value"].as_f64().unwrap();
        assert!((tr / (2.1972 * tau) - 1.0).abs() < 0.01, "{r}");
        assert_eq!(r["measured"]["top"]["unit"], "V");
    }
    // the result opens as an analysis, a curve for each c1
    let o = run(&["calc", "out/r.raw", "value(tr, 1.5k)"]);
    let t = stdout(&o);
    assert!(t.contains("c1=1 n") && t.contains("c1=3 n"), "{o:?}");
    // nothing is left beside the circuit, which is as it was
    let left: Vec<_> = fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.contains("tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(fs::read_to_string(d.path().join("rc.cir")).unwrap(), net);
    // a value that can't be measured is said, the others are written
    let o = run(&["sweep", "rc.cir", "-p", "rl=1k,900k", "-o", "r.csv"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("rl=900k: tr"), "{o:?}");
    let t = fs::read_to_string(d.path().join("r.csv")).unwrap();
    assert!(
        t.starts_with("rl,tr\n1k,2.1") && t.ends_with("900k,\n"),
        "{t}"
    );
}

/// Circuits of other simulators, results after a run, and `--save`, with the
/// real ngspice.
#[test]
fn spice_runs_other_circuits_and_shows_results() {
    let Ok(ngspice) = std::env::var("RSVSIM_TEST_NGSPICE") else {
        eprintln!("skipped: RSVSIM_TEST_NGSPICE is not set");
        return;
    };
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let home = p.join("home");
    fs::create_dir(&home).unwrap();
    let rc = p.join("rc");
    fs::write(
        &rc,
        format!("version = 1\n[tools]\nngspice = '{ngspice}'\n"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rsvsim"))
            .args(args)
            .current_dir(p)
            .env("RSVSIM_RC", &rc)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .output()
            .unwrap()
    };
    let write = |name: &str, text: &str| fs::write(p.join(name), text).unwrap();

    // HSPICE: formulas in double quotes, in the .meas line too
    let inv = "* inverter\n.param vdd=1.8 wn=\"2*1u\"\nvdd vdd 0 vdd\n\
        vin in 0 pulse(0 vdd 0 10p 10p 1n 2n)\nmn out in 0 0 n w=wn l=0.18u\n\
        mp out in vdd vdd p w=\"2*wn\" l=0.18u\ncl out 0 \"10f*(1+1)\"\n\
        .model n nmos level=1 vto=0.4 kp=200u\n.model p pmos level=1 vto=-0.4 kp=80u\n\
        .tran 10p 4n\n\
        .measure tran tphl trig v(in) val=\"vdd/2\" rise=1 targ v(out) val=\"vdd/2\" fall=1\n.end\n";
    write("inv.sp", inv);
    let o = run(&["spice", "inv.sp"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("--compat hspice"), "{}", stderr(&o));
    let o = run(&["spice", "inv.sp", "--compat", "hspice"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stderr(&o).contains("w='2*wn'"), "{}", stderr(&o));
    assert!(
        stdout(&o).contains("tphl                = "),
        "{}",
        stdout(&o)
    );
    assert_eq!(fs::read_to_string(p.join("inv.sp")).unwrap(), inv);

    // LTspice
    let lt = "* x\nV1 in 0 SINE(0 1 1k)\nR1 in out 1k\nC1 out 0 100n\n\
        B1 b 0 V=if(V(out)>0,V(out),0)\nR2 b 0 1Meg\n.tran 0 2m 0 1u\n.backanno\n.end\n";
    write("lt.net", lt);
    let o = run(&["spice", "lt.net"]);
    assert!(stderr(&o).contains("--compat ltspice"), "{}", stderr(&o));
    let o = run(&["spice", "lt.net", "--compat", "ltspice"]);
    assert!(o.status.success(), "{}", stderr(&o));
    // a mode in .spiceinit wins, which is told
    fs::write(home.join(".spiceinit"), "set ngbehavior=hsa\n").unwrap();
    let o = run(&["spice", "lt.net", "--compat", "ltspice"]);
    assert!(stderr(&o).contains("take that line out"), "{}", stderr(&o));
    fs::remove_file(home.join(".spiceinit")).unwrap();

    write("s.scs", "simulator lang=spectre\nR1 (a 0) resistor r=1k\n");
    let o = run(&["spice", "s.scs"]);
    assert!(stderr(&o).contains("s.scs:1: this is a Spectre circuit"));

    // values, measurements and saved signals
    let rc =
        "* rc\nv1 in 0 dc 1 ac 1 sin(0 1 1meg)\nr1 in out 1k\nc1 out 0 1n\n";
    write(
        "dc.cir",
        &format!("{rc}.op\n.tf v(out) v1\n.pz in 0 out 0 vol pz\n.end\n"),
    );
    let o = run(&["spice", "dc.cir"]);
    let text = stdout(&o);
    for want in [
        "v(out)                      = 1 V",
        "pole(1)                     = -1 Mrad/s",
        "v1#Input_impedance          = 1e20 Ω",
        "output_impedance_at_V(out)  = 1 kΩ",
    ] {
        assert!(text.contains(want), "{want}\n{text}{}", stderr(&o));
    }
    write(
        "tr.cir",
        &format!(
            "{rc}.tran 10n 3u\n.meas tran vmax MAX v(out)\n.four 1meg v(out)\n.end\n"
        ),
    );
    let o = run(&[
        "--json",
        "spice",
        "tr.cir",
        "--save",
        "i(v1)",
        "--save",
        "v(nosuch)",
    ]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["measures"][0]["name"], "vmax", "{v}");
    assert!(v["measures"][0]["value"].as_f64().unwrap() > 0.1, "{v}");
    let notes = v["notes"].to_string();
    assert!(
        notes.contains("no `v(nosuch)`") && notes.contains(".four"),
        "{notes}"
    );
    let raw = fs::read(p.join("tr.raw")).unwrap();
    let head = String::from_utf8_lossy(&raw[..400]).into_owned();
    assert!(!head.contains("v(in)") && head.contains("i(v1)"), "{head}");

    // points that ngspice writes more than once
    write(
        "int.cir",
        &format!("{rc}.options interp\n.tran 100n 3u\n.end\n"),
    );
    run(&["spice", "int.cir"]);
    let o = run(&["plot", "--file", "int.raw", "v(out)", "-o", "i.svg"]);
    assert!(o.status.success(), "{}", stderr(&o));

    // a sweep of an LTspice circuit; no copy is left
    let o = run(&[
        "sweep",
        "lt.net",
        "-p",
        "r1=1k,2k",
        "-m",
        "m=ymax(v(out))",
        "--compat",
        "ltspice",
    ]);
    assert!(o.status.success(), "{}", stderr(&o));
    let left = fs::read_dir(p).unwrap().flatten();
    for f in left {
        let name = f.file_name().to_string_lossy().into_owned();
        assert!(!name.contains(".tmp"), "{name}");
    }
}

/// The circuits of `examples/spice-compat`: ngspice needs `--compat` for each,
/// and measures what their README says.
#[test]
fn spice_compat_examples_run() {
    let Ok(ngspice) = std::env::var("RSVSIM_TEST_NGSPICE") else {
        eprintln!("skipped: RSVSIM_TEST_NGSPICE is not set");
        return;
    };
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/spice-compat");
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let rc = p.join("rc");
    fs::write(
        &rc,
        format!("version = 1\n[tools]\nngspice = '{ngspice}'\n"),
    )
    .unwrap();
    for (name, files, want) in [
        (
            "hspice",
            &["inverter.sp", "models.lib"][..],
            &[("tphl", 18.4e-12), ("tplh", 20.3e-12)],
        ),
        (
            "ltspice",
            &["rectifier.net"],
            &[("vpeak", 4.4), ("ripple", 0.77)],
        ),
        (
            "pspice",
            &["chopper.cir"],
            &[("vout", 4.5), ("ripple", 31e-3)],
        ),
    ] {
        for f in files {
            fs::copy(from.join(name).join(f), p.join(f)).unwrap();
        }
        let run = |more: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_rsvsim"))
                .args(["--json", "spice", files[0]])
                .args(more)
                .current_dir(p)
                .env("RSVSIM_RC", &rc)
                .env("HOME", p)
                .env("USERPROFILE", p)
                .output()
                .unwrap()
        };
        assert!(!run(&[]).status.success(), "{name} runs without --compat");
        let o = run(&["--compat", name]);
        assert!(o.status.success(), "{}", stderr(&o));
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        for (k, (measure, value)) in want.iter().enumerate() {
            let m = &v["measures"][k];
            assert_eq!(m["name"], *measure, "{v}");
            let got = m["value"].as_f64().unwrap();
            assert!((got / value - 1.0).abs() < 0.1, "{measure}: {got}");
        }
    }
}
