//! The viewer's state, without any drawing (so it is unit-tested): the
//! signal tree, the visible time window, lanes and groups, the two cursors,
//! edge snapping, sessions saved as TOML, and the analysis tools (P8c):
//! derived signals, search, glitches, a second trace to compare with, and
//! markers from a simulation log.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use rsvsim_wave::{
    Sig, Source, Val, Zs,
    analysis::{self, Level, Marker},
    expr::Derived,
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

/// What a session file holds.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// A simulation log to show as markers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<PathBuf>,
    #[serde(default, rename = "lane")]
    pub lanes: Vec<LaneCfg>,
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

/// `wave.vcd` → `wave.vcd.vision.toml`: the session that opens with it.
pub fn session_path(trace: &Path) -> PathBuf {
    let mut s = trace.as_os_str().to_owned();
    s.push(".vision.toml");
    PathBuf::from(s)
}

/// The whole viewer state.
pub struct Model {
    pub source: Source,
    pub tree: Scope,
    pub names: Vec<String>,
    pub end: Zs,
    pub view: View,
    pub lanes: Vec<LaneCfg>,
    pub sigs: HashMap<String, Sig>,
    pub cursor_a: Option<Zs>,
    pub cursor_b: Option<Zs>,
    /// The lane that keyboard commands (next edge, radix) act on.
    pub selected: Option<usize>,
    /// Zs per unit for CSV files without a unit (also bare log times).
    pub csv_unit: Zs,
    /// Glitches found per lane name.
    pub glitches: HashMap<String, Vec<(Zs, Zs)>>,
    pub compare: Option<Compare>,
    pub markers: Vec<Marker>,
    pub log_path: Option<PathBuf>,
}

impl Model {
    pub fn new(source: Source) -> Self {
        let names = source.names();
        let end = source.end();
        Model {
            tree: Scope::build(&names),
            names,
            end,
            view: View::fit(end),
            lanes: Vec::new(),
            sigs: HashMap::new(),
            cursor_a: None,
            cursor_b: None,
            selected: None,
            csv_unit: 1_000_000_000_000,
            glitches: HashMap::new(),
            compare: None,
            markers: Vec::new(),
            log_path: None,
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
        let derived: Vec<(String, String)> = self
            .lanes
            .iter()
            .filter_map(|l| l.expr.clone().map(|e| (l.name.clone(), e)))
            .collect();
        for (name, text) in derived {
            let names: Vec<String> = self
                .expr_names()
                .into_iter()
                .filter(|n| *n != name)
                .collect();
            if let Ok(d) = Derived::parse(&name, &text, &names) {
                let sig = d.compute(&|n| self.sigs.get(n));
                self.sigs.insert(name, sig);
            }
        }
        self.glitches.clear();
        self.sync_compare();
    }

    /// Trace names plus derived lane names (what expressions may use).
    fn expr_names(&self) -> Vec<String> {
        let mut v = self.names.clone();
        for l in &self.lanes {
            if l.expr.is_some() && !v.contains(&l.name) {
                v.push(l.name.clone());
            }
        }
        v
    }

    fn load_missing(&mut self, names: &[String]) {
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

    /// Add (or redefine) a derived lane `name = text`.
    pub fn add_expr(&mut self, name: &str, text: &str) -> Result<(), String> {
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
        let d = Derived::parse(name, text, &names)?;
        self.load_missing(d.inputs());
        let sig = d.compute(&|n| self.sigs.get(n));
        self.sigs.insert(name.to_string(), sig);
        if let Some(l) = self.lanes.iter_mut().find(|l| l.name == name) {
            l.expr = Some(text.to_string());
        } else {
            let color = self.lanes.len() % PALETTE_LEN;
            self.lanes.push(LaneCfg {
                name: name.to_string(),
                style: auto(),
                color,
                group: None,
                expr: Some(text.to_string()),
            });
        }
        self.glitches.remove(name);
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
        self.load_missing(d.inputs());
        let sig = d.compute(&|n| self.sigs.get(n));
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
        self.export_range(self.view.from, self.view.to, width, &title, &marks)
    }

    /// The shown lanes from `from` to `to` (Zs, clipped to the run) as an
    /// SVG plot `width` pixels wide, titled `title` (none when empty).
    pub fn export_range(
        &self,
        from: f64,
        to: f64,
        width: u32,
        title: &str,
        cursors: &[(Zs, String)],
    ) -> Result<String, String> {
        let lanes: Vec<plot::Lane> = self
            .lanes
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                Some(plot::Lane {
                    label: l.name.clone(),
                    sig: self.sigs.get(&l.name)?.clone(),
                    style: self.style(i),
                })
            })
            .collect();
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
                        Some(
                            d.compute(&|n| loaded.iter().find(|s| s.name == n)),
                        )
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
                    c.diffs.insert(
                        l.name.clone(),
                        analysis::differences(a, &b, end),
                    );
                    c.sigs.insert(l.name.clone(), b);
                }
                _ => {
                    c.diffs.remove(&l.name);
                    c.sigs.remove(&l.name);
                    c.missing.push(l.name.clone());
                }
            }
        }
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

    /// Add signals (full names) as lanes; already shown ones are skipped.
    pub fn add(&mut self, names: &[String], group: Option<&str>) {
        self.add_styled(names, group, "auto");
    }

    /// Add lanes shown in `style`; a signal already shown in another style
    /// gets a second lane (like `q` next to `q:analog`).
    pub fn add_styled(
        &mut self,
        names: &[String],
        group: Option<&str>,
        style: &str,
    ) {
        let new: Vec<String> = names
            .iter()
            .filter(|n| {
                !self.lanes.iter().any(|l| {
                    &l.name == *n
                        && l.group.as_deref() == group
                        && l.style == style
                })
            })
            .cloned()
            .collect();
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
                });
            }
        }
        self.sync_compare();
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.lanes.len() {
            self.lanes.remove(i);
            self.selected = match self.selected {
                Some(s) if s == i => None,
                Some(s) if s > i => Some(s - 1),
                s => s,
            };
        }
    }

    pub fn move_lane(&mut self, i: usize, up: bool) {
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        if let Some(j) = j
            && j < self.lanes.len()
        {
            self.lanes.swap(i, j);
            self.selected = Some(j);
        }
    }

    pub fn style(&self, i: usize) -> Style {
        let l = &self.lanes[i];
        match self.sigs.get(&l.name) {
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
        show_value(sig.at(t), self.style(i))
    }

    /// The compared file's value of lane `i` at `t`.
    pub fn b_value_text(&self, i: usize, t: Zs) -> Option<String> {
        let sig = self.compare.as_ref()?.sigs.get(&self.lanes.get(i)?.name)?;
        Some(show_value(sig.at(t), self.style(i)))
    }

    /// The change of lane `i` nearest to `t`, if within `tol` zs.
    pub fn snap(&self, i: usize, t: f64, tol: f64) -> Option<Zs> {
        let sig = self.sigs.get(&self.lanes.get(i)?.name)?;
        let k = sig.changes.partition_point(|(ct, _)| (*ct as f64) < t);
        [k.checked_sub(1), Some(k)]
            .into_iter()
            .flatten()
            .filter_map(|k| sig.changes.get(k).map(|c| c.0))
            .map(|ct| (ct, (ct as f64 - t).abs()))
            .filter(|(_, d)| *d <= tol)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ct, _)| ct)
    }

    /// The next (or previous) change of lane `i` after (before) `t`.
    pub fn edge(&self, i: usize, t: Zs, forward: bool) -> Option<Zs> {
        let sig = self.sigs.get(&self.lanes.get(i)?.name)?;
        if forward {
            let k = sig.changes.partition_point(|(ct, _)| *ct <= t);
            sig.changes.get(k).map(|c| c.0)
        } else {
            let k = sig.changes.partition_point(|(ct, _)| *ct < t);
            k.checked_sub(1)
                .and_then(|k| sig.changes.get(k))
                .map(|c| c.0)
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
            log: self.log_path.clone(),
            lanes: self.lanes.clone(),
        }
    }

    /// Apply a session. Returns what couldn't be restored, as messages
    /// (lanes the file lacks, expressions that fail, files that are gone).
    pub fn apply(&mut self, s: &Session) -> Vec<String> {
        self.lanes.clear();
        self.selected = None;
        self.glitches.clear();
        let mut problems = Vec::new();
        let mut missing = Vec::new();
        for l in &s.lanes {
            if let Some(text) = &l.expr {
                if let Err(e) = self.add_expr(&l.name, text) {
                    problems.push(format!("{}: {e}", l.name));
                    continue;
                }
            } else if !self.names.contains(&l.name) {
                missing.push(l.name.clone());
                continue;
            } else {
                self.add(std::slice::from_ref(&l.name), l.group.as_deref());
            }
            if let Some(last) = self.lanes.last_mut() {
                last.style = l.style.clone();
                last.color = l.color % PALETTE_LEN;
                last.group = l.group.clone();
            }
        }
        if !missing.is_empty() {
            problems
                .insert(0, format!("not in this file: {}", missing.join(", ")));
        }
        self.compare = None;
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
        if let Some(v) = s.view {
            self.view = v;
        }
        self.cursor_a = s.cursor_a.map(|t| t.max(0.0).round() as Zs);
        self.cursor_b = s.cursor_b.map(|t| t.max(0.0).round() as Zs);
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
            path: "t.csv".into(),
            sigs,
        })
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
        assert_eq!(m.value_text(1, 25 * NS), "2");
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
        });
        let problems = m2.apply(&bad);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems[0].starts_with("oops:") && problems[1].starts_with("log:")
        );
    }
}
