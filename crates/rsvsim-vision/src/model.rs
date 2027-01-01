//! The viewer's state, without any drawing (so it is unit-tested): the
//! signal tree, the visible time window, lanes and groups, the two cursors,
//! edge snapping, sessions saved as TOML, and the analysis tools (P8c):
//! derived signals, search, glitches, a second trace to compare with, and
//! markers from a simulation log.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
};

use crate::window::{NameWidths, PerWindow};
use rsvsim_wave::{
    Sig, Source, Val, Zs,
    analysis::{self, Level, Marker},
    compare::{self, Tolerance},
    expr::{Answer, Derived, Num},
    meter::{self, Meter, Reading, Shape, Stats},
    plot::{self, Style, radix_text, resolve_style},
    resolve_name,
};
use serde::{Deserialize, Serialize};

/// A scope in the hierarchy: its child scopes and its signals (full names).
#[derive(Debug, Default, PartialEq)]
pub struct Scope {
    pub scopes: BTreeMap<String, Scope>,
    pub signals: Vec<(String, String)>, // (local name, full name)
}

impl Scope {
    /// Build the tree from full names (`TOP.tb.dut.q`); names without dots
    /// (CSV, raw) are signals of the root.
    pub fn build(names: &[String]) -> Self {
        let mut root = Scope::default();
        for full in names {
            let parts: Vec<&str> = full.split('.').collect();
            let (leaf, path) = parts.split_last().unwrap_or((&"", &[]));
            let mut node = &mut root;
            for p in path {
                node = node.scopes.entry((*p).to_string()).or_default();
            }
            node.signals.push(((*leaf).to_string(), full.clone()));
        }
        root
    }

    /// Every signal under this scope (for "add all").
    pub fn all_signals(&self) -> Vec<String> {
        let mut v: Vec<String> =
            self.signals.iter().map(|(_, f)| f.clone()).collect();
        for s in self.scopes.values() {
            v.extend(s.all_signals());
        }
        v
    }

    /// True if this scope or anything under it matches `filter`.
    pub fn matches(&self, filter: &str) -> bool {
        filter.is_empty()
            || self.signals.iter().any(|(_, f)| contains_ci(f, filter))
            || self.scopes.values().any(|s| s.matches(filter))
    }
}

pub fn contains_ci(text: &str, filter: &str) -> bool {
    text.to_lowercase().contains(&filter.to_lowercase())
}

/// The visible window, in zeptoseconds (f64 so zooming is smooth).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub from: f64,
    pub to: f64,
}

impl View {
    pub fn fit(end: Zs) -> Self {
        View {
            from: 0.0,
            to: (end as f64).max(1.0),
        }
    }

    pub fn span(&self) -> f64 {
        (self.to - self.from).max(1.0)
    }

    /// Zoom by `factor` (< 1 zooms in) keeping time `anchor` in place;
    /// never closer than 1 zs per pixel-ish, never past the file.
    pub fn zoom(&mut self, factor: f64, anchor: f64, end: Zs) {
        let span =
            (self.span() * factor).clamp(10.0, (end as f64).max(10.0) * 1.2);
        let frac = ((anchor - self.from) / self.span()).clamp(0.0, 1.0);
        self.from = anchor - frac * span;
        self.to = self.from + span;
        self.clamp(end);
    }

    /// Pan by a fraction of the window (negative: earlier).
    pub fn pan(&mut self, frac: f64, end: Zs) {
        let d = self.span() * frac;
        self.from += d;
        self.to += d;
        self.clamp(end);
    }

    /// Show `[a, b]`.
    pub fn show(&mut self, a: f64, b: f64, end: Zs) {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.from = a;
        self.to = b.max(a + 10.0);
        self.clamp(end);
    }

    fn clamp(&mut self, end: Zs) {
        let span = self.span();
        let max = (end as f64).max(span);
        if self.from < 0.0 {
            self.from = 0.0;
            self.to = span;
        }
        if self.to > max + span * 0.1 {
            self.to = max + span * 0.1;
            self.from = (self.to - span).max(0.0);
        }
    }

    pub fn t_to_x(&self, t: f64, x0: f32, width: f32) -> f32 {
        x0 + ((t - self.from) / self.span()) as f32 * width
    }

    pub fn x_to_t(&self, x: f32, x0: f32, width: f32) -> f64 {
        self.from + f64::from((x - x0) / width.max(1.0)) * self.span()
    }
}

/// Views to go back to (View ▸ Zoom back). A run of changes less than
/// `SETTLE` seconds apart (a wheel zoom, a drag) counts as one step.
#[derive(Clone, Debug)]
pub struct History<T: Copy + PartialEq> {
    back: Vec<T>,
    last: T,
    at: f64,
}

impl<T: Copy + PartialEq> History<T> {
    const SETTLE: f64 = 0.5;
    const MAX: usize = 50;

    pub fn new(v: T) -> Self {
        History {
            back: Vec::new(),
            last: v,
            at: f64::NEG_INFINITY,
        }
    }

    /// Call once a frame with the current view and time (seconds).
    pub fn note(&mut self, v: T, now: f64) {
        if v == self.last {
            return;
        }
        if now - self.at > Self::SETTLE {
            if self.back.len() == Self::MAX {
                self.back.remove(0);
            }
            self.back.push(self.last);
        }
        self.at = now;
        self.last = v;
    }

    /// The view before the last step, if any.
    pub fn back(&mut self) -> Option<T> {
        let v = self.back.pop()?;
        self.last = v;
        self.at = f64::NEG_INFINITY;
        Some(v)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }
}

/// One row in the waveform area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaneCfg {
    pub name: String,
    #[serde(default = "auto")]
    pub style: String,
    #[serde(default)]
    pub color: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// A derived signal: its expression (`name` is then its own name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expr: Option<String>,
    /// The time range (zs) its measurements read, if not the whole run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
    /// Analog lanes of a window with the same number share one panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<u32>,
    /// The window it is in, counted from 0.
    #[serde(default, skip_serializing_if = "is_first")]
    pub window: usize,
    /// Its height relative to the others (dragged at the row's edge).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub size: f32,
}

impl LaneCfg {
    /// The range its measurements read, in a run up to `end`.
    fn range(&self, end: Zs) -> (Zs, Zs) {
        self.range
            .map_or((0, end), |[a, b]| (a.max(0.0) as Zs, b.max(0.0) as Zs))
    }
}

fn is_first(window: &usize) -> bool {
    *window == 0
}

fn one() -> f32 {
    1.0
}

fn is_one(size: &f32) -> bool {
    *size == 1.0
}

fn auto() -> String {
    "auto".into()
}

pub fn style_of(s: &str) -> Style {
    match s {
        "hex" => Style::Hex,
        "dec" => Style::Dec,
        "bin" => Style::Bin,
        "analog" => Style::Analog,
        "digital" => Style::Digital,
        _ => Style::Auto,
    }
}

pub fn style_name(s: Style) -> &'static str {
    match s {
        Style::Auto => "auto",
        Style::Hex => "hex",
        Style::Dec => "dec",
        Style::Bin => "bin",
        Style::Analog => "analog",
        Style::Digital => "digital",
    }
}

/// How the window draws the signals.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Plots {
    /// By each signal's values: real numbers as panels that fill the
    /// window, logic as digital lanes.
    #[default]
    Auto,
    /// Every signal with a number as an analog panel.
    Analog,
    /// Compact rows, as in a logic analyzer.
    Digital,
}

impl Plots {
    pub const ALL: [(Plots, &'static str, &'static str); 3] = [
        (
            Plots::Auto,
            "Auto",
            "By signal: voltages and currents as panels that fill the \
             window, logic as digital lanes",
        ),
        (
            Plots::Analog,
            "Analog",
            "Every signal as an analog panel; the panels fill the window",
        ),
        (Plots::Digital, "Digital", "Compact rows of a fixed height"),
    ];

    fn is_auto(&self) -> bool {
        *self == Plots::Auto
    }
}

/// A horizontal cursor: a line at a value of a signal's scale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevelLine {
    pub signal: String,
    pub value: f64,
}

/// What the table's minimum, maximum, average and RMS are of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    Visible,
    Cursors,
    Whole,
}

impl Range {
    pub const ALL: [(Range, &'static str, &'static str); 3] = [
        (
            Range::Visible,
            "Visible part",
            "Minimum, maximum, average and RMS of what the window shows",
        ),
        (Range::Cursors, "A to B", "Between the cursors"),
        (Range::Whole, "Whole run", "The whole run"),
    ];
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// What a session file holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_a: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_b: Option<f64>,
    /// A second file to compare with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<PathBuf>,
    /// How far its values and edges may be off.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tolerance: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub time_tolerance: String,
    /// A simulation log to show as markers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<PathBuf>,
    /// How many windows, when more than one.
    #[serde(default, skip_serializing_if = "is_first")]
    pub windows: usize,
    /// The framed window.
    #[serde(default, skip_serializing_if = "is_first")]
    pub active: usize,
    #[serde(default, skip_serializing_if = "Plots::is_auto")]
    pub plots: Plots,
    #[serde(default, skip_serializing_if = "NameWidths::is_default")]
    pub name_widths: NameWidths,
    /// Of each window, when there are more than one (else `view`, the
    /// cursors and `plots`).
    #[serde(default, rename = "window", skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<Pane>,
    /// The table of values is open.
    #[serde(default, skip_serializing_if = "is_false")]
    pub values: bool,
    #[serde(default, rename = "lane")]
    pub lanes: Vec<LaneCfg>,
    /// Measurements on the waves.
    #[serde(default, rename = "meter", skip_serializing_if = "Vec::is_empty")]
    pub meters: Vec<Meter>,
    /// Horizontal cursors.
    #[serde(default, rename = "level", skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<LevelLine>,
}

/// A window's zoom, cursors and way of drawing in a session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    /// None: the whole run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_a: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_b: Option<f64>,
    #[serde(default, skip_serializing_if = "Plots::is_auto")]
    pub plots: Plots,
}

/// What each window has of its own.
#[derive(Clone, Debug)]
pub struct Look {
    view: View,
    cursor_a: Option<Zs>,
    cursor_b: Option<Zs>,
    plots: Plots,
    history: History<View>,
}

/// The second file and what differs from it.
pub struct Compare {
    pub path: PathBuf,
    source: Source,
    names: Vec<String>,
    /// B's signal for each lane name of A (missing: not in B).
    pub sigs: HashMap<String, Sig>,
    /// Where A and B differ, per lane name.
    pub diffs: HashMap<String, Vec<(Zs, Zs)>>,
    /// Where an analog lane is furthest off, and by how much.
    worst: HashMap<String, (Zs, f64)>,
    /// Lane names B has no counterpart for.
    pub missing: Vec<String>,
}

/// A's full name in B: the same name, else the shortest tail of it that B
/// knows (so `tb.dut.q` finds `tb2.dut.q`).
pub fn map_name(a: &str, b_names: &[String]) -> Option<String> {
    if b_names.iter().any(|n| n == a) {
        return Some(a.to_string());
    }
    let parts: Vec<&str> = a.split('.').collect();
    (1..parts.len()).find_map(|k| {
        resolve_name(b_names.iter().map(String::as_str), &parts[k..].join("."))
            .ok()
    })
}

/// The whole run: an analog simulation that saved only its end (`.tran`
/// with a start time) is shown from its first sample.
fn fit(source: &Source, end: Zs) -> View {
    let mut view = View::fit(end);
    if let Source::Samples { sigs, .. } = source
        && let Some(start) = sigs
            .iter()
            .filter(|s| s.linear)
            .filter_map(|s| s.changes.time(0))
            .min()
        && start < end
    {
        view.from = start as f64;
    }
    view
}

/// `wave.vcd` → `wave.vcd.vision.toml`: the session that opens with it.
pub fn session_path(trace: &Path) -> PathBuf {
    let mut s = trace.as_os_str().to_owned();
    s.push(".vision.toml");
    PathBuf::from(s)
}

/// Statistics and the range they are of.
type StatsOf = (Zs, Zs, Option<Stats>);

/// The whole viewer state.
pub struct Model {
    pub source: Source,
    pub tree: Scope,
    pub names: Vec<String>,
    pub end: Zs,
    pub view: View,
    pub lanes: Vec<LaneCfg>,
    pub sigs: HashMap<String, Sig>,
    /// Signals the X-Y panel draws ([`Model::hold`]).
    held: Vec<String>,
    // `view`, the cursors, `plots` and `history` are those of the framed
    // window (while drawing: of that window); `looks` has the others'
    pub cursor_a: Option<Zs>,
    pub cursor_b: Option<Zs>,
    /// Views to go back to.
    pub history: History<View>,
    pub looks: PerWindow<Look>,
    /// The lane that keyboard commands (next edge, radix) act on.
    pub selected: Option<usize>,
    /// Zs per unit for CSV files without a unit (also bare log times).
    pub csv_unit: Zs,
    /// Glitches found per lane name.
    pub glitches: HashMap<String, Vec<(Zs, Zs)>>,
    pub compare: Option<Compare>,
    tol: Tolerance,
    /// As typed: values, edges.
    pub tol_text: (String, String),
    pub markers: Vec<Marker>,
    pub log_path: Option<PathBuf>,
    /// How many windows share the waveform area (and the time axis).
    pub windows: usize,
    /// The window new lanes go to.
    pub active: usize,
    pub plots: Plots,
    /// Units of derived signals.
    units: HashMap<String, String>,
    /// Lanes chosen together (Ctrl+click), in the order of the clicks.
    pub marked: Vec<String>,
    /// Of the windows' name columns.
    pub name_widths: NameWidths,
    pub meters: Vec<Meter>,
    pub levels: Vec<LevelLine>,
    /// The table of values is open, and what it covers.
    pub values: bool,
    pub range: Range,
    /// Each signal's levels and edges, once a measurement needed them.
    shapes: RefCell<HashMap<String, Rc<Result<Shape, String>>>>,
    /// Each signal's last statistics and their range.
    stats: RefCell<HashMap<String, StatsOf>>,
}

impl Model {
    pub fn new(source: Source) -> Self {
        let names = source.names();
        let end = source.end();
        let view = fit(&source, end);
        Model {
            tree: Scope::build(&names),
            names,
            end,
            view,
            lanes: Vec::new(),
            sigs: HashMap::new(),
            held: Vec::new(),
            cursor_a: None,
            cursor_b: None,
            history: History::new(View::fit(1)),
            looks: PerWindow::default(),
            selected: None,
            csv_unit: 1_000_000_000_000,
            glitches: HashMap::new(),
            compare: None,
            tol: Tolerance::default(),
            tol_text: Default::default(),
            markers: Vec::new(),
            log_path: None,
            windows: 1,
            active: 0,
            plots: Plots::Auto,
            units: HashMap::new(),
            marked: Vec::new(),
            name_widths: NameWidths::default(),
            meters: Vec::new(),
            levels: Vec::new(),
            values: false,
            range: Range::default(),
            shapes: RefCell::default(),
            stats: RefCell::default(),
            source,
        }
    }

    /// Live debugging (P8d): replace the in-memory signals with the
    /// debugger's history so far, reload the shown lanes and recompute the
    /// derived ones.
    pub fn live_refresh(&mut self, sigs: Vec<Sig>, end: Zs) {
        if let Source::Samples { sigs: s, .. } = &mut self.source {
            *s = sigs;
        }
        self.end = end.max(1);
        let names: Vec<String> = self
            .sigs
            .keys()
            .filter(|k| self.names.contains(*k))
            .cloned()
            .collect();
        for s in self.source.load(&names) {
            self.sigs.insert(s.name.clone(), s);
        }
        let derived: Vec<(String, String, (Zs, Zs))> = self
            .lanes
            .iter()
            .filter_map(|l| {
                Some((l.name.clone(), l.expr.clone()?, l.range(self.end)))
            })
            .collect();
        for (name, text, range) in derived {
            let names: Vec<String> = self
                .expr_names()
                .into_iter()
                .filter(|n| *n != name)
                .collect();
            // (a measurement may have nothing to measure yet)
            if let Ok(sig) = Derived::parse(&name, &text, &names)
                .and_then(|d| d.compute(&|n| self.sigs.get(n), range))
            {
                self.sigs.insert(name, sig);
            }
        }
        self.glitches.clear();
        self.forget();
        self.sync_compare();
    }

    /// The signals changed: measure them again.
    fn forget(&self) {
        self.shapes.borrow_mut().clear();
        self.stats.borrow_mut().clear();
    }

    /// A signal's levels and edges.
    pub fn shape(&self, name: &str) -> Rc<Result<Shape, String>> {
        if let Some(s) = self.shapes.borrow().get(name) {
            return s.clone();
        }
        let s = Rc::new(match self.sigs.get(name) {
            Some(sig) => Shape::new(sig, self.end),
            None => Err(format!("`{name}` is not shown")),
        });
        // a signal that is not there (yet) is asked for again
        if self.sigs.contains_key(name) {
            self.shapes.borrow_mut().insert(name.into(), s.clone());
        }
        s
    }

    fn sig(&self, name: &str) -> Result<&Sig, String> {
        self.sigs
            .get(name)
            .ok_or_else(|| format!("`{name}` is not shown"))
    }

    /// The result of a measurement.
    pub fn reading(&self, m: &Meter) -> Result<Reading, String> {
        let sig = self.sig(&m.signal)?;
        let unit = self.unit(&m.signal);
        let at = m.at.max(0.0) as Zs;
        if let Some(to) = m.to {
            let name = m.other.as_ref().unwrap_or(&m.signal);
            let to = to.max(0.0) as Zs;
            return meter::between(
                (sig, unit, at),
                (self.sig(name)?, self.unit(name), to),
            );
        }
        let shape = self.shape(&m.signal);
        let shape = shape.as_ref().as_ref().map_err(String::clone)?;
        meter::read(m.kind, sig, shape, unit, at)
    }

    /// Measurement `k` as ngspice `.meas` lines.
    pub fn meas(&self, k: usize) -> Result<String, String> {
        let m = self.meters.get(k).ok_or("no such measurement")?;
        let other = m.other.as_ref().unwrap_or(&m.signal);
        if let Some(l) = self.lanes.iter().find(|l| {
            l.expr.is_some() && (l.name == m.signal || l.name == *other)
        }) {
            return Err(format!(
                "`{}` is a formula, which ngspice does not know",
                l.name
            ));
        }
        let r = self.reading(m)?;
        let (a, b) = (self.shape(&m.signal), self.shape(other));
        let shape = |s: &Rc<Result<Shape, String>>| match s.as_ref() {
            Ok(s) => s.clone(),
            // flat: two points still work
            Err(_) => Shape {
                low: 0.0,
                high: 0.0,
                edges: Vec::new(),
                bus: false,
            },
        };
        meter::spice(
            m,
            &r,
            (self.sig(&m.signal)?, &shape(&a)),
            (self.sig(other)?, &shape(&b)),
            k + 1,
        )
    }

    /// The range of the table's statistics.
    pub fn stats_range(&self) -> (Zs, Zs) {
        match (self.range, self.cursor_a, self.cursor_b) {
            (Range::Cursors, Some(a), Some(b)) if a != b => {
                (a.min(b), a.max(b))
            }
            (Range::Whole, ..) => (0, self.end),
            _ => (
                self.view.from.max(0.0) as Zs,
                (self.view.to.max(0.0) as Zs).min(self.end),
            ),
        }
    }

    /// The table's cells of lane `i` after its name: at A, at B, B − A,
    /// slope at A, minimum, maximum, peak to peak, average, RMS.
    pub fn values_row(&self, i: usize, from: Zs, to: Zs) -> [String; 9] {
        let mut row: [String; 9] = std::array::from_fn(|_| "-".to_string());
        let Some(l) = self.lanes.get(i) else {
            return row;
        };
        let Some(sig) = self.sigs.get(&l.name) else {
            return row;
        };
        let unit = self.unit(&l.name);
        let num = |v: f64| meter::number(v, unit);
        let at = |t: Option<Zs>| t.and_then(|t| plot::value_at(sig, t));
        for (cell, t) in [(0, self.cursor_a), (1, self.cursor_b)] {
            if let Some(t) = t {
                row[cell] = self.value_text(i, t);
            }
        }
        if let (Some(a), Some(b)) = (at(self.cursor_a), at(self.cursor_b)) {
            row[2] = num(b - a);
        }
        if let Some(s) = self.cursor_a.and_then(|t| meter::slope_at(sig, t)) {
            let per = if unit.is_empty() { "1" } else { unit };
            row[3] = rsvsim_wave::xy::si(s, &format!("{per}/s"));
        }
        let old = self.stats.borrow().get(&l.name).copied();
        let stats = match old {
            Some((a, b, s)) if (a, b) == (from, to) => s,
            _ => {
                let s = Stats::new(sig, from, to).ok();
                self.stats
                    .borrow_mut()
                    .insert(l.name.clone(), (from, to, s));
                s
            }
        };
        if let Some(s) = stats {
            row[4] = num(s.min);
            row[5] = num(s.max);
            row[6] = num(s.max - s.min);
            row[7] = num(s.avg);
            row[8] = num(s.rms);
        }
        row
    }

    /// Measurements and horizontal cursors go with the last lane of their
    /// signal.
    fn tidy(&mut self) {
        let lanes = &self.lanes;
        let shown = |n: &String| lanes.iter().any(|l| l.name == *n);
        self.meters
            .retain(|m| shown(&m.signal) && m.other.as_ref().is_none_or(shown));
        self.levels.retain(|l| shown(&l.signal));
        self.free_unused();
    }

    /// Free the signals that no lane shows, no shown formula reads and the
    /// X-Y panel doesn't draw. They load again when they are needed.
    pub fn free_unused(&mut self) {
        let mut names = self.names.clone();
        names.extend(
            self.sigs
                .keys()
                .filter(|n| !self.names.contains(n))
                .cloned(),
        );
        let mut used: HashSet<String> = self.held.iter().cloned().collect();
        for l in &self.lanes {
            if let Some(text) = &l.expr {
                let others: Vec<String> =
                    names.iter().filter(|n| **n != l.name).cloned().collect();
                if let Ok(d) = Derived::parse(&l.name, text, &others) {
                    used.extend(d.inputs().iter().cloned());
                }
            }
            used.insert(l.name.clone());
        }
        self.sigs.retain(|n, _| used.contains(n));
        self.shapes.borrow_mut().retain(|n, _| used.contains(n));
        self.stats.borrow_mut().retain(|n, _| used.contains(n));
        if let Some(c) = &mut self.compare {
            let shown = |n: &String| self.lanes.iter().any(|l| l.name == *n);
            c.sigs.retain(|n, _| shown(n));
            c.diffs.retain(|n, _| shown(n));
            c.worst.retain(|n, _| shown(n));
        }
    }

    /// Keep these signals loaded for the X-Y panel, whether or not they are
    /// shown, in place of those it had before.
    pub fn hold(&mut self, names: &[String]) {
        if self.held != names {
            self.held = names.to_vec();
            self.free_unused();
        }
    }

    /// The view of the whole run.
    pub fn fit(&self) -> View {
        fit(&self.source, self.end)
    }

    /// Trace names plus derived lane names (what expressions may use).
    pub fn expr_names(&self) -> Vec<String> {
        let mut v = self.names.clone();
        for l in &self.lanes {
            if l.expr.is_some() && !v.contains(&l.name) {
                v.push(l.name.clone());
            }
        }
        v
    }

    /// The signal or derived lane a user means by `name`.
    pub fn full_name(&self, name: &str) -> Result<String, String> {
        let all = self.expr_names();
        rsvsim_wave::resolve_name(all.iter().map(String::as_str), name)
    }

    pub fn load_missing(&mut self, names: &[String]) {
        let missing: Vec<String> = names
            .iter()
            .filter(|n| !self.sigs.contains_key(*n))
            .cloned()
            .collect();
        if !missing.is_empty() {
            for s in self.source.load(&missing) {
                self.sigs.insert(s.name.clone(), s);
            }
        }
    }

    /// Do something with signals that need not be shown. Those that had to be
    /// loaded for it are not kept.
    pub fn with_loaded<T>(
        &mut self,
        names: &[String],
        work: impl FnOnce(&Model) -> T,
    ) -> T {
        let extra: Vec<String> = names
            .iter()
            .filter(|n| !self.sigs.contains_key(*n))
            .cloned()
            .collect();
        self.load_missing(&extra);
        let out = work(self);
        for n in &extra {
            self.sigs.remove(n);
        }
        out
    }

    /// Add (or redefine) a derived lane `name = text`.
    pub fn add_expr(&mut self, name: &str, text: &str) -> Result<(), String> {
        self.add_expr_in(name, text, None)
    }

    /// The unit of a signal: V, A, or what a derived one's formula gives.
    pub fn unit(&self, name: &str) -> &str {
        self.units
            .get(name)
            .map_or_else(|| plot::unit_of(name), String::as_str)
    }

    /// Calculate a formula; measurements read `range`, or the whole run.
    /// `ans` is the calculator's last result.
    pub fn calculate(
        &mut self,
        text: &str,
        range: Option<(Zs, Zs)>,
        ans: Option<Num>,
    ) -> Result<Answer, String> {
        let d = self.formula(text, ans)?;
        self.with_loaded(d.inputs(), |m| {
            d.answer(&|n| m.sigs.get(n), range.unwrap_or((0, m.end)))
        })
    }

    fn formula(&self, text: &str, ans: Option<Num>) -> Result<Derived, String> {
        let vars = ans.map(|v| ("ans".to_string(), v)).into_iter().collect();
        let mut d =
            Derived::parse_with("result", text, &self.expr_names(), &vars)?;
        d.units.clone_from(&self.units);
        Ok(d)
    }

    /// Whether the formula reads a time range.
    pub fn has_measurement(&self, text: &str, ans: Option<Num>) -> bool {
        self.formula(text, ans).is_ok_and(|d| d.measures())
    }

    /// [`Model::add_expr`], its measurements between two times.
    pub fn add_expr_in(
        &mut self,
        name: &str,
        text: &str,
        range: Option<(Zs, Zs)>,
    ) -> Result<(), String> {
        let r = self.derive(name, text, range);
        // what a failed or an earlier formula read
        self.free_unused();
        r
    }

    fn derive(
        &mut self,
        name: &str,
        text: &str,
        range: Option<(Zs, Zs)>,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("give the derived signal a name".into());
        }
        // a derived `clk` would hide the file's `tb.clk` in expressions
        if resolve_name(self.names.iter().map(String::as_str), name).is_ok() {
            return Err(format!(
                "`{name}` is already a signal of the file; pick another name"
            ));
        }
        let names: Vec<String> = self
            .expr_names()
            .into_iter()
            .filter(|n| n != name)
            .collect();
        let mut d = Derived::parse(name, text, &names)?;
        d.units.clone_from(&self.units);
        self.load_missing(d.inputs());
        let range = range.filter(|_| d.measures());
        let get = |n: &str| self.sigs.get(n);
        let whole = range.unwrap_or((0, self.end));
        let unit = match d.answer(&get, whole)? {
            Answer::Number(_, u) | Answer::Wave(_, u) => u,
        };
        let sig = d.compute(&get, whole)?;
        self.units.insert(name.to_string(), unit);
        self.sigs.insert(name.to_string(), sig);
        let range = range.map(|(a, b)| [a as f64, b as f64]);
        if let Some(l) = self.lanes.iter_mut().find(|l| l.name == name) {
            l.expr = Some(text.to_string());
            l.range = range;
        } else {
            let color = self.lanes.len() % PALETTE_LEN;
            self.lanes.push(LaneCfg {
                name: name.to_string(),
                style: auto(),
                color,
                group: None,
                expr: Some(text.to_string()),
                range,
                panel: None,
                window: self.active,
                size: 1.0,
            });
        }
        self.glitches.remove(name);
        self.forget();
        self.sync_compare();
        Ok(())
    }

    /// The next (or previous) time after (before) `from` where the
    /// condition `text` becomes true.
    pub fn search(
        &mut self,
        text: &str,
        from: Zs,
        forward: bool,
    ) -> Result<Option<Zs>, String> {
        let d = Derived::parse("search", text, &self.expr_names())?;
        let sig = self.with_loaded(d.inputs(), |m| {
            d.compute(&|n| m.sigs.get(n), (0, m.end))
        })?;
        Ok(analysis::next_true(&sig, from, forward))
    }

    /// File ▸ Export waves…: the shown lanes at the current zoom as an SVG
    /// plot `width` pixels wide (the same drawing as `rsvsim plot`).
    pub fn export_svg(&self, width: u32) -> Result<String, String> {
        let title = self
            .source
            .path()
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        let marks: Vec<(Zs, String)> =
            [(self.cursor_a, "A"), (self.cursor_b, "B")]
                .into_iter()
                .filter_map(|(t, l)| Some((t?, l.to_string())))
                .collect();
        self.export_range(
            None,
            (self.view.from, self.view.to),
            width,
            &title,
            &marks,
        )
    }

    /// The shown lanes from `from` to `to` (Zs, clipped to the run) as an
    /// SVG plot `width` pixels wide, titled `title` (none when empty): of
    /// `window`, or of all.
    pub fn export_range(
        &self,
        window: Option<usize>,
        (from, to): (f64, f64),
        width: u32,
        title: &str,
        cursors: &[(Zs, String)],
    ) -> Result<String, String> {
        let mut lanes: Vec<plot::Lane> = Vec::new();
        for row in (0..self.windows)
            .filter(|w| window.is_none_or(|x| x == *w))
            .flat_map(|w| self.blocks(w))
        {
            let mut units = Units::default();
            units.of(self.unit(&self.lanes[row[0]].name));
            let mut drawn = row.iter().filter_map(|i| {
                let name = &self.lanes[*i].name;
                Some((*i, name, self.sigs.get(name)?))
            });
            let Some((i, name, sig)) = drawn.next() else {
                continue;
            };
            lanes.push(plot::Lane {
                label: name.clone(),
                sig: sig.clone(),
                style: self.style(i),
                with: drawn
                    .map(|(_, name, sig)| plot::Overlay {
                        label: name.clone(),
                        sig: sig.clone(),
                        axis: units.of(self.unit(name)),
                    })
                    .collect(),
            });
        }
        if lanes.is_empty() {
            return Err("nothing to export: add signals first".into());
        }
        let from = from.max(0.0) as Zs;
        let to = (to.min(self.end as f64) as Zs).max(from + 1);
        let title =
            (!title.trim().is_empty()).then(|| title.trim().to_string());
        Ok(plot::svg(
            &lanes,
            &plot::Options {
                from,
                to,
                width,
                title,
                cursors: cursors.to_vec(),
            },
        ))
    }

    /// Pulses of lane `i` shorter than `shorter_than`; kept for drawing.
    pub fn find_glitches(
        &mut self,
        i: usize,
        shorter_than: Zs,
    ) -> Result<usize, String> {
        let name = self.lanes.get(i).ok_or("select a lane first")?.name.clone();
        let sig = self.sigs.get(&name).ok_or("the lane has no data")?;
        let g = analysis::glitches(sig, shorter_than);
        let n = g.len();
        self.glitches.insert(name, g);
        Ok(n)
    }

    /// Compare with a second file (same lanes, matched by name).
    pub fn open_compare(&mut self, path: &Path) -> Result<(), String> {
        let source = Source::open(path, self.csv_unit)?;
        let names = source.names();
        self.compare = Some(Compare {
            path: path.to_path_buf(),
            source,
            names,
            sigs: HashMap::new(),
            diffs: HashMap::new(),
            worst: HashMap::new(),
            missing: Vec::new(),
        });
        self.sync_compare();
        Ok(())
    }

    /// Bring B's signals and the differences up to date with the lanes.
    pub fn sync_compare(&mut self) {
        let Some(c) = self.compare.as_mut() else {
            return;
        };
        let end = self.end.max(c.source.end());
        let short = self.end.min(c.source.end());
        c.missing.clear();
        let mut seen = std::collections::HashSet::new();
        for l in &self.lanes {
            if !seen.insert(l.name.clone()) {
                continue;
            }
            let b_sig = match &l.expr {
                Some(text) => match Derived::parse(&l.name, text, &c.names) {
                    Ok(d) => {
                        let inputs: Vec<String> = d.inputs().to_vec();
                        let loaded = c.source.load(&inputs);
                        d.compute(
                            &|n| loaded.iter().find(|s| s.name == n),
                            l.range(c.source.end()),
                        )
                        .ok()
                    }
                    Err(_) => None,
                },
                None => match c.sigs.get(&l.name) {
                    Some(s) => Some(s.clone()),
                    None => map_name(&l.name, &c.names)
                        .and_then(|b| c.source.load(&[b]).into_iter().next()),
                },
            };
            match (b_sig, self.sigs.get(&l.name)) {
                (Some(b), Some(a)) => {
                    let real = a.linear || b.linear;
                    // continuous signals end with the shorter file
                    let end = if real { short } else { end };
                    let d = compare::differences(a, &b, (0, end), &self.tol);
                    match compare::largest(a, &b, &d).filter(|_| real) {
                        Some(w) => c.worst.insert(l.name.clone(), w),
                        None => c.worst.remove(&l.name),
                    };
                    c.diffs.insert(l.name.clone(), d);
                    c.sigs.insert(l.name.clone(), b);
                }
                _ => {
                    c.diffs.remove(&l.name);
                    c.worst.remove(&l.name);
                    c.sigs.remove(&l.name);
                    c.missing.push(l.name.clone());
                }
            }
        }
    }

    /// How far values (`1%`, `10mV`) and edges (`50ps`) may be off.
    pub fn set_tolerance(
        &mut self,
        values: &str,
        edges: &str,
    ) -> Result<(), String> {
        let time = match edges.trim() {
            "" => 0,
            t => rsvsim_wave::parse_time(t, self.source.unit(self.csv_unit))?,
        };
        self.tol = Tolerance::parse(values, time)?;
        self.tol_text = (values.trim().into(), edges.trim().into());
        self.sync_compare();
        Ok(())
    }

    /// The largest difference of each analog lane: name, time, value.
    pub fn worst(&self) -> impl Iterator<Item = (&str, Zs, f64)> {
        let mut seen = std::collections::HashSet::new();
        self.lanes
            .iter()
            .filter(move |l| seen.insert(&l.name))
            .filter_map(|l| {
                let (t, by) = self.compare.as_ref()?.worst.get(&l.name)?;
                Some((l.name.as_str(), *t, *by))
            })
    }

    /// The next (previous) start of a difference after (before) `t`, over
    /// all lanes.
    pub fn next_difference(&self, t: Zs, forward: bool) -> Option<Zs> {
        let c = self.compare.as_ref()?;
        let starts = self
            .lanes
            .iter()
            .filter_map(|l| c.diffs.get(&l.name))
            .flatten()
            .map(|d| d.0);
        if forward {
            starts.filter(|s| *s > t).min()
        } else {
            starts.filter(|s| *s < t).max()
        }
    }

    /// How many differing ranges there are in all.
    pub fn difference_count(&self) -> usize {
        self.compare
            .as_ref()
            .map_or(0, |c| c.diffs.values().map(Vec::len).sum())
    }

    /// Read a simulation log as markers (bare times in the file's units).
    pub fn load_log(&mut self, path: &Path) -> Result<usize, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        self.markers =
            analysis::parse_log(&text, self.source.unit(self.csv_unit));
        self.log_path = Some(path.to_path_buf());
        // a run that stops on an error often ends its trace before the
        // message: keep the marker reachable
        if let Some(last) = self.markers.iter().map(|m| m.time).max()
            && last > self.end
        {
            self.end = last;
            self.view.show(0.0, last as f64 * 1.05, last);
        }
        Ok(self.markers.len())
    }

    /// The next (previous) marker at `min_level` or above after (before) `t`.
    pub fn next_marker(
        &self,
        t: Zs,
        forward: bool,
        min_level: Level,
    ) -> Option<Zs> {
        let times = self
            .markers
            .iter()
            .filter(|m| m.level >= min_level)
            .map(|m| m.time);
        if forward {
            times.filter(|m| *m > t).min()
        } else {
            times.filter(|m| *m < t).max()
        }
    }

    /// Add signals (full names) as lanes to the framed window; ones already
    /// shown there are skipped. Other windows can show the same signal.
    pub fn add(&mut self, names: &[String], group: Option<&str>) {
        self.add_styled(names, group, "auto");
    }

    /// Add lanes shown in `style`; a signal already shown in another style
    /// gets a second lane (like `q` next to `q:analog`). Returns how many
    /// lanes are new.
    pub fn add_styled(
        &mut self,
        names: &[String],
        group: Option<&str>,
        style: &str,
    ) -> usize {
        let new: Vec<String> = names
            .iter()
            .filter(|n| {
                !self.lanes.iter().any(|l| {
                    &l.name == *n
                        && l.window == self.active
                        && l.group.as_deref() == group
                        && l.style == style
                })
            })
            .cloned()
            .collect();
        self.push_lanes(new, group, style)
    }

    /// Add lanes, also of signals that are shown already.
    fn push_lanes(
        &mut self,
        new: Vec<String>,
        group: Option<&str>,
        style: &str,
    ) -> usize {
        let before = self.lanes.len();
        let missing: Vec<String> = new
            .iter()
            .filter(|n| !self.sigs.contains_key(*n))
            .cloned()
            .collect();
        for s in self.source.load(&missing) {
            self.sigs.insert(s.name.clone(), s);
        }
        for n in new {
            if self.sigs.contains_key(&n) {
                let color = self.lanes.len() % PALETTE_LEN;
                self.lanes.push(LaneCfg {
                    name: n,
                    style: style.to_string(),
                    color,
                    group: group.map(str::to_string),
                    expr: None,
                    range: None,
                    panel: None,
                    window: self.active,
                    size: 1.0,
                });
            }
        }
        self.sync_compare();
        self.lanes.len() - before
    }

    /// The lane of signal `name` in window `w`.
    pub fn lane_in(&self, name: &str, w: usize) -> Option<usize> {
        self.lanes
            .iter()
            .position(|l| l.name == name && l.window == w)
    }

    /// Choose lane `i`; `more`: together with the ones chosen before.
    pub fn select(&mut self, i: usize, more: bool) {
        let Some(name) = self.lanes.get(i).map(|l| l.name.clone()) else {
            return;
        };
        if !more {
            self.marked = vec![name];
            self.selected = Some(i);
            return;
        }
        if self.marked.is_empty()
            && let Some(l) = self.selected.and_then(|s| self.lanes.get(s))
        {
            self.marked.push(l.name.clone());
        }
        if let Some(k) = self.marked.iter().position(|n| *n == name) {
            self.marked.remove(k);
            if self.selected == Some(i) {
                self.selected = None;
            }
        } else {
            self.marked.push(name);
            self.selected = Some(i);
        }
    }

    /// The lanes chosen together, two or more, that are still there.
    pub fn chosen(&self) -> Vec<&str> {
        let v: Vec<&str> = self
            .marked
            .iter()
            .map(String::as_str)
            .filter(|n| self.lanes.iter().any(|l| l.name == *n))
            .collect();
        if v.len() > 1 { v } else { Vec::new() }
    }

    pub fn is_marked(&self, i: usize) -> bool {
        self.selected == Some(i)
            || self.chosen().contains(&self.lanes[i].name.as_str())
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.lanes.len() {
            self.lanes.remove(i);
            self.selected = match self.selected {
                Some(s) if s == i => None,
                Some(s) if s > i => Some(s - 1),
                s => s,
            };
            self.tidy();
        }
    }

    /// Move lane `i`, with the panel it is in, past its neighbour.
    pub fn move_lane(&mut self, i: usize, up: bool) {
        let Some(window) = self.lanes.get(i).map(|l| l.window) else {
            return;
        };
        let mut blocks = self.blocks(window);
        let Some(k) = blocks.iter().position(|b| b.contains(&i)) else {
            return;
        };
        let to = if up { k.checked_sub(1) } else { Some(k + 1) };
        let Some(to) = to.filter(|t| *t < blocks.len()) else {
            return;
        };
        blocks.swap(k, to);
        let order: Vec<usize> = (0..self.windows)
            .filter(|w| *w != window)
            .flat_map(|w| self.blocks(w))
            .chain(blocks)
            .flatten()
            .collect();
        self.selected = order.iter().position(|o| *o == i);
        self.lanes = order.iter().map(|o| self.lanes[*o].clone()).collect();
    }

    fn is_analog(&self, i: usize) -> bool {
        self.style(i) == Style::Analog
    }

    /// Whether lane `i` can share a panel: a curve of real numbers. Logic
    /// signals stay in rows of their own, unless shown as analog by hand.
    pub fn can_merge(&self, i: usize) -> bool {
        self.is_analog(i)
            && self.lanes.get(i).is_some_and(|l| {
                l.style == "analog"
                    || self.sigs.get(&l.name).is_some_and(is_real)
            })
    }

    /// The rows of a window, top to bottom: the lanes of a
    /// shared analog panel together, every other lane alone.
    pub fn blocks(&self, window: usize) -> Vec<Vec<usize>> {
        let mut out: Vec<Vec<usize>> = Vec::new();
        let mut at: HashMap<u32, usize> = HashMap::new();
        for (i, l) in self.lanes.iter().enumerate() {
            if l.window != window {
                continue;
            }
            if let Some(p) = l.panel.filter(|_| self.can_merge(i)) {
                if let Some(k) = at.get(&p) {
                    out[*k].push(i);
                    continue;
                }
                at.insert(p, out.len());
            }
            out.push(vec![i]);
        }
        out
    }

    /// The lanes drawn in the same panel as lane `i`, itself included.
    pub fn panel_of(&self, i: usize) -> Vec<usize> {
        let Some(l) = self.lanes.get(i) else {
            return Vec::new();
        };
        self.blocks(l.window)
            .into_iter()
            .find(|b| b.contains(&i))
            .unwrap_or_default()
    }

    /// Take lane `i` out of its panel and put it into a
    /// window (one more than there are opens it): before or after the row of lane `next_to`, or at the end.
    /// Returns its new index.
    pub fn place(
        &mut self,
        i: usize,
        next_to: Option<(usize, bool)>,
        window: usize,
    ) -> usize {
        if i >= self.lanes.len() {
            return i;
        }
        // the row's other lanes say where it is
        let target = next_to.and_then(|(j, after)| {
            let row: Vec<usize> =
                self.panel_of(j).into_iter().filter(|k| *k != i).collect();
            let k = if after { row.last() } else { row.first() };
            k.map(|k| (*k, after))
        });
        if next_to.is_some() && target.is_none() {
            return i; // next to itself
        }
        let mut lane = self.lanes.remove(i);
        if lane.panel.is_some() {
            lane.size = 1.0;
        }
        lane.panel = None;
        lane.window = window.min(self.windows);
        let at = match target {
            Some((j, after)) => {
                let j = if j > i { j - 1 } else { j };
                lane.group = self.lanes[j].group.clone();
                j + usize::from(after)
            }
            None => {
                lane.group = None;
                self.lanes.len()
            }
        };
        self.lanes.insert(at, lane);
        self.selected = Some(at);
        self.windows = self.windows.max(window.min(self.windows) + 1);
        at
    }

    /// Draw analog lane `i` in the panel of analog lane `j`. Returns lane
    /// `i`'s new index.
    pub fn merge(&mut self, i: usize, j: usize) -> usize {
        let n = self.lanes.len();
        if i >= n
            || j >= n
            || !self.can_merge(i)
            || !self.can_merge(j)
            || self.panel_of(j).contains(&i)
        {
            return i;
        }
        let id = self.lanes[j].panel.unwrap_or_else(|| self.new_panel());
        self.lanes[j].panel = Some(id);
        let size = self.lanes[j].size;
        let used: Vec<usize> = self
            .panel_of(j)
            .iter()
            .map(|k| self.lanes[*k].color)
            .collect();
        let at = self.place(i, Some((j, true)), self.lanes[j].window);
        self.lanes[at].panel = Some(id);
        self.lanes[at].size = size;
        // curves of one panel must differ in colour
        if used.contains(&self.lanes[at].color)
            && let Some(c) = (0..PALETTE_LEN).find(|c| !used.contains(c))
        {
            self.lanes[at].color = c;
        }
        at
    }

    /// Whether the file's signal `name` is drawn as a curve (loads it).
    pub fn analog_signal(&mut self, name: &str) -> bool {
        self.load_missing(&[name.to_string()]);
        self.sigs.get(name).is_some_and(is_real)
    }

    fn new_panel(&self) -> u32 {
        self.lanes
            .iter()
            .filter_map(|l| l.panel)
            .max()
            .map_or(1, |p| p.saturating_add(1))
    }

    /// Give lane `i` its own panel, below the one it was in.
    pub fn split(&mut self, i: usize) -> usize {
        let Some(l) = self.lanes.get(i) else {
            return i;
        };
        self.place(i, Some((i, true)), l.window)
    }

    /// The analog lane shown above lane `i`'s panel.
    pub fn analog_above(&self, i: usize) -> Option<usize> {
        let blocks = self.blocks(self.lanes.get(i)?.window);
        let k = blocks.iter().position(|b| b.contains(&i))?;
        blocks[..k]
            .iter()
            .rev()
            .map(|b| b[0])
            .find(|j| self.can_merge(*j))
    }

    /// All analog lanes of each window in one panel, or each in its own.
    pub fn merge_all(&mut self, together: bool) {
        for w in 0..self.windows {
            self.merge_in(w, together);
        }
    }

    /// All analog lanes of window `w` in one panel, or each in its own.
    pub fn merge_in(&mut self, w: usize, together: bool) {
        for l in self.lanes.iter_mut().filter(|l| l.window == w) {
            l.panel = None;
        }
        if !together {
            return;
        }
        let names: Vec<usize> = self
            .blocks(w)
            .into_iter()
            .flatten()
            .filter(|i| self.can_merge(*i))
            .collect();
        // merging moves a lane up, behind the ones already merged, so the
        // lanes still to come keep their places
        if let Some((first, rest)) = names.split_first() {
            for i in rest {
                self.merge(*i, *first);
            }
        }
        self.selected = None;
    }

    /// The most windows there can be.
    pub const MAX_WINDOWS: usize = 16;

    /// Open another window, empty and ready for new lanes.
    pub fn add_window(&mut self) {
        if self.windows < Self::MAX_WINDOWS {
            self.active = self.windows;
            self.windows += 1;
            self.use_window(self.active);
        }
    }

    /// Close window `w` with its lanes; the others stay as they are.
    pub fn close_window(&mut self, w: usize) {
        if self.windows < 2 || w >= self.windows {
            return;
        }
        self.selected = self
            .selected
            .filter(|s| self.lanes.get(*s).is_some_and(|l| l.window != w))
            .map(|s| {
                let gone = self.lanes[..s].iter().filter(|l| l.window == w);
                s - gone.count()
            });
        self.lanes.retain(|l| l.window != w);
        self.tidy();
        for l in self.lanes.iter_mut().filter(|l| l.window > w) {
            l.window -= 1;
        }
        self.name_widths.closed(w);
        self.windows -= 1;
        if self.active > w || self.active == self.windows {
            self.active -= 1;
        }
        let now = self.look();
        let look = self.looks.closed(w, self.active, now);
        self.set_look(look);
    }

    fn look(&self) -> Look {
        Look {
            view: self.view,
            cursor_a: self.cursor_a,
            cursor_b: self.cursor_b,
            plots: self.plots,
            history: self.history.clone(),
        }
    }

    /// None: that of a new window, which shows the whole run.
    fn set_look(&mut self, look: Option<Look>) {
        let l = look.unwrap_or_else(|| Look {
            view: self.fit(),
            cursor_a: None,
            cursor_b: None,
            plots: Plots::default(),
            history: History::new(self.fit()),
        });
        self.view = l.view;
        (self.cursor_a, self.cursor_b) = (l.cursor_a, l.cursor_b);
        self.plots = l.plots;
        self.history = l.history;
    }

    /// Bring what window `w` has of its own to hand: `view`, the cursors,
    /// `plots` and `history`.
    pub fn use_window(&mut self, w: usize) {
        if !self.looks.at_hand(w) || self.looks.shared {
            let now = self.look();
            let look = self.looks.go(w, now);
            self.set_look(look);
        }
    }

    /// Give every window the zoom, cursors and `plots` at hand.
    pub fn same_windows(&mut self) {
        let look = self.look();
        let look = self.looks.set(vec![look; self.windows], self.active);
        self.set_look(look);
    }

    /// The way window `w` draws its signals.
    fn plots_of(&self, w: usize) -> Plots {
        if self.looks.at_hand(w) {
            self.plots
        } else {
            self.looks.get(w).map_or(Plots::default(), |l| l.plots)
        }
    }

    fn pane(&self, w: usize) -> Pane {
        let l = if self.looks.at_hand(w) {
            self.look()
        } else {
            match self.looks.get(w) {
                Some(l) => l.clone(),
                None => return Pane::default(),
            }
        };
        Pane {
            view: (l.view != self.fit()).then_some(l.view),
            cursor_a: l.cursor_a.map(|t| t as f64),
            cursor_b: l.cursor_b.map(|t| t as f64),
            plots: l.plots,
        }
    }

    fn look_of(&self, p: &Pane) -> Look {
        let time = |t: Option<f64>| t.map(|t| t.max(0.0).round() as Zs);
        let view = p.view.unwrap_or_else(|| self.fit());
        Look {
            view,
            cursor_a: time(p.cursor_a),
            cursor_b: time(p.cursor_b),
            plots: p.plots,
            history: History::new(view),
        }
    }

    /// The height of a row relative to the others.
    pub fn size(&self, row: &[usize]) -> f32 {
        // a session file can hold anything
        let s = row.first().map_or(1.0, |i| self.lanes[*i].size);
        if s.is_finite() {
            s.clamp(0.05, 50.0)
        } else {
            1.0
        }
    }

    pub fn set_size(&mut self, row: &[usize], size: f32) {
        for i in row {
            self.lanes[*i].size = size;
        }
    }

    pub fn style(&self, i: usize) -> Style {
        let l = &self.lanes[i];
        match self.sigs.get(&l.name) {
            Some(s)
                if l.style == "auto"
                    && self.plots_of(l.window) == Plots::Analog =>
            {
                // (a few changes tell; long all-x or text signals are rare)
                let number =
                    s.changes.iter().take(100).any(|c| c.1.as_f64().is_some());
                resolve_style(
                    s,
                    if number { Style::Analog } else { Style::Auto },
                )
            }
            Some(s) => resolve_style(s, style_of(&l.style)),
            None => Style::Hex,
        }
    }

    /// The lane's value at `t`, as the lane shows it.
    pub fn value_text(&self, i: usize, t: Zs) -> String {
        let l = &self.lanes[i];
        let Some(sig) = self.sigs.get(&l.name) else {
            return String::new();
        };
        lane_value(sig, t, self.style(i), self.unit(&l.name))
    }

    /// The compared file's value of lane `i` at `t`.
    pub fn b_value_text(&self, i: usize, t: Zs) -> Option<String> {
        let sig = self.compare.as_ref()?.sigs.get(&self.lanes.get(i)?.name)?;
        let unit = self.unit(&self.lanes[i].name);
        Some(lane_value(sig, t, self.style(i), unit))
    }

    /// The change of lane `i` nearest to `t`, if within `tol` zs.
    pub fn snap(&self, i: usize, t: f64, tol: f64) -> Option<Zs> {
        let sig = self.sigs.get(&self.lanes.get(i)?.name)?;
        let k = sig.changes.partition_point(|ct| (ct as f64) < t);
        [k.checked_sub(1), Some(k)]
            .into_iter()
            .flatten()
            .filter_map(|k| sig.changes.time(k))
            .map(|ct| (ct, (ct as f64 - t).abs()))
            .filter(|(_, d)| *d <= tol)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ct, _)| ct)
    }

    /// The next (or previous) change of lane `i` after (before) `t`.
    pub fn edge(&self, i: usize, t: Zs, forward: bool) -> Option<Zs> {
        let sig = self.sigs.get(&self.lanes.get(i)?.name)?;
        if forward {
            let k = sig.changes.partition_point(|ct| ct <= t);
            sig.changes.time(k)
        } else {
            let k = sig.changes.partition_point(|ct| ct < t);
            sig.changes.time(k.checked_sub(1)?)
        }
    }

    /// B − A, when both cursors are set.
    pub fn delta(&self) -> Option<(Zs, bool)> {
        match (self.cursor_a, self.cursor_b) {
            (Some(a), Some(b)) => Some((a.abs_diff(b), b >= a)),
            _ => None,
        }
    }

    pub fn session(&self) -> Session {
        Session {
            file: Some(self.source.path().to_path_buf()),
            view: Some(self.view),
            cursor_a: self.cursor_a.map(|t| t as f64),
            cursor_b: self.cursor_b.map(|t| t as f64),
            compare: self.compare.as_ref().map(|c| c.path.clone()),
            tolerance: self.tol_text.0.clone(),
            time_tolerance: self.tol_text.1.clone(),
            log: self.log_path.clone(),
            windows: if self.windows > 1 { self.windows } else { 0 },
            active: self.active,
            plots: self.plots,
            name_widths: self.name_widths.clone(),
            panes: if self.windows > 1 {
                (0..self.windows).map(|w| self.pane(w)).collect()
            } else {
                Vec::new()
            },
            values: self.values,
            lanes: self.lanes.clone(),
            meters: self.meters.clone(),
            levels: self.levels.clone(),
        }
    }

    /// Apply a session. Returns what couldn't be restored, as messages
    /// (lanes the file lacks, expressions that fail, files that are gone).
    pub fn apply(&mut self, s: &Session) -> Vec<String> {
        self.lanes.clear();
        self.selected = None;
        self.glitches.clear();
        self.windows = 1; // while the lanes are added
        self.active = 0;
        self.plots = s.plots;
        self.name_widths = s.name_widths.clone();
        let mut problems = Vec::new();
        let mut missing = Vec::new();
        for l in &s.lanes {
            if let Some(text) = &l.expr {
                let range = l.range.map(|_| l.range(self.end));
                if let Err(e) = self.add_expr_in(&l.name, text, range) {
                    problems.push(format!("{}: {e}", l.name));
                    continue;
                }
            } else if !self.names.contains(&l.name) {
                missing.push(l.name.clone());
                continue;
            } else {
                self.push_lanes(vec![l.name.clone()], None, "auto");
            }
            if let Some(last) = self.lanes.last_mut() {
                last.style = l.style.clone();
                last.color = l.color % PALETTE_LEN;
                last.group = l.group.clone();
                last.panel = l.panel;
                last.window = l.window.min(Self::MAX_WINDOWS - 1);
                last.size = l.size;
            }
        }
        self.values = s.values;
        self.meters = s.meters.clone();
        self.levels = s.levels.clone();
        self.levels.retain(|l| l.value.is_finite());
        self.tidy();
        let used = self.lanes.iter().map(|l| l.window + 1).max();
        self.windows =
            s.windows.clamp(1, Self::MAX_WINDOWS).max(used.unwrap_or(1));
        if !missing.is_empty() {
            problems
                .insert(0, format!("not in this file: {}", missing.join(", ")));
        }
        self.compare = None;
        if let Err(e) = self.set_tolerance(&s.tolerance, &s.time_tolerance) {
            problems.push(e);
        }
        if let Some(p) = &s.compare
            && let Err(e) = self.open_compare(p)
        {
            problems.push(format!("compare: {e}"));
        }
        self.markers.clear();
        self.log_path = None;
        if let Some(p) = &s.log
            && let Err(e) = self.load_log(p)
        {
            problems.push(format!("log: {e}"));
        }
        // an older session has one zoom and pair of cursors for all windows
        let one = Pane {
            view: s.view,
            cursor_a: s.cursor_a,
            cursor_b: s.cursor_b,
            plots: s.plots,
        };
        let looks: Vec<Look> = (0..self.windows)
            .map(|w| match s.panes.get(w) {
                Some(p) => self.look_of(p),
                None if s.panes.is_empty() => self.look_of(&one),
                None => self.look_of(&Pane::default()),
            })
            .collect();
        self.active = s.active.min(self.windows - 1);
        let look = self.looks.set(looks, self.active);
        self.set_look(look);
        problems
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(&self.session())
            .map_err(|e| format!("can't write the session: {e}"))?;
        std::fs::write(path, format!("# rsvsim-vision session\n{text}"))
            .map_err(|e| format!("can't write {}: {e}", path.display()))
    }

    pub fn load_session(path: &Path) -> Result<Session, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// `sig` at `t` as a lane in `style` shows it: analog values rounded, with
/// their unit, on the drawn line between two samples.
pub fn lane_value(sig: &Sig, t: Zs, style: Style, unit: &str) -> String {
    if style == Style::Analog
        && let Some(Val::Real(_)) = sig.at(t)
        && let Some(v) = plot::value_at(sig, t)
    {
        return match unit {
            // "500 m" would read as metres
            "" => plot::short_num(v),
            "%" | "dB" | "°" => format!("{} {unit}", plot::short_num(v)),
            unit => rsvsim_wave::xy::si(v, unit),
        };
    }
    show_value(sig.at(t).as_ref(), style)
}

/// Real numbers (a voltage, a current), not logic values.
fn is_real(sig: &Sig) -> bool {
    sig.linear || matches!(sig.changes.first(), Some((_, Val::Real(_))))
}

/// The units in a panel, in order: each has an axis of its own, and curves
/// of the same unit share it.
#[derive(Default)]
pub struct Units(Vec<String>);

impl Units {
    /// The axis for `unit` (0 is the left one).
    pub fn of(&mut self, unit: &str) -> usize {
        self.0.iter().position(|u| u == unit).unwrap_or_else(|| {
            self.0.push(unit.to_string());
            self.0.len() - 1
        })
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// A value as a lane in `style` shows it.
pub fn show_value(v: Option<&Val>, style: Style) -> String {
    match v {
        None => "-".into(),
        Some(v @ Val::Real(_)) => radix_text(v, Style::Auto),
        Some(v) => match style {
            Style::Digital => radix_text(v, Style::Bin),
            Style::Analog => {
                v.as_f64().map_or_else(|| v.show(), |n| n.to_string())
            }
            s => radix_text(v, s),
        },
    }
}

/// An axis for values from `lo` to `hi`: rounded out to whole steps, with
/// about `n` of them. Returns its ends and ticks.
pub fn y_axis(mut lo: f64, mut hi: f64, n: usize) -> (f64, f64, Vec<f64>) {
    let size = lo.abs().max(hi.abs());
    if hi - lo <= size * 1e-6 {
        // constant but for rounding errors
        let d = (size * 0.1).max(1e-15);
        (lo, hi) = (lo - d, hi + d);
    }
    // a short axis can have less than two round values: use a finer step
    let t = (n..n + 10)
        .map(|n| rsvsim_wave::xy::nice_ticks(lo, hi, n))
        .find(|t| t.len() > 1)
        .unwrap_or_default();
    let step = match t[..] {
        [a, b, ..] => b - a,
        _ => (hi - lo) / 2.0,
    };
    let a = (lo / step + 1e-9).floor();
    let b = (hi / step - 1e-9).ceil();
    let ticks = (0..=(b - a) as usize)
        .map(|k| (a + k as f64) * step)
        .collect();
    (a * step, b * step, ticks)
}

/// A tick's label: all ticks of an axis have the same unit prefix and as
/// many decimals as its step needs.
pub fn tick_text(v: f64, ticks: &[f64], unit: &str) -> String {
    let size = ticks.iter().fold(0.0, |m: f64, t| m.max(t.abs()));
    let step = match ticks {
        [a, b, ..] => b - a,
        _ => size,
    };
    let (scale, prefix) = [
        (1e12, "T"),
        (1e9, "G"),
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
        (1e-12, "p"),
        (1e-15, "f"),
    ]
    .into_iter()
    .find(|(s, _)| size >= *s * 0.9995)
    .filter(|_| !unit.is_empty() || !(1e-2..1e6).contains(&size))
    .unwrap_or((1.0, ""));
    let decimals = (-(step / scale).log10() - 1e-6).ceil().clamp(0.0, 7.0);
    let n = v / scale;
    let n = if n.abs() < step / scale * 1e-6 {
        0.0
    } else {
        n
    };
    let unit = format!("{prefix}{unit}");
    let gap = if unit.is_empty() { "" } else { " " };
    format!("{n:.*}{gap}{unit}", decimals as usize)
}

/// How many lane colours the window has.
pub const PALETTE_LEN: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_steps_back_over_gestures() {
        let v = |a: f64| View {
            from: a,
            to: a + 10.0,
        };
        let mut h = History::new(v(0.0));
        h.note(v(0.0), 0.0);
        assert!(!h.can_go_back());
        // a wheel zoom: many changes close together, one step
        h.note(v(1.0), 1.0);
        h.note(v(2.0), 1.1);
        h.note(v(3.0), 1.2);
        // a drag zoom later
        h.note(v(50.0), 5.0);
        assert_eq!(h.back(), Some(v(3.0)));
        h.note(v(3.0), 5.1); // the app shows it: not a new step
        assert_eq!(h.back(), Some(v(0.0)));
        assert_eq!(h.back(), None);
    }

    const NS: Zs = 1_000_000_000_000;

    fn csv_model() -> Model {
        let sigs = rsvsim_wave::csv::parse(
            "time_ns,a,b\n0,0,1\n10,1,1\n20,0,2\n30,1,3\n",
            NS,
        )
        .unwrap();
        Model::new(Source::Samples {
            about: None,
            path: "t.csv".into(),
            sigs,
        })
    }

    #[test]
    fn a_short_axis_has_round_ticks() {
        let (lo, hi, t) = y_axis(-0.86, 0.999, 3);
        assert_eq!((lo, hi), (-1.0, 1.0));
        assert_eq!(t, [-1.0, -0.5, 0.0, 0.5, 1.0]);
    }

    #[test]
    fn an_unknown_start_does_not_choose_the_style() {
        let mut s = Sig {
            name: "d".into(),
            changes: vec![
                (0, Val::Bits("x".into())),
                (5, Val::Real(0.5)),
                (9, Val::Real(0.7)),
            ]
            .into(),
            linear: false,
        };
        assert_eq!(resolve_style(&s, Style::Auto), Style::Analog);
        let second = |v: &str| {
            vec![(0, Val::Bits("x".into())), (5, Val::Bits(v.into()))]
        };
        s.changes = second("0101").into();
        assert_eq!(resolve_style(&s, Style::Auto), Style::Hex);
        s.changes = second("1").into();
        assert_eq!(resolve_style(&s, Style::Auto), Style::Digital);
    }

    #[test]
    fn tree_from_names() {
        let names: Vec<String> =
            ["TOP.tb.clk", "TOP.tb.dut.q", "TOP.tb.dut.clk", "v(out)"]
                .map(String::from)
                .to_vec();
        let t = Scope::build(&names);
        assert_eq!(t.signals, [("v(out)".to_string(), "v(out)".to_string())]);
        let tb = &t.scopes["TOP"].scopes["tb"];
        assert_eq!(tb.signals[0].0, "clk");
        assert_eq!(
            tb.scopes["dut"].all_signals(),
            ["TOP.tb.dut.q", "TOP.tb.dut.clk"]
        );
        assert!(t.matches("DUT.Q"));
        assert!(!tb.scopes["dut"].matches("nothing"));
    }

    #[test]
    fn zoom_and_pan_stay_inside() {
        let end = 100 * NS;
        let mut v = View::fit(end);
        v.zoom(0.5, 50.0 * NS as f64, end);
        assert_eq!((v.from, v.to), (25.0 * NS as f64, 75.0 * NS as f64));
        v.pan(-1.0, end);
        assert_eq!(v.from, 0.0);
        assert!((v.span() - 50.0 * NS as f64).abs() < 1.0);
        v.zoom(100.0, 0.0, end);
        assert!(v.span() <= 120.0 * NS as f64);
        let x = v.t_to_x(v.from + v.span() / 2.0, 100.0, 800.0);
        assert!((x - 500.0).abs() < 0.01);
        assert!(
            (v.x_to_t(500.0, 100.0, 800.0) - (v.from + v.span() / 2.0)).abs()
                < 1e3
        );
    }

    #[test]
    fn lanes_cursors_and_edges() {
        let mut m = csv_model();
        assert_eq!(m.end, 30 * NS);
        m.add(&["a".into(), "b".into(), "nope".into()], None);
        assert_eq!(m.lanes.len(), 2, "unknown names are skipped");
        m.add(&["a".into()], None);
        assert_eq!(m.lanes.len(), 2, "no duplicates");
        assert_eq!(m.style(0), Style::Analog);
        assert_eq!(m.value_text(1, 25 * NS), "2.5");
        assert_eq!(m.snap(0, 9.0 * NS as f64, 2.0 * NS as f64), Some(10 * NS));
        assert_eq!(m.snap(0, 15.0 * NS as f64, 2.0 * NS as f64), None);
        assert_eq!(m.edge(0, 10 * NS, true), Some(20 * NS));
        assert_eq!(m.edge(0, 10 * NS, false), Some(0));
        m.cursor_a = Some(30 * NS);
        m.cursor_b = Some(10 * NS);
        assert_eq!(m.delta(), Some((20 * NS, false)));
        m.selected = Some(1);
        m.move_lane(1, true);
        assert_eq!(m.lanes[0].name, "b");
        m.remove(0);
        assert_eq!(m.selected, None);
    }

    #[test]
    fn sessions_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let mut m = csv_model();
        m.add(&["a".into(), "b".into()], Some("grp"));
        m.lanes[1].style = "dec".into();
        m.cursor_a = Some(5 * NS);
        m.view.zoom(0.5, 0.0, m.end);
        let p = d.path().join("s.toml");
        m.save(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            text.contains("[[lane]]") && text.contains("group = \"grp\""),
            "{text}"
        );
        let mut s = Model::load_session(&p).unwrap();
        s.lanes.push(LaneCfg {
            name: "gone".into(),
            style: auto(),
            color: 0,
            group: None,
            expr: None,
            range: None,
            panel: None,
            window: 0,
            size: 1.0,
        });
        let mut m2 = csv_model();
        assert_eq!(m2.apply(&s), ["not in this file: gone"]);
        assert_eq!(m2.lanes, m.lanes);
        assert_eq!(m2.view, m.view);
        assert_eq!(m2.cursor_a, Some(5 * NS));
        assert_eq!(
            session_path(Path::new("x/w.vcd")),
            PathBuf::from("x/w.vcd.vision.toml")
        );
    }

    fn trace(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    const VCD_A: &str = "$timescale 1ns $end\n$scope module tb $end\n\
        $var wire 1 ! clk $end\n$var wire 4 \" q [3:0] $end\n$upscope $end\n\
        $enddefinitions $end\n#0\n0!\nb0000 \"\n#10\n1!\nb0001 \"\n#11\n0!\n\
        #20\n1!\nb0010 \"\n#30\n0!\nb0011 \"\n#40\n";

    fn vcd_model(dir: &Path) -> Model {
        let p = trace(dir, "a.vcd", VCD_A);
        Model::new(Source::open(&p, NS).unwrap())
    }

    /// The signals in memory, sorted.
    fn loaded(m: &Model) -> Vec<&str> {
        let mut v: Vec<&str> = m.sigs.keys().map(String::as_str).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn signals_that_nothing_uses_are_freed() {
        let d = tempfile::tempdir().unwrap();
        let mut m = vcd_model(d.path());
        m.add(&["tb.clk".into(), "tb.q".into()], None);
        m.add_expr("q2", "q * 2").unwrap();
        m.open_compare(&trace(d.path(), "b.vcd", VCD_A)).unwrap();
        // the formula still reads q
        m.remove(1);
        assert_eq!(loaded(&m), ["q2", "tb.clk", "tb.q"]);
        assert_eq!(m.compare.as_ref().unwrap().sigs.len(), 2);
        m.remove(1);
        assert_eq!(loaded(&m), ["tb.clk"]);
        assert_eq!(m.compare.as_ref().unwrap().sigs.len(), 1);
        // shown in a second window
        m.add_window();
        m.active = 1;
        m.add(&["tb.clk".into()], None);
        m.remove(0);
        assert_eq!(loaded(&m), ["tb.clk"]);
        // the X-Y panel
        m.hold(&["tb.clk".into(), "tb.q".into()]);
        m.load_missing(&["tb.q".into()]);
        m.remove(0);
        assert_eq!(loaded(&m), ["tb.clk", "tb.q"]);
        m.hold(&[]);
        assert!(loaded(&m).is_empty());
        // questions and formulas that fail leave nothing behind
        m.search("q == 2", 0, true).unwrap();
        m.calculate("avg(q)", None, None).unwrap();
        assert!(m.add_expr("w", "rise(q, clk, 3)").is_err());
        assert!(loaded(&m).is_empty());
        // and a freed signal comes back
        m.add(&["tb.q".into()], None);
        assert_eq!(m.value_text(0, 25 * NS), "2");
    }

    #[test]
    fn shown_samples_are_not_copied() {
        let d = tempfile::tempdir().unwrap();
        let p = trace(d.path(), "a.csv", "time_ns,a\n0,1.5\n1,2.5\n");
        let mut m = Model::new(Source::open(&p, NS).unwrap());
        m.add(&["a".into()], None);
        let Source::Samples { sigs, .. } = &m.source else {
            panic!("a CSV has samples");
        };
        let shown = &m.sigs["a"].changes;
        assert_eq!(sigs[0].changes.place(), shown.place());
    }

    #[test]
    fn derived_lanes_search_and_glitches() {
        let d = tempfile::tempdir().unwrap();
        let mut m = vcd_model(d.path());
        m.add(&["tb.clk".into(), "tb.q".into()], None);
        m.add_expr("q2", "q * 2").unwrap();
        assert_eq!(m.lanes[2].expr.as_deref(), Some("q * 2"));
        assert_eq!(m.value_text(2, 25 * NS), "4");
        // derived lanes may use derived lanes
        m.add_expr("big", "q2 > 3").unwrap();
        assert_eq!(m.value_text(3, 25 * NS), "1");
        assert!(
            m.add_expr("clk", "q")
                .unwrap_err()
                .contains("already a signal")
        );
        assert!(
            m.add_expr("x", "nosuch + 1")
                .unwrap_err()
                .contains("nosuch")
        );
        // redefining keeps one lane
        m.add_expr("q2", "q + 2").unwrap();
        assert_eq!(m.lanes.iter().filter(|l| l.name == "q2").count(), 1);
        assert_eq!(m.value_text(2, 25 * NS), "4");
        assert_eq!(m.search("q == 2", 0, true).unwrap(), Some(20 * NS));
        assert_eq!(m.search("q == 2", 20 * NS, true).unwrap(), None);
        assert_eq!(m.search("clk", 15 * NS, false).unwrap(), Some(10 * NS));
        assert!(m.search("q ==", 0, true).is_err());
        assert_eq!(m.find_glitches(0, 2 * NS).unwrap(), 1);
        assert_eq!(m.glitches["tb.clk"], [(10 * NS, 11 * NS)]);
        assert!(m.find_glitches(9, NS).is_err());
    }

    #[test]
    fn compare_and_log_markers() {
        let d = tempfile::tempdir().unwrap();
        let mut m = vcd_model(d.path());
        m.add(&["tb.q".into(), "tb.clk".into()], None);
        m.add_expr("q1", "q + 1").unwrap();
        // B: another top scope name and q differs from 20 ns to 30 ns
        let b = trace(
            d.path(),
            "b.vcd",
            &VCD_A
                .replace("module tb", "module top")
                .replace("b0010", "b0110"),
        );
        m.open_compare(&b).unwrap();
        let c = m.compare.as_ref().unwrap();
        assert!(c.missing.is_empty(), "{:?}", c.missing);
        assert_eq!(c.diffs["tb.q"], [(20 * NS, 30 * NS)]);
        assert_eq!(c.diffs["q1"], [(20 * NS, 30 * NS)]);
        assert!(c.diffs["tb.clk"].is_empty());
        assert_eq!(m.difference_count(), 2);
        assert_eq!(m.next_difference(0, true), Some(20 * NS));
        assert_eq!(m.next_difference(20 * NS, true), None);
        assert_eq!(m.next_difference(40 * NS, false), Some(20 * NS));
        assert_eq!(
            map_name("tb.dut.q", &["top.dut.q".into()]).as_deref(),
            Some("top.dut.q")
        );
        assert_eq!(map_name("tb.z", &["top.q".into()]), None);
        assert!(m.open_compare(Path::new("/nonexistent.vcd")).is_err());

        let log = trace(
            d.path(),
            "run.log",
            "[12] %Warning: tb.sv:8: w\n[22] %Error: tb.sv:9: e\n[30] note\n",
        );
        assert_eq!(m.load_log(&log).unwrap(), 3);
        assert_eq!(m.markers[1].time, 22 * NS);
        assert_eq!(m.next_marker(0, true, Level::Error), Some(22 * NS));
        assert_eq!(m.next_marker(0, true, Level::Info), Some(12 * NS));
        assert_eq!(
            m.next_marker(30 * NS, false, Level::Warning),
            Some(22 * NS)
        );

        // all of it survives a session
        let sp = d.path().join("s.toml");
        m.save(&sp).unwrap();
        let s = Model::load_session(&sp).unwrap();
        let mut m2 = vcd_model(d.path());
        assert!(m2.apply(&s).is_empty());
        assert_eq!(m2.lanes, m.lanes);
        assert_eq!(m2.difference_count(), 2);
        assert_eq!(m2.markers.len(), 3);
        // and what can't be restored is reported
        std::fs::remove_file(&log).unwrap();
        let mut bad = s;
        bad.lanes.push(LaneCfg {
            name: "oops".into(),
            style: auto(),
            color: 0,
            group: None,
            expr: Some("q +".into()),
            range: None,
            panel: None,
            window: 0,
            size: 1.0,
        });
        let problems = m2.apply(&bad);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems[0].starts_with("oops:") && problems[1].starts_with("log:")
        );
    }

    fn four() -> Model {
        let sigs = rsvsim_wave::csv::parse(
            "time_ns,a,b,c,d\n0,0,1,2,3\n10,1,2,3,4\n",
            NS,
        )
        .unwrap();
        let mut m = Model::new(Source::Samples {
            about: None,
            path: "t.csv".into(),
            sigs,
        });
        let names = m.names.clone();
        m.add(&names, None);
        m
    }

    fn rows(m: &Model, window: usize) -> String {
        let row = |b: &Vec<usize>| {
            b.iter()
                .map(|i| m.lanes[*i].name.as_str())
                .collect::<String>()
        };
        let all: Vec<String> = m.blocks(window).iter().map(row).collect();
        all.join(" ")
    }

    #[test]
    fn panels_merge_split_and_move() {
        let mut m = four();
        assert_eq!(rows(&m, 0), "a b c d");
        assert_eq!(m.merge(3, 0), 1); // d to a
        assert_eq!(rows(&m, 0), "ad b c");
        assert_eq!(m.merge(1, 0), 1); // already there
        m.move_lane(0, false);
        assert_eq!(rows(&m, 0), "b ad c");
        assert_eq!(m.selected, Some(1));
        assert_eq!(m.analog_above(3), Some(1));
        m.split(1); // a
        assert_eq!(rows(&m, 0), "b d a c");
        m.split(1); // d was alone
        assert_eq!(rows(&m, 0), "b d a c");
        m.merge_all(true);
        assert_eq!(rows(&m, 0), "bdac");
        // a lane shown as digital leaves the panel, and comes back
        m.lanes[1].style = "hex".into();
        assert_eq!(rows(&m, 0), "bac d");
        m.lanes[1].style = "auto".into();
        assert_eq!(rows(&m, 0), "bdac");
        m.merge_all(false);
        assert_eq!(rows(&m, 0), "b d a c");
    }

    #[test]
    fn analog_runs_compare_with_a_tolerance() {
        let d = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let p = d.path().join(name);
            std::fs::write(&p, text).unwrap();
            p
        };
        let a = file("a.csv", "time_ns,v(o)\n0,0\n10,1\n40,1\n");
        let b = file("b.csv", "time_ns,v(o)\n0,0\n4,0.4\n10,1.02\n40,1.02\n");
        let mut m = Model::new(Source::open(&a, NS).unwrap());
        m.add(&["v(o)".into()], None);
        m.open_compare(&b).unwrap();
        assert_eq!(m.difference_count(), 1);
        let (name, _, by) = m.worst().next().unwrap();
        assert_eq!(name, "v(o)");
        assert!((by - 0.02).abs() < 1e-9);
        m.set_tolerance("5%", "").unwrap();
        assert_eq!(m.difference_count(), 0);
        assert!(m.worst().next().is_none());
        assert!(m.set_tolerance("x", "").is_err());
        assert!(m.set_tolerance("5%", "soon").is_err());
        // kept with the session
        let s = m.session();
        assert_eq!(s.tolerance, "5%");
        m.set_tolerance("", "").unwrap();
        assert_eq!(m.difference_count(), 1);
        assert!(m.apply(&s).is_empty());
        assert_eq!(m.difference_count(), 0);
    }

    #[test]
    fn merged_curves_differ_in_colour() {
        let mut m = four();
        m.lanes[1].color = 0;
        let i = m.merge(1, 0);
        assert_ne!(m.lanes[i].color, m.lanes[0].color);
    }

    #[test]
    fn two_windows_and_their_session() {
        let mut m = four();
        m.merge(1, 0);
        let i = m.place(2, None, 1);
        let j = m.place(2, None, 1);
        assert_eq!((i, j), (3, 3));
        m.merge(3, 2);
        assert_eq!(m.windows, 2);
        m.set_size(&[2, 3], 2.5);
        assert_eq!((rows(&m, 0), rows(&m, 1)), ("ab".into(), "cd".into()));
        // both windows of the exported plot
        let svg = m.export_svg(800).unwrap();
        assert_eq!(svg.matches("class=\"analog\"").count(), 4);
        assert_eq!(svg.matches("class=\"lane\"").count(), 2);

        m.plots = Plots::Digital;
        let text = toml::to_string_pretty(&m.session()).unwrap();
        let mut n = four();
        assert!(n.apply(&toml::from_str(&text).unwrap()).is_empty());
        assert_eq!((rows(&n, 0), rows(&n, 1)), ("ab".into(), "cd".into()));
        assert!(n.windows == 2 && n.plots == Plots::Digital);
        assert_eq!(n.size(&[2, 3]), 2.5);
        // a closed window takes its lanes along
        n.selected = Some(2);
        n.close_window(0);
        assert_eq!((rows(&n, 0), rows(&n, 1)), ("cd".into(), "".into()));
        assert_eq!((n.windows, n.selected), (1, Some(0)));
    }

    #[test]
    fn fit_starts_at_the_first_sample() {
        let sigs =
            rsvsim_wave::csv::parse("time_ns,a\n90,0\n100,1\n", NS).unwrap();
        let m = Model::new(Source::Samples {
            about: None,
            path: "t.csv".into(),
            sigs,
        });
        assert_eq!(m.fit(), m.view);
        assert_eq!((m.view.from, m.view.to), (90e12, 100e12));
    }

    #[test]
    fn axis_ticks() {
        let (lo, hi, t) = y_axis(0.36, 0.91, 6);
        assert_eq!((lo, t.len()), (t[0], 8));
        assert!(lo <= 0.36 && hi >= 0.91);
        assert_eq!(tick_text(t[0], &t, "V"), "0.3 V");
        let (_, _, t) = y_axis(-2e-6, 5e-6, 4);
        assert_eq!(tick_text(0.0, &t, "A"), "0 µA");
        // a constant with rounding noise
        let (lo, hi, t) = y_axis(1.2, 1.2 + 1e-15, 5);
        assert!(lo < 1.2 && hi > 1.2 && t.len() < 12, "{t:?}");
        let (lo, hi, _) = y_axis(0.0, 0.0, 5);
        assert!(lo < hi);
    }

    #[test]
    fn analog_values_lie_on_the_curve() {
        let mut m = four();
        assert_eq!(m.value_text(0, 5 * NS), "0.5");
        m.lanes[0].style = "hex".into();
        assert_eq!(m.value_text(0, 5 * NS), "0");
    }

    #[test]
    fn windows_open_and_close() {
        let mut m = four();
        m.place(3, None, 1); // d
        m.add_window();
        assert_eq!((m.windows, m.active), (3, 2));
        m.add_styled(&["d".into()], None, "hex"); // into the new window
        m.place(2, None, 2); // c
        let all =
            |m: &Model| (0..m.windows).map(|w| rows(m, w)).collect::<Vec<_>>();
        assert_eq!(all(&m), ["a b", "d", "d c"]);
        m.close_window(1);
        assert_eq!(all(&m), ["a b", "d c"]);
        assert_eq!(m.active, 1);
        m.close_window(0);
        assert_eq!(all(&m).len(), 1);
        m.close_window(0); // the last one stays
        assert_eq!(m.windows, 1);
        for _ in 0..20 {
            m.add_window();
        }
        assert_eq!(m.windows, Model::MAX_WINDOWS);
    }

    #[test]
    fn logic_signals_never_merge() {
        let mut m = four();
        for name in ["a", "c"] {
            let sig = m.sigs.get_mut(name).unwrap();
            sig.linear = false;
            sig.changes = vec![(0, Val::Bits("1".into()))].into();
        }
        m.plots = Plots::Analog;
        m.merge_all(true);
        assert_eq!(rows(&m, 0), "a bd c");
        assert_eq!(m.merge(0, 1), 0);
        assert_eq!(rows(&m, 0), "a bd c");
    }
}
