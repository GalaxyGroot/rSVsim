//! The `rsvsim.toml` project file: sources, top module, include folders,
//! defines, parameters, and build and run options (plan section 4, P2).
//!
//! Machine and user settings (tool paths) don't go here. They belong in
//! `.rsvsimrc` (see the `rsvsim-toolchain` crate), so a project folder works on
//! machines whose tools are installed in different places.
//!
//! Without a project file, [`Project::from_files`] builds the same structure
//! from files given on the command line (`rsvsim run tb.sv`).

mod glob;

use std::{
    collections::BTreeMap,
    fmt, fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub use glob::expand;

/// The project file name.
pub const PROJECT_FILE_NAME: &str = "rsvsim.toml";

/// Build outputs go under this folder; `rsvsim clean` removes it only when it
/// holds [`BUILD_MARKER`].
pub const DEFAULT_BUILD_DIR: &str = "build";

/// Written into the build folder so `rsvsim clean` never removes a folder
/// that rSVsim didn't create.
pub const BUILD_MARKER: &str = ".rsvsim-build";

/// The file as written (relative paths, globs).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProjectFile {
    /// The top module (the testbench). Verilator picks it when omitted and
    /// only one module is left uninstantiated.
    pub top: Option<String>,
    /// Source files or globs (`rtl/*.sv`, `rtl/**/*.sv`), relative to the
    /// project file. Order matters for packages.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Folders searched for `` `include `` files.
    #[serde(default)]
    pub include_dirs: Vec<String>,
    /// `` `define ``s: `NAME = "value"` (`""` for a plain `+define+NAME`).
    #[serde(default)]
    pub defines: BTreeMap<String, String>,
    /// Top-level parameter overrides (Verilator `-G`).
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub build: BuildSection,
    #[serde(default)]
    pub run: RunSection,
    #[serde(default)]
    pub tests: TestsSection,
}

/// `rsvsim test-sv` settings and test cases.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TestsSection {
    /// Seconds a run may take (default 60).
    pub timeout: Option<f64>,
    /// A line containing any of these marks the run as failed (on top of a
    /// non-zero exit and Verilator's `%Error`/`%Fatal` lines).
    #[serde(default)]
    pub fail_patterns: Vec<String>,
    /// The tests; without any, testbench modules are found by name.
    #[serde(default, rename = "case")]
    pub cases: Vec<TestCaseFile>,
}

/// One `[[tests.case]]`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TestCaseFile {
    /// Defaults to the top module's name.
    pub name: Option<String>,
    /// The testbench module (default: the project's `top`).
    pub top: Option<String>,
    /// Simulator arguments, e.g. `["+TEST=reset"]`.
    #[serde(default)]
    pub args: Vec<String>,
    /// Overrides `[tests] timeout`.
    pub timeout: Option<f64>,
}

/// Default seconds per test run.
pub const DEFAULT_TEST_TIMEOUT: f64 = 60.0;

/// Resolved `[tests]`.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Tests {
    pub timeout: f64,
    pub fail_patterns: Vec<String>,
    pub cases: Vec<TestCase>,
}

/// A test: a testbench top run with some arguments.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct TestCase {
    pub name: String,
    pub top: String,
    pub args: Vec<String>,
    pub timeout: Option<f64>,
}

impl Tests {
    fn resolve(t: TestsSection, top: Option<&str>) -> Result<Self, String> {
        let mut cases: Vec<TestCase> = Vec::new();
        for (i, c) in t.cases.into_iter().enumerate() {
            let Some(case_top) = c.top.or_else(|| top.map(str::to_string))
            else {
                return Err(format!(
                    "tests.case {}: no `top` (and no project `top` to default to)",
                    i + 1
                ));
            };
            let name = c.name.unwrap_or_else(|| case_top.clone());
            if cases.iter().any(|x| x.name == name) {
                return Err(format!(
                    "two tests are named `{name}`: give each [[tests.case]] its own `name`"
                ));
            }
            if c.timeout.is_some_and(|s| s <= 0.0) {
                return Err(format!(
                    "tests.case `{name}`: timeout must be positive"
                ));
            }
            cases.push(TestCase {
                name,
                top: case_top,
                args: c.args,
                timeout: c.timeout,
            });
        }
        let timeout = t.timeout.unwrap_or(DEFAULT_TEST_TIMEOUT);
        if timeout <= 0.0 {
            return Err("[tests] timeout must be positive".into());
        }
        Ok(Self {
            timeout,
            fail_patterns: t.fail_patterns,
            cases,
        })
    }
}

/// Module (and program/interface) names declared in SV text, in order.
pub fn declared_modules(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut words = line
            .split(|c: char| c.is_whitespace() || "#(;".contains(c))
            .filter(|w| !w.is_empty());
        if !matches!(
            words.next(),
            Some("module" | "macromodule" | "interface" | "program")
        ) {
            continue;
        }
        let mut w = words.next();
        if matches!(w, Some("automatic" | "static")) {
            w = words.next();
        }
        if let Some(name) = w.filter(|n| {
            n.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        }) {
            out.push(name.to_string());
        }
    }
    out
}

/// Does this module name look like a testbench (`tb_*`, `*_tb`, `test_*`,
/// `*_test`, `tb`, `testbench`)?
pub fn is_testbench_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "tb"
        || n == "testbench"
        || n.starts_with("tb_")
        || n.ends_with("_tb")
        || n.starts_with("test_")
        || n.ends_with("_test")
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BuildSection {
    /// `--timing` (`#delay`, `@event`); default true.
    pub timing: Option<bool>,
    /// Write a waveform: `"vcd"` or `"fst"`. The testbench still calls
    /// `$dumpfile`/`$dumpvars`.
    pub trace: Option<Trace>,
    /// More Verilator options, e.g. `["-Wall", "-Wno-UNUSED"]`.
    #[serde(default)]
    pub verilator_flags: Vec<String>,
    /// More C++ compiler options (Verilator `-CFLAGS`).
    #[serde(default)]
    pub cxx_flags: Vec<String>,
    /// Build folder, relative to the project file (default `build`).
    pub dir: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RunSection {
    /// Arguments for the simulator, e.g. `["+verbose"]`.
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Trace {
    Vcd,
    Fst,
}

/// A project with every path resolved.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Project {
    /// The folder paths are relative to (the project file's folder, or the
    /// current folder without one).
    pub root: PathBuf,
    /// The `rsvsim.toml` this came from, if any.
    pub file: Option<PathBuf>,
    pub top: Option<String>,
    pub sources: Vec<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: BTreeMap<String, String>,
    pub params: BTreeMap<String, String>,
    pub timing: bool,
    pub trace: Option<Trace>,
    pub verilator_flags: Vec<String>,
    pub cxx_flags: Vec<String>,
    pub build_dir: PathBuf,
    pub run_args: Vec<String>,
    pub tests: Tests,
}

/// A problem with the project file, with the line when known.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectError {
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
    pub message: String,
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => {
                write!(f, "{}:{line}: {}", file.display(), self.message)
            }
            (Some(file), None) => {
                write!(f, "{}: {}", file.display(), self.message)
            }
            _ => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for ProjectError {}

/// Find `rsvsim.toml` in `start` or a parent folder.
pub fn find(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|d| d.join(PROJECT_FILE_NAME))
        .find(|p| p.is_file())
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

impl ProjectFile {
    pub fn parse(text: &str) -> Result<Self, (Option<usize>, String)> {
        toml::from_str(text).map_err(|e| {
            let line = e.span().map(|s| line_of(text, s.start));
            (line, e.message().to_string())
        })
    }
}

impl Project {
    /// Read and resolve a project file.
    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        let err = |line, message| ProjectError {
            file: Some(path.to_path_buf()),
            line,
            message,
        };
        let text = fs::read_to_string(path)
            .map_err(|e| err(None, format!("can't read: {e}")))?;
        let pf = ProjectFile::parse(&text).map_err(|(l, m)| err(l, m))?;
        let root = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let mut p = Self::resolve(&root, pf).map_err(|m| err(None, m))?;
        p.file = Some(path.to_path_buf());
        Ok(p)
    }

    /// Resolve a parsed file against `root`.
    pub fn resolve(root: &Path, pf: ProjectFile) -> Result<Self, String> {
        if pf.sources.is_empty() {
            return Err("`sources` is empty: list the .sv/.v files".into());
        }
        let mut sources = Vec::new();
        for pattern in &pf.sources {
            let found = expand(root, pattern)?;
            if found.is_empty() {
                return Err(format!("source `{pattern}` matches no file"));
            }
            for f in found {
                if !sources.contains(&f) {
                    sources.push(f);
                }
            }
        }
        let include_dirs = pf
            .include_dirs
            .iter()
            .map(|d| root.join(d))
            .collect::<Vec<_>>();
        for d in &include_dirs {
            if !d.is_dir() {
                return Err(format!(
                    "include_dirs: {} is not a folder",
                    d.display()
                ));
            }
        }
        let tests = Tests::resolve(pf.tests, pf.top.as_deref())?;
        Ok(Self {
            root: root.to_path_buf(),
            file: None,
            top: pf.top,
            sources,
            include_dirs,
            defines: pf.defines,
            params: pf.params,
            timing: pf.build.timing.unwrap_or(true),
            trace: pf.build.trace,
            verilator_flags: pf.build.verilator_flags,
            cxx_flags: pf.build.cxx_flags,
            build_dir: root
                .join(pf.build.dir.as_deref().unwrap_or(DEFAULT_BUILD_DIR)),
            run_args: pf.run.args,
            tests,
        })
    }

    /// A project from files named on the command line (no `rsvsim.toml`).
    pub fn from_files(
        cwd: &Path,
        files: &[PathBuf],
        top: Option<String>,
    ) -> Result<Self, String> {
        let mut sources = Vec::new();
        for f in files {
            let p = cwd.join(f);
            if !p.is_file() {
                return Err(format!("{} is not a file", f.display()));
            }
            sources.push(p);
        }
        Ok(Self {
            root: cwd.to_path_buf(),
            file: None,
            top,
            sources,
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            params: BTreeMap::new(),
            timing: true,
            trace: None,
            verilator_flags: Vec::new(),
            cxx_flags: Vec::new(),
            build_dir: cwd.join(DEFAULT_BUILD_DIR),
            run_args: Vec::new(),
            tests: Tests {
                timeout: DEFAULT_TEST_TIMEOUT,
                ..Tests::default()
            },
        })
    }

    /// Verilator options for include folders, defines and parameters (used by
    /// both `lint` and `build`).
    pub fn verilator_design_args(&self) -> Vec<String> {
        let mut a = Vec::new();
        for d in &self.include_dirs {
            a.push(format!("-I{}", d.to_string_lossy()));
        }
        for (k, v) in &self.defines {
            a.push(if v.is_empty() {
                format!("-D{k}")
            } else {
                format!("-D{k}={v}")
            });
        }
        for (k, v) in &self.params {
            a.push(format!("-G{k}={v}"));
        }
        a
    }

    /// The name used for build folders and the executable: the top module,
    /// or the first source's file stem.
    pub fn name(&self) -> String {
        self.top.clone().unwrap_or_else(|| {
            self.sources
                .first()
                .and_then(|s| s.file_stem())
                .map_or_else(
                    || "sim".into(),
                    |s| s.to_string_lossy().into_owned(),
                )
        })
    }
}

/// The text `rsvsim init` writes.
pub fn init_text(
    top: Option<&str>,
    sources: &[String],
    note: Option<&str>,
) -> String {
    let mut s = String::from(
        "# rSVsim project file. Paths are relative to this file.\n\
         # Tool paths (compiler, Verilator) belong in ~/.rsvsimrc, not here.\n\n",
    );
    if let Some(n) = note {
        for line in n.lines() {
            s.push_str(&format!("# {line}\n"));
        }
    }
    match top {
        Some(t) => s.push_str(&format!("top = {}\n", toml_str(t))),
        None => s.push_str("# top = \"tb\"\n"),
    }
    s.push_str("sources = [\n");
    for f in sources {
        s.push_str(&format!("  {},\n", toml_str(f)));
    }
    s.push_str("]\n");
    s.push_str(
        "# include_dirs = [\"include\"]\n\
         # defines = { SIM = \"\", WIDTH = \"8\" }\n\
         # params = { DEPTH = \"16\" }\n\n\
         [build]\n\
         timing = true\n\
         # trace = \"vcd\"            # or \"fst\"; the testbench calls $dumpfile/$dumpvars\n\
         # verilator_flags = [\"-Wall\"]\n\
         # cxx_flags = []\n\
         # dir = \"build\"\n\n\
         [run]\n\
         # args = [\"+verbose\"]\n\n\
         # `rsvsim test-sv` runs every testbench (or the cases below) in parallel.\n\
         # [tests]\n\
         # timeout = 60              # seconds per test\n\
         # fail_patterns = [\"MISMATCH\"]\n\
         # [[tests.case]]\n\
         # name = \"smoke\"\n\
         # top = \"tb\"\n\
         # args = [\"+TEST=smoke\"]\n",
    );
    s
}

fn toml_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod test_section {
    use super::*;

    fn tests_of(toml_text: &str) -> Result<Tests, String> {
        let pf = ProjectFile::parse(toml_text).map_err(|e| e.1)?;
        Tests::resolve(pf.tests, pf.top.as_deref())
    }

    #[test]
    fn cases_default_to_the_project_top() {
        let t = tests_of(
            "top = \"tb\"\n[tests]\ntimeout = 5\nfail_patterns = [\"UVM_ERROR\"]\n\
             [[tests.case]]\nname = \"reset\"\nargs = [\"+TEST=reset\"]\n\
             [[tests.case]]\ntop = \"tb_other\"\ntimeout = 2\n",
        )
        .unwrap();
        assert_eq!(t.timeout, 5.0);
        assert_eq!(t.fail_patterns, ["UVM_ERROR"]);
        assert_eq!(t.cases[0].top, "tb");
        assert_eq!(t.cases[0].args, ["+TEST=reset"]);
        assert_eq!(t.cases[1].name, "tb_other");
        assert_eq!(t.cases[1].timeout, Some(2.0));
        assert_eq!(tests_of("").unwrap().timeout, DEFAULT_TEST_TIMEOUT);
    }

    #[test]
    fn bad_cases_are_errors() {
        assert!(
            tests_of("[[tests.case]]\nname = \"x\"\n")
                .unwrap_err()
                .contains("no `top`")
        );
        assert!(
            tests_of("top = \"tb\"\n[[tests.case]]\n[[tests.case]]\n")
                .unwrap_err()
                .contains("two tests are named `tb`")
        );
        assert!(tests_of("[tests]\ntimeout = 0\n").is_err());
        assert!(tests_of("[tests]\nbogus = 1\n").is_err());
    }

    #[test]
    fn modules_and_testbench_names() {
        let text = "module counter #(parameter W=8) (\n);\nendmodule\n\
                    module automatic tb_counter;\nendmodule\n  program p_test;\n// module not_this\n";
        assert_eq!(declared_modules(text), ["counter", "tb_counter", "p_test"]);
        assert!(
            is_testbench_name("tb_counter") && is_testbench_name("fifo_tb")
        );
        assert!(is_testbench_name("p_test") && is_testbench_name("TB"));
        assert!(!is_testbench_name("counter") && !is_testbench_name("tbx"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) {
        let p = dir.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn load_resolves_globs_and_options() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "rtl/a.sv", "");
        write(d.path(), "rtl/sub/b.sv", "");
        write(d.path(), "tb/tb.sv", "");
        fs::create_dir(d.path().join("inc")).unwrap();
        write(
            d.path(),
            PROJECT_FILE_NAME,
            r#"
top = "tb"
sources = ["rtl/**/*.sv", "tb/tb.sv", "rtl/a.sv"]
include_dirs = ["inc"]
defines = { SIM = "", W = "8" }
params = { DEPTH = "4" }
[build]
trace = "fst"
verilator_flags = ["-Wall"]
[run]
args = ["+v"]
"#,
        );
        let p = Project::load(&d.path().join(PROJECT_FILE_NAME)).unwrap();
        let names: Vec<_> = p
            .sources
            .iter()
            .map(|s| {
                s.strip_prefix(d.path())
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(names, ["rtl/a.sv", "rtl/sub/b.sv", "tb/tb.sv"]);
        assert!(p.timing);
        assert_eq!(p.trace, Some(Trace::Fst));
        assert_eq!(p.build_dir, d.path().join("build"));
        let a = p.verilator_design_args();
        assert_eq!(a[1..], ["-DSIM", "-DW=8", "-GDEPTH=4"]);
        assert!(a[0].starts_with("-I") && a[0].ends_with("inc"));
        assert_eq!(p.name(), "tb");
    }

    #[test]
    fn errors_have_lines_and_unknown_keys_are_rejected() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(PROJECT_FILE_NAME);
        fs::write(&f, "top = \"tb\"\nsources = [\"x.sv\"]\nsourcse = 1\n")
            .unwrap();
        let e = Project::load(&f).unwrap_err();
        assert_eq!(e.line, Some(3), "{e}");
        assert!(e.message.contains("sourcse"), "{e}");

        fs::write(&f, "sources = [\"missing/*.sv\"]\n").unwrap();
        let e = Project::load(&f).unwrap_err();
        assert!(e.message.contains("matches no file"), "{e}");

        fs::write(&f, "sources = []\n").unwrap();
        assert!(Project::load(&f).unwrap_err().message.contains("empty"));
    }

    #[test]
    fn find_searches_parents() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), PROJECT_FILE_NAME, "");
        fs::create_dir_all(d.path().join("a/b")).unwrap();
        assert_eq!(
            find(&d.path().join("a/b")),
            Some(d.path().join(PROJECT_FILE_NAME))
        );
    }

    #[test]
    fn init_text_round_trips() {
        let t = init_text(
            Some("tb"),
            &["rtl/a.sv".into(), "tb \"q\".sv".into()],
            Some("check top"),
        );
        let pf = ProjectFile::parse(&t).unwrap();
        assert_eq!(pf.top.as_deref(), Some("tb"));
        assert_eq!(pf.sources, ["rtl/a.sv", "tb \"q\".sv"]);
        assert_eq!(pf.build.timing, Some(true));
        assert!(t.contains("# check top"));
    }

    #[test]
    fn from_files_without_project_file() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "tb.sv", "");
        let p = Project::from_files(d.path(), &["tb.sv".into()], None).unwrap();
        assert_eq!(p.name(), "tb");
        assert!(p.timing);
        assert!(
            Project::from_files(d.path(), &["nope.sv".into()], None).is_err()
        );
    }
}
