//! The overview in the toolbar: one signal over the whole run or sweep, with
//! the visible part framed. Dragging an edge of the frame changes one end of
//! the range, dragging the frame moves it.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind,
};
use rsvsim_wave::plot::{self, Style};
use rsvsim_wave::xy::Curve;

use crate::model::{Model, View};
use crate::theme::p;

/// Narrower than this there is no overview.
pub const MIN_W: f32 = 100.0;
pub const MAX_W: f32 = 360.0;
/// How near an edge of the frame the mouse takes it.
const REACH: f32 = 6.0;

/// What the pressed mouse holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    From,
    To,
    /// The frame, held this long after its start.
    Frame(f64),
}

/// What the drawn curve depends on.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    name: String,
    data: usize,
    len: usize,
    from: f64,
    to: f64,
    width: u32,
}

#[derive(Default)]
pub struct Overview {
    grip: Option<Grip>,
    /// The curves, kept until the signal or the size changes: x in points
    /// from the left, y from 0 (lowest value) to 1.
    curves: Option<(Key, Vec<Vec<Pos2>>)>,
}

/// The x axis: time, or a sweep's axis (log10 of the frequency).
pub struct Axis {
    pub full: (f64, f64),
    /// The visible part.
    pub view: (f64, f64),
    pub cursors: [Option<f64>; 2],
}

/// Where the overview goes in what is left of a toolbar's row, at the right.
pub fn place(ui: &egui::Ui) -> Option<Rect> {
    let room = ui.available_rect_before_wrap();
    let w = (room.width() - 8.0).min(MAX_W);
    let right = room.right() - 4.0;
    (w >= MIN_W).then(|| {
        Rect::from_x_y_ranges(right - w..=right, ui.min_rect().y_range())
    })
}

/// Curves in axis units as they are kept: one height for all of them.
fn scaled(
    curves: &[Vec<(f64, f64)>],
    full: (f64, f64),
    w: f32,
) -> Vec<Vec<Pos2>> {
    let ok = |q: &&(f64, f64)| q.0.is_finite() && q.1.is_finite();
    let (lo, hi) = curves
        .iter()
        .flatten()
        .filter(ok)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (_, v)| {
            (a.min(*v), b.max(*v))
        });
    curves
        .iter()
        .map(|c| {
            let pts = c.iter().filter(ok).map(|(x, v)| {
                // a constant goes through the middle
                let y = if hi > lo { (v - lo) / (hi - lo) } else { 0.5 };
                let x = (x - full.0) / (full.1 - full.0);
                Pos2::new(x as f32 * w, y as f32)
            });
            crate::app::thin(pts.collect())
        })
        .collect()
}

/// What is taken at `x` when the frame is `x0..x1`; nothing beside it.
fn grip_at(x: f32, x0: f32, x1: f32) -> Option<Grip> {
    // a small frame keeps its middle for moving it
    let inner = ((x1 - x0) / 3.0).min(REACH);
    if (x0 - REACH..=x0 + inner).contains(&x) {
        Some(Grip::From)
    } else if (x1 - inner..=x1 + REACH).contains(&x) {
        Some(Grip::To)
    } else if (x0..=x1).contains(&x) {
        Some(Grip::Frame(0.0))
    } else {
        None
    }
}

impl Overview {
    /// The time view's.
    pub fn show(&mut self, ui: &egui::Ui, rect: Rect, m: &mut Model) {
        let full = m.fit();
        let color = self.time_curve(m, full, rect.width());
        let axis = Axis {
            full: (full.from, full.to),
            view: (m.view.from, m.view.to),
            cursors: [m.cursor_a, m.cursor_b].map(|c| c.map(|t| t as f64)),
        };
        let shown = axis.view;
        let (from, to) = self.frame(ui, rect, axis, &|_| color);
        if (from, to) != shown {
            m.view = View { from, to };
        }
    }

    /// A DC/AC plot's: the curves of signal `name`, `x` giving a value's
    /// place on the axis. Returns the range to show.
    pub fn show_sweep(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        name: &str,
        curves: &[Curve],
        x: &dyn Fn(f64) -> f64,
        axis: Axis,
    ) -> (f64, f64) {
        let first = curves.first().map(|c| &c.points);
        let key = Key {
            name: name.to_string(),
            data: first.map_or(0, |c| c.as_ptr() as usize),
            len: first.map_or(0, Vec::len),
            from: axis.full.0,
            to: axis.full.1,
            width: rect.width() as u32,
        };
        if self.curves.as_ref().is_none_or(|(k, _)| *k != key) {
            let curves: Vec<Vec<(f64, f64)>> = curves
                .iter()
                .map(|c| c.points.iter().map(|q| (x(q.0), q.1)).collect())
                .collect();
            let c = scaled(&curves, axis.full, rect.width());
            self.curves = Some((key, c));
        }
        self.frame(ui, rect, axis, &|i| p().curves[i % p().curves.len()])
    }

    /// The curves with the frame, which the mouse changes; returns the range
    /// it chooses. `color`: of each curve.
    fn frame(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        axis: Axis,
        color: &dyn Fn(usize) -> Color32,
    ) -> (f64, f64) {
        let Axis {
            full,
            mut view,
            cursors,
        } = axis;
        let span = full.1 - full.0;
        let resp = ui.interact(
            rect,
            ui.id().with("overview"),
            Sense::click_and_drag(),
        );
        let w = rect.width();
        let x_of = |t: f64| {
            let f = ((t - full.0) / span).clamp(0.0, 1.0);
            rect.left() + f as f32 * w
        };
        let t_of = |x: f32| {
            let f = ((x - rect.left()) / w).clamp(0.0, 1.0);
            full.0 + f64::from(f) * span
        };
        let (pressed, down) = ui
            .input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
        let pos = resp.interact_pointer_pos();
        if !down {
            self.grip = None;
        }
        if resp.double_clicked() {
            view = full;
            self.grip = None;
        } else if let Some(pos) = pos.filter(|_| down) {
            let v = view;
            let shown = v.1 - v.0;
            let t = t_of(pos.x);
            if pressed {
                self.grip = Some(match grip_at(pos.x, x_of(v.0), x_of(v.1)) {
                    Some(Grip::Frame(_)) => Grip::Frame(t - v.0),
                    Some(g) => g,
                    // beside the frame: it comes to the mouse
                    None => Grip::Frame(shown / 2.0),
                });
            }
            // the edges stay two points apart
            let least = (span * 2.0 / f64::from(w)).min(shown);
            match self.grip {
                Some(Grip::From) => view.0 = t.min(v.1 - least),
                Some(Grip::To) => view.1 = t.max(v.0 + least),
                Some(Grip::Frame(held)) => {
                    let a = (t - held).min(full.1 - shown).max(full.0);
                    view = (a, a + shown);
                }
                None => {}
            }
        }

        let (x0, x1) = (x_of(view.0), x_of(view.1));
        let x1 = x1.max(x0 + 2.0).min(rect.right());
        let x0 = x0.min(x1 - 2.0);
        let hover = resp.hover_pos().and_then(|h| grip_at(h.x, x0, x1));
        let icon = match self.grip.or(hover) {
            Some(Grip::From | Grip::To) => CursorIcon::ResizeHorizontal,
            Some(Grip::Frame(_)) if self.grip.is_some() => CursorIcon::Grabbing,
            Some(Grip::Frame(_)) => CursorIcon::Grab,
            None => CursorIcon::PointingHand,
        };
        let resp = resp.on_hover_and_drag_cursor(icon);

        let painter = ui.painter_at(rect.expand(1.0));
        painter.rect_filled(rect, CornerRadius::ZERO, p().ruler);
        let frame = Rect::from_x_y_ranges(x0..=x1, rect.y_range());
        painter.rect_filled(frame, CornerRadius::ZERO, p().bg);
        for (i, pts) in self.curves.iter().flat_map(|c| &c.1).enumerate() {
            let (top, high) = (rect.top() + 3.0, rect.height() - 6.0);
            let at = |q: &Pos2| {
                Pos2::new(rect.left() + q.x, top + (1.0 - q.y) * high)
            };
            painter.add(Shape::line(
                pts.iter().map(at).collect(),
                Stroke::new(1.0_f32, color(i)),
            ));
        }
        for (cursor, c) in cursors.into_iter().zip([p().cursor_a, p().cursor_b])
        {
            if let Some(t) = cursor {
                painter.vline(x_of(t), rect.y_range(), Stroke::new(1.0_f32, c));
            }
        }
        painter.rect_stroke(
            rect,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, p().grid),
            StrokeKind::Inside,
        );
        let ink = p().cursor_b;
        painter.rect_stroke(
            frame,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, ink),
            StrokeKind::Inside,
        );
        for x in [x0 + 1.5, x1 - 1.5] {
            painter.vline(x, rect.y_range(), Stroke::new(3.0_f32, ink));
        }
        if !down {
            resp.on_hover_text(
                "The whole range. Drag the edges of the frame to choose the \
                 part you see, or the frame to move it; double-click shows \
                 everything",
            );
        }
        view
    }

    /// Of the framed window: the selected signal's curve, else the first analog one's, else the
    /// first lane's. Returns its colour.
    fn time_curve(&mut self, m: &Model, full: View, w: f32) -> Color32 {
        self.time_points(m, full, w).unwrap_or_else(|| {
            self.curves = None;
            p().dim
        })
    }

    fn time_points(
        &mut self,
        m: &Model,
        full: View,
        w: f32,
    ) -> Option<Color32> {
        let has = |i: &usize| {
            m.lanes.get(*i).is_some_and(|l| {
                l.window == m.active && m.sigs.contains_key(&l.name)
            })
        };
        let i = m
            .selected
            .filter(has)
            .or_else(|| {
                (0..m.lanes.len())
                    .find(|i| has(i) && m.style(*i) == Style::Analog)
            })
            .or_else(|| (0..m.lanes.len()).find(has))?;
        let lane = &m.lanes[i];
        let sig = m.sigs.get(&lane.name)?;
        let key = Key {
            name: lane.name.clone(),
            data: sig.changes.as_ptr() as usize,
            len: sig.changes.len(),
            from: full.from,
            to: full.to,
            width: w as u32,
        };
        if self.curves.as_ref().is_none_or(|(k, _)| *k != key) {
            let pts = plot::curve(sig, full.from as u128, full.to as u128)
                .into_iter()
                .map(|(t, v)| (t as f64, v))
                .collect();
            let c = scaled(&[pts], (full.from, full.to), w);
            self.curves = Some((key, c));
        }
        Some(crate::app::curve_color(lane.color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_is_taken_at_its_edges_or_inside() {
        assert_eq!(grip_at(98.0, 100.0, 200.0), Some(Grip::From));
        assert_eq!(grip_at(203.0, 100.0, 200.0), Some(Grip::To));
        assert_eq!(grip_at(150.0, 100.0, 200.0), Some(Grip::Frame(0.0)));
        assert_eq!(grip_at(50.0, 100.0, 200.0), None);
        // a frame of a few points can still be moved and resized
        assert_eq!(grip_at(103.0, 100.0, 106.0), Some(Grip::Frame(0.0)));
        assert_eq!(grip_at(97.0, 100.0, 106.0), Some(Grip::From));
        assert_eq!(grip_at(109.0, 100.0, 106.0), Some(Grip::To));
    }
}
