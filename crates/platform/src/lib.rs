// SPDX-License-Identifier: GPL-3.0-or-later

//! All OS-specific code: job object, process spawn, graceful stop, pipe ACL.
//!
//! Exposed through a trait so macOS/Linux can be added later; only the
//! Windows implementation exists, behind `#[cfg(windows)]`.

pub mod console;
