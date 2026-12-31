//! `rsvsim wave eye`: the eye diagram of a data signal, and jitter.

use std::process::ExitCode;

use rsvsim_wave::eye::{self, Eye, Options};
use serde_json::{Value, json};

use crate::{
    output::{CmdResult, print_json},
    sim::Global,
    wave::{Wanted, load, write_bytes},
    wavedata::{measure::seconds, plot::unit_of},
};

pub fn eye(g: Global, rate: &str, level: &str, o: &Wanted) -> CmdResult {
    let options = Options::parse(rate, level)?;
    if o.output.is_some() && o.signals.len() > 1 {
        return Err("-o writes one signal: name only that one".into());
    }
    let from = load(o)?;
    let mut rows = Vec::new();
    let mut out = None;
    for (i, s) in from.sigs.iter().enumerate() {
        let name = s.name.strip_prefix("TOP.").unwrap_or(&s.name);
        let unit = unit_of(name);
        let e = eye::of_signal(s, from.clock.as_ref(), from.range, &options)
            .map_err(|e| format!("{name}: {e}"))?;
        if let Some(p) = o.output {
            let ext = p
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            let file = from
                .path
                .file_name()
                .map_or_else(String::new, |f| f.to_string_lossy().into());
            let bytes = e
                .encode(&format!("{name} ({file})"), unit, &ext)
                .map_err(|e| format!("{}: {e}", p.display()))?;
            out = Some(write_bytes(&from.cwd, p, &bytes)?);
        }
        if g.json {
            rows.push(to_json(name, &e));
            continue;
        }
        if i > 0 {
            println!();
        }
        println!("{name}:");
        for (what, value) in e.rows(unit) {
            println!("  {what:<15} {value}");
        }
    }
    if g.json {
        print_json(&json!({
            "ok": true, "file": from.path, "output": out, "signals": rows,
        }));
    } else if let Some(out) = out {
        eprintln!("wrote {}", crate::render::display_path(&out, &from.cwd));
    }
    Ok(ExitCode::SUCCESS)
}

fn to_json(name: &str, e: &Eye) -> Value {
    let mut v = json!({
        "signal": name,
        "unit": unit_of(name),
        "from_s": seconds(e.range.0),
        "to_s": seconds(e.range.1),
        "bit_s": e.bit,
        "bits": e.bits,
        "edges": e.edges.len(),
        "level": e.level,
        "jitter_rms_s": e.rms,
        "jitter_pp_s": e.pp,
        "rise_minus_fall_s": e.skew,
        "eye_width_s": e.width(),
    });
    match e.opening() {
        Ok(o) => {
            v["eye_height"] = json!(o.height);
            v["one"] = json!(o.one);
            v["zero"] = json!(o.zero);
            v["q"] = json!(o.q);
            v["crossing_percent"] = json!(o.crossing);
        }
        Err(e) => v["error"] = json!(e),
    }
    if let Some(c) = &e.clock {
        v["clock"] = json!({
            "period_s": c.period,
            "period_jitter_rms_s": c.rms,
            "period_jitter_pp_s": c.pp,
            "cycle_to_cycle_rms_s": c.cycle_rms,
            "cycle_to_cycle_max_s": c.cycle_max,
        });
    }
    v
}
