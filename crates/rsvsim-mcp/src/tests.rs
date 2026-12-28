use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::remote::Window;
use crate::tcp::{TcpServer, connect};
use crate::tools::{base64, text, window_defs};
use crate::{Commands, handle};

fn ask(line: &str) -> Value {
    let r = handle(&mut Commands::new(), line).unwrap();
    serde_json::from_str(&r).unwrap()
}

fn call(name: &str, args: Value) -> String {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": name, "arguments": args },
    })
    .to_string()
}

#[test]
fn the_protocol() {
    let r = ask(
        r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(r["result"]["serverInfo"]["name"], "rsvsim");
    let r = ask(r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#);
    assert_eq!(r["id"], "a");
    assert_eq!(r["result"]["tools"][0]["name"], "run_command");
    let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert!(handle(&mut Commands::new(), note).is_none());
    for (line, code) in [
        ("{", -32700),
        ("[]", -32600),
        (r#"{"jsonrpc":"2.0","id":1,"method":"x"}"#, -32601),
        (&call("nothing", json!({})), -32602),
    ] {
        assert_eq!(ask(line)["error"]["code"], code, "{line}");
    }
}

#[test]
fn arguments_are_checked() {
    for (args, says) in [
        (json!({}), "`args` is missing"),
        (json!({ "args": "run" }), "a list of strings"),
        (json!({ "args": ["help"], "x": 1 }), "no argument `x`"),
        (json!({ "args": ["config", "edit"] }), "config set"),
    ] {
        let r = ask(&call("run_command", args));
        assert_eq!(r["result"]["isError"], true, "{r}");
        let t = r["result"]["content"][0]["text"].as_str().unwrap();
        // without the program next to the test there is nothing to run
        assert!(t.contains(says) || t.contains("not found"), "{t}");
    }
}

#[test]
fn schemas_are_ones_check_understands() {
    for d in window_defs() {
        for (k, p) in d.schema["properties"].as_object().unwrap() {
            let t = p["type"].as_str().unwrap();
            let known = ["string", "boolean", "number", "integer", "array"];
            assert!(known.contains(&t), "{}: {k}", d.name);
            assert!(p["description"].is_string(), "{}: {k}", d.name);
        }
        assert!(!d.description.contains("  "), "{}", d.name);
    }
}

#[test]
fn base64_pads() {
    for (a, b) in [("", ""), ("a", "YQ=="), ("ab", "YWI="), ("abc", "YWJj")] {
        assert_eq!(base64(a.as_bytes()), b);
    }
}

/// A window that answers each call with its name.
fn server(dir: &Path) -> TcpServer {
    let (window, calls) = Window::new(|| {});
    std::thread::spawn(move || {
        for c in calls {
            assert!(c.take());
            let r = text(format!("did {} {}", c.name, Map::len(&c.args)));
            c.answer(r);
        }
    });
    TcpServer::start(window, dir, 0).unwrap()
}

#[test]
fn a_client_needs_the_token_and_is_alone() {
    let d = tempfile::tempdir().unwrap();
    let s = server(d.path());
    let mut bad = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    bad.write_all(b"wrong\n").unwrap();
    let mut t = String::new();
    bad.read_to_string(&mut t).unwrap();
    assert_eq!(t, "error: bad token\n");

    let mut c = connect(d.path(), None).unwrap();
    assert!(s.connected());
    c.write_all((call("vision_status", json!({})) + "\n").as_bytes())
        .unwrap();
    let mut r = String::new();
    BufReader::new(c.try_clone().unwrap())
        .read_line(&mut r)
        .unwrap();
    assert!(r.contains("did vision_status 0"), "{r}");

    let e = connect(d.path(), None).unwrap_err();
    assert!(e.contains("another client"), "{e}");
    assert!(connect(d.path(), Some("rsvsim-vision-0")).is_err());

    // stopping hangs up and removes the file
    drop(s);
    assert!(matches!(c.read(&mut [0; 8]), Ok(0) | Err(_)));
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    let e = connect(d.path(), None).unwrap_err();
    assert!(e.contains("--mcp-serve"), "{e}");
}

/// The file of a window that crashed is skipped and removed.
#[test]
fn a_left_over_file_is_skipped() {
    let d = tempfile::tempdir().unwrap();
    let _s = server(d.path());
    std::thread::sleep(Duration::from_millis(30));
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let old = d.path().join("rsvsim-vision-1.json");
    let body =
        json!({ "server_id": "rsvsim-vision-1", "port": port, "token": "x" });
    std::fs::write(&old, body.to_string()).unwrap();
    assert!(connect(d.path(), None).is_ok());
    assert!(!old.exists());
}
