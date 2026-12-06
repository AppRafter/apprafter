// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Applications list's READ scope (WI-1158) — the typed visibility the CLI's
//! `app list` flags carry, one shape for both clients: the AppProject allow-list
//! ([`AppListScope::project`], the CLI's `--project`, default [`DEFAULT_PROJECT`]),
//! the all-projects drop ([`AppListScope::all_projects`], the CLI's `--all-projects`)
//! and the managed-label drop ([`AppListScope::all_managed`], the CLI's
//! `--all-managed`). The scope is carried WHOLE by every read it selects — the list
//! and the selected row's drill-in — so one visibility asks and answers together and
//! no cached or coalesced answer can cross from one scope into another.
//!
//! READ scope only: nothing here widens a write. Every mutation and stream keeps its
//! own fixed exact-visibility checks at the default (managed, [`DEFAULT_PROJECT`])
//! visibility; a client that lists wider than that uses [`AppListScope::is_default`]
//! to keep its write controls honest — read-only where the writes would refuse — and
//! never re-scopes a mutation to match a read selector.

use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::Kube;

use super::{read_with, registration_status_with_scope, AppListRow, NamedRegistration};

/// The AppProject `app list` filters to by default: the CLI's own `--project` default,
/// and the one visibility every write path is verified against.
pub const DEFAULT_PROJECT: &str = "apps";

/// Which registration list a read shows (WI-1158): the project allow-list, whether it
/// is dropped for every AppProject, and whether the managed-by label filter is
/// dropped with it. The identity a caller reads by — equal scopes are the same read,
/// different scopes are different reads, never a shared answer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppListScope {
    /// The AppProject the rows are filtered to ([`super::filter`]'s exact allow-list);
    /// unused while [`Self::all_projects`] is set, and canonicalised to
    /// [`DEFAULT_PROJECT`] there so an ignored project can never make two
    /// all-projects reads look like two scopes.
    pub project: String,
    /// Drop the project filter: every AppProject's registrations, the CLI's
    /// `--all-projects`.
    pub all_projects: bool,
    /// Drop the [`super::MANAGED_SELECTOR`] label filter: every registration in the
    /// resolved project scope, the raw-YAML apps included — the CLI's
    /// `--all-managed`. The list widens AND the drill-in follows it
    /// ([`super::named_visible_registration`]): a raw app the list answered READS as
    /// its own read-only details — never a [`super::NamedRegistration::Missing`]
    /// merely for lacking the label. The WRITES never widen: every operation still
    /// verifies the exact default visibility, which is why the drill-in answer
    /// carries [`super::RegistrationStatus::operations_eligible`].
    pub all_managed: bool,
}

impl Default for AppListScope {
    /// The read `apprafter app list` runs, and the one visibility every write path is
    /// verified against: AppProject `apps`, apprafter-managed registrations only.
    fn default() -> Self {
        Self {
            project: DEFAULT_PROJECT.to_string(),
            all_projects: false,
            all_managed: false,
        }
    }
}

impl AppListScope {
    /// The canonical scope for the selectors a caller carries: the project is trimmed,
    /// a blank project is no visibility of its own (the CLI's flag never runs blank) —
    /// it is [`DEFAULT_PROJECT`] — and while `all_projects` drops the filter, the
    /// project it ignores is pinned to [`DEFAULT_PROJECT`] too, so two spellings of
    /// one visibility are one scope and share one read, never two identities.
    pub fn new(project: &str, all_projects: bool, all_managed: bool) -> Self {
        let project = project.trim();
        Self {
            project: if all_projects || project.is_empty() {
                DEFAULT_PROJECT.to_string()
            } else {
                project.to_string()
            },
            all_projects,
            all_managed,
        }
    }

    /// Whether this IS the default visibility (managed registrations in
    /// [`DEFAULT_PROJECT`]) — the one scope every mutation and stream is verified
    /// against. A client listing wider than this keeps its write controls honest with
    /// this fact: read-only where the writes would refuse, never a re-scoped write.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The scope's list read (D.6, WI-1158): the ONE scoped registration list its
    /// selectors name, then the rows — [`super::read_with`] under this scope, nothing
    /// else. A failed read is the read's own error, never an empty list.
    pub fn read(&self, kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<Vec<AppListRow>> {
        read_with(
            kube,
            &self.project,
            self.all_projects,
            self.all_managed,
            cancel,
        )
    }

    /// The scope's drill-in status read (WI-1158): the exact named registration under
    /// the SAME filters — [`super::registration_status_with_scope`] with this scope —
    /// so a row's own page can never answer for another scope's. A raw app the
    /// `all_managed` list answered drills into its own read-only details (the answer's
    /// [`super::RegistrationStatus::operations_eligible`] says whether the existing
    /// operations apply); the managed demand itself is unchanged when this scope keeps
    /// the label filter.
    pub fn registration_status(
        &self,
        kube: &dyn Kube,
        name: &str,
        workload: Option<&str>,
        cancel: &CancellationToken,
    ) -> CoreResult<NamedRegistration> {
        registration_status_with_scope(kube, name, workload, self, cancel)
    }
}
