//! `rsvsim run --example`: the counter of `examples/counter`, kept in the
//! program, so a new installation can be tried without cloning the
//! repository.

use std::{fs, path::Path};

const FOLDER: &str = "counter";

const FILES: &[(&str, &str)] = &[
    (
        "rsvsim.toml",
        include_str!("../../../examples/counter/rsvsim.toml"),
    ),
    (
        "rtl/counter.sv",
        include_str!("../../../examples/counter/rtl/counter.sv"),
    ),
    (
        "tb/tb_counter.sv",
        include_str!("../../../examples/counter/tb/tb_counter.sv"),
    ),
];

/// Go to `./counter`, writing the example there first. An example that is
/// already there is used as it is, with the user's changes.
pub fn enter() -> Result<(), String> {
    let new = write(Path::new("."))?;
    std::env::set_current_dir(FOLDER)
        .map_err(|e| format!("can't open {FOLDER}: {e}"))?;
    eprintln!(
        "{} example in the folder `{FOLDER}`",
        if new { "wrote the" } else { "using the" }
    );
    Ok(())
}

/// What to try next, after a successful run.
pub fn next_steps() {
    eprintln!(
        "\nNext:\n  cd {FOLDER}\n  rsvsim vision    explore the waves in a window\n  \
         rsvsim run       after you change tb/tb_counter.sv or rtl/counter.sv"
    );
}

/// True if the example was written, false if it was already there.
fn write(parent: &Path) -> Result<bool, String> {
    let dir = parent.join(FOLDER);
    if FILES.iter().all(|(name, _)| dir.join(name).is_file()) {
        return Ok(false);
    }
    // never mix the example into something else
    if dir.exists() {
        return Err(format!(
            "`{FOLDER}` already exists here and isn't the example; run this in another folder"
        ));
    }
    for (name, text) in FILES {
        let path = dir.join(name);
        let write = || {
            if let Some(up) = path.parent() {
                fs::create_dir_all(up)?;
            }
            fs::write(&path, text)
        };
        write().map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_once_and_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(write(d.path()), Ok(true));
        let tb = d.path().join("counter/tb/tb_counter.sv");
        assert!(fs::read_to_string(&tb).unwrap().contains("PASS"));
        fs::write(&tb, "changed").unwrap();
        assert_eq!(write(d.path()), Ok(false));
        assert_eq!(fs::read_to_string(&tb).unwrap(), "changed");
        // some other `counter`
        fs::remove_file(&tb).unwrap();
        assert!(write(d.path()).unwrap_err().contains("another folder"));
        assert!(!tb.exists());
    }
}
