// Copyright (C) 2024 Ethan Uppal.
//
// This Source Code Form is subject to the terms of the Mozilla Public License,
// v. 2.0. If a copy of the MPL was not distributed with this file, You can
// obtain one at https://mozilla.org/MPL/2.0/.
//
// Modified for rSVsim, 2026-12-23: copied from Marlin 0.21.1 (`src/lib.rs`),
// renamed marlin_* crates to rsvsim_*, dropped Spade/Veryl for now (planned
// later) and replaced the README include with this doc comment.

//! Test Verilog/SystemVerilog modules from Rust, on Windows, Linux and macOS.
//!
//! rSVsim's library side is a fork of [Marlin](https://github.com/ethanuppal/marlin).
//!
//! ```ignore
//! use rsvsim::verilog::prelude::*;
//!
//! #[verilog(src = "src/main.sv", name = "main")]
//! struct Main;
//! ```
#![cfg_attr(docsrs, feature(doc_cfg))]

#[doc(inline)]
pub use rsvsim_verilator as verilator;

#[doc(inline)]
#[cfg_attr(docsrs, doc(cfg(feature = "verilog")))]
#[cfg(feature = "verilog")]
pub use rsvsim_verilog as verilog;

// rSVsim: shrinking random tests (F3, plan P3a).
#[doc(inline)]
#[cfg_attr(docsrs, doc(cfg(feature = "random")))]
#[cfg(feature = "random")]
pub use rsvsim_random as random;

// rSVsim: step-through debugger for dynamic models (P7, plan 4a).
#[doc(inline)]
#[cfg_attr(docsrs, doc(cfg(feature = "debug")))]
#[cfg(feature = "debug")]
pub use rsvsim_debug as debug;
