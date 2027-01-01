//! The spectrum of a signal over time, and what is read from it: THD, SNR,
//! SNDR, SFDR and ENOB.
//!
//! - A simulation's samples are unevenly spaced, so an analog signal is
//!   first read at even steps ([`of_signal`]), with a curve between its
//!   samples: straight lines would add distortion of their own. The data of
//!   a converter is taken at the edges of its clock ([`sample`]).
//! - A tone is spread over a few bins by the window; its power is the sum of
//!   them, so readings don't depend on the window.
//! - With whole periods in the range (a given frequency) nothing leaks, and
//!   no window is needed.

use std::sync::Arc;

use crate::{
    Sig, Zs,
    measure::{Wave, seconds, zs},
    plot::unit_of,
    raw::RawPlot,
    xy::{self, XyPlot},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Rect,
    Hann,
    Hamming,
    Blackman,
    Harris,
    FlatTop,
}

impl Window {
    pub const ALL: [Window; 6] = [
        Window::Rect,
        Window::Hann,
        Window::Hamming,
        Window::Blackman,
        Window::Harris,
        Window::FlatTop,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Window::Rect => "rect",
            Window::Hann => "hann",
            Window::Hamming => "hamming",
            Window::Blackman => "blackman",
            Window::Harris => "harris",
            Window::FlatTop => "flattop",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Window::Rect => "no window: only for whole periods",
            Window::Hann => "narrow lines, leaks far less than none",
            Window::Hamming => {
                "like hann; less leakage close by, more far away"
            }
            Window::Blackman => "wider lines, little leakage",
            Window::Harris => "Blackman-Harris: leakage below -92 dB",
            Window::FlatTop => "wide lines with exact heights",
        }
    }

    pub fn parse(text: &str) -> Result<Window, String> {
        let t = text.trim().to_ascii_lowercase();
        let t = match t.as_str() {
            "none" | "rectangular" | "rectangle" => "rect",
            "hanning" => "hann",
            "blackman-harris" | "blackmanharris" => "harris",
            "flat-top" => "flattop",
            t => t,
        };
        Window::ALL
            .into_iter()
            .find(|w| w.name() == t)
            .ok_or_else(|| {
                let all = Window::ALL.map(Window::name).join(", ");
                format!("no window `{text}`; there are {all}")
            })
    }

    /// Terms of the sum of cosines.
    fn terms(self) -> &'static [f64] {
        match self {
            Window::Rect => &[1.0],
            Window::Hann => &[0.5, 0.5],
            Window::Hamming => &[0.54, 0.46],
            Window::Blackman => &[0.42, 0.5, 0.08],
            Window::Harris => &[0.35875, 0.48829, 0.14128, 0.01168],
            Window::FlatTop => &[
                0.21557895,
                0.41663158,
                0.277263158,
                0.083578947,
                0.006947368,
            ],
        }
    }

    /// How many bins a line covers on each side of its middle.
    fn half(self) -> usize {
        match self {
            Window::Rect => 0,
            w => w.terms().len(),
        }
    }

    /// Periods a range needs so that a tone, its harmonics and DC don't
    /// cover each other.
    pub fn periods(self) -> usize {
        2 * self.half() + 1
    }

    fn at(self, i: usize, n: usize) -> f64 {
        let x = std::f64::consts::TAU * i as f64 / n as f64;
        self.terms()
            .iter()
            .enumerate()
            .map(|(k, a)| {
                let a = if k % 2 == 1 { -a } else { *a };
                a * (k as f64 * x).cos()
            })
            .sum()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// None: `harris`, or none at all for a few whole periods.
    pub window: Option<Window>,
    /// How many samples are taken; none: enough for the signal.
    pub points: Option<usize>,
    /// The frequency of the tone; none: the largest line.
    pub freq: Option<f64>,
    /// The highest harmonic that counts as distortion.
    pub harmonics: usize,
    /// Only this part of the spectrum counts (Hz).
    pub band: Option<(f64, f64)>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            window: None,
            points: None,
            freq: None,
            harmonics: 9,
            band: None,
        }
    }
}

impl Options {
    /// From what a user typed; an empty text is the default. `band` is
    /// `20,20k`.
    pub fn parse(
        window: &str,
        freq: &str,
        band: &str,
    ) -> Result<Options, String> {
        let o = Options {
            window: match window.trim() {
                "" | "auto" => None,
                w => Some(Window::parse(w)?),
            },
            freq: match freq.trim() {
                "" => None,
                f => Some(crate::xy::parse_si(f)?),
            },
            band: match band.trim() {
                "" => None,
                b => {
                    let (a, b) = b
                        .split_once(',')
                        .ok_or("a band is two frequencies: 20,20k")?;
                    Some((crate::xy::parse_si(a)?, crate::xy::parse_si(b)?))
                }
            },
            ..Default::default()
        };
        check(&o)?;
        Ok(o)
    }
}

const FEWEST: usize = 8;
const MOST: usize = 1 << 22;

/// Evenly spaced samples.
pub struct Samples {
    pub y: Vec<f64>,
    /// Per second.
    pub rate: f64,
    pub range: (Zs, Zs),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Harmonic {
    pub n: usize,
    /// Where it is: one above half the sample rate folds back.
    pub freq: f64,
    pub amplitude: f64,
}

/// What a spectrum with one tone tells. Ratios are in dB.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub freq: f64,
    /// The peak value of the tone.
    pub amplitude: f64,
    pub harmonics: Vec<Harmonic>,
    /// All harmonics to the tone, as a plain ratio.
    pub thd: f64,
    pub snr: f64,
    pub sndr: f64,
    /// The tone to the largest other line, and where that is.
    pub sfdr: f64,
    pub spur: f64,
    pub enob: f64,
}

#[derive(Clone, Debug)]
pub struct Spectrum {
    /// Between two bins (Hz).
    pub step: f64,
    /// Peak value and phase of each bin, as a complex number.
    pub bins: Vec<(f64, f64)>,
    /// The mean square of each bin.
    power: Vec<f64>,
    pub dc: f64,
    pub window: Window,
    pub samples: usize,
    pub rate: f64,
    pub range: (Zs, Zs),
    /// The error tells why there is no reading; the spectrum is still good.
    pub reading: Result<Reading, String>,
}

/// The samples of `sig` around a range as (time from `start`, value).
fn values(
    sig: &Sig,
    start: Zs,
    range: (Zs, Zs),
) -> Result<Vec<(f64, f64)>, String> {
    let c = &sig.changes;
    let first = c.partition_point(|t| t <= range.0).max(1) - 1;
    let last = c.partition_point(|t| t < range.1);
    let around = first.saturating_sub(1)..(last + 2).min(c.len());
    let mut out = Vec::with_capacity(around.len());
    for (i, (t, v)) in c.iter().enumerate().take(around.end) {
        if i < around.start {
            continue;
        }
        match v.as_f64().filter(|y| y.is_finite()) {
            Some(y) => {
                out.push(((t as i128 - start as i128) as f64, y));
            }
            // next to the range it doesn't matter
            None if i < first || i > last || t >= range.1 => {}
            None => {
                return Err(format!(
                    "`{}` is unknown at {}: choose a range without that",
                    sig.name,
                    crate::xy::si6(
                        crate::measure::seconds(t.max(range.0)),
                        "s"
                    )
                ));
            }
        }
    }
    Ok(out)
}

/// The value at `t` on the curve through `c[j]` and `c[j + 1]`. Its bend
/// comes from the points around it, but only where both sides agree and
/// neither is much closer: corners and flat tops stay as they are.
fn curve(c: &[(f64, f64)], j: usize, t: f64) -> f64 {
    let ((t0, y0), (t1, y1)) = (c[j], c[j + 1]);
    let h = t1 - t0;
    if h <= 0.0 {
        return y1;
    }
    let slope = (y1 - y0) / h;
    let before = j
        .checked_sub(1)
        .map(|k| c[k])
        .filter(|p| t0 - p.0 >= h / 4.0);
    let after = c.get(j + 2).filter(|p| p.0 - t1 >= h / 4.0);
    let bend = match (before, after) {
        (Some((tb, yb)), Some((ta, ya))) => {
            let l = (slope - (y0 - yb) / (t0 - tb)) / (t1 - tb);
            let r = ((ya - y1) / (ta - t1) - slope) / (ta - t0);
            let (small, large) = (l.abs().min(r.abs()), l.abs().max(r.abs()));
            if l * r <= 0.0 {
                0.0
            } else if large < 3.0 * small {
                l + (r - l) * (t - tb) / (ta - tb)
            } else {
                small.copysign(l)
            }
        }
        _ => 0.0,
    };
    y0 + slope * (t - t0) + bend * (t - t0) * (t - t1)
}

/// `n` even samples of a range (its end is not one of them).
fn resample(sig: &Sig, range: (Zs, Zs), n: usize) -> Result<Samples, String> {
    let (from, to) = range;
    let c = values(sig, from, range)?;
    let length = (to - from) as f64;
    let mut j = 0;
    let mut y = Vec::with_capacity(n);
    for i in 0..n {
        let t = length * i as f64 / n as f64;
        while j + 1 < c.len() && c[j + 1].0 <= t {
            j += 1;
        }
        y.push(if !sig.linear || j + 1 == c.len() {
            c[j].1
        } else {
            curve(&c, j, t)
        });
    }
    Ok(Samples {
        y,
        rate: n as f64 / seconds(to - from),
        range,
    })
}

/// The part of a range in which the signal has values.
fn inside(sig: &Sig, (from, to): (Zs, Zs)) -> Result<(Zs, Zs), String> {
    let first = sig.changes.first().map_or(Zs::MAX, |c| c.0);
    let last = sig.changes.last().map_or(0, |c| c.0);
    let to = if sig.linear { to.min(last) } else { to };
    let from = from.max(first);
    if from >= to {
        return Err(format!("`{}` has no values in this range", sig.name));
    }
    Ok((from, to))
}

/// The signal at each rising edge of a clock: the data of a converter. Of a
/// digital signal it is the value just before the edge, as a register
/// clocked by it would take.
pub fn sample(
    sig: &Sig,
    clock: &Sig,
    range: (Zs, Zs),
) -> Result<Samples, String> {
    let range = inside(sig, range)?;
    let w = Wave::new(clock, range.0, range.1)?;
    let middle = (w.min() + w.max()) / 2.0;
    let mut edges = Vec::new();
    let pairs = clock.changes.iter().zip(clock.changes.after(1));
    for ((t0, a), (t1, b)) in pairs {
        let (Some(a), Some(b)) = (a.as_f64(), b.as_f64()) else {
            continue;
        };
        if a >= middle || b < middle || t1 < range.0 || t1 > range.1 {
            continue;
        }
        let part = if clock.linear {
            (middle - a) / (b - a)
        } else {
            1.0
        };
        edges.push(t0 + ((t1 - t0) as f64 * part).round() as Zs);
    }
    if edges.len() < FEWEST {
        return Err(format!(
            "`{}` has {} rising edges in this range; at least {FEWEST} are \
             needed",
            clock.name,
            edges.len()
        ));
    }
    let (first, last) = (edges[0], edges[edges.len() - 1]);
    let c = values(sig, first, (first, last.max(first + 1)))?;
    let mut j = 0;
    let y = edges
        .iter()
        .map(|t| {
            let t = (t - first) as f64;
            let due = |x: f64| if sig.linear { x <= t } else { x < t };
            while j + 1 < c.len() && due(c[j + 1].0) {
                j += 1;
            }
            if !sig.linear || j + 1 == c.len() {
                c[j].1
            } else {
                curve(&c, j, t)
            }
        })
        .collect();
    Ok(Samples {
        y,
        rate: (edges.len() - 1) as f64 / seconds(last - first),
        range: (first, last),
    })
}

/// The spectrum of a signal over a time range.
pub fn of_signal(
    sig: &Sig,
    range: (Zs, Zs),
    o: &Options,
) -> Result<Spectrum, String> {
    check(o)?;
    let (from, to) = inside(sig, range)?;
    let known = sig
        .changes
        .times()
        .filter(|t| *t >= from && *t <= to)
        .count();
    let enough = |least: usize| {
        o.points.unwrap_or_else(|| {
            (2 * known)
                .max(least)
                .next_power_of_two()
                .clamp(1024, 1 << 18)
        })
    };
    let whole = |f: f64| -> Result<Spectrum, String> {
        let length = seconds(to - from);
        let periods = (length * f + 1e-6).floor();
        if periods < 1.0 {
            return Err(format!(
                "the range is shorter than one period of {}",
                crate::xy::si(f, "Hz")
            ));
        }
        let start = zs(periods / f).map_or(from, |t| to.saturating_sub(t));
        let window = o.window.unwrap_or({
            if periods >= Window::Harris.periods() as f64 {
                Window::Harris
            } else {
                Window::Rect
            }
        });
        // room for the harmonics
        let n = enough(32 * periods.min(1e6) as usize);
        let range = (start.max(from), to);
        let mut s = transform(resample(sig, range, n)?, window);
        s.reading = read(&s, Some(f), o);
        Ok(s)
    };
    if let Some(f) = o.freq {
        return whole(f);
    }
    let window = o.window.unwrap_or(Window::Harris);
    let mut s = transform(resample(sig, (from, to), enough(0))?, window);
    s.reading = read(&s, None, o);
    if s.reading.is_err()
        && let Ok(period) = Wave::new(sig, from, to).and_then(|w| w.period())
        && period > 0.0
        && let Ok(exact) = whole(1.0 / period)
        && exact.reading.is_ok()
    {
        return Ok(exact);
    }
    Ok(s)
}

/// The spectrum of evenly spaced samples, all of them.
pub fn of_samples(samples: Samples, o: &Options) -> Result<Spectrum, String> {
    check(o)?;
    if samples.y.len() < FEWEST {
        return Err(format!("at least {FEWEST} samples are needed"));
    }
    let mut s = transform(samples, o.window.unwrap_or(Window::Harris));
    s.reading = read(&s, o.freq, o);
    Ok(s)
}

fn check(o: &Options) -> Result<(), String> {
    if let Some(n) = o.points
        && !(FEWEST..=MOST).contains(&n)
    {
        return Err(format!("points: from {FEWEST} to {MOST}"));
    }
    if o.freq.is_some_and(|f| !(f > 0.0 && f.is_finite())) {
        return Err("the frequency must be above 0".into());
    }
    if o.harmonics < 2 || o.harmonics > 1000 {
        return Err("harmonics: from 2 to 1000".into());
    }
    if o.band.is_some_and(|(a, b)| !(a >= 0.0 && b > a)) {
        return Err("the band must end above its start".into());
    }
    Ok(())
}

fn transform(samples: Samples, window: Window) -> Spectrum {
    let Samples { y, rate, range } = samples;
    let n = y.len();
    let w: Vec<f64> = (0..n).map(|i| window.at(i, n)).collect();
    let sum: f64 = w.iter().sum();
    let squares: f64 = w.iter().map(|w| w * w).sum();
    let dc = y.iter().zip(&w).map(|(y, w)| y * w).sum::<f64>() / sum;
    // what is left of nothing after rounding is nothing
    let largest = y.iter().fold(0.0, |m: f64, y| m.max(y.abs()));
    let dc = if dc.abs() < 1e-12 * largest { 0.0 } else { dc };
    let mut z: Vec<(f64, f64)> =
        y.iter().zip(&w).map(|(y, w)| ((y - dc) * w, 0.0)).collect();
    fft(&mut z);
    z.truncate(n / 2 + 1);
    let mut power = Vec::with_capacity(z.len());
    for (k, v) in z.iter_mut().enumerate() {
        // the other half of the spectrum mirrors this one
        let sides = if k == 0 || 2 * k == n { 1.0 } else { 2.0 };
        power.push(sides * (v.0 * v.0 + v.1 * v.1) / (n as f64 * squares));
        *v = (v.0 * sides / sum, v.1 * sides / sum);
    }
    Spectrum {
        step: rate / n as f64,
        bins: z,
        power,
        dc,
        window,
        samples: n,
        rate,
        range,
        reading: Err(String::new()),
    }
}

impl Spectrum {
    pub fn freq(&self, bin: usize) -> f64 {
        self.step * bin as f64
    }

    /// The peak value in a bin.
    pub fn height(&self, bin: usize) -> f64 {
        self.bins.get(bin).map_or(0.0, |(a, b)| a.hypot(*b))
    }

    /// The bin of a frequency, folded back at half the sample rate.
    fn fold(&self, f: f64) -> f64 {
        let n = self.samples as f64;
        let k = (f / self.step).rem_euclid(n);
        k.min(n - k)
    }

    /// What the spectrum was made of.
    pub fn about(&self) -> String {
        format!(
            "{} samples from {} to {}, window {}, {} between lines",
            self.samples,
            crate::xy::si6(crate::measure::seconds(self.range.0), "s"),
            crate::xy::si6(crate::measure::seconds(self.range.1), "s"),
            self.window.name(),
            crate::xy::si(self.step, "Hz")
        )
    }
}

fn db(ratio: f64) -> f64 {
    10.0 * ratio.log10()
}

fn read(
    s: &Spectrum,
    freq: Option<f64>,
    o: &Options,
) -> Result<Reading, String> {
    let last = s.bins.len() - 1;
    let half = s.window.half();
    let (lo, hi) = o.band.unwrap_or((0.0, f64::INFINITY));
    let slack = 1e-6 * s.step;
    let counts = |k: usize| s.freq(k) >= lo - slack && s.freq(k) <= hi + slack;
    let around = |k: usize| k.saturating_sub(half)..=(k + half).min(last);
    let highest = |r: &mut dyn Iterator<Item = usize>| {
        r.max_by(|a, b| s.height(*a).total_cmp(&s.height(*b)))
    };
    let (middle, freq) = match freq {
        Some(f) => {
            let k = s.fold(f);
            // its exact place, unless the clock is a little off
            let near = k.round() as usize;
            if (k - near as f64).abs() < 1e-3 {
                (near.min(last), f)
            } else {
                let k = highest(&mut around(near.min(last))).unwrap_or(near);
                (k, f)
            }
        }
        None => {
            let k = highest(&mut (1..=last).filter(|k| counts(*k)))
                .ok_or("the band holds no lines")?;
            // between the bins: the middle of the line's power
            let sum: f64 = around(k).map(|i| s.power[i]).sum();
            let moment: f64 = around(k).map(|i| s.power[i] * i as f64).sum();
            let f = if sum > 0.0 { moment / sum } else { k as f64 };
            (k, f * s.step)
        }
    };
    if s.height(middle) <= 1e-12 * s.dc.abs() || s.height(middle) == 0.0 {
        return Err("there is no tone: the signal doesn't change".into());
    }
    if middle < s.window.periods() {
        return Err(format!(
            "the range has too few periods (window {} needs {}): choose a \
             longer range, or give the frequency",
            s.window.name(),
            s.window.periods()
        ));
    }
    if !counts(middle) {
        return Err("the tone is outside the band".into());
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Of {
        Noise,
        Dc,
        Tone,
        Harmonic,
    }
    let mut of = vec![Of::Noise; last + 1];
    of[..=half.min(last)].fill(Of::Dc);
    let mut take = |k: usize, what: Of| -> f64 {
        let mut sum = 0.0;
        for i in around(k) {
            if of[i] == Of::Noise && counts(i) {
                of[i] = what;
                sum += s.power[i];
            }
        }
        sum
    };
    let tone = take(middle, Of::Tone);
    let mut harmonics = Vec::new();
    let mut distortion = 0.0;
    for n in 2..=o.harmonics {
        let k = s.fold(freq * n as f64);
        let sum = take((k.round() as usize).min(last), Of::Harmonic);
        // outside the band, or on top of the tone or another harmonic
        if sum > 0.0 {
            distortion += sum;
            harmonics.push(Harmonic {
                n,
                freq: k * s.step,
                amplitude: (2.0 * sum).sqrt(),
            });
        }
    }
    let rest = |keep: &dyn Fn(Of) -> bool| -> f64 {
        (0..=last)
            .filter(|k| counts(*k) && keep(of[*k]))
            .map(|k| s.power[k])
            .sum()
    };
    let noise = rest(&|x| x == Of::Noise);
    let sndr = db(tone / (noise + distortion));
    let spur = highest(
        &mut (0..=last)
            .filter(|k| counts(*k) && !matches!(of[*k], Of::Tone | Of::Dc)),
    );
    Ok(Reading {
        freq,
        amplitude: (2.0 * tone).sqrt(),
        harmonics,
        thd: (distortion / tone).sqrt(),
        snr: db(tone / noise),
        sndr,
        sfdr: spur.map_or(f64::INFINITY, |k| {
            2.0 * db(s.height(middle) / s.height(k))
        }),
        spur: spur.map_or(0.0, |k| s.freq(k)),
        enob: (sndr - 1.76) / 6.02,
    })
}

/// `62.3 dB`.
pub fn decibels(v: f64) -> String {
    if v.is_infinite() {
        "no other lines".into()
    } else {
        format!("{v:.2} dB")
    }
}

impl Reading {
    pub fn thd_db(&self) -> f64 {
        20.0 * self.thd.log10()
    }

    /// Name and value of each reading; `unit` is the signal's.
    pub fn rows(&self, unit: &str) -> Vec<(&'static str, String)> {
        let si = crate::xy::si6;
        let thd = if self.thd > 0.0 {
            format!("{} ({} %)", decibels(self.thd_db()), percent(self.thd))
        } else {
            "no harmonics".into()
        };
        let bits = if self.enob.is_finite() {
            format!("{:.2} bits", self.enob)
        } else {
            "-".into()
        };
        let sfdr = if self.sfdr.is_finite() {
            format!("{} (at {})", decibels(self.sfdr), si(self.spur, "Hz"))
        } else {
            decibels(self.sfdr)
        };
        vec![
            ("Tone", si(self.freq, "Hz")),
            ("Amplitude", format!("{} peak", si(self.amplitude, unit))),
            ("THD", thd),
            ("SNR", decibels(self.snr)),
            ("SNDR", decibels(self.sndr)),
            ("SFDR", sfdr),
            ("ENOB", bits),
        ]
    }
}

fn percent(ratio: f64) -> String {
    let p = 100.0 * ratio;
    let places = (3 - p.abs().log10().floor().clamp(-9.0, 3.0) as i32) as usize;
    format!("{p:.places$}")
}

/// Several spectra with the same bins as one AC-like analysis, to plot and
/// to save. Its DC line is left out: the axis can be logarithmic.
pub fn table(
    title: &str,
    spectra: &[(String, &Spectrum)],
) -> Result<RawPlot, String> {
    let Some((_, first)) = spectra.first() else {
        return Err("no signals".into());
    };
    for (name, s) in spectra {
        let same = s.bins.len() == first.bins.len()
            && (s.step - first.step).abs() <= 1e-9 * first.step;
        if !same {
            return Err(format!(
                "`{name}` has other lines than `{}`: write them one by one, \
                 or give the frequency and the number of points",
                spectra[0].0
            ));
        }
    }
    let mut vars = vec![("frequency".to_string(), "frequency".to_string())];
    for (name, _) in spectra {
        let kind = match unit_of(name) {
            "V" => "voltage",
            "A" => "current",
            _ => "notype",
        };
        vars.push((name.split_whitespace().collect(), kind.into()));
    }
    let bins = 1..first.bins.len();
    let column = |f: &dyn Fn(usize) -> f64| bins.clone().map(f).collect();
    let all = |x: Vec<f64>, part: &dyn Fn((f64, f64)) -> f64| {
        let of = |s: &Spectrum| column(&|k| part(s.bins[k]));
        std::iter::once(x)
            .chain(spectra.iter().map(|(_, s)| of(s)))
            .map(Arc::new)
            .collect()
    };
    Ok(RawPlot {
        title: title.into(),
        date: String::new(),
        name: "Spectrum".into(),
        complex: true,
        vars,
        columns: all(column(&|k| first.freq(k)), &|v| v.0),
        imag: all(column(&|_| 0.0), &|v| v.1),
    })
}

/// The part of the frequency axis worth looking at: the band, or the tone
/// and twice its harmonics. An analog signal is read much faster than it
/// changes, so most of its spectrum is empty.
pub fn span(s: &Spectrum, o: &Options, clocked: bool) -> (f64, f64) {
    let end = s.freq(s.bins.len() - 1);
    if let Some((a, b)) = o.band {
        return (a.max(s.step).min(end), b.min(end));
    }
    let to = match &s.reading {
        Ok(r) if !clocked => (2 * o.harmonics) as f64 * r.freq,
        _ => end,
    };
    (s.step, to.min(end))
}

/// Endings of the files [`encode`] writes.
pub const FILES: [&str; 8] =
    ["svg", "pdf", "png", "html", "eps", "ps", "csv", "raw"];

/// Spectra as a file: a plot, a table (dB and values) or an analysis that
/// `rsvsim vision` and ngspice open. `range` is the part a plot shows.
pub fn encode(
    title: &str,
    spectra: &[(String, &Spectrum)],
    ext: &str,
    log: bool,
    range: Option<(f64, f64)>,
) -> Result<Vec<u8>, String> {
    let ext = ext.to_ascii_lowercase();
    if !FILES.contains(&ext.as_str()) && ext != "htm" {
        return Err(format!("the output must end in .{}", FILES.join(", .")));
    }
    let raw = table(title, spectra)?;
    let plot = XyPlot::from_raw(&raw);
    let series = |part: &str| -> Result<Vec<xy::Series>, String> {
        plot.names()
            .iter()
            .map(|n| plot.series(&format!("{n}{part}")))
            .collect()
    };
    let o = xy::XyOptions {
        width: 1200,
        title: Some(format!("{title} (Spectrum)")),
        x_range: range,
        log_x: Some(log),
        cursors: Vec::new(),
    };
    Ok(match ext.as_str() {
        "raw" => raw.write().into_bytes(),
        "csv" => {
            let mut all = series(":db")?;
            all.extend(series(":mag")?);
            crate::data::sweep_csv(&plot, &all, None)?.into_bytes()
        }
        "html" | "htm" => xy::html(&plot, &series("")?, &o).into_bytes(),
        _ => {
            let svg = xy::svg(&plot, &series("")?, &o);
            crate::vector::encode(&svg, &ext, crate::vector::Sheet::Plot)?
        }
    })
}

/// The discrete Fourier transform, in place, for any length.
fn fft(z: &mut [(f64, f64)]) {
    let n = z.len();
    if n.is_power_of_two() {
        return radix2(z);
    }
    if n < 2 {
        return;
    }
    // any other length as a convolution (Bluestein)
    let m = (2 * n - 1).next_power_of_two();
    let chirp: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            // i² mod 2n keeps the angle exact
            let k = (i as u128 * i as u128 % (2 * n as u128)) as f64;
            let (s, c) = (-std::f64::consts::PI * k / n as f64).sin_cos();
            (c, s)
        })
        .collect();
    let mut a = vec![(0.0, 0.0); m];
    let mut b = vec![(0.0, 0.0); m];
    for i in 0..n {
        a[i] = mul(z[i], chirp[i]);
        let c = (chirp[i].0, -chirp[i].1);
        b[i] = c;
        b[(m - i) % m] = c;
    }
    radix2(&mut a);
    radix2(&mut b);
    // the inverse transform is the forward one of the conjugate
    for (x, y) in a.iter_mut().zip(&b) {
        let v = mul(*x, *y);
        *x = (v.0, -v.1);
    }
    radix2(&mut a);
    for i in 0..n {
        let v = (a[i].0 / m as f64, -a[i].1 / m as f64);
        z[i] = mul(v, chirp[i]);
    }
}

fn mul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// For a power of two.
fn radix2(z: &mut [(f64, f64)]) {
    let n = z.len();
    if n < 2 {
        return;
    }
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            z.swap(i, j);
        }
    }
    let turn: Vec<(f64, f64)> = (0..n / 2)
        .map(|k| {
            let (s, c) =
                (-std::f64::consts::TAU * k as f64 / n as f64).sin_cos();
            (c, s)
        })
        .collect();
    let mut size = 2;
    while size <= n {
        let (half, stride) = (size / 2, n / size);
        for block in z.chunks_exact_mut(size) {
            let (a, b) = block.split_at_mut(half);
            for k in 0..half {
                let t = mul(b[k], turn[k * stride]);
                b[k] = (a[k].0 - t.0, a[k].1 - t.1);
                a[k] = (a[k].0 + t.0, a[k].1 + t.1);
            }
        }
        size *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Val;
    use std::f64::consts::TAU;

    const US: Zs = 1_000_000_000_000_000;

    fn wave(points: impl Iterator<Item = (f64, f64)>) -> Sig {
        Sig {
            name: "v(out)".into(),
            changes: points
                .map(|(t, y)| (zs(t).unwrap(), Val::Real(y)))
                .collect(),
            linear: true,
        }
    }

    /// Unevenly spaced samples of `f` from 0 to `end`.
    fn uneven(end: f64, n: usize, f: impl Fn(f64) -> f64) -> Sig {
        wave((0..=n).map(|i| {
            let u = i as f64 / n as f64;
            let t = end * (u + 0.3 / n as f64 * (u * 50.0).sin());
            let t = if i == n { end } else { t.max(0.0) };
            (t, f(t))
        }))
    }

    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() <= by, "{a} is not {b} (±{by})");
    }

    #[test]
    fn fft_matches_the_sum() {
        for n in [1usize, 2, 8, 9, 12, 31, 64, 100] {
            let x: Vec<(f64, f64)> = (0..n)
                .map(|i| ((i as f64 * 1.7).sin(), (i as f64).cos()))
                .collect();
            let mut z = x.clone();
            fft(&mut z);
            for (k, got) in z.iter().enumerate() {
                let mut want = (0.0, 0.0);
                for (i, v) in x.iter().enumerate() {
                    let (s, c) =
                        (-TAU * (i * k % n) as f64 / n as f64).sin_cos();
                    let p = mul(*v, (c, s));
                    want = (want.0 + p.0, want.1 + p.1);
                }
                near(got.0, want.0, 1e-9);
                near(got.1, want.1, 1e-9);
            }
        }
    }

    #[test]
    fn harmonics_are_read_with_every_window() {
        // 1 kHz with 1% and 0.5% harmonics on 0.9 V, not whole periods
        let sig = uneven(20.3e-3, 6000, |t| {
            let x = TAU * 1e3 * t;
            0.9 + x.sin() + 0.01 * (2.0 * x).sin() + 0.005 * (3.0 * x).cos()
        });
        let end = sig.changes.last().unwrap().0;
        for w in Window::ALL {
            let o = Options {
                window: Some(w),
                freq: (w == Window::Rect).then_some(1e3),
                ..Default::default()
            };
            let s = of_signal(&sig, (0, end), &o).unwrap();
            let r = s.reading.as_ref().unwrap();
            near(r.freq, 1e3, 0.5);
            near(r.amplitude, 1.0, 2e-3);
            near(s.dc, 0.9, 3e-3);
            // hamming's leakage hardly falls with the distance
            let by = if w == Window::Hamming { 1e-3 } else { 2e-4 };
            near(r.thd, 0.01f64.hypot(0.005), by);
            assert_eq!(r.harmonics[0].n, 2);
            near(r.harmonics[1].amplitude, 0.005, by);
            // those two leak more than that
            if !matches!(w, Window::Hann | Window::Hamming) {
                near(r.sfdr, 40.0, 0.9);
                near(r.spur, 2e3, 60.0);
            }
        }
    }

    #[test]
    fn uneven_samples_add_little_distortion() {
        let sig = uneven(20e-3, 2000, |t| (TAU * 1e3 * t).sin());
        let s = of_signal(&sig, (0, 20_000 * US), &Options::default()).unwrap();
        let r = s.reading.unwrap();
        // straight lines between 100 samples a period: about 65 dB
        assert!(r.sndr > 85.0, "{r:?}");
    }

    #[test]
    fn a_square_wave_keeps_its_corners() {
        // ideal: every odd harmonic n is 1/n of the first
        let sig = wave((0..40).flat_map(|k| {
            let (t, y) = (k as f64 * 0.5e-3, (k % 2) as f64);
            [(t, y), (t + 0.499999e-3, y)]
        }));
        let o = Options {
            freq: Some(1e3),
            points: Some(1 << 16),
            ..Default::default()
        };
        let r = of_signal(&sig, (0, 19_500 * US), &o).unwrap();
        let r = r.reading.unwrap();
        near(r.amplitude, 2.0 / std::f64::consts::PI, 1e-3);
        let third = r.harmonics.iter().find(|h| h.n == 3).unwrap();
        near(third.amplitude / r.amplitude, 1.0 / 3.0, 1e-3);
        for (i, v) in resample(&sig, (0, 19_500 * US), 5000)
            .unwrap()
            .y
            .iter()
            .enumerate()
        {
            assert!((-1e-9..=1.0 + 1e-9).contains(v), "{i}: {v}");
        }
    }

    #[test]
    fn a_few_periods_are_enough() {
        let f = |t: f64| {
            let x = TAU * 1e3 * t;
            x.sin() + 0.1 * (2.0 * x).sin()
        };
        let sig = uneven(3.4e-3, 1000, f);
        let r = of_signal(&sig, (0, 3400 * US), &Options::default()).unwrap();
        assert_eq!(r.window, Window::Rect);
        near(r.reading.unwrap().thd, 0.1, 1e-3);
        let o = Options {
            freq: Some(1e3),
            ..Default::default()
        };
        let r = of_signal(&sig, (0, 3400 * US), &o).unwrap();
        near(seconds(r.range.1 - r.range.0), 3e-3, 1e-12);
        near(r.reading.unwrap().thd, 0.1, 1e-4);
        // less than one
        assert!(of_signal(&sig, (0, 500 * US), &o).is_err());
        let o = Options {
            window: Some(Window::Hann),
            ..o
        };
        let r = of_signal(&sig, (0, 3400 * US), &o).unwrap();
        assert!(r.reading.unwrap_err().contains("needs 5"));
    }

    /// A converter's output: codes that change just after each clock edge.
    fn converter(bits: u32, n: usize, cycles: usize) -> (Sig, Sig) {
        let full = f64::from(1u32 << bits);
        let mut clock = vec![(0, Val::Bits("0".into()))];
        let mut data = Vec::new();
        for i in 0..n {
            let t = (i as Zs + 1) * US;
            clock.push((t, Val::Bits("1".into())));
            clock.push((t + US / 2, Val::Bits("0".into())));
            let x = TAU * cycles as f64 * i as f64 / n as f64;
            let v = (full - 1.0) / 2.0 + (full / 2.0 - 0.5) * x.sin();
            let code = v.round() as u32;
            let width = bits as usize;
            let code = format!("{code:0width$b}");
            data.push((t - US / 4, Val::Bits(code.into())));
        }
        let sig = |name: &str, changes: Vec<(Zs, Val)>| Sig {
            name: name.into(),
            changes: changes.into(),
            linear: false,
        };
        (sig("q", data), sig("clk", clock))
    }

    #[test]
    fn an_ideal_converter_has_all_its_bits() {
        for (bits, w) in [
            (8, Some(Window::Rect)),
            (10, None),
            (12, Some(Window::Rect)),
        ] {
            let (q, clk) = converter(bits, 4096, 397);
            let x = sample(&q, &clk, (0, 5000 * US)).unwrap();
            assert_eq!(x.y.len(), 4096);
            near(x.rate, 1e6, 1e-3);
            let o = Options {
                window: w,
                ..Default::default()
            };
            let s = of_samples(x, &o).unwrap();
            let r = s.reading.unwrap();
            near(r.enob, f64::from(bits), 0.15);
            near(r.freq, 397.0 / 4096.0 * 1e6, 5.0);
        }
    }

    #[test]
    fn harmonics_fold_back_and_the_band_limits_the_noise() {
        let y: Vec<f64> = (0..1000)
            .map(|i| {
                let x = TAU * 0.3 * f64::from(i);
                x.sin() + 0.01 * (2.0 * x).sin()
            })
            .collect();
        let samples = |y: &[f64]| Samples {
            y: y.to_vec(),
            rate: 1000.0,
            range: (0, 1),
        };
        let o = Options {
            window: Some(Window::Rect),
            ..Default::default()
        };
        let r = of_samples(samples(&y), &o).unwrap().reading.unwrap();
        near(r.harmonics[0].freq, 400.0, 1e-6);
        near(r.thd, 0.01, 1e-6);
        let o = Options {
            band: Some((0.0, 350.0)),
            ..o
        };
        let r = of_samples(samples(&y), &o).unwrap().reading.unwrap();
        assert!(r.thd < 1e-6 && r.sfdr > 100.0, "{r:?}");
        let o = Options {
            band: Some((0.0, 200.0)),
            freq: Some(300.0),
            ..o
        };
        let r = of_samples(samples(&y), &o).unwrap().reading;
        assert!(r.unwrap_err().contains("outside"));
    }

    #[test]
    fn no_tone_and_bad_options() {
        let flat = wave([(0.0, 1.0), (1e-3, 1.0)].into_iter());
        let s = of_signal(&flat, (0, 1000 * US), &Options::default()).unwrap();
        assert!(s.reading.unwrap_err().contains("doesn't change"));
        near(s.dc, 1.0, 1e-12);
        for o in [
            Options {
                points: Some(2),
                ..Default::default()
            },
            Options {
                freq: Some(0.0),
                ..Default::default()
            },
            Options {
                band: Some((2.0, 1.0)),
                ..Default::default()
            },
        ] {
            assert!(of_signal(&flat, (0, 1000 * US), &o).is_err());
        }
        assert!(
            of_signal(&flat, (2000 * US, 3000 * US), &Options::default())
                .is_err()
        );
        assert_eq!(Window::parse("Hanning"), Ok(Window::Hann));
        let o = Options::parse("hann", "1k", "20, 20k").unwrap();
        assert_eq!((o.freq, o.band), (Some(1e3), Some((20.0, 2e4))));
        assert_eq!(Options::parse("", "", " "), Ok(Options::default()));
        assert!(Options::parse("", "", "20").is_err());
        assert!(Options::parse("", "-1", "").is_err());
        assert!(Window::parse("x").is_err());
        let mut x = flat.clone();
        let mut c: Vec<_> = x.changes.iter().collect();
        c.insert(1, (500 * US, Val::Bits("x".into())));
        x.changes = c.into();
        let e = of_signal(&x, (0, 1000 * US), &Options::default());
        assert!(e.unwrap_err().contains("unknown at 500"));
    }

    #[test]
    fn a_spectrum_is_an_analysis() {
        let sig = uneven(20e-3, 2000, |t| 2.0 * (TAU * 1e3 * t).sin());
        let s = of_signal(&sig, (0, 20_000 * US), &Options::default()).unwrap();
        let t = table("rc", &[("v(out)".into(), &s)]).unwrap();
        // written and read again
        let back = crate::raw::parse(t.write().as_bytes()).unwrap();
        for t in [&t, &back[0]] {
            let p = crate::xy::XyPlot::from_raw(t);
            let c = &p.series("v(out)").unwrap().curves[0];
            near(c.at(1e3, false).unwrap(), 6.02, 0.01);
            assert_eq!(p.x_unit, "Hz");
        }
        let o = Options {
            points: Some(1000),
            ..Default::default()
        };
        let other = of_signal(&sig, (0, 20_000 * US), &o).unwrap();
        for ext in ["svg", "csv", "raw", "html", "pdf"] {
            let list = [("v(out)".to_string(), &s)];
            let r = Some(span(&s, &Options::default(), false));
            assert!(encode("t", &list, ext, true, r).unwrap().len() > 1000);
        }
        assert!(encode("t", &[], "txt", true, None).is_err());
        assert!(table("", &[("a".into(), &s), ("b".into(), &other)]).is_err());
    }
}
