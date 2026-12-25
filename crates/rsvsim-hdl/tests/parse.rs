use std::path::{Path, PathBuf};

use rsvsim_hdl::{Direction, ParseOptions, parse_file, select_module};

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

#[test]
fn ansi_module_with_parameters() {
    let modules =
        parse_file(&data("fifo.sv"), &ParseOptions::default()).unwrap();
    assert_eq!(modules.len(), 2);
    let fifo = select_module(&modules, Some("fifo")).unwrap();
    assert_eq!(fifo.style, "ansi");
    let names: Vec<_> = fifo.ports.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "clk", "rst_n", "wdata", "we", "rdata", "count", "full", "empty"
        ]
    );
    let wdata = &fifo.ports[2];
    assert_eq!(wdata.direction, Some(Direction::Input));
    assert_eq!(wdata.width, Some(8));
    let count = &fifo.ports[5];
    assert_eq!(
        (count.msb, count.lsb, count.width),
        (Some(4), Some(0), Some(5))
    );
    // `empty` inherits `output logic` from `full`
    assert_eq!(fifo.ports[7].direction, Some(Direction::Output));
    let aw = fifo.parameters.iter().find(|p| p.name == "AW").unwrap();
    assert_eq!(aw.value, Some(4));
}

#[test]
fn parameter_override() {
    let mut opts = ParseOptions::default();
    opts.params.insert("W".into(), 32);
    let modules = parse_file(&data("fifo.sv"), &opts).unwrap();
    let fifo = select_module(&modules, Some("fifo")).unwrap();
    assert_eq!(fifo.ports[2].width, Some(32));
    assert!(
        fifo.parameters
            .iter()
            .any(|p| p.name == "W" && p.overridden)
    );
}

#[test]
fn non_ansi_module() {
    let modules =
        parse_file(&data("fifo.sv"), &ParseOptions::default()).unwrap();
    let c = select_module(&modules, Some("counter")).unwrap();
    assert_eq!(c.style, "non-ansi");
    assert_eq!(c.ports.len(), 3);
    assert_eq!(c.ports[2].width, Some(8));
    assert_eq!(c.ports[2].direction, Some(Direction::Output));
}

#[test]
fn choosing_a_module() {
    let modules =
        parse_file(&data("fifo.sv"), &ParseOptions::default()).unwrap();
    let err = select_module(&modules, None).unwrap_err();
    assert!(err.message.contains("choose one with --top"), "{err}");
    let err = select_module(&modules, Some("nope")).unwrap_err();
    assert!(err.message.contains("fifo, counter"), "{err}");
}

#[test]
fn syntax_error_has_location() {
    let err =
        parse_file(&data("bad.sv"), &ParseOptions::default()).unwrap_err();
    // sv-parser reports the start of the declaration it could not parse
    // (the port before the missing comma), so line 2 or 3 is acceptable.
    assert!(matches!(err.line, Some(2 | 3)), "{err}");
    assert!(err.to_string().contains("bad.sv:"), "{err}");
    assert!(err.message.contains("syntax error"), "{err}");
}

#[test]
fn missing_file() {
    let err =
        parse_file(&data("nope.sv"), &ParseOptions::default()).unwrap_err();
    assert!(err.message.contains("can't read file"), "{err}");
}
