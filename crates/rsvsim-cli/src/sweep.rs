//! `rsvsim sweep`: run an ngspice circuit for every value of a parameter and
//! measure each run.

use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use rsvsim_toolchain::rc::Config;
use serde_json::json;

use crate::{
    cli::Backend,
    compat::{self, Compat},
    output::{CmdResult, print_json},
    sim::{Global, load_config},
    spice, wave,
    wavedata::{
        param::{self, Sweep},
        raw::{self, RawPlot},
        spice_meas::{Kind, Netlist},
        xy::{self, XyPlot},
    },
};

pub struct Opts<'a> {
    pub circuit: &'a Path,
    pub params: &'a [String],
    pub measures: &'a [String],
    pub analysis: Option<&'a str>,
    pub output: Option<&'a Path>,
    pub keep: Option<&'a Path>,
    pub jobs: Option<usize>,
    pub backend: Option<Backend>,
    pub compat: Option<Compat>,
    pub vision: bool,
}

/// A result: its value and unit, or why there is none.
type Cell = Result<(f64, String), String>;
type Row = Result<Vec<(String, Cell)>, String>;

/// Files of a run, removed after it unless they are kept.
struct Files {
    circuit: PathBuf,
    raw: PathBuf,
    keep: bool,
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.circuit);
        if !self.keep {
            let _ = fs::remove_file(&self.raw);
            let _ = fs::remove_file(self.raw.with_extension("log"));
        }
    }
}

/// `name=formula`, or only the formula.
fn named(text: &str) -> (String, String) {
    crate::wavedata::expr::parse_named(text)
        .unwrap_or_else(|_| (text.trim().to_string(), text.trim().to_string()))
}

struct Job<'a> {
    config: &'a Config,
    o: &'a Opts<'a>,
    netlist: &'a str,
    sweeps: &'a [Sweep],
}

impl Job<'_> {
    /// `r1=1k_temp=25`, for the name of a kept file.
    fn label(&self, which: &[usize]) -> String {
        self.sweeps
            .iter()
            .zip(which)
            .map(|(s, k)| format!("{}={}", s.name, s.values[*k]))
            .collect::<Vec<_>>()
            .join("_")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "=_.-+".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .take(100)
            .collect()
    }

    fn run(&self, number: usize, which: &[usize]) -> Row {
        let mut text = self.netlist.to_string();
        for (s, k) in self.sweeps.iter().zip(which) {
            text = param::set(&text, &s.name, &s.values[*k])?;
        }
        let id = format!("rsvsim-{}-{number}", std::process::id());
        let raw = match self.o.keep {
            Some(d) => {
                d.join(format!("{:04}_{}.raw", number + 1, self.label(which)))
            }
            None => self.o.circuit.with_extension(format!("{id}.tmp.raw")),
        };
        // beside the circuit: its .include lines are relative to that
        let files = Files {
            circuit: self.o.circuit.with_extension(format!("{id}.tmp.cir")),
            raw,
            keep: self.o.keep.is_some(),
        };
        fs::write(&files.circuit, &text)
            .map_err(|e| format!("{}: {e}", files.circuit.display()))?;
        spice::simulate(
            self.config,
            &files.circuit,
            &files.raw,
            self.o.backend,
            self.o.compat,
            false,
            None,
        )
        // the files are gone when it is read
        .map_err(|e| e.replace(&format!(".{id}.tmp"), ""))?;
        let mut cells = Vec::new();
        let net = Netlist::parse(&text)?;
        if !net.statements.is_empty() {
            let bytes = fs::read(&files.raw)
                .map_err(|e| format!("{}: {e}", files.raw.display()))?;
            let plots = raw::parse(&bytes)?;
            let none = |k: Kind, _: &str| {
                Err(format!("the run has no {} analysis", k.name()))
            };
            let rows =
                wave::meas_rows(&net, &|k| wave::raw_plot(&plots, k), &none);
            for m in rows {
                let name = match &m.curve {
                    Some(c) => format!("{} ({c})", m.name),
                    None => m.name,
                };
                cells.push((name, m.result.map(|f| (f.value, String::new()))));
            }
        }
        let formulas: Vec<(String, String)> =
            self.o.measures.iter().map(|m| named(m)).collect();
        if !formulas.is_empty() {
            let texts: Vec<&str> =
                formulas.iter().map(|f| f.1.as_str()).collect();
            let r = crate::calc::numbers(&files.raw, self.o.analysis, &texts)?;
            cells.extend(formulas.iter().map(|f| f.0.clone()).zip(r));
        }
        Ok(cells)
    }
}

/// The results as an analysis: the first parameter is the x axis, and each
/// value of the others gives a curve.
fn to_plot(
    circuit: &str,
    sweeps: &[Sweep],
    runs: &[Vec<usize>],
    names: &[String],
    units: &[String],
    rows: &[Vec<Option<f64>>],
) -> RawPlot {
    // names of a raw file have no spaces
    let word = |n: &str| n.replace(char::is_whitespace, "_");
    let kind = |u: &str| {
        match u {
            "V" => "voltage",
            "A" => "current",
            "Hz" => "frequency",
            "s" => "time",
            _ => "notype",
        }
        .to_string()
    };
    let mut vars: Vec<(String, String)> = sweeps
        .iter()
        .map(|s| (word(&s.name), "notype".into()))
        .collect();
    vars.extend(names.iter().zip(units).map(|(n, u)| (word(n), kind(u))));
    let points: Vec<Vec<f64>> = runs
        .iter()
        .zip(rows)
        .map(|(w, r)| {
            sweeps
                .iter()
                .zip(w)
                .map(|(s, k)| s.numbers[*k])
                .chain(r.iter().map(|v| v.unwrap_or(f64::NAN)))
                .collect()
        })
        .collect();
    RawPlot {
        title: format!("Sweep of {circuit}"),
        date: String::new(),
        name: "Parameter sweep".into(),
        complex: false,
        vars,
        columns: raw::columns(&points),
        imag: Vec::new(),
    }
}

fn csv_field(t: &str) -> String {
    if t.contains([',', '"', '\n']) {
        format!("\"{}\"", t.replace('"', "\"\""))
    } else {
        t.to_string()
    }
}

/// Columns next to each other, the numbers at the right.
fn table(head: &[String], rows: &[Vec<String>]) -> String {
    let width: Vec<usize> = (0..head.len())
        .map(|k| {
            rows.iter()
                .map(|r| r[k].chars().count())
                .chain([head[k].chars().count()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |r: &[String]| {
        let cells: Vec<String> = r
            .iter()
            .zip(&width)
            .map(|(c, w)| format!("{}{c}", " ".repeat(w - c.chars().count())))
            .collect();
        cells.join("  ") + "\n"
    };
    let mut s = line(head);
    for r in rows {
        s.push_str(&line(r));
    }
    s
}

const PICTURES: [&str; 7] = ["svg", "pdf", "png", "eps", "ps", "html", "htm"];

pub fn run(g: Global, o: Opts) -> CmdResult {
    if !o.circuit.is_file() {
        return Err(format!("{} is not a file", o.circuit.display()));
    }
    let ext = o.output.map(|p| {
        p.extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    if let (Some(e), Some(p)) = (&ext, o.output) {
        if !["csv", "raw"].contains(&e.as_str())
            && !PICTURES.contains(&e.as_str())
        {
            return Err(format!(
                "{}: the output must end in .csv or .raw, or for a picture in \
                 .svg, .pdf, .png, .eps, .ps or .html",
                p.display()
            ));
        }
        if p.with_extension("") == o.circuit.with_extension("") && e == "raw" {
            return Err("that is the raw file of the circuit itself: choose \
                        another name"
                .into());
        }
    }
    if o.vision && ext.as_deref() != Some("raw") {
        return Err(
            "--vision opens the result: write it with -o NAME.raw".into()
        );
    }
    let sweeps = o
        .params
        .iter()
        .map(|p| Sweep::parse(p))
        .collect::<Result<Vec<_>, _>>()?;
    for (i, s) in sweeps.iter().enumerate() {
        if sweeps[..i]
            .iter()
            .any(|t| t.name.eq_ignore_ascii_case(&s.name))
        {
            return Err(format!("`{}` is swept twice", s.name));
        }
    }
    let runs = param::combinations(&sweeps)?;
    let bytes = fs::read(o.circuit)
        .map_err(|e| format!("can't read {}: {e}", o.circuit.display()))?;
    let mut netlist = compat::decode(&bytes);
    if let Some(c) = o.compat {
        let changed = compat::translate(&netlist, c);
        if !g.json {
            spice::show_changes(&changed.notes);
        }
        netlist = changed.text;
    }
    // mistakes show before anything runs
    for s in &sweeps {
        param::set(&netlist, &s.name, &s.values[0])?;
    }
    let circuit = o.circuit.display().to_string();
    let net =
        Netlist::parse(&netlist).map_err(|e| format!("{circuit}: {e}"))?;
    if net.statements.is_empty() && o.measures.is_empty() && o.keep.is_none() {
        return Err(format!(
            "nothing to measure: add --measure \"bw(v(out))\", or .meas lines \
             to {circuit}, or keep the raw files with --keep FOLDER"
        ));
    }
    if let Some(d) = o.keep {
        fs::create_dir_all(d)
            .map_err(|e| format!("can't create {}: {e}", d.display()))?;
    }
    let config = load_config()?;
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let jobs = o.jobs.unwrap_or(cores.min(8)).clamp(1, runs.len());
    if !g.json {
        eprintln!("{} runs of {circuit}, {jobs} at a time", runs.len());
    }
    let job = Job {
        config: &config,
        o: &o,
        netlist: &netlist,
        sweeps: &sweeps,
    };
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<Row>>> =
        Mutex::new(runs.iter().map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(which) = runs.get(k) else { break };
                    let r = job.run(k, which);
                    let mut d =
                        done.lock().unwrap_or_else(PoisonError::into_inner);
                    d[k] = Some(r);
                }
            });
        }
    });
    let results: Vec<Row> = done
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Err("it did not run".into())))
        .collect();
    // every run failed: say why once
    if results.iter().all(Result::is_err)
        && let Some(Err(e)) = results.first()
    {
        return Err(e.clone());
    }
    let mut names: Vec<String> = Vec::new();
    for (n, _) in results.iter().flatten().flatten() {
        if !names.contains(n) {
            names.push(n.clone());
        }
    }
    let cell = |r: &Row, n: &str| -> Option<Cell> {
        let cells = r.as_ref().ok()?;
        cells.iter().find(|c| c.0 == n).map(|c| c.1.clone())
    };
    let units: Vec<String> = names
        .iter()
        .map(|n| {
            results
                .iter()
                .filter_map(|r| cell(r, n)?.ok())
                .map(|c| c.1)
                .find(|u| !u.is_empty())
                .unwrap_or_default()
        })
        .collect();
    let values: Vec<Vec<Option<f64>>> = results
        .iter()
        .map(|r| names.iter().map(|n| Some(cell(r, n)?.ok()?.0)).collect())
        .collect();
    let mut problems = Vec::new();
    for (r, w) in results.iter().zip(&runs) {
        let at = job.label(w).replace('_', ", ");
        match r {
            Err(e) => problems.push(format!("{at}: {e}")),
            Ok(cells) => problems.extend(cells.iter().filter_map(|(n, c)| {
                Some(format!("{at}: {n}: {}", c.as_ref().err()?))
            })),
        }
    }
    let settings = |w: &[usize]| -> Vec<String> {
        sweeps
            .iter()
            .zip(w)
            .map(|(s, k)| s.values[*k].clone())
            .collect()
    };
    let mut output = None;
    if let (Some(p), Some(ext)) = (o.output, &ext) {
        if names.is_empty() {
            return Err("there are no measurements to write".into());
        }
        let file = o
            .circuit
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let plot = to_plot(&file, &sweeps, &runs, &names, &units, &values);
        let bytes = match ext.as_str() {
            "csv" => {
                let mut t: Vec<String> =
                    sweeps.iter().map(|s| csv_field(&s.name)).collect();
                t.extend(names.iter().zip(&units).map(|(n, u)| {
                    csv_field(&if u.is_empty() {
                        n.clone()
                    } else {
                        format!("{n} ({u})")
                    })
                }));
                let mut t = t.join(",") + "\n";
                for (w, r) in runs.iter().zip(&values) {
                    let mut l: Vec<String> =
                        settings(w).iter().map(|v| csv_field(v)).collect();
                    l.extend(r.iter().map(|v| {
                        v.map_or_else(String::new, |v| format!("{v:e}"))
                    }));
                    t.push_str(&(l.join(",") + "\n"));
                }
                t.into_bytes()
            }
            "raw" => plot.write().into_bytes(),
            _ => picture(&plot, &sweeps, ext)?,
        };
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        output = Some(wave::write_bytes(&cwd, p, &bytes)?);
    }
    if g.json {
        let rows: Vec<_> = runs
            .iter()
            .zip(&results)
            .map(|(w, r)| {
                let set: serde_json::Map<_, _> = sweeps
                    .iter()
                    .zip(settings(w))
                    .map(|(s, v)| (s.name.clone(), json!(v)))
                    .collect();
                match r {
                    Err(e) => json!({ "set": set, "error": e }),
                    Ok(cells) => {
                        let m: serde_json::Map<_, _> = cells
                            .iter()
                            .map(|(n, c)| {
                                let v = match c {
                                    Ok((v, u)) => {
                                        json!({ "value": v, "unit": u })
                                    }
                                    Err(e) => json!({ "error": e }),
                                };
                                (n.clone(), v)
                            })
                            .collect();
                        json!({ "set": set, "measured": m })
                    }
                }
            })
            .collect();
        print_json(&json!({
            "ok": problems.is_empty(), "runs": rows, "output": output,
            "kept": o.keep,
        }));
    } else {
        if !names.is_empty() {
            let head: Vec<String> = sweeps
                .iter()
                .map(|s| s.name.clone())
                .chain(names.iter().cloned())
                .collect();
            let rows: Vec<Vec<String>> = runs
                .iter()
                .zip(&values)
                .map(|(w, r)| {
                    let mut l = settings(w);
                    l.extend(r.iter().zip(&units).map(|(v, u)| {
                        v.map_or_else(
                            || "-".into(),
                            |v| match u.as_str() {
                                "dB" | "deg" | "%" => format!("{v:.3} {u}"),
                                "" => format!("{v:.5e}"),
                                u => xy::si6(v, u),
                            },
                        )
                    }));
                    l
                })
                .collect();
            print!("{}", table(&head, &rows));
        }
        for p in problems.iter().take(10) {
            eprintln!("failed: {p}");
        }
        if problems.len() > 10 {
            eprintln!("... and {} more", problems.len() - 10);
        }
        if let Some(p) = &output {
            eprintln!("wrote {}", p.display());
        }
        if let Some(d) = o.keep {
            eprintln!("the runs' raw files are in {}", d.display());
        }
    }
    if o.vision {
        open_window(g, &output, ext.as_deref())?;
    }
    Ok(if problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn picture(
    plot: &RawPlot,
    sweeps: &[Sweep],
    ext: &str,
) -> Result<Vec<u8>, String> {
    let p = XyPlot::from_raw(plot);
    let series = p
        .names()
        .iter()
        .skip(sweeps.len() - 1)
        .map(|n| p.series(n))
        .collect::<Result<Vec<_>, _>>()?;
    // what was never measured has nothing to draw
    let some = |s: &xy::Series| {
        s.curves
            .iter()
            .flat_map(|c| &c.points)
            .any(|p| p.1.is_finite())
    };
    let series: Vec<xy::Series> = series.into_iter().filter(some).collect();
    if series.is_empty() {
        return Err("nothing could be measured, so there is no plot".into());
    }
    let opts = xy::XyOptions {
        width: 900,
        title: Some(plot.title.clone()),
        x_range: None,
        log_x: Some(sweeps[0].log),
        cursors: Vec::new(),
    };
    if ext.starts_with("htm") {
        return Ok(xy::html(&p, &series, &opts).into_bytes());
    }
    let sheet = rsvsim_wave::vector::Sheet::Plot;
    rsvsim_wave::vector::encode(&xy::svg(&p, &series, &opts), ext, sheet)
}

fn open_window(
    g: Global,
    output: &Option<PathBuf>,
    ext: Option<&str>,
) -> Result<(), String> {
    let (Some(p), Some("raw")) = (output, ext) else {
        return Err(
            "--vision opens the result: write it with -o NAME.raw".into()
        );
    };
    let file = p.to_string_lossy().into_owned();
    wave::vision(
        g,
        wave::VisionOpts {
            file: Some(&file),
            add: &[],
            session: None,
            cursors: None,
            time_unit: "ns",
            screenshot: None,
            exprs: &[],
            compare: None,
            tol: "",
            time_tol: "",
            log: None,
            analysis: None,
            mcp_serve: None,
        },
    )
    .map(|_| ())
}
