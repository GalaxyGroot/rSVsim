//! The window and Dock icon in the colour chosen in Settings
//! (`vision.icon`: indigo, the default, teal or light). The icons are the
//! SVG logos in `assets/logo/`, drawn with resvg.

use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU8, Ordering},
};

use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconColor {
    Indigo,
    Teal,
    Light,
}

impl IconColor {
    pub const ALL: [IconColor; 3] =
        [IconColor::Indigo, IconColor::Teal, IconColor::Light];

    pub fn name(self) -> &'static str {
        match self {
            IconColor::Indigo => "indigo",
            IconColor::Teal => "teal",
            IconColor::Light => "light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            IconColor::Indigo => "Indigo",
            IconColor::Teal => "Teal",
            IconColor::Light => "Light",
        }
    }

    pub fn parse(s: &str) -> Option<IconColor> {
        IconColor::ALL.into_iter().find(|c| c.name() == s.trim())
    }

    fn svg(self) -> &'static str {
        match self {
            IconColor::Indigo => {
                include_str!("../../../assets/logo/rsvsim-vision-indigo.svg")
            }
            IconColor::Teal => {
                include_str!("../../../assets/logo/rsvsim-vision-teal.svg")
            }
            IconColor::Light => {
                include_str!("../../../assets/logo/rsvsim-vision-light.svg")
            }
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// The icon as straight (not premultiplied) RGBA, `size`×`size` pixels.
pub fn rgba(color: IconColor, size: u32) -> Result<Vec<u8>, String> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(color.svg(), &usvg::Options::default())
        .map_err(|e| format!("icon: {e}"))?;
    let mut pixmap =
        tiny_skia::Pixmap::new(size, size).ok_or("icon: bad size")?;
    // macOS (the Dock): Apple's icon grid leaves a margin around the tile,
    // as the .app's icns does (icon_files.rs), so the icon keeps its size
    // when the program starts
    let k = if cfg!(target_os = "macos") {
        824.0 / 960.0
    } else {
        1.0
    };
    let s = k * size as f32 / tree.size().width().max(1.0);
    let off = size as f32 * (1.0 - k) / 2.0;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(s, 0.0, 0.0, s, off, off),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect())
}

const SIZE: u32 = 256;

fn data(color: IconColor) -> Option<Arc<egui::IconData>> {
    static CACHE: [OnceLock<Option<Arc<egui::IconData>>>; 3] =
        [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    CACHE[color.index()]
        .get_or_init(|| {
            rgba(color, SIZE).ok().map(|rgba| {
                Arc::new(egui::IconData {
                    rgba,
                    width: SIZE,
                    height: SIZE,
                })
            })
        })
        .clone()
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

fn current() -> IconColor {
    IconColor::ALL[(CURRENT.load(Ordering::Relaxed) as usize).min(2)]
}

/// Choose the icon colour before the first window opens.
pub fn choose(color: IconColor) {
    CURRENT.store(color.index() as u8, Ordering::Relaxed);
}

/// The icon of every window (eframe also puts it in the macOS Dock when the
/// program starts).
pub fn window_icon() -> Option<Arc<egui::IconData>> {
    data(current())
}

/// The icon as a picture to show in a window (About), in the chosen colour.
pub fn texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let color = current();
    let id = egui::Id::new(("rsvsim-logo", color.name()));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let icon = data(color)?;
    let size = [icon.width as usize, icon.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    let t = ctx.load_texture(
        "rsvsim-logo",
        image,
        egui::TextureOptions::LINEAR
            .with_mipmap_mode(Some(egui::TextureFilter::Linear)),
    );
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    Some(t)
}

/// Change the icon while the program runs: the main window's icon (taskbar
/// on Windows and Linux) and the macOS Dock.
pub fn set(ctx: &egui::Context, color: IconColor) {
    choose(color);
    let Some(icon) = data(color) else { return };
    ctx.send_viewport_cmd_to(
        egui::ViewportId::ROOT,
        egui::ViewportCommand::Icon(Some(icon.clone())),
    );
    #[cfg(target_os = "macos")]
    dock(&icon);
}

/// Windows: set the icon again a few times after the start. The taskbar asks
/// a new window for its icon only once; when the computer is busy, the answer
/// comes too late and the taskbar keeps a blank icon until it is set again.
#[cfg(windows)]
pub fn settle(ctx: &egui::Context) {
    use std::time::{Duration, Instant};
    const AFTER: [u64; 5] = [1, 3, 8, 20, 40]; // seconds
    static START: OnceLock<Instant> = OnceLock::new();
    static DONE: AtomicU8 = AtomicU8::new(0);

    let done = DONE.load(Ordering::Relaxed);
    let Some(after) = AFTER.get(done as usize) else {
        return;
    };
    let passed = START.get_or_init(Instant::now).elapsed();
    let after = Duration::from_secs(*after);
    if passed >= after {
        DONE.store(done + 1, Ordering::Relaxed);
        set(ctx, current());
    } else {
        ctx.request_repaint_after(after - passed);
    }
}

#[cfg(not(windows))]
pub fn settle(_: &egui::Context) {}

/// Set the Dock icon (winit doesn't, and eframe does only at start).
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn dock(icon: &Arc<egui::IconData>) {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{
        NSApplication, NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage,
    };
    use objc2_foundation::NSSize;

    // AppKit only on the main thread (where frames run)
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let (w, h) = (icon.width as isize, icon.height as isize);
    let mut plane = icon.rgba.as_ptr().cast_mut();
    // SAFETY: `plane` points at w*h*4 bytes of straight RGBA. Given a
    // planes pointer, NSBitmapImageRep doesn't copy the pixels but keeps
    // pointing at them; they stay valid for the whole run because every
    // icon comes from the static cache in `data` (never freed). We are on
    // the main thread (`mtm`).
    unsafe {
        let Some(rep) = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            &mut plane,
            w,
            h,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            w * 4,
            32,
        ) else {
            return;
        };
        let image = NSImage::initWithSize(
            NSImage::alloc(),
            NSSize::new(w as f64, h as f64),
        );
        image.addRepresentation(&rep);
        app.setApplicationIconImage(Some(&image));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_draws() {
        for c in IconColor::ALL {
            assert_eq!(IconColor::parse(c.name()), Some(c));
            let px = rgba(c, 32).unwrap();
            assert_eq!(px.len(), 32 * 32 * 4);
            // transparent corners (rounded tile), opaque middle
            assert_eq!(px[3], 0);
            let mid = (16 * 32 + 16) * 4;
            assert_eq!(px[mid + 3], 255);
        }
        // the colours differ
        let a = rgba(IconColor::Indigo, 32).unwrap();
        let b = rgba(IconColor::Teal, 32).unwrap();
        assert_ne!(a, b);
    }
}
