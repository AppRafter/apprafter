// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1105 — the confirmed execute of the restart plan: the JOIN of the
//! accepted prepare ([`super::prepare`]) and the Restart transport
//! ([`crate::kube::restart`]). The input is NOT a set of names, and never
//! anything the wire produced: it is the ready plan
//! [`super::prepare::RestartPrepared::Ready`] returned — a `Plan` has no
//! `Deserialize` and its [`RestartPlanPayload`] is `#[serde(skip)]`, so
//! the only plans in existence are the ones a prepare built in Rust, and
//! the caller hands one over only after it was confirmed. Every fact the
//! writes need comes from that payload; a webview-supplied name has no
//! door here.
//!
//! The order is the prepare's, repeated at the write's door, because
//! between the review and the confirm the world moved:
//!
//! 1. A cancel that landed before anything runs is the typed error —
//!    nothing was read, nothing dispatched (B84's shape here).
//! 2. The plan executes on the access it was prepared for: the payload's
//!    target must be THIS target ([`NoRestartExecution::WrongTarget`]
//!    before any read — one access never writes on another target's
//!    cluster).
//! 3. The reviewed restart is RE-VERIFIED before the first write, by
//!    re-running the prepare itself over the payload's PRIVATE selected
//!    name with the HELD choice. A refused or cancelled read is the read's
//!    own `Err` (nothing was written); a typed refusal is
//!    [`NoRestartExecution::ReviewRefused`]; a fresh answer that no longer
//!    matches the held one is [`NoRestartExecution::NoLongerAsReviewed`]:
//!    the registration must be the SAME object (its apiserver uid — a
//!    same-named recreated registration authorizes rolling nothing), the
//!    selected set must be the same set (every held workload answered, in
//!    any list order, none added and none missing — a single-workload
//!    choice stays single even inside a grown bundle), every workload's
//!    Deployment must carry the SAME apiserver uid (a same-name replacement
//!    is refused, never patched), an optional CR must still be there when
//!    it was held (and still absent when it was not), and every material
//!    fact the review showed must be unchanged — the fold
//!    ([`super::super::WorkloadRestart`]: namespace, the Deployment's
//!    ACTUAL replica count, the migration pause, the restore marker)
//!    compared exactly. A resourceVersion that moved without any of those
//!    facts moving is NOT a divergence: the reviewed facts are what the
//!    confirmation was about, not the object's revision counter.
//! 4. A cancel that landed during the re-verification gets no write even
//!    when the reads SUCCEEDED (B84, as the register execute's last check
//!    does).
//! 5. ONE RFC3339 UTC timestamp for the whole confirmed run — two
//!    workloads restarted by one run were restarted together, and a
//!    per-workload clock would record them as two events a reader
//!    correlating a rollout with a credential rotation then has to
//!    untangle (the CLI's own rule, unchanged).
//! 6. The writes then run in the HELD order (the review's order, one rule
//!    with the wire), and per workload in the CLI's order: the ROLL first
//!    — a rolled workload whose record write fails is a missing audit
//!    line, where the other order would leave a record of a restart that
//!    never happened — then the RECORD, both server-side applies under the
//!    one dedicated manager
//!    ([`cli_providers::k8s::kubectl::APPRAFTER_CLI_RESTART_FIELD_MANAGER`])
//!    the transport pins.
//!
//! A run STOPS at the first refused or unknown WRITE — the receipt stands,
//! the remaining workloads are never attempted: no retry, no fallback, no
//! expansion. A lost Deployment response (an unknown roll) suppresses its
//! own record AND every remaining workload — a roll that may not have
//! landed must not be followed by records claiming what it did. A workload
//! whose CR was absent AT PREPARE (the review's optional-CR arm) still gets
//! its roll — that is what was reviewed — and its receipt says
//! [`RecordFact::Absent`]: the record has nothing to land on, and applying
//! the partial record body to an absent CR would CREATE one, inventing a
//! restart record for a CR that does not exist. That arm is the reviewed
//! shape, not a failure, and the run continues past it; a record that was
//! asked for and refused or lost is a failure the run stops on. A
//! roll-accepted-then-failed-record workload is PARTIAL and stays visible
//! as one — never undone, never collapsed into "nothing happened".
//!
//! # What the receipts prove, and what the wire carries
//!
//! [`RollFact::Requested`] is the apiserver's OWN acceptance of the
//! pod-template annotation — the strongest fact this path has about the
//! roll, and still only a REQUEST: the pods are replaced by a controller
//! over the seconds after the apply, and no arm here ever says they were.
//! [`RecordFact::Recorded`] is the server's acceptance of the record.
//! The identity binding is carried ON the writes: every document is the
//! unchanged CLI builder body plus `metadata.uid` and
//! `metadata.resourceVersion` — server-side apply's precondition fields —
//! holding the JUST-REVERIFIED identity (each write carries the exact
//! uid/resourceVersion of the object the freshness reads answered, matched
//! by namespace/name and confirmed uid, never by list position). A
//! definitive `Conflict` is the precondition's refusal
//! ([`RollFact::Conflict`], [`RecordFact::Conflict`]) — a replacement
//! racing in after the reads is refused instead of rolled or recorded,
//! and no arm ever falls back to a name-only or unconditional re-send.
//! What is substantiated here is the outgoing document (pinned by the
//! transport fixtures) and this fail-closed handling; whether a given
//! apiserver honors the precondition fields is the server's own behavior,
//! qualified against a real cluster separately — never claimed by these
//! receipts beyond the document and the handling. A resourceVersion that
//! moved between confirm and re-verify without any material fact moving
//! is not a divergence: the write carries the FRESH resourceVersion, so
//! the precondition binds the dispatch to the newest answer, not to the
//! confirmation-time revision. Nothing here claims "rollout complete":
//! there is no completion state, exactly as in the review. No raw cluster
//! object, manifest value or server stderr ever rides on an outcome.
//!
//! The public door is
//! [`crate::cluster::ClusterAccess::app_restart_execute`], defined at the
//! bottom of this file beside its prepare's door so `cluster.rs` stays
//! untouched: it reaches the writes through the access's existing
//! [`crate::kube::Kube`] accessor and the transport hook
//! ([`crate::kube::Kube::restart_transport`]) — no second kubectl
//! transport, no generic submitter.

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::restart::{KubeRestart, KubeRestartRecorded, KubeRestartRolled};
use crate::kube::KubeErrorKind;
use crate::op::Plan;
use crate::target_ref::TargetRef;

use super::prepare::{
    prepare_restart, HeldWorkload, NoRestartPlan, RestartPlanPayload, RestartPrepared,
};

#[cfg(test)]
mod tests;

/// What one held workload's roll apply answered (WI-1105) — the receipt's
/// roll fact. `Requested` is the apiserver's acceptance of the
/// pod-template annotation: the roll was REQUESTED, and the pods are
/// replaced by a controller afterwards — never claimed as replaced here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "roll", rename_all = "snake_case")]
pub enum RollFact {
    /// The apiserver accepted the roll apply under the dedicated manager
    /// ([`APPRAFTER_CLI_RESTART_FIELD_MANAGER`]) — the apply whose document
    /// carried the just-reverified uid and resourceVersion as metadata
    /// preconditions. The restart was REQUESTED — not the pods having been
    /// replaced, and no claim about when they will be.
    Requested,
    /// The apiserver's definitive 409 — the document's metadata
    /// preconditions refused: the Deployment under the name no longer
    /// carries the identity the fresh reads answered (a post-read
    /// replacement or rewrite, refused on the wire). Nothing was applied;
    /// never retried, never re-sent name-only.
    Conflict,
    /// The apiserver refused the apply BEFORE any commit (a 401, a 403, a
    /// kind nothing serves, a body it would not take): the classified kind
    /// alone — no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the roll landed is NOT
    /// known. Truthfully ambiguous — never retried, and its record and
    /// every remaining workload are suppressed.
    Unknown,
    /// Never attempted — the run stopped before this workload's roll.
    NotAttempted,
}

/// What one held workload's record apply answered (WI-1105) — the receipt's
/// record fact, held beside the roll's so a requested roll whose record
/// failed stays visible as the partial change it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum RecordFact {
    /// The apiserver accepted the record apply under the same dedicated
    /// manager, its document carrying the just-reverified CR identity as
    /// metadata preconditions: the durable record of this restart exists
    /// on the CR.
    Recorded,
    /// The CR was absent AT PREPARE — the review's optional-CR arm, not a
    /// failure: there was nothing to record on, and creating a CR to
    /// invent the record is exactly what this slice refuses to do. The
    /// roll still ran (that is what was reviewed); no record write was
    /// ever dispatched.
    Absent,
    /// The apiserver's definitive 409 — the document's metadata
    /// preconditions refused: the CR under the name no longer carries the
    /// identity the fresh reads answered. Nothing was applied; never
    /// retried, never re-sent name-only.
    Conflict,
    /// The apiserver refused the record apply BEFORE any commit: the
    /// classified kind alone — no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the record landed is NOT
    /// known. Truthfully ambiguous — never retried.
    Unknown,
    /// Never attempted — the run stopped before this workload's record.
    NotAttempted,
}

/// One held workload's typed receipt (WI-1105): the workload's placed
/// identity, the run's own target (WI-1168) and the two writes' facts,
/// independently. A receipt carries names, target and classified kinds
/// only — no uid, no resourceVersion, no manifest value, no server text —
/// so putting one on the IPC puts nothing identity-bearing on it. The
/// target is what a definitive refusal's words need (WI-1168): the fact's
/// own arm is the operation, the receipt names the object and its
/// namespace, and the target names the cluster the run acted on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RestartReceipt {
    /// The workload's own name — the AppRafter Application CR and the
    /// rendered Deployment share it.
    pub workload: String,
    /// The namespace the workload is placed in.
    pub namespace: String,
    /// The named target the run acted on — this access's own target, the
    /// same one the refusal arms name.
    pub target: String,
    /// The roll apply's fact.
    pub roll: RollFact,
    /// The record apply's fact.
    pub record: RecordFact,
}

/// Why a confirmed execute refused before any write (WI-1105). A cancelled
/// or denied read is the read's own `Err`, never an arm here; no arm
/// carries facts about an object that was refused — a refusal authorizes
/// nothing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "refused",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoRestartExecution {
    /// The plan was prepared on another target than the access this runs
    /// on — one access never writes on another target's cluster.
    WrongTarget {
        /// The target this access was opened for.
        expected: String,
        /// The target the carried plan was prepared on.
        carried: String,
    },
    /// The fresh re-verification refused to prepare the review at all —
    /// the typed prepare refusal, re-derived at the write's door: the
    /// selected registration gone, unmanaged, out of visibility, the
    /// workload choice no longer answered. No plan exists to execute.
    ReviewRefused {
        /// The typed why.
        why: NoRestartPlan,
    },
    /// The fresh reads no longer answer the reviewed restart: the
    /// registration replaced (a same-named recreated one), a workload's
    /// Deployment or CR replaced under the same name, the selected set
    /// changed shape, or a material fact the review showed — replica
    /// count, migration pause, restore marker — moved. Nothing is executed
    /// against a stale review; the caller prepares anew.
    NoLongerAsReviewed {
        /// The registration (as selected), or the first held workload whose
        /// fresh answer diverged — the name a client's refusal shows.
        about: String,
    },
}

/// How a confirmed restart ended (WI-1105): the honest minimum, per
/// workload. `Applied` is every held workload reached its definitive facts
/// — each receipt's roll requested and its record recorded or, for the
/// reviewed absent-CR arm, [`RecordFact::Absent`]; `Stopped` is a run that
/// ended at the first refused or unknown write, with the attempted
/// receipts and the untouched remainder named; `Refused` is a refusal
/// before any write. Neither `Applied` nor any receipt claims the pods
/// were replaced or the rollout completed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "restarted",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RestartApplied {
    /// Every held workload reached its definitive facts, in the held
    /// (reviewed) order, all under the ONE timestamp of this confirmed
    /// run.
    Applied {
        /// The RFC3339 UTC timestamp every annotation of this run carries.
        at: String,
        /// One receipt per held workload, in the held order.
        receipts: Vec<RestartReceipt>,
    },
    /// The run stopped at one workload without a definitive write — a
    /// refused or unknown roll or record, or the cancel. The receipts
    /// carry every attempted workload IN HELD ORDER, the stopping
    /// workload's verdict included: a requested roll beside a failed
    /// record stays visible there (a partial change, never "nothing
    /// happened"). The rest were never attempted — no retry, no fallback.
    Stopped {
        /// The RFC3339 UTC timestamp the writes so far carry.
        at: String,
        /// One receipt per attempted workload, in the held order.
        receipts: Vec<RestartReceipt>,
        /// The held workload names after the stopping one — never
        /// attempted.
        not_attempted: Vec<String>,
    },
    /// Refused before any write: the plan is not this access's, or the
    /// fresh reads no longer answered the reviewed restart. Nothing was
    /// asked of the write path, and no timestamp was stamped.
    Refused {
        /// The typed why.
        why: NoRestartExecution,
    },
}

/// The confirmed execute (WI-1105): the re-verification, then the held
/// workloads' two writes each, in the held order, under ONE timestamp.
/// Crate-internal over the [`KubeRestart`] seam — the test seam is a
/// recording substitute of the same trait (never a parallel manager), the
/// public door is [`ClusterAccess::app_restart_execute`], which supplies
/// its own target so a plan can only ever execute on the access it was
/// prepared for. A refused or cancelled re-verification writes nothing; a
/// stop is never retried and never widened.
pub(crate) fn execute_restart(
    kube: &dyn KubeRestart,
    target: &TargetRef,
    plan: Plan<RestartPlanPayload>,
    cancel: &CancellationToken,
) -> CoreResult<RestartApplied> {
    // (0) A cancel that landed before the execute is the typed error, before
    // anything is asked or dispatched (B84's shape at this door).
    cancel.check()?;
    let payload = plan.payload;
    // (1) The original execution target, re-checked: the payload's target
    // must be the access this runs on — never the caller's second opinion,
    // never a webview-supplied name.
    if payload.target != *target {
        return Ok(RestartApplied::Refused {
            why: NoRestartExecution::WrongTarget {
                expected: target.name().to_string(),
                carried: payload.target.name().to_string(),
            },
        });
    }
    // (2) The reviewed restart, RE-VERIFIED before the first write: the
    // prepare itself, re-run over the payload's PRIVATE selected name with
    // the HELD choice. Every validation is the prepare's own, not a
    // re-implementation here — the pinned visibility, the exact visible
    // read, the selection rules, the two reads per workload and their
    // identity checks. A cancelled or denied read is the read's own `Err` —
    // nothing was written; a typed refusal means the world no longer
    // answers the review.
    let fresh = match prepare_restart(
        kube,
        target,
        &payload.selected,
        payload.choice.clone(),
        cancel,
    )? {
        RestartPrepared::Ready { plan, .. } => plan.payload,
        RestartPrepared::Refused { why } => {
            return Ok(RestartApplied::Refused {
                why: NoRestartExecution::ReviewRefused { why },
            });
        }
    };
    // (3) The fresh answer must BE the reviewed one: the registration's
    // uid, the same selected set, every workload's Deployment uid, the
    // optional CR's presence and uid, and every material fold fact —
    // exactly as the module documents. A reordered-but-identical set is
    // NOT a divergence.
    if let Some(about) = divergence(&payload, &fresh) {
        return Ok(RestartApplied::Refused {
            why: NoRestartExecution::NoLongerAsReviewed { about },
        });
    }
    // (4) A cancel that landed during the re-verification gets no write even
    // when the reads SUCCEEDED (B84).
    cancel.check()?;
    // (5) ONE RFC3339 UTC timestamp for the whole confirmed run, stamped
    // now: after the review held and before the first write, so a refused
    // run stamps nothing and every annotation of the run names the same
    // moment.
    let at = jiff::Timestamp::now().to_string();
    // (6) The writes, in the HELD order. Each held workload is resolved
    // against the FRESH answer it was just re-verified against — matched
    // by its namespace and name and confirmed uid, never by list position
    // — and THAT answer's exact uid and resourceVersion ride on the
    // writes: both documents carry them as metadata preconditions, so a
    // replacement racing in after the freshness reads is refused by the
    // apiserver itself instead of being rolled or recorded. A workload
    // that fails to resolve is refused (unreachable after the divergence
    // check held — and refused rather than trusted if it ever does).
    let mut targets = Vec::with_capacity(payload.workloads.len());
    for held in &payload.workloads {
        let fresh_workload = fresh
            .workloads
            .iter()
            .find(|f| {
                f.restart.name == held.restart.name && f.restart.namespace == held.restart.namespace
            })
            .filter(|f| f.deployment.uid == held.deployment.uid);
        let Some(fresh_workload) = fresh_workload else {
            return Ok(RestartApplied::Refused {
                why: NoRestartExecution::NoLongerAsReviewed {
                    about: held.restart.name.clone(),
                },
            });
        };
        targets.push((held, fresh_workload));
    }
    // A cancel that lands between workloads stops the run: the receipts
    // stand, the rest are never attempted. A workload without a definitive
    // WRITE stops it the same way — no retry, no fallback, no expansion;
    // the reviewed absent-CR arm is not a write and not a failure, so it
    // does not stop anything.
    let mut receipts = Vec::with_capacity(targets.len());
    for (index, (held, fresh_workload)) in targets.iter().enumerate() {
        if cancel.check().is_err() {
            return Ok(RestartApplied::Stopped {
                at,
                receipts,
                not_attempted: held_names(&payload.workloads[index..]),
            });
        }
        let name = held.restart.name.as_str();
        let namespace = held.restart.namespace.as_str();
        // The roll first: a rolled workload whose record write fails is a
        // missing audit line, where the other order would leave a record of
        // a restart that never happened (the CLI's own order, unchanged).
        // The guards are the JUST-REVERIFIED Deployment identity — the
        // freshest answer the cluster gave.
        let roll = match kube.restart_roll(
            name,
            namespace,
            &fresh_workload.deployment.uid,
            &fresh_workload.deployment.resource_version,
            &at,
            cancel,
        ) {
            Ok(KubeRestartRolled::Requested) => RollFact::Requested,
            Ok(KubeRestartRolled::Conflict) => RollFact::Conflict,
            Ok(KubeRestartRolled::Refused { kind }) => RollFact::Refused { kind },
            Ok(KubeRestartRolled::Unknown) => RollFact::Unknown,
            // Fired before dispatch (a door cancel, a refused tempfile, a
            // missing kubectl): provably nothing ran — never attempted.
            Err(_) => RollFact::NotAttempted,
        };
        if roll != RollFact::Requested {
            receipts.push(RestartReceipt {
                workload: name.to_string(),
                namespace: namespace.to_string(),
                target: target.name().to_string(),
                roll,
                record: RecordFact::NotAttempted,
            });
            return Ok(RestartApplied::Stopped {
                at,
                receipts,
                not_attempted: held_names(&payload.workloads[index + 1..]),
            });
        }
        // Then the record — only where a CR was HELD, guarded by the
        // just-reverified CR identity. The reviewed absent-CR arm
        // dispatches nothing and says so; applying a partial record body
        // to an absent CR would CREATE one, and inventing a restart record
        // is exactly what this slice refuses.
        let record = match &fresh_workload.application {
            None => RecordFact::Absent,
            Some(fresh_cr) => {
                match kube.restart_record(
                    name,
                    namespace,
                    &fresh_cr.uid,
                    &fresh_cr.resource_version,
                    &at,
                    cancel,
                ) {
                    Ok(KubeRestartRecorded::Recorded) => RecordFact::Recorded,
                    Ok(KubeRestartRecorded::Conflict) => RecordFact::Conflict,
                    Ok(KubeRestartRecorded::Refused { kind }) => RecordFact::Refused { kind },
                    Ok(KubeRestartRecorded::Unknown) => RecordFact::Unknown,
                    // Fired before dispatch: provably nothing ran.
                    Err(_) => RecordFact::NotAttempted,
                }
            }
        };
        let complete = matches!(record, RecordFact::Recorded | RecordFact::Absent);
        receipts.push(RestartReceipt {
            workload: name.to_string(),
            namespace: namespace.to_string(),
            target: target.name().to_string(),
            roll,
            record,
        });
        if !complete {
            return Ok(RestartApplied::Stopped {
                at,
                receipts,
                not_attempted: held_names(&payload.workloads[index + 1..]),
            });
        }
    }
    Ok(RestartApplied::Applied { at, receipts })
}

/// The held workload names of a slice of the plan's workloads.
fn held_names(workloads: &[HeldWorkload]) -> Vec<String> {
    workloads.iter().map(|h| h.restart.name.clone()).collect()
}

/// The first divergence between the held plan and the fresh one, or
/// nothing when the world still answers the reviewed restart: the
/// registration must be the SAME object (uid — a same-named recreated one
/// authorizes rolling nothing), the selected set must be the same set
/// (every held workload answered, none added and none missing, in any list
/// order), and each held workload must be answered by the same Deployment
/// uid, the same optional-CR presence and uid, and the same material fold
/// (namespace, ACTUAL replica count, migration pause, restore marker). A
/// resourceVersion that moved without any of those facts moving is NOT a
/// divergence — the reviewed facts are what the confirmation was about.
/// The first divergence names itself (or the selected registration, when
/// the set's shape moved) and refuses the whole execute; the target is
/// never expanded or substituted.
fn divergence(held: &RestartPlanPayload, fresh: &RestartPlanPayload) -> Option<String> {
    if held.registration.uid != fresh.registration.uid {
        return Some(held.selected.clone());
    }
    if held.workloads.len() != fresh.workloads.len() {
        return Some(held.selected.clone());
    }
    for held_workload in &held.workloads {
        let answered_same = fresh
            .workloads
            .iter()
            .find(|fresh_workload| fresh_workload.restart.name == held_workload.restart.name)
            .is_some_and(|fresh_workload| same_reviewed_workload(held_workload, fresh_workload));
        if !answered_same {
            return Some(held_workload.restart.name.clone());
        }
    }
    None
}

/// Whether a held workload's fresh answer is still the workload the
/// confirmation was about: the Deployment's uid (a same-name replacement
/// is a different object, however identical it looks), the optional CR's
/// presence and uid, and the whole fold — never loosened, because every
/// fact in it was on the wire the caller confirmed.
fn same_reviewed_workload(held: &HeldWorkload, fresh: &HeldWorkload) -> bool {
    let same_deployment = held.deployment.uid == fresh.deployment.uid;
    let same_application = match (&held.application, &fresh.application) {
        (None, None) => true,
        (Some(held_cr), Some(fresh_cr)) => held_cr.uid == fresh_cr.uid,
        _ => false,
    };
    same_deployment && same_application && held.restart == fresh.restart
}

impl ClusterAccess {
    /// The restart execute (WI-1105): consume the ready plan
    /// [`Self::app_restart_prepare`](crate::cluster::ClusterAccess::
    /// app_restart_prepare) produced — after the caller confirmed it — and
    /// request the reviewed rolls and write the records on THIS access's
    /// own target. The plan's private payload binds the target, the
    /// originally selected registration, the caller's workload choice and
    /// every selected object's held identity, and this door supplies its
    /// own target, so a plan can only ever execute on the access it was
    /// prepared for (a plan carried from another connection is the typed
    /// [`NoRestartExecution::WrongTarget`] refusal before any read).
    /// Before the first write the reviewed restart is freshly RE-VERIFIED
    /// by re-running the prepare over the payload's selected name: a
    /// replaced registration or workload, a changed selected set or a
    /// moved material fact (replicas, restore marker, migration pause) is
    /// the typed refusal — never a widened or substituted target, and a
    /// same-name replacement is refused, never patched. The writes then
    /// run in the held order over the Restart transport only — the roll
    /// apply, then the record apply, both server-side under the ONE
    /// dedicated manager, each document carrying the JUST-REVERIFIED uid
    /// and resourceVersion as metadata preconditions so a post-read
    /// replacement is refused by the apiserver itself — with ONE RFC3339
    /// UTC timestamp for the whole run. A refused, conflicted or unknown
    /// write ends the run (a lost roll suppresses its record and every
    /// remaining workload); the reviewed absent-CR arm keeps its roll and
    /// records
    /// [`RecordFact::Absent`] instead of inventing a CR to record on. The
    /// typed [`RestartApplied`] receipts tell a requested roll from a
    /// refused, precondition-conflicted or lost one, and a written record
    /// from an absent, conflicted, refused, lost or not-attempted one —
    /// requested/recorded, never "pods replaced", never "rollout
    /// complete". No raw cluster object or server stderr ever rides on an
    /// outcome. A cancellation before any write is `Err(Cancelled)` and
    /// provably wrote nothing.
    ///
    /// The writes are reached through this access's own read accessor and
    /// the transport hook
    /// ([`crate::kube::Kube::restart_transport`]) — the one
    /// [`crate::kube::KubeRestart`] seam, never a second kubectl
    /// transport, never a generic submitter.
    pub fn app_restart_execute(
        &self,
        plan: Plan<RestartPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RestartApplied> {
        let Some(kube) = self.kube().restart_transport() else {
            return Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: "the restart execute door found no restart write transport on this \
                 access"
                    .to_string(),
            });
        };
        execute_restart(kube, self.target(), plan, cancel)
    }
}
