//! ngspice raw files (`.raw`, ASCII or binary) as waveforms (P8e, transient
//! part brought forward).
//!
//! A raw file holds one or more plots (analyses). Each has a header
//! (`Title:`, `Plotname:`, `Flags: real|complex`, `No. Variables:`,
//! `No. Points:`, `Variables:` with one `index name type` line per vector)
//! and then either `Values:` (text: per point its index, then one value per
//! vector; complex values as `re,im`) or `Binary:` (little-endian f64 per
//! value, two for complex). The first vector is the scale (time for a
//! transient analysis, frequency for AC, the swept source for DC).

use std::sync::Arc;

use crate::{Changes, Sig, samples::Times};

/// One analysis from a raw file.
#[derive(Clone, Debug)]
pub struct RawPlot {
    pub title: String,
    /// `Date:` as written (ngspice: `Thu Dec 25 10:31:02  2025`).
    pub date: String,
    pub name: String,
    pub complex: bool,
    /// (name, type) per vector; the first is the scale.
    pub vars: Vec<(String, String)>,
    /// The values of each vector; complex values keep only the real part
    /// here, `imag` holds the imaginary parts.
    pub columns: Vec<Column>,
    pub imag: Vec<Column>,
}

/// The values of a vector. Signals made from it share them.
pub type Column = Arc<Vec<f64>>;

/// Columns from rows, each with a value for every vector.
pub fn columns(rows: &[Vec<f64>]) -> Vec<Column> {
    let n = rows.first().map_or(0, Vec::len);
    let at = |r: &Vec<f64>, k: usize| r.get(k).copied().unwrap_or(f64::NAN);
    (0..n)
        .map(|k| Arc::new(rows.iter().map(|r| at(r, k)).collect()))
        .collect()
}

impl RawPlot {
    /// How many points it has.
    pub fn len(&self) -> usize {
        self.columns.first().map_or(0, |c| c.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Which analysis and when it ran, as a heading:
    /// `Transient analysis @2025-12-25 10:31:02`.
    pub fn about(&self) -> String {
        let name = analysis_name(&self.name);
        match iso_date(&self.date) {
            Some(d) => format!("{name} @{d}"),
            None if self.date.is_empty() => name,
            None => format!("{name} @{}", self.date),
        }
    }

    /// True for a transient analysis (the scale is time).
    pub fn is_transient(&self) -> bool {
        self.vars.first().is_some_and(|(n, t)| {
            t.eq_ignore_ascii_case("time") || n.eq_ignore_ascii_case("time")
        }) && !self.complex
    }

    /// True for an analysis that gives one value for each name, so that no
    /// vector is the scale: an operating point, poles and zeros, ...
    pub fn is_values(&self) -> bool {
        let l = self.name.to_lowercase();
        let named = [
            "operating point",
            "transfer function",
            "pole-zero",
            "sensitivity",
            "integrated noise",
        ]
        .iter()
        .any(|n| l.starts_with(n));
        let swept = self
            .vars
            .first()
            .is_some_and(|(_, t)| t.eq_ignore_ascii_case("frequency"));
        named && !swept && self.len() == 1
    }

    /// The plot as a raw file (text), which ngspice reads too.
    pub fn write(&self) -> String {
        let mut s = format!(
            "Title: {}\nDate: {}\nPlotname: {}\nFlags: {}\n\
             No. Variables: {}\nNo. Points: {}\nVariables:\n",
            self.title.replace(['\r', '\n'], " "),
            self.date,
            self.name,
            if self.complex { "complex" } else { "real" },
            self.vars.len(),
            self.len()
        );
        for (k, (name, kind)) in self.vars.iter().enumerate() {
            s.push_str(&format!("\t{k}\t{name}\t{kind}\n"));
        }
        s.push_str("Values:\n");
        for i in 0..self.len() {
            s.push_str(&format!(" {i}"));
            for (k, c) in self.columns.iter().enumerate() {
                let v = c.get(i).unwrap_or(&f64::NAN);
                s.push_str(&format!("\t{v:e}"));
                if self.complex {
                    let im = self.imag.get(k).and_then(|c| c.get(i));
                    s.push_str(&format!(",{:e}", im.unwrap_or(&0.0)));
                }
                s.push('\n');
            }
        }
        s
    }

    /// The vectors (not the scale) as analog signals over time.
    pub fn signals(&self) -> Vec<Sig> {
        let Some((time, rest)) = self.columns.split_first() else {
            return Vec::new();
        };
        self.vars
            .iter()
            .skip(1)
            .zip(rest)
            .map(|((name, _), values)| Sig {
                name: display_name(name),
                changes: Changes::samples(
                    Times::Seconds(time.clone()),
                    values.clone(),
                ),
                linear: true,
            })
            .collect()
    }
}

/// ngspice stores branch currents as `v1#branch`; show them as `i(v1)`, as
/// ngspice's own shell does.
pub fn display_name(name: &str) -> String {
    match name.strip_suffix("#branch") {
        Some(dev) => format!("i({dev})"),
        None => name.to_string(),
    }
}

/// Read every plot in a raw file.
pub fn parse(bytes: &[u8]) -> Result<Vec<RawPlot>, String> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0) {
        return Err(
            "this looks like a UTF-16 raw file (LTspice); rsvsim reads ngspice raw files"
                .into(),
        );
    }
    let mut plots = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        // skip blank space between plots
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let (plot, next) = parse_plot(bytes, pos)?;
        plots.push(plot);
        pos = next;
    }
    if plots.is_empty() {
        return Err("no plots in the raw file".into());
    }
    Ok(plots)
}

fn line_at(bytes: &[u8], pos: usize) -> (String, usize) {
    let end = bytes[pos..]
        .iter()
        .position(|b| *b == b'\n')
        .map_or(bytes.len(), |i| pos + i);
    (
        String::from_utf8_lossy(&bytes[pos..end])
            .trim_end_matches('\r')
            .to_string(),
        (end + 1).min(bytes.len()),
    )
}

fn parse_plot(
    bytes: &[u8],
    mut pos: usize,
) -> Result<(RawPlot, usize), String> {
    let mut plot = RawPlot {
        title: String::new(),
        date: String::new(),
        name: String::new(),
        complex: false,
        vars: Vec::new(),
        columns: Vec::new(),
        imag: Vec::new(),
    };
    let (mut nvars, mut npoints) = (None::<usize>, None::<usize>);
    loop {
        if pos >= bytes.len() {
            return Err(
                "the raw file ends before its data (`Values:` or `Binary:`)"
                    .into(),
            );
        }
        let (line, next) = line_at(bytes, pos);
        pos = next;
        let (key, value) = line.split_once(':').unwrap_or((line.as_str(), ""));
        let (key, value) = (key.trim().to_lowercase(), value.trim());
        match key.as_str() {
            "title" => plot.title = value.to_string(),
            "date" => plot.date = value.to_string(),
            "plotname" => plot.name = value.to_string(),
            "flags" => plot.complex = value.to_lowercase().contains("complex"),
            "no. variables" => {
                nvars = Some(
                    value
                        .parse()
                        .map_err(|_| format!("bad `No. Variables: {value}`"))?,
                )
            }
            "no. points" => {
                npoints = Some(
                    value
                        .parse()
                        .map_err(|_| format!("bad `No. Points: {value}`"))?,
                )
            }
            "variables" => {
                let n = nvars
                    .ok_or("`Variables:` comes before `No. Variables:`")?;
                for _ in 0..n {
                    let (l, next) = line_at(bytes, pos);
                    pos = next;
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() < 2 {
                        return Err(format!("bad variable line `{l}`"));
                    }
                    plot.vars.push((
                        f[1].to_string(),
                        f.get(2).unwrap_or(&"").to_string(),
                    ));
                }
            }
            "values" | "binary" => {
                let n = nvars.ok_or("no `No. Variables:` in the raw file")?;
                let p = npoints.ok_or("no `No. Points:` in the raw file")?;
                if plot.vars.len() != n {
                    return Err("no `Variables:` list in the raw file".into());
                }
                pos = if key == "values" {
                    read_ascii(bytes, pos, &mut plot, p)?
                } else {
                    read_binary(bytes, pos, &mut plot, p)?
                };
                return Ok((plot, pos));
            }
            _ => {} // Command:, Option:, ... are not needed
        }
    }
}

fn shared(columns: Vec<Vec<f64>>) -> Vec<Column> {
    let whole = |mut c: Vec<f64>| {
        c.shrink_to_fit();
        Arc::new(c)
    };
    columns.into_iter().map(whole).collect()
}

fn read_ascii(
    bytes: &[u8],
    mut pos: usize,
    plot: &mut RawPlot,
    npoints: usize,
) -> Result<usize, String> {
    let n = plot.vars.len();
    let mut re: Vec<Vec<f64>> = vec![Vec::new(); n];
    let mut im = re.clone();
    let mut token = || -> Option<String> {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        (pos > start)
            .then(|| String::from_utf8_lossy(&bytes[start..pos]).into_owned())
    };
    for i in 0..npoints {
        let idx = token().ok_or_else(|| {
            format!("the data ends at point {i} of {npoints}")
        })?;
        if idx.parse::<usize>().is_err() {
            return Err(format!(
                "expected the index of point {i}, found `{idx}`"
            ));
        }
        for (k, (re, im)) in re.iter_mut().zip(&mut im).enumerate() {
            let t = token().ok_or_else(|| {
                format!("the data ends at point {i}, vector {k}")
            })?;
            let (r, m) = match t.split_once(',') {
                Some((a, b)) => (a, Some(b)),
                None => (t.as_str(), None),
            };
            re.push(
                r.parse()
                    .map_err(|_| format!("point {i}: `{t}` is not a number"))?,
            );
            if plot.complex {
                im.push(m.and_then(|m| m.parse().ok()).unwrap_or(0.0));
            }
        }
    }
    plot.columns = shared(re);
    if plot.complex {
        plot.imag = shared(im);
    }
    Ok(pos)
}

fn read_binary(
    bytes: &[u8],
    pos: usize,
    plot: &mut RawPlot,
    npoints: usize,
) -> Result<usize, String> {
    let n = plot.vars.len();
    let per = if plot.complex { 16 } else { 8 };
    let need = npoints * n * per;
    if let Some(end) = repeated(bytes, pos, n * per, npoints) {
        return Ok(read_repeated(bytes, pos..end, plot));
    }
    if bytes.len() < pos + need {
        return Err(format!(
            "the binary data is cut short ({} of {need} bytes)",
            bytes.len() - pos
        ));
    }
    let f = |at: usize| {
        f64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]))
    };
    // one vector after the other, straight into its column
    let column = |k: usize, part: usize| -> Column {
        let first = pos + k * per + part;
        Arc::new((0..npoints).map(|i| f(first + i * n * per)).collect())
    };
    plot.columns = (0..n).map(|k| column(k, 0)).collect();
    if plot.complex {
        plot.imag = (0..n).map(|k| column(k, 8)).collect();
    }
    Ok(pos + need)
}

/// With `.options interp` ngspice 47 writes points several times to a binary
/// file and counts each once. Where such data ends; `None` if it is not like
/// that: a file with other data is not guessed at.
fn repeated(
    bytes: &[u8],
    pos: usize,
    row: usize,
    npoints: usize,
) -> Option<usize> {
    let rest = bytes.get(pos + npoints.checked_mul(row)?..)?;
    let blank = |b: &[u8]| b.iter().all(u8::is_ascii_whitespace);
    if row == 0 || rest.starts_with(b"Title:") || blank(rest) {
        return None;
    }
    let data = &bytes[pos..];
    let rows = data
        .chunks(row)
        .take_while(|r| r.len() == row && !r.starts_with(b"Title:"));
    let (mut count, mut different) = (0, 0);
    let mut last: Option<&[u8]> = None;
    for r in rows {
        count += 1;
        different += usize::from(last != Some(r));
        last = Some(r);
    }
    let after = &data[count * row..];
    (different == npoints && (after.starts_with(b"Title:") || blank(after)))
        .then_some(pos + count * row)
}

/// The data of [`repeated`], each point once.
fn read_repeated(
    bytes: &[u8],
    at: std::ops::Range<usize>,
    plot: &mut RawPlot,
) -> usize {
    let per = if plot.complex { 16 } else { 8 };
    let mut rows: Vec<&[u8]> =
        bytes[at.clone()].chunks(plot.vars.len() * per).collect();
    rows.dedup();
    let column = |k: usize, part: usize| -> Column {
        let first = k * per + part;
        let value = |r: &&[u8]| {
            f64::from_le_bytes(r[first..first + 8].try_into().unwrap_or([0; 8]))
        };
        Arc::new(rows.iter().map(value).collect())
    };
    let n = plot.vars.len();
    plot.columns = (0..n).map(|k| column(k, 0)).collect();
    if plot.complex {
        plot.imag = (0..n).map(|k| column(k, 8)).collect();
    }
    at.end
}

/// `DC transfer characteristic` is `DC analysis`; others keep their words.
fn analysis_name(plot: &str) -> String {
    let l = plot.to_lowercase();
    if l.starts_with("dc transfer") {
        "DC analysis".into()
    } else if l.starts_with("transient") {
        "Transient analysis".into()
    } else if l.starts_with("ac analysis") {
        "AC analysis".into()
    } else if plot.is_empty() {
        "Analysis".into()
    } else {
        plot.to_string()
    }
}

/// `Thu Dec 25 10:31:02  2025` as `2025-12-25 10:31:02`.
fn iso_date(date: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct",
        "nov", "dec",
    ];
    let f: Vec<&str> = date.split_whitespace().collect();
    let [_, month, day, time, year] = f.as_slice() else {
        return None;
    };
    let month = month.to_lowercase();
    let month = MONTHS.iter().position(|m| *m == month)? + 1;
    let day: u32 = day.parse().ok()?;
    let year: u32 = year.parse().ok()?;
    let hms: Vec<&str> = time.split(':').collect();
    let two = |t: &&str| t.len() == 2 && t.parse::<u8>().is_ok();
    (hms.len() == 3 && hms.iter().all(two))
        .then(|| format!("{year:04}-{month:02}-{day:02} {time}"))
}

/// The signals of the first transient analysis in a raw file, and its
/// heading ([`RawPlot::about`]).
pub fn read_transient(
    path: &std::path::Path,
) -> Result<(Vec<Sig>, String), String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let plots =
        parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    match plots.iter().find(|p| p.is_transient()) {
        Some(p) => Ok((p.signals(), p.about())),
        None => Err(format!(
            "{}: no transient analysis (found: {}); plot DC/AC with `rsvsim plot --analysis dc|ac`",
            path.display(),
            plots
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Val;

    pub const ASCII: &str = "Title: * rc test
Date: Thu Dec 24 10:00:00  2026
Plotname: Transient Analysis
Flags: real
No. Variables: 3
No. Points: 3
Variables:
\t0\ttime\ttime
\t1\tv(out)\tvoltage
\t2\ti(v1)\tcurrent
Values:
 0\t0.000000000000000e+00
\t0.000000000000000e+00
\t-1.000000000000000e-03

 1\t1.000000000000000e-09
\t6.321205588285577e-01
\t-3.678794411714423e-04

 2\t2.000000000000000e-09
\t8.646647167633873e-01
\t-1.353352832366127e-04

";

    /// A binary raw file with the same data, plus an AC plot before it.
    pub fn binary() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(
            b"Title: * rc test\nDate: x\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 2\nNo. Points: 1\nVariables:\n\t0\tfrequency\tfrequency\n\t1\tv(out)\tvoltage\nBinary:\n",
        );
        for x in [1e3, 0.0, 0.5, -0.5] {
            b.extend_from_slice(&f64::to_le_bytes(x));
        }
        b.extend_from_slice(
            b"Title: * rc test\nDate: x\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 3\nNo. Points: 3\nVariables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\n\t2\ti(v1)\tcurrent\nBinary:\n",
        );
        for row in [
            [0.0, 0.0, -1e-3],
            [1e-9, 0.6321205588285577, -3.678794411714423e-4],
            [2e-9, 0.8646647167633873, -1.353352832366127e-4],
        ] {
            for x in row {
                b.extend_from_slice(&f64::to_le_bytes(x));
            }
        }
        b
    }

    #[test]
    fn the_heading_names_the_analysis_and_its_time() {
        let about = |name: &str, date: &str| {
            let raw = format!(
                "Title: t\nDate: {date}\nPlotname: {name}\nFlags: real\n\
                 No. Variables: 1\nNo. Points: 1\nVariables:\n\
                 \t0\ttime\ttime\nValues:\n0\t0\n"
            );
            parse(raw.as_bytes()).unwrap()[0].about()
        };
        assert_eq!(
            about("Transient Analysis", "Thu Dec 25 10:31:02  2025"),
            "Transient analysis @2025-12-25 10:31:02"
        );
        assert_eq!(
            about("DC transfer characteristic", "Fri Jan  2 00:05:09 2026"),
            "DC analysis @2026-01-02 00:05:09"
        );
        assert_eq!(
            about("AC Analysis", "2026/01/02 00:05"),
            "AC analysis @2026/01/02 00:05"
        );
        assert_eq!(about("Operating Point", ""), "Operating Point");
    }

    #[test]
    fn ascii_raw() {
        let p = parse(ASCII.as_bytes()).unwrap();
        assert_eq!(p.len(), 1);
        assert!(p[0].is_transient());
        let s = p[0].signals();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].name, "v(out)");
        assert!(s[0].linear);
        assert_eq!(s[0].changes.time(1), Some(1_000_000_000_000)); // 1 ns in zs
        assert_eq!(s[1].changes.value(0), Some(Val::Real(-1e-3)));
        assert_eq!(display_name("v1#branch"), "i(v1)");
        assert_eq!(display_name("v(out)"), "v(out)");
    }

    #[test]
    fn binary_raw_with_two_plots() {
        let p = parse(&binary()).unwrap();
        assert_eq!(p.len(), 2);
        assert!(p[0].complex && !p[0].is_transient());
        assert_eq!(p[0].imag[1][0], -0.5);
        assert!(p[1].is_transient());
        let a = parse(ASCII.as_bytes()).unwrap()[0].signals();
        let b = p[1].signals();
        assert_eq!(a[0].changes, b[0].changes, "ASCII and binary agree");
    }

    /// ngspice 47 with `.options interp`: points written several times,
    /// each counted once.
    #[test]
    fn repeated_points_are_read_once() {
        let plot = |times: &[usize], count: usize| -> Vec<u8> {
            let mut b = format!(
                "Title: x\nPlotname: Transient Analysis\nFlags: real\n\
                 No. Variables: 2\nNo. Points: {count}\nVariables:\n\
                 \t0\ttime\ttime\n\t1\tv(a)\tvoltage\nBinary:\n"
            )
            .into_bytes();
            for (i, n) in times.iter().enumerate() {
                let i = i as f64;
                for _ in 0..*n {
                    b.extend(i.to_le_bytes());
                    b.extend((i * 2.0).to_le_bytes());
                }
            }
            b
        };
        let file = [plot(&[3, 1, 2], 3), plot(&[1, 1], 2)].concat();
        let p = parse(&file).unwrap();
        assert_eq!((p[0].len(), p[1].len()), (3, 2));
        assert_eq!(*p[0].columns[1], [0.0, 2.0, 4.0]);
        // not as many different points as it says
        assert!(parse(&plot(&[3, 1, 2], 4)).is_err());
    }

    #[test]
    fn errors() {
        assert!(
            parse(b"Title: x\nNo. Variables: 2\n")
                .unwrap_err()
                .contains("ends")
        );
        let mut cut = binary();
        cut.truncate(cut.len() - 4);
        assert!(parse(&cut).unwrap_err().contains("cut short"));
        assert!(
            parse(&[0xff, 0xfe, b'T', 0])
                .unwrap_err()
                .contains("LTspice")
        );
        let bad = ASCII.replace("6.321205588285577e-01", "oops");
        assert!(parse(bad.as_bytes()).unwrap_err().contains("oops"));
    }
}
