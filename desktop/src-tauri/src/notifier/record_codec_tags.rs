// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The private event codec's own closed tag set (WI-789): string-first,
//! private DTO tags for the root kind and for every internal enum a stored
//! fact carries. Each tag is an exhaustive, frozen label map of exactly one
//! business enum — no wildcard, no default, no copied business predicate —
//! and no business enum gains serde: the labels are this codec's own wire
//! spellings, decoded only through the accepted string-first boundary
//! (`checkpoint_scalar::string_tag`), so an unknown, empty, mis-cased or
//! non-string label fails closed instead of defaulting.

use serde::{Deserialize, Serialize};

use apprafter_core::cluster::NoClusterWhy;
use apprafter_desktop_ipc::{GapReason, InboxKind};

use super::{ConditionPolarity, OccurrenceSource, ReachKind, RecoveryReason};

/// The root V1 kind tag: the thirteen frozen wire kinds under their exact
/// snake_case labels. One tag is the single selector of the payload family
/// and of the fact's own kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum KindTag {
    #[serde(rename = "approval")]
    Approval,
    #[serde(rename = "degraded")]
    Degraded,
    #[serde(rename = "recovered")]
    Recovered,
    #[serde(rename = "platform")]
    Platform,
    #[serde(rename = "pressure")]
    Pressure,
    #[serde(rename = "update")]
    Update,
    #[serde(rename = "backup")]
    Backup,
    #[serde(rename = "backup_failed")]
    BackupFailed,
    #[serde(rename = "integrity_failed")]
    IntegrityFailed,
    #[serde(rename = "warn")]
    Warn,
    #[serde(rename = "offline")]
    Offline,
    #[serde(rename = "back_online")]
    BackOnline,
    #[serde(rename = "gap")]
    Gap,
}

impl KindTag {
    /// The frozen wire kind the label names, exhaustively; nothing
    /// defaults.
    pub(super) fn inbox(self) -> InboxKind {
        match self {
            Self::Approval => InboxKind::Approval,
            Self::Degraded => InboxKind::Degraded,
            Self::Recovered => InboxKind::Recovered,
            Self::Platform => InboxKind::Platform,
            Self::Pressure => InboxKind::Pressure,
            Self::Update => InboxKind::Update,
            Self::Backup => InboxKind::Backup,
            Self::BackupFailed => InboxKind::BackupFailed,
            Self::IntegrityFailed => InboxKind::IntegrityFailed,
            Self::Warn => InboxKind::Warn,
            Self::Offline => InboxKind::Offline,
            Self::BackOnline => InboxKind::BackOnline,
            Self::Gap => InboxKind::Gap,
        }
    }
}

impl From<InboxKind> for KindTag {
    fn from(kind: InboxKind) -> Self {
        match kind {
            InboxKind::Approval => Self::Approval,
            InboxKind::Degraded => Self::Degraded,
            InboxKind::Recovered => Self::Recovered,
            InboxKind::Platform => Self::Platform,
            InboxKind::Pressure => Self::Pressure,
            InboxKind::Update => Self::Update,
            InboxKind::Backup => Self::Backup,
            InboxKind::BackupFailed => Self::BackupFailed,
            InboxKind::IntegrityFailed => Self::IntegrityFailed,
            InboxKind::Warn => Self::Warn,
            InboxKind::Offline => Self::Offline,
            InboxKind::BackOnline => Self::BackOnline,
            InboxKind::Gap => Self::Gap,
        }
    }
}

/// Which channel an app occurrence mark came from, under this codec's
/// frozen labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum SourceTag {
    #[serde(rename = "held")]
    Held,
    #[serde(rename = "ledger")]
    Ledger,
}

impl From<SourceTag> for OccurrenceSource {
    fn from(tag: SourceTag) -> Self {
        match tag {
            SourceTag::Held => Self::Held,
            SourceTag::Ledger => Self::Ledger,
        }
    }
}

impl From<OccurrenceSource> for SourceTag {
    fn from(source: OccurrenceSource) -> Self {
        match source {
            OccurrenceSource::Held => Self::Held,
            OccurrenceSource::Ledger => Self::Ledger,
        }
    }
}

/// Why a row recovered, under this codec's frozen labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum RecoveryTag {
    #[serde(rename = "held_cleared")]
    HeldCleared,
    #[serde(rename = "no_longer_reported")]
    NoLongerReported,
    #[serde(rename = "horizon_elapsed")]
    HorizonElapsed,
}

impl From<RecoveryTag> for RecoveryReason {
    fn from(tag: RecoveryTag) -> Self {
        match tag {
            RecoveryTag::HeldCleared => Self::HeldCleared,
            RecoveryTag::NoLongerReported => Self::NoLongerReported,
            RecoveryTag::HorizonElapsed => Self::HorizonElapsed,
        }
    }
}

impl From<RecoveryReason> for RecoveryTag {
    fn from(reason: RecoveryReason) -> Self {
        match reason {
            RecoveryReason::HeldCleared => Self::HeldCleared,
            RecoveryReason::NoLongerReported => Self::NoLongerReported,
            RecoveryReason::HorizonElapsed => Self::HorizonElapsed,
        }
    }
}

/// A condition's polarity, under this codec's frozen labels; absent stays
/// absent through the required-nullable boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum PolarityTag {
    #[serde(rename = "positive")]
    Positive,
    #[serde(rename = "negative")]
    Negative,
    #[serde(rename = "reported_elsewhere")]
    ReportedElsewhere,
}

impl From<PolarityTag> for ConditionPolarity {
    fn from(tag: PolarityTag) -> Self {
        match tag {
            PolarityTag::Positive => Self::Positive,
            PolarityTag::Negative => Self::Negative,
            PolarityTag::ReportedElsewhere => Self::ReportedElsewhere,
        }
    }
}

impl From<ConditionPolarity> for PolarityTag {
    fn from(polarity: ConditionPolarity) -> Self {
        match polarity {
            ConditionPolarity::Positive => Self::Positive,
            ConditionPolarity::Negative => Self::Negative,
            ConditionPolarity::ReportedElsewhere => Self::ReportedElsewhere,
        }
    }
}

/// A reading's reach, under this codec's frozen labels; the cluster-absent
/// case keeps the core's own why inside the label, so one exhaustive
/// string carries the whole payload-free fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum ReachTag {
    #[serde(rename = "reached")]
    Reached,
    #[serde(rename = "no_cluster_not_provisioned")]
    NoClusterNotProvisioned,
    #[serde(rename = "no_cluster_not_cached")]
    NoClusterNotCached,
    #[serde(rename = "store_refused")]
    StoreRefused,
    #[serde(rename = "tool_missing")]
    ToolMissing,
    #[serde(rename = "unreachable")]
    Unreachable,
    #[serde(rename = "unauthorized")]
    Unauthorized,
    #[serde(rename = "not_bootstrapped")]
    NotBootstrapped,
    #[serde(rename = "failed")]
    Failed,
}

impl From<ReachTag> for ReachKind {
    fn from(tag: ReachTag) -> Self {
        match tag {
            ReachTag::Reached => Self::Reached,
            ReachTag::NoClusterNotProvisioned => Self::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            },
            ReachTag::NoClusterNotCached => Self::NoCluster {
                why: NoClusterWhy::NotCached,
            },
            ReachTag::StoreRefused => Self::StoreRefused,
            ReachTag::ToolMissing => Self::ToolMissing,
            ReachTag::Unreachable => Self::Unreachable,
            ReachTag::Unauthorized => Self::Unauthorized,
            ReachTag::NotBootstrapped => Self::NotBootstrapped,
            ReachTag::Failed => Self::Failed,
        }
    }
}

impl From<ReachKind> for ReachTag {
    fn from(reach: ReachKind) -> Self {
        match reach {
            ReachKind::Reached => Self::Reached,
            ReachKind::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            } => Self::NoClusterNotProvisioned,
            ReachKind::NoCluster {
                why: NoClusterWhy::NotCached,
            } => Self::NoClusterNotCached,
            ReachKind::StoreRefused => Self::StoreRefused,
            ReachKind::ToolMissing => Self::ToolMissing,
            ReachKind::Unreachable => Self::Unreachable,
            ReachKind::Unauthorized => Self::Unauthorized,
            ReachKind::NotBootstrapped => Self::NotBootstrapped,
            ReachKind::Failed => Self::Failed,
        }
    }
}

/// Why a historical check span happened, under this codec's frozen labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum GapReasonTag {
    #[serde(rename = "locked")]
    Locked,
    #[serde(rename = "not_running")]
    NotRunning,
    #[serde(rename = "store_refused")]
    StoreRefused,
    #[serde(rename = "target_off")]
    TargetOff,
}

impl From<GapReasonTag> for GapReason {
    fn from(tag: GapReasonTag) -> Self {
        match tag {
            GapReasonTag::Locked => Self::Locked,
            GapReasonTag::NotRunning => Self::NotRunning,
            GapReasonTag::StoreRefused => Self::StoreRefused,
            GapReasonTag::TargetOff => Self::TargetOff,
        }
    }
}

impl From<GapReason> for GapReasonTag {
    fn from(reason: GapReason) -> Self {
        match reason {
            GapReason::Locked => Self::Locked,
            GapReason::NotRunning => Self::NotRunning,
            GapReason::StoreRefused => Self::StoreRefused,
            GapReason::TargetOff => Self::TargetOff,
        }
    }
}
