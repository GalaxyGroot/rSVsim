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

/// What a drag of a signal is doing this frame.
pub enum Drag {
    Over(egui::Pos2),
    Dropped(egui::Pos2),
    /// Cancelled with Esc, or the button is no longer down.
    Ended,
}

pub fn dragging(ui: &egui::Ui) -> Drag {
    ui.input(|i| match i.pointer.latest_pos() {
        Some(_) if i.key_pressed(egui::Key::Escape) => Drag::Ended,
        Some(pos) if i.pointer.primary_released() => Drag::Dropped(pos),
        Some(pos) if i.pointer.primary_down() => Drag::Over(pos),
        _ => Drag::Ended,
    })
}

/// The dragged signal's name at the pointer with what a drop does, and the
/// place it would go to.
pub fn show_drag(
    ui: &egui::Ui,
    pos: egui::Pos2,
    name: &str,
    what: Option<String>,
    mark: Option<egui::Rect>,
) {
    use egui::{CornerRadius, Stroke, StrokeKind, Vec2};
    let p = crate::theme::p();
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        ui.id().with("drag"),
    ));
    let c = p.cursor_b;
    if let Some(mark) = mark {
        painter.rect(
            mark.shrink(1.0),
            CornerRadius::ZERO,
            c.gamma_multiply(0.18),
            Stroke::new(2.0_f32, c),
            StrokeKind::Inside,
        );
    }
    let text = match what {
        Some(w) => format!("{name}: {w}"),
        None => name.to_string(),
    };
    let galley =
        painter.layout_no_wrap(text, egui::FontId::proportional(13.0), p.text);
    // stays inside the window
    let edge = ui.ctx().content_rect().right() - galley.size().x - 10.0;
    let at = (pos + Vec2::splat(14.0)).min(egui::Pos2::new(edge, f32::MAX));
    painter.rect(
        egui::Rect::from_min_size(at, galley.size()).expand(5.0),
        CornerRadius::same(3),
        p.ruler,
        Stroke::new(1.0_f32, c),
        StrokeKind::Outside,
    );
    painter.galley(at, galley, p.text);
    ui.ctx().request_repaint();
}

/// The cells for `n` windows in `area`, all of the same size: one window
/// fills it, more go in two columns. With an odd number of them the last
/// cell stays empty, so there can be one more cell than windows.
pub fn tiles(area: egui::Rect, n: usize) -> Vec<egui::Rect> {
    let cols = n.clamp(1, 2);
    let rows = n.max(1).div_ceil(cols);
    let size =
        egui::vec2(area.width() / cols as f32, area.height() / rows as f32);
    (0..rows * cols)
        .map(|i| {
            let at = egui::vec2(
                (i % cols) as f32 * size.x,
                (i / cols) as f32 * size.y,
            );
            egui::Rect::from_min_size(area.min + at, size)
        })
        .collect()
}

/// The empty cell after the windows.
pub fn empty_cell(ui: &egui::Ui, cell: egui::Rect) {
    let p = crate::theme::p();
    let r = cell.shrink(1.0);
    ui.painter().rect_filled(r, egui::CornerRadius::ZERO, p.bg);
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        "drag a signal here for another window",
        egui::FontId::proportional(13.0),
        p.dim,
    );
}

/// The cross in a window's corner. Returns whether it was clicked.
pub fn close_button(ui: &egui::Ui, id: egui::Id, window: egui::Rect) -> bool {
    let r = egui::Rect::from_min_size(
        window.right_top() + egui::vec2(-19.0, 4.0),
        egui::vec2(16.0, 16.0),
    );
    let resp = ui
        .interact(r, id, egui::Sense::click())
        .on_hover_text("Close this window (its signals move to the next one)");
    let p = crate::theme::p();
    if resp.hovered() {
        ui.painter()
            .rect_filled(r, egui::CornerRadius::same(3), p.selected);
    }
    let c = r.center();
    for d in [egui::vec2(3.5, 3.5), egui::vec2(3.5, -3.5)] {
        ui.painter()
            .line_segment([c - d, c + d], egui::Stroke::new(1.5_f32, p.dim));
    }
    resp.clicked()
}

/// What the mouse does at the lower edge of a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    /// Dragged this far from where the edge is drawn.
    Moved(f32),
    /// Double-clicked: back to equal heights.
    Reset,
}

/// The lower edge of `row`, which can be dragged.
pub fn edge(
    ui: &egui::Ui,
    id: egui::Id,
    row: egui::Rect,
    clip: egui::Rect,
) -> Option<Edge> {
    let y = row.bottom();
    let strip = egui::Rect::from_x_y_ranges(row.x_range(), y - 3.0..=y + 3.0)
        .intersect(clip);
    if !strip.is_positive() {
        return None;
    }
    let resp = ui
        .interact(strip, id, egui::Sense::click_and_drag())
        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
    if resp.hovered() || resp.dragged() {
        ui.painter().with_clip_rect(clip).hline(
            row.x_range(),
            y,
            egui::Stroke::new(2.0_f32, crate::theme::p().cursor_b),
        );
    }
    if resp.double_clicked() {
        return Some(Edge::Reset);
    }
    let pos = resp.interact_pointer_pos().filter(|_| resp.dragged())?;
    Some(Edge::Moved(pos.y - y))
}

/// The narrowest name column.
pub const MIN_NAMES: f32 = 70.0;

/// What the mouse does with the line between the names and the plot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Divider {
    /// Dragged: the names get this wide.
    Width(f32),
    /// Let go after a drag.
    Done,
    /// Double-clicked: as wide as the names need.
    Fit,
}

/// The line right of the names (`width` wide) in `area`, which can be
/// dragged.
pub fn divider(
    ui: &egui::Ui,
    id: egui::Id,
    area: egui::Rect,
    width: f32,
) -> Option<Divider> {
    let x = area.left() + width;
    let strip = egui::Rect::from_x_y_ranges(x - 4.0..=x + 4.0, area.y_range());
    let resp = ui
        .interact(strip, id, egui::Sense::click_and_drag())
        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
    let p = crate::theme::p();
    let line = if resp.hovered() || resp.dragged() {
        egui::Stroke::new(2.0_f32, p.cursor_b)
    } else {
        egui::Stroke::new(1.0_f32, p.grid)
    };
    ui.painter()
        .with_clip_rect(area)
        .vline(x, area.y_range(), line);
    if resp.double_clicked() {
        return Some(Divider::Fit);
    }
    if resp.drag_stopped() {
        return Some(Divider::Done);
    }
    let pos = resp.interact_pointer_pos().filter(|_| resp.dragged())?;
    Some(Divider::Width((pos.x - area.left()).max(MIN_NAMES)))
}

/// Move the edge between two rows of heights `a` and `b` by `d`: their new
/// relative sizes, with the same sum. Neither gets lower than `min`.
pub fn resize(
    (a, size_a, min_a): (f32, f32, f32),
    (b, size_b, min_b): (f32, f32, f32),
    d: f32,
) -> (f32, f32) {
    let sum = size_a + size_b;
    let low = min_a.min(a);
    let high = (a + b - min_b.min(b)).max(low);
    let f = (a + d).clamp(low, high) / (a + b).max(1.0);
    (sum * f, sum * (1.0 - f))
}

#[cfg(test)]
mod tile_tests {
    use super::*;

    #[test]
    fn tiles_cover_the_area() {
        let area = egui::Rect::from_min_size(
            egui::pos2(10.0, 20.0),
            egui::vec2(600.0, 400.0),
        );
        for (n, cols, rows) in [
            (1, 1, 1),
            (2, 2, 1),
            (3, 2, 2),
            (4, 2, 2),
            (7, 2, 4),
            (8, 2, 4),
        ] {
            let t = tiles(area, n);
            assert_eq!(t.len(), cols * rows);
            for r in &t {
                assert_eq!(r.width(), 600.0 / cols as f32, "{n}");
                assert_eq!(r.height(), 400.0 / rows as f32, "{n}");
            }
        }
        assert_eq!(tiles(area, 2)[1].min, egui::pos2(310.0, 20.0));
        assert_eq!(tiles(area, 3)[2].min, egui::pos2(10.0, 220.0));
    }

    #[test]
    fn resizing_keeps_the_sum_and_the_minimum() {
        let row = (100.0, 1.0, 40.0);
        assert_eq!(resize(row, row, 50.0), (1.5, 0.5));
        for (d, a) in [(500.0, 1.6), (-500.0, 0.4)] {
            let (x, y) = resize(row, row, d);
            assert!((x - a).abs() < 1e-3 && (x + y - 2.0).abs() < 1e-3);
        }
    }
}
