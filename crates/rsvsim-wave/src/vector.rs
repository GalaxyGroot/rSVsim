//! PDF and PostScript versions of the plots: vector lines, shapes and real
//! (searchable) text, for papers and slides.
//!
//! The input is the SVG that [`crate::plot::svg`] and [`crate::xy::svg`]
//! write, which uses a small set of elements: `rect`, `line`, `path` (`M`/`L`
//! only), `polygon` and `text`, with hex or named colours. That subset is read
//! here and written with the standard PDF/PostScript fonts (Courier for the
//! waveform plots, Helvetica for the DC/AC plots), so nothing is embedded
//! and no converter crate is needed. One SVG pixel is 0.75 pt, as in a
//! browser, so a page has the size the SVG has on screen.
//!
//! The PostScript file is also an EPS file (one page, a bounding box), so
//! LaTeX and drawing programs can place it.

/// Points per SVG pixel.
const PT: f64 = 0.75;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgb(f64, f64, f64);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Font {
    Mono,
    MonoBold,
    Sans,
    SansBold,
}

impl Font {
    fn name(self) -> &'static str {
        match self {
            Font::Mono => "Courier",
            Font::MonoBold => "Courier-Bold",
            Font::Sans => "Helvetica",
            Font::SansBold => "Helvetica-Bold",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// One drawing operation, in SVG pixels (y down).
#[derive(Clone, Debug, PartialEq)]
enum Op {
    /// A polygon (closed) or polyline, filled and/or stroked.
    Shape {
        pts: Vec<(f64, f64)>,
        closed: bool,
        fill: Option<Rgb>,
        stroke: Option<Rgb>,
        width: f64,
        dash: Vec<f64>,
    },
    Text {
        x: f64,
        y: f64,
        text: String,
        size: f64,
        font: Font,
        anchor: Anchor,
        fill: Rgb,
    },
}

/// What the SVG draws, on a page `w`×`h` pixels.
#[derive(Debug)]
struct Page {
    w: f64,
    h: f64,
    ops: Vec<Op>,
}

fn attrs(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let b = tag.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // name
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let s = i;
        while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let name = &tag[s..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let q = b[i];
        if q != b'"' && q != b'\'' {
            continue;
        }
        i += 1;
        let s = i;
        while i < b.len() && b[i] != q {
            i += 1;
        }
        out.push((name.to_string(), unescape(&tag[s..i.min(b.len())])));
        i += 1;
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn color(v: Option<&str>) -> Option<Rgb> {
    let v = v?.trim();
    let hex =
        |s: &str| u8::from_str_radix(s, 16).ok().map(|n| n as f64 / 255.0);
    match v {
        "none" | "transparent" | "" => None,
        "white" => Some(Rgb(1.0, 1.0, 1.0)),
        "black" => Some(Rgb(0.0, 0.0, 0.0)),
        _ if v.starts_with('#') && v.len() == 7 => {
            Some(Rgb(hex(&v[1..3])?, hex(&v[3..5])?, hex(&v[5..7])?))
        }
        _ if v.starts_with('#') && v.len() == 4 => {
            let d = |i: usize| hex(&v[i..i + 1].repeat(2));
            Some(Rgb(d(1)?, d(2)?, d(3)?))
        }
        _ => Some(Rgb(0.0, 0.0, 0.0)),
    }
}

fn nums(s: &str) -> Vec<f64> {
    s.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse().ok())
        .collect()
}

/// `M`/`L`/`H`/`V`/`Z` path data as polylines (a new one at each `M`).
fn path_lines(d: &str) -> Vec<(Vec<(f64, f64)>, bool)> {
    let mut out: Vec<(Vec<(f64, f64)>, bool)> = Vec::new();
    let mut cmd = 'M';
    let mut cur = (0.0, 0.0);
    let mut num = String::new();
    let mut args: Vec<f64> = Vec::new();
    let flush = |cmd: char,
                 args: &mut Vec<f64>,
                 out: &mut Vec<(Vec<(f64, f64)>, bool)>,
                 cur: &mut (f64, f64)| {
        match cmd {
            'M' | 'L' => {
                for (k, &[x, y]) in args.as_chunks::<2>().0.iter().enumerate() {
                    *cur = (x, y);
                    if cmd == 'M' && k == 0 || out.is_empty() {
                        out.push((vec![*cur], false));
                    } else if let Some(l) = out.last_mut() {
                        l.0.push(*cur);
                    }
                }
            }
            'H' | 'V' => {
                for &a in args.iter() {
                    *cur = if cmd == 'H' { (a, cur.1) } else { (cur.0, a) };
                    match out.last_mut() {
                        Some(l) => l.0.push(*cur),
                        None => out.push((vec![*cur], false)),
                    }
                }
            }
            'Z' => {
                if let Some(l) = out.last_mut() {
                    l.1 = true;
                }
            }
            _ => {}
        }
        args.clear();
    };
    for c in d.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit()
            || c == '.'
            || c == 'e'
            || (c == '-' && (num.is_empty() || num.ends_with('e')))
        {
            num.push(c);
            continue;
        }
        if c == '-' && !num.ends_with('e') {
            if let Ok(v) = num.parse() {
                args.push(v);
            }
            num.clear();
            num.push(c);
            continue;
        }
        if !num.is_empty() {
            if let Ok(v) = num.parse() {
                args.push(v);
            }
            num.clear();
        }
        if c.is_ascii_alphabetic() {
            flush(cmd, &mut args, &mut out, &mut cur);
            cmd = c.to_ascii_uppercase();
        }
    }
    flush(cmd, &mut args, &mut out, &mut cur);
    out
}

fn parse(svg: &str) -> Result<Page, String> {
    let mut page = Page {
        w: 0.0,
        h: 0.0,
        ops: Vec::new(),
    };
    let mut mono = true;
    let mut base_size = 11.0;
    let mut rest = svg;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[..gt];
        rest = &rest[gt + 1..];
        if tag.starts_with('/') || tag.starts_with('!') || tag.starts_with('?')
        {
            continue;
        }
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag.len());
        let name = &tag[..name_end];
        let a = attrs(&tag[name_end..]);
        let get =
            |k: &str| a.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let num = |k: &str| get(k).and_then(|v| v.trim().parse::<f64>().ok());
        let len = |k: &str, full: f64| {
            get(k).and_then(|v| match v.strip_suffix('%') {
                Some(p) => {
                    p.trim().parse::<f64>().ok().map(|p| p / 100.0 * full)
                }
                None => v.trim().parse::<f64>().ok(),
            })
        };
        let stroke = color(get("stroke"));
        let width = num("stroke-width").unwrap_or(1.0);
        let dash = get("stroke-dasharray").map(nums).unwrap_or_default();
        match name {
            "svg" => {
                page.w = num("width").ok_or("the SVG has no width")?;
                page.h = num("height").ok_or("the SVG has no height")?;
                mono = get("font-family").is_some_and(|f| f.contains("mono"));
                base_size = num("font-size").unwrap_or(11.0);
            }
            "rect" => {
                let (x, y) = (num("x").unwrap_or(0.0), num("y").unwrap_or(0.0));
                let w = len("width", page.w).unwrap_or(0.0);
                let h = len("height", page.h).unwrap_or(0.0);
                let fill = color(get("fill").or(Some("black")));
                if fill.is_none() && stroke.is_none() {
                    continue;
                }
                page.ops.push(Op::Shape {
                    pts: vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
                    closed: true,
                    fill: blend(fill, num("fill-opacity")),
                    stroke,
                    width,
                    dash,
                });
            }
            "line" => {
                let p = |k| num(k).unwrap_or(0.0);
                page.ops.push(Op::Shape {
                    pts: vec![(p("x1"), p("y1")), (p("x2"), p("y2"))],
                    closed: false,
                    fill: None,
                    stroke,
                    width,
                    dash,
                });
            }
            "polygon" | "polyline" => {
                let v = nums(get("points").unwrap_or(""));
                let pts =
                    v.as_chunks::<2>().0.iter().map(|&[x, y]| (x, y)).collect();
                page.ops.push(Op::Shape {
                    pts,
                    closed: name == "polygon",
                    fill: blend(
                        color(get("fill").or(Some("black"))),
                        num("fill-opacity"),
                    ),
                    stroke,
                    width,
                    dash,
                });
            }
            "path" => {
                let fill = color(get("fill").or(Some("black")));
                for (pts, closed) in path_lines(get("d").unwrap_or("")) {
                    page.ops.push(Op::Shape {
                        pts,
                        closed,
                        fill: if closed { fill } else { None },
                        stroke,
                        width,
                        dash: dash.clone(),
                    });
                }
            }
            "text" => {
                let end = rest.find("</text>").unwrap_or(rest.len());
                let text = unescape(&rest[..end]);
                rest = &rest[end..];
                let bold = get("font-weight").is_some_and(|w| w == "bold");
                let font = match (mono, bold) {
                    (true, false) => Font::Mono,
                    (true, true) => Font::MonoBold,
                    (false, false) => Font::Sans,
                    (false, true) => Font::SansBold,
                };
                page.ops.push(Op::Text {
                    x: num("x").unwrap_or(0.0),
                    y: num("y").unwrap_or(0.0),
                    text,
                    size: num("font-size").unwrap_or(base_size),
                    font,
                    anchor: match get("text-anchor") {
                        Some("middle") => Anchor::Middle,
                        Some("end") => Anchor::End,
                        _ => Anchor::Start,
                    },
                    fill: color(get("fill")).unwrap_or(Rgb(0.0, 0.0, 0.0)),
                });
            }
            _ => {}
        }
    }
    if page.w <= 0.0 || page.h <= 0.0 {
        return Err("not an SVG plot (no <svg width/height>)".into());
    }
    Ok(page)
}

/// A colour drawn at `opacity` over white (the page).
fn blend(c: Option<Rgb>, opacity: Option<f64>) -> Option<Rgb> {
    let (c, a) = (c?, opacity.unwrap_or(1.0).clamp(0.0, 1.0));
    let m = |v: f64| v * a + (1.0 - a);
    Some(Rgb(m(c.0), m(c.1), m(c.2)))
}

/// Latin-1 bytes of `s` (WinAnsi and ISO Latin-1 agree on these), with a few
/// common characters spelled in ASCII.
fn latin1(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for c in s.chars() {
        match c {
            '\u{20}'..='\u{7e}' | '\u{a0}'..='\u{ff}' => out.push(c as u8),
            '−' | '–' | '—' => out.push(b'-'),
            '…' => out.extend_from_slice(b"..."),
            '↔' => out.extend_from_slice(b"<->"),
            'Δ' => out.push(b'D'),
            '\t' => out.push(b' '),
            _ => out.push(b'?'),
        }
    }
    out
}

/// Helvetica advance widths (1/1000 em) for 32..=126.
const HELV: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278,
    278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584,
    584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556,
    833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278,
    278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222,
    500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
    500, 334, 260, 334, 584,
];

/// The width of `bytes` in `font` at `size`.
fn text_width(bytes: &[u8], font: Font, size: f64) -> f64 {
    let em: f64 = match font {
        Font::Mono | Font::MonoBold => bytes.len() as f64 * 600.0,
        Font::Sans | Font::SansBold => {
            bytes
                .iter()
                .map(|&b| match b {
                    32..=126 => HELV[(b - 32) as usize] as f64,
                    _ => 556.0,
                })
                .sum::<f64>()
                * if font == Font::SansBold { 1.06 } else { 1.0 }
        }
    };
    em / 1000.0 * size
}

/// A string literal for PDF and PostScript.
fn lit(bytes: &[u8]) -> String {
    let mut s = String::from("(");
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => {
                s.push('\\');
                s.push(b as char);
            }
            32..=126 => s.push(b as char),
            _ => s.push_str(&format!("\\{b:03o}")),
        }
    }
    s.push(')');
    s
}

fn f(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// The page's drawing as PDF content / PostScript operators. Coordinates are
/// already turned into points with y up.
fn draw(page: &Page, ps: bool) -> String {
    let mut s = String::new();
    let tx = |x: f64| f(x * PT);
    let ty = |y: f64| f((page.h - y) * PT);
    let (rg, rgs) = if ps {
        ("setrgbcolor", "setrgbcolor")
    } else {
        ("rg", "RG")
    };
    for op in &page.ops {
        match op {
            Op::Shape {
                pts,
                closed,
                fill,
                stroke,
                width,
                dash,
            } => {
                if pts.len() < 2 && fill.is_none() {
                    continue;
                }
                let mut path = String::new();
                for (i, (x, y)) in pts.iter().enumerate() {
                    let op = match (i, ps) {
                        (0, false) => "m",
                        (0, true) => "moveto",
                        (_, false) => "l",
                        (_, true) => "lineto",
                    };
                    path += &format!("{} {} {op}\n", tx(*x), ty(*y));
                }
                if *closed {
                    path += if ps { "closepath\n" } else { "h\n" };
                }
                if let Some(c) = fill {
                    if ps {
                        s += &format!(
                            "newpath\n{path}{} {} {} {rg} fill\n",
                            f(c.0),
                            f(c.1),
                            f(c.2)
                        );
                    } else {
                        s += &format!(
                            "{} {} {} {rg}\n{path}f\n",
                            f(c.0),
                            f(c.1),
                            f(c.2)
                        );
                    }
                }
                if let Some(c) = stroke {
                    let d: Vec<String> =
                        dash.iter().map(|v| f(v * PT)).collect();
                    if ps {
                        s += &format!(
                            "newpath\n{path}{} {} {} {rgs} {} setlinewidth [{}] 0 setdash stroke\n",
                            f(c.0),
                            f(c.1),
                            f(c.2),
                            f(width * PT),
                            d.join(" ")
                        );
                    } else {
                        s += &format!(
                            "{} {} {} {rgs} {} w [{}] 0 d\n{path}S\n",
                            f(c.0),
                            f(c.1),
                            f(c.2),
                            f(width * PT),
                            d.join(" ")
                        );
                    }
                }
            }
            Op::Text {
                x,
                y,
                text,
                size,
                font,
                anchor,
                fill,
            } => {
                let b = latin1(text);
                if b.is_empty() {
                    continue;
                }
                let w = text_width(&b, *font, *size);
                let x0 = match anchor {
                    Anchor::Start => *x,
                    Anchor::Middle => x - w / 2.0,
                    Anchor::End => x - w,
                };
                let c = format!("{} {} {}", f(fill.0), f(fill.1), f(fill.2));
                if ps {
                    s += &format!(
                        "{c} {rg} /F{} {} selectfont {} {} moveto {} show\n",
                        font.index(),
                        f(size * PT),
                        tx(x0),
                        ty(*y),
                        lit(&b)
                    );
                } else {
                    s += &format!(
                        "{c} {rg} BT /F{} {} Tf {} {} Td {} Tj ET\n",
                        font.index(),
                        f(size * PT),
                        tx(x0),
                        ty(*y),
                        lit(&b)
                    );
                }
            }
        }
    }
    s
}

/// The paper of a PDF or PostScript plot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sheet {
    /// As large as the plot.
    #[default]
    Plot,
    A4 {
        landscape: bool,
    },
    Letter {
        landscape: bool,
    },
}

/// A plot on its page, in points: scaled, then with its lower left corner
/// at `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub page: (f64, f64),
    pub scale: f64,
    pub at: (f64, f64),
}

impl Sheet {
    /// Around the plot on a sheet of paper: half an inch.
    const MARGIN: f64 = 36.0;

    /// Where a plot of `w` by `h` goes: in the middle of the paper, as
    /// large as fits.
    pub fn place(self, w: f64, h: f64) -> Placed {
        let (short, long, landscape) = match self {
            Sheet::Plot => {
                return Placed {
                    page: (w, h),
                    scale: 1.0,
                    at: (0.0, 0.0),
                };
            }
            Sheet::A4 { landscape } => (595.0, 842.0, landscape),
            Sheet::Letter { landscape } => (612.0, 792.0, landscape),
        };
        let (pw, ph) = if landscape {
            (long, short)
        } else {
            (short, long)
        };
        let scale =
            ((pw - 2.0 * Self::MARGIN) / w).min((ph - 2.0 * Self::MARGIN) / h);
        Placed {
            page: (pw, ph),
            scale,
            at: ((pw - w * scale) / 2.0, (ph - h * scale) / 2.0),
        }
    }
}

/// An SVG plot in the format of a file extension (`svg`, `pdf`, `ps`, `eps`,
/// `png`), for File ▸ Export in rsvsim-vision. `sheet` is for PDF and
/// PostScript; the others are as large as the plot.
pub fn encode(svg: &str, ext: &str, sheet: Sheet) -> Result<Vec<u8>, String> {
    match ext.to_ascii_lowercase().as_str() {
        "svg" => Ok(svg.as_bytes().to_vec()),
        "pdf" => pdf(svg, sheet),
        "ps" => ps(svg, sheet),
        "eps" => eps(svg),
        #[cfg(feature = "png")]
        "png" => crate::plot::png(svg, 2.0),
        other => Err(format!(
            "can't export `.{other}`: use .svg, .pdf, .ps, .eps or .png"
        )),
    }
}

const FONTS: [Font; 4] =
    [Font::Mono, Font::MonoBold, Font::Sans, Font::SansBold];

/// A one-page PDF of an SVG plot from [`crate::plot::svg`] or
/// [`crate::xy::svg`].
pub fn pdf(svg: &str, sheet: Sheet) -> Result<Vec<u8>, String> {
    let page = parse(svg)?;
    let on = sheet.place(page.w * PT, page.h * PT);
    let mut content = String::new();
    if sheet != Sheet::Plot {
        content = format!(
            "{0:.6} 0 0 {0:.6} {1} {2} cm\n",
            on.scale,
            f(on.at.0),
            f(on.at.1)
        );
    }
    content += &draw(&page, false);
    let (w, h) = (f(on.page.0), f(on.page.1));
    let mut objs: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
    ];
    let fonts: String = FONTS
        .iter()
        .enumerate()
        .map(|(i, ft)| format!("/F{} {} 0 R ", ft.index(), 5 + i))
        .collect();
    objs.push(format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] \
         /Resources << /Font << {fonts}>> >> /Contents 4 0 R >>"
    ));
    objs.push(format!(
        "<< /Length {} >>\nstream\n{content}endstream",
        content.len()
    ));
    for ft in FONTS {
        objs.push(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /{} /Encoding /WinAnsiEncoding >>",
            ft.name()
        ));
    }
    objs.push(format!(
        "<< /Producer (rsvsim {}) >>",
        env!("CARGO_PKG_VERSION")
    ));
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(
            format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes(),
        );
    }
    let xref = out.len();
    let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
    for o in offsets {
        x += &format!("{o:010} 00000 n \n");
    }
    x += &format!(
        "trailer\n<< /Size {} /Root 1 0 R /Info {} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objs.len() + 1,
        objs.len()
    );
    out.extend_from_slice(x.as_bytes());
    Ok(out)
}

/// The largest EPS plot, in points: it fits both A4 and US Letter.
const EPS_PAGE: (f64, f64) = (595.0, 792.0);

/// An EPS file of an SVG plot: a picture for another document. A plot larger
/// than a page is scaled down to it: an EPS file can't set the page, and
/// programs that ignore its bounding box draw it on a normal one and would
/// cut the rest off.
pub fn eps(svg: &str) -> Result<Vec<u8>, String> {
    let page = parse(svg)?;
    let (w, h) = (page.w * PT, page.h * PT);
    let scale = (EPS_PAGE.0 / w).min(EPS_PAGE.1 / h).min(1.0);
    let on = Placed {
        page: (w * scale, h * scale),
        scale,
        at: (0.0, 0.0),
    };
    Ok(postscript(&page, on, true))
}

/// A one-page PostScript document of an SVG plot on `sheet`.
pub fn ps(svg: &str, sheet: Sheet) -> Result<Vec<u8>, String> {
    let page = parse(svg)?;
    let on = sheet.place(page.w * PT, page.h * PT);
    Ok(postscript(&page, on, false))
}

fn postscript(page: &Page, on: Placed, eps: bool) -> Vec<u8> {
    let (w, h) = on.page;
    let mut s = format!(
        "%!PS-Adobe-3.0{}\n%%BoundingBox: 0 0 {} {}\n%%HiResBoundingBox: 0 0 {} {}\n\
         %%Creator: rsvsim {}\n%%DocumentNeededResources: font Courier Courier-Bold Helvetica Helvetica-Bold\n\
         %%Pages: 1\n%%EndComments\n%%BeginProlog\n",
        if eps { " EPSF-3.0" } else { "" },
        w.ceil(),
        h.ceil(),
        f(w),
        f(h),
        env!("CARGO_PKG_VERSION")
    );
    // the standard fonts in ISO Latin-1, so µ and ° show
    for ft in FONTS {
        s += &format!(
            "/{n} findfont dup length dict begin {{1 index /FID ne {{def}} {{pop pop}} ifelse}} forall \
             /Encoding ISOLatin1Encoding def currentdict end /F{i} exch definefont pop\n",
            n = ft.name(),
            i = ft.index()
        );
    }
    s += "%%EndProlog\n";
    // an EPS file must not set the page; the bounding box gives its size
    if !eps {
        s += &format!(
            "%%BeginSetup\n<< /PageSize [{} {}] >> setpagedevice\n%%EndSetup\n",
            f(w),
            f(h)
        );
    }
    s += "%%Page: 1 1\n";
    if on.at != (0.0, 0.0) {
        s += &format!("{} {} translate\n", f(on.at.0), f(on.at.1));
    }
    if on.scale != 1.0 {
        s += &format!("{:.6} dup scale\n", on.scale);
    }
    s += "1 setlinejoin\n";
    s += &draw(page, true);
    s += "showpage\n%%Trailer\n%%EOF\n";
    s.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"100\" \
        viewBox=\"0 0 400 100\" font-family=\"Menlo, monospace\" font-size=\"11\">\n\
        <rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n\
        <text x=\"10\" y=\"16\" font-weight=\"bold\" fill=\"#1f2328\">a &lt;b&gt; (c) µs</text>\n\
        <line x1=\"0\" y1=\"50\" x2=\"400\" y2=\"50\" stroke=\"#e5e7eb\" stroke-dasharray=\"3,3\"/>\n\
        <path d=\"M10,80L20,80 L20,60L30,60\" stroke=\"#1a7f37\" stroke-width=\"1.5\" fill=\"none\"/>\n\
        <polygon points=\"40,70 44,60 60,60 64,70 60,80 44,80\" fill=\"#dbeafe\" stroke=\"#0b62a4\"/>\n\
        <rect class=\"seg\" x=\"1\" y=\"1\" width=\"5\" height=\"5\" fill=\"transparent\"/>\n\
        <text x=\"200\" y=\"95\" text-anchor=\"middle\" fill=\"#1f2328\">0x1f</text>\n</svg>\n";

    #[test]
    fn reads_the_plot_subset() {
        let p = parse(SVG).unwrap();
        assert_eq!((p.w, p.h), (400.0, 100.0));
        // white page, title, grid line, wave, bus shape, centred text; the
        // transparent hover rect is dropped
        assert_eq!(p.ops.len(), 6);
        match &p.ops[1] {
            Op::Text { text, font, .. } => {
                assert_eq!(text, "a <b> (c) µs");
                assert_eq!(*font, Font::MonoBold);
            }
            o => panic!("{o:?}"),
        }
        match &p.ops[2] {
            Op::Shape { dash, stroke, .. } => {
                assert_eq!(dash, &[3.0, 3.0]);
                assert!(stroke.is_some());
            }
            o => panic!("{o:?}"),
        }
        match &p.ops[3] {
            Op::Shape { pts, fill, .. } => {
                assert_eq!(pts.len(), 4);
                assert!(fill.is_none());
            }
            o => panic!("{o:?}"),
        }
        assert!(parse("<html/>").is_err());
    }

    #[test]
    fn paths_split_at_moves() {
        let l = path_lines("M1,2L3,4 M5,6 L7,8 L9,10Z");
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].0, vec![(1.0, 2.0), (3.0, 4.0)]);
        assert_eq!(l[1].0.len(), 3);
        assert!(l[1].1);
        assert_eq!(
            path_lines("M0,0 H5 V-3")[0].0,
            vec![(0.0, 0.0), (5.0, 0.0), (5.0, -3.0)]
        );
    }

    #[test]
    fn pdf_is_well_formed() {
        let b = pdf(SVG, Sheet::Plot).unwrap();
        // one char per byte, so string offsets are file offsets
        let s: String = b
            .iter()
            .map(|&c| if c < 128 { c as char } else { '?' })
            .collect();
        assert!(s.starts_with("%PDF-1.4"));
        assert!(s.contains("/MediaBox [0 0 300 75]"));
        assert!(s.contains("/BaseFont /Courier-Bold"));
        // text stays text, with ( ) escaped and µ in WinAnsi
        assert!(s.contains("(a <b> \\(c\\) \\265s) Tj"));
        // the xref offsets point at the objects
        let start: usize = s
            .rsplit("startxref\n")
            .next()
            .and_then(|t| t.lines().next())
            .and_then(|t| t.parse().ok())
            .unwrap();
        assert!(s[start..].starts_with("xref"));
        for line in s[start..].lines().skip(3).take(5) {
            let off: usize = line[..10].parse().unwrap();
            assert!(s[off..].split_whitespace().nth(1) == Some("0"));
            assert!(s[off..].contains(" 0 obj"));
        }
    }

    #[test]
    fn eps_fits_a_page() {
        let plot = |w: u32, h: u32| {
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" \
                 viewBox=\"0 0 {w} {h}\"><line x1=\"0\" y1=\"5\" x2=\"9\" y2=\"5\" stroke=\"#000000\"/></svg>"
            );
            String::from_utf8(eps(&svg).unwrap()).unwrap()
        };
        // 1200 px are 900 pt, wider than any normal page
        let wide = plot(1200, 320);
        assert!(wide.contains("%%BoundingBox: 0 0 595 159\n"), "{wide}");
        assert!(wide.contains("0.661111 dup scale\n"));
        let tall = plot(400, 4000);
        assert!(tall.contains("%%BoundingBox: 0 0 80 792\n"), "{tall}");
        assert!(!plot(700, 300).contains("dup scale"));
    }

    #[test]
    fn plots_on_paper() {
        let on = Sheet::A4 { landscape: true }.place(300.0, 75.0);
        assert_eq!(on.page, (842.0, 595.0));
        assert!((on.at.0 - 36.0).abs() < 1e-9);
        assert!((on.scale - 770.0 / 300.0).abs() < 1e-9);
        // a tall plot is limited by the height
        let on = Sheet::Letter { landscape: false }.place(100.0, 7200.0);
        assert_eq!((on.page, on.scale), ((612.0, 792.0), 0.1));
        assert!((on.at.1 - 36.0).abs() < 1e-9);

        let sheet = Sheet::A4 { landscape: true };
        let s = String::from_utf8(ps(SVG, sheet).unwrap()).unwrap();
        assert!(s.starts_with("%!PS-Adobe-3.0\n%%BoundingBox: 0 0 842 595\n"));
        assert!(s.contains("<< /PageSize [842 595] >> setpagedevice"));
        assert!(s.contains("translate\n2.566667 dup scale\n"));
        let s = pdf(SVG, sheet).unwrap();
        let s = String::from_utf8_lossy(&s);
        assert!(s.contains("/MediaBox [0 0 842 595]"));
        assert!(s.contains("2.566667 0 0 2.566667 36 "));
        // as large as the plot
        let s = String::from_utf8(ps(SVG, Sheet::Plot).unwrap()).unwrap();
        assert!(s.contains("/PageSize [300 75]") && !s.contains("scale\n"));
        // an EPS file has no paper
        let e = encode(SVG, "eps", sheet).unwrap();
        assert_eq!(e, eps(SVG).unwrap());
        assert!(!String::from_utf8(e).unwrap().contains("setpagedevice"));
    }

    #[test]
    fn ps_is_eps() {
        let b = eps(SVG).unwrap();
        let s = String::from_utf8(b).unwrap();
        assert!(s.starts_with(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 300 75\n"
        ));
        assert!(s.contains("ISOLatin1Encoding"));
        assert!(s.contains("[2.25 2.25] 0 setdash"));
        assert!(s.trim_end().ends_with("%%EOF"));
        // centred text: 4 Courier characters at 11 px are 26.4 px wide
        assert!(s.contains(&format!(
            "{} {} moveto (0x1f) show",
            f((200.0 - 13.2) * PT),
            f(5.0 * PT)
        )));
    }

    #[test]
    fn widths_and_text() {
        assert_eq!(latin1("1 µV − 2…"), b"1 \xb5V - 2...".to_vec());
        assert!((text_width(b"abc", Font::Mono, 10.0) - 18.0).abs() < 1e-9);
        assert!(
            text_width(b"W", Font::Sans, 10.0)
                > text_width(b"i", Font::Sans, 10.0)
        );
        assert_eq!(lit(b"a(b)\\"), "(a\\(b\\)\\\\)");
    }
}
