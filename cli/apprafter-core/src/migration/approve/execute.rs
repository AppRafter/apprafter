// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1185 — the confirmed execute of the approval plan: the JOIN of the
//! accepted read-only prepare ([`super`](super)) and the MigrationPlan
//! approval write transport ([`crate::kube::KubeMigrationWrite`]). The
//! input is NOT a set of names, and never anything the wire produced: it is
//! the ready plan [`ApprovePrepared::Ready`](super::ApprovePrepared::Ready)
//! returned — a `Plan` has no `Deserialize` and its
//! [`ApprovePlanPayload`] is `#[serde(skip)]`, so the only plans in
//! existence are the ones a prepare built in Rust, and the caller hands one
//! over only after it was confirmed through the native OS gesture. Every
//! fact the write needs comes from that payload — including the exact
//! namespace/name address and the held identity.
//!
//! The order is the prepare's, repeated at the write's door, because
//! between the review and the confirm the world moved:
//!
//! 1. A cancel that landed before anything runs is the typed error —
//!    nothing was read, nothing dispatched.
//! 2. The plan executes on the access it was prepared for: the payload's
//!    target must be THIS target ([`NoMigrationApprovalExecution::
//!    WrongTarget`] before any read — one access never writes on another
//!    target's cluster).
//! 3. The reviewed approval is RE-VERIFIED before the write, by re-reading
//!    the exact address through the SAME gates the prepare ran
//!    ([`super::read_reviewed`]). A refused or cancelled read is the
//!    read's own `Err` (nothing was written); a typed refusal is
//!    [`NoMigrationApprovalExecution::ReviewRefused`] — the plan gone
//!    (`missing`), its phase no longer the literal pending one
//!    (`not_pending`, the observed value riding), its identity unholdable.
//!    A fresh answer whose identity no longer matches the held one — a
//!    replacement (a different uid) or ANY rewrite since the review (a
//!    moved resourceVersion: the review bound content and status at that
//!    exact version) — is [`NoMigrationApprovalExecution::
//!    NoLongerAsReviewed`]. Nothing is executed against a stale review;
//!    the caller prepares anew.
//! 4. A cancel that landed during the re-verification gets no write even
//!    when the read SUCCEEDED.
//! 5. Then the ONE write: exactly ONE guarded status-subresource patch
//!    whose body is only `status.phase: approved` plus the JUST-RE-VERIFIED
//!    uid and resourceVersion as the apiserver's own preconditions — so a
//!    replacement racing in after the freshness read is refused by the
//!    apiserver itself. No fallback, no retry, no second write, no
//!    name-only re-send.
//!
//! # What the outcome proves, and what it never claims
//!
//! [`MigrationApprovalFact::Recorded`] is the apiserver's OWN acceptance of
//! the status patch: the approval is RECORDED on the reviewed identity —
//! and the MigrationPlan controller still has to EXECUTE the approved
//! changes afterwards (nothing here ever says a migration ran, is running,
//! or completed; `confirmed acceptance is not execution`). A 403 is
//! [`MigrationApprovalFact::Refused`] (the classified kind alone — the
//! write DENIAL, surfaced), a late replacement the guards caught is
//! [`MigrationApprovalFact::Conflict`], a write refused before dispatch is
//! [`MigrationApprovalFact::NotAttempted`] — provably nothing ran. A lost
//! reply is [`MigrationApprovalFact::Unknown`] — the receipt carries ONE
//! exact readback's observed phase (the LATER OBSERVATION, clearly a
//! reading, not the write's verdict; `None` when the readback answers
//! nothing usable) and NEVER a repeat write. The outcome carries names,
//! classified kinds and observed phases only — no uid, no resourceVersion,
//! no server text.

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::migration::KubeApprovalPatched;
use crate::kube::{KubeErrorKind, KubeMigrationWrite};
use crate::op::Plan;
use crate::target_ref::TargetRef;

use super::{read_reviewed, ApprovePlanPayload, NoMigrationApproval};

#[cfg(test)]
mod tests;

/// What the ONE guarded status patch answered (WI-1185) — the receipt's
/// fact. `Recorded` is the apiserver's acceptance: the approval is
/// RECORDED on the reviewed identity, and the controller's execution of the
/// approved changes is still to come — never claimed here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "approval",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum MigrationApprovalFact {
    /// kubectl exited 0: the apiserver accepted the guarded status patch,
    /// whose body carried the just-reverified uid and resourceVersion —
    /// where the server honors them the acceptance is bound to THIS
    /// identity. The approval is RECORDED — the phase write is confirmed;
    /// the controller's execution of the changes is a later event no arm
    /// claims.
    Recorded,
    /// The apiserver's definitive 409 — the patch's identity guards refused:
    /// the plan under the name no longer carries the identity the fresh
    /// re-verification answered (a post-read replacement or rewrite,
    /// refused on the wire). Nothing was patched; never retried, never
    /// re-sent name-only.
    Conflict,
    /// The apiserver refused the patch BEFORE any commit (a 401, a 403, a
    /// kind nothing serves, a body it would not take): the classified kind
    /// alone — the write denial, surfaced, no server text. Nothing was
    /// patched.
    Refused {
        /// The classified kind.
        kind: KubeErrorKind,
    },
    /// Dispatched, no definitive verdict: whether the approval landed is
    /// NOT known. The receipt carries ONE exact readback's observed phase —
    /// the LATER OBSERVATION, a reading of the plan as it stands now
    /// (`approved` when the write did land, `pending-approval` when it did
    /// not, whatever else the controller wrote since), and `None` when the
    /// readback answers nothing usable. The observation is never folded
    /// into the write's verdict, and the patch is never re-sent.
    Unknown {
        /// The observed phase, verbatim; omitted when the exact readback
        /// answers nothing usable (gone, replaced, or the read itself
        /// failed).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        observed_phase: Option<String>,
    },
    /// Never attempted — the write was refused at the transport's door (a
    /// cancel that landed first, a refused tempfile or marker): provably
    /// nothing ran, so no readback is owed.
    NotAttempted,
}

/// How a confirmed approval ended (WI-1185): the honest minimum, ONE write
/// — or none, with the reason said. The `patched` arm's fact is the
/// write's own verdict (recorded, conflicted, refused, uncertain or
/// not-attempted); it is never a claim that the migration executed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "approve",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum MigrationApproveExecuted {
    /// The ONE guarded status patch was asked for, and its verdict is the
    /// fact. The arm carries the run's own target (WI-1168) so a refusal's
    /// words can name the cluster it acted on.
    Patched {
        /// The named target the run acted on — this access's own target.
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional))]
        target: Option<String>,
        /// The exact namespace the plan lives in.
        namespace: String,
        /// The exact plan name.
        name: String,
        /// The patch's verdict.
        approval: MigrationApprovalFact,
    },
    /// Refused before any write: the plan is not this access's, or the
    /// fresh re-read no longer answers the reviewed approval. Nothing was
    /// asked of the write path.
    Refused {
        /// The typed why.
        why: NoMigrationApprovalExecution,
    },
}

/// Why a confirmed execute refused before any write (WI-1185). A cancelled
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
pub enum NoMigrationApprovalExecution {
    /// The plan was prepared on another target than the access this runs
    /// on — one access never writes on another target's cluster.
    WrongTarget {
        /// The target this access was opened for.
        expected: String,
        /// The target the carried plan was prepared on.
        carried: String,
    },
    /// The fresh re-verification refused outright — the typed prepare
    /// refusal, re-derived at the write's door by the SAME gates: the plan
    /// gone from its exact address, its phase no longer the literal
    /// pending one (the observed value riding), or its identity unholdable.
    /// Nothing was written.
    ReviewRefused {
        /// The typed why.
        why: NoMigrationApproval,
    },
    /// The plan at the exact address no longer IS the reviewed one: a
    /// replacement (a different uid) or any rewrite since the review (a
    /// moved resourceVersion — the review bound content and status at that
    /// exact version). Nothing is approved against a stale review; the
    /// caller prepares anew.
    NoLongerAsReviewed {
        /// The requested namespace — the address a client's refusal shows.
        namespace: String,
        /// The requested name.
        name: String,
    },
}

/// The confirmed execute (WI-1185): the re-verification, then the ONE
/// write the reviewed plan bounded. Crate-internal over the
/// [`KubeMigrationWrite`] seam — the test seam is a recording substitute of
/// the same trait (never a parallel manager), the public door is
/// [`ClusterAccess::migration_approve_execute`], which supplies its own
/// target so a plan can only ever execute on the access it was prepared
/// for. A refused or cancelled re-verification writes nothing; a refused,
/// conflicted or lost write is never retried and never widened.
pub(crate) fn execute_migration_approval(
    kube: &dyn KubeMigrationWrite,
    target: &TargetRef,
    plan: Plan<ApprovePlanPayload>,
    cancel: &CancellationToken,
) -> CoreResult<MigrationApproveExecuted> {
    // (0) A cancel that landed before the execute is the typed error, before
    // anything is asked or dispatched.
    cancel.check()?;
    let payload = plan.payload;
    let namespace = payload.namespace.as_str();
    let name = payload.name.as_str();
    // (1) The original execution target, re-checked: the payload's target
    // must be the access this runs on — never the caller's second opinion,
    // never a webview-supplied name.
    if payload.target != *target {
        return Ok(MigrationApproveExecuted::Refused {
            why: NoMigrationApprovalExecution::WrongTarget {
                expected: target.name().to_string(),
                carried: payload.target.name().to_string(),
            },
        });
    }
    // (2) The reviewed approval, RE-VERIFIED before the write: the SAME
    // exact-address read and gates the prepare ran. A cancelled or denied
    // read is the read's own `Err` — nothing was written; a typed refusal
    // means the world no longer answers the review.
    let fresh = match read_reviewed(kube, namespace, name, cancel)? {
        super::ReviewedPlan::Ready { identity, .. } => identity,
        super::ReviewedPlan::Missing => {
            return Ok(MigrationApproveExecuted::Refused {
                why: NoMigrationApprovalExecution::ReviewRefused {
                    why: NoMigrationApproval::Missing {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                    },
                },
            });
        }
        super::ReviewedPlan::NotPending { observed } => {
            return Ok(MigrationApproveExecuted::Refused {
                why: NoMigrationApprovalExecution::ReviewRefused {
                    why: NoMigrationApproval::NotPending {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                        observed,
                    },
                },
            });
        }
        super::ReviewedPlan::Unholdable => {
            return Ok(MigrationApproveExecuted::Refused {
                why: NoMigrationApprovalExecution::ReviewRefused {
                    why: NoMigrationApproval::UnholdableIdentity {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                    },
                },
            });
        }
    };
    // (3) The fresh answer must BE the reviewed one: the same uid (a
    // same-named replacement authorizes approving nothing) AND the same
    // resourceVersion (ANY write since the review — spec or status — moved
    // it, and the review bound what it approved to that exact version).
    // Nothing is executed against a stale review.
    if fresh.uid != payload.identity.uid
        || fresh.resource_version != payload.identity.resource_version
    {
        return Ok(MigrationApproveExecuted::Refused {
            why: NoMigrationApprovalExecution::NoLongerAsReviewed {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    // (4) A cancel that landed during the re-verification gets no write even
    // when the read SUCCEEDED.
    cancel.check()?;
    // (5) The ONE write, carrying the JUST-RE-VERIFIED identity as the
    // apiserver's own preconditions, so a replacement racing in after the
    // freshness read is refused by the apiserver itself. `Err` fires only
    // where nothing was provably dispatched, and reads `NotAttempted`;
    // every ambiguous end is the truthful `Unknown`, answered by ONE exact
    // readback — never a re-send.
    let approval = match kube.patch_plan_approval(
        name,
        namespace,
        &fresh.uid,
        &fresh.resource_version,
        cancel,
    ) {
        Ok(KubeApprovalPatched::Recorded) => MigrationApprovalFact::Recorded,
        Ok(KubeApprovalPatched::Conflict) => MigrationApprovalFact::Conflict,
        Ok(KubeApprovalPatched::Refused { kind }) => MigrationApprovalFact::Refused { kind },
        Ok(KubeApprovalPatched::Unknown) => MigrationApprovalFact::Unknown {
            observed_phase: readback_phase(kube, namespace, name, &fresh.uid, cancel),
        },
        Err(_) => MigrationApprovalFact::NotAttempted,
    };
    Ok(MigrationApproveExecuted::Patched {
        target: Some(target.name().to_string()),
        namespace: namespace.to_string(),
        name: name.to_string(),
        approval,
    })
}

/// The lost reply's ONE exact readback (WI-1185): the plan at the exact
/// address, its observed phase verbatim when the answer IS this plan (its
/// own namespace, name and uid), `None` on every other end — gone,
/// replaced, or the read itself failed (a cancel among them). A reading,
/// never a verdict, and the patch is never re-sent on any of these ends.
pub(in crate::migration) fn readback_phase(
    kube: &dyn KubeMigrationWrite,
    namespace: &str,
    name: &str,
    uid: &str,
    cancel: &CancellationToken,
) -> Option<String> {
    use super::{plan_point_get, text};
    let object = kube.get(&plan_point_get(namespace, name), cancel).ok()??;
    let is_this_plan = text(&object, "/metadata/namespace").as_deref() == Some(namespace)
        && text(&object, "/metadata/name").as_deref() == Some(name)
        && text(&object, "/metadata/uid").as_deref() == Some(uid);
    if !is_this_plan {
        return None;
    }
    text(&object, "/status/phase").filter(|p| !p.is_empty())
}

impl ClusterAccess {
    /// The approval execute (WI-1185): consume the ready plan
    /// [`Self::migration_approve_prepare`](crate::cluster::ClusterAccess::
    /// migration_approve_prepare) produced — after the caller confirmed it
    /// through the native OS gesture — and send the ONE guarded status
    /// patch the reviewed plan bounded on THIS access's own target. The
    /// plan's private payload binds the target, the exact address and the
    /// held identity, and this door supplies its own target, so a plan can
    /// only ever execute on the access it was prepared for (a plan carried
    /// from another connection is the typed
    /// [`NoMigrationApprovalExecution::WrongTarget`] refusal before any
    /// read). Before the write the reviewed approval is freshly
    /// RE-VERIFIED by re-running the prepare's exact read and gates: a
    /// replaced or rewritten plan (a moved uid or resourceVersion) or a
    /// phase no longer the literal pending one is the typed refusal —
    /// never a widened or substituted target, never an approval past a
    /// check-and-write race. The write then runs as exactly ONE guarded
    /// status-subresource patch — only `status.phase`, the apiserver's own
    /// uid/resourceVersion preconditions in the body — over the ONE
    /// [`crate::kube::KubeMigrationWrite`] seam (no second kubectl
    /// transport, no status writer). A refused, conflicted or lost write
    /// ends as that typed fact — the lost reply answered by ONE exact
    /// readback's observed phase, never a re-send — and no arm ever claims
    /// the migration executed: the approval is RECORDED; the
    /// MigrationPlan controller executes the approved changes afterwards.
    /// No raw cluster object or server stderr ever rides on an outcome. A
    /// cancellation before any write is `Err(Cancelled)` and provably
    /// wrote nothing.
    pub fn migration_approve_execute(
        &self,
        plan: Plan<ApprovePlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<MigrationApproveExecuted> {
        let Some(kube) = self.kube().migration_writes() else {
            return Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail:
                    "the approval execute door found no migration write transport on this access"
                        .to_string(),
            });
        };
        execute_migration_approval(kube, self.target(), plan, cancel)
    }
}
