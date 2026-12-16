// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1121 — the confirmed execute of the unpin plan: the JOIN of the
//! accepted read-only prepare ([`super`](super)) and the Unpin write
//! transport ([`crate::kube::rollback::KubeUnpinWrite`]). The input is NOT
//! a set of names, and never anything the wire produced: it is the ready
//! plan [`UnpinPrepared::Ready`](super::UnpinPrepared::Ready) returned — a
//! `Plan` has no `Deserialize` and its [`UnpinPlanPayload`] is
//! `#[serde(skip)]`, so the only plans in existence are the ones a prepare
//! built in Rust, and the caller hands one over only after it was
//! confirmed. Every fact the write needs comes from that payload —
//! including the ORIGINAL pick (`--workload` as typed, or `None` for the
//! bundle's sole default), retained privately so the re-verification
//! re-resolves THE SAME choice on the SAME registration — never a re-guessed
//! sole pick on a bundle that has since grown, and never a second caller
//! opinion. A webview-supplied name has no door here.
//!
//! The order is the prepare's, repeated at the write's door, because
//! between the review and the confirm the world moved:
//!
//! 1. A cancel that landed before anything runs is the typed error —
//!    nothing was read, nothing dispatched.
//! 2. The plan executes on the access it was prepared for: the payload's
//!    target must be THIS target ([`NoUnpinExecution::WrongTarget`] before
//!    any read — one access never writes on another target's cluster).
//! 3. The reviewed release is RE-VERIFIED before the write, by re-running
//!    the prepare itself over the payload's PRIVATE selected name with the
//!    RETAINED original pick. A refused or cancelled read is the read's own
//!    `Err` (nothing was written); a typed refusal is
//!    [`NoUnpinExecution::ReviewRefused`]. A fresh answer that no longer
//!    matches the held one is [`NoUnpinExecution::NoLongerAsReviewed`] —
//!    the registration must be the SAME object (its apiserver uid: a
//!    same-named recreated registration authorizes releasing nothing), and
//!    the material review must be unchanged, compared through the PRIVATE
//!    payload values and never their redacted wire text: the same workload
//!    and namespace the pick resolves to (a sole default that silently
//!    drifted to another workload refuses), the same CR identity (a
//!    same-name replacement is refused, never released over), the same REAL
//!    pin value, the same tag as reviewed — `None` staying `None`, a moved
//!    or newly appearing or vanished tag refusing (the roll-forward
//!    destination is part of what the confirmation was about) — and the
//!    same measured pin-manager ownership. A pin genuinely absent at the
//!    fresh read is [`UnpinExecuted::AlreadyUnpinned`] — an answer, zero
//!    writes, never a successful release.
//! 4. A cancel that landed during the re-verification gets no write even
//!    when the reads SUCCEEDED.
//! 5. Then the ONE write: exactly ONE identity-guarded sparse SSA from the
//!    shared builder's `pin_manifest(name, ns, None)` — EMPTY annotations,
//!    nothing else — under the ONE `apprafter-cli-pin` manager, carrying
//!    the JUST-RE-VERIFIED fresh uid and resourceVersion IN the document
//!    (SSA reads them as preconditions and strips them before ownership is
//!    computed). No fallback create, no retry, no second object, no
//!    generic submitter: the transport is
//!    [`crate::kube::rollback::KubeUnpinWrite`]'s one method over the
//!    existing classifier.
//!
//! # What the outcome proves, and what it never claims
//!
//! [`UnpinReleaseFact::Requested`] is the apiserver's OWN acceptance of the
//! release apply: the ownership change was REQUESTED — Argo CD and the
//! operator reconcile afterwards, and no arm here ever says the annotation
//! disappeared or the images rolled forward. A 403 is
//! [`UnpinReleaseFact::Refused`], a late replacement the guards caught is
//! [`UnpinReleaseFact::Conflict`], a lost reply is
//! [`UnpinReleaseFact::Unknown`] — each its own typed fact, never retried,
//! never folded into another; read status instead of guessing. A write
//! refused before dispatch is [`UnpinReleaseFact::NotAttempted`] — provably
//! nothing ran. The outcome carries names and classified kinds only — no
//! uid, no resourceVersion, no managedFields, no server text.

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::rollback::KubePinReleased;
use crate::kube::KubeErrorKind;
use crate::kube::KubeUnpinWrite;
use crate::op::Plan;
use crate::target_ref::TargetRef;

use super::{prepare_unpin_reviewed, NoUnpinPlan, UnpinPlanPayload, UnpinReview};

#[cfg(test)]
mod tests;

/// What the ONE release server-side apply answered (WI-1121) — the
/// receipt's fact. `Requested` is the apiserver's acceptance of the release:
/// the pin-manager ownership change was REQUESTED, and the operator's
/// reconcile decides afterwards what the workload actually runs — never
/// claimed as the pin being gone or the workload having moved here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "release", rename_all = "snake_case")]
pub enum UnpinReleaseFact {
    /// The apiserver accepted the guarded release apply under the pin
    /// manager: the pin-manager ownership of the reviewed CR is relinquished
    /// from this moment. The release is REQUESTED — not the annotation
    /// proven gone, not the images proven rolled forward, and no claim about
    /// when the operator reconciles.
    Requested,
    /// The apiserver's definitive 409 — the apply's identity guards refused:
    /// the CR under the name no longer carries the identity the fresh
    /// re-verification answered (a post-read replacement, refused on the
    /// wire). Nothing was applied; never retried, never re-sent name-only.
    Conflict,
    /// The apiserver refused the apply BEFORE any commit (a 401, a 403, a
    /// kind nothing serves, a body it would not take): the classified kind
    /// alone — no server text. Nothing was applied.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the release landed is NOT
    /// known. Truthfully ambiguous — never retried, never claimed either
    /// way; read status instead of guessing.
    Unknown,
    /// Never attempted — the write was refused at the transport's door (a
    /// cancel that landed first, a refused tempfile or marker): provably
    /// nothing ran.
    NotAttempted,
}

/// How a confirmed unpin ended (WI-1121): the honest minimum, ONE write —
/// or none, with the reason said. Never a completed no-pin claim: requested,
/// already-unpinned (measured at the fresh read), or the typed refusal.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "unpin",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum UnpinExecuted {
    /// The release apply ran: exactly ONE guarded sparse SSA was asked for,
    /// and its fact is the receipt. The pin's release is REQUESTED — what
    /// the workload runs next is the operator's reconcile to show; where
    /// the truth is wanted, status is read. The arm carries the run's own
    /// target (WI-1168) so a definitive refusal's words can name the
    /// cluster it acted on.
    Released {
        /// The selected registration the workload belongs to.
        application: String,
        /// The named target the run acted on — this access's own target,
        /// the same one the refusal arms name. Optional on the wire only
        /// for answers that predate the field; the execute always fills it.
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional))]
        target: Option<String>,
        /// The workload whose pin was released.
        workload: String,
        /// The namespace the registration places it in.
        namespace: String,
        /// The release apply's fact.
        release: UnpinReleaseFact,
    },
    /// The fresh re-verification read the CR and found NO pin annotation:
    /// there is nothing to release, and NOTHING was written — an answer,
    /// never a successful release and never an error. Same optional target
    /// as [`UnpinExecuted::Released`].
    AlreadyUnpinned {
        /// The selected registration the workload belongs to.
        application: String,
        /// The named target the run acted on (WI-1168), as `Released`'s.
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional))]
        target: Option<String>,
        /// The workload whose CR was read.
        workload: String,
        /// The namespace it was read in.
        namespace: String,
    },
    /// Refused before any write: the plan is not this access's, or the
    /// fresh reads no longer answer the reviewed release. Nothing was asked
    /// of the write path.
    Refused {
        /// The typed why.
        why: NoUnpinExecution,
    },
}

/// Why a confirmed execute refused before any write (WI-1121). A cancelled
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
pub enum NoUnpinExecution {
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
    /// bundle grown ambiguous, the CR gone unsynced, a Git- or foreign- or
    /// co-owned or otherwise unprovable pin, a pin manager holding fields
    /// beyond the two annotations. No plan exists to execute; nothing was
    /// written.
    ReviewRefused {
        /// The typed why.
        why: NoUnpinPlan,
    },
    /// The fresh reads no longer answer the reviewed release: the
    /// registration replaced under the same name, the pick resolving to a
    /// different workload or namespace now, the CR replaced under the same
    /// name, the pin value moved, the tag moved or appeared or vanished,
    /// or the pin manager's measured ownership changed. Nothing is executed
    /// against a stale review; the caller prepares anew.
    NoLongerAsReviewed {
        /// The registration (as selected), or the workload whose fresh
        /// answer diverged — the name a client's refusal shows.
        about: String,
    },
}

/// The confirmed execute (WI-1121): the re-verification, then the ONE
/// write the reviewed plan bounded. Crate-internal over the
/// [`KubeUnpinWrite`] seam — the test seam is a recording substitute of the
/// same trait (never a parallel manager), the public door is
/// [`ClusterAccess::app_unpin_execute`], which supplies its own target so a
/// plan can only ever execute on the access it was prepared for. A refused
/// or cancelled re-verification writes nothing; a refused, conflicted or
/// lost write is never retried and never widened.
pub(crate) fn execute_unpin(
    kube: &dyn KubeUnpinWrite,
    target: &TargetRef,
    plan: Plan<UnpinPlanPayload>,
    cancel: &CancellationToken,
) -> CoreResult<UnpinExecuted> {
    // (0) A cancel that landed before the execute is the typed error, before
    // anything is asked or dispatched.
    cancel.check()?;
    let payload = plan.payload;
    // (1) The original execution target, re-checked: the payload's target
    // must be the access this runs on — never the caller's second opinion,
    // never a webview-supplied name.
    if payload.target != *target {
        return Ok(UnpinExecuted::Refused {
            why: NoUnpinExecution::WrongTarget {
                expected: target.name().to_string(),
                carried: payload.target.name().to_string(),
            },
        });
    }
    // (2) The reviewed release, RE-VERIFIED before the write: the accepted
    // prepare itself, re-run over the payload's PRIVATE selected name with
    // the RETAINED ORIGINAL pick — an explicit `--workload` re-answers
    // against the fresh refs by the same words it was confirmed by, an
    // unnamed sole pick re-resolves only an unambiguous sole. Every
    // validation is the prepare's own, not a re-implementation here. A
    // cancelled or denied read is the read's own `Err` — nothing was
    // written; a typed refusal means the world no longer answers the
    // review. The inner result carries the fresh no-pin answer's exact
    // identities, so the branch below can tell the reviewed objects'
    // genuine no-pin from a replacement's.
    let fresh = match prepare_unpin_reviewed(
        kube,
        target,
        &payload.selected,
        payload.pick.as_deref(),
        cancel,
    )? {
        UnpinReview::Ready { plan, .. } => plan.payload,
        UnpinReview::AlreadyUnpinned {
            workload,
            namespace,
            registration,
            workload_cr,
        } => {
            // The honest no-op — but ONLY on the SAME two objects the
            // review bound. A same-name replacement at EITHER level whose
            // fresh CR carries no pin is a changed world, never a no-op
            // for a stranger's object: the registration's uid and the CR's
            // uid must both still be the reviewed ones (a resourceVersion
            // that moved alone is not a divergence), beside the same
            // workload and namespace. No additional read: the identities
            // ride the fresh no-pin observation itself, and none of them
            // ever reaches the wire.
            if registration.uid != payload.registration.uid {
                return Ok(refused_no_longer(&payload.selected));
            }
            if workload != payload.workload
                || namespace != payload.namespace
                || workload_cr.uid != payload.workload_cr.uid
            {
                return Ok(refused_no_longer(&payload.workload));
            }
            return Ok(UnpinExecuted::AlreadyUnpinned {
                application: payload.selected,
                target: Some(target.name().to_string()),
                workload,
                namespace,
            });
        }
        UnpinReview::Refused { why } => {
            return Ok(UnpinExecuted::Refused {
                why: NoUnpinExecution::ReviewRefused { why },
            });
        }
    };
    // (3) The fresh answer must BE the reviewed one — the registration's
    // uid first (a same-named recreated registration authorizes releasing
    // nothing), then the material facts of the review, compared through the
    // PRIVATE payload values and never their redacted wire text: the same
    // workload and namespace, the same CR uid (a same-name replacement is
    // refused, never released over), the same real pin, the same tag as
    // reviewed (None staying None — a moved, newly appearing or vanished
    // tag changes the roll-forward destination the confirmation was about),
    // and the same measured ownership. A resourceVersion that moved alone
    // is not a divergence; the write carries the fresh one.
    if payload.registration.uid != fresh.registration.uid {
        return Ok(refused_no_longer(&payload.selected));
    }
    if payload.workload != fresh.workload
        || payload.namespace != fresh.namespace
        || payload.workload_cr.uid != fresh.workload_cr.uid
        || payload.pin != fresh.pin
        || payload.tag != fresh.tag
        || payload.pin_manager != fresh.pin_manager
    {
        return Ok(refused_no_longer(&payload.workload));
    }
    // (4) A cancel that landed during the re-verification gets no write even
    // when the reads SUCCEEDED.
    cancel.check()?;
    // (5) The ONE write, carrying the JUST-RE-VERIFIED identity — the fresh
    // uid AND resourceVersion — as the document's guards, so a replacement
    // racing in after the freshness read is refused by the apiserver
    // itself. `Err` fires only where nothing was provably dispatched, and
    // reads `NotAttempted`; every ambiguous end is the truthful `Unknown`.
    // No retry, no fallback create, no name-only re-send, no second object.
    let release = match kube.apply_workload_unpin(
        &payload.workload,
        &payload.namespace,
        &fresh.workload_cr.uid,
        &fresh.workload_cr.resource_version,
        cancel,
    ) {
        Ok(KubePinReleased::Released) => UnpinReleaseFact::Requested,
        Ok(KubePinReleased::Conflict) => UnpinReleaseFact::Conflict,
        Ok(KubePinReleased::Refused { kind }) => UnpinReleaseFact::Refused { kind },
        Ok(KubePinReleased::Unknown) => UnpinReleaseFact::Unknown,
        // Fired before dispatch (a door cancel, a refused tempfile or
        // marker, a missing kubectl): provably nothing ran.
        Err(_) => UnpinReleaseFact::NotAttempted,
    };
    Ok(UnpinExecuted::Released {
        application: payload.selected.clone(),
        target: Some(target.name().to_string()),
        workload: payload.workload.clone(),
        namespace: payload.namespace.clone(),
        release,
    })
}

fn refused_no_longer(about: &str) -> UnpinExecuted {
    UnpinExecuted::Refused {
        why: NoUnpinExecution::NoLongerAsReviewed {
            about: about.to_string(),
        },
    }
}

impl ClusterAccess {
    /// The unpin execute (WI-1121): consume the ready plan
    /// [`Self::app_unpin_prepare`](crate::cluster::ClusterAccess::
    /// app_unpin_prepare) produced — after the caller confirmed it — and
    /// send the ONE release apply the reviewed plan bounded on THIS
    /// access's own target. The plan's private payload binds the target,
    /// the originally selected registration, the caller's ORIGINAL
    /// workload pick and every held identity, and this door supplies its
    /// own target, so a plan can only ever execute on the access it was
    /// prepared for (a plan carried from another connection is the typed
    /// [`NoUnpinExecution::WrongTarget`] refusal before any read). Before
    /// the write the reviewed release is freshly RE-VERIFIED by re-running
    /// the accepted prepare over the payload's selected name with the
    /// RETAINED pick: a replaced registration or workload CR, a drifted
    /// sole pick, a moved pin or tag, or a changed pin-manager ownership
    /// is the typed refusal — and a pin genuinely absent at the fresh read
    /// is the honest `AlreadyUnpinned` answer — never a widened or
    /// substituted target, and a same-name replacement is refused, never
    /// released over. The write then runs as exactly ONE identity-guarded
    /// sparse server-side apply of the shared builder's
    /// `pin_manifest(name, ns, None)` — EMPTY annotations, nothing else —
    /// under the ONE `apprafter-cli-pin` manager, carrying the
    /// JUST-RE-VERIFIED uid and resourceVersion IN the document, over the
    /// ONE [`crate::kube::rollback::KubeUnpinWrite`] seam (no second
    /// kubectl transport, no generic submitter). A refused, conflicted or
    /// unknown write ends as that typed fact: no fallback create, no
    /// retry, no second object, and no claim that the annotation
    /// disappeared or the images rolled forward — the release is
    /// REQUESTED; where the truth is wanted, status is read. No raw
    /// cluster object or server stderr ever rides on an outcome. A
    /// cancellation before any write is `Err(Cancelled)` and provably
    /// wrote nothing.
    pub fn app_unpin_execute(
        &self,
        plan: Plan<UnpinPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<UnpinExecuted> {
        let Some(kube) = self.kube().unpin_writes() else {
            return Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: "the unpin execute door found no unpin write transport on this access"
                    .to_string(),
            });
        };
        execute_unpin(kube, self.target(), plan, cancel)
    }
}
