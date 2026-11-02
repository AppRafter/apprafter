// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's input facts (WI-702): one borrowed projection of an actual
//! [`StatusReport`] — the core's own answer for a target — plus a caller-supplied
//! `checked_at`, shaped for the notifier's later diff and inbox leaves.
//!
//! Facts, not words: every field is borrowed or copied from the report and nothing is
//! recomputed, re-parsed or re-ranked. The core's verdict and counts are carried verbatim
//! (an unknown count stays `None`, never a `0`; `upgrade_available` stays exactly what the
//! core said, even when a re-derivation would disagree). Raw condition, ledger and plan
//! strings stay exactly as the cluster wrote them — they remain short-lived input data for
//! a future redactor consumer: nothing here serializes, persists or logs them, and no
//! claim is made that a [`Reading`] is credential-free. That guard is WI-698's, not this
//! leaf's.
//!
//! Failure facts are classes, not diagnostics: the whole [`UiError`] payload — message,
//! help, causes, fields, code — is dropped, never parsed or classified here; richer safe
//! labels are a separately scoped later need. Sections stay three-valued, so a read of an
//! absent stack (`Read(None)`) and a known-empty read are never collapsed into the unknown
//! classes `NotRead` (asked, refused) and `NotChecked` (never asked). The reach mirrors the
//! eight [`ClusterReach`] discriminants payload-free, exhaustively matched, so a new Core
//! discriminant breaks this compile instead of masquerading as an old one.
//!
//! Unwired: the desktop app does not build this module yet; the existing Core integration
//! target `desktop_notifier_inputs` includes it by path for its tests (supervisor-approved
//! harness). No new crate, dependency, native or IPC surface is introduced.

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::migration::PendingPlans;
use apprafter_core::platform::PlatformStackView;
use apprafter_core::rollup::AppRollup;
use apprafter_core::status::{BackupsView, Section, StatusReport, StatusSummary};

/// One cluster section, as the notifier may read it: the report's own value borrowed, or
/// one of the two explicit unknown classes. `Read` keeps a known value — including `None`
/// (the cluster answered and holds no stack) and known-empty — apart from `NotRead`
/// (asked, refused) and `NotChecked` (never asked), which are reason classes, never
/// zero/empty stand-ins.
#[derive(Debug, PartialEq)]
pub enum SectionFact<'a, T> {
    Read(&'a T),
    NotRead,
    NotChecked,
}

// A section fact holds only a borrow, so it copies whatever `T` is — the derive would
// wrongly demand `T: Copy` and bar every borrowed report value.
impl<'a, T> Clone for SectionFact<'a, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, T> Copy for SectionFact<'a, T> {}

impl<'a, T> SectionFact<'a, T> {
    /// The borrowed fact of one report section; the whole error payload is dropped.
    fn of(section: &'a Section<T>) -> Self {
        match section {
            Section::Read { value } => Self::Read(value),
            Section::NotRead { .. } => Self::NotRead,
            Section::NotChecked => Self::NotChecked,
        }
    }
}

/// The report's reach, without any diagnostic payload: the same eight facts
/// [`ClusterReach`] carries, with every seeded error dropped whole. `NoCluster` keeps the
/// core's own [`NoClusterWhy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReachKind {
    Reached,
    NoCluster { why: NoClusterWhy },
    StoreRefused,
    ToolMissing,
    Unreachable,
    Unauthorized,
    NotBootstrapped,
    Failed,
}

/// The exhaustive, payload-free projection of the reach; no `_` arm, by design.
fn project_reach(reach: &ClusterReach) -> ReachKind {
    match reach {
        ClusterReach::Reached => ReachKind::Reached,
        ClusterReach::NoCluster { why } => ReachKind::NoCluster { why: *why },
        ClusterReach::StoreRefused { .. } => ReachKind::StoreRefused,
        ClusterReach::ToolMissing { .. } => ReachKind::ToolMissing,
        ClusterReach::Unreachable { .. } => ReachKind::Unreachable,
        ClusterReach::Unauthorized { .. } => ReachKind::Unauthorized,
        ClusterReach::NotBootstrapped => ReachKind::NotBootstrapped,
        ClusterReach::Failed { .. } => ReachKind::Failed,
    }
}

/// One target's reading at one sampling: the header's own facts borrowed, the cluster half
/// projected, and `checked_at` exactly the value the caller supplied — a legitimate `0`
/// included — never a clock sample and never a time derived from an occurrence string.
#[derive(Debug, Clone, Copy)]
pub struct Reading<'a> {
    pub target: &'a str,
    pub cluster_name: Option<&'a str>,
    pub tier: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub checked_at: u64,
    pub reach: ReachKind,
    pub platform: SectionFact<'a, Option<PlatformStackView>>,
    pub backups: Option<&'a BackupsView>,
    pub apps: SectionFact<'a, AppRollup>,
    pub plans: SectionFact<'a, PendingPlans>,
    /// The core's own verdict and counts, borrowed verbatim: health exact, unknown counts
    /// `None`, the version and upgrade strings exactly as the core produced them.
    pub summary: &'a StatusSummary,
}

/// The shortest faithful projection: borrow the report's facts, drop no fact but every
/// diagnostic payload, and stamp `checked_at` as given.
pub fn project_reading(report: &StatusReport, checked_at: u64) -> Reading<'_> {
    Reading {
        target: &report.target.name,
        cluster_name: report.target.cluster_name.as_deref(),
        tier: report.target.tier.as_deref(),
        provider: report.target.provider.as_deref(),
        checked_at,
        reach: project_reach(&report.reach),
        platform: SectionFact::of(&report.platform),
        backups: report.backups.as_ref(),
        apps: SectionFact::of(&report.apps),
        plans: SectionFact::of(&report.plans),
        summary: &report.summary,
    }
}
