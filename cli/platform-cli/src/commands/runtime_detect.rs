// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Runtime auto-detection — the CLI's module path over the ONE shared
//! copy. D.6 (WI-1080) moved the implementation to
//! `cli-core::scaffold::detect` so the CLI, the wizard and the core's
//! Add-wizard local scaffold read the same runtime facts; this module
//! keeps every `crate::commands::runtime_detect::*` call-site (the
//! scaffold, the wizard, their tests) compiling against the same
//! names, now backed by the shared module.
//!
//! Detection there is filesystem-only (no shell-out, no network), so
//! tests drive every branch with `tempfile::tempdir` fixtures — see
//! `cli-core/src/scaffold/detect.rs`, which carries them now.
//!
//! Marker → runtime mapping per plan.md §1.79b table; the
//! `Confidence` axis tells the caller how to render the prompt:
//!
//!   * `High` — lockfile present, runtime+pin-source both
//!     evident. Auto-select in non-interactive mode unless
//!     multiple Highs collide (then prompt for choice).
//!   * `Medium` — primary marker present but no lockfile (e.g.
//!     bare `package.json` or `requirements.txt`). Still
//!     prompt for confirmation in TTY.
//!   * `Low` — only a weak signal (Dockerfile alone), used as
//!     a last-resort runtime hint before falling back to
//!     blank.
//!   * `Fallback` — no markers at all. `Blank` template is the
//!     only candidate.

pub use cli_core::scaffold::detect::{detect_runtimes, Confidence, Detection, Runtime};
