// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1114 — the confirmed execute of the rollback plan: the JOIN of the
//! accepted prepare ([`super::prepare`]) and the Rollback write transport
//! ([`crate::kube::rollback`]). The input is NOT a set of names, and never
//! anything the wire produced: it is the ready plan
//! [`super::prepare::RollbackPrepared::Ready`] returned — a `Plan` has no
//! `Deserialize` and its [`RollbackPlanPayload`] is `#[serde(skip)]`, so
//! the only plans in existence are the ones a prepare built in Rust, and
//! the caller hands one over only after it was confirmed. Every fact the
//! write needs comes from that payload — including the ORIGINAL
//! [`RollbackRequest`], retained privately so the re-verification
//! re-evaluates the SAME previous/explicit choice on the SAME registration,
//! never an invented explicit request for the old digest, and never a
//! second caller opinion. A webview-supplied name has no door here.
//!
//! The order is the prepare's, repeated at the write's door, because
//! between the review and the confirm the world moved:
//!
//! 1. A cancel that landed before anything runs is the typed error —
//!    nothing was read, nothing dispatched (B84's shape here).
//! 2. The plan executes on the access it was prepared for: the payload's
//!    target must be THIS target ([`NoRollbackExecution::WrongTarget`]
//!    before any read — one access never writes on another target's
//!    cluster).
//! 3. The reviewed rollback is RE-VERIFIED before the write, by re-running
//!    the prepare itself over the payload's PRIVATE selected name with the
//!    RETAINED request. A refused or cancelled read is the read's own
//!    `Err` (nothing was written); a typed refusal is
//!    [`NoRollbackExecution::ReviewRefused`]; a fresh answer that no longer
//!    matches the held one is [`NoRollbackExecution::NoLongerAsReviewed`]:
//!    the registration must be the SAME object (its apiserver uid — a
//!    same-named recreated registration authorizes rolling nothing), the
//!    resolved arm must be the SAME arm (a Git rollback never becomes a
//!    pin, nor the reverse, whatever moved — a newly retained digest or a
//!    lost one refuses), and the material review must be unchanged:
//!    the desired revision the review resolved to, the registration's
//!    current revision it moves FROM, the measured Git scope — the tracked
//!    set the SAME SET in any list order, measured staying measured and
//!    unknown staying unknown — or, for a pin, the SAME workload CR (uid:
//!    a same-name replacement is refused, never pinned over), placement,
//!    current and desired full image reference, and the pin manager's
//!    measured ownership (a pin annotation newly owned or disowned since
//!    the review refuses). A resourceVersion that moved without any of
//!    those facts moving is NOT a divergence: the reviewed facts are what
//!    the confirmation was about, not the object's revision counter — and
//!    the write carries the FRESH resourceVersion.
//! 4. A pin whose manager (the ONE manager the write uses) owns ANY field
//!    beyond the two pin annotations is refused BEFORE the write
//!    ([`NoRollbackExecution::PinManagerOwnsOtherFields`]): the pin apply
//!    lists only the two annotations, and server-side apply prunes what its
//!    manager owned and no longer lists — the executor refuses rather than
//!    silently affecting fields the review never mentioned. The check is
//!    narrowly about the field manager actually used; ordinary unrelated
//!    managers owning other fields are the common case and never reach it.
//! 5. A cancel that landed during the re-verification gets no write even
//!    when the reads SUCCEEDED (B84, as the restart execute's last check
//!    does).
//! 6. ONE RFC3339 UTC timestamp for the confirmed run, stamped now: after
//!    the review held and before the write, so a refused run stamps nothing
//!    and the pin's `image-pinned-at` names the same moment the outcome
//!    reports.
//! 7. Then the ONE write — never two, never a cross-mode second action:
//!    the Git arm sends exactly ONE conditional merge patch to the exact
//!    registration (the shared builder's `spec.source.targetRevision` body
//!    plus the fresh uid/resourceVersion guards), the pin arm sends exactly
//!    ONE guarded SSA to the reviewed workload CR (the shared builder's two
//!    annotations plus the fresh guards, under the ONE pin manager, with
//!    the UTC stamp). A refused, conflicted or unknown write is the typed
//!    fact on the outcome — no retry, no fallback, no name-only re-send.
//!
//! # What the outcome proves, and what it never claims
//!
//! [`RevisionPatchFact::Requested`] is the apiserver's OWN acceptance of
//! the patch: the revision change was REQUESTED — Argo CD re-renders the
//! registration in its own reconcile cycle afterwards, and no arm here
//! ever says it synced or the workloads moved. [`PinApplyFact::Pinned`] is
//! the server's acceptance of the pin annotations; the workload's image
//! move is the operator's to reconcile afterwards. A lost reply or a
//! post-read rewrite ([`RevisionPatchFact::Unknown`] /
//! [`PinApplyFact::Unknown`] / the `Conflict` arms) stops without retry
//! and without claiming a completed rollout: where the truth is wanted,
//! status is READ, never inferred. The outcome carries names, revisions,
//! references and classified kinds only — no uid, no resourceVersion, no
//! manifest value, no server text. No raw cluster JSON ever rides on it.
//!
//! The public door is
//! [`crate::cluster::ClusterAccess::app_rollback_execute`], defined at the
//! bottom of this file beside its prepare's door so `cluster.rs` stays
//! untouched: it reaches the write through the access's existing
//! [`crate::kube::Kube`] accessor and the transport hook
//! ([`crate::kube::Kube::rollback_writes`]) — no second kubectl transport,
//! no generic submitter.

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::rollback::{KubePinApplied, KubeRevisionPatched, KubeRollbackWrite};
use crate::kube::KubeErrorKind;
use crate::op::Plan;
use crate::target_ref::TargetRef;

use super::prepare::{
    prepare_rollback, NoRollbackPlan, RollbackExecution, RollbackPlanPayload, RollbackPrepared,
};

#[cfg(test)]
mod tests;

/// What the ONE conditional `targetRevision` patch answered (WI-1114) —
/// the receipt's Git fact. `Requested` is the apiserver's acceptance of
/// the patch: the revision change was REQUESTED, and Argo CD re-renders in
/// its own reconcile cycle afterwards — never claimed as synced here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "patch", rename_all = "snake_case")]
pub enum RevisionPatchFact {
    /// The apiserver accepted the conditional patch — the registration's
    /// `spec.source.targetRevision` now names the confirmed revision. The
    /// rollback is REQUESTED, not the sync having run, and no claim about
    /// when Argo CD will reconcile.
    Requested,
    /// The apiserver's definitive 409 — the patch's identity guards
    /// refused: the registration under the name no longer carries the
    /// identity the fresh re-verification answered (a post-read
    /// replacement or rewrite, refused on the wire). Nothing was patched;
    /// never retried, never re-sent name-only.
    Conflict,
    /// The apiserver refused the patch BEFORE any commit (a 401, a 403, a
    /// kind nothing serves, a body it would not take): the classified kind
    /// alone — no server text. Nothing was patched.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the patch landed is NOT
    /// known. Truthfully ambiguous — never retried, never claimed either
    /// way; read status instead of guessing.
    Unknown,
    /// Never attempted — the write was refused at the transport's door (a
    /// cancel that landed first, a refused tempfile or marker): provably
    /// nothing ran.
    NotAttempted,
}

/// What the ONE pin server-side apply answered (WI-1114) — the receipt's
/// pin fact. `Pinned` is the apiserver's acceptance of the two pin
/// annotations under the pin manager: the pin EXISTS on the reviewed
/// identity, and the workload's image move is the operator's to reconcile
/// afterwards — never claimed as rolled out here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "pin", rename_all = "snake_case")]
pub enum PinApplyFact {
    /// The apiserver accepted the guarded pin apply under the pin manager:
    /// the two annotations exist on the reviewed CR from this moment.
    /// The pin is PLACED, not the image having moved, and no claim about
    /// when the operator reconciles.
    Pinned,
    /// The apiserver's definitive 409 — the document's identity guards
    /// refused: the CR under the name no longer carries the identity the
    /// fresh re-verification answered. Nothing was applied; never retried,
    /// never re-sent name-only.
    Conflict,
    /// The apiserver refused the apply BEFORE any commit: the classified
    /// kind alone — no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the pin landed is NOT
    /// known. Truthfully ambiguous — never retried, never claimed either
    /// way; read status instead of guessing.
    Unknown,
    /// Never attempted — the write was refused at the transport's door (a
    /// cancel that landed first, a refused tempfile or marker): provably
    /// nothing ran.
    NotAttempted,
}

/// How a confirmed rollback ended (WI-1114): the honest minimum, ONE write.
/// The Git arm's outcome names the revision change as REQUESTED beside the
/// patch's fact; the pin arm's names the pin as PLACED beside the apply's
/// fact — never a completed sync, never a moved workload, never an
/// invented completion state.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "rollback",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RollbackExecuted {
    /// The Git-revision arm ran: exactly ONE conditional patch was asked
    /// for, and its fact is the receipt. `at` is the ONE RFC3339 UTC
    /// timestamp of this confirmed run (reported for the caller's own
    /// wording; the patch carries no annotation). The arm names the run's
    /// own scope — the target and the one fixed namespace the patch
    /// addresses (WI-1168) — so a definitive refusal's words can say which
    /// patch, on which registration, in which namespace, on which target.
    GitRevision {
        /// The selected registration.
        application: String,
        /// The named target the run acted on — this access's own target,
        /// the same one the refusal arms name.
        target: String,
        /// The namespace the patch addresses: Argo CD's own namespace, the
        /// transport's fixed one.
        namespace: String,
        /// The registration's `spec.source.targetRevision` the fresh
        /// re-verification read (`?` when absent) — the `from` the write
        /// was confirmed against.
        from: String,
        /// The revision the patch moves it to.
        to: String,
        /// The RFC3339 UTC timestamp of the confirmed run.
        at: String,
        /// The patch's fact.
        patch: RevisionPatchFact,
    },
    /// The image-pin arm ran: exactly ONE guarded pin apply was asked for,
    /// and its fact is the receipt. The arm names the run's own target
    /// beside the workload's namespace (WI-1168), for the same words at a
    /// definitive refusal.
    ImagePin {
        /// The selected registration the workload belongs to.
        application: String,
        /// The named target the run acted on — this access's own target,
        /// the same one the refusal arms name.
        target: String,
        /// The workload whose CR was pinned.
        workload: String,
        /// The namespace the registration places it in.
        namespace: String,
        /// What the CR recorded as running at the fresh re-verification
        /// (`?` when nothing resolved) — the `current` the write was
        /// confirmed against.
        current: String,
        /// The full `repo@sha256:…` reference the pin carries.
        reference: String,
        /// The RFC3339 UTC timestamp the `image-pinned-at` annotation
        /// carries — the ONE stamp of this confirmed run.
        at: String,
        /// The apply's fact.
        pin: PinApplyFact,
    },
    /// Refused before any write: the plan is not this access's, the fresh
    /// reads no longer answered the reviewed rollback, or the pin apply
    /// would prune fields its manager owns. Nothing was asked of the write
    /// path, and no timestamp was stamped.
    Refused {
        /// The typed why.
        why: NoRollbackExecution,
    },
}

/// Why a confirmed execute refused before any write (WI-1114). A cancelled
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
pub enum NoRollbackExecution {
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
    /// selected registration gone, unmanaged, out of visibility, the pin's
    /// ownership no longer answerable, a Git- or foreign-owned pin, a
    /// no-op. No plan exists to execute.
    ReviewRefused {
        /// The typed why.
        why: NoRollbackPlan,
    },
    /// The fresh reads no longer answer the reviewed rollback: the
    /// registration replaced (a same-named recreated one), the resolved
    /// arm switched (Git ↔ pin — a newly retained or lost digest NEVER
    /// switches the action), the revision the review resolved to now
    /// different, the registration's current revision moved, the measured
    /// Git scope changed shape or measurability, or — for a pin — the
    /// workload CR replaced under the same name, its placement, current or
    /// desired reference moved, or a pin annotation newly owned or
    /// disowned. Nothing is executed against a stale review; the caller
    /// prepares anew.
    NoLongerAsReviewed {
        /// The registration (as selected), or the pinned workload whose
        /// fresh answer diverged — the name a client's refusal shows.
        about: String,
    },
    /// The pin's OWN field manager — the ONE manager the write applies
    /// under — owns fields on the CR beyond the two pin annotations. The
    /// pin apply lists only the two annotations and server-side apply
    /// prunes what its manager owned and no longer lists: emitting it
    /// would silently relinquish those fields, so the executor refuses.
    /// Narrowly about the manager actually used; unrelated managers owning
    /// other fields never fire this.
    PinManagerOwnsOtherFields {
        /// The workload whose CR the pin manager holds other fields on.
        workload: String,
    },
}

/// The confirmed execute (WI-1114): the re-verification, then the ONE
/// write the reviewed arm names. Crate-internal over the
/// [`KubeRollbackWrite`] seam — the test seam is a recording substitute of
/// the same trait (never a parallel manager), the public door is
/// [`ClusterAccess::app_rollback_execute`], which supplies its own target
/// so a plan can only ever execute on the access it was prepared for. A
/// refused or cancelled re-verification writes nothing; a refused,
/// conflicted or lost write is never retried and never widened.
pub(crate) fn execute_rollback(
    kube: &dyn KubeRollbackWrite,
    target: &TargetRef,
    plan: Plan<RollbackPlanPayload>,
    cancel: &CancellationToken,
) -> CoreResult<RollbackExecuted> {
    // (0) A cancel that landed before the execute is the typed error, before
    // anything is asked or dispatched (B84's shape at this door).
    cancel.check()?;
    let payload = plan.payload;
    // (1) The original execution target, re-checked: the payload's target
    // must be the access this runs on — never the caller's second opinion,
    // never a webview-supplied name.
    if payload.target != *target {
        return Ok(RollbackExecuted::Refused {
            why: NoRollbackExecution::WrongTarget {
                expected: target.name().to_string(),
                carried: payload.target.name().to_string(),
            },
        });
    }
    // (2) The reviewed rollback, RE-VERIFIED before the write: the prepare
    // itself, re-run over the payload's PRIVATE selected name with the
    // RETAINED ORIGINAL request — a bare request re-classifies from the
    // cluster's fresh answers, an explicit one is judged by the same words
    // it was confirmed by. Every validation is the prepare's own, not a
    // re-implementation here. A cancelled or denied read is the read's own
    // `Err` — nothing was written; a typed refusal means the world no
    // longer answers the review.
    let fresh = match prepare_rollback(
        kube,
        target,
        &payload.selected,
        payload.request.clone(),
        cancel,
    )? {
        RollbackPrepared::Ready { plan, .. } => plan.payload,
        RollbackPrepared::Refused { why } => {
            return Ok(RollbackExecuted::Refused {
                why: NoRollbackExecution::ReviewRefused { why },
            });
        }
    };
    // (3) The fresh answer must BE the reviewed one — the registration's
    // uid, the SAME arm (never Git→pin or pin→Git), and the material facts
    // of that arm. A resourceVersion that moved alone is not a divergence;
    // the write carries the fresh one.
    if payload.registration.uid != fresh.registration.uid {
        return Ok(refused_no_longer(&payload.selected));
    }
    let (held_scope, fresh_scope) = (&payload.scope, &fresh.scope);
    match (held_scope, fresh_scope) {
        (
            RollbackExecution::GitRevision {
                current: held_current,
                revision: held_revision,
                workloads: held_workloads,
            },
            RollbackExecution::GitRevision {
                current: fresh_current,
                revision: fresh_revision,
                workloads: fresh_workloads,
            },
        ) => {
            if held_revision != fresh_revision
                || held_current != fresh_current
                || !same_git_scope(held_workloads.as_deref(), fresh_workloads.as_deref())
            {
                return Ok(refused_no_longer(&payload.selected));
            }
        }
        (
            RollbackExecution::ImagePin {
                workload: held_workload,
                namespace: held_namespace,
                workload_cr: held_cr,
                reference: held_reference,
                digest: held_digest,
                current: held_current,
                pin_manager: held_pin_manager,
            },
            RollbackExecution::ImagePin {
                workload: fresh_workload,
                namespace: fresh_namespace,
                workload_cr: fresh_cr,
                reference: fresh_reference,
                digest: fresh_digest,
                current: fresh_current,
                pin_manager: fresh_pin_manager,
            },
        ) => {
            // (4) The sparse-apply guard FIRST: a pin manager owning fields
            // beyond the two annotations — at either read — means the apply
            // would prune what the review never mentioned. Refuse rather
            // than silently affecting them.
            if held_pin_manager.owns_other_fields || fresh_pin_manager.owns_other_fields {
                return Ok(RollbackExecuted::Refused {
                    why: NoRollbackExecution::PinManagerOwnsOtherFields {
                        workload: held_workload.clone(),
                    },
                });
            }
            if held_workload != fresh_workload
                || held_namespace != fresh_namespace
                || held_cr.uid != fresh_cr.uid
                || held_reference != fresh_reference
                || held_digest != fresh_digest
                || held_current != fresh_current
                || held_pin_manager != fresh_pin_manager
            {
                return Ok(refused_no_longer(held_workload));
            }
        }
        // The arm itself switched — a newly retained or lost digest, a bare
        // request whose fresh answers re-classified. NEVER switch modes at
        // execute.
        _ => return Ok(refused_no_longer(&payload.selected)),
    }
    // (5) A cancel that landed during the re-verification gets no write even
    // when the reads SUCCEEDED (B84).
    cancel.check()?;
    // (6) ONE RFC3339 UTC timestamp for the confirmed run, stamped now:
    // after the review held and before the write, so a refused run stamps
    // nothing.
    let at = jiff::Timestamp::now().to_string();
    // (7) The ONE write, carrying the JUST-REVERIFIED identity — the fresh
    // uid AND resourceVersion — as the document's guards, so a replacement
    // racing in after the freshness reads is refused by the apiserver
    // itself. `Err` fires only where nothing was provably dispatched, and
    // reads `NotAttempted`; every ambiguous end is the truthful `Unknown`.
    // No retry, no fallback, no name-only re-send, no second action.
    match (&payload.scope, &fresh.scope) {
        (
            RollbackExecution::GitRevision {
                current, revision, ..
            },
            RollbackExecution::GitRevision { .. },
        ) => {
            let patch = match kube.patch_registration_target_revision(
                &payload.selected,
                &fresh.registration.uid,
                &fresh.registration.resource_version,
                revision,
                cancel,
            ) {
                Ok(KubeRevisionPatched::Patched) => RevisionPatchFact::Requested,
                Ok(KubeRevisionPatched::Conflict) => RevisionPatchFact::Conflict,
                Ok(KubeRevisionPatched::Refused { kind }) => RevisionPatchFact::Refused { kind },
                Ok(KubeRevisionPatched::Unknown) => RevisionPatchFact::Unknown,
                // Fired before dispatch (a door cancel, a refused tempfile
                // or marker, a missing kubectl): provably nothing ran.
                Err(_) => RevisionPatchFact::NotAttempted,
            };
            Ok(RollbackExecuted::GitRevision {
                application: payload.selected.clone(),
                target: target.name().to_string(),
                namespace: crate::rollup::ARGOCD_NAMESPACE.to_string(),
                from: current.clone(),
                to: revision.clone(),
                at,
                patch,
            })
        }
        (
            RollbackExecution::ImagePin {
                workload,
                namespace,
                ..
            },
            RollbackExecution::ImagePin {
                workload_cr,
                reference,
                current,
                ..
            },
        ) => {
            let pin = match kube.apply_workload_pin(
                workload,
                namespace,
                &workload_cr.uid,
                &workload_cr.resource_version,
                reference,
                &at,
                cancel,
            ) {
                Ok(KubePinApplied::Pinned) => PinApplyFact::Pinned,
                Ok(KubePinApplied::Conflict) => PinApplyFact::Conflict,
                Ok(KubePinApplied::Refused { kind }) => PinApplyFact::Refused { kind },
                Ok(KubePinApplied::Unknown) => PinApplyFact::Unknown,
                // Fired before dispatch: provably nothing ran.
                Err(_) => PinApplyFact::NotAttempted,
            };
            Ok(RollbackExecuted::ImagePin {
                application: payload.selected.clone(),
                target: target.name().to_string(),
                workload: workload.clone(),
                namespace: namespace.clone(),
                current: current.clone(),
                reference: reference.clone(),
                at,
                pin,
            })
        }
        // Unreachable past the divergence check above — and refused rather
        // than trusted if it ever did fire.
        _ => Ok(refused_no_longer(&payload.selected)),
    }
}

fn refused_no_longer(about: &str) -> RollbackExecuted {
    RollbackExecuted::Refused {
        why: NoRollbackExecution::NoLongerAsReviewed {
            about: about.to_string(),
        },
    }
}

/// Whether two measured Git scopes are still the SAME scope: both unmeasured
/// (unknown staying unknown — the review never claimed a set), or both
/// measured with the SAME SET of tracked workloads in ANY list order (the
/// review's set is what was confirmed, not its order). A measured review
/// answering unknown now — or the reverse — is a scope change; a workload
/// added, lost or replaced is one too.
fn same_git_scope(
    held: Option<&[crate::apps::WorkloadRef]>,
    fresh: Option<&[crate::apps::WorkloadRef]>,
) -> bool {
    match (held, fresh) {
        (None, None) => true,
        (Some(held), Some(fresh)) => {
            let key = |r: &crate::apps::WorkloadRef| (r.name.clone(), r.namespace.clone());
            let mut h: Vec<_> = held.iter().map(key).collect();
            let mut f: Vec<_> = fresh.iter().map(key).collect();
            h.sort();
            f.sort();
            h == f
        }
        _ => false,
    }
}

impl ClusterAccess {
    /// The rollback execute (WI-1114): consume the ready plan
    /// [`Self::app_rollback_prepare`](crate::cluster::ClusterAccess::
    /// app_rollback_prepare) produced — after the caller confirmed it — and
    /// send the ONE write the reviewed arm names on THIS access's own
    /// target. The plan's private payload binds the target, the originally
    /// selected registration, the caller's ORIGINAL rollback request and
    /// every held identity, and this door supplies its own target, so a
    /// plan can only ever execute on the access it was prepared for (a
    /// plan carried from another connection is the typed
    /// [`NoRollbackExecution::WrongTarget`] refusal before any read).
    /// Before the write the reviewed rollback is freshly RE-VERIFIED by
    /// re-running the prepare over the payload's selected name with the
    /// RETAINED request: a replaced registration or workload CR, a switched
    /// arm (Git ↔ pin), a moved revision or image, a changed measured Git
    /// scope, or a pin annotation newly owned or disowned is the typed
    /// refusal — never a widened or substituted target, and a same-name
    /// replacement is refused, never written over. A pin whose OWN manager
    /// owns other fields refuses rather than letting the sparse apply prune
    /// them. The write then runs over the Rollback transport only — the Git
    /// arm's ONE conditional merge patch to the exact registration (the
    /// shared builder's body plus the JUST-REVERIFIED uid and
    /// resourceVersion as the document's identity guards), or the pin
    /// arm's ONE guarded server-side apply to the reviewed workload CR
    /// under the ONE pin manager with the run's ONE RFC3339 UTC stamp —
    /// so a post-read replacement is refused by the apiserver itself. A
    /// refused, conflicted or unknown write ends as that typed fact: no
    /// retry, no fallback, no second action, and no claim of a completed
    /// sync or rollout — requested/pinned, never "done"; where the truth
    /// is wanted, status is read. No raw cluster object or server stderr
    /// ever rides on an outcome. A cancellation before any write is
    /// `Err(Cancelled)` and provably wrote nothing.
    ///
    /// The write is reached through this access's own read accessor and
    /// the transport hook
    /// ([`crate::kube::Kube::rollback_writes`]) — the one
    /// [`crate::kube::KubeRollbackWrite`] seam, never a second kubectl
    /// transport, never a generic submitter.
    pub fn app_rollback_execute(
        &self,
        plan: Plan<RollbackPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RollbackExecuted> {
        let Some(kube) = self.kube().rollback_writes() else {
            return Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: "the rollback execute door found no rollback write transport on this \
                 access"
                    .to_string(),
            });
        };
        execute_rollback(kube, self.target(), plan, cancel)
    }
}
