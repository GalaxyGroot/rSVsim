//! Separate windows (Help, About, popped-out panels) as native top-level
//! windows: each is an egui immediate viewport with a stable id, drawn in the
//! same pass as the main window, so it works on the same state. Only where
//! egui can't open windows (`Context::embed_viewports`, e.g. a web build) is
//! the window an `egui::Window` inside the main window instead.
//!
//! Adapted from Rxcircuit's `crates/rxc-ui/src/window.rs` (MIT licence,
//! Copyright (c) the Rxcircuit authors) for egui 0.33, with options for
//! panels that scroll themselves and keep their size.

use std::hash::Hash;

use eframe::egui;

/// Where a window was last (outer position, inner size), kept for the
/// session.
#[derive(Clone, Copy, Debug)]
struct Placement {
    pos: Option<egui::Pos2>,
    size: egui::Vec2,
}

fn placement_id(key: &(impl Hash + std::fmt::Debug)) -> egui::Id {
    egui::Id::new(("rsvsim-window-placement", egui::Id::new(key)))
}

/// How a window shows its contents.
#[derive(Clone, Copy)]
pub struct Opts {
    /// Wrap the contents in a scroll area (Help); panels scroll themselves.
    pub scroll: bool,
    /// Shrink the window to its contents once, the first time it opens.
    pub fit: bool,
}

pub const DIALOG: Opts = Opts {
    scroll: true,
    fit: true,
};
pub const PANEL: Opts = Opts {
    scroll: false,
    fit: false,
};

fn solo_id() -> egui::Id {
    egui::Id::new("rsvsim-window-solo")
}

/// For `--screenshot` of a separate window: eframe can't screenshot a
/// window drawn in the main window's pass, so window `key` draws its
/// contents over the main window instead (`None`: windows as usual).
pub fn set_solo(ctx: &egui::Context, key: Option<&str>) {
    ctx.data_mut(|d| match key {
        Some(k) => d.insert_temp(solo_id(), egui::Id::new(k)),
        None => d.remove::<egui::Id>(solo_id()),
    });
}

/// Show a window titled `title` (initially `size` points) with contents
/// `body`. `key` identifies it between frames. `open` is cleared when the
/// user closes it (its close button or the window manager's).
pub fn host(
    ctx: &egui::Context,
    key: impl Hash + std::fmt::Debug,
    title: &str,
    size: [f32; 2],
    open: &mut bool,
    o: Opts,
    mut body: impl FnMut(&mut egui::Ui),
) {
    if !*open {
        return;
    }
    if ctx.data(|d| d.get_temp::<egui::Id>(solo_id()))
        == Some(egui::Id::new(&key))
    {
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new(("rsvsim-solo", egui::Id::new(&key))))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let r = egui::Rect::from_min_size(
                    screen.min,
                    egui::vec2(size[0], size[1]).min(screen.size()),
                );
                ui.painter().rect_filled(r, 0.0, ui.visuals().panel_fill);
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(r.shrink(8.0)),
                    |ui| {
                        ui.set_clip_rect(r);
                        if o.scroll {
                            egui::ScrollArea::both()
                                .auto_shrink([false, false])
                                .show(ui, |ui| body(ui));
                        } else {
                            body(ui);
                        }
                    },
                );
            });
        return;
    }
    if ctx.embed_viewports() {
        egui::Window::new(title)
            .id(egui::Id::new(&key))
            .open(open)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            .show(ctx, |ui| body(ui));
        return;
    }
    let pid = placement_id(&key);
    // The size and position are given once, when the window opens (from
    // where it was last time); feeding the live size back every frame fights
    // the window system while the user resizes it.
    let sid = placement_id(&("rsvsim-window-start", egui::Id::new(&key)));
    let now = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
    let fid = placement_id(&("rsvsim-window-fit", egui::Id::new(&key)));
    let start = match ctx.data(|d| d.get_temp::<(Placement, u64)>(sid)) {
        // still open (shown in the last passes): keep the opening placement
        Some((p, seen)) if now.saturating_sub(seen) <= 2 => p,
        _ => match ctx.data(|d| d.get_temp::<Placement>(pid)) {
            Some(p) => {
                ctx.data_mut(|d| d.remove::<u8>(fid));
                p
            }
            None => {
                if o.fit {
                    ctx.data_mut(|d| d.insert_temp(fid, 2u8));
                }
                Placement {
                    pos: None,
                    size: egui::vec2(size[0], size[1]),
                }
            }
        },
    };
    ctx.data_mut(|d| d.insert_temp(sid, (start, now)));
    let mut b = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(start.size)
        .with_min_inner_size([240.0, 120.0]);
    if let Some(icon) = crate::icon::window_icon() {
        b = b.with_icon(icon);
    }
    if let Some(p) = start.pos {
        b = b.with_position(p);
    }
    let vid = egui::ViewportId::from_hash_of(&key);
    ctx.show_viewport_immediate(vid, b, |ctx, class| {
        if class == egui::ViewportClass::Embedded {
            egui::Window::new(title)
                .id(egui::Id::new(&key))
                .collapsible(false)
                .resizable(true)
                .default_size(size)
                .show(ctx, |ui| body(ui));
            return;
        }
        let content = egui::CentralPanel::default()
            .show(ctx, |ui| {
                if o.scroll {
                    egui::ScrollArea::both()
                        .auto_shrink([false, false])
                        .show(ui, |ui| body(ui))
                        .content_size
                } else {
                    body(ui);
                    ui.min_size()
                }
            })
            .inner;
        // fit the window to what it shows (never larger than its default
        // size), once the layout has settled
        if let Some(n) = ctx.data(|d| d.get_temp::<u8>(fid)) {
            if n == 0 {
                let want = (content + egui::vec2(16.0, 12.0))
                    .max(egui::vec2(240.0, 120.0))
                    .min(egui::vec2(size[0], size[1]));
                if want.x.is_finite() && want.y.is_finite() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                        want,
                    ));
                }
                ctx.data_mut(|d| d.remove::<u8>(fid));
            } else {
                ctx.data_mut(|d| d.insert_temp(fid, n - 1));
                ctx.request_repaint();
            }
        }
        // a text field here has the keyboard: the menu's single keys go off
        crate::native_menu::note_typing(ctx);
        let (close, outer, inner, acted) = ctx.input(|i| {
            let v = i.viewport();
            let acted = i.pointer.any_click()
                || i.events.iter().any(|e| {
                    matches!(e, egui::Event::Key { .. } | egui::Event::Text(_))
                });
            (v.close_requested(), v.outer_rect, v.inner_rect, acted)
        });
        // an action here may change the main window (a step, a new lane):
        // it only repaints on its own input, so ask it to redraw
        if acted {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        if let Some(r) = inner {
            let p = Placement {
                pos: outer.map(|o| o.min),
                size: r.size(),
            };
            ctx.data_mut(|d| d.insert_temp(pid, p));
        }
        if close {
            *open = false;
            ctx.data_mut(|d| {
                d.remove::<(Placement, u64)>(sid);
                d.remove::<u8>(fid);
            });
        }
    });
}
