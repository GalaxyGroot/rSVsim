//! Toolchain handling for rSVsim. All operating-system differences live in
//! this crate.
//!
//! - [`rc`]: the `.rsvsimrc` user configuration (plan 2c)
//! - [`cxx`]: C++ compiler detection and the C++20 coroutine check (plan 2b)
//! - [`verilator`]: finding Verilator and checking its version
//! - [`docker`]: the Docker backend's arguments and path mapping (plan 2a)
//! - [`os`]: home folder, PATH search, Linux distribution, dates
//! - [`diag`]: Verilator errors and warnings, parsed (F1)
//! - [`makejson`]: reading Verilator's `--make json` file
//! - [`select`]: choose the compiler and Verilator (explicit, .rsvsimrc, detected)
//! - [`driver`]: the build driver: `verilator_bin` (no Perl) + parallel C++
//!   compile + link (no make)
//! - [`runtime`]: Verilator's own C++, compiled once for all projects

pub mod coverage;
pub mod cxx;
pub mod diag;
pub mod docker;
pub mod driver;
pub mod makejson;
pub mod os;
pub mod rc;
pub mod runtime;
pub mod select;
pub mod verilator;

pub use rc::{RC_ENV_VAR, RC_FILE_NAME};
