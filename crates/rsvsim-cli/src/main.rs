//! `rsvsim`: run Verilog/SystemVerilog simulations with Verilator on Windows,
//! Linux and macOS. See `docs/plan.md`: section 4 lists the commands,
//! section 5 the phases. Every command in section 4 is implemented.

mod calc;
mod cli;
mod config;
mod debug;
mod doctor;
mod example;
mod help;
mod init;
mod install;
mod mcp;
mod output;
mod ports;
mod render;
mod rusttest;
mod setup;
mod sim;
mod spice;
mod testsv;
mod toolchain;
mod wave;

use std::process::ExitCode;

// The trace reader lives in rsvsim-wave (shared with rsvsim-vision).
pub(crate) use rsvsim_wave as wavedata;

use clap::FromArgMatches;
use cli::{Cli, Command, ConfigAction, WaveAction};

fn main() -> ExitCode {
    let args = help::help_first(std::env::args_os().collect());
    let matches = help::command().get_matches_from(args);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let json = cli.json;
    let g = sim::Global {
        json,
        verbose: cli.verbose,
    };
    let result = match &cli.command {
        Command::Doctor { choose } => doctor::run(json, *choose),
        Command::Init { force } => init::run(json, *force),
        Command::Lint {
            design,
            watch,
            backend,
        } => sim::lint(g, design, *watch, *backend),
        Command::Build { build } => sim::build(g, build),
        Command::Run {
            build,
            example,
            watch,
            args,
        } => {
            let start = if *example { example::enter() } else { Ok(()) };
            let result = start.and_then(|()| sim::run(g, build, args, *watch));
            if *example && !json && matches!(result, Ok(ExitCode::SUCCESS)) {
                example::next_steps();
            }
            result
        }
        Command::Cov { build, show, args } => sim::cov(g, build, args, *show),
        Command::TestSv {
            build,
            seeds,
            junit,
            rerun_failed,
            filter,
            timeout,
            parallel,
            watch,
        } => testsv::run(
            g,
            build,
            &testsv::Opts {
                seeds: *seeds,
                junit: junit.clone(),
                rerun_failed: *rerun_failed,
                filter: filter.clone(),
                timeout: *timeout,
                parallel: *parallel,
            },
            *watch,
        ),
        Command::Clean => sim::clean(g),
        Command::Wave { action: None } => wave::open(g, None),
        Command::Wave {
            action: Some(WaveAction::Open { file }),
        } => wave::open(g, file.as_deref()),
        Command::Wave {
            action:
                Some(WaveAction::Query {
                    signal,
                    file,
                    at,
                    first,
                    changes: _,
                    list,
                    window,
                }),
        } => wave::query(
            g,
            wave::QueryOpts {
                signal: signal.as_deref(),
                file: file.as_deref(),
                at: at.as_deref(),
                first: first.as_deref(),
                list: *list,
                window,
            },
        ),
        Command::Wave {
            action:
                Some(WaveAction::Diff {
                    a,
                    b,
                    map,
                    ignore,
                    show,
                    open,
                    window,
                }),
        } => wave::diff(
            g,
            wave::DiffOpts {
                a,
                b,
                map,
                ignore,
                show: *show,
                open: *open,
                window,
            },
        ),
        Command::Setup {
            yes,
            cxx,
            install,
            docker,
        } => match (install, json) {
            (true, true) => Err("--install doesn't work with --json".into()),
            (true, false) => install::run(*yes, cxx.as_deref(), *docker),
            (false, _) => setup::run(json, *yes, cxx.as_deref()),
        },
        Command::Config { action } => match action {
            ConfigAction::Show => config::show(json),
            ConfigAction::Edit => config::edit(json),
            ConfigAction::Set { key, value } => config::set(json, key, value),
        },
        Command::Ports {
            file,
            top,
            include,
            define,
            param,
        } => ports::run(
            json,
            &ports::Args {
                file,
                top: top.as_deref(),
                include,
                define,
                param,
            },
        ),
        Command::Debug {
            build,
            commands,
            gui,
            mcp_serve,
            machine,
            args,
        } => {
            if *gui {
                debug::gui(g, build, *mcp_serve)
            } else {
                debug::run(g, build, commands.as_deref(), args, *machine)
            }
        }
        Command::Mcp { attach } => mcp::run(attach.as_ref()),
        Command::Test { args } => rusttest::run(g, args),
        Command::Spice {
            circuit,
            raw,
            ascii,
            backend,
            plot,
            output,
            vision,
        } => spice::run(
            g,
            spice::SpiceOpts {
                circuit,
                raw: raw.as_deref(),
                ascii: *ascii,
                backend: *backend,
                plot,
                output,
                vision: *vision,
            },
        ),
        Command::Vision {
            file,
            add,
            session,
            cursors,
            time_unit,
            screenshot,
            exprs,
            compare,
            log,
            analysis,
            mcp_serve,
        } => wave::vision(
            g,
            wave::VisionOpts {
                file: file.as_deref(),
                add,
                session: session.as_deref(),
                cursors: cursors.as_deref(),
                time_unit,
                screenshot: screenshot.as_deref(),
                exprs,
                compare: compare.as_deref(),
                log: log.as_deref(),
                analysis: analysis.as_deref(),
                mcp_serve: *mcp_serve,
            },
        ),
        Command::Calc {
            args,
            file,
            time_unit,
            functions,
            window,
        } => calc::calc(
            g,
            calc::CalcOpts {
                args,
                file: file.as_deref(),
                time_unit,
                list: *functions,
                window,
            },
        ),
        Command::Plot {
            signals,
            file,
            output,
            width,
            title,
            time_unit,
            analysis,
            exprs,
            open,
            window,
        } => wave::plot(
            g,
            wave::PlotOpts {
                signals,
                file: file.as_deref(),
                output,
                width: *width,
                title: title.as_deref(),
                time_unit,
                analysis: analysis.as_deref(),
                exprs,
                open: *open,
                window,
            },
        ),
    };
    match result {
        Ok(code) => code,
        // empty: the details were already printed (e.g. as --json)
        Err(message) if message.is_empty() => ExitCode::FAILURE,
        Err(message) => output::report_error(json, &message),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cli_definition_is_valid() {
        super::help::command().debug_assert();
    }
}
