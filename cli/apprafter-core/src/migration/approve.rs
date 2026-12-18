// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The MigrationPlan approval prepare (D.7, WI-1185): the read-only review
//! of ONE exact plan, prepared from the cluster's own answers and nothing
//! else — the exact `namespace/name` point GET (never a bare-name search),
//! the plan's whole typed detail as the reviewed content, the phase gate
//! and the holdable identity, and the bounded approval plan the later
//! confirmed execute runs. NOTHING is written: no patch, no child beyond
//! the shared seam, no CLI or GUI here.
//!
//! # The phase gate is the write's, not the list's
//!
//! A plan whose `status.phase` is missing, `null`, or empty DISPLAYS as
//! pending in the list (`pending_plans`' default — a plan the controller
//! has only just created is waiting), but it is NOT pending here: the
//! approval write must be confirmed against a plan whose actual recorded
//! phase is the literal [`PHASE_PENDING_APPROVAL`]. An observed phase that
//! is anything else — or no phase at all — is the typed
//! [`NoMigrationApproval::NotPending`] refusal with the observed value
//! carried verbatim (an absence carried as an explicit absence), fail
//! closed, holding nothing. The read-only list and detail keep their own
//! defaulting; this gate never weakens them and never reads as them.
//!
//! # What the wire sees, and what it never sees
//!
//! The ready answer carries the plan's whole [`MigrationPlanDetail`] — the
//! reviewed content, whose `spec.trigger.approvedSpecHash` is present or
//! explicitly absent — and nothing private: the payload
//! ([`ApprovePlanPayload`], `#[serde(skip)]`) binds the exact target, the
//! exact namespace/name and the held identity (the nonblank apiserver uid
//! and resourceVersion of the exact object the exact GET answered) in Rust
//! and never serialises. A cancelled, denied or unreachable read is the
//! read's own classified error (a 403 stays `Forbidden` — a DENIED answer
//! is never a `Missing` fact); every other refusal is typed
//! ([`NoMigrationApproval`]) and yields no ready plan.

use serde::Serialize;
use serde_json::Value;

use crate::apps::restart::prepare::ObjectIdentity;
use crate::apps::rollback::prepare::object_identity;
use crate::apps::{is_dns_label, is_dns_subdomain};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::CoreResult;
use crate::kube::Kube;
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

use super::{plan_detail, plan_point_get, text, MigrationPlanDetail, PHASE_PENDING_APPROVAL};

/// The confirmed execute (WI-1185): the JOIN of the accepted prepare (this
/// module) and the MigrationPlan approval write transport
/// ([`crate::kube::KubeMigrationWrite`]) — the ONE guarded status
/// patch a confirmed plan may send, after the reviewed approval freshly
/// re-verified through the SAME prepare's exact-address read. The public
/// door is [`ClusterAccess::migration_approve_execute`].
pub mod execute;

/// The approval review's outcome (WI-1185). A ready review is the ONE plan
/// the exact address answered, held with its identity — the only thing a
/// later confirm may approve. Every other no is typed
/// ([`NoMigrationApproval`]); a cancelled, denied or unreachable read is
/// the read's own `Err`, never an arm here. No arm — and no ready plan —
/// carries an identity, a resourceVersion or a managed field. (Not
/// ts-derived, exactly as [`crate::apps::unpin::UnpinPrepared`] is not: the
/// Rust-side `Plan` payload has no TypeScript shape.)
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ApprovePrepared {
    /// The exact plan answered pending, its identity is holdable, and the
    /// bounded approval plan is ready — executed only by a later slice,
    /// after the caller confirms through the native OS gesture.
    Ready {
        /// The plan's whole typed detail: the reviewed content this
        /// approval is about. Its `spec.trigger.approvedSpecHash` is
        /// present or explicitly absent, never guessed.
        detail: Box<MigrationPlanDetail>,
        /// The bounded plan with [`ApprovePlanPayload`] bound. Boxed:
        /// beside the refusal arm's nothing, the plan is clippy's
        /// `large_enum_variant`.
        plan: Box<Plan<ApprovePlanPayload>>,
    },
    /// Refused before any plan existed ([`NoMigrationApproval`]).
    Refused {
        /// The typed why.
        why: NoMigrationApproval,
    },
}

/// Why no approval plan was prepared (WI-1185). Every arm is a typed `Ok`
/// answer the caller words its own way; a cancelled, denied, unreachable or
/// failed read is the read's own `Err` (classified kind), never an arm
/// here. No arm carries facts about an object that was refused — a refusal
/// authorizes nothing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoMigrationApproval {
    /// The exact address is malformed, or nothing answers it — an ill-formed
    /// namespace or name, no MigrationPlan at that exact address, or an
    /// object that is not the requested one. No facts leak and no follow-up
    /// is issued, exactly as the read-only point GET's `Missing` is not.
    Missing {
        /// The requested namespace, exactly as the caller gave it (trimmed).
        namespace: String,
        /// The requested name, exactly as the caller gave it (trimmed).
        name: String,
    },
    /// The plan at the exact address answered, but its actual recorded
    /// `status.phase` is NOT the literal `pending-approval` — the list's
    /// pending default never applies to the write. The observed value rides
    /// verbatim (`approved`, `rejected`, `executing`, whatever the
    /// controller wrote); `None` is the object recording NO phase
    /// (missing, null or empty) — an explicit absence, carried as one,
    /// never read as the pending default.
    NotPending {
        /// The requested namespace.
        namespace: String,
        /// The requested name.
        name: String,
        /// The phase the plan actually records, verbatim; omitted when the
        /// object records none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        observed: Option<String>,
    },
    /// The plan answered and is pending, but its answer cannot be HELD —
    /// `metadata.uid` or `metadata.resourceVersion` is absent or blank, so
    /// the write could carry no apiserver-side identity precondition. An
    /// unholdable approval is never prepared: the guarded patch the execute
    /// sends is the thing that makes a check-and-write race impossible.
    UnholdableIdentity {
        /// The requested namespace.
        namespace: String,
        /// The requested name.
        name: String,
    },
}

/// The execute facts a READY approval plan carries — Rust-side only.
/// `Plan`'s `payload` is `#[serde(skip)]`, so none of this crosses IPC.
/// Binding the exact target, the exact address and the held identity means
/// the later executor can only approve what THIS prepare read and held —
/// never a re-derived address, never a lookalike, and (with `Plan`'s
/// missing `Deserialize`) never a plan the wire produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovePlanPayload {
    /// The exact target the read ran against — for the real door, always
    /// the target its [`ClusterAccess`] was opened with.
    pub target: TargetRef,
    /// The exact namespace the plan lives in.
    pub namespace: String,
    /// The exact plan name.
    pub name: String,
    /// The plan's held identity at prepare — the executor's strict
    /// precondition, so a replaced or rewritten plan is refused, never
    /// approved.
    pub identity: ObjectIdentity,
}

impl ClusterAccess {
    /// The approval review read (WI-1185): the typed answer for approving
    /// ONE exact MigrationPlan on THIS access's own target, prepared from
    /// the cluster's own answers and nothing else — the exact
    /// `namespace/name` point GET, the literal-pending phase gate, and the
    /// holdable identity the guarded write will bind. NOTHING is written:
    /// no patch, no child beyond the shared seam. A cancellation, a denied
    /// or unreachable read is the read's own classified error; every other
    /// refusal is typed ([`NoMigrationApproval`]) and yields no ready plan.
    pub fn migration_approve_prepare(
        &self,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<ApprovePrepared> {
        prepare_migration_approval(self.kube(), self.target(), namespace, name, cancel)
    }
}

/// The read-only approval review (WI-1185): the exact address, the literal
/// pending gate, the holdable identity, and the bounded plan. The caller
/// supplies the exact namespace and name; the target is the caller's own
/// resolved [`TargetRef`] — for the real door that is always the target its
/// [`ClusterAccess`] was opened with, never a second arbitrary one. The
/// [`Kube`] seam stays crate-internal: this function is the test seam
/// ([`crate::kube::FakeKube`]) and the confirmed execute's
/// re-verification helper, the public door is
/// [`ClusterAccess::migration_approve_prepare`]. A refused, cancelled or
/// failed read propagates as the read's own error; every other refusal is
/// typed ([`NoMigrationApproval`]). NO write exists on this path, and no
/// clock.
pub(crate) fn prepare_migration_approval(
    kube: &dyn Kube,
    target: &TargetRef,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<ApprovePrepared> {
    let review = read_reviewed(kube, namespace, name, cancel)?;
    Ok(match review {
        // The refusal's identity halves are the REQUESTED address — what
        // the caller asked about, never facts about what answered.
        ReviewedPlan::Missing => ApprovePrepared::Refused {
            why: NoMigrationApproval::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        },
        ReviewedPlan::NotPending { observed } => ApprovePrepared::Refused {
            why: NoMigrationApproval::NotPending {
                namespace: namespace.to_string(),
                name: name.to_string(),
                observed,
            },
        },
        ReviewedPlan::Unholdable => ApprovePrepared::Refused {
            why: NoMigrationApproval::UnholdableIdentity {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        },
        ReviewedPlan::Ready { object, identity } => {
            let detail = Box::new(plan_detail(&object));
            let plan = Box::new(Plan {
                class: PlanClass::Bounded,
                title: format!("Approve migration plan '{name}' in '{namespace}'"),
                changes: vec![approval_row(&detail)],
                payload: ApprovePlanPayload {
                    target: target.clone(),
                    namespace: namespace.to_string(),
                    name: name.to_string(),
                    identity,
                },
            });
            ApprovePrepared::Ready { detail, plan }
        }
    })
}

/// The review's PRIVATE result — the public [`ApprovePrepared`]'s inner
/// twin, held crate-internal: the raw object beside its held identity, so
/// the confirmed execute can compare the world it re-reads against the one
/// this review held. No `Serialize` (and no `Deserialize`) exists on this
/// type — the raw object and its identity cannot cross IPC by construction.
pub(crate) enum ReviewedPlan {
    /// The exact address is malformed, unanswered, or answered by an object
    /// that is not the requested one.
    Missing,
    /// The plan answered, but its actual recorded phase is not the literal
    /// pending one; the observed value rides verbatim, `None` when the
    /// object records none.
    NotPending { observed: Option<String> },
    /// The plan answered pending but cannot be held: no uid or
    /// resourceVersion to bind the write to.
    Unholdable,
    /// The exact pending plan, whole, beside its held identity.
    Ready {
        /// The object as the exact GET answered it.
        object: Value,
        /// Its nonblank apiserver uid and resourceVersion.
        identity: ObjectIdentity,
    },
}

/// The exact-address read and its gates (WI-1185), shared verbatim by the
/// prepare and the confirmed execute's re-verification: the same validation
/// at both doors, never a re-implementation at the second one. The address
/// is validated BEFORE the cluster is asked (a namespace is a DNS label, a
/// name a DNS subdomain); the exact GET answers, and its object is
/// [`ReviewedPlan::Ready`] only when it IS the requested plan AND its
/// actual recorded phase is the literal [`PHASE_PENDING_APPROVAL`] (the
/// list's pending default never applies here — missing, null and empty
/// phases are [`ReviewedPlan::NotPending`] with no observed value) AND its
/// identity is holdable. A cancel is the read's own error; a denied read
/// (a 403) is the classified `Err`, never a `Missing` fact.
pub(crate) fn read_reviewed(
    kube: &dyn Kube,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<ReviewedPlan> {
    if !is_dns_label(namespace) || !is_dns_subdomain(name) {
        return Ok(ReviewedPlan::Missing);
    }
    let get = plan_point_get(namespace, name);
    let Some(object) = kube.get(&get, cancel)? else {
        return Ok(ReviewedPlan::Missing);
    };
    if text(&object, "/metadata/namespace").as_deref() != Some(namespace)
        || text(&object, "/metadata/name").as_deref() != Some(name)
    {
        return Ok(ReviewedPlan::Missing);
    }
    // The phase gate: the ACTUAL recorded phase, the literal pending one —
    // or refused with the observed value (an absence carried as one).
    let observed = text(&object, "/status/phase").filter(|p| !p.is_empty());
    if observed.as_deref() != Some(PHASE_PENDING_APPROVAL) {
        return Ok(ReviewedPlan::NotPending { observed });
    }
    let Some(identity) = object_identity(&object) else {
        return Ok(ReviewedPlan::Unholdable);
    };
    // The write door's own rule, applied at the hold: a uid or
    // resourceVersion carrying whitespace is not a token the guarded patch
    // could carry, so a plan with one is not holdable — holding anything
    // weaker would only move the refusal to the write.
    if identity.uid.chars().any(char::is_whitespace)
        || identity.resource_version.chars().any(char::is_whitespace)
    {
        return Ok(ReviewedPlan::Unholdable);
    }
    Ok(ReviewedPlan::Ready { object, identity })
}

/// The review row (WI-1185): ONE row, the approval this plan holds — only
/// `status.phase` moves, the controller executes the approved changes
/// afterwards, and the plan's own classification fact rides the line when
/// the plan carries one. Never a claim that the migration ran.
fn approval_row(detail: &MigrationPlanDetail) -> PlannedChange {
    let classification = detail
        .risks
        .classification
        .as_deref()
        .map(|c| format!(" — classification {c}"))
        .unwrap_or_default();
    PlannedChange {
        kind: "MigrationPlan".into(),
        object: detail.name.clone().unwrap_or_default(),
        action: ChangeAction::Update,
        detail: Some(format!(
            "records the approval on the plan's own status (only status.phase \
             moves); the MigrationPlan controller then executes the approved \
             changes{classification}"
        )),
    }
}

#[cfg(test)]
mod tests;
