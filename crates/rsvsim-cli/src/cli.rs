//! The command-line definitions (clap). A command's doc comment is its one-line
//! summary; its details, group and examples are in `help.rs`.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "rsvsim",
    version,
    about = "run Verilog/SystemVerilog simulations with Verilator"
)]
pub struct Cli {
    /// Print machine-readable JSON instead of text.
    #[arg(long, global = true, help_heading = "Global options")]
    pub json: bool,

    /// Show the commands rSVsim runs (Verilator, the C++ compiler, ...).
    #[arg(long, short, global = true, help_heading = "Global options")]
    pub verbose: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Find the C++ compiler and Verilator, and save the choice.
    Setup {
        /// Don't ask: take the configured or the first working compiler.
        #[arg(long, short)]
        yes: bool,
        /// Check and use this compiler (a path or a name on PATH).
        #[arg(long)]
        cxx: Option<String>,
        /// First install what is missing (shows the commands and asks).
        #[arg(long)]
        install: bool,
        /// With --install: simulate in Docker instead.
        #[arg(long, requires = "install", conflicts_with = "cxx")]
        docker: bool,
    },
    /// Show, edit or set values in .rsvsimrc.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Check the toolchain and print the fix for anything missing.
    Doctor {
        /// Choose again where Verilator and ngspice run.
        #[arg(long)]
        choose: bool,
    },
    /// Create rsvsim.toml for the .sv and .v files in this folder.
    Init {
        /// Replace an existing rsvsim.toml.
        #[arg(long)]
        force: bool,
    },
    /// Check the design with Verilator's linter (-Wall).
    Lint {
        #[command(flatten)]
        design: DesignArgs,
        /// Re-run when a source file changes.
        #[arg(long)]
        watch: bool,
        /// Where Verilator runs.
        #[arg(long, value_enum)]
        backend: Option<Backend>,
    },
    /// Build the simulator.
    Build {
        #[command(flatten)]
        build: BuildArgs,
    },
    /// Build if needed, then run the simulation.
    Run {
        #[command(flatten)]
        build: BuildArgs,
        /// Try rSVsim: write a small counter project to ./counter and run it.
        #[arg(long, conflicts_with_all = ["files", "top"])]
        example: bool,
        /// Re-run when a source file changes.
        #[arg(long)]
        watch: bool,
        /// Arguments passed to the simulator.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Run all SystemVerilog testbenches in parallel.
    TestSv {
        #[command(flatten)]
        build: BuildArgs,
        /// Run each test with seeds 1..=N (`+verilator+seed+N`).
        #[arg(long)]
        seeds: Option<u32>,
        /// Write a JUnit XML report to this file.
        #[arg(long)]
        junit: Option<PathBuf>,
        /// Run only the tests that failed last time.
        #[arg(long)]
        rerun_failed: bool,
        /// Only tests whose name contains this text.
        #[arg(long)]
        filter: Option<String>,
        /// Seconds per run (overrides rsvsim.toml).
        #[arg(long)]
        timeout: Option<f64>,
        /// Runs at the same time (default: one per CPU).
        #[arg(long)]
        parallel: Option<usize>,
        /// Re-run when a source file changes.
        #[arg(long)]
        watch: bool,
    },
    /// Check waveforms in the terminal: read values, compare two runs.
    Wave {
        #[command(subcommand)]
        action: Option<WaveAction>,
    },
    /// Plot signals to a file (SVG, PDF, PostScript, PNG, HTML).
    Plot {
        /// Signals: any end of the full name, `scope.*` for a whole scope,
        /// and an optional style suffix `:hex`, `:dec`, `:bin`, `:analog`
        /// or `:digital`, e.g. `dut.count:analog`.
        #[arg(required = true)]
        signals: Vec<String>,
        /// The .vcd, .fst, .csv or ngspice .raw file; defaults to the latest
        /// trace.
        #[arg(long)]
        file: Option<String>,
        /// The output; its extension picks the format (.svg, .pdf, .ps/.eps, .png, .html).
        #[arg(short, long, default_value = "plot.svg")]
        output: PathBuf,
        /// Width in pixels.
        #[arg(long, default_value_t = 1200)]
        width: u32,
        /// A title above the plot.
        #[arg(long)]
        title: Option<String>,
        /// Time unit of a CSV file whose time column names none.
        #[arg(long, default_value = "ns")]
        time_unit: String,
        /// Which analysis of a raw file: tran, dc, ac, noise, or part of its
        /// name (default: a transient one, else the first with data). DC/AC
        /// signals: `v(out)` (dB for AC), `vp(out)`/`v(out):phase`, `:mag`,
        /// `:re`, `:im`; --from/--to then take values like 10k or 1MEG.
        #[arg(long)]
        analysis: Option<String>,
        /// A derived signal `NAME=EXPR` to plot by NAME (e.g. `diff=a-b`,
        /// `low=q[3:0]`, `hot=v(out) > 0.5`), repeatable; time-domain files.
        #[arg(long = "expr", value_name = "NAME=EXPR")]
        exprs: Vec<String>,
        /// Open the result with the system's default program.
        #[arg(long)]
        open: bool,
        #[command(flatten)]
        window: Window,
    },
    /// Calculate with numbers and signals: averages, RMS, rise times, ...
    Calc {
        /// The .vcd, .fst, .csv or ngspice .raw file (only for signals), then
        /// the formulas, each in quotes. `a=5` saves a number for the next
        /// formulas. Without a formula: a prompt.
        #[arg(value_name = "[FILE] FORMULA")]
        args: Vec<String>,
        /// The waveform file, if it isn't the first argument; signals without
        /// a file come from the latest trace.
        #[arg(long)]
        file: Option<String>,
        /// Time unit of a CSV file whose time column names none.
        #[arg(long, default_value = "ns")]
        time_unit: String,
        /// List every function.
        #[arg(long)]
        functions: bool,
        #[command(flatten)]
        window: Window,
    },
    /// Open the waveform window (rsvsim-vision).
    Vision {
        /// The .vcd, .fst, .csv or ngspice .raw file; defaults to the latest
        /// trace.
        file: Option<String>,
        /// Signals to show at start (as for `rsvsim plot`), repeatable.
        #[arg(long = "add", value_name = "SIGNAL")]
        add: Vec<String>,
        /// A session file (default: <file>.vision.toml when it exists).
        #[arg(long)]
        session: Option<PathBuf>,
        /// Put cursor A (and B) at these times, e.g. `25ns,65ns`.
        #[arg(long, value_name = "A[,B]")]
        cursors: Option<String>,
        /// Time unit of a CSV file whose time column names none.
        #[arg(long, default_value = "ns")]
        time_unit: String,
        /// Save a PNG of the window, then quit.
        #[arg(long, value_name = "PNG")]
        screenshot: Option<PathBuf>,
        /// A derived signal lane `NAME=EXPR`, repeatable.
        #[arg(long = "expr", value_name = "NAME=EXPR")]
        exprs: Vec<String>,
        /// Another run to compare with (differences are marked).
        #[arg(long, value_name = "FILE")]
        compare: Option<PathBuf>,
        /// A simulation log (`rsvsim run 2>&1 | tee run.log`) shown as markers.
        #[arg(long, value_name = "FILE")]
        log: Option<PathBuf>,
        /// Which analysis of a raw file: tran, dc, ac, op, or part of its
        /// name (default: tran if present, else the first with data).
        #[arg(long)]
        analysis: Option<String>,
        /// Let MCP clients work in the window, on this port of 127.0.0.1
        /// (without one: the system chooses). See `rsvsim help mcp`.
        #[arg(
            long,
            value_name = "PORT",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "0"
        )]
        mcp_serve: Option<u16>,
    },
    /// Let Claude Code and other MCP clients run rsvsim, or use its window.
    Mcp {
        /// Work in an open rsvsim-vision window whose MCP server runs: this
        /// one (`rsvsim-vision-<pid>`), else the one started last.
        #[arg(long, value_name = "SERVER", num_args = 0..=1)]
        attach: Option<Option<String>>,
    },
    /// Run an ngspice circuit and write its raw file.
    Spice {
        /// The circuit (.cir, .sp, .spice) with its analyses (.tran, ...).
        circuit: PathBuf,
        /// The raw file to write (default: the circuit's name with .raw).
        #[arg(short = 'r', long)]
        raw: Option<PathBuf>,
        /// Write an ASCII raw file instead of a binary one.
        #[arg(long)]
        ascii: bool,
        /// Where ngspice runs: on this computer, or in the Docker image
        /// `docker.image` (default: `spice.backend` in .rsvsimrc, else
        /// native).
        #[arg(long, value_enum)]
        backend: Option<Backend>,
        /// Plot these signals afterwards (as for `rsvsim plot`), to --output.
        #[arg(long = "plot", value_name = "SIGNAL")]
        plot: Vec<String>,
        /// Where --plot writes (.svg, .pdf, .ps/.eps, .png, .html).
        #[arg(short, long, default_value = "plot.svg")]
        output: PathBuf,
        /// Open the result in rsvsim-vision (with --plot signals shown).
        #[arg(long)]
        vision: bool,
    },
    /// Step through a simulation: breakpoints, read and set signals.
    #[command(after_help = crate::debug::HELP)]
    Debug {
        #[command(flatten)]
        build: BuildArgs,
        /// Run the debugger commands in this file first (one per line),
        /// then read more from the terminal.
        #[arg(short = 'x', long, value_name = "FILE")]
        commands: Option<PathBuf>,
        /// Debug in the rsvsim-vision window: step/continue buttons,
        /// breakpoints, live waves, source view with values.
        #[arg(long)]
        gui: bool,
        /// Let MCP clients work in the window, on this port of 127.0.0.1
        /// (without one: the system chooses). See `rsvsim help mcp`.
        #[arg(
            long,
            value_name = "PORT",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "0",
            requires = "gui"
        )]
        mcp_serve: Option<u16>,
        /// JSON events on stdout instead of text (used by `--gui`).
        #[arg(long, hide = true, conflicts_with = "gui")]
        machine: bool,
        /// Arguments passed to the simulator.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Build with coverage, run, and summarize what was covered.
    Cov {
        #[command(flatten)]
        build: BuildArgs,
        /// Uncovered points to list (0: none).
        #[arg(long, default_value_t = 20)]
        show: usize,
        /// Arguments passed to the simulator.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// List the ports of a module.
    Ports {
        /// The Verilog/SystemVerilog file.
        file: String,
        /// The module; needed when the file declares more than one.
        #[arg(long)]
        top: Option<String>,
        /// Folder searched for `include files (repeatable).
        #[arg(short = 'I', long = "include", value_name = "DIR")]
        include: Vec<String>,
        /// `define, as NAME or NAME=VALUE (repeatable).
        #[arg(short = 'D', long = "define", value_name = "NAME[=VALUE]")]
        define: Vec<String>,
        /// Parameter override, as NAME=VALUE (repeatable), like Verilator -G.
        #[arg(short = 'G', long = "param", value_name = "NAME=VALUE")]
        param: Vec<String>,
    },
    /// Run the Rust tests of the current crate.
    Test {
        /// Arguments for `cargo test`, e.g. `--test sim -- name`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Remove build outputs.
    Clean,
}

#[derive(Subcommand)]
pub enum ConfigAction {
    /// Print the effective settings and where each value came from.
    Show,
    /// Open .rsvsimrc in $EDITOR.
    Edit,
    /// Set one key, for example `tools.cxx /usr/bin/g++-13`.
    Set {
        /// The setting; `rsvsim config show` lists them.
        key: String,
        /// The value; lists as `a,b`, maps as `NAME=value,NAME2=value2`.
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
}

#[derive(Subcommand)]
pub enum WaveAction {
    /// Open the latest (or given) trace in rsvsim-vision.
    #[command(hide = true)]
    Open {
        /// The trace file; defaults to the latest one.
        file: Option<String>,
    },
    /// Read signal values from a trace.
    Query {
        /// The signal, for example `tb.dut.count` (an end of the full
        /// name is enough; the shallowest match wins). With `--list`, a filter.
        signal: Option<String>,
        /// The trace file; defaults to the latest one.
        #[arg(long)]
        file: Option<String>,
        /// The value at this time, for example `1200ns`.
        #[arg(long, conflicts_with_all = ["first", "changes", "list"])]
        at: Option<String>,
        /// The first time this condition is true, for example
        /// `tb.err==1 && tb.count>=8`.
        #[arg(long, conflicts_with_all = ["changes", "list"])]
        first: Option<String>,
        /// List every change of the signal (the default).
        #[arg(long, conflicts_with = "list")]
        changes: bool,
        /// List the signals in the trace (names containing SIGNAL).
        #[arg(long)]
        list: bool,
        #[command(flatten)]
        window: Window,
    },
    /// Report the first time and signals where two traces differ.
    Diff {
        /// The first (reference) trace.
        a: String,
        /// The second trace.
        b: String,
        /// Match signals whose names differ: names in A starting with OLD
        /// are compared with names in B starting with NEW (repeatable).
        #[arg(long, value_name = "OLD=NEW")]
        map: Vec<String>,
        /// Skip signals whose name contains this text (repeatable).
        #[arg(long, value_name = "TEXT")]
        ignore: Vec<String>,
        /// Differing signals to list.
        #[arg(long, default_value_t = 10)]
        show: usize,
        /// Open B in rsvsim-vision when they differ.
        #[arg(long)]
        open: bool,
        #[command(flatten)]
        window: Window,
    },
}

/// A time window, as `1200ns`, `1.5us` or trace units.
#[derive(clap::Args, Clone, Default)]
pub struct Window {
    /// Look from this time on.
    #[arg(long)]
    pub from: Option<String>,
    /// Look up to this time.
    #[arg(long)]
    pub to: Option<String>,
}

/// Which design: files on the command line, or rsvsim.toml.
#[derive(clap::Args, Clone, Default)]
pub struct DesignArgs {
    /// Source files; without them rsvsim.toml (here or in a parent folder)
    /// is used.
    pub files: Vec<PathBuf>,
    /// The top module (overrides `top` in rsvsim.toml).
    #[arg(long)]
    pub top: Option<String>,
}

#[derive(clap::Args, Clone)]
pub struct BuildArgs {
    #[command(flatten)]
    pub design: DesignArgs,
    /// Parallel C++ compiles (default: one per CPU, or build.jobs).
    #[arg(long, short)]
    pub jobs: Option<usize>,
    /// Where Verilator and the compiler run.
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// The C++ compiler to use for this run.
    #[arg(long)]
    pub cxx: Option<String>,
    /// Write a waveform file.
    #[arg(long, value_enum)]
    pub trace: Option<Trace>,
    /// What the build is for (set by `cov` and `test-sv`, not a flag).
    #[arg(skip)]
    pub purpose: Purpose,
    /// Uncovered points `rsvsim cov` lists.
    #[arg(skip)]
    pub show_uncovered: usize,
}

/// What a build is for. Each has its own folders under `build/<name>/`,
/// because the Verilator options differ (switching never forces a rebuild).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Purpose {
    /// `build`, `run`: `obj/`, program in `build/<name>/`.
    #[default]
    Run,
    /// `cov`: `--coverage`; `cov-obj/`, program in `cov/`.
    Coverage,
    /// `test-sv`: no trace unless `--trace`; `test-obj/`, program in `test/`.
    Test,
    /// `debug`: VPI, public signals and rsvsim's own main loop;
    /// `debug-obj/`, program in `debug/`.
    Debug,
}

impl Purpose {
    /// The program's folder under `build/<name>/` (`None`: that folder).
    pub fn exe_dir(self) -> Option<&'static str> {
        match self {
            Purpose::Run => None,
            Purpose::Coverage => Some("cov"),
            Purpose::Test => Some("test"),
            Purpose::Debug => Some("debug"),
        }
    }

    pub fn obj_dir(self) -> &'static str {
        match self {
            Purpose::Run => "obj",
            Purpose::Coverage => "cov-obj",
            Purpose::Test => "test-obj",
            Purpose::Debug => "debug-obj",
        }
    }

    pub fn docker_dir(self) -> &'static str {
        match self {
            Purpose::Run => "docker",
            Purpose::Coverage => "docker-cov",
            Purpose::Test => "docker-test",
            Purpose::Debug => "docker-debug",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Backend {
    Native,
    Docker,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Trace {
    Vcd,
    Fst,
}
