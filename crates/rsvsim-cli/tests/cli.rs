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
