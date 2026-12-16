// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The engine checkpoint error leaf (WI-780), pinned from outside the app
//! crate like the sibling checkpoint suites: the private helper that fuses
//! the eight accepted child checkpoint error families into one coded engine
//! enum is mounted here through the same `#[path]` harness, with the actual
//! sibling error aliases supplied at this root exactly the way the future
//! engine checkpoint parent will supply them through its own `super::`
//! namespace — the same private-child layout, no widened visibility, no
//! engine wiring yet (that belongs to WI-781).
//!
//! Pinned rules: every one of the eight accepted child checkpoint refusals
//! converts variant for variant into [`EngineCheckpointError`] — all 32
//! (8 × 4) cases asserted explicitly, never through a blanket or wildcard
//! classification — and the engine enum itself stays a coded unit enum: its
//! `Debug` output is the bare variant name and nothing else (no payload, no
//! diagnostic, nothing secret-bearing can ever ride along), while `Copy` and
//! equality compare the four reasons by identity alone.

#[path = "../../src-tauri/src/notifier/applications.rs"]
pub mod applications;
#[path = "../../src-tauri/src/notifier/approvals.rs"]
pub mod approvals;
#[path = "../../src-tauri/src/notifier/backup_completion.rs"]
pub mod backup_completion;
#[path = "../../src-tauri/src/notifier/backup_health.rs"]
pub mod backup_health;
#[path = "../../src-tauri/src/notifier/backup_integrity.rs"]
pub mod backup_integrity;
#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/platform.rs"]
pub mod platform;
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;
#[path = "../../src-tauri/src/notifier/time.rs"]
pub mod time;

// The actual eight accepted child checkpoint error aliases, re-exported by
// their tracker parents; imported at this root so the `#[path]`-mounted
// helper's `use super::{…}` resolves exactly as it will inside the future
// private engine checkpoint parent.
use applications::AppCheckpointError;
use approvals::ApprovalCheckpointError;
use backup_completion::BackupCompletionCheckpointError;
use backup_health::BackupHealthCheckpointError;
use backup_integrity::BackupIntegrityCheckpointError;
use gaps::GapCheckpointError;
use platform::PlatformCheckpointError;
use reach::ReachCheckpointError;

#[path = "../../src-tauri/src/notifier/engine_checkpoint_error.rs"]
mod engine_checkpoint_error;

use engine_checkpoint_error::EngineCheckpointError;

#[test]
fn approval_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(ApprovalCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(ApprovalCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(ApprovalCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(ApprovalCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

#[test]
fn app_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(AppCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(AppCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(AppCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(AppCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

#[test]
fn platform_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(PlatformCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(PlatformCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(PlatformCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(PlatformCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

#[test]
fn reach_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(ReachCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(ReachCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(ReachCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(ReachCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

#[test]
fn backup_health_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(BackupHealthCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(BackupHealthCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(BackupHealthCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(BackupHealthCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

#[test]
fn backup_completion_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(BackupCompletionCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(BackupCompletionCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(BackupCompletionCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(BackupCompletionCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

#[test]
fn backup_integrity_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(BackupIntegrityCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(BackupIntegrityCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(BackupIntegrityCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(BackupIntegrityCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

#[test]
fn gap_refusals_convert_variant_for_variant() {
    assert_eq!(
        EngineCheckpointError::from(GapCheckpointError::InvalidEncoding),
        EngineCheckpointError::InvalidEncoding
    );
    assert_eq!(
        EngineCheckpointError::from(GapCheckpointError::UnsupportedVersion),
        EngineCheckpointError::UnsupportedVersion
    );
    assert_eq!(
        EngineCheckpointError::from(GapCheckpointError::TargetMismatch),
        EngineCheckpointError::TargetMismatch
    );
    assert_eq!(
        EngineCheckpointError::from(GapCheckpointError::InvalidState),
        EngineCheckpointError::InvalidState
    );
}

/// The engine enum's `Debug` output is exactly the bare variant name: a
/// coded unit contract, so no diagnostic, byte echo or secret-bearing value
/// can ever leak through an error log.
#[test]
fn engine_variants_debug_as_bare_names_only() {
    assert_eq!(
        format!("{:?}", EngineCheckpointError::InvalidEncoding),
        "InvalidEncoding"
    );
    assert_eq!(
        format!("{:?}", EngineCheckpointError::UnsupportedVersion),
        "UnsupportedVersion"
    );
    assert_eq!(
        format!("{:?}", EngineCheckpointError::TargetMismatch),
        "TargetMismatch"
    );
    assert_eq!(
        format!("{:?}", EngineCheckpointError::InvalidState),
        "InvalidState"
    );
}

/// The four reasons are pure unit values: they copy freely, compare by
/// identity and stay pairwise distinct — no two refusals share a code.
#[test]
fn engine_variants_copy_and_compare_by_identity() {
    let variants = [
        EngineCheckpointError::InvalidEncoding,
        EngineCheckpointError::UnsupportedVersion,
        EngineCheckpointError::TargetMismatch,
        EngineCheckpointError::InvalidState,
    ];
    for (i, first) in variants.iter().enumerate() {
        for (j, second) in variants.iter().enumerate() {
            assert_eq!(first == second, i == j, "{first:?} vs {second:?}");
        }
    }
    let copied = variants[3];
    assert_eq!(copied, EngineCheckpointError::InvalidState);
}
