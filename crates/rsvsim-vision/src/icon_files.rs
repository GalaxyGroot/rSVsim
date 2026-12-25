//! Icon files for packaging, drawn from the indigo SVG logos in
//! `assets/logo/`: `rsvsim-vision.icns` (the macOS `.app`),
//! `rsvsim-vision.ico` and `rsvsim.ico` (embedded in the Windows `.exe`s by
//! `build.rs`). The files are kept in `assets/icons/`; regenerate them with
//! `cargo run -p rsvsim-vision --example icons` after changing a logo (a test
//! checks that they still match).
//!
//! Used by `examples/icons.rs` and the tests (not by the program itself).

use resvg::{tiny_skia, usvg};

pub const VISION_SVG: &str =
    include_str!("../../../assets/logo/rsvsim-vision-indigo.svg");
pub const CLI_SVG: &str =
    include_str!("../../../assets/logo/rsvsim-indigo.svg");

/// Sizes in a `.ico`: 256 as PNG, the rest as 32-bit bitmaps (what every
/// Windows tool reads).
pub const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

/// `.icns` entries (PNG data): type and pixel size; the `@2x` types share
/// the pixels of the next size up.
pub const ICNS_TYPES: [(&[u8; 4], u32); 8] = [
    (b"ic11", 32),   // 16@2x
    (b"ic12", 64),   // 32@2x
    (b"ic07", 128),  // 128
    (b"ic13", 256),  // 128@2x
    (b"ic08", 256),  // 256
    (b"ic14", 512),  // 256@2x
    (b"ic09", 512),  // 512
    (b"ic10", 1024), // 512@2x
];

/// The files, by name, as written to `assets/icons/`.
pub fn files() -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    Ok(vec![
        ("rsvsim-vision.icns", icns(VISION_SVG)?),
        ("rsvsim-vision.ico", ico(VISION_SVG)?),
        ("rsvsim.ico", ico(CLI_SVG)?),
    ])
}

/// macOS icons leave a margin: Apple's grid puts the rounded tile at 824 of
/// 1024 pixels, the logo's tile is 240 of 256 (the same as `icon.rs`).
pub const MAC_SCALE: f32 = 824.0 / 960.0;

/// The logo drawn at `size`×`size` (premultiplied RGBA).
pub fn pixmap(svg: &str, size: u32) -> Result<tiny_skia::Pixmap, String> {
    pixmap_scaled(svg, size, 1.0)
}

/// The logo drawn at `scale` of `size`, centred.
pub fn pixmap_scaled(
    svg: &str,
    size: u32,
    scale: f32,
) -> Result<tiny_skia::Pixmap, String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default())
        .map_err(|e| format!("icon: {e}"))?;
    let mut pm = tiny_skia::Pixmap::new(size, size).ok_or("icon: bad size")?;
    let s = scale * size as f32 / tree.size().width().max(1.0);
    let off = size as f32 * (1.0 - scale) / 2.0;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(s, 0.0, 0.0, s, off, off),
        &mut pm.as_mut(),
    );
    Ok(pm)
}

fn png(svg: &str, size: u32, scale: f32) -> Result<Vec<u8>, String> {
    pixmap_scaled(svg, size, scale)?
        .encode_png()
        .map_err(|e| format!("icon: {e}"))
}

/// Straight RGBA pixels, top row first.
pub type Pixels = Vec<[u8; 4]>;

/// Straight (not premultiplied) RGBA rows, top row first.
pub fn rgba(pm: &tiny_skia::Pixmap) -> Vec<[u8; 4]> {
    pm.pixels()
        .iter()
        .map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

/// A 32-bit `.ico` bitmap entry: BITMAPINFOHEADER (height doubled for the
/// mask), BGRA rows bottom-up, then the 1-bit AND mask (all zero: the
/// alpha channel decides).
fn ico_bitmap(svg: &str, size: u32) -> Result<Vec<u8>, String> {
    let px = rgba(&pixmap(svg, size)?);
    let n = size as usize;
    let mask_row = n.div_ceil(32) * 4;
    let mut b = Vec::with_capacity(40 + n * n * 4 + mask_row * n);
    for v in [40u32, size, size * 2] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u16.to_le_bytes()); // planes
    b.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes()); // no compression etc.
    }
    for row in (0..n).rev() {
        for &[r, g, bl, a] in &px[row * n..(row + 1) * n] {
            b.extend_from_slice(&[bl, g, r, a]);
        }
    }
    b.resize(b.len() + mask_row * n, 0);
    Ok(b)
}

/// A Windows `.ico` with every size in [`ICO_SIZES`].
pub fn ico(svg: &str) -> Result<Vec<u8>, String> {
    let images = ICO_SIZES
        .iter()
        .map(|&s| {
            if s >= 256 {
                png(svg, s, 1.0)
            } else {
                ico_bitmap(svg, s)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]); // reserved, type 1 = icon
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (&s, data) in ICO_SIZES.iter().zip(&images) {
        let dim = if s >= 256 { 0 } else { s as u8 }; // 0 means 256
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    for data in images {
        out.extend_from_slice(&data);
    }
    Ok(out)
}

/// A macOS `.icns` with the PNG entries in [`ICNS_TYPES`] (with the
/// [`MAC_SCALE`] margin).
pub fn icns(svg: &str) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    for (kind, size) in ICNS_TYPES {
        let data = png(svg, size, MAC_SCALE)?;
        body.extend_from_slice(kind);
        body.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&data);
    }
    let mut out = b"icns".to_vec();
    out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// The images in a `.ico`: (width, straight RGBA, top row first).
pub fn read_ico(b: &[u8]) -> Result<Vec<(u32, Pixels)>, String> {
    let u16le = |i: usize| -> Result<u16, String> {
        Ok(u16::from_le_bytes(
            b.get(i..i + 2)
                .ok_or("ico: short")?
                .try_into()
                .map_err(|_| "ico")?,
        ))
    };
    let u32le = |i: usize| -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            b.get(i..i + 4)
                .ok_or("ico: short")?
                .try_into()
                .map_err(|_| "ico")?,
        ))
    };
    if u16le(0)? != 0 || u16le(2)? != 1 {
        return Err("not an .ico".into());
    }
    let mut out = Vec::new();
    for k in 0..usize::from(u16le(4)?) {
        let e = 6 + 16 * k;
        let size = match b.get(e).copied().ok_or("ico: short")? {
            0 => 256,
            s => u32::from(s),
        };
        let (len, at) = (u32le(e + 8)? as usize, u32le(e + 12)? as usize);
        let data = b.get(at..at + len).ok_or("ico: entry past the end")?;
        if data.starts_with(b"\x89PNG") {
            let pm = tiny_skia::Pixmap::decode_png(data)
                .map_err(|e| format!("ico: {e}"))?;
            out.push((pm.width(), rgba(&pm)));
            continue;
        }
        let n = size as usize;
        let pixels = data.get(40..40 + n * n * 4).ok_or("ico: short bitmap")?;
        let mut px = vec![[0u8; 4]; n * n];
        for (row, chunk) in pixels.chunks_exact(n * 4).enumerate() {
            for (col, p) in chunk.as_chunks::<4>().0.iter().enumerate() {
                px[(n - 1 - row) * n + col] = [p[2], p[1], p[0], p[3]];
            }
        }
        out.push((size, px));
    }
    Ok(out)
}

/// The entries in a `.icns`: (type, width, straight RGBA).
pub fn read_icns(b: &[u8]) -> Result<Vec<([u8; 4], u32, Pixels)>, String> {
    if !b.starts_with(b"icns") || b.len() < 8 {
        return Err("not an .icns".into());
    }
    let total = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as usize;
    if total != b.len() {
        return Err(format!(".icns says {total} bytes, has {}", b.len()));
    }
    let mut out = Vec::new();
    let mut i = 8;
    while i + 8 <= b.len() {
        let kind: [u8; 4] = [b[i], b[i + 1], b[i + 2], b[i + 3]];
        let len = u32::from_be_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]])
            as usize;
        let data = b.get(i + 8..i + len).ok_or("icns: entry past the end")?;
        let pm = tiny_skia::Pixmap::decode_png(data)
            .map_err(|e| format!("icns: {e}"))?;
        out.push((kind, pm.width(), rgba(&pm)));
        i += len;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Largest channel difference, ignoring fully transparent pixels' colour.
    fn diff(a: &[[u8; 4]], b: &[[u8; 4]]) -> u8 {
        a.iter()
            .zip(b)
            .map(|(p, q)| {
                if p[3] == 0 && q[3] == 0 {
                    return 0;
                }
                (0..4).map(|k| p[k].abs_diff(q[k])).max().unwrap_or(0)
            })
            .max()
            .unwrap_or(0)
    }

    fn committed(name: &str) -> Vec<u8> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/icons")
            .join(name);
        std::fs::read(&p).unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run `cargo run -p rsvsim-vision --example icons`)",
                p.display()
            )
        })
    }

    #[test]
    fn ico_round_trips() {
        let back = read_ico(&ico(VISION_SVG).unwrap()).unwrap();
        assert_eq!(back.iter().map(|i| i.0).collect::<Vec<_>>(), ICO_SIZES);
        for (size, px) in back {
            let want = rgba(&pixmap(VISION_SVG, size).unwrap());
            // PNG stores straight alpha: rounding when it is premultiplied
            assert!(diff(&px, &want) <= 2, "{size}");
        }
    }

    /// The files in assets/icons/ match the logos (a little rounding is
    /// allowed: x86 and ARM draw a few pixels one step apart).
    #[test]
    fn committed_icons_match_the_logos() {
        for (name, svg) in
            [("rsvsim-vision.ico", VISION_SVG), ("rsvsim.ico", CLI_SVG)]
        {
            let imgs = read_ico(&committed(name)).unwrap();
            assert_eq!(imgs.len(), ICO_SIZES.len(), "{name}");
            for (size, px) in imgs {
                let want = rgba(&pixmap(svg, size).unwrap());
                assert!(
                    diff(&px, &want) <= 8,
                    "{name} {size}: regenerate the icons"
                );
            }
        }
        let entries = read_icns(&committed("rsvsim-vision.icns")).unwrap();
        assert_eq!(
            entries.iter().map(|e| (&e.0, e.1)).collect::<Vec<_>>(),
            ICNS_TYPES.iter().map(|(k, s)| (*k, *s)).collect::<Vec<_>>()
        );
        for (kind, size, px) in entries {
            let want =
                rgba(&pixmap_scaled(VISION_SVG, size, MAC_SCALE).unwrap());
            assert!(
                diff(&px, &want) <= 8,
                "{} {size}: regenerate the icons",
                String::from_utf8_lossy(&kind)
            );
        }
    }
}
