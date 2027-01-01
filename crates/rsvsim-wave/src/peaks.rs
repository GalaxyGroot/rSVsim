//! The lowest and highest value of every 32 samples of a signal, of every
//! 1024, and so on: a curve of millions of points is drawn, and its range is
//! found, without looking at each of them.

use std::{ops::Range, sync::Arc};

use crate::{Sig, Zs, plot::value_at};

/// Samples in the smallest block, and blocks in the next larger one.
const BLOCK: usize = 32;

pub struct Peaks {
    values: Arc<Vec<f64>>,
    /// The lowest and highest value of each block, the smallest blocks first.
    levels: Vec<Vec<(f64, f64)>>,
}

/// A point on the screen with its number in the curve.
type Spot = (usize, [f32; 2]);

impl Peaks {
    /// None for a signal that has steps, gaps, or two values at one time.
    pub fn new(sig: &Sig) -> Option<Peaks> {
        let values = sig.changes.numbers().filter(|_| sig.linear)?;
        let later = sig.changes.times().skip(1);
        if values.iter().any(|v| !v.is_finite())
            || sig.changes.times().zip(later).any(|(a, b)| a >= b)
        {
            return None;
        }
        let mut level: Vec<(f64, f64)> = values
            .chunks(BLOCK)
            .map(|c| span(c.iter().map(|v| (*v, *v))))
            .collect();
        let mut levels = Vec::new();
        while level.len() > BLOCK {
            let next = level
                .chunks(BLOCK)
                .map(|c| span(c.iter().copied()))
                .collect();
            levels.push(std::mem::replace(&mut level, next));
        }
        levels.push(level);
        Some(Peaks {
            values: values.clone(),
            levels,
        })
    }

    /// The lowest and highest value of block `i`; level 0 is the samples.
    fn block(&self, level: usize, i: usize) -> (f64, f64) {
        match level.checked_sub(1) {
            None => (self.values[i], self.values[i]),
            Some(k) => self.levels[k][i],
        }
    }

    /// Calls `f` with the largest blocks that make up `r`, in order, until it
    /// returns true.
    fn visit(&self, r: &Range<usize>, f: &mut dyn FnMut(usize, usize) -> bool) {
        let top = self.levels.len();
        let size = BLOCK.pow(top as u32);
        for i in r.start / size..r.end.div_ceil(size) {
            if self.visit_block(top, i, r, f) {
                return;
            }
        }
    }

    fn visit_block(
        &self,
        level: usize,
        i: usize,
        r: &Range<usize>,
        f: &mut dyn FnMut(usize, usize) -> bool,
    ) -> bool {
        let size = BLOCK.pow(level as u32);
        let (a, b) = (i * size, ((i + 1) * size).min(self.values.len()));
        if b <= r.start || a >= r.end {
            return false;
        }
        if r.start <= a && b <= r.end {
            return f(level, i);
        }
        let part = size / BLOCK;
        let from = r.start.max(a) / part;
        let to = r.end.min(b).div_ceil(part);
        (from..to).any(|k| self.visit_block(level - 1, k, r, f))
    }

    fn range(&self, r: &Range<usize>) -> (f64, f64) {
        let mut all = (f64::INFINITY, f64::NEG_INFINITY);
        self.visit(r, &mut |level, i| {
            let (lo, hi) = self.block(level, i);
            all = (all.0.min(lo), all.1.max(hi));
            false
        });
        all
    }

    /// The first sample in `r` whose block passes `hit`.
    fn first(
        &self,
        r: &Range<usize>,
        hit: &dyn Fn((f64, f64)) -> bool,
    ) -> Option<usize> {
        let mut found = None;
        self.visit(r, &mut |mut level, mut i| {
            if !hit(self.block(level, i)) {
                return false;
            }
            while level > 0 {
                level -= 1;
                i = (i * BLOCK..(i + 1) * BLOCK)
                    .find(|k| hit(self.block(level, *k)))
                    .unwrap_or(i * BLOCK);
            }
            found = Some(i);
            true
        });
        found
    }

    /// Which samples [`curve`](crate::plot::curve) goes through between its
    /// two ends.
    fn inside(&self, sig: &Sig, from: Zs, to: Zs) -> Range<usize> {
        let a = sig.changes.partition_point(|t| t <= from);
        a..sig.changes.partition_point(|t| t < to).max(a)
    }

    /// The lowest and highest point of `curve(sig, from, to)`.
    pub fn extent(&self, sig: &Sig, from: Zs, to: Zs) -> (f64, f64) {
        let ends = [from, to].into_iter().filter_map(|t| value_at(sig, t));
        let (lo, hi) = self.range(&self.inside(sig, from, to));
        ends.fold((lo, hi), |(lo, hi), v| (lo.min(v), hi.max(v)))
    }

    /// `curve(sig, from, to)` on the screen, as
    /// [`by_column`](crate::plot::by_column) reduces it: the first, lowest,
    /// highest and last point of each pixel column. `x` and `y` must not turn
    /// back.
    pub fn line(
        &self,
        sig: &Sig,
        (from, to): (Zs, Zs),
        x: impl Fn(Zs) -> f32,
        y: impl Fn(f64) -> f32,
    ) -> Vec<[f32; 2]> {
        let r = self.inside(sig, from, to);
        let time = |i: usize| sig.changes.time(i).unwrap_or(to);
        let at = |i: usize| (i + 1, [x(time(i)), y(self.values[i])]);
        let mut out = Columns::default();
        if r.start > 0
            && let Some(v) = value_at(sig, from)
        {
            out.add([(0, [x(from), y(v)]); 4]);
        }
        let mut i = r.start;
        while i < r.end {
            // the samples in the column of sample `i`
            let col = x(time(i)).floor();
            let same = |k: usize| x(time(k)).floor() == col;
            let mut step = 1;
            while i + step < r.end && same(i + step) {
                step *= 2;
            }
            let (mut lo, mut hi) = (i + step / 2, (i + step).min(r.end));
            while lo + 1 < hi {
                let mid = lo + (hi - lo) / 2;
                if same(mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let run = i..hi;
            // values that fall on the same height count as equal
            let (a, b) = self.range(&run);
            let (top, low) = (y(a).min(y(b)), y(a).max(y(b)));
            let least = self.first(&run, &|(a, b)| y(a).min(y(b)) <= top);
            let most = self.first(&run, &|(a, b)| y(a).max(y(b)) >= low);
            out.add([
                at(i),
                at(least.unwrap_or(i)),
                at(most.unwrap_or(i)),
                at(hi - 1),
            ]);
            i = hi;
        }
        if let Some(v) = value_at(sig, to) {
            out.add([(usize::MAX, [x(to), y(v)]); 4]);
        }
        out.finish()
    }
}

fn span(blocks: impl Iterator<Item = (f64, f64)>) -> (f64, f64) {
    blocks.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (a, b)| {
        (lo.min(a), hi.max(b))
    })
}

/// Joins runs of points that share a pixel column.
#[derive(Default)]
struct Columns {
    out: Vec<[f32; 2]>,
    now: Option<[Spot; 4]>,
}

impl Columns {
    /// The first, lowest, highest and last point of a run.
    fn add(&mut self, run: [Spot; 4]) {
        let col = |s: &Spot| s.1[0].floor();
        match &mut self.now {
            Some([first, lo, hi, last]) if col(first) == col(&run[0]) => {
                if run[1].1[1] < lo.1[1] {
                    *lo = run[1];
                }
                if run[2].1[1] > hi.1[1] {
                    *hi = run[2];
                }
                *last = run[3];
            }
            _ => {
                self.flush();
                self.now = Some(run);
            }
        }
    }

    fn flush(&mut self) {
        if let Some([first, lo, hi, last]) = self.now.take() {
            // in the order they come: going back would thicken the line
            let (a, b) = if lo.0 <= hi.0 { (lo, hi) } else { (hi, lo) };
            self.out.extend([first.1, a.1, b.1, last.1]);
        }
    }

    fn finish(mut self) -> Vec<[f32; 2]> {
        self.flush();
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plot::{apart, by_column, curve, extent};

    /// The way without blocks.
    fn slow(
        sig: &Sig,
        from: Zs,
        to: Zs,
        x: impl Fn(Zs) -> f32,
        y: impl Fn(f64) -> f32,
    ) -> Vec<[f32; 2]> {
        by_column(
            curve(sig, from, to).map(|(t, v)| [x(t), y(v)]),
            1,
            |p| (f64::from(p[0]), f64::from(p[1])),
            |[first, lo, hi, last]| {
                let (a, b) = if lo.0 <= hi.0 { (lo, hi) } else { (hi, lo) };
                [first.1, a.1, b.1, last.1]
            },
        )
    }

    fn signal(n: usize, seed: u64) -> Sig {
        let (mut r, mut t) = (seed, 1000);
        let changes = (0..n)
            .map(|i| {
                r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695);
                t += u128::from(r >> 60) + 1;
                // many equal values, and a slow wave
                let v = ((r >> 40) % 9) as f64 + (i as f64 / 300.0).sin() * 4.0;
                let v = if i % 3 == 0 { v.round() } else { v };
                (t, crate::Val::Real(v))
            })
            .collect::<Vec<_>>();
        Sig {
            name: "a".into(),
            changes: changes.into(),
            linear: true,
        }
    }

    #[test]
    fn blocks_give_the_same_curve_as_every_sample() {
        for (n, seed) in [(1, 1), (31, 2), (33, 3), (1025, 4), (40_000, 5)] {
            let sig = signal(n, seed);
            let p = Peaks::new(&sig).unwrap();
            let end = sig.changes.last().unwrap().0;
            let mid = sig.changes.time(n / 2).unwrap();
            let spans = [
                (0, end),
                (0, end + 500),
                (1000, mid),
                (mid, end),
                (mid, mid + 777),
                (end / 3, end / 2),
                (0, 1001),
                (mid + 3, mid + 4),
            ];
            for (from, to) in spans.into_iter().filter(|(a, b)| a < b) {
                let (lo, hi) = p.extent(&sig, from, to);
                // (nothing is drawn of a signal that starts at `to`)
                let Some(want) = extent(curve(&sig, from, to)) else {
                    continue;
                };
                assert_eq!((lo, hi), want, "{n} {from} {to}");
                let (lo, hi) = apart(want);
                for width in [3.0, 90.0, 1400.0] {
                    let x = |t: Zs| {
                        let f = (t as f64 - from as f64) / (to - from) as f64;
                        60.0 + f as f32 * width
                    };
                    let y =
                        |v: f64| 300.0 - ((v - lo) / (hi - lo)) as f32 * 41.0;
                    let fast = p.line(&sig, (from, to), x, y);
                    assert!(
                        fast == slow(&sig, from, to, x, y),
                        "{n} {from} {to} {width}"
                    );
                }
            }
        }
    }

    #[test]
    fn steps_and_gaps_have_no_blocks() {
        let mut s = signal(50, 1);
        s.linear = false;
        assert!(Peaks::new(&s).is_none());
        let twice =
            vec![(5, crate::Val::Real(1.0)), (5, crate::Val::Real(2.0))];
        s.changes = twice.into();
        s.linear = true;
        assert!(Peaks::new(&s).is_none());
        s.changes = vec![(5, crate::Val::Real(f64::NAN))].into();
        assert!(Peaks::new(&s).is_none());
    }
}
