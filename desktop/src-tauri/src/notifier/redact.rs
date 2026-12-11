// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's redaction surface, ONE implementation with the registration
//! diagnostics' redaction (WI-1157): the primitive itself moved to
//! `apprafter_core::redact` so the notifier's message heads and the condition text
//! crossing the Desktop's IPC are redacted by the same bounded, fail-closed scan, never
//! two drift-prone copies. Base `redact`'s pipeline and outputs are FROZEN — this
//! module's established tests (`redact_tests.rs`, unchanged) run against the shared
//! implementation and pin exactly that.
//!
//! Consumers keep their paths (`super::redact::message_head`, `crate::notifier::redact::…`,
//! `use super::super::redact::{…}`): the names below are the same surface this module
//! always had.

pub(crate) use apprafter_core::redact::{message_head, redact};
pub(crate) use apprafter_core::redact::{HEAD_MAX_CHARS, REDACTED};
#[cfg(test)]
pub(crate) use apprafter_core::redact::{MAX_INPUT_BYTES, MAX_OUTPUT_BYTES};

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
