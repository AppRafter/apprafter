// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The D.5 live-read commands' bodies (WI-813): `cluster_status`, `cluster_top`,
//! `platform_show` and `read_cancel`, one plain function each over the shell's ONE
//! read registry — the wrappers in [`crate::commands`] only move them onto the
//! blocking pool, where the read's wait lives (§4.12).
//!
//! Every read joins the shell's shared registry as the FOREGROUND interest for
//! target×kind and waits on it: coalesced with the notifier's and every page's same
//! read, answered from the run's one result — no second pool, no direct Core bypass,
//! no manual cache write (the registry's acceptance owns the status snapshot). The
//! target is always resolved by Core against the store as it is now
//! ([`crate::reads::CoreReads`]'s `TargetRef::named`), never a desktop-side guess.
//!
//! Cancellation is the page's own id, held by the reservation the invoke wrapper
//! made synchronously ([`crate::read_requests`]): a trip in the queued phase ends
//! the command before the registry sees it, a trip after the join reaches the
//! interest through the guard's relay, and the wait answers the trip — never a
//! fabricated report, never a cancelled answer shown as one (§4.12). A read that
//! failed to run (a lost worker, a panic) is the command's error, not a reach.
//! Receipt (`LiveRead::at`) is the shell's clock at the answer, sampled once, never
//! the read's dispatch sample — which stays on the answer for the snapshot alone.

use std::sync::Arc;

use apprafter_core::apps::add_hints::AddHints;
use apprafter_core::apps::validate::SelectedValidation;
use apprafter_core::apps::{AppListRow, AppListScope, NamedRegistration};
use apprafter_core::backup::BackupStatusReport;
use apprafter_core::cluster::ClusterReach;
use apprafter_core::data::db::{NamedSharedDatabase, SharedDatabaseRow};
use apprafter_core::data::repo_creds::{NamedSourceCredential, SourceCredentialRow};
use apprafter_core::data::secret::SealedSecretRow;
use apprafter_core::data::volume::{NamedSharedVolume, SharedVolumeRow};
use apprafter_core::error::CoreError;
use apprafter_core::migration::{MigrationPlanRow, NamedPlan};
use apprafter_core::networking::{EgressStatus, NetworkingDomainsReport, TargetPublicIpReport};
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::target::{self};
use apprafter_core::target_ref::TargetRef;
use apprafter_core::top::TopRead;
use apprafter_core::UiError;
use apprafter_desktop_ipc::errors;
use apprafter_desktop_ipc::{AddSourceRead, InboxId, InboxItem, LiveRead, NotifierInfo, ReadId};

use crate::app::Shell;
use crate::errors::DesktopError;
use crate::notifier::service::{NotifierService, ServiceError};
use crate::read_registry::JoinError;
use crate::read_runtime::{Answer, Outcome};
use crate::reads::{ReadAnswer, ReadKind};

/// The remote a source inspection asks when the caller named none: the CLI
/// wizard's own `--remote` default (WI-1076), so Desktop proposes the same
/// origin the CLI does.
const REMOTE_DEFAULT: &str = "origin";

#[cfg(test)]
#[path = "read_commands_tests.rs"]
mod tests;

/// The registry's raw result: the run's shared answer or its shared failure.
type ReadOutcome = Result<ReadAnswer, Arc<CoreError>>;

/// The exact existing cancelled error — the one answer a cancelled read may give
/// (§4.12), whichever hand tripped it: the page's `read_cancel`, a lock's sweep or
/// the quit.
fn cancelled() -> UiError {
    UiError::from(&CoreError::Cancelled)
}

/// A safe internal refusal: a read that could not run (its worker was lost or
/// panicked) or an answer that does not match its kind. The message says what
/// happened; nothing of the report is reconstructed.
fn internal(message: &str) -> UiError {
    UiError {
        code: Some(errors::INTERNAL.to_string()),
        message: message.to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// The world the read would have answered in closed while it ran — the app locked
/// or is quitting. The answer says which, never a report. The node operation's
/// ticket refusal shares it (`Closed` without a fence).
pub(crate) fn closed(shell: &Shell) -> UiError {
    let error = if shell.quitting() {
        DesktopError::Closing
    } else {
        DesktopError::Locked
    };
    error.to_ui()
}

/// [`closed`], except that a stale admission — the lock cycle passed through while
/// the read was queued — answers the exact cancelled error even when the app is
/// unlocked again: the read the page dispatched is gone, and that is the whole
/// story. A lock still in effect (or a quit) stays the lock's answer.
fn closed_or_cancelled(shell: &Shell) -> UiError {
    if !shell.quitting() && !shell.lock.is_locked() {
        return cancelled();
    }
    closed(shell)
}

/// One live read's whole body: claim the dispatch's reservation, join the shell's
/// registry, attach the page's cancellation to the interest, wait on this blocking
/// thread, and hand the run's one result to `envelope` with the receipt instant.
/// The envelope shapes the answer — a cluster read's `LiveRead`, or the local
/// Add-source inspection's plain report — and its refusal is the command's error.
fn live_read<R>(
    shell: &Shell,
    target: &str,
    kind: ReadKind,
    read_id: ReadId,
    envelope: impl FnOnce(ReadOutcome, u64) -> Result<R, UiError>,
) -> Result<R, UiError> {
    // The dispatch reserved this id; claiming is its proof of ownership. Without it
    // the command owns nothing and refuses honestly.
    let guard = shell
        .page_reads
        .guard(read_id)
        .ok_or_else(|| internal("the read id is not an owned read"))?;
    // Cancelled while queued: the page gave up before this command could even be
    // polled. The read is given up here — the registry never sees it.
    if guard.cancelled() {
        return Err(cancelled());
    }
    // The join demands THIS reservation's captured stamp, validated under the
    // registry's own hold: a lock that closed — and, if it reopened, reopened —
    // between the dispatch capture and here leaves the stamp stale, and the read
    // is the cancellation it then is, never a fresh admission.
    let interest = match shell.reads.join_class_at(
        crate::read_interest::InterestClass::Foreground,
        Some(guard.stamp()),
        target,
        kind,
    ) {
        Ok(interest) => interest,
        // The startup fence's exact typed refusal (B77), carried whole.
        Err(JoinError::Refused(refused)) => return Err(refused),
        Err(JoinError::Stale) | Err(JoinError::Closed) => return Err(closed_or_cancelled(shell)),
    };
    // From here the page's cancellation reaches this interest through the relay —
    // and only this interest (B79). A trip that crossed the join gives the read up
    // before any wait.
    if guard.attach(&interest) {
        return Err(cancelled());
    }
    match interest.wait() {
        // The run answered: the envelope's `at` is THIS instant — the caller's
        // receipt on the shell's clock, never the read's dispatch sample. The
        // same instant stamps the narrow contact record (B24) when the
        // accepted answer's Core-classified evidence proves cluster contact.
        Answer::Made(Outcome::Made(made)) => {
            let at = shell.now_ms();
            // The ORIGINAL admission is re-proven immediately before any
            // persistence: a cancel tripped at the answer or an admission
            // retired while the read ran leaves no contact — the genuine
            // answer still returns whole. Both checks are pure memory; no
            // registry guard is held over the record's own IO.
            if !guard.cancelled() && shell.reads.foreground_ticket_valid(guard.stamp()) {
                // Acceptance is this made-answer arm itself: a cancelled or
                // discarded read never reaches it. The contact stamp is the
                // read's own accepted sample — a status' genuine checked_at —
                // never the later coalesced receipt, which stays LiveRead::at.
                if matches!(&made, Ok(answer) if read_proves_contact(answer)) {
                    let stamp = match &made {
                        Ok(ReadAnswer::Status { checked_at, .. }) => *checked_at,
                        _ => at,
                    };
                    record_cluster_contact(shell, target, stamp);
                }
            }
            envelope(made, at)
        }
        // A lost or panicked worker is the read failing to run: never a healthy
        // reach, never a report.
        Answer::Made(Outcome::Failed(what)) => Err(internal(&what)),
        Answer::Made(Outcome::Gone) | Answer::Cancelled => Err(cancelled()),
        // The answer crossed a close (a lock, a quit) or the world closed under the
        // wait: nothing was accepted, nothing is shown.
        Answer::Discarded => Err(closed(shell)),
    }
}

/// Whether one accepted foreground read's answer proves cluster API contact
/// (B24): Core's own explicit classification, never a desktop-side one.
/// Status counts only an explicitly `Reached` report — the very rule the
/// notifier's cycle already applies, so Unreachable, Unauthorized, Failed,
/// no-cluster, store-refused and tool-missing answers never fabricate
/// contact. Top's three honest outcomes and Platform's two all mean the
/// cluster answered (the envelope itself says so — `Reached`, the empty
/// cases included, and `NotBootstrapped` is "the cluster answered", B78),
/// and an app list's `Ok` does too — the scoped registration list came
/// back, an empty list included (WI-1053). An app status proves contact
/// only when the exact registration was FOUND: `Missing` may be a local
/// validation (a blank name issues no read at all), so it claims nothing
/// (WI-1057). A failed or cancelled read answers through the other arms
/// and never records.
fn read_proves_contact(answer: &ReadAnswer) -> bool {
    match answer {
        ReadAnswer::Status { report, .. } => matches!(report.reach, ClusterReach::Reached),
        ReadAnswer::Top(_) => true,
        ReadAnswer::Platform(_) => true,
        ReadAnswer::Apps(_) => true,
        ReadAnswer::AppStatus(NamedRegistration::Found { .. }) => true,
        ReadAnswer::AppStatus(NamedRegistration::Missing) => false,
        // The Approvals list's `Ok` means the cluster answered the all-namespace
        // list, an empty list included (D.7, WI-1180).
        ReadAnswer::Plans(_) => true,
        // One exact plan proves contact only when it was FOUND: `Missing` may be a
        // local address validation (a blank or ill-formed namespace/name issues no
        // read at all), so it claims nothing (D.7, WI-1180) — the same rule as the
        // registration drill-in's.
        ReadAnswer::Plan(apprafter_core::migration::NamedPlan::Found { .. }) => true,
        ReadAnswer::Plan(apprafter_core::migration::NamedPlan::Missing) => false,
        ReadAnswer::DataDbList(_) => true,
        ReadAnswer::DataDbStatus(NamedSharedDatabase::Found { .. }) => true,
        ReadAnswer::DataDbStatus(NamedSharedDatabase::Missing) => false,
        ReadAnswer::DataVolumeList(_) => true,
        ReadAnswer::DataVolumeStatus(NamedSharedVolume::Found { .. }) => true,
        ReadAnswer::DataVolumeStatus(NamedSharedVolume::Missing) => false,
        ReadAnswer::DataSecretList(_) => true,
        ReadAnswer::DataRepoCredsList(_) => true,
        ReadAnswer::DataRepoCredsShow(NamedSourceCredential::Found { .. }) => true,
        ReadAnswer::DataRepoCredsShow(NamedSourceCredential::Missing) => false,
        ReadAnswer::NetworkIp(_) => false,
        ReadAnswer::NetworkDomains(_) => true,
        ReadAnswer::NetworkEgress(_) => true,
        ReadAnswer::BackupStatus(_) => true,
        // The Add-source inspection answers about a LOCAL folder (WI-1081):
        // git children and a cue evaluation over the chosen directory — the
        // cluster is never asked, so it never counts as contacted.
        ReadAnswer::AddSource(_) => false,
        // The Validate door answers about a LOCAL selection (WI-1131): a cue
        // vet/export over the chosen folder or file in owned scratch — the
        // cluster is never asked, so it never counts as contacted.
        ReadAnswer::Validate(_) => false,
        // The Add form's hints answer ABOUT the target's cluster (WI-1163) but
        // never prove it was reached: an unreachable run's answer carries
        // unknown halves — the same answer type whether the cluster answered
        // or not, so it records no contact either way.
        ReadAnswer::AddHints(_) => false,
    }
}

/// The narrow contact record (B24): the runtime's one exclusive service,
/// Status's checked_at (other reads' receipt), monotone against the durable stamp.
/// The genuine Core result always returns; a refused record is the
/// runtime's own typed refusal, traced once — no retry, no second writer,
/// never a silent swallow.
fn record_cluster_contact(shell: &Shell, target: &str, stamp: u64) {
    // A refused record is the runtime's own observable refusal — its
    // published hint carries the story — so the genuine Core result
    // returns whole with no second warning and no retry.
    let _ = shell.notifier.record_contact(target, stamp);
}

/// A `status` read's envelope, or the shared failure's classification: Core's own
/// report moves whole; a failed read answers its Core-classified reach with no
/// report; a cancel stays the command's error.
fn status_envelope(answer: ReadOutcome, at: u64) -> Result<LiveRead<StatusReport>, UiError> {
    match answer {
        Ok(ReadAnswer::Status { report, .. }) => {
            LiveRead::from_status(Ok(*report), at).map_err(|e| UiError::from(&e))
        }
        // The registry's dispatch cannot answer one kind with another; the fixed
        // safe sentence says so — never a debug dump of a report.
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

/// A `top` read's envelope, or the shared failure's classification.
fn top_envelope(answer: ReadOutcome, at: u64) -> Result<LiveRead<TopRead>, UiError> {
    match answer {
        Ok(ReadAnswer::Top(read)) => {
            LiveRead::from_top(Ok(read), at).map_err(|e| UiError::from(&e))
        }
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

/// A `platform status` read's envelope, or the shared failure's classification.
fn platform_envelope(answer: ReadOutcome, at: u64) -> Result<LiveRead<PlatformReport>, UiError> {
    match answer {
        Ok(ReadAnswer::Platform(report)) => {
            LiveRead::from_platform(Ok(*report), at).map_err(|e| UiError::from(&e))
        }
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

/// An `app list` read's envelope, or the shared failure's classification: the rows
/// move whole — an empty list stays `[]` on the wire, never a null standing in for
/// it — and a failed read answers its Core-classified reach with no report, never
/// an empty table. A cancel is the command's error.
fn apps_envelope(answer: ReadOutcome, at: u64) -> Result<LiveRead<Vec<AppListRow>>, UiError> {
    match answer {
        Ok(ReadAnswer::Apps(rows)) => {
            LiveRead::from_apps(Ok(rows), at).map_err(|e| UiError::from(&e))
        }
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

/// An `app status` read's envelope, or the shared failure's classification: the
/// whole typed answer moves — `Missing` is a reached answer carried as the report,
/// and a partial child answer stays inside the report — and a failed read answers
/// its Core-classified reach with no report. A cancel is the command's error.
fn app_status_envelope(
    answer: ReadOutcome,
    at: u64,
) -> Result<LiveRead<NamedRegistration>, UiError> {
    match answer {
        Ok(ReadAnswer::AppStatus(status)) => {
            LiveRead::from_app_status(Ok(status), at).map_err(|e| UiError::from(&e))
        }
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

/// The Approvals list's envelope (D.7, WI-1180): the rows move whole, in cluster
/// order, an empty list `[]` never null; a failed read answers its Core-classified
/// reach with no report (a refusal is its own state, never "no plans"); a cancel is
/// the command's error.
fn plans_envelope(
    answer: ReadOutcome,
    at: u64,
) -> Result<LiveRead<Vec<MigrationPlanRow>>, UiError> {
    match answer {
        Ok(ReadAnswer::Plans(rows)) => {
            LiveRead::from_plans(Ok(rows), at).map_err(|e| UiError::from(&e))
        }
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

/// One exact plan's envelope (D.7, WI-1180): the whole typed answer moves —
/// `Missing` (a vanished plan) is a reached answer carried as the report, absent
/// fields stay absent inside a found plan — and a failed read answers its
/// Core-classified reach with no report. A cancel is the command's error.
fn plan_envelope(answer: ReadOutcome, at: u64) -> Result<LiveRead<NamedPlan>, UiError> {
    match answer {
        Ok(ReadAnswer::Plan(named)) => {
            LiveRead::from_plan(Ok(named), at).map_err(|e| UiError::from(&e))
        }
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

/// One target's whole status read, owned by the page's `read_id`.
pub(crate) fn cluster_status(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<StatusReport>, UiError> {
    live_read(shell, &target, ReadKind::Status, read_id, status_envelope)
}

/// One target's whole `top` read, owned by the page's `read_id`.
pub(crate) fn cluster_top(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<TopRead>, UiError> {
    live_read(shell, &target, ReadKind::Top, read_id, top_envelope)
}

/// One target's platform stack read, owned by the page's `read_id`.
pub(crate) fn platform_show(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<PlatformReport>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::Platform,
        read_id,
        platform_envelope,
    )
}

/// One target's whole `app list` read (D.6, WI-1053; WI-1158), owned by the page's
/// `read_id`: the registration rows the CANONICAL scope answers, coalesced only with
/// consumers of the same target×kind×scope, cancelled with the page's own id, closed
/// by a lock or a quit — never a fabricated answer (§4.12). A wider scope is a
/// different run, never a shared answer; a scope switch mid-flight is a different key
/// by construction.
pub(crate) fn app_list(
    shell: &Shell,
    target: String,
    scope: AppListScope,
    read_id: ReadId,
) -> Result<LiveRead<Vec<AppListRow>>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::Apps { scope },
        read_id,
        apps_envelope,
    )
}

/// One target's status read of one exact named registration (D.6, WI-1057; WI-1158),
/// owned by the page's `read_id`: the registration, its optional workload pick AND the
/// list scope the row was surfaced under ARE the read's identity — the same selectors
/// coalesce onto one run, different registrations, picks or scopes never share one —
/// cancelled with the page's own id, closed by a lock or a quit, the whole typed
/// answer carried (`Missing` included), never a fabricated answer (§4.12).
pub(crate) fn app_status(
    shell: &Shell,
    target: String,
    registration: String,
    workload: Option<String>,
    scope: AppListScope,
    read_id: ReadId,
) -> Result<LiveRead<NamedRegistration>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::AppStatus {
            registration,
            workload,
            scope,
        },
        read_id,
        app_status_envelope,
    )
}

/// One target's whole MigrationPlans list read (D.7, WI-1180), owned by the page's
/// `read_id`: EVERY plan in EVERY namespace, every phase, in cluster order — the same
/// read `apprafter migration list` prints — coalesced only with consumers of the same
/// target×kind, cancelled with the page's own id, closed by a lock or a quit, never a
/// fabricated answer (§4.12). Read-only: no decision command rides beside it.
pub(crate) fn migration_plans(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<Vec<MigrationPlanRow>>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::MigrationPlans,
        read_id,
        plans_envelope,
    )
}

/// One exact MigrationPlan's read-only detail read (D.7, WI-1180), owned by the
/// page's `read_id`: the exact namespace+name ARE the read's identity — the same
/// address coalesces onto one run, a different namespace's equal name never shares
/// one — a point GET at that address, never a bare-name search; a vanished plan is
/// the reached `Missing` answer; cancelled with the page's own id, closed by a lock
/// or a quit, never a fabricated answer (§4.12). Read-only.
pub(crate) fn migration_plan(
    shell: &Shell,
    target: String,
    namespace: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedPlan>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::MigrationPlan { namespace, name },
        read_id,
        plan_envelope,
    )
}

fn reached_envelope<T>(
    answer: ReadOutcome,
    at: u64,
    extract: impl FnOnce(ReadAnswer) -> Option<T>,
) -> Result<LiveRead<T>, UiError> {
    match answer {
        Ok(ans) => match extract(ans) {
            Some(v) => LiveRead::from_reached(Ok(v), at).map_err(|e| UiError::from(&e)),
            None => Err(internal("the read answered another kind than it ran")),
        },
        Err(shared) => LiveRead::from_error_ref(&shared, at).map_err(|e| UiError::from(&e)),
    }
}

fn norm_optional_ns(namespace: Option<String>) -> Option<String> {
    namespace
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// SharedDatabases visible on the named target (across every namespace unless `namespace` is set).
pub(crate) fn data_db_list(
    shell: &Shell,
    target: String,
    read_id: ReadId,
    namespace: Option<String>,
) -> Result<LiveRead<Vec<SharedDatabaseRow>>, UiError> {
    let namespace = norm_optional_ns(namespace);
    live_read(
        shell,
        &target,
        ReadKind::DataDbList { namespace },
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::DataDbList(rows) => Some(rows),
                _ => None,
            })
        },
    )
}

/// One exact SharedDatabase's read-only status by namespace + name (D.8a, WI-1194).
pub(crate) fn data_db_status(
    shell: &Shell,
    target: String,
    namespace: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedSharedDatabase>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::DataDbStatus { namespace, name },
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::DataDbStatus(named) => Some(named),
                _ => None,
            })
        },
    )
}

/// SharedVolumes visible on the named target (across every namespace unless `namespace` is set).
pub(crate) fn data_volume_list(
    shell: &Shell,
    target: String,
    read_id: ReadId,
    namespace: Option<String>,
) -> Result<LiveRead<Vec<SharedVolumeRow>>, UiError> {
    let namespace = norm_optional_ns(namespace);
    live_read(
        shell,
        &target,
        ReadKind::DataVolumeList { namespace },
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::DataVolumeList(rows) => Some(rows),
                _ => None,
            })
        },
    )
}

/// One exact SharedVolume's read-only status by namespace + name (D.8b, WI-1195).
pub(crate) fn data_volume_status(
    shell: &Shell,
    target: String,
    namespace: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedSharedVolume>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::DataVolumeStatus { namespace, name },
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::DataVolumeStatus(named) => Some(named),
                _ => None,
            })
        },
    )
}

/// SealedSecrets visible on the named target (across every namespace unless `namespace` is set).
pub(crate) fn data_secret_list(
    shell: &Shell,
    target: String,
    read_id: ReadId,
    namespace: Option<String>,
) -> Result<LiveRead<Vec<SealedSecretRow>>, UiError> {
    let namespace = norm_optional_ns(namespace);
    live_read(
        shell,
        &target,
        ReadKind::DataSecretList { namespace },
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::DataSecretList(rows) => Some(rows),
                _ => None,
            })
        },
    )
}

/// All SourceCredentials in `apprafter-system` (D.8d, WI-1197).
pub(crate) fn data_repo_creds_list(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<Vec<SourceCredentialRow>>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::DataRepoCredsList,
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::DataRepoCredsList(rows) => Some(rows),
                _ => None,
            })
        },
    )
}

/// One exact SourceCredential status detail in `apprafter-system` (D.8d, WI-1197).
pub(crate) fn data_repo_creds_show(
    shell: &Shell,
    target: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedSourceCredential>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::DataRepoCredsShow { name },
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::DataRepoCredsShow(named) => Some(named),
                _ => None,
            })
        },
    )
}

fn network_ip_envelope(answer: ReadOutcome, _at: u64) -> Result<TargetPublicIpReport, UiError> {
    match answer {
        Ok(ReadAnswer::NetworkIp(report)) => Ok(report),
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => Err(UiError::from(shared.as_ref())),
    }
}

/// Target public IPv4/IPv6 + local Cloudflare-origin posture (`target ip`, D.9 / WI-1200).
pub(crate) fn network_ip(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<TargetPublicIpReport, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::NetworkIp,
        read_id,
        network_ip_envelope,
    )
}

/// Allowed domains, imported certificates, and PlatformStack firewall posture (`target domain list`, D.9 / WI-1200).
pub(crate) fn network_domains_list(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<NetworkingDomainsReport>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::NetworkDomains,
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::NetworkDomains(report) => Some(*report),
                _ => None,
            })
        },
    )
}

/// Platform egress profile + Git-managed ownership detection (`platform egress show`, D.9 / WI-1200).
pub(crate) fn network_egress_show(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<EgressStatus>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::NetworkEgress,
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::NetworkEgress(status) => Some(status),
                _ => None,
            })
        },
    )
}

/// Backup schedule, jobs, runner status, and conditions (`backup status`, D.11 / WI-1207).
pub(crate) fn backup_status(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<BackupStatusReport>, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::BackupStatus,
        read_id,
        |ans, at| {
            reached_envelope(ans, at, |a| match a {
                ReadAnswer::BackupStatus(report) => Some(*report),
                _ => None,
            })
        },
    )
}

/// The Add-source inspection's envelope (D.6, WI-1081): the whole typed answer
/// moves — Git beside manifest, an unrunnable half beside a run one — and there
/// is no reach to classify: this read never asked the cluster, so its shared
/// failure is the command's error whole (Core's own projection), a cancel the
/// cancelled error, never an invented reach or an invented half.
fn add_source_envelope(answer: ReadOutcome, _at: u64) -> Result<AddSourceRead, UiError> {
    match answer {
        Ok(ReadAnswer::AddSource(read)) => Ok(read),
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => Err(UiError::from(shared.as_ref())),
    }
}

/// The Add wizard's one local source inspection (D.6, WI-1081), owned by the
/// page's `read_id`: the chosen folder and its remote ARE the read's identity —
/// only an identical (folder, remote) pair coalesces onto one run — cancelled
/// with the page's own id, closed by a lock or a quit, the two halves carried
/// separately, never a cluster question and never a fabricated half (§4.12).
/// `remote` is the caller's explicit remote; omitted is the CLI's default
/// (`origin`).
pub(crate) fn add_source_inspect(
    shell: &Shell,
    path: String,
    remote: Option<String>,
    read_id: ReadId,
) -> Result<AddSourceRead, UiError> {
    let remote = remote.unwrap_or_else(|| REMOTE_DEFAULT.to_string());
    live_read(
        shell,
        &path,
        ReadKind::AddSource {
            path: path.clone(),
            remote,
        },
        read_id,
        add_source_envelope,
    )
}

/// The Validate door's envelope (D.6, WI-1131): the whole typed verdict moves —
/// `missing`, `unreadable`, `valid` with its roster, `invalid` with the exact
/// diagnostics — and there is no reach to classify: this read never asked the
/// cluster, so its shared failure is the command's error whole (Core's own
/// projection: a missing `cue` carries the established install hint), a cancel
/// the cancelled error, never an invented verdict or reach.
fn validate_envelope(answer: ReadOutcome, _at: u64) -> Result<SelectedValidation, UiError> {
    match answer {
        Ok(ReadAnswer::Validate(validation)) => Ok(validation),
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => Err(UiError::from(shared.as_ref())),
    }
}

/// The Validate door's one local read (D.6, WI-1131), owned by the page's
/// `read_id`: the explicitly selected folder or `.cue` file IS the read's
/// identity — only an identical selection coalesces onto one run — cancelled
/// with the page's own id, closed by a lock or a quit, the typed verdict
/// carried whole, never a cluster question and never a fabricated verdict
/// (§4.12). Nothing is written outside the shell's own scratch.
pub(crate) fn app_validate(
    shell: &Shell,
    path: String,
    read_id: ReadId,
) -> Result<SelectedValidation, UiError> {
    live_read(
        shell,
        &path,
        ReadKind::Validate { path: path.clone() },
        read_id,
        validate_envelope,
    )
}

/// The Add form's hints envelope (D.6, WI-1163): the whole typed answer moves —
/// each half its own honest arm (declared/unset/denied/unknown) — and there is no
/// reach to classify: an unreachable run's answer carries unknown halves, so the
/// shared failure is the command's error whole (a cancel the cancelled error),
/// never an invented reach and never an invented hint.
fn add_hints_envelope(answer: ReadOutcome, _at: u64) -> Result<AddHints, UiError> {
    match answer {
        Ok(ReadAnswer::AddHints(hints)) => Ok(hints),
        Ok(_) => Err(internal("the read answered another kind than it ran")),
        Err(shared) => Err(UiError::from(shared.as_ref())),
    }
}

/// The Add form's one target-hints read (D.6, WI-1163), owned by the page's
/// `read_id`: the NAMED TARGET is the read's whole identity — two consumers of one
/// target share one run — cancelled with the page's own id, closed by a lock or a
/// quit. The typed answer carries each half independently (the PlatformStack's
/// default environment; the existing namespace names): an unavailable half is part
/// of the answer, never the command's error, and the hints ride BESIDE the Add
/// prepare — the form edits freely with no hints at all, and nothing here is a
/// prerequisite of registering.
pub(crate) fn app_add_hints(
    shell: &Shell,
    target: String,
    read_id: ReadId,
) -> Result<AddHints, UiError> {
    live_read(
        shell,
        &target,
        ReadKind::AddHints,
        read_id,
        add_hints_envelope,
    )
}

/// Cancel one of the page's own reads by its id. An ended or unknown id is no
/// error (§4.12: the answer carries nothing); a tripped one gives the read up
/// through its reservation — the page's cancellation, and only its own.
pub(crate) fn read_cancel(shell: &Shell, read_id: ReadId) -> Result<(), UiError> {
    shell.page_reads.cancel(read_id);
    Ok(())
}

// The notifier's and inbox's commands (overview §4.6, WI-813 A2): every one runs on
// the blocking pool, against the ONE exclusive service the runtime opened — never a
// second writer — under the service's existing serialization. After a quit there is
// no new work: `Closing`. A refusal of the runtime's or the store's is the existing
// projection, carried whole or as the one safe sentence — never a path or payload
// echo, never an invented empty answer.

/// Why one store operation answered no: the safe fixed sentence with the existing
/// internal code — the coded unit's whole story for the page, with no path, no
/// bytes, no payload echo.
fn store_refused(_error: ServiceError) -> UiError {
    internal("the notifier store refused this")
}

/// The service once it is open, or the runtime's honest published refusal whole.
fn service(shell: &Shell) -> Result<Arc<NotifierService>, UiError> {
    shell.notifier.service()
}

/// The notifier's own state and one pulse per target it knows about (§4.6): the
/// runtime's accepted info — its published refusal carried whole — never a
/// desktop-side rebuild, and nothing invented while it has not answered.
pub(crate) fn notifier_info(shell: &Shell) -> Result<NotifierInfo, UiError> {
    if shell.quitting() {
        return Err(DesktopError::Closing.to_ui());
    }
    shell.notifier.info()
}

/// Enable or disable one notifier target (§4.6, WI-819): an explicit
/// preference in the toggle store, keyed by the exact name, with the
/// provisioned server id from the LOCAL store as the rename hint — never a
/// provider lookup. The durable write's own sequence orders the
/// acknowledgement: the verdict read fresh from the actual toggles and the
/// local inventory merges into the currently published info under the
/// control's one guard (no stale whole-info, no racing writer out of durable
/// order, no in-flight cycle overwriting it), and the existing scheduler
/// wakes for its own catch-up — no read for the ack, no second writer.
pub(crate) fn notifier_set_target(
    shell: &Shell,
    target: String,
    enabled: bool,
) -> Result<(), UiError> {
    if shell.quitting() {
        return Err(DesktopError::Closing.to_ui());
    }
    let service = service(shell)?;
    let server_id = TargetRef::named(&shell.context, &target)
        .ok()
        .and_then(|reference| {
            target::provisioned(&shell.context, &reference)
                .ok()
                .flatten()
        })
        .map(|server| server.server_id);
    let write = service
        .toggle_set(&target, server_id, enabled)
        .map_err(store_refused)?;
    let verdict = crate::notifier::runtime::toggle_verdict(&shell.context, &service);
    shell.notifier.refresh_toggles(write, verdict);
    Ok(())
}

/// The whole inbox, read entries included (§4.12): the service's rendered snapshot
/// at the shell's now — retention runs under the same hold — newest first.
pub(crate) fn inbox_list(shell: &Shell) -> Result<Vec<InboxItem>, UiError> {
    if shell.quitting() {
        return Err(DesktopError::Closing.to_ui());
    }
    let snapshot = service(shell)?
        .snapshot(shell.now_ms())
        .map_err(store_refused)?;
    Ok(snapshot.items)
}

/// Mark the named entries read or unread; unknown ids are a no-op in the store.
/// The real mark's success is what the wrapper tells the page about.
pub(crate) fn inbox_mark(shell: &Shell, ids: Vec<InboxId>, read: bool) -> Result<(), UiError> {
    if shell.quitting() {
        return Err(DesktopError::Closing.to_ui());
    }
    service(shell)?
        .mark(&ids, read, shell.now_ms())
        .map_err(store_refused)
}

/// Mark every retained entry read; the real mark's success is what the wrapper
/// tells the page about.
pub(crate) fn inbox_mark_all_read(shell: &Shell) -> Result<(), UiError> {
    if shell.quitting() {
        return Err(DesktopError::Closing.to_ui());
    }
    service(shell)?
        .mark_all_read(shell.now_ms())
        .map_err(store_refused)
}
