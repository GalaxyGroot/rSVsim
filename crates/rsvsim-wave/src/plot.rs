//! Plots of waveforms (P8a `rsvsim plot`): digital lanes, buses with their
//! values, and analog curves (buses drawn as numbers, `real` signals, CSV
//! columns), as SVG, a self-contained HTML page with a hover cursor, or PNG.
//!
//! Every bus segment carries `data-t` (start time) and `data-v` (the value as
//! `Val::show` writes it), so a plot can be checked against `wave query`.

use crate::{Sig, Val, Zs, format_time};

/// How a lane is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Digital for 1 bit, hex bus for more, analog for real/CSV.
    Auto,
    Digital,
    Hex,
    Dec,
    Bin,
    Analog,
}

/// `name` or `name:style` (`hex`, `dec`, `bin`, `analog`, `digital`).
pub fn parse_spec(spec: &str) -> Result<(String, Style), String> {
    let Some((name, style)) = spec.rsplit_once(':') else {
        return Ok((spec.to_string(), Style::Auto));
    };
    let style = match style {
        "hex" => Style::Hex,
        "dec" => Style::Dec,
        "bin" => Style::Bin,
        "analog" | "a" => Style::Analog,
        "digital" | "d" => Style::Digital,
        other => {
            return Err(format!(
                "`{spec}`: unknown style `{other}` (hex, dec, bin, analog, digital)"
            ));
        }
    };
    Ok((name.to_string(), style))
}

/// `*` matches any text; a pattern also matches any end of a name after a
/// `.` (so `dut.*` finds `TOP.tb.dut.q`).
pub fn wildcard(pattern: &str, name: &str) -> bool {
    fn m(p: &[u8], n: &[u8]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some(b'*'), _) => {
                m(&p[1..], n) || (!n.is_empty() && m(p, &n[1..]))
            }
            (Some(a), Some(b)) if a == b => m(&p[1..], &n[1..]),
            _ => false,
        }
    }
    m(pattern.as_bytes(), name.as_bytes())
        || m(format!("*.{pattern}").as_bytes(), name.as_bytes())
}

/// The full names for signal specs (`name`, `scope.*`, `name:style`), in
/// order, each with its style.
pub fn resolve_specs(
    names: &[String],
    specs: &[String],
) -> Result<Vec<(String, Style)>, String> {
    let mut out: Vec<(String, Style)> = Vec::new();
    for spec in specs {
        let (name, style) = parse_spec(spec)?;
        let found: Vec<String> = if name.contains('*') {
            let hits: Vec<String> = names
                .iter()
                .filter(|n| wildcard(&name, n))
                .cloned()
                .collect();
            if hits.is_empty() {
                return Err(format!("no signal matches `{name}`"));
            }
            hits
        } else {
            vec![crate::resolve_name(
                names.iter().map(String::as_str),
                &name,
            )?]
        };
        for f in found {
            // the same signal again with another style gets its own lane
            if !out.iter().any(|(n, st)| *n == f && *st == style) {
                out.push((f, style));
            }
        }
    }
    Ok(out)
}

/// One lane: a label, the signal and how to draw it.
pub struct Lane {
    pub label: String,
    pub sig: Sig,
    pub style: Style,
    /// More curves in an analog lane.
    pub with: Vec<Overlay>,
}

/// Another curve in an analog lane.
pub struct Overlay {
    pub label: String,
    pub sig: Sig,
    /// Its scale: 0 is the lane's own, labelled at the left; the others
    /// (other units) are labelled at the right.
    pub axis: usize,
}

impl Lane {
    /// `Style::Auto` resolved from the signal's values.
    pub fn kind(&self) -> Style {
        resolve_style(&self.sig, self.style)
    }
}

/// `style`, with `Style::Auto` resolved from the signal's values: digital for
/// 1 bit, hex for wider buses, analog for real values and CSV/raw samples.
pub fn resolve_style(sig: &Sig, style: Style) -> Style {
    {
        if style != Style::Auto {
            return style;
        }
        // (a calculated signal can start with an unknown value)
        let first = || sig.changes.iter().take(100).map(|(_, v)| v);
        let one_bit = |v: &Val| matches!(v, Val::Bits(b) if b.len() == 1);
        if sig.linear || first().any(|v| matches!(v, Val::Real(_))) {
            Style::Analog
        } else if !sig.changes.is_empty() && first().all(one_bit) {
            Style::Digital
        } else {
            Style::Hex
        }
    }
}

pub struct Options {
    pub from: Zs,
    pub to: Zs,
    /// Total width in pixels.
    pub width: u32,
    pub title: Option<String>,
    /// Cursor lines to draw: time and label ("A", "B"); the first two get
    /// the cursor colours, and the header shows their times and distance.
    pub cursors: Vec<(Zs, String)>,
}

/// Cursor A and B colours on the white page.
pub const C_CURSORS: [&str; 2] = ["#bf8700", "#0969da"];

const LABEL_W: f64 = 220.0;
const RIGHT: f64 = 24.0;
const TOP: f64 = 52.0;
const ROW_H: f64 = 26.0;
const ANALOG_H: f64 = 110.0;
const GAP: f64 = 10.0;
const CHAR_W: f64 = 6.6;

const C_GRID: &str = "#e5e7eb";
const C_TEXT: &str = "#1f2328";
const C_DIGITAL: &str = "#1a7f37";
const C_BUS: &str = "#0b62a4";
const C_BUS_FILL: &str = "#dbeafe";
const C_ANALOG: &str = "#8250df";
const C_X: &str = "#cf222e";
const C_Z: &str = "#bf8700";
const C_DENSE: &str = "#9ca3af";

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The unit for axis labels: the largest that shows `step` as a whole
/// number. Returns (name, zs per unit).
pub fn axis_unit(step: Zs) -> (&'static str, Zs) {
    for (u, e) in [
        ("s", 21),
        ("ms", 18),
        ("us", 15),
        ("ns", 12),
        ("ps", 9),
        ("fs", 6),
    ] {
        let size = 10u128.pow(e);
        if step.is_multiple_of(size) {
            return (u, size);
        }
    }
    ("zs", 1)
}

/// A tick step of 1, 2 or 5 times a power of ten, about `span / n`.
pub fn tick_step(span: Zs, n: u128) -> Zs {
    let raw = (span / n.max(1)).max(1);
    let mut mag: Zs = 1;
    while mag.saturating_mul(10) <= raw {
        mag *= 10;
    }
    [1, 2, 5, 10]
        .into_iter()
        .map(|k| k * mag)
        .find(|s| *s >= raw)
        .unwrap_or(10 * mag)
}

/// The value segments of `sig` in `[from, to]`: (start, end, value).
pub fn segments(sig: &Sig, from: Zs, to: Zs) -> Vec<(Zs, Zs, Option<&Val>)> {
    let mut out = Vec::new();
    let mut t0 = from;
    let mut v = sig.at(from);
    let start = sig.changes.partition_point(|(t, _)| *t <= from);
    for (t, nv) in &sig.changes[start..] {
        if *t > to {
            break;
        }
        out.push((t0, *t, v));
        t0 = *t;
        v = Some(nv);
    }
    out.push((t0, to, v));
    out.retain(|(a, b, _)| b > a || (from == to));
    out
}

/// The unit a SPICE name implies: `v(out)` is in V; `i(v1)`,
/// `v1#branch` and `@m1[id]` in A. Empty for other names.
pub fn unit_of(name: &str) -> &'static str {
    let n = name.trim().to_ascii_lowercase();
    // `v(a)`, but not a formula like `v(a)*i(b)`
    let probe = |p: &str| {
        let mut depth = 0i32;
        n.starts_with(p)
            && n.char_indices().all(|(i, c)| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                depth > 0 || i == 0 || i + 1 == n.len()
            })
    };
    if probe("v(") {
        "V"
    } else if probe("i(")
        || n.ends_with("#branch")
        || (n.starts_with('@') && n.contains("[i"))
    {
        "A"
    } else {
        ""
    }
}

/// The number `sig` has at `t`: between two samples of a continuous signal
/// a point on the straight line that joins them.
pub fn value_at(sig: &Sig, t: Zs) -> Option<f64> {
    let k = sig.changes.partition_point(|(ct, _)| *ct <= t);
    let (t0, v0) = sig.changes.get(k.checked_sub(1)?)?;
    let v0 = v0.as_f64()?;
    if sig.linear
        && let Some((t1, v1)) = sig.changes.get(k)
        && let Some(v1) = v1.as_f64()
        && v0 != v1
    {
        return Some(v0 + (v1 - v0) * ((t - t0) as f64 / (t1 - t0) as f64));
    }
    Some(v0)
}

/// The corners of `sig`'s analog curve in `[from, to]`: steps, or for a
/// continuous signal the samples and the two ends of the window.
pub fn curve(sig: &Sig, from: Zs, to: Zs) -> Vec<(Zs, f64)> {
    let mut out = Vec::new();
    let segs = segments(sig, from, to);
    let last = segs.len().saturating_sub(1);
    for (k, (t0, t1, v)) in segs.iter().enumerate() {
        let Some(n) = v.and_then(Val::as_f64) else {
            continue;
        };
        if sig.linear {
            let n = if k == 0 {
                value_at(sig, *t0).unwrap_or(n)
            } else {
                n
            };
            out.push((*t0, n));
            if k == last {
                out.push((*t1, value_at(sig, *t1).unwrap_or(n)));
            }
        } else {
            out.push((*t0, n));
            out.push((*t1, n));
        }
    }
    out
}

struct Geo {
    from: Zs,
    span: f64,
    plot_w: f64,
}

impl Geo {
    fn x(&self, t: Zs) -> f64 {
        LABEL_W + (t.saturating_sub(self.from)) as f64 / self.span * self.plot_w
    }
}

/// A value as text in a lane's radix.
pub fn radix_text(v: &Val, style: Style) -> String {
    match (v, style) {
        (Val::Bits(b), _) => match (v.as_u128(), style) {
            (Some(n), Style::Dec) => n.to_string(),
            (Some(_), Style::Bin) => b.clone(),
            (Some(n), _) => format!("{n:x}"),
            (None, _) => b.clone(),
        },
        (Val::Real(r), _) => format!("{r}"),
        (Val::Text(t), _) => t.clone(),
    }
}

/// The plot as an SVG document.
pub fn svg(lanes: &[Lane], o: &Options) -> String {
    let to = o.to.max(o.from + 1);
    let width = f64::from(o.width.max(400));
    let plot_w = width - LABEL_W - RIGHT;
    let g = Geo {
        from: o.from,
        span: (to - o.from) as f64,
        plot_w,
    };
    let heights: Vec<f64> = lanes
        .iter()
        .map(|l| {
            if l.kind() == Style::Analog {
                // a merged panel names every curve
                ANALOG_H.max(30.0 + 16.0 * l.with.len() as f64)
            } else {
                ROW_H
            }
        })
        .collect();
    let height = TOP + heights.iter().map(|h| h + GAP).sum::<f64>() + 16.0;
    let mut s = String::new();
    s.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\" font-family=\"Menlo, Consolas, DejaVu Sans Mono, monospace\" \
         font-size=\"11\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n"
    ));
    if let Some(t) = &o.title {
        s.push_str(&format!(
            "<text x=\"10\" y=\"16\" font-size=\"13\" font-weight=\"bold\" fill=\"{C_TEXT}\">{}</text>\n",
            esc(t)
        ));
    }
    // time axis and grid
    let step = tick_step(to - o.from, 8);
    let (unit, size) = axis_unit(step);
    s.push_str(&format!(
        "<text x=\"10\" y=\"{}\" fill=\"{C_TEXT}\">time ({unit})</text>\n",
        TOP - 18.0
    ));
    let mut t = o.from.div_ceil(step) * step;
    while t <= to {
        let x = g.x(t);
        s.push_str(&format!(
            "<line x1=\"{x:.1}\" y1=\"{}\" x2=\"{x:.1}\" y2=\"{}\" stroke=\"{C_GRID}\"/>\
             <text x=\"{x:.1}\" y=\"{}\" text-anchor=\"middle\" fill=\"{C_TEXT}\">{}</text>\n",
            TOP - 10.0,
            height - 10.0,
            TOP - 18.0,
            fmt_axis(t, size)
        ));
        t += step;
    }
    let mut y = TOP;
    for (lane, h) in lanes.iter().zip(&heights) {
        s.push_str(&format!(
            "<g class=\"lane\" data-signal=\"{}\">\n",
            esc(&lane.sig.name)
        ));
        let labels = std::iter::once(&lane.label)
            .chain(lane.with.iter().map(|w| &w.label));
        let first = y + h / 2.0 + 4.0 - 8.0 * lane.with.len() as f64;
        for (k, label) in labels.enumerate() {
            // in a merged panel the names have their curves' colours
            let fill = if lane.with.is_empty() {
                C_TEXT
            } else {
                curve_color(k)
            };
            s.push_str(&format!(
                "<text x=\"10\" y=\"{:.1}\" fill=\"{fill}\">{}</text>\n",
                first + 16.0 * k as f64,
                esc(&clip(label, ((LABEL_W - 20.0) / CHAR_W) as usize))
            ));
        }
        match lane.kind() {
            Style::Analog => analog(&mut s, lane, &g, o.from, to, y, *h),
            Style::Digital => digital(&mut s, lane, &g, o.from, to, y, *h),
            style => bus(&mut s, lane, &g, o.from, to, y, *h, style),
        }
        s.push_str("</g>\n");
        y += h + GAP;
    }
    cursor_lines(&mut s, &o.cursors, &g, o.from, to, width, height);
    s.push_str("</svg>\n");
    s
}

/// Cursor lines over the lanes, their labels above the time axis, and
/// "A 25 ns   B 65 ns   B-A = 40 ns" at the right of the header.
fn cursor_lines(
    s: &mut String,
    cursors: &[(Zs, String)],
    g: &Geo,
    from: Zs,
    to: Zs,
    width: f64,
    height: f64,
) {
    let mut summary = Vec::new();
    for (i, (t, label)) in cursors.iter().enumerate() {
        let color = C_CURSORS[i.min(1)];
        summary.push(format!("{label} {}", crate::format_time(*t)));
        if *t < from || *t > to {
            continue;
        }
        let x = g.x(*t);
        s.push_str(&format!(
            "<line class=\"cursor\" x1=\"{x:.1}\" y1=\"{}\" x2=\"{x:.1}\" y2=\"{}\" stroke=\"{color}\" stroke-width=\"1.5\"/>\
             <text x=\"{:.1}\" y=\"{}\" font-weight=\"bold\" fill=\"{color}\">{}</text>\n",
            TOP - 28.0,
            height - 10.0,
            x + 3.0,
            TOP - 30.0,
            esc(label)
        ));
    }
    if let [(a, la), (b, lb), ..] = cursors {
        summary.push(format!(
            "{lb}-{la} = {}",
            crate::format_time(b.abs_diff(*a))
        ));
    }
    if !summary.is_empty() {
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"16\" text-anchor=\"end\" fill=\"{C_TEXT}\">{}</text>\n",
            width - RIGHT,
            esc(&summary.join("   "))
        ));
    }
}

fn fmt_axis(t: Zs, size: Zs) -> String {
    if t.is_multiple_of(size) {
        (t / size).to_string()
    } else {
        format!("{:.3}", t as f64 / size as f64)
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let tail: String = s.chars().rev().take(n.saturating_sub(1)).collect();
        format!("…{}", tail.chars().rev().collect::<String>())
    }
}

/// Segments narrower than a pixel are merged into dense blocks.
enum Piece<'a> {
    Seg(f64, f64, Zs, Option<&'a Val>),
    Dense(f64, f64),
}

fn pieces<'a>(segs: &[(Zs, Zs, Option<&'a Val>)], g: &Geo) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut dense: Option<(f64, f64)> = None;
    for (t0, t1, v) in segs {
        let (x0, x1) = (g.x(*t0), g.x(*t1));
        if x1 - x0 < 1.0 {
            dense = Some(match dense {
                Some((a, _)) => (a, x1),
                None => (x0, x1),
            });
            continue;
        }
        if let Some((a, b)) = dense.take() {
            out.push(Piece::Dense(a, b.max(a + 1.0)));
        }
        out.push(Piece::Seg(x0, x1, *t0, *v));
    }
    if let Some((a, b)) = dense {
        out.push(Piece::Dense(a, b.max(a + 1.0)));
    }
    out
}

fn digital(
    s: &mut String,
    lane: &Lane,
    g: &Geo,
    from: Zs,
    to: Zs,
    y: f64,
    h: f64,
) {
    let (hi, lo) = (y + 3.0, y + h - 3.0);
    let mut path = String::new();
    let mut last_y: Option<f64> = None;
    for p in pieces(&segments(&lane.sig, from, to), g) {
        match p {
            Piece::Dense(a, b) => {
                s.push_str(&format!(
                    "<rect x=\"{a:.1}\" y=\"{hi:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{C_DENSE}\"/>\n",
                    b - a,
                    lo - hi
                ));
                last_y = None;
            }
            Piece::Seg(x0, x1, t0, v) => {
                let bit = match v {
                    Some(Val::Bits(b)) => b.chars().last().unwrap_or('x'),
                    Some(Val::Real(r)) => {
                        if *r != 0.0 {
                            '1'
                        } else {
                            '0'
                        }
                    }
                    _ => '?',
                };
                let level = match bit {
                    '1' => Some(hi),
                    '0' => Some(lo),
                    _ => None,
                };
                s.push_str(&format!(
                    "<rect class=\"seg\" data-t=\"{}\" data-v=\"{}\" x=\"{x0:.1}\" y=\"{y:.1}\" width=\"{:.1}\" height=\"{h:.1}\" fill=\"transparent\"/>\n",
                    format_time(t0),
                    esc(&v.map_or_else(|| "?".into(), Val::show)),
                    x1 - x0
                ));
                match level {
                    Some(ly) => {
                        match last_y {
                            Some(py) if (py - ly).abs() > 0.1 => path.push_str(
                                &format!("M{x0:.1},{py:.1}L{x0:.1},{ly:.1}"),
                            ),
                            _ => {}
                        }
                        path.push_str(&format!(
                            "M{x0:.1},{ly:.1}L{x1:.1},{ly:.1}"
                        ));
                        last_y = Some(ly);
                    }
                    None => {
                        let (color, fill) = if matches!(bit, 'z' | 'Z') {
                            (C_Z, "none")
                        } else {
                            (C_X, "#fde2e1")
                        };
                        s.push_str(&format!(
                            "<rect x=\"{x0:.1}\" y=\"{hi:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{fill}\" stroke=\"{color}\"/>\n",
                            x1 - x0,
                            lo - hi
                        ));
                        last_y = None;
                    }
                }
            }
        }
    }
    if !path.is_empty() {
        s.push_str(&format!(
            "<path d=\"{path}\" stroke=\"{C_DIGITAL}\" stroke-width=\"1.5\" fill=\"none\"/>\n"
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn bus(
    s: &mut String,
    lane: &Lane,
    g: &Geo,
    from: Zs,
    to: Zs,
    y: f64,
    h: f64,
    style: Style,
) {
    let (top, bot, mid) = (y + 3.0, y + h - 3.0, y + h / 2.0);
    for p in pieces(&segments(&lane.sig, from, to), g) {
        match p {
            Piece::Dense(a, b) => s.push_str(&format!(
                "<rect x=\"{a:.1}\" y=\"{top:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{C_DENSE}\"/>\n",
                b - a,
                bot - top
            )),
            Piece::Seg(x0, x1, t0, v) => {
                let Some(v) = v else { continue };
                let unknown = matches!(v, Val::Bits(_)) && v.as_u128().is_none();
                let (stroke, fill) = if unknown { (C_X, "#fde2e1") } else { (C_BUS, C_BUS_FILL) };
                let e = 3.0f64.min((x1 - x0) / 2.0);
                s.push_str(&format!(
                    "<polygon class=\"seg\" data-t=\"{}\" data-v=\"{}\" points=\"{x0:.1},{mid:.1} {:.1},{top:.1} {:.1},{top:.1} {x1:.1},{mid:.1} {:.1},{bot:.1} {:.1},{bot:.1}\" fill=\"{fill}\" stroke=\"{stroke}\"/>\n",
                    format_time(t0),
                    esc(&v.show()),
                    x0 + e,
                    x1 - e,
                    x1 - e,
                    x0 + e
                ));
                let text = radix_text(v, style);
                if (text.chars().count() as f64) * CHAR_W + 8.0 < x1 - x0 {
                    s.push_str(&format!(
                        "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"{C_TEXT}\">{}</text>\n",
                        (x0 + x1) / 2.0,
                        mid + 4.0,
                        esc(&text)
                    ));
                }
            }
        }
    }
}

fn analog(
    s: &mut String,
    lane: &Lane,
    g: &Geo,
    from: Zs,
    to: Zs,
    y: f64,
    h: f64,
) {
    let (top, bot) = (y + 6.0, y + h - 6.0);
    let curves: Vec<(usize, Vec<(Zs, f64)>)> =
        std::iter::once((0, curve(&lane.sig, from, to)))
            .chain(lane.with.iter().map(|w| (w.axis, curve(&w.sig, from, to))))
            .collect();
    for axis in 0..=curves.iter().map(|c| c.0).max().unwrap_or(0) {
        let Some((lo, hi)) = value_range(
            curves.iter().filter(|c| c.0 == axis).flat_map(|c| &c.1),
        ) else {
            continue;
        };
        for (v, yy) in [(hi, top), (lo, bot)] {
            let x = match axis {
                0 => LABEL_W - 6.0,
                k => g.x(to) - 4.0 - 60.0 * (k - 1) as f64,
            };
            s.push_str(&format!(
                "<text x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"end\" fill=\"#57606a\" font-size=\"10\">{}</text>",
                yy + 3.0,
                short_num(v),
            ));
            if axis == 0 {
                s.push_str(&format!(
                    "<line x1=\"{LABEL_W}\" y1=\"{yy:.1}\" x2=\"{:.1}\" y2=\"{yy:.1}\" stroke=\"{C_GRID}\" stroke-dasharray=\"3,3\"/>",
                    g.x(to)
                ));
            }
            s.push('\n');
        }
        let vy = |v: f64| bot - (v - lo) / (hi - lo) * (bot - top);
        for (k, (_, c)) in
            curves.iter().enumerate().filter(|(_, c)| c.0 == axis)
        {
            let pts: Vec<(f64, f64)> =
                c.iter().map(|(t, v)| (g.x(*t), vy(*v))).collect();
            let mut d = String::new();
            for (i, (x, yy)) in decimate(&pts).iter().enumerate() {
                d.push_str(&format!(
                    "{}{x:.1},{yy:.1}",
                    if i == 0 { "M" } else { "L" }
                ));
            }
            s.push_str(&format!(
                "<path class=\"analog\" d=\"{d}\" stroke=\"{}\" stroke-width=\"1.5\" fill=\"none\"/>\n",
                curve_color(k)
            ));
        }
    }
}

/// The k-th curve of an analog lane.
fn curve_color(k: usize) -> &'static str {
    [
        C_ANALOG, "#1a7f37", "#0969da", "#bc4c00", "#bf3989", "#1b7c83",
        "#9a6700", "#57606a",
    ][k % 8]
}

/// The lowest and highest value, a little apart for a constant.
pub fn value_range<'a>(
    pts: impl Iterator<Item = &'a (Zs, f64)>,
) -> Option<(f64, f64)> {
    let (lo, hi) = pts
        .filter(|p| p.1.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| {
            (a.min(p.1), b.max(p.1))
        });
    if !lo.is_finite() {
        None
    } else if hi - lo < 1e-30 {
        Some((lo - 1.0, hi + 1.0))
    } else {
        Some((lo, hi))
    }
}

/// At most four points (first, min, max, last) per pixel column.
fn decimate(pts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if pts.len() < 2000 {
        return pts.to_vec();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < pts.len() {
        let col = pts[i].0.floor();
        let mut j = i;
        while j < pts.len() && pts[j].0.floor() == col {
            j += 1;
        }
        let run = &pts[i..j];
        let min = run
            .iter()
            .cloned()
            .fold(run[0], |a, p| if p.1 < a.1 { p } else { a });
        let max = run
            .iter()
            .cloned()
            .fold(run[0], |a, p| if p.1 > a.1 { p } else { a });
        out.push(run[0]);
        out.push(min);
        out.push(max);
        out.push(run[run.len() - 1]);
        i = j;
    }
    out
}

/// A number for axis labels: `0.25`, `12`, `1.500e-9`.
pub fn short_num(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e6).contains(&a) {
        format!("{v:.3e}")
    } else if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.4}").trim_end_matches('0').to_string()
    }
}

pub(crate) fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '<' => o.push_str("\\u003c"),
            c if (c as u32) < 0x20 => {
                o.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// A self-contained HTML page: the SVG plus a cursor that shows the time
/// and every lane's value under the mouse.
pub fn html(lanes: &[Lane], o: &Options) -> String {
    let svg = svg(lanes, o);
    let to = o.to.max(o.from + 1);
    let width = f64::from(o.width.max(400));
    let g = Geo {
        from: o.from,
        span: (to - o.from) as f64,
        plot_w: width - LABEL_W - RIGHT,
    };
    let step = tick_step(to - o.from, 8);
    let (unit, size) = axis_unit(step);
    let mut data = String::from("[");
    for (i, l) in lanes.iter().enumerate() {
        if i > 0 {
            data.push(',');
        }
        data.push_str(&format!("{{\"name\":{},\"c\":[", json_str(&l.label)));
        for (k, (t0, _, v)) in segments(&l.sig, o.from, to).iter().enumerate() {
            if k > 0 {
                data.push(',');
            }
            data.push_str(&format!(
                "[{:.2},{}]",
                g.x(*t0),
                json_str(&v.map_or_else(|| "?".into(), Val::show))
            ));
        }
        data.push_str("]}");
    }
    data.push(']');
    format!(
        r#"<!doctype html>
<html><head><meta charset="utf-8"><title>{title}</title>
<style>
body {{ font-family: Menlo, Consolas, monospace; font-size: 12px; margin: 12px; color: #1f2328; }}
#wrap {{ position: relative; display: inline-block; }}
#cursor {{ position: absolute; top: 0; bottom: 0; width: 1px; background: #cf222e; display: none; pointer-events: none; }}
#readout {{ margin-top: 6px; white-space: pre; min-height: 3em; }}
</style></head><body>
<div id="wrap">{svg}<div id="cursor"></div></div>
<div id="readout">move the mouse over the plot</div>
<script>
const lanes = {data};
const L = {left}, W = {plotw}, FROM = {from}, SPAN = {span}, UNIT = {unit_json}, SIZE = {size};
const wrap = document.getElementById("wrap"), cur = document.getElementById("cursor"),
      out = document.getElementById("readout");
function at(c, x) {{ let lo = 0, hi = c.length - 1, r = -1;
  while (lo <= hi) {{ const m = (lo + hi) >> 1; if (c[m][0] <= x) {{ r = m; lo = m + 1; }} else hi = m - 1; }}
  return r < 0 ? "" : c[r][1]; }}
wrap.addEventListener("mousemove", e => {{
  const x = e.clientX - wrap.getBoundingClientRect().left;
  if (x < L || x > L + W) {{ cur.style.display = "none"; return; }}
  cur.style.display = "block"; cur.style.left = x + "px";
  const t = (FROM + (x - L) / W * SPAN) / SIZE;
  out.textContent = "t = " + t.toPrecision(6) + " " + UNIT + "\n" +
    lanes.map(l => l.name + " = " + at(l.c, x)).join("\n");
}});
</script></body></html>
"#,
        title = esc(o.title.as_deref().unwrap_or("rsvsim plot")),
        left = LABEL_W,
        plotw = g.plot_w,
        from = o.from as f64,
        span = g.span,
        unit_json = json_str(unit),
        size = size as f64,
    )
}

/// Fonts for `sans-serif` and `monospace`: the database expects Arial and
/// Courier New, which Linux seldom has, and leaves out text without a font.
#[cfg(feature = "png")]
pub fn choose_fonts(db: &mut resvg::usvg::fontdb::Database) {
    let pick = |mono: bool, names: &[&str]| -> Option<String> {
        let faces = || {
            db.faces()
                .flat_map(|f| f.families.iter().map(move |n| (f, &n.0)))
        };
        names
            .iter()
            .find(|n| faces().any(|(_, f)| f == *n))
            .map(|n| (*n).to_string())
            .or_else(|| {
                faces()
                    .find(|(f, _)| f.monospaced == mono)
                    .or_else(|| faces().next())
                    .map(|(_, n)| n.clone())
            })
    };
    let sans = pick(
        false,
        &[
            "Arial",
            "Helvetica",
            "Liberation Sans",
            "DejaVu Sans",
            "Noto Sans",
        ],
    );
    let mono = pick(
        true,
        &[
            "Courier New",
            "Menlo",
            "Liberation Mono",
            "DejaVu Sans Mono",
            "Noto Sans Mono",
        ],
    );
    if let Some(f) = sans {
        db.set_sans_serif_family(f);
    }
    if let Some(f) = mono {
        db.set_monospace_family(f);
    }
}

/// The SVG rendered to PNG at `scale` (fonts: the system's).
#[cfg(feature = "png")]
pub fn png(svg: &str, scale: f32) -> Result<Vec<u8>, String> {
    use resvg::{tiny_skia, usvg};
    let mut opt = usvg::Options::default();
    let fonts = opt.fontdb_mut();
    fonts.load_system_fonts();
    choose_fonts(fonts);
    let tree = usvg::Tree::from_str(svg, &opt)
        .map_err(|e| format!("can't render the plot: {e}"))?;
    let size = tree.size();
    let (w, h) = (
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    );
    let mut pixmap = tiny_skia::Pixmap::new(w.max(1), h.max(1))
        .ok_or("the plot is too large for a PNG")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
        .encode_png()
        .map_err(|e| format!("can't encode the PNG: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: Zs = 1_000_000_000_000;

    fn sig(name: &str, ch: &[(u128, Val)]) -> Sig {
        Sig {
            name: name.into(),
            changes: ch.iter().map(|(t, v)| (t * NS, v.clone())).collect(),
            linear: false,
        }
    }

    fn bits(b: &str) -> Val {
        Val::Bits(b.into())
    }

    #[test]
    fn wildcards_match_scopes() {
        assert!(wildcard("dut.*", "TOP.tb.dut.q"));
        assert!(wildcard("tb.*.q", "tb.dut.q"));
        assert!(wildcard("*", "a"));
        assert!(!wildcard("dut.*", "TOP.tb.dut2.q"));
        let names: Vec<String> = ["tb.clk", "tb.dut.q", "tb.dut.clk"]
            .map(String::from)
            .to_vec();
        let got =
            resolve_specs(&names, &["clk".into(), "dut.*:dec".into()]).unwrap();
        assert_eq!(
            got.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["tb.clk", "tb.dut.q", "tb.dut.clk"]
        );
        assert_eq!(got[1].1, Style::Dec);
        assert!(resolve_specs(&names, &["nope.*".into()]).is_err());
    }

    #[test]
    fn specs_and_ticks() {
        assert_eq!(parse_spec("tb.q"), Ok(("tb.q".into(), Style::Auto)));
        assert_eq!(parse_spec("tb.q:dec"), Ok(("tb.q".into(), Style::Dec)));
        assert!(parse_spec("tb.q:purple").is_err());
        assert_eq!(tick_step(112 * NS, 8), 20 * NS);
        assert_eq!(tick_step(10 * NS, 8), 2 * NS);
        assert_eq!(axis_unit(20 * NS), ("ns", NS));
        assert_eq!(axis_unit(2000 * NS), ("us", 1000 * NS));
    }

    #[test]
    fn segments_cover_the_window() {
        let s =
            sig("q", &[(0, bits("00")), (10, bits("01")), (20, bits("10"))]);
        let segs = segments(&s, 5 * NS, 15 * NS);
        assert_eq!(segs.len(), 2);
        assert_eq!((segs[0].0, segs[0].1), (5 * NS, 10 * NS));
        assert_eq!(segs[1].2, Some(&bits("01")));
    }

    #[test]
    fn svg_has_lanes_and_checkable_segments() {
        let lanes = vec![
            Lane {
                label: "clk".into(),
                sig: sig(
                    "tb.clk",
                    &[(0, bits("0")), (5, bits("1")), (10, bits("0"))],
                ),
                style: Style::Auto,
                with: Vec::new(),
            },
            Lane {
                label: "q".into(),
                sig: sig(
                    "tb.q",
                    &[
                        (0, bits("00000000")),
                        (15, bits("00000001")),
                        (25, bits("0000001x")),
                    ],
                ),
                style: Style::Auto,
                with: Vec::new(),
            },
            Lane {
                label: "v".into(),
                sig: sig("tb.v", &[(0, Val::Real(0.5)), (20, Val::Real(1.5))]),
                style: Style::Auto,
                with: Vec::new(),
            },
        ];
        let o = Options {
            from: 0,
            to: 30 * NS,
            width: 800,
            title: Some("t <1>".into()),
            cursors: Vec::new(),
        };
        let s = svg(&lanes, &o);
        assert!(s.starts_with("<svg"));
        assert!(s.contains("t &lt;1&gt;"));
        assert!(s.contains("data-signal=\"tb.q\""));
        assert!(s.contains("data-t=\"15 ns\" data-v=\"8'h1 (1)\""));
        assert!(s.contains(&format!("stroke=\"{C_X}\"")), "x bits are red");
        assert!(s.contains("class=\"analog\""));
        assert!(s.contains("time (ns)"));
        let h = html(&lanes, &o);
        assert!(h.contains("<!doctype html>") && h.contains("const lanes = ["));
        assert!(h.contains("\"8'h1 (1)\""));
    }

    #[test]
    fn dense_segments_merge() {
        let ch: Vec<(u128, Val)> = (0..5000)
            .map(|i| (i, bits(if i % 2 == 0 { "0" } else { "1" })))
            .collect();
        let lanes = vec![Lane {
            label: "fast".into(),
            sig: sig("fast", &ch),
            style: Style::Auto,
            with: Vec::new(),
        }];
        let s = svg(
            &lanes,
            &Options {
                from: 0,
                to: 5000 * NS,
                width: 600,
                title: None,
                cursors: Vec::new(),
            },
        );
        assert!(s.contains(C_DENSE));
        assert!(s.len() < 200_000, "{}", s.len());
    }

    #[cfg(feature = "png")]
    #[test]
    fn png_renders() {
        let lanes = vec![Lane {
            label: "a".into(),
            sig: sig("a", &[(0, bits("0")), (5, bits("1"))]),
            style: Style::Auto,
            with: Vec::new(),
        }];
        let p = png(
            &svg(
                &lanes,
                &Options {
                    from: 0,
                    to: 10 * NS,
                    width: 400,
                    title: None,
                    cursors: Vec::new(),
                },
            ),
            1.0,
        )
        .unwrap();
        assert_eq!(&p[1..4], b"PNG");
    }

    #[test]
    fn a_zoomed_curve_keeps_its_slope() {
        let s = Sig {
            name: "v(a)".into(),
            changes: vec![(0, Val::Real(0.0)), (100, Val::Real(10.0))].into(),
            linear: true,
        };
        // between two samples
        assert_eq!(curve(&s, 20, 60), [(20, 2.0), (60, 6.0)]);
        // the last value holds
        assert_eq!(curve(&s, 50, 200), [(50, 5.0), (100, 10.0), (200, 10.0)]);
        assert_eq!(unit_of("v(a)"), "V");
        assert_eq!(unit_of("v1#branch"), "A");
        assert_eq!(unit_of("valid"), "");
        assert_eq!(unit_of("v(a)*i(b)"), "");
        assert_eq!(unit_of("v(n(1))"), "V");
    }
}
