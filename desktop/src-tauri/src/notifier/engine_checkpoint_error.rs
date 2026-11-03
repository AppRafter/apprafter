// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The engine checkpoint's own error family (WI-780): one coded unit enum
//! that fuses the eight accepted child checkpoint codecs' refusals into a
//! single engine-facing classification, variant for variant.
//!
//! [`EngineCheckpointError`] carries exactly the four refusal reasons every
//! accepted child checkpoint codec already answers with — as plain unit
//! variants: no raw serde message, no byte echo, no key material, nothing
//! secret-bearing, so a `Debug` log can only ever name the reason. The eight
//! `From` conversions below are total and exact: each maps all four child
//! variants onto the identically named engine variant, so a child's refusal
//! keeps its meaning when it crosses into the engine checkpoint layer.
//! Nothing is blanket-classified and nothing is defaulted: all 32 (8 × 4)
//! cases are written out explicitly, and a future child variant must extend
//! this mapping by hand instead of silently falling into a wildcard arm.
//!
//! Layout: this leaf stays parent-supplied — it imports the actual eight
//! child error aliases through `super::`, the way the future engine
//! checkpoint parent (the private `engine_checkpoint` hook, WI-781) and the
//! standalone IPC test root both mount them. Nothing here widens child
//! visibility or wires an engine producer. The runtime engine error family
//! (numeric gap and counter refusals) is not one of these eight checkpoint
//! child families and stays with its final consumer: no broad
//! `From<EngineError>` bridge exists here on purpose. No JSON, key state,
//! freshness, file I/O or other business logic lives in this file.

use super::{
    AppCheckpointError, ApprovalCheckpointError, BackupCompletionCheckpointError,
    BackupHealthCheckpointError, BackupIntegrityCheckpointError, GapCheckpointError,
    PlatformCheckpointError, ReachCheckpointError,
};

/// Why an engine checkpoint was refused, as coded units: the shared four
/// reasons the eight accepted child checkpoint codecs answer with, fused
/// under one name for the engine checkpoint layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineCheckpointError {
    /// The bytes are not a decodable checkpoint: not JSON, wrong types, a
    /// missing or duplicated key, or an unknown field.
    InvalidEncoding,
    /// The bytes decode but name a format version this codec does not carry.
    UnsupportedVersion,
    /// The keys answer for another target; never adopted.
    TargetMismatch,
    /// The keys describe a state the owning tracker cannot reach or accept
    /// back — never adopted, never a rollback.
    InvalidState,
}

impl From<AppCheckpointError> for EngineCheckpointError {
    /// The app ledger's refusal keeps its exact reason.
    fn from(error: AppCheckpointError) -> Self {
        match error {
            AppCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            AppCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            AppCheckpointError::TargetMismatch => Self::TargetMismatch,
            AppCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<ApprovalCheckpointError> for EngineCheckpointError {
    /// The approval tracker's refusal keeps its exact reason.
    fn from(error: ApprovalCheckpointError) -> Self {
        match error {
            ApprovalCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            ApprovalCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            ApprovalCheckpointError::TargetMismatch => Self::TargetMismatch,
            ApprovalCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<BackupCompletionCheckpointError> for EngineCheckpointError {
    /// The backup completion ledger's refusal keeps its exact reason.
    fn from(error: BackupCompletionCheckpointError) -> Self {
        match error {
            BackupCompletionCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            BackupCompletionCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            BackupCompletionCheckpointError::TargetMismatch => Self::TargetMismatch,
            BackupCompletionCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<BackupHealthCheckpointError> for EngineCheckpointError {
    /// The backup health tracker's refusal keeps its exact reason.
    fn from(error: BackupHealthCheckpointError) -> Self {
        match error {
            BackupHealthCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            BackupHealthCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            BackupHealthCheckpointError::TargetMismatch => Self::TargetMismatch,
            BackupHealthCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<BackupIntegrityCheckpointError> for EngineCheckpointError {
    /// The backup integrity ledger's refusal keeps its exact reason.
    fn from(error: BackupIntegrityCheckpointError) -> Self {
        match error {
            BackupIntegrityCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            BackupIntegrityCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            BackupIntegrityCheckpointError::TargetMismatch => Self::TargetMismatch,
            BackupIntegrityCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<GapCheckpointError> for EngineCheckpointError {
    /// The gap cursor's refusal keeps its exact reason.
    fn from(error: GapCheckpointError) -> Self {
        match error {
            GapCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            GapCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            GapCheckpointError::TargetMismatch => Self::TargetMismatch,
            GapCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<PlatformCheckpointError> for EngineCheckpointError {
    /// The platform tracker's refusal keeps its exact reason.
    fn from(error: PlatformCheckpointError) -> Self {
        match error {
            PlatformCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            PlatformCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            PlatformCheckpointError::TargetMismatch => Self::TargetMismatch,
            PlatformCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}

impl From<ReachCheckpointError> for EngineCheckpointError {
    /// The reach tracker's refusal keeps its exact reason.
    fn from(error: ReachCheckpointError) -> Self {
        match error {
            ReachCheckpointError::InvalidEncoding => Self::InvalidEncoding,
            ReachCheckpointError::UnsupportedVersion => Self::UnsupportedVersion,
            ReachCheckpointError::TargetMismatch => Self::TargetMismatch,
            ReachCheckpointError::InvalidState => Self::InvalidState,
        }
    }
}
