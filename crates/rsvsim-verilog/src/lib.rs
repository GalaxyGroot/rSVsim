// Copyright (C) 2024 Ethan Uppal.
//
// This Source Code Form is subject to the terms of the Mozilla Public License,
// v. 2.0. If a copy of the MPL was not distributed with this file, You can
// obtain one at https://mozilla.org/MPL/2.0/.
//
// Modified for rSVsim, 2026-12-23: copied from Marlin 0.21.1 and renamed
// marlin_* crates to rsvsim_*. See rSVsim/docs/plan.md for later changes.

//! Verilog integration for Marlin.

#[doc(hidden)]
pub mod __reexports {
    pub use libloading;
    pub use rsvsim_verilator as verilator;
}

pub use rsvsim_verilog_macro::dpi;

pub mod prelude {
    pub use crate as verilog;
    pub use rsvsim_verilator::{
        AsDynamicVerilatedModel, AsVerilatedModel, VerilatedModelConfig,
        error::VerilatorError, tracing::OpenTrace,
    };
    pub use rsvsim_verilog_macro::verilog;
}
