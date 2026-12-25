//! P8d: `rsvsim-vision --live` drives a debugger that speaks the
//! `rsvsim debug --machine` protocol. Here a small shell script stands in
//! for it, so the test needs no Verilator.

#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

const FAKE: &str = r#"#!/bin/sh
echo '{"ready":{"top":"tb","unit_zs":"1000000000000","time":0,"signals":[["TOP.tb.clk",1],["TOP.tb.q",4],["TOP.tb.u.q",4]],"sources":["SRC"]}}'
echo '{"changes":[[0,0,"0"],[1,0,"0000"],[2,0,"0000"]]}'
t=0
while read -r cmd rest; do
  case "$cmd" in
    step)
      t=$((t + 5))
      echo "{\"changes\":[[0,$t,\"1\"],[1,$t,\"0011\"],[2,$t,\"0011\"]]}"
      echo "{\"stop\":{\"time\":$t,\"slot\":1,\"reason\":\"step\"}}"
      echo "{\"say\":\"at $t ns\"}"
      echo "{\"done\":{\"ok\":true,\"time\":$t,\"slot\":1,\"running\":true,\"points\":[]}}"
      ;;
    b)
      echo "{\"say\":\"breakpoint 1: $rest\"}"
      echo "{\"done\":{\"ok\":true,\"time\":$t,\"slot\":1,\"running\":true,\"points\":[{\"id\":1,\"kind\":\"break\",\"text\":\"$rest\"}]}}"
      ;;
    c)
      echo 'tb says hello'
      echo '{"stop":{"time":7,"slot":2,"reason":"stop","file":"SRC","line":3}}'
      echo '{"done":{"ok":true,"time":7,"slot":2,"running":true,"points":[{"id":1,"kind":"break","text":"q==3"}]}}'
      ;;
    quit) echo '{"done":{"ok":true,"quit":true}}'; exit 0 ;;
    *)
      echo "{\"error\":\"unknown command $cmd\"}"
      echo "{\"done\":{\"ok\":false,\"time\":$t,\"slot\":1,\"running\":true,\"points\":[]}}"
      ;;
  esac
done
"#;

const TB: &str = "module tb;
  logic clk; logic [3:0] q;
  sub u(.q(q));
  initial $stop;
endmodule
module sub(output logic [3:0] q);
  assign q = 3;
endmodule
";

#[test]
fn live_check_runs_commands_and_maps_sources() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("tb.sv");
    fs::write(&src, TB).unwrap();
    let fake = d.path().join("fake debugger.sh");
    fs::write(&fake, FAKE.replace("SRC", &src.display().to_string())).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_rsvsim-vision"))
        .args(["--live", "--check", "--run", "step", "--run", "b q==3"])
        .args([
            "--run",
            "nope",
            "--run",
            "!echo from-shell; echo oops >&2; exit 3",
        ])
        .args(["--run", "!ls", "--run", "c", "--"])
        .current_dir(d.path())
        .arg(&fake)
        .output()
        .unwrap();
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert!(o.status.success(), "{out}\n{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["live"], "tb", "{v}");
    assert_eq!(v["time"], "7 ns", "{v}");
    assert_eq!(v["status"], "at 7 ns · slot 2 · $stop at tb.sv:3", "{v}");
    assert_eq!(v["points"][0]["text"], "q==3", "{v}");
    let lanes = v["lanes"].as_array().unwrap();
    assert_eq!(lanes.len(), 3, "{v}");
    assert_eq!(lanes[1]["name"], "TOP.tb.q");
    assert_eq!(lanes[1]["value"], "3");
    assert_eq!(lanes[1]["changes"], 2);
    let console: Vec<&str> = v["console"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    for want in [
        "Cmd: step",
        "Say: at 5 ns",
        "Error: error: unknown command nope",
        "Out: tb says hello",
        // `!` runs in the shell, in the folder the window started in
        "Cmd: !echo from-shell; echo oops >&2; exit 3",
        "Out: from-shell",
        "Say: oops",
        "Error: exit status 3",
        "Out: tb.sv",
    ] {
        assert!(console.contains(&want), "missing {want}: {console:?}");
    }
    // the debugger command after the shell commands ran after them
    let pos = |w: &str| console.iter().position(|c| *c == w).unwrap();
    assert!(pos("Out: tb.sv") < pos("Cmd: c"), "{console:?}");

    // a debugger that never gets ready is an error, not a hang
    let o = Command::new(env!("CARGO_BIN_EXE_rsvsim-vision"))
        .args(["--live", "--check", "--", "/bin/echo", "build failed"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(
        String::from_utf8_lossy(&o.stderr)
            .contains("exited before it was ready"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}
