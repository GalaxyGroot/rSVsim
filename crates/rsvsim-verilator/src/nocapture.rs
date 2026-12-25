// Copyright (C) 2025 Ethan Uppal.
//
// This Source Code Form is subject to the terms of the Mozilla Public License,
// v. 2.0. If a copy of the MPL was not distributed with this file, You can
// obtain one at https://mozilla.org/MPL/2.0/.
//
// Modified for rSVsim, 2026-12-23: copied from Marlin 0.21.1 and renamed
// marlin_* crates to rsvsim_*. See rSVsim/docs/plan.md for later changes.
// 2026-12-24: write through `std::io::stderr` so that it builds on Windows.

use std::io::Write;

use snafu::ResultExt;

use crate::error::VerilatorError;

#[doc(hidden)]
pub fn eprintln_nocapture_impl(contents: &str) -> Result<(), VerilatorError> {
    // writing to the handle, unlike `eprintln!`, is not captured by tests
    let mut stderr = std::io::stderr().lock();
    stderr
        .write_all(contents.as_bytes())
        .whatever_context("Failed to write to non-captured stderr")?;
    stderr
        .write_all(b"\n")
        .whatever_context("Failed to write to non-captured stderr")?;
    Ok(())
}

#[doc(hidden)]
#[macro_export]
macro_rules! eprintln_nocapture {
    ($($contents:tt)*) => {{
        $crate::nocapture::eprintln_nocapture_impl(&format!($($contents)*))
    }};
}
