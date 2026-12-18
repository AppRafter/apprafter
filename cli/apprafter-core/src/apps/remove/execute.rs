// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1097 — the confirmed execute of the destructive remove plan: the JOIN of
//! the accepted prepare ([`super::prepare`]) and the identity-conditional
//! transport ([`crate::kube::remove`]). The input is NOT a set of names, and
//! never anything the wire produced: it is the ready plan
//! [`super::prepare::RemovePrepared::Ready`] returned — a `Plan` has no
//! `Deserialize` and its [`RemovePlanPayload`] is `#[serde(skip)]`, so the
//! only plans in existence are the ones a prepare built in Rust, and the
//! caller hands one over only after it was confirmed. Every fact the writes
//! need comes from that payload; a webview-supplied name or finalizer has no
//! door here.
//!
//! The order is the prepare's, repeated at the write's door, because between
//! the review and the confirm the world moved:
//!
//! 1. A cancel that landed before anything runs is the typed error — nothing
//!    was read, nothing dispatched (B84's shape here).
//! 2. The plan executes on the access it was prepared for: the payload's
//!    target must be THIS target ([`NoRemoveExecution::WrongTarget`] before
//!    any read — one access never writes on another target's cluster).
//! 3. The reviewed set is RE-VERIFIED before the first write, by re-running
//!    the prepare itself over the payload's PRIVATE selected name (the row the
//!    user actually picked — never a name guessed from the held rows, which
//!    the cluster lists in an arbitrary order) with the held scope and
//!    keep-data choice. A refused or cancelled read is the read's own `Err`
//!    (nothing was written); a typed refusal is
//!    [`NoRemoveExecution::ReviewRefused`]; a fresh review that no longer
//!    matches the held one — same scope, and EVERY held member answered by the
//!    same name, uid, resourceVersion, finalizers and displayed facts (env,
//!    workloads, data risk), with NO member added or missing — is
//!    [`NoRemoveExecution::NoLongerAsReviewed`]. Membership compares as a SET
//!    keyed by name: the cluster may list the same members in another order,
//!    and that alone is not a change — and neither is a reordered owned-claim
//!    enumeration, whose facts compare canonicalized the way the preview
//!    displays them (sorted kind/name/namespace, deduped); an added or
//!    removed claim, or a known-became-unavailable inventory, still refuses.
//!    A review is never widened to cover a new
//!    member, never substituted onto a lookalike.
//! 4. A cancel that landed during the re-verification gets no write even when
//!    the reads SUCCEEDED (B84, as the register execute's last check does).
//! 5. The writes then run in the HELD order — the displayed order, one rule
//!    with the review. keep-data clears the EXACT reviewed non-empty
//!    finalizers first ([`KubeRemove::remove_finalizers`]) and chains the
//!    conditional delete onto the SERVER'S OWN receipt — the fresh identity
//!    the patch answer proved, never the reviewed resourceVersion again; a
//!    reviewed EMPTY finalizer array skips the patch (the transport refuses an
//!    empty one) and deletes on the reviewed identity directly. A plain remove
//!    sends the ONE conditional delete on the reviewed identity. Every delete
//!    is conditional — both preconditions ride in the DeleteOptions body the
//!    transport builds; there is no unconditional, name-only or retried write
//!    anywhere on this path.
//!
//! A run STOPS at the first member without a definitive answer — a refused or
//! uncertain request, an unreadable patch receipt, the cancel — and the rest
//! are never attempted: no retry, no name-only fallback, no expansion. The
//! typed per-registration receipts ([`RemovalReceipt`]) keep the honest facts
//! apart: a delete REQUESTED (the apiserver accepted it) vs a CONFIRMED
//! DISAPPEARANCE (its definitive 404) vs NOT ATTEMPTED; a finalizer change
//! ACKNOWLEDGED (the server's own receipt proved the cleared array) vs NOT
//! DONE (its definitive refusal changed nothing) vs UNCERTAIN (dispatched,
//! unproven). A confirmed retention patch beside a denied or unknown delete is
//! a PARTIAL change and stays visible as one — neither arm is collapsed into
//! "nothing happened". Nothing here claims the synced resources or PVCs are
//! gone: what a cascade does beyond an accepted request is a cluster fact no
//! receipt proves. No raw cluster object, URL or server stderr ever rides on
//! an outcome — registration names and classified kinds only.

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::remove::{KubeDeleted, KubeFinalizersPatched, KubeRemove};
use crate::kube::KubeErrorKind;
use crate::op::Plan;
use crate::target_ref::TargetRef;

use super::prepare::{
    prepare_removal, ClaimInventory, DataConsequence, DataRef, NoRemovePlan, RemovePlanPayload,
    RemovePrepared, RemoveScopeChoice, ReviewedRegistration,
};
use super::RemoveScope;

/// What one held registration's finalizer change answered (WI-1097) — the
/// keep-data patch's own receipt, held beside the delete's so a confirmed
/// patch plus a failed delete can never read as "nothing happened". Present
/// on a receipt only where a patch was ASKED for (keep-data over a non-empty
/// reviewed array); a cascade or an empty reviewed array starts no patch, and
/// its absence says exactly that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "change",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum FinalizersFact {
    /// The server's OWN response proved the reviewed array cleared and minted
    /// the fresh identity the chained delete used: the change is acknowledged —
    /// the strongest fact this path has, and still not a promise about what a
    /// later delete then did.
    Acknowledged,
    /// The apiserver's definitive 409 — the whole patch refused on its identity
    /// tests, applied atomically-nowhere: nothing changed.
    NotDone,
    /// The apiserver's definitive 404 on the patch: the registration was
    /// already gone — there was nothing left to clear.
    AlreadyGone,
    /// No proven outcome: the patch was dispatched and no definitive verdict
    /// arrived, or it exited 0 without a provable receipt — the change is
    /// UNCERTAIN, the patch may have landed, and no delete was chained onto it.
    Uncertain,
    /// A definitive pre-change refusal (a 401 or a 403): the classified kind
    /// alone — no server text.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Never attempted — the run stopped before this member's patch.
    NotAttempted,
}

/// What one held registration's conditional delete answered (WI-1097). The one
/// question a receipt answers is what the apiserver DID with the delete of the
/// held identity — and only the server's own verdict decides. An ACCEPTED
/// REQUEST (`Requested`) is never conflated with a CONFIRMED DISAPPEARANCE
/// (`AlreadyGone`), an accepted request proves nothing about the synced
/// resources or PVCs, and every ambiguous end stays ambiguous: never retried,
/// never claimed as a non-delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DeleteFact {
    /// The apiserver ACCEPTED the conditional delete of the held identity (the
    /// transport's exit 0): the request was taken and deletion is the server's
    /// to carry out. This is an accepted request, not a confirmed
    /// disappearance, and it makes no claim about workloads, synced resources
    /// or PVCs.
    Requested,
    /// The apiserver's definitive 404 — its own `NotFound` reason: CONFIRMED
    /// disappearance, nothing under that name answers.
    AlreadyGone,
    /// The apiserver's definitive 409 — the preconditions refused: the object
    /// under that name does not carry the held identity. NOTHING was deleted;
    /// the registration must be re-reviewed, never re-deleted blind.
    Conflict,
    /// A definitive pre-delete refusal (a 401 or a 403): the classified kind
    /// alone — no server text.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the delete landed is NOT
    /// known. Truthfully ambiguous — never retried here.
    Unknown,
    /// Never attempted — the run stopped before this member's delete.
    NotAttempted,
}

/// One held registration's typed receipt (WI-1097): the name, the run's own
/// scope — the target and the namespace the writes address (WI-1168) — the
/// finalizer change's fact when one was asked for, and the delete's fact. A
/// receipt carries names, target and classified kinds only — no uid, no
/// resourceVersion, no raw object, no server text — so putting one on the
/// IPC puts nothing identity-bearing or secret-bearing on it. The scope is
/// what a definitive refusal's words need (WI-1168): WHICH operation (the
/// fact's own arm), on WHICH object (the registration), in WHICH namespace,
/// on WHICH target — and the words the receipt is rendered with derive the
/// one right the request needs from the request itself, never from the
/// server's answer, which is not carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemovalReceipt {
    /// The held registration's own `metadata.name`.
    pub registration: String,
    /// The named target the run acted on — this access's own target, the
    /// same one the refusal arms name.
    pub target: String,
    /// The namespace the writes address: Argo CD's own namespace, the
    /// transport's fixed one — where the Application this receipt is about
    /// lives, whatever the run answered.
    pub namespace: String,
    /// The finalizer change's fact, when keep-data asked for one (a non-empty
    /// reviewed array); `None` exactly where no patch was ever asked (a plain
    /// remove, or a reviewed empty array).
    pub finalizers: Option<FinalizersFact>,
    /// The conditional delete's fact.
    pub delete: DeleteFact,
}

/// Why a confirmed execute refused before any write (WI-1097). A cancelled or
/// denied read is the read's own `Err`, never an arm here; no arm carries
/// facts about an object that was refused — a refusal authorizes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "refused",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoRemoveExecution {
    /// The plan was prepared on another target than the access this runs on —
    /// one access never writes on another target's cluster.
    WrongTarget {
        /// The target this access was opened for.
        expected: String,
        /// The target the carried plan was prepared on.
        carried: String,
    },
    /// The fresh re-verification refused to prepare the review at all — the
    /// typed prepare refusal, re-derived at the write's door: the selected
    /// registration gone, unmanaged, out of visibility, the group disagreeing
    /// or out of scope. No plan exists to execute.
    ReviewRefused {
        /// The typed why.
        why: NoRemovePlan,
    },
    /// The fresh review no longer matches the held one: `registration` names
    /// the first held member whose fresh facts diverged, or the originally
    /// selected row when the reviewed set itself changed shape (an added or
    /// missing member, a moved scope). A reordered-but-identical set is NOT a
    /// divergence. Nothing is executed against a stale review; the caller
    /// prepares anew.
    NoLongerAsReviewed {
        /// The held name (or the selected row) whose fresh answer diverged.
        registration: String,
    },
}

/// How a confirmed removal ended (WI-1097): the honest minimum, per
/// registration. `Applied` is every member definitively answered — each
/// receipt's delete an accepted request or a confirmed disappearance;
/// `Stopped` is a run that ended mid-set with the attempted receipts and the
/// untouched remainder named; `Refused` is a refusal before any write.
/// Neither `Applied` nor any receipt claims the synced resources or PVCs are
/// gone.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "removed",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RemoveApplied {
    /// Every held registration reached a definitive delete fact
    /// ([`DeleteFact::Requested`] or [`DeleteFact::AlreadyGone`]), in the held
    /// (displayed) order — each receipt's finalizer change acknowledged where
    /// keep-data asked for one.
    Applied {
        /// One receipt per held registration, in the held order.
        receipts: Vec<RemovalReceipt>,
    },
    /// The run stopped at one member without a definitive answer — a refused
    /// or uncertain request, an unreadable patch receipt, or the cancel. The
    /// receipts carry every attempted member IN HELD ORDER, the stopping
    /// member's verdict included: a confirmed retention patch beside a denied
    /// or unknown delete stays visible there (a partial change, never
    /// "nothing happened"). The rest were never attempted — no retry, no
    /// name-only fallback.
    Stopped {
        /// One receipt per attempted registration, in the held order.
        receipts: Vec<RemovalReceipt>,
        /// The held names after the stopping member — never attempted.
        not_attempted: Vec<String>,
    },
    /// Refused before any write: the plan is not this access's, or the fresh
    /// reads no longer answered the reviewed set. Nothing was asked of the
    /// write path.
    Refused {
        /// The typed why.
        why: NoRemoveExecution,
    },
}

/// The confirmed execute (WI-1097): the re-verification, then the held
/// members' writes in the held order. Crate-internal over the
/// [`KubeRemove`] seam — the test seam is a recording substitute of the same
/// trait (never a parallel manager), the public door is
/// [`crate::cluster::ClusterAccess::app_remove_execute`], which supplies its
/// own target so a plan can only ever execute on the access it was prepared
/// for. A refused or cancelled re-verification writes nothing; a stop is
/// never retried and never widened.
pub(crate) fn execute_removal(
    kube: &dyn KubeRemove,
    target: &TargetRef,
    plan: Plan<RemovePlanPayload>,
    cancel: &CancellationToken,
) -> CoreResult<RemoveApplied> {
    // (0) A cancel that landed before the execute is the typed error, before
    // anything is asked or dispatched (B84's shape at this door).
    cancel.check()?;
    let payload = plan.payload;
    // (1) The original execution target, re-checked: the payload's target must
    // be the access this runs on — never the caller's second opinion, never a
    // webview-supplied name.
    if payload.target != *target {
        return Ok(RemoveApplied::Refused {
            why: NoRemoveExecution::WrongTarget {
                expected: target.name().to_string(),
                carried: payload.target.name().to_string(),
            },
        });
    }
    // (2) The reviewed set, RE-VERIFIED before the first write: the prepare
    // itself, re-run over the payload's PRIVATE selected name (the row the
    // user picked — never a name guessed from the held rows) with the held
    // scope and keep-data choice. The scope choice derives from the held
    // scope; the group label, the pinned visibility and every per-member
    // validation are the prepare's own, not a re-implementation here. A
    // cancelled or denied read is the read's own `Err` — nothing was written;
    // a typed refusal means the world no longer answers the review.
    let choice = match payload.scope {
        RemoveScope::ExactRegistration { .. } => RemoveScopeChoice::ThisRegistration,
        RemoveScope::LogicalGroup { .. } => RemoveScopeChoice::LogicalGroup,
    };
    let fresh = match prepare_removal(
        kube,
        target,
        &payload.selected,
        choice,
        payload.keep_data,
        cancel,
    )? {
        RemovePrepared::Ready { plan } => plan.payload,
        RemovePrepared::Refused { why } => {
            return Ok(RemoveApplied::Refused {
                why: NoRemoveExecution::ReviewRefused { why },
            });
        }
    };
    // (3) The fresh review must BE the held review: same scope, and every held
    // member answered with the same identity and displayed facts, none added
    // or missing — compared as a set, so list order alone is not a change.
    if let Some(registration) = divergence(&payload, &fresh) {
        return Ok(RemoveApplied::Refused {
            why: NoRemoveExecution::NoLongerAsReviewed { registration },
        });
    }
    // (4) A cancel that landed during the re-verification gets no write even
    // when the reads SUCCEEDED (B84).
    cancel.check()?;
    // (5) The writes, in the HELD (displayed) order. A cancel that lands
    // between members stops the run: the receipts stand, the rest are never
    // attempted. A member without a definitive answer stops it the same way —
    // no retry, no name-only fallback, no expansion. Every receipt names the
    // run's own scope (WI-1168): this access's target, and the transport's
    // one fixed namespace the writes address.
    let target = target.name();
    let namespace = crate::rollup::ARGOCD_NAMESPACE;
    let mut receipts = Vec::with_capacity(payload.registrations.len());
    for (index, registration) in payload.registrations.iter().enumerate() {
        if cancel.check().is_err() {
            return Ok(RemoveApplied::Stopped {
                receipts,
                not_attempted: held_names(&payload.registrations[index..]),
            });
        }
        let (receipt, complete) = remove_one(
            kube,
            registration,
            target,
            namespace,
            payload.keep_data,
            cancel,
        );
        let stopped_here = !complete;
        receipts.push(receipt);
        if stopped_here {
            return Ok(RemoveApplied::Stopped {
                receipts,
                not_attempted: held_names(&payload.registrations[index + 1..]),
            });
        }
    }
    Ok(RemoveApplied::Applied { receipts })
}

/// The held names of a slice of reviewed registrations.
fn held_names(registrations: &[ReviewedRegistration]) -> Vec<String> {
    registrations
        .iter()
        .map(|r| r.identity.name.clone())
        .collect()
}

/// The first divergence between the held review and the fresh one, or nothing
/// when they are the same reviewed set: the scope must resolve the same way,
/// and EVERY held member must be answered — under its own name — with the
/// same identity (name, uid, resourceVersion, finalizers) and the same
/// displayed facts (env, workloads, data risk), with no member added and none
/// missing. The comparison is a SET keyed by the held name: the cluster may
/// list the same members in another order, and that alone is not a change —
/// and the same holds INSIDE a member's owned-claim enumeration, which is
/// itself a namespace-wide list: the claim facts compare canonicalized the
/// way the preview displays them ([`same_displayed_facts`]), so a
/// reorder-only answer stays the reviewed set. An added, replaced, changed or
/// missing member — or an added, removed claim or a known-became-unavailable
/// inventory — names itself (or the selected row, when the set's shape
/// moved) and refuses the whole execute; the target is never expanded or
/// substituted.
fn divergence(held: &RemovePlanPayload, fresh: &RemovePlanPayload) -> Option<String> {
    if held.scope != fresh.scope || held.registrations.len() != fresh.registrations.len() {
        return Some(held.selected.clone());
    }
    for held_member in &held.registrations {
        let answered_same = fresh
            .registrations
            .iter()
            .find(|fresh_member| fresh_member.identity.name == held_member.identity.name)
            .is_some_and(|fresh_member| same_displayed_facts(held_member, fresh_member));
        if !answered_same {
            return Some(held_member.identity.name.clone());
        }
    }
    None
}

/// Whether a held member's fresh answer is still the member the confirmation
/// was about. The identity (name, uid, resourceVersion, finalizers), the env
/// and the workload inventory compare EXACTLY — those facts never loosen.
/// The data consequence compares as the preview displays it: the declared
/// kinds come from the reviewed object itself (a same-uid/same-rv object is
/// byte-the-same there, so exact equality is right), while the owned-claim
/// enumeration is a SEPARATE namespace-wide list whose order the cluster may
/// vary without any fact changing — so it compares canonicalized
/// ([`same_claims`]).
fn same_displayed_facts(held: &ReviewedRegistration, fresh: &ReviewedRegistration) -> bool {
    if held.identity != fresh.identity || held.env != fresh.env || held.workloads != fresh.workloads
    {
        return false;
    }
    match (&held.data, &fresh.data) {
        (DataConsequence::Retained, DataConsequence::Retained) => true,
        (
            DataConsequence::Cascade {
                declared: held_declared,
                claims: held_claims,
            },
            DataConsequence::Cascade {
                declared: fresh_declared,
                claims: fresh_claims,
            },
        ) => held_declared == fresh_declared && same_claims(held_claims, fresh_claims),
        _ => false,
    }
}

/// Two owned-claim inventories, equal exactly when the preview would display
/// the same rows: `Known` answers compare as the SORTED, DEDUPED set of their
/// kind/name/namespace identities — the display's own canonical rule
/// ([`super::prepare`]'s merged row) — so a reorder-only answer is the same
/// fact, an added or removed claim is not, and a duplicate listing changes
/// nothing the display would not already collapse. `Unavailable` compares by
/// its probe, and any crossing between `Known`, `Unavailable` and "never
/// enumerated" is a materially different displayed row — a refusal, never a
/// loosen.
fn same_claims(held: &Option<ClaimInventory>, fresh: &Option<ClaimInventory>) -> bool {
    match (held, fresh) {
        (None, None) => true,
        (Some(ClaimInventory::Known(held_items)), Some(ClaimInventory::Known(fresh_items))) => {
            canonical_display(held_items) == canonical_display(fresh_items)
        }
        (
            Some(ClaimInventory::Unavailable { probe: held_probe }),
            Some(ClaimInventory::Unavailable { probe: fresh_probe }),
        ) => held_probe == fresh_probe,
        _ => false,
    }
}

/// The display's canonical form of one enumeration: sorted by the row's
/// (kind, name, namespace) identity, duplicates collapsed — exactly the
/// merged-and-sorted rule the preview's [`super::prepare`] data row renders,
/// so "would the displayed row change" is the whole comparison.
fn canonical_display(items: &[DataRef]) -> Vec<DataRef> {
    let mut rows = items.to_vec();
    rows.sort_by(|a, b| (&a.kind, &a.name, &a.namespace).cmp(&(&b.kind, &b.name, &b.namespace)));
    rows.dedup();
    rows
}

/// ONE held member's removal (WI-1097): the keep-data patch first where the
/// reviewed finalizers were non-empty, the conditional delete only on the
/// patch's PROVEN receipt; everywhere else the one conditional delete on the
/// reviewed identity. The answer is the member's receipt and whether the run
/// may continue — a definitive completion (`Requested` / `AlreadyGone`)
/// continues, EVERY other end stops it. No retry, no name-only fallback: an
/// `Err` from the transport fired before dispatch (a door cancel, a refused
/// tempfile, a missing kubectl), so folding it into the receipt as NOT
/// ATTEMPTED is the truth, and the run stops.
fn remove_one(
    kube: &dyn KubeRemove,
    registration: &ReviewedRegistration,
    target: &str,
    namespace: &str,
    keep_data: bool,
    cancel: &CancellationToken,
) -> (RemovalReceipt, bool) {
    let identity = &registration.identity;
    let receipt_for = |finalizers: Option<FinalizersFact>, delete: DeleteFact| RemovalReceipt {
        registration: identity.name.clone(),
        target: target.to_string(),
        namespace: namespace.to_string(),
        finalizers,
        delete,
    };
    let is_complete =
        |delete: &DeleteFact| matches!(delete, DeleteFact::Requested | DeleteFact::AlreadyGone);
    // keep-data over a NON-EMPTY reviewed finalizer array: clear the EXACT
    // reviewed finalizers, then delete on the SERVER'S OWN receipt — the fresh
    // identity its response proved, never the reviewed resourceVersion again.
    if keep_data && !identity.finalizers.is_empty() {
        return match kube.remove_finalizers(
            &identity.name,
            &identity.uid,
            &identity.resource_version,
            &identity.finalizers,
            cancel,
        ) {
            Ok(KubeFinalizersPatched::Patched {
                uid,
                resource_version,
            }) => {
                let delete = match kube.delete_application(
                    &identity.name,
                    &uid,
                    &resource_version,
                    cancel,
                ) {
                    Ok(verdict) => delete_fact(verdict),
                    // Provably nothing dispatched: the acknowledged patch
                    // stands, the chained delete was never attempted — the
                    // partial change is the receipt's own fact.
                    Err(_) => DeleteFact::NotAttempted,
                };
                let complete = is_complete(&delete);
                (
                    receipt_for(Some(FinalizersFact::Acknowledged), delete),
                    complete,
                )
            }
            // Confirmed disappearance AT the patch: nothing left to clear, and
            // no second request is spent proving what the server already
            // proved.
            Ok(KubeFinalizersPatched::AlreadyGone) => (
                receipt_for(Some(FinalizersFact::AlreadyGone), DeleteFact::AlreadyGone),
                true,
            ),
            // The whole patch definitively refused on its identity tests,
            // atomically-nowhere: nothing changed, no delete gets chained.
            Ok(KubeFinalizersPatched::Conflict) => (
                receipt_for(Some(FinalizersFact::NotDone), DeleteFact::NotAttempted),
                false,
            ),
            Ok(KubeFinalizersPatched::Refused { kind }) => (
                receipt_for(
                    Some(FinalizersFact::Refused { kind }),
                    DeleteFact::NotAttempted,
                ),
                false,
            ),
            // IdentityUnknown and Unknown: the patch MAY have landed, but the
            // answer proves no receipt and no verdict — STOP. No chained delete
            // (an honest precondition does not exist), no retry, no name-only
            // fallback.
            Ok(KubeFinalizersPatched::IdentityUnknown) | Ok(KubeFinalizersPatched::Unknown) => (
                receipt_for(Some(FinalizersFact::Uncertain), DeleteFact::NotAttempted),
                false,
            ),
            // Before dispatch: nothing ran, the change was never made.
            Err(_) => (
                receipt_for(Some(FinalizersFact::NotAttempted), DeleteFact::NotAttempted),
                false,
            ),
        };
    }
    // A plain remove (cascade) — and keep-data over a reviewed EMPTY finalizer
    // array, where there is nothing to clear and the reviewed identity IS the
    // delete's precondition: the ONE conditional delete.
    let delete = match kube.delete_application(
        &identity.name,
        &identity.uid,
        &identity.resource_version,
        cancel,
    ) {
        Ok(verdict) => delete_fact(verdict),
        // Provably nothing dispatched: the delete was never attempted.
        Err(_) => DeleteFact::NotAttempted,
    };
    let complete = is_complete(&delete);
    (receipt_for(None, delete), complete)
}

/// The transport's delete verdict, as the receipt's typed fact — one
/// classification, no server text anywhere in it.
fn delete_fact(verdict: KubeDeleted) -> DeleteFact {
    match verdict {
        KubeDeleted::Deleted => DeleteFact::Requested,
        KubeDeleted::AlreadyGone => DeleteFact::AlreadyGone,
        KubeDeleted::Conflict => DeleteFact::Conflict,
        KubeDeleted::Refused { kind } => DeleteFact::Refused { kind },
        KubeDeleted::Unknown => DeleteFact::Unknown,
    }
}
