//! `rsvsim test`: run the Rust tests (`#[verilog]` structs, Rust-test mode)
//! of the crate in this folder with `cargo test`. The Marlin runtime in
//! those tests reads `.rsvsimrc` itself (compiler, Verilator).

use std::{path::Path, process::ExitCode};

use crate::{output::CmdResult, sim::Global};

/// The folder with a `Cargo.toml`, here or above.
fn crate_root(start: &Path) -> Option<&Path> {
    start.ancestors().find(|d| d.join("Cargo.toml").is_file())
}

pub fn run(g: Global, args: &[String]) -> CmdResult {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("can't read the current folder: {e}"))?;
    let Some(root) = crate_root(&cwd) else {
        return Err(
            "no Cargo.toml here or above: `rsvsim test` runs the Rust tests of a crate \
             (`#[verilog]` structs). For SystemVerilog testbenches use `rsvsim test-sv`"
                .into(),
        );
    };
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    if g.verbose {
        eprintln!("$ cargo test {} (in {})", args.join(" "), root.display());
    }
    let status = std::process::Command::new(&cargo)
        .arg("test")
        .args(args)
        .current_dir(&cwd)
        .status()
        .map_err(|e| {
            format!(
                "can't run cargo ({e}); install Rust from https://rustup.rs to run Rust tests"
            )
        })?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(c) => ExitCode::from(u8::try_from(c).unwrap_or(1)),
        None => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_crate_above() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        assert_eq!(crate_root(&d.path().join("a/b")), None);
        std::fs::write(d.path().join("a/Cargo.toml"), "").unwrap();
        assert_eq!(
            crate_root(&d.path().join("a/b")),
            Some(d.path().join("a").as_path())
        );
    }
}
