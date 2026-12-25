//! `rsvsim ports`: list a module's parameters and ports.

use std::{path::Path, process::ExitCode};

use rsvsim_hdl::{ParseOptions, parse_file, parse_number, select_module};

use crate::output::{CmdResult, print_json};

pub struct Args<'a> {
    pub file: &'a str,
    pub top: Option<&'a str>,
    pub include: &'a [String],
    pub define: &'a [String],
    pub param: &'a [String],
}

pub fn run(json: bool, args: &Args) -> CmdResult {
    let mut opts = ParseOptions {
        include_dirs: args.include.iter().map(Into::into).collect(),
        ..Default::default()
    };
    for d in args.define {
        let (name, value) = match d.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (d.clone(), None),
        };
        opts.defines.push((name, value));
    }
    for g in args.param {
        let (name, value) = g
            .split_once('=')
            .ok_or_else(|| format!("-G {g}: expected NAME=VALUE"))?;
        let v =
            parse_number(value.trim()).map_err(|e| format!("-G {g}: {e}"))?;
        opts.params.insert(name.trim().to_string(), v);
    }

    let modules =
        parse_file(Path::new(args.file), &opts).map_err(|e| e.to_string())?;
    let module = select_module(&modules, args.top)
        .map_err(|e| format!("{}: {e}", args.file))?;

    if json {
        #[derive(serde::Serialize)]
        struct Report<'a> {
            ok: bool,
            file: &'a str,
            module: &'a rsvsim_hdl::Module,
        }
        print_json(&Report {
            ok: true,
            file: args.file,
            module,
        });
        return Ok(ExitCode::SUCCESS);
    }

    println!(
        "module {} ({} ports, {})",
        module.name,
        module.ports.len(),
        module.style
    );
    if !module.parameters.is_empty() {
        let params: Vec<String> = module
            .parameters
            .iter()
            .map(|p| match p.value {
                Some(v) if p.overridden => format!("{}={v} (-G)", p.name),
                Some(v) => format!("{}={v}", p.name),
                None => format!(
                    "{}=? ({})",
                    p.name,
                    p.note.as_deref().unwrap_or("unknown")
                ),
            })
            .collect();
        println!("parameters: {}", params.join(", "));
    }
    let rows: Vec<[String; 5]> = module
        .ports
        .iter()
        .map(|p| {
            [
                p.direction.map_or("-".into(), |d| d.to_string()),
                p.width.map_or("?".into(), |w| w.to_string()),
                match (p.msb, p.lsb) {
                    (Some(m), Some(l)) => format!("[{m}:{l}]"),
                    _ => String::new(),
                },
                p.name.clone(),
                {
                    let mut t = p.data_type.clone();
                    if let Some(u) = &p.unpacked {
                        t.push_str(&format!("  unpacked {u}"));
                    }
                    if let Some(n) = &p.note {
                        t.push_str(&format!("  ({n})"));
                    }
                    t
                },
            ]
        })
        .collect();
    let header = ["DIR", "WIDTH", "BITS", "NAME", "TYPE"];
    let mut widths = header.map(str::len);
    for r in &rows {
        for (w, cell) in widths.iter_mut().zip(r) {
            *w = (*w).max(cell.len());
        }
    }
    let line = |cells: [&str; 5]| {
        format!(
            "  {:w0$}  {:>w1$}  {:w2$}  {:w3$}  {}",
            cells[0],
            cells[1],
            cells[2],
            cells[3],
            cells[4],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3]
        )
    };
    println!("{}", line(header));
    for r in &rows {
        println!("{}", line([&r[0], &r[1], &r[2], &r[3], &r[4]]).trim_end());
    }
    Ok(ExitCode::SUCCESS)
}
