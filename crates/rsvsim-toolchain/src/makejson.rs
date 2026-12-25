//! Read the file Verilator writes with `--make json` (`<Mdir>/<prefix>.json`).
//!
//! Schema recorded from Verilator 5.054 in `docs/make-json.md`. Verilator
//! leaves out every list that is empty, so all lists default to empty here.

use std::{fs, path::Path, path::PathBuf};

use serde::Deserialize;

/// The schema version this reader understands.
pub const SUPPORTED_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MakeJson {
    pub version: u32,
    #[serde(default)]
    pub system: System,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub sources: Sources,
    /// Only with `--hierarchical`; rSVsim doesn't build these yet.
    #[serde(default)]
    pub submodules: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct System {
    #[serde(default)]
    pub verilator_root: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Options {
    /// `-CFLAGS` from the command line, plus flags Verilator adds itself
    /// (`--main` adds `-DVL_TIME_CONTEXT`).
    #[serde(default)]
    pub cflags: Vec<String>,
    /// `-LDFLAGS` from the command line.
    #[serde(default)]
    pub ldflags: Vec<String>,
    #[serde(default)]
    pub system_c: bool,
    #[serde(default)]
    pub coverage: bool,
    #[serde(default)]
    pub dpi: bool,
    /// The design uses timing (not just "`--timing` was given").
    #[serde(default)]
    pub use_timing: bool,
    #[serde(default = "one")]
    pub threads: u32,
    #[serde(default)]
    pub trace: bool,
    #[serde(default)]
    pub trace_fst: bool,
    #[serde(default)]
    pub trace_saif: bool,
    #[serde(default)]
    pub trace_vcd: bool,
}

fn one() -> u32 {
    1
}

impl Default for Options {
    fn default() -> Self {
        Options {
            cflags: Vec::new(),
            ldflags: Vec::new(),
            system_c: false,
            coverage: false,
            dpi: false,
            use_timing: false,
            threads: 1,
            trace: false,
            trace_fst: false,
            trace_saif: false,
            trace_vcd: false,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Sources {
    /// Verilator's runtime (`include/verilated*.cpp`).
    #[serde(default)]
    pub global: Vec<PathBuf>,
    #[serde(default)]
    pub classes_slow: Vec<PathBuf>,
    #[serde(default)]
    pub classes_fast: Vec<PathBuf>,
    #[serde(default)]
    pub support_slow: Vec<PathBuf>,
    #[serde(default)]
    pub support_fast: Vec<PathBuf>,
    /// C++ files given on the Verilator command line.
    #[serde(default)]
    pub user_classes: Vec<PathBuf>,
    /// Inputs, for rebuild checks.
    #[serde(default)]
    pub deps: Vec<PathBuf>,
}

/// How a source file is optimised, as in `verilated.mk`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceGroup {
    /// Verilator's runtime library (`OPT_GLOBAL`).
    Global,
    /// Code run every cycle (`OPT_FAST`).
    Fast,
    /// Construction and initialisation code (`OPT_SLOW`).
    Slow,
    /// The user's own C++ (compiled with their warnings left on).
    User,
}

impl MakeJson {
    pub fn parse(text: &str) -> Result<Self, String> {
        let j: MakeJson = serde_json::from_str(text)
            .map_err(|e| format!("not a Verilator --make json file: {e}"))?;
        if j.version != SUPPORTED_VERSION {
            return Err(format!(
                "--make json version {} is not supported (rSVsim reads version {SUPPORTED_VERSION}); \
                 a newer Verilator may need a newer rSVsim",
                j.version
            ));
        }
        Ok(j)
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Every C++ file to compile, with its group, in a stable order.
    pub fn compile_units(&self) -> Vec<(PathBuf, SourceGroup)> {
        let s = &self.sources;
        let mut out = Vec::new();
        let mut add = |files: &[PathBuf], g| {
            out.extend(files.iter().map(|f| (f.clone(), g)));
        };
        add(&s.global, SourceGroup::Global);
        add(&s.classes_fast, SourceGroup::Fast);
        add(&s.support_fast, SourceGroup::Fast);
        add(&s.classes_slow, SourceGroup::Slow);
        add(&s.support_slow, SourceGroup::Slow);
        add(&s.user_classes, SourceGroup::User);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Recorded from Verilator 5.054 (`--main --exe --timing --make json`).
    const BINARY: &str = r#"{
        "version": 1,
        "system": { "perl": "perl", "python3": "python3",
                    "verilator_root": "/usr/local/share/verilator", "verilator_solver": "" },
        "options": { "cflags": ["-DVL_TIME_CONTEXT"], "system_c": false, "coverage": false,
                     "dpi": false, "use_timing": true, "threads": 1, "trace": false,
                     "trace_fst": false, "trace_saif": false, "trace_vcd": false },
        "sources": {
            "global": ["/r/include/verilated.cpp", "/r/include/verilated_timing.cpp"],
            "classes_slow": ["/o/Vt___024root__Slow.cpp"],
            "classes_fast": ["/o/Vt.cpp", "/o/Vt__main.cpp"],
            "support_slow": ["/o/Vt__Syms__Slow.cpp"],
            "deps": ["/usr/local/bin/verilator_bin", "/w/t.sv"]
        }
    }"#;

    #[test]
    fn reads_recorded_file_and_defaults_missing_lists() {
        let j = MakeJson::parse(BINARY).unwrap();
        assert!(j.options.use_timing);
        assert_eq!(j.options.cflags, ["-DVL_TIME_CONTEXT"]);
        assert!(j.options.ldflags.is_empty());
        assert!(j.sources.support_fast.is_empty());
        assert!(j.sources.user_classes.is_empty());
        let units = j.compile_units();
        assert_eq!(units.len(), 6);
        assert_eq!(units[0].1, SourceGroup::Global);
        assert_eq!(units[2], (PathBuf::from("/o/Vt.cpp"), SourceGroup::Fast));
        assert_eq!(units[5].1, SourceGroup::Slow);
    }

    #[test]
    fn rejects_other_versions_and_garbage() {
        let e = MakeJson::parse(r#"{"version": 2}"#).unwrap_err();
        assert!(e.contains("version 2"), "{e}");
        assert!(MakeJson::parse("not json").is_err());
        // The smallest valid file: everything else defaults.
        let j = MakeJson::parse(r#"{"version": 1}"#).unwrap();
        assert_eq!(j.options.threads, 1);
        assert!(j.compile_units().is_empty());
    }
}
