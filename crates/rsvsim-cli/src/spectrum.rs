//! `rsvsim wave spectrum`: THD, SNR, SNDR, SFDR and ENOB of a signal, and
//! its spectrum as a plot or as data.

use std::{path::Path, process::ExitCode};

use rsvsim_wave::{
    spectrum::{self, Options, Spectrum},
    xy,
};
use serde_json::{Value, json};

use crate::{
    cli::Window,
    output::{CmdResult, print_json},
    sim::Global,
    wave::{Loaded, Wanted, load, write_bytes},
    wavedata::{self, plot::unit_of},
};

pub struct Opts<'a> {
    pub signals: &'a [String],
    pub file: Option<&'a str>,
    pub freq: Option<&'a str>,
    pub clock: Option<&'a str>,
    pub points: Option<usize>,
    pub window: Option<&'a str>,
    pub harmonics: usize,
    pub band: Option<&'a str>,
    pub output: Option<&'a Path>,
    pub log: bool,
    pub exprs: &'a [String],
    pub time_unit: &'a str,
    pub range: &'a Window,
}

pub fn spectrum(g: Global, o: Opts) -> CmdResult {
    let options = Options {
        points: o.points,
        harmonics: o.harmonics,
        ..Options::parse(
            o.window.unwrap_or_default(),
            o.freq.unwrap_or_default(),
            o.band.unwrap_or_default(),
        )?
    };
    let Loaded {
        cwd,
        path,
        sigs,
        clock,
        range,
    } = load(&Wanted {
        signals: o.signals,
        file: o.file,
        clock: o.clock,
        output: o.output,
        exprs: o.exprs,
        time_unit: o.time_unit,
        range: o.range,
    })?;
    let mut results: Vec<(String, Spectrum)> = Vec::new();
    for s in &sigs {
        let r = match &clock {
            Some(c) => spectrum::sample(s, c, range)
                .and_then(|x| spectrum::of_samples(x, &options)),
            None => spectrum::of_signal(s, range, &options),
        };
        let name = s.name.strip_prefix("TOP.").unwrap_or(&s.name);
        results.push((name.into(), r.map_err(|e| format!("{name}: {e}"))?));
    }
    let out = o
        .output
        .map(|p| {
            let look = (&options, clock.is_some(), o.log);
            write(&cwd, p, &path, &results, look)
        })
        .transpose()?;
    let failed = results.iter().any(|(_, s)| s.reading.is_err());
    if g.json {
        print_json(&json!({
            "ok": !failed, "file": path, "output": out,
            "signals": results.iter()
                .map(|(n, s)| to_json(n, s)).collect::<Vec<_>>(),
        }));
    } else {
        for (i, (name, s)) in results.iter().enumerate() {
            if i > 0 {
                println!();
            }
            show(name, s);
        }
        if let Some(out) = out {
            eprintln!("wrote {}", crate::render::display_path(&out, &cwd));
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn show(name: &str, s: &Spectrum) {
    let unit = unit_of(name);
    println!("{name}: {}", s.about());
    println!("  {:<10} {}", "DC", xy::si6(s.dc, unit));
    let r = match &s.reading {
        Ok(r) => r,
        Err(e) => return println!("  no reading: {e}"),
    };
    for (what, value) in r.rows(unit) {
        println!("  {what:<10} {value}");
    }
    if r.harmonics.is_empty() {
        return;
    }
    println!("  Harmonics:");
    for h in &r.harmonics {
        println!(
            "    {:>3}  {:<14} {:<14} {:.1} dBc",
            h.n,
            xy::si(h.freq, "Hz"),
            xy::si(h.amplitude, unit),
            20.0 * (h.amplitude / r.amplitude).log10()
        );
    }
}

fn to_json(name: &str, s: &Spectrum) -> Value {
    let mut v = json!({
        "signal": name,
        "unit": unit_of(name),
        "from_s": wavedata::measure::seconds(s.range.0),
        "to_s": wavedata::measure::seconds(s.range.1),
        "samples": s.samples,
        "sample_rate": s.rate,
        "window": s.window.name(),
        "dc": s.dc,
    });
    match &s.reading {
        Ok(r) => {
            v["freq"] = json!(r.freq);
            v["amplitude"] = json!(r.amplitude);
            v["thd_percent"] = json!(100.0 * r.thd);
            v["thd_db"] = json!(r.thd_db());
            v["snr_db"] = json!(r.snr);
            v["sndr_db"] = json!(r.sndr);
            v["sfdr_db"] = json!(r.sfdr);
            v["spur_freq"] = json!(r.spur);
            v["enob"] = json!(r.enob);
            v["harmonics"] = r
                .harmonics
                .iter()
                .map(|h| {
                    json!({
                        "n": h.n, "freq": h.freq, "amplitude": h.amplitude,
                    })
                })
                .collect();
        }
        Err(e) => v["error"] = json!(e),
    }
    v
}

fn write(
    cwd: &Path,
    output: &Path,
    source: &Path,
    results: &[(String, Spectrum)],
    (o, clocked, log): (&Options, bool, bool),
) -> Result<std::path::PathBuf, String> {
    let title = source
        .file_name()
        .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
    let list: Vec<_> = results.iter().map(|(n, s)| (n.clone(), s)).collect();
    let ext = output
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    // several tones: up to the last one's harmonics
    let range = results
        .iter()
        .map(|(_, s)| spectrum::span(s, o, clocked))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    let bytes = spectrum::encode(&title, &list, &ext, log, range)
        .map_err(|e| format!("{}: {e}", output.display()))?;
    write_bytes(cwd, output, &bytes)
}
