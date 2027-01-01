//! The command-line definitions (clap). A command's doc comment is its one-line
//! summary; its details, group and examples are in `help.rs`.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use crate::compat::Compat;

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
        /// Also create a .rsvsimrc for this project, with every setting
        /// commented out.
        #[arg(long)]
        rc: bool,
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
        /// Draw the signals over this one instead of over time (or over the
        /// swept value of a DC or AC analysis).
        #[arg(long = "vs", value_name = "SIGNAL")]
        versus: Option<String>,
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
        /// Which analysis of a raw file: tran, dc, ac, or part of its name
        /// (default: the transient one, else the first with data).
        #[arg(long)]
        analysis: Option<String>,
        /// List every function, yours too.
        #[arg(long)]
        functions: bool,
        /// Keep a function of your own for all formulas (repeatable), e.g.
        /// `vov(g, s) = v(g) - v(s) - 0.45`.
        #[arg(long, value_name = "F(X)=FORMULA")]
        define: Vec<String>,
        /// Forget a function of your own.
        #[arg(long, value_name = "NAME")]
        undefine: Vec<String>,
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
        /// How far analog values may be off from that run: 1%, 10mV or
        /// 10mV,1uA (default 0.1%).
        #[arg(long, default_value = "", hide_default_value = true)]
        tol: String,
        /// How far edges may move, for example 50ps.
        #[arg(long, default_value = "", hide_default_value = true)]
        time_tol: String,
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
        /// The circuit was written for this simulator. What ngspice reads
        /// differently is changed in a copy, and each change is shown.
        #[arg(long, value_enum, value_name = "SIMULATOR")]
        compat: Option<Compat>,
        /// Save only these signals, `v(out)` or `i(v1)`, and those of the
        /// .meas lines and --plot (repeatable; default: all). Other signals
        /// then need another run.
        #[arg(long, value_name = "SIGNAL")]
        save: Vec<String>,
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
    /// Run an ngspice circuit for many parameter values and measure each.
    Sweep {
        /// The circuit (.cir, .sp, .spice) with its analyses (.tran, ...).
        circuit: PathBuf,
        /// A value to change: `rl=1k,2k,5k`, `temp=-40:125:55` (from, to,
        /// step), `cl=1p:1n:dec5` or `vdd=1:2:lin11`. A name is a .param, a
        /// part (r1), a size (m1.w), temp, or corner for the section of the
        /// .lib line. Repeatable: every combination runs.
        #[arg(
            short,
            long = "param",
            value_name = "NAME=VALUES",
            required = true
        )]
        params: Vec<String>,
        /// What to measure in each run, `NAME=FORMULA` or a formula of
        /// `rsvsim calc` (repeatable). The circuit's .meas lines are always
        /// measured.
        #[arg(short, long = "measure", value_name = "NAME=FORMULA")]
        measures: Vec<String>,
        /// Which analysis the formulas read: tran, dc, ac (default: the
        /// transient one, else the first with data).
        #[arg(long)]
        analysis: Option<String>,
        /// Also write the results: a table (.csv), an ngspice file for
        /// rsvsim vision (.raw), or a plot (.svg, .pdf, .png, .html, ...).
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Keep the raw file of each run in this folder.
        #[arg(long, value_name = "FOLDER")]
        keep: Option<PathBuf>,
        /// How many runs at a time (default: one for each processor, up to
        /// 8).
        #[arg(short, long)]
        jobs: Option<usize>,
        /// Where ngspice runs, as for `rsvsim spice`.
        #[arg(long, value_enum)]
        backend: Option<Backend>,
        /// The simulator the circuit was written for, as for `rsvsim spice`.
        #[arg(long, value_enum, value_name = "SIMULATOR")]
        compat: Option<Compat>,
        /// Open the .raw result in rsvsim-vision.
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
    /// Write signals as a table (.csv) or ngspice sources (.pwl).
    Export {
        /// The signals, as for `rsvsim plot` (default: all of them).
        signals: Vec<String>,
        /// The .vcd, .fst, .csv or ngspice .raw file; defaults to the latest
        /// trace.
        #[arg(long)]
        file: Option<String>,
        /// The output: .csv, or .pwl, .cir, .inc, .sp for ngspice sources.
        /// Without it the table is printed.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Which analysis of a raw file: tran, dc or ac.
        #[arg(long)]
        analysis: Option<String>,
        /// A derived signal `NAME=EXPR` that can be named as a signal
        /// (repeatable).
        #[arg(long = "expr", value_name = "NAME=EXPR")]
        exprs: Vec<String>,
        /// Time unit of a CSV file whose time column names none.
        #[arg(long, default_value = "ns")]
        time_unit: String,
        /// .csv: a row every STEP (e.g. 1ns), not at every sample.
        #[arg(long)]
        step: Option<String>,
        /// Sources: the voltage of a digital 1 (default 1).
        #[arg(long, allow_hyphen_values = true)]
        high: Option<String>,
        /// Sources: the voltage of a digital 0 (default 0).
        #[arg(long, allow_hyphen_values = true)]
        low: Option<String>,
        /// Sources: rise and fall time of digital signals (default 100ps).
        #[arg(long)]
        edge: Option<String>,
        #[command(flatten)]
        window: Window,
    },
    /// The eye diagram of a data signal, and jitter.
    Eye {
        /// The signals, as for `rsvsim plot`.
        #[arg(required = true)]
        signals: Vec<String>,
        /// The .vcd, .fst, .csv or ngspice .raw file; defaults to the latest
        /// trace.
        #[arg(long)]
        file: Option<String>,
        /// Bits per second (10G), or the time of one bit (100ps). Default:
        /// found from the edges.
        #[arg(long)]
        rate: Option<String>,
        /// Cut the bits at the rising edges of this signal.
        #[arg(long, conflicts_with = "rate")]
        clock: Option<String>,
        /// The value that decides 0 or 1 (default: the middle).
        #[arg(long, allow_hyphen_values = true)]
        level: Option<String>,
        /// Also write a picture (.svg, .pdf, .png, .eps, .ps), or every edge
        /// as a table (.csv).
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// A derived signal `NAME=EXPR` that can be named as a signal
        /// (repeatable).
        #[arg(long = "expr", value_name = "NAME=EXPR")]
        exprs: Vec<String>,
        /// Time unit of a CSV file whose time column names none.
        #[arg(long, default_value = "ns")]
        time_unit: String,
        #[command(flatten)]
        range: Window,
    },
    /// The spectrum of a signal: distortion, noise and ENOB.
    Spectrum {
        /// The signals, as for `rsvsim plot`.
        #[arg(required = true)]
        signals: Vec<String>,
        /// The .vcd, .fst, .csv or ngspice .raw file; defaults to the latest
        /// trace.
        #[arg(long)]
        file: Option<String>,
        /// The frequency of the tone, e.g. 1k or 2.5meg (default: the
        /// largest line). Only whole periods of it are used.
        #[arg(long)]
        freq: Option<String>,
        /// Take a sample at each rising edge of this signal, for the data
        /// of a converter.
        #[arg(long, conflicts_with = "points")]
        clock: Option<String>,
        /// How many samples to take (default: enough for the signal).
        #[arg(long)]
        points: Option<usize>,
        /// rect, hann, hamming, blackman, harris or flattop (default:
        /// harris; for a few whole periods rect).
        #[arg(long)]
        window: Option<String>,
        /// The highest harmonic that counts as distortion.
        #[arg(long, default_value_t = 9)]
        harmonics: usize,
        /// Only this part counts, e.g. 20,20k: the band of an oversampling
        /// converter.
        #[arg(long, value_name = "FROM,TO")]
        band: Option<String>,
        /// Also write the spectrum: a plot (.svg, .pdf, .png, .html, .eps,
        /// .ps), a table (.csv) or an analysis for `rsvsim vision` (.raw).
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Plot over a logarithmic frequency axis.
        #[arg(long)]
        log: bool,
        /// A derived signal `NAME=EXPR` that can be named as a signal
        /// (repeatable).
        #[arg(long = "expr", value_name = "NAME=EXPR")]
        exprs: Vec<String>,
        /// Time unit of a CSV file whose time column names none.
        #[arg(long, default_value = "ns")]
        time_unit: String,
        #[command(flatten)]
        range: Window,
    },
    /// Run a netlist's .meas lines on a saved result.
    Meas {
        /// The netlist with the .meas lines.
        circuit: String,
        /// The result: an ngspice .raw file, or a .csv, .vcd or .fst.
        results: String,
    },
    /// Report the first time and signals where two results differ.
    Diff {
        /// The first (reference) file: .vcd, .fst, .csv or ngspice .raw.
        a: String,
        /// The second file.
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
        /// How far analog values may differ: 1% (of the signal's largest
        /// value), 10mV, or 10mV,1uA (default 0.1%; 0: not at all).
        #[arg(long, default_value = "", hide_default_value = true)]
        tol: String,
        /// How far edges may move, for example 50ps.
        #[arg(long)]
        time_tol: Option<String>,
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
