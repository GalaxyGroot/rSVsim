//! What is drawn of a long signal, kept while neither the signal nor the view
//! changes: a frame then costs the same for a thousand samples and for
//! millions.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::Hash,
    rc::Rc,
};

use eframe::egui::{Pos2, Rect};
use rsvsim_wave::{
    Changes, Sig, Val, Zs,
    peaks::Peaks,
    plot::{curve, extent, segments},
};

use crate::model::View;

/// Shorter signals are drawn from their samples.
const LONG: usize = 4000;

/// One drawn piece of a digital signal or bus.
pub enum Run {
    /// Changes too close to tell apart, from x to x.
    Dense(f32, f32),
    Value(f32, f32, Option<Val>),
}

/// The signal (its columns, how many changes, lines or steps) and the times.
type Of = ([usize; 3], usize, bool, (Zs, Zs));
/// The view and the place on the screen, as bits.
type Place = ([u64; 2], [u32; 4]);

struct Kept<V> {
    value: Rc<V>,
    /// Keeps the columns in memory: others cannot take their address.
    _of: Changes,
    /// The last frame that drew it.
    frame: u64,
}

struct Store<K, V>(RefCell<HashMap<K, Kept<V>>>);

impl<K, V> Default for Store<K, V> {
    fn default() -> Self {
        Store(RefCell::default())
    }
}

impl<K: Eq + Hash, V> Store<K, V> {
    fn get(
        &self,
        frame: u64,
        of: &Changes,
        key: K,
        make: impl FnOnce() -> V,
    ) -> Rc<V> {
        if let Some(k) = self.0.borrow_mut().get_mut(&key) {
            k.frame = frame;
            return k.value.clone();
        }
        let value = Rc::new(make());
        let kept = Kept {
            value: value.clone(),
            _of: of.clone(),
            frame,
        };
        self.0.borrow_mut().insert(key, kept);
        value
    }

    fn free(&self, frame: u64) {
        self.0.borrow_mut().retain(|_, k| k.frame + 2 >= frame);
    }
}

#[derive(Default)]
pub struct Reduced {
    frame: Cell<u64>,
    peaks: Store<Of, Option<Peaks>>,
    extents: Store<Of, Option<(f64, f64)>>,
    lines: Store<(Of, Place, [u64; 2]), Vec<Pos2>>,
    runs: Store<(Of, Place, u32), Vec<Run>>,
}

fn of(sig: &Sig, range: (Zs, Zs)) -> Of {
    (sig.changes.id(), sig.changes.len(), sig.linear, range)
}

fn place(v: View, r: Rect, top: f32, bot: f32) -> Place {
    (
        [v.from.to_bits(), v.to.to_bits()],
        [r.left(), r.width(), top, bot].map(f32::to_bits),
    )
}

fn is_long(sig: &Sig, (from, to): (Zs, Zs)) -> bool {
    sig.changes.len() >= LONG
        && sig.changes.partition_point(|t| t <= to)
            - sig.changes.partition_point(|t| t <= from)
            >= LONG
}

impl Reduced {
    /// A new frame: forget what the last ones did not draw.
    pub fn next_frame(&self) {
        let now = self.frame.get() + 1;
        self.frame.set(now);
        self.peaks.free(now);
        self.extents.free(now);
        self.lines.free(now);
        self.runs.free(now);
    }

    fn peaks(&self, sig: &Sig) -> Rc<Option<Peaks>> {
        let make = || Peaks::new(sig);
        self.peaks
            .get(self.frame.get(), &sig.changes, of(sig, (0, 0)), make)
    }

    /// The lowest and highest value of an analog curve.
    pub fn extent(&self, sig: &Sig, range: (Zs, Zs)) -> Option<(f64, f64)> {
        let (from, to) = range;
        if !is_long(sig, range) {
            return extent(curve(sig, from, to));
        }
        let make = || match self.peaks(sig).as_ref() {
            Some(p) => Some(p.extent(sig, from, to)),
            None => extent(curve(sig, from, to)),
        };
        *self
            .extents
            .get(self.frame.get(), &sig.changes, of(sig, range), make)
    }

    /// An analog curve in `r`, `y` from `scale` (its lowest and highest
    /// value) between `top` and `bot`.
    #[allow(clippy::too_many_arguments)]
    pub fn line(
        &self,
        sig: &Sig,
        range: (Zs, Zs),
        view: View,
        r: Rect,
        (top, bot): (f32, f32),
        scale: (f64, f64),
        y: impl Fn(f64) -> f32,
    ) -> Vec<Pos2> {
        let (from, to) = range;
        let x = |t: Zs| view.t_to_x(t as f64, r.left(), r.width());
        let all = || {
            let pts = curve(sig, from, to);
            crate::app::thin(pts.map(|(t, v)| Pos2::new(x(t), y(v))))
        };
        if !is_long(sig, range) {
            return all();
        }
        let key = (
            of(sig, range),
            place(view, r, top, bot),
            [scale.0.to_bits(), scale.1.to_bits()],
        );
        let make = || match self.peaks(sig).as_ref() {
            Some(p) => {
                let pts = p.line(sig, range, x, &y);
                pts.into_iter().map(Pos2::from).collect()
            }
            None => all(),
        };
        self.lines
            .get(self.frame.get(), &sig.changes, key, make)
            .to_vec()
    }

    /// A digital signal or bus in `r`; changes less than `least` points
    /// apart are joined.
    pub fn runs(
        &self,
        sig: &Sig,
        range: (Zs, Zs),
        view: View,
        r: Rect,
        least: f32,
    ) -> Rc<Vec<Run>> {
        let make = || runs(sig, range, view, r, least);
        if !is_long(sig, range) {
            return Rc::new(make());
        }
        let key = (of(sig, range), place(view, r, 0.0, 0.0), least.to_bits());
        self.runs.get(self.frame.get(), &sig.changes, key, make)
    }
}

fn runs(
    sig: &Sig,
    (from, to): (Zs, Zs),
    view: View,
    r: Rect,
    least: f32,
) -> Vec<Run> {
    let x_of = |t: Zs| {
        view.t_to_x(t as f64, r.left(), r.width())
            .clamp(r.left(), r.right())
    };
    let mut out = Vec::new();
    for (t0, t1, v) in segments(sig, from, to) {
        let (x0, x1) = (x_of(t0), x_of(t1));
        if x1 - x0 >= least {
            out.push(Run::Value(x0, x1, v));
        } else if let Some(Run::Dense(_, b)) = out.last_mut() {
            *b = x1;
        } else {
            out.push(Run::Dense(x0, x1));
        }
    }
    out
}
