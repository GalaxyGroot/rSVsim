//! The overview in the toolbar: one signal over the whole run, with the
//! visible part framed. Dragging an edge of the frame changes one end of the
//! time range, dragging the frame moves it.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind,
};
use rsvsim_wave::plot::{self, Style};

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
    /// The curve, kept until the signal or the size changes: x in points
    /// from the left, y from 0 (lowest value) to 1.
    curve: Option<(Key, Vec<Pos2>)>,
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
    pub fn show(&mut self, ui: &egui::Ui, rect: Rect, m: &mut Model) {
        let full = m.fit();
        let end = m.end;
        let resp = ui.interact(
            rect,
            ui.id().with("overview"),
            Sense::click_and_drag(),
        );
        let w = rect.width();
        let x_of = |t: f64| {
            full.t_to_x(t, rect.left(), w)
                .clamp(rect.left(), rect.right())
        };
        let t_of = |x: f32| {
            full.x_to_t(x.clamp(rect.left(), rect.right()), rect.left(), w)
        };
        let (pressed, down) = ui
            .input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
        let pos = resp.interact_pointer_pos();
        if !down {
            self.grip = None;
        }
        if resp.double_clicked() {
            m.view = full;
            self.grip = None;
        } else if let Some(pos) = pos.filter(|_| down) {
            let v = m.view;
            let t = t_of(pos.x);
            if pressed {
                self.grip =
                    Some(match grip_at(pos.x, x_of(v.from), x_of(v.to)) {
                        Some(Grip::Frame(_)) => Grip::Frame(t - v.from),
                        Some(g) => g,
                        // beside the frame: it comes to the mouse
                        None => Grip::Frame(v.span() / 2.0),
                    });
            }
            // the edges stay two points apart
            let least = (full.span() * 2.0 / f64::from(w)).min(v.span());
            match self.grip {
                Some(Grip::From) => {
                    m.view.show(t.min(v.to - least), v.to, end);
                }
                Some(Grip::To) => {
                    m.view.show(v.from, t.max(v.from + least), end);
                }
                Some(Grip::Frame(held)) => {
                    let a = (t - held).min(full.to - v.span()).max(full.from);
                    m.view = View {
                        from: a,
                        to: a + v.span(),
                    };
                }
                None => {}
            }
        }

        let (x0, x1) = (x_of(m.view.from), x_of(m.view.to));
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
        if let Some((pts, color)) = self.points(m, full, w) {
            let (top, high) = (rect.top() + 3.0, rect.height() - 6.0);
            let at = |q: &Pos2| {
                Pos2::new(rect.left() + q.x, top + (1.0 - q.y) * high)
            };
            painter.add(Shape::line(
                pts.iter().map(at).collect(),
                Stroke::new(1.0_f32, color),
            ));
        }
        for (cursor, c) in
            [(m.cursor_a, p().cursor_a), (m.cursor_b, p().cursor_b)]
        {
            if let Some(t) = cursor {
                painter.vline(
                    x_of(t as f64),
                    rect.y_range(),
                    Stroke::new(1.0_f32, c),
                );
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
                "The whole run. Drag the edges of the frame to choose the \
                 part you see, or the frame to move it; double-click shows \
                 everything",
            );
        }
    }

    /// The selected signal's curve, else the first analog one's, else the
    /// first lane's.
    fn points(
        &mut self,
        m: &Model,
        full: View,
        w: f32,
    ) -> Option<(&[Pos2], Color32)> {
        let has = |i: &usize| {
            m.lanes
                .get(*i)
                .is_some_and(|l| m.sigs.contains_key(&l.name))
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
        if self.curve.as_ref().is_none_or(|(k, _)| *k != key) {
            let pts = plot::curve(sig, full.from as u128, full.to as u128);
            let (lo, hi) =
                pts.iter().filter(|(_, v)| v.is_finite()).fold(
                    (f64::INFINITY, f64::NEG_INFINITY),
                    |(a, b), (_, v)| (a.min(*v), b.max(*v)),
                );
            let pts = pts
                .iter()
                .filter(|(_, v)| v.is_finite())
                .map(|(t, v)| {
                    // a constant goes through the middle
                    let y = if hi > lo { (v - lo) / (hi - lo) } else { 0.5 };
                    Pos2::new(full.t_to_x(*t as f64, 0.0, w), y as f32)
                })
                .collect();
            self.curve = Some((key, crate::app::thin(pts)));
        }
        let (_, pts) = self.curve.as_ref()?;
        Some((pts, crate::app::curve_color(lane.color)))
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
