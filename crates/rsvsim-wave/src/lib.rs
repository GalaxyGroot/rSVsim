//! Waveform data for rsvsim (P5b, P8): reading VCD/FST traces (`wellen`),
//! CSV files and ngspice raw files, times and values (`trace`), and plots as SVG, HTML or PNG
//! (`plot`). Shared by `rsvsim wave`, `rsvsim plot`, `rsvsim debug` and the
//! `rsvsim-vision` window.

mod trace;

pub mod analysis;
pub mod banner;
pub mod compare;
pub mod convert;
pub mod csv;
pub mod data;
pub mod expr;
pub mod eye;
pub mod func;
pub mod history;
pub mod measure;
pub mod meter;
pub mod param;
pub mod peaks;
pub mod plot;
pub mod raw;
pub mod samples;
pub mod spectrum;
pub mod spice_meas;
pub mod sweep;
pub mod vector;
pub mod xy;

pub use trace::*;

/// Any waveform file rsvsim reads: a VCD/FST trace (signals loaded on
/// demand) or samples from a CSV or ngspice raw file (all in memory).
pub enum Source {
    Trace(Box<Trace>),
    Samples {
        path: std::path::PathBuf,
        sigs: Vec<Sig>,
        /// The analysis and when it ran (ngspice raw files).
        about: Option<String>,
    },
}

impl Source {
    /// Open by extension: `.csv`, `.raw`, else a VCD/FST trace. `csv_unit`:
    /// zs per time unit for a CSV whose time column names none.
    pub fn open(path: &std::path::Path, csv_unit: Zs) -> Result<Self, String> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        Ok(match ext.as_str() {
            "csv" => Source::Samples {
                path: path.to_path_buf(),
                sigs: csv::read(path, csv_unit)?,
                about: None,
            },
            "raw" => {
                let (sigs, about) = raw::read_transient(path)?;
                Source::Samples {
                    path: path.to_path_buf(),
                    sigs,
                    about: Some(about),
                }
            }
            _ => Source::Trace(Box::new(Trace::open(path)?)),
        })
    }

    pub fn path(&self) -> &std::path::Path {
        match self {
            Source::Trace(t) => &t.path,
            Source::Samples { path, .. } => path,
        }
    }

    /// A heading for the plot, if the file tells what it holds.
    pub fn about(&self) -> Option<&str> {
        match self {
            Source::Trace(_) => None,
            Source::Samples { about, .. } => about.as_deref(),
        }
    }

    pub fn names(&self) -> Vec<String> {
        match self {
            Source::Trace(t) => t.names().map(str::to_string).collect(),
            Source::Samples { sigs, .. } => {
                sigs.iter().map(|s| s.name.clone()).collect()
            }
        }
    }

    /// The last time in the file.
    pub fn end(&self) -> Zs {
        match self {
            Source::Trace(t) => t.end(),
            Source::Samples { sigs, .. } => sigs
                .iter()
                .filter_map(|s| s.changes.last().map(|c| c.0))
                .max()
                .unwrap_or(0),
        }
    }

    /// Zeptoseconds per time unit (traces), for reading bare numbers.
    pub fn unit(&self, csv_unit: Zs) -> Zs {
        match self {
            Source::Trace(t) => t.unit,
            Source::Samples { .. } => csv_unit,
        }
    }

    /// Load signals by full name (unknown names are skipped).
    pub fn load(&mut self, names: &[String]) -> Vec<Sig> {
        match self {
            Source::Trace(t) => t.load(names),
            Source::Samples { sigs, .. } => names
                .iter()
                .filter_map(|n| sigs.iter().find(|s| &s.name == n).cloned())
                .collect(),
        }
    }
}
