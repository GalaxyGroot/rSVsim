// Copyright (C) 2026 Ethan Uppal.
//
// This Source Code Form is subject to the terms of the Mozilla Public License,
// v. 2.0. If a copy of the MPL was not distributed with this file, You can
// obtain one at https://mozilla.org/MPL/2.0/.
//
// Modified for rSVsim, 2026-12-23: copied from Marlin 0.21.1 and renamed
// marlin_* crates to rsvsim_*. See rSVsim/docs/plan.md for later changes.

use snafu::Snafu;

/// Runtime port read/write error.
#[derive(Debug, Snafu)]
#[non_exhaustive]
pub enum VerilatorError {
    #[snafu(whatever, display("{message}"))]
    Whatever {
        message: String,
        #[snafu(source(from(Box<dyn std::error::Error>, Some)))]
        source: Option<Box<dyn std::error::Error>>,
    },
}
