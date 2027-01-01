//! How a signal's values are kept: a column of times and a column of values
//! instead of a list of both, so that a file takes about as much memory as
//! it takes on disk. Copies of a signal share the columns.

use std::{fmt, sync::Arc};

use crate::{Val, Zs};

/// Bits, most significant first: `0`, `1`, `x`, `z`, ...
#[derive(Clone, PartialEq, Eq)]
pub struct Bits(Repr);

/// A value has one form only, so equal ones are equal here too.
#[derive(Clone, PartialEq, Eq)]
enum Repr {
    /// 1 to 64 bits that are all 0 or 1.
    Number {
        width: u8,
        value: u64,
    },
    Text(Arc<str>),
}

impl Bits {
    /// How many bits it has.
    pub fn len(&self) -> usize {
        match &self.0 {
            Repr::Number { width, .. } => usize::from(*width),
            Repr::Text(s) => s.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value, when it has only 0/1 bits and fits.
    pub fn as_u128(&self) -> Option<u128> {
        match &self.0 {
            Repr::Number { value, .. } => Some(u128::from(*value)),
            Repr::Text(s) if !s.is_empty() && s.len() <= 128 => {
                u128::from_str_radix(s, 2).ok()
            }
            Repr::Text(_) => None,
        }
    }

    /// Bit `i`, counted from the least significant one.
    pub fn bit(&self, i: usize) -> Option<char> {
        match &self.0 {
            Repr::Number { width, value } => (i < usize::from(*width))
                .then(|| if value >> i & 1 == 1 { '1' } else { '0' }),
            Repr::Text(s) => {
                let k = s.len().checked_sub(i + 1)?;
                s.as_bytes().get(k).map(|b| char::from(*b))
            }
        }
    }

    /// Whether every bit is 0 or 1.
    fn known(&self) -> bool {
        match &self.0 {
            Repr::Number { .. } => true,
            Repr::Text(s) => {
                !s.is_empty() && s.bytes().all(|b| matches!(b, b'0' | b'1'))
            }
        }
    }

    fn number(width: usize, value: u64) -> Bits {
        Bits(Repr::Number {
            width: width as u8,
            value,
        })
    }
}

impl From<&str> for Bits {
    fn from(s: &str) -> Self {
        let known = s.bytes().all(|b| matches!(b, b'0' | b'1'));
        match u64::from_str_radix(s, 2) {
            Ok(value) if known && s.len() <= 64 => Bits::number(s.len(), value),
            _ => Bits(Repr::Text(s.into())),
        }
    }
}

impl From<String> for Bits {
    fn from(s: String) -> Self {
        s.as_str().into()
    }
}

impl PartialEq<str> for Bits {
    fn eq(&self, other: &str) -> bool {
        let mut low = other.bytes().rev().enumerate();
        self.len() == other.len()
            && low.all(|(i, c)| self.bit(i) == Some(char::from(c)))
    }
}

impl fmt::Display for Bits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Repr::Number { width, value } => {
                let w = usize::from(*width);
                write!(f, "{value:0w$b}")
            }
            Repr::Text(s) => f.write_str(s),
        }
    }
}

impl fmt::Debug for Bits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{self}\"")
    }
}

/// When the values change.
#[derive(Clone)]
pub(crate) enum Times {
    /// As a raw file has them.
    Seconds(Arc<Vec<f64>>),
    /// Multiples of a unit.
    Ticks(Arc<Vec<u64>>, Zs),
    Exact(Arc<Vec<Zs>>),
}

impl Times {
    fn len(&self) -> usize {
        match self {
            Times::Seconds(t) => t.len(),
            Times::Ticks(t, _) => t.len(),
            Times::Exact(t) => t.len(),
        }
    }

    fn get(&self, i: usize) -> Option<Zs> {
        match self {
            Times::Seconds(t) => {
                t.get(i).map(|t| (t.max(0.0) * 1e21).round() as Zs)
            }
            Times::Ticks(t, unit) => t.get(i).map(|t| Zs::from(*t) * unit),
            Times::Exact(t) => t.get(i).copied(),
        }
    }
}

impl From<Vec<Zs>> for Times {
    fn from(mut times: Vec<Zs>) -> Self {
        let mut unit: Zs = 0;
        for t in &times {
            let (mut a, mut b) = (unit, *t);
            while a != 0 {
                (a, b) = (b % a, a);
            }
            unit = b;
            if unit == 1 {
                break;
            }
        }
        let unit = unit.max(1);
        let most = times.iter().max().map_or(0, |t| t / unit);
        if u64::try_from(most).is_ok() {
            let ticks = times.iter().map(|t| (t / unit) as u64).collect();
            return Times::Ticks(Arc::new(ticks), unit);
        }
        times.shrink_to_fit();
        Times::Exact(Arc::new(times))
    }
}

/// The values of most changes, all of one kind.
#[derive(Clone, Default)]
enum Cells {
    #[default]
    None,
    Real(Arc<Vec<f64>>),
    /// Known bits of one width, each value in whole bytes, lowest first.
    Bits {
        width: usize,
        bytes: Arc<Vec<u8>>,
    },
}

/// The values that are not like the others (`x`, text, another width), by
/// their place.
type Odd = Arc<Vec<(usize, Val)>>;

/// A signal's changes in time order: the time and the value from then on.
#[derive(Clone)]
pub struct Changes {
    times: Times,
    cells: Cells,
    odd: Odd,
}

impl Default for Changes {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl Changes {
    pub(crate) fn new(times: Times, mut values: Values) -> Self {
        // (they come in pairs; a missing value would be a wrong one)
        while values.len < times.len() {
            values.push(Val::Bits("x".into()));
        }
        let (cells, odd) = values.finish();
        Changes { times, cells, odd }
    }

    /// Samples of numbers; the columns are shared, not copied.
    pub(crate) fn samples(times: Times, values: Arc<Vec<f64>>) -> Self {
        if times.len() != values.len() {
            let v = values.iter().take(times.len());
            return Changes::new(times, v.map(|y| Val::Real(*y)).collect());
        }
        Changes {
            times,
            cells: Cells::Real(values),
            odd: Odd::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.times.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The time of change `i`.
    pub fn time(&self, i: usize) -> Option<Zs> {
        self.times.get(i)
    }

    /// The value of change `i`.
    pub fn value(&self, i: usize) -> Option<Val> {
        if !self.odd.is_empty()
            && let Ok(k) = self.odd.binary_search_by_key(&i, |o| o.0)
        {
            return self.odd.get(k).map(|o| o.1.clone());
        }
        match &self.cells {
            Cells::None => None,
            Cells::Real(v) => v.get(i).map(|y| Val::Real(*y)),
            Cells::Bits { width, bytes } => {
                let n = width.div_ceil(8);
                let cell = bytes.get(i * n..(i + 1) * n)?;
                Some(Val::Bits(if *width <= 64 {
                    let mut all = [0; 8];
                    all[..n].copy_from_slice(cell);
                    Bits::number(*width, u64::from_le_bytes(all))
                } else {
                    let bit = |k: usize| cell[k / 8] >> (k % 8) & 1 == 1;
                    (0..*width)
                        .rev()
                        .map(|k| if bit(k) { '1' } else { '0' })
                        .collect::<String>()
                        .into()
                }))
            }
        }
    }

    pub fn get(&self, i: usize) -> Option<(Zs, Val)> {
        Some((self.time(i)?, self.value(i)?))
    }

    pub fn first(&self) -> Option<(Zs, Val)> {
        self.get(0)
    }

    pub fn last(&self) -> Option<(Zs, Val)> {
        self.get(self.len().checked_sub(1)?)
    }

    pub fn iter(&self) -> Iter<'_> {
        self.after(0)
    }

    /// The changes from number `first` on.
    pub fn after(&self, first: usize) -> Iter<'_> {
        Iter {
            of: self,
            next: first.min(self.len()),
            end: self.len(),
        }
    }

    pub fn times(&self) -> impl Iterator<Item = Zs> + Clone + '_ {
        (0..self.len()).filter_map(|i| self.time(i))
    }

    /// How many changes lie before the first time for which `early` is
    /// false.
    pub fn partition_point(&self, early: impl Fn(Zs) -> bool) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.time(mid).is_some_and(&early) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// Whether one of the first `n` values is a real number, and whether all
    /// of them are single bits.
    pub(crate) fn kinds(&self, n: usize) -> (bool, bool) {
        let n = n.min(self.len());
        let odd = self.odd.iter().take_while(|o| o.0 < n).map(|o| &o.1);
        let (mut real, mut one_bit) = (false, true);
        let mut others = n;
        for v in odd {
            others -= 1;
            real |= matches!(v, Val::Real(_));
            one_bit &= matches!(v, Val::Bits(b) if b.len() == 1);
        }
        if others > 0 {
            real |= matches!(self.cells, Cells::Real(_));
            one_bit &= matches!(self.cells, Cells::Bits { width: 1, .. });
        }
        (real, one_bit)
    }

    /// The values, when all are numbers.
    pub(crate) fn numbers(&self) -> Option<&Arc<Vec<f64>>> {
        match &self.cells {
            Cells::Real(v) if self.odd.is_empty() => Some(v),
            _ => None,
        }
    }

    /// Where all its columns are in memory: the same for copies only, as long
    /// as one of them exists.
    pub fn id(&self) -> [usize; 3] {
        let times = match &self.times {
            Times::Seconds(t) => Arc::as_ptr(t) as usize,
            Times::Ticks(t, _) => Arc::as_ptr(t) as usize,
            Times::Exact(t) => Arc::as_ptr(t) as usize,
        };
        [times, self.place(), Arc::as_ptr(&self.odd) as usize]
    }

    /// Where the values are in memory: the same for copies of a signal,
    /// another one when the signal has changed.
    pub fn place(&self) -> usize {
        match &self.cells {
            Cells::None => Arc::as_ptr(&self.odd) as usize,
            Cells::Real(v) => Arc::as_ptr(v) as usize,
            Cells::Bits { bytes, .. } => Arc::as_ptr(bytes) as usize,
        }
    }
}

impl From<Vec<(Zs, Val)>> for Changes {
    fn from(v: Vec<(Zs, Val)>) -> Self {
        v.into_iter().collect()
    }
}

impl FromIterator<(Zs, Val)> for Changes {
    fn from_iter<I: IntoIterator<Item = (Zs, Val)>>(it: I) -> Self {
        let it = it.into_iter();
        let mut times = Vec::with_capacity(it.size_hint().0);
        let mut values = Values::default();
        for (t, v) in it {
            times.push(t);
            values.push(v);
        }
        Changes::new(times.into(), values)
    }
}

impl PartialEq for Changes {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl fmt::Debug for Changes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<'a> IntoIterator for &'a Changes {
    type Item = (Zs, Val);
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

#[derive(Clone)]
pub struct Iter<'a> {
    of: &'a Changes,
    next: usize,
    end: usize,
}

impl Iterator for Iter<'_> {
    type Item = (Zs, Val);

    fn next(&mut self) -> Option<Self::Item> {
        self.nth(0)
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        let i = self.next.saturating_add(n).min(self.end);
        if i == self.end {
            self.next = i;
            return None;
        }
        self.next = i + 1;
        self.of.get(i)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.end - self.next;
        (n, Some(n))
    }
}

impl ExactSizeIterator for Iter<'_> {}

/// A column of values while it is filled.
#[derive(Default)]
pub(crate) struct Values {
    len: usize,
    kind: Kind,
    odd: Vec<(usize, Val)>,
}

#[derive(Default)]
enum Kind {
    #[default]
    None,
    Real(Vec<f64>),
    Bits {
        width: usize,
        bytes: Vec<u8>,
    },
}

impl Values {
    pub(crate) fn push(&mut self, v: Val) {
        // nothing but odd values so far: this one tells the kind
        if self.odd.len() == self.len {
            match &v {
                Val::Real(_) if !matches!(self.kind, Kind::Real(_)) => {
                    self.kind = Kind::Real(vec![0.0; self.len]);
                }
                Val::Bits(b) if b.known() => {
                    let width = b.len();
                    if !matches!(&self.kind, Kind::Bits { width: w, .. }
                        if *w == width)
                    {
                        let bytes = vec![0; self.len * width.div_ceil(8)];
                        self.kind = Kind::Bits { width, bytes };
                    }
                }
                _ => {}
            }
        }
        let i = self.len;
        self.len += 1;
        let odd = match (&mut self.kind, v) {
            (Kind::Real(c), Val::Real(y)) => return c.push(y),
            (Kind::Bits { width, bytes }, Val::Bits(b))
                if b.len() == *width && b.known() =>
            {
                let n = width.div_ceil(8);
                match &b.0 {
                    Repr::Number { value, .. } => {
                        bytes.extend_from_slice(&value.to_le_bytes()[..n]);
                    }
                    Repr::Text(_) => bytes.extend((0..n).map(|k| {
                        (0..8).fold(0, |a, j| {
                            let one = b.bit(k * 8 + j) == Some('1');
                            a | u8::from(one) << j
                        })
                    })),
                }
                return;
            }
            (_, v) => v,
        };
        match &mut self.kind {
            Kind::None => {}
            Kind::Real(c) => c.push(0.0),
            Kind::Bits { width, bytes } => {
                bytes.resize(bytes.len() + width.div_ceil(8), 0);
            }
        }
        self.odd.push((i, odd));
    }

    fn finish(mut self) -> (Cells, Odd) {
        self.odd.shrink_to_fit();
        let cells = match self.kind {
            Kind::None => Cells::None,
            Kind::Real(mut c) => {
                c.shrink_to_fit();
                Cells::Real(Arc::new(c))
            }
            Kind::Bits { width, mut bytes } => {
                bytes.shrink_to_fit();
                let bytes = Arc::new(bytes);
                Cells::Bits { width, bytes }
            }
        };
        (cells, Arc::new(self.odd))
    }
}

impl FromIterator<Val> for Values {
    fn from_iter<I: IntoIterator<Item = Val>>(it: I) -> Self {
        let mut v = Values::default();
        it.into_iter().for_each(|x| v.push(x));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(s: &str) -> Val {
        Val::Bits(s.into())
    }

    fn back(v: &[(Zs, Val)]) -> Changes {
        let c: Changes = v.to_vec().into();
        assert_eq!(c.iter().collect::<Vec<_>>(), v);
        assert_eq!(c.len(), v.len());
        assert_eq!(c.last().as_ref(), v.last());
        c
    }

    #[test]
    fn every_kind_of_value_comes_back() {
        back(&[]);
        back(&[(0, Val::Real(1.5)), (3, Val::Real(-0.0)), (3, bits("x"))]);
        back(&[(0, bits("x")), (1, bits("x")), (2, Val::Real(2.0))]);
        back(&[(0, bits("xxxx")), (1, bits("0000")), (2, bits("10z1"))]);
        back(&[
            (0, bits("0")),
            (1, bits("01")),
            (2, bits("1")),
            (9, bits("")),
        ]);
        back(&[(0, Val::Text("IDLE".into())), (1, bits("1"))]);
        back(&[(0, Val::Text("a".into())), (1, Val::Text("b".into()))]);
        for width in [1, 7, 8, 9, 63, 64, 65, 128, 129, 200] {
            let one = format!("1{}", "01".repeat(width))[..width].to_string();
            let (low, x) = ("0".repeat(width), "x".repeat(width));
            back(&[
                (0, bits(&x)),
                (5, bits(&one)),
                (6, bits(&low)),
                (7, bits(&x)),
                (8, bits(&one)),
            ]);
        }
    }

    #[test]
    fn times_are_exact() {
        // far apart, without a common unit
        let t = [1, 10u128.pow(21), 10u128.pow(24) + 1];
        back(&t.map(|t| (t, bits("1"))));
        let c = back(&[0, 2_000, 5_000].map(|t| (t, bits("1"))));
        assert!(matches!(c.times, Times::Ticks(_, 1_000)));
        let n = |t: Zs| c.partition_point(|c| c <= t);
        assert_eq!([0, 1, 2_000, 9_000].map(n), [1, 1, 2, 3]);
        let s = Times::Seconds(Arc::new(vec![-1.0, 1e-9]));
        assert_eq!((s.get(0), s.get(1)), (Some(0), Some(1_000_000_000_000)));
    }

    #[test]
    fn values_take_little_room() {
        let c: Changes = (0..1000u32)
            .map(|i| (Zs::from(i), bits(&format!("{i:016b}"))))
            .collect();
        let Cells::Bits { bytes, .. } = &c.cells else {
            panic!("bits are packed");
        };
        assert_eq!((bytes.len(), c.odd.len()), (2000, 0));
        assert_eq!(c.place(), c.clone().place());
    }

    #[test]
    fn kinds_are_those_of_the_first_values() {
        let real = || Val::Real(1.5);
        let all = [real(), bits("0"), bits("1"), bits("x"), bits("01")];
        // every series of four
        for k in 0..all.len().pow(4) {
            let of = |i: u32| all[k / all.len().pow(i) % all.len()].clone();
            let v: Vec<(Zs, Val)> =
                (0..4).map(|i| (Zs::from(i), of(i))).collect();
            let c: Changes = v.clone().into();
            for n in [0, 1, 3, 4, 100] {
                let first = || v.iter().take(n).map(|(_, v)| v);
                let want = (
                    first().any(|v| matches!(v, Val::Real(_))),
                    first().all(|v| matches!(v, Val::Bits(b) if b.len() == 1)),
                );
                assert_eq!(c.kinds(n), want, "{v:?} {n}");
            }
        }
        assert_eq!(Changes::default().kinds(100), (false, true));
    }

    #[test]
    fn bits_read_as_written() {
        for s in ["0", "1", "x", "0010", "10x1", "", "zz"] {
            let b = Bits::from(s);
            assert_eq!((b.to_string(), b.len()), (s.to_string(), s.len()));
            let last = s.chars().last();
            assert_eq!(b.bit(0), last);
            assert!(b == *s);
        }
        assert_ne!(bits("1"), bits("01"));
        let wide = format!("1{}", "0".repeat(100));
        assert_eq!(Bits::from(wide.as_str()).as_u128(), Some(1 << 100));
    }
}
