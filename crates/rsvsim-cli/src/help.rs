//! The help pages (`rsvsim help`, `rsvsim help <command>`).
//!
//! Summaries, arguments and options come from the clap definitions in
//! `cli.rs`; this file adds what clap has no place for: the groups of the
//! overview, details and examples. The tests below fail when a command has no
//! entry here, a line is over 80 columns or an example doesn't parse.

use std::ffi::OsString;

use clap::{Command, CommandFactory};

use crate::cli::Cli;

const WIDTH: usize = 80;

struct Page {
    /// The command, with its parent: `run`, `wave query`.
    path: &'static str,
    details: &'static str,
    examples: &'static [&'static str],
}

/// The overview's groups, in order. Every command is in exactly one.
const GROUPS: &[(&str, &[&str])] = &[
    ("Set up", &["setup", "doctor", "config", "init"]),
    ("Simulate", &["lint", "build", "run", "debug", "clean"]),
    ("Test", &["test-sv", "cov", "test"]),
    ("Waveforms", &["wave", "plot", "calc", "vision"]),
    ("Other", &["spice", "sweep", "ports", "mcp"]),
];

const PAGES: &[Page] = &[
    Page {
        path: "setup",
        details: "\
Finds and checks the C++ compiler and Verilator, then saves the choice to
~/.rsvsimrc.

With --install it first installs what is missing, with your system's own
tools (apt, dnf, pacman, Homebrew, winget and MSYS2), and ends with a small
test simulation. It shows the commands and asks before it runs them. On
Ubuntu and Debian releases whose Verilator is too old (22.04 to 26.04, 12 and
13) it builds a newer one in ~/.local/opt/verilator. With --docker it sets up
Docker instead.",
        examples: &[
            "rsvsim setup --install",
            "rsvsim setup --install --docker",
            "rsvsim setup",
            "rsvsim setup --yes --cxx g++-13",
        ],
    },
    Page {
        path: "doctor",
        details: "\
Shows where Verilator and ngspice run: on this computer or in the Docker image
`docker.image`. When a tool is found but not saved in .rsvsimrc, or the saved
one is gone, it asks where to run it, shows the lines to save, and writes them
only if you agree. With --json, or outside a terminal, it only suggests them.",
        examples: &[
            "rsvsim doctor",
            "rsvsim doctor --choose",
            "rsvsim doctor --json",
        ],
    },
    Page {
        path: "config",
        details: "",
        examples: &[
            "rsvsim config show",
            "rsvsim config set build.backend docker",
        ],
    },
    Page {
        path: "config show",
        details: "",
        examples: &["rsvsim config show"],
    },
    Page {
        path: "config edit",
        details: "",
        examples: &["rsvsim config edit"],
    },
    Page {
        path: "config set",
        details: "",
        examples: &[
            "rsvsim config set tools.cxx /usr/bin/g++-13",
            "rsvsim config set build.backend docker",
        ],
    },
    Page {
        path: "init",
        details: "\
Finds the .sv and .v files in this folder and guesses the top module.

The tools come from ~/.rsvsimrc. For a project that needs others, --rc also
creates a .rsvsimrc here, which wins over that one. Every line in it is off
until you remove its #. In a folder that has an rsvsim.toml, --rc only adds
the .rsvsimrc. An existing .rsvsimrc is never replaced.",
        examples: &["rsvsim init", "rsvsim init --rc", "rsvsim init --force"],
    },
    Page {
        path: "lint",
        details: "",
        examples: &["rsvsim lint", "rsvsim lint counter.sv --top counter"],
    },
    Page {
        path: "build",
        details: "",
        examples: &["rsvsim build", "rsvsim build tb.sv counter.sv --top tb"],
    },
    Page {
        path: "run",
        details: "\
The exit status is the simulator's.",
        examples: &[
            "rsvsim run --example",
            "rsvsim run",
            "rsvsim run tb.sv counter.sv --top tb --trace fst",
            "rsvsim run --watch",
            "rsvsim run --backend docker",
            "rsvsim run -- +seed=5",
        ],
    },
    Page {
        path: "debug",
        details: "",
        examples: &[
            "rsvsim debug",
            "rsvsim debug --gui",
            "rsvsim debug --gui --backend docker",
            "rsvsim debug -x commands.txt --trace vcd",
        ],
    },
    Page {
        path: "clean",
        details: "",
        examples: &["rsvsim clean"],
    },
    Page {
        path: "test-sv",
        details: "\
For Rust tests of HDL modules, see `rsvsim help test`.",
        examples: &[
            "rsvsim test-sv",
            "rsvsim test-sv --junit report.xml",
            "rsvsim test-sv --filter fifo --seeds 10",
            "rsvsim test-sv --rerun-failed",
        ],
    },
    Page {
        path: "cov",
        details: "",
        examples: &["rsvsim cov", "rsvsim cov --show 0"],
    },
    Page {
        path: "test",
        details: "\
Runs `cargo test` for modules used as Rust structs (#[verilog]). For
SystemVerilog testbenches, see `rsvsim help test-sv`.
The exit status is cargo's.",
        examples: &["rsvsim test", "rsvsim test --test sim -- counter"],
    },
    Page {
        path: "wave",
        details: "\
Prints answers in the terminal. To see the waves in a window: `rsvsim vision`;
to measure a signal (frequency, RMS, rise time): `rsvsim calc`.",
        examples: &[
            "rsvsim wave query q --at 112ns",
            "rsvsim wave query --first \"q==5\"",
            "rsvsim wave diff before.vcd after.fst",
            "rsvsim wave export --file rc.raw \"v(out)\" -o out.csv",
            "rsvsim wave spectrum --file amp.raw \"v(out)\" --freq 1k",
            "rsvsim wave eye --file rx.raw \"v(out)\" -o eye.svg",
            "rsvsim wave meas rc.cir rc.raw",
        ],
    },
    Page {
        path: "wave export",
        details: "\
The output's extension picks what is written: .csv is a table with a time
column, and .pwl (or .cir, .inc, .sp) a netlist part with a source for each
signal, to play it back in another circuit with .include. A bus gets a source
for each bit. A netlist that rsvsim did not write is never replaced.
Pictures: `rsvsim plot`.",
        examples: &[
            "rsvsim wave export --file rc.raw \"v(out)\" -o out.csv",
            "rsvsim wave export --file rc.raw --step 10ns -o even.csv",
            "rsvsim wave export --file tb.vcd clk q --high 1.8 -o stimulus.pwl",
            "rsvsim wave export --file amp.raw --analysis ac -o bode.csv",
        ],
    },
    Page {
        path: "wave eye",
        details: "\
Draws all bits over each other and measures the opening: its height in the
middle of the bit, its width, the Q factor, and the jitter of the edges
against even bit times (RMS and peak to peak). For a clock also the period
jitter and the jitter from cycle to cycle.
The bit times are a fit through the edges; give --rate if the signal changes
too seldom, or --clock to use the edges of a clock.
A differential pair: --expr \"d=v(p)-v(n)\" d.
In `rsvsim calc`: jitter(), jitterpp(), pjitter(), ccjitter(), eyeh(), eyew().",
        examples: &[
            "rsvsim wave eye --file rx.raw \"v(out)\" -o eye.svg",
            "rsvsim wave eye --file rx.raw \"v(out)\" --rate 10G --from 5ns",
            "rsvsim wave eye --file rx.raw \"v(d)\" --clock \"v(clk)\"",
            "rsvsim wave eye --file pll.raw \"v(clk)\" -o edges.csv",
        ],
    },
    Page {
        path: "wave spectrum",
        details: "\
Finds the tone (the largest line, or --freq), its harmonics and the noise:
  THD   the harmonics to the tone          SNR   the tone to the noise
  SNDR  the tone to noise and harmonics    SFDR  the tone to the next line
  ENOB  the bits of an ideal converter with this SNDR
Choose a range (--from) after the circuit has settled. With --freq only whole
periods are used, as ngspice's `fourier` does. The noise floor of a simulation
is mostly its own step size and tolerances: use a small .tran step.
In `rsvsim calc`: thd(), snr(), sndr(), sfdr(), enob().",
        examples: &[
            "rsvsim wave spectrum --file amp.raw \"v(out)\" --freq 1k --from 1ms",
            "rsvsim wave spectrum --file amp.raw \"v(out)\" -o spectrum.svg --log",
            "rsvsim wave spectrum --file adc.vcd code --clock clk",
            "rsvsim wave spectrum --file sd.vcd bit --clock clk --band 20,20k",
        ],
    },
    Page {
        path: "wave meas",
        details: "\
Works out the .meas lines of an ngspice netlist from a result that is already
there, so a new or changed line needs no new simulation. Knows TRIG/TARG,
FIND, WHEN, AVG, RMS, MIN, MAX, PP, INTEG, DERIV and PARAM for tran, ac and
dc, and the netlist's own .param values. A line that can't be worked out is
reported, and the exit code is then 1.",
        examples: &["rsvsim wave meas rc.cir rc.raw"],
    },
    Page {
        path: "wave open",
        details: "The same as `rsvsim vision`.",
        examples: &["rsvsim wave open", "rsvsim wave open counter.vcd"],
    },
    Page {
        path: "wave query",
        details: "",
        examples: &[
            "rsvsim wave query --list",
            "rsvsim wave query q --at 112ns",
            "rsvsim wave query --first \"q==5\"",
            "rsvsim wave query q --from 50ns --to 200ns",
        ],
    },
    Page {
        path: "wave diff",
        details: "\
Digital signals must be the same. Analog ones are read between their samples,
as two runs seldom have the same time steps, and may differ by --tol. The
exit code is 1 when something differs.",
        examples: &[
            "rsvsim wave diff old.raw new.raw --tol 10mV --time-tol 50ps",
            "rsvsim wave diff before.vcd after.fst",
            "rsvsim wave diff a.vcd b.vcd --map tb.old=tb.new --ignore clk",
        ],
    },
    Page {
        path: "plot",
        details: "\
Reads a VCD or FST trace, a CSV file or an ngspice raw file (transient, DC
or AC). The output's extension picks SVG, PDF, PostScript, PNG or HTML.",
        examples: &[
            "rsvsim plot clk q q:analog -o q.png",
            "rsvsim plot \"dut.*\" --from 50ns --to 200ns -o dut.pdf",
            "rsvsim plot --file ac.raw \"v(out)\" \"vp(out)\" -o bode.svg",
            "rsvsim plot --file osc.raw \"v(q)\" --vs \"v(i)\" -o xy.svg",
        ],
    },
    Page {
        path: "calc",
        details: "\
Works on plain numbers, or on the signals of a VCD, FST, CSV or ngspice raw
file. A measurement such as rms() reads the whole run, or the part from --from
to --to. DC and AC analyses have functions of their own: bandwidth, phase
margin, switching point, noise margins. The same formulas work in
`rsvsim plot` and in the Calculator of rsvsim vision. Without a formula it
opens a prompt with variables. Put formulas in quotes; one that starts with a
minus goes after --.",
        examples: &[
            "rsvsim calc \"20*log10(2)\"",
            "rsvsim calc rc.raw \"rms(v(out))\" \"rise(v(out))\"",
            "rsvsim calc amp.raw --analysis ac \"bw(v(out))\" \"pm(v(out)/v(in))\"",
            "rsvsim calc counter.vcd \"freq(clk)\" --from 20ns",
            "rsvsim calc --functions",
            "rsvsim calc --define \"vov(g, s) = v(g) - v(s) - 0.45\"",
        ],
    },
    Page {
        path: "vision",
        details: "\
Opens rsvsim-vision, which must be next to rsvsim or on PATH: signal tree,
zoom, two cursors, hex/dec/bin/analog lanes, comparison and saved sessions.",
        examples: &[
            "rsvsim vision",
            "rsvsim vision counter.vcd --add q --cursors 25ns,65ns",
            "rsvsim vision after.fst --compare before.vcd",
            "rsvsim vision counter.vcd --mcp-serve",
        ],
    },
    Page {
        path: "mcp",
        details: "\
An MCP server on standard input and output, which an MCP client starts. Its
tool runs any rsvsim command (except those that wait for you) in a folder and
returns the output.

With --attach the client works in a window you have open: it opens files, adds
signals, zooms, sets cursors, measures, drives the debugger and takes
pictures. Start the server in that window first with File > MCP Server > Start,
or open the window with `rsvsim vision --mcp-serve` or
`rsvsim debug --gui --mcp-serve` (`--mcp-serve=8123` for a fixed port). It
listens on this computer only, and a client needs the token that rsvsim keeps
in ~/.rsvsim/mcp.

To add them to Claude Code, use the lines in that window, or:
  claude mcp add rsvsim -- rsvsim mcp
  claude mcp add rsvsim-window -- rsvsim mcp --attach",
        examples: &["rsvsim mcp", "rsvsim mcp --attach"],
    },
    Page {
        path: "spice",
        details: "\
Runs ngspice in batch mode and can plot the result or open it in a window.
ngspice comes from `tools.ngspice` in .rsvsimrc, else from PATH. To use the
ngspice in a Docker image instead, set `docker.image` to an image that has it
and add --backend docker, or set `spice.backend` to docker. `docker.pdk` is the
folder with your PDKs, if the circuit uses one.

After the run the circuit's .meas lines are measured, and the values of .op,
.tf, .pz, .sens and .noise analyses are printed.

--compat reads a circuit written for HSPICE, LTspice or PSpice. It sets
ngspice's own mode for that (`ngbehavior`) and changes in a copy what ngspice
does not read: HSPICE formulas in \"double quotes\" and LTspice's .tran times.
Files that the circuit includes are not changed. Spectre circuits do not run.

--save keeps the raw file of a large circuit small.",
        examples: &[
            "rsvsim spice rc.cir",
            "rsvsim spice bp.cir --plot \"v(out)\" --plot \"vp(out)\" -o bode.png",
            "rsvsim spice rc.cir --vision",
            "rsvsim spice rc.cir --backend docker",
            "rsvsim spice amp.net --compat ltspice",
            "rsvsim spice chip.sp --compat hspice --save \"v(out)\" --save \"i(vdd)\"",
        ],
    },
    Page {
        path: "sweep",
        details: "\
Runs ngspice once for every value (and every combination of several --param)
with that value in place of the one in the circuit; the circuit's file is not
changed. Prints a table: the .meas lines of the circuit and the --measure
formulas for each run. In a plot or .raw file the first --param is the x
axis, and each value of the others gives a curve.",
        examples: &[
            "rsvsim sweep rc.cir -p r1=1k,2k,5k -m \"tr=rise(v(out))\"",
            "rsvsim sweep amp.cir -p cl=1p:100p:dec5 -p temp=-40,27,125 -m \"bw(v(out))\"",
            "rsvsim sweep inv.cir -p corner=tt,ss,ff -p vdd=1.6:2:0.1 -o inv.csv",
            "rsvsim sweep amp.cir -p m1.w=1u:10u:lin10 -m \"pm(v(out))\" -o pm.raw --vision",
        ],
    },
    Page {
        path: "ports",
        details: "",
        examples: &[
            "rsvsim ports counter.sv",
            "rsvsim ports fifo.sv --top fifo -G W=16 --json",
        ],
    },
];

const OVERVIEW_TOP: &str = "\
usage: rsvsim <command> [arguments]

Examples:
  rsvsim setup --install       first: get the C++ compiler and Verilator
  rsvsim run --example         try it with a small counter
  rsvsim init                  then, in a folder of .sv files
  rsvsim run                   build and run the testbench
  rsvsim run --backend docker  the same without Verilator installed
";

const OVERVIEW_END: &str = "\
Options for every command:
  --json         print machine-readable JSON instead of text (not `debug`)
  -v, --verbose  show the commands rsvsim runs
  -h, --help     show help
  -V, --version  print the version (without a command)

Environment:
  RSVSIM_RC       settings file to use instead of ~/.rsvsimrc
  RSVSIM_BACKEND  native or docker (build.backend)
  CXX             C++ compiler (tools.cxx)
  VERILATOR_ROOT  Verilator's folder (tools.verilator_root)
  NO_COLOR        no colours in messages

Exit status: 0 success, 1 failure, 2 usage error
(run, cov: the simulator's; test: cargo's).

Run `rsvsim help <command>` for a command's arguments and examples.
More: https://github.com/GalaxyGroot/rSVsim";

fn page(path: &str) -> Option<&'static Page> {
    PAGES.iter().find(|p| p.path == path)
}

fn summary(cmd: &Command) -> String {
    cmd.get_about().map(ToString::to_string).unwrap_or_default()
}

fn overview(root: &Command) -> String {
    let mut s = format!(
        "rsvsim {} - {}\n\n{OVERVIEW_TOP}\n",
        env!("CARGO_PKG_VERSION"),
        summary(root)
    );
    for (group, names) in GROUPS {
        s.push_str(&format!("{group}:\n"));
        for name in *names {
            let about =
                root.find_subcommand(name).map(summary).unwrap_or_default();
            s.push_str(&format!("  {name:<8} {about}\n"));
        }
        s.push('\n');
    }
    s + OVERVIEW_END
}

/// Lay out one command's page (and its subcommands' pages).
fn lay_out(mut cmd: Command, path: &str) -> Command {
    let mut head =
        format!("rsvsim {path} - {}\n\nusage: {{usage}}\n", summary(&cmd));
    let mut after = String::new();
    if let Some(p) = page(path) {
        if !p.details.is_empty() {
            head.push_str(&format!("\n{}\n", p.details));
        }
        after.push_str("Examples:");
        for e in p.examples {
            after.push_str(&format!("\n  {e}"));
        }
    }
    // `debug` lists its interactive commands there
    if let Some(own) = cmd.get_after_help() {
        after = format!("{after}\n\n{own}");
    }
    let children: Vec<String> = cmd
        .get_subcommands()
        .map(|c| c.get_name().to_string())
        .collect();
    for name in children {
        let child = format!("{path} {name}");
        cmd = cmd.mut_subcommand(name, |c| lay_out(c, &child));
    }
    cmd.help_template(format!("{head}\n{{all-args}}{{after-help}}"))
        .after_help(after)
}

/// The command line with its help pages.
pub fn command() -> Command {
    let mut root = Cli::command().bin_name("rsvsim").term_width(WIDTH);
    let names: Vec<String> = root
        .get_subcommands()
        .map(|c| c.get_name().to_string())
        .collect();
    for name in names {
        let path = name.clone();
        root = root.mut_subcommand(name, |c| lay_out(c, &path));
    }
    let text = overview(&root);
    root.override_help(text)
}

/// A help flag wins over the other arguments: `rsvsim run --bogus --help`
/// becomes `rsvsim run --help`. Not after `--`, nor for `test` and `config
/// set`, whose arguments are passed on or stored as they are.
pub fn help_first(args: Vec<OsString>) -> Vec<OsString> {
    let is_help = |a: &OsString| a == "-h" || a == "--help";
    if !args.iter().skip(1).take_while(|a| *a != "--").any(is_help) {
        return args;
    }
    let root = Cli::command();
    let mut at = &root;
    let mut out: Vec<OsString> = args.iter().take(1).cloned().collect();
    let mut path = Vec::new();
    for a in args.iter().skip(1) {
        if a == "--json" || a == "--verbose" || a == "-v" {
            continue;
        }
        let Some(sub) = a.to_str().and_then(|a| at.find_subcommand(a)) else {
            // a mistyped command: let clap say so
            if at.has_subcommands() && !a.to_string_lossy().starts_with('-') {
                return args;
            }
            break;
        };
        path.push(sub.get_name());
        out.push(a.clone());
        at = sub;
    }
    if path == ["test"] || path == ["config", "set"] {
        return args;
    }
    out.push("--help".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(cmd: &Command, path: &str, f: &mut impl FnMut(&str, &Command)) {
        for c in cmd.get_subcommands().filter(|c| c.get_name() != "help") {
            let p = format!("{path} {}", c.get_name()).trim().to_string();
            f(&p, c);
            walk(c, &p, f);
        }
    }

    fn args(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    fn help_text(path: &str) -> String {
        let line = format!("rsvsim {path} --help");
        command()
            .try_get_matches_from(args(&line))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn help_every_command_has_a_page_and_a_group() {
        let mut paths = Vec::new();
        walk(&Cli::command(), "", &mut |p, c| {
            let e = page(p).unwrap_or_else(|| panic!("no PAGES entry: {p}"));
            assert!(!e.examples.is_empty(), "{p} has no example");
            assert!(c.get_long_about().is_none(), "{p}: put details in PAGES");
            if !p.contains(' ') {
                let n = GROUPS
                    .iter()
                    .flat_map(|(_, names)| *names)
                    .filter(|n| **n == p)
                    .count();
                assert_eq!(n, 1, "{p} must be in one group");
            }
            paths.push(p.to_string());
        });
        assert_eq!(paths.len(), PAGES.len(), "PAGES has an unknown command");
        let grouped: usize = GROUPS.iter().map(|(_, n)| n.len()).sum();
        assert_eq!(grouped, paths.iter().filter(|p| !p.contains(' ')).count());
    }

    #[test]
    fn help_fits_80_columns() {
        let mut pages = vec![String::new()];
        pages.extend(PAGES.iter().map(|p| p.path.to_string()));
        for p in pages {
            for line in help_text(&p).lines() {
                let n = line.chars().count();
                assert!(n <= WIDTH, "`{p}` page, {n} columns: {line}");
            }
        }
    }

    #[test]
    fn help_page_layout() {
        for p in PAGES {
            let text = help_text(p.path);
            let first = text.lines().next().unwrap();
            assert!(
                first.starts_with(&format!("rsvsim {} - ", p.path)),
                "{first}"
            );
            assert!(
                text.contains(&format!("\nusage: rsvsim {}", p.path)),
                "{text}"
            );
            assert!(text.contains("\nExamples:\n  rsvsim "), "{text}");
        }
    }

    #[test]
    fn help_examples_parse() {
        for p in PAGES {
            for e in p.examples {
                let line = e.replace('"', "");
                if let Err(err) = command().try_get_matches_from(args(&line)) {
                    panic!("{e}\n{err}");
                }
                let start = format!("rsvsim {}", p.path);
                assert!(e.starts_with(&start), "{e} is on page {}", p.path);
            }
        }
    }

    #[test]
    fn help_flag_wins_over_other_arguments() {
        let f = |l: &str| help_first(args(l));
        assert_eq!(f("rsvsim run --bogus -h"), args("rsvsim run --help"));
        assert_eq!(
            f("rsvsim --json wave query --at --help"),
            args("rsvsim wave query --help")
        );
        assert_eq!(f("rsvsim --bogus --help"), args("rsvsim --help"));
        // left alone
        for l in [
            "rsvsim run",
            "rsvsim run -- --help",
            "rsvsim runn --help",
            "rsvsim test --test sim -- --help",
            "rsvsim test --test sim --help",
            "rsvsim config set a.b --help",
        ] {
            assert_eq!(f(l), args(l));
        }
    }
}
