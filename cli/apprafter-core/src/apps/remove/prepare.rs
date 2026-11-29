// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1096 — the read-only prepare of the destructive remove plan: the shared
//! selection and review (WI-1094, [`super`]) connected to a real
//! [`Kube`](crate::kube::Kube) read on ONE named target, so the desktop's
//! Remove confirmation is prepared from the cluster's own answers and never
//! from a caller-supplied lookalike.
//!
//! The flow is the register prepare's ([`crate::apps::register::prepare`])
//! shape, read-only end to end — the [`Kube`] seam has no write for this
//! slice to make, and nothing here spawns, transports, or touches IPC or UI:
//!
//! 1. A cancel that landed before the prepare is the typed error, before
//!    anything is asked.
//! 2. The EXACT visible read ([`named_managed_registration`]): the selected
//!    row's `metadata.name` is GET'd in Argo CD's namespace and becomes an
//!    answer only when the object IS the requested visible managed
//!    registration — its own name, the `apprafter.io/managed-by` label the
//!    Applications list is scoped by, and an AppProject inside the FIXED
//!    apps visibility (`project`) the caller prepares under. There is no
//!    widening flag on a destructive prepare. A blank selection is refused
//!    before any read; absent, malformed, unmanaged or out-of-project names
//!    all land in one typed [`NoRemovePlan::Missing`] — no lookalike is ever
//!    reviewed.
//! 3. The scope the caller explicitly chose ([`RemoveScopeChoice`]) is
//!    resolved against the ACTUAL object: `ThisRegistration` is that one
//!    row; `LogicalGroup` is derived ONLY from the row's actual, non-empty
//!    `apprafter.io/application` label — never from its name, never from a
//!    hyphen split, never from a workload — and then listed by that exact
//!    validated label (the CLI's own group read shape). EVERY label match
//!    must then be a member of the reviewed scope — the managed label AND
//!    the same fixed apps visibility — or the whole group refuses
//!    ([`NoRemovePlan::CrossScopeGroup`], with no out-of-scope identity
//!    disclosed): a whole-group remove can neither silently drop a
//!    same-label member nor reach outside the scope to delete one. The list
//!    must also answer the row the exact read just answered AS THE SAME
//!    OBJECT — name, UID and resourceVersion — or it refuses
//!    ([`NoRemovePlan::GroupDisagrees`]); name alone is not agreement, and
//!    an object replaced between the reads is a new object a fresh review
//!    must cover. A label-less (pre-2.9) registration has no derivable group
//!    and refuses ([`NoRemovePlan::UnaddressableGroup`]).
//! 4. EVERY member of the reviewed set is HELD whole — exact non-empty
//!    `metadata.name`, `uid`, `resourceVersion`, and `finalizers` as a plain
//!    array of strings (absent is legitimately `[]`; a non-array or mixed
//!    answer is not holdable) — or the whole prepare refuses
//!    ([`NoRemovePlan::UnholdableIdentity`]); no member is answered twice
//!    ([`NoRemovePlan::DuplicateMember`]). The future executor enforces
//!    strict preconditions against these held identities, so a member
//!    missing one cannot sit in a plan that claims to cover it.
//! 5. At prepare — cascade only — each registration's data-consequence facts
//!    are read the way the CLI's `app remove` confirmation reads them
//!    (`read_claim_inventory`): the manifest-declared `apprafter.io`
//!    ResourceClaim/SharedVolume kinds are known facts from the read object
//!    itself; the owned-ResourceClaim enumeration is ONE namespace-wide list
//!    per resolved bundle namespace, filtered back to the workloads placed
//!    in THAT namespace, owned by FULL identity (the `apprafter.io`
//!    apiVersion group, kind `Application`, the workload's name — never
//!    `argoproj.io`, never a bare name across namespaces). It is spent ONLY
//!    for a measured multi-workload bundle under cascade, exactly where the
//!    CLI spends it; keep-data starts no enumeration (nothing it could
//!    return affects a consequence that says "retained"). Every failure to
//!    enumerate is [`ClaimInventory::Unavailable`] — "could not check" —
//!    never an empty "nothing at risk"; known declared facts are kept
//!    alongside an unavailable inventory.
//!
//! The visible plan is [`destructive_review`] — the WI-1094 review, one
//! rule, never re-worded — with one [`DATA_AT_RISK_KIND`] row per cascade
//! registration inserted after its own row (the cleanup consequence stays
//! last), and [`RemovePlanPayload`] bound on the `#[serde(skip)]` slot: the
//! exact target, the resolved scope, the keep-data choice and one
//! [`ReviewedRegistration`] per member. Nothing deserialises: a `Plan` has
//! no `Deserialize`, so nothing outside Rust can hand a plan back, and the
//! payload never crosses IPC — the wire shows the review rows and nothing
//! else. NEITHER outcome promises anything about PVCs or a completed
//! deletion: what a cascade does beyond these facts is a cluster fact for
//! the executor's own strict preconditions.

use serde_json::Value;

use crate::apps::{deployment_environment, named_managed_registration, workload_refs, WorkloadRef};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{Kube, KubeList, KubeScope};
use crate::op::{ChangeAction, Plan, PlannedChange};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

use super::{
    destructive_review, logical_application, registration_name, RemoveReview, RemoveScope,
};

/// The label selector a group scope is listed by — the CLI's own group read
/// shape (`-l apprafter.io/application=<label>`), built from the EXACT
/// validated label derived from the selected registration alone.
const LOGICAL_LABEL_KEY: &str = "apprafter.io/application";

/// The owner group an ownerReference must carry to make a claim THIS
/// bundle's: the `apprafter.io` group of the Application CRs — never
/// `argoproj.io` (an Argo CD owner of kind `Application` with a same-named
/// workload is somebody else's owner, not ours).
const APPRAFTER_GROUP: &str = "apprafter.io";

/// The ONE AppProject a destructive remove prepare reviews under — the
/// visible managed `apps` collection. Pinned in Rust: no caller chooses a
/// wider or narrower project for a destructive prepare.
const APPS_PROJECT: &str = "apps";

/// Known Argo CD cascade finalizers. A shared prefix is not proof of ownership.
const ARGOCD_CASCADE_FINALIZERS: &[&str] = &[
    "resources-finalizer.argocd.argoproj.io",
    "resources-finalizer.argocd.argoproj.io/foreground",
    crate::apps::register::ARGOCD_CASCADE_FINALIZER,
];

/// The data-bearing `apprafter.io` kinds in `status.resources[]` whose prune
/// destroys DATA rather than a re-creatable object — the CLI's
/// `DATA_BEARING_KINDS`, one rule. `RetainedClaim` is excluded on purpose:
/// it is the object whose entire purpose is that the data SURVIVES its
/// claim.
const DATA_BEARING_KINDS: &[&str] = &["ResourceClaim", "SharedVolume"];

/// The one extra cluster read the CLI's confirmation makes for a
/// multi-workload cascade: every ResourceClaim of a bundle namespace,
/// unfiltered (the owner filter is [`claim_owned_by`]'s, not the selector's).
const RESOURCECLAIM_RESOURCE: &str = "resourceclaim.apprafter.io";

/// The plan-row kind for one reviewed registration's data-consequence facts
/// — the named data a cascade would destroy, or the honest "none observed" /
/// "could not check". Keep-data produces no row of this kind at all.
const DATA_AT_RISK_KIND: &str = "DataAtRisk";

/// How many workloads a bundle must MEASURE before the owned-claim
/// enumeration is spent — the CLI's own gate
/// (`workloads.len() > 1 && !keep_data`), kept as the one named rule.
const CLAIM_ENUMERATION_MIN_WORKLOADS: usize = 2;

/// The explicit user choice of what "remove" covers (ADR 0062 §Write
/// surfaces, the desktop's two arms): only the selected row, or the whole
/// logical group the row belongs to. The group itself is NEVER named here —
/// it is derived from the actual object's logical label in
/// [`prepare_removal`], never from the caller's strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveScopeChoice {
    /// Only the selected row — one exact registration.
    ThisRegistration,
    /// The row's whole logical group: derived from the row's actual,
    /// non-empty `apprafter.io/application` label, listed by that exact
    /// label, and validated member by member against the managed label and
    /// the fixed apps visibility — any out-of-scope match refuses the whole
    /// prepare.
    LogicalGroup,
}

/// Why no remove plan was prepared (WI-1096). Every arm is a typed `Ok`
/// answer the caller words its own way; a cancelled, denied or unreachable
/// read is the read's own `Err` (classified kind), never an arm here. No arm
/// carries facts about an object that was refused — a refusal authorizes
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoRemovePlan {
    /// The selected string is blank — no read is issued for it.
    InvalidName {
        /// The string after trimming, as the caller gave it minus whitespace.
        name: String,
    },
    /// Nothing visible answers the exact name: absent, malformed, unmanaged,
    /// or outside the requested AppProject visibility — the four are never
    /// distinguished, exactly as the logs read's `Missing` is not. The one
    /// object that WOULD have answered a lookalike is never revealed.
    Missing {
        /// The exact string the caller selected.
        selected: String,
    },
    /// A logical group was asked for, but the actual registration carries no
    /// `apprafter.io/application` label — a pre-2.9 registration is
    /// exact-only. The group is never inferred from the name, a hyphen split
    /// or a workload: removing `web-prod` does not adopt a `web` group that
    /// the label never declared.
    UnaddressableGroup {
        /// The exact string the caller selected.
        selected: String,
    },
    /// The label-selector list answered the derived label with a row the
    /// exact read just answered DIFFERENTLY: the exact GET's member of the
    /// group is absent from the answer, or stands there under another UID or
    /// resourceVersion. Name alone is not agreement — an object replaced or
    /// rewritten between the two reads is a NEW object, and a group plan over
    /// the stale identity would review (and later delete around) an object
    /// the user never saw. Nothing is prepared; the caller prepares anew.
    GroupDisagrees {
        /// The logical application the group was derived from.
        application: String,
        /// The exact string the caller selected.
        selected: String,
    },
    /// The derived label is answered in the cluster by a registration OUTSIDE
    /// the reviewed scope: it carries no `apprafter.io/managed-by=apprafter`
    /// label, or it belongs to another AppProject than the fixed apps
    /// visibility the selected row was validated against. A whole-group
    /// remove can neither silently drop such a member nor reach across the
    /// scope to delete it, so the whole prepare refuses — and the refusal
    /// discloses NO identity of the out-of-scope object: it is not a member
    /// of anything the caller reviewed.
    CrossScopeGroup {
        /// The logical application the group was derived from.
        application: String,
    },
    /// The reviewed set answered the same registration twice — the set
    /// itself is ambiguous, and a plan over it would double-count a member.
    /// Nothing is prepared.
    DuplicateMember {
        /// The name two or more members of the answer share.
        name: String,
    },
    /// keep-data would strip EVERY finalizer on the reviewed registrations,
    /// and this member carries one that is not Argo CD's cascade finalizer —
    /// possibly another controller's marker, possibly a protection the
    /// operator added by hand. The prepare refuses to clear an identity it
    /// cannot vouch for: the operator removes or accepts those finalizers
    /// explicitly before a keep-data review is prepared. (A plain remove is
    /// not affected: it deletes WITH the finalizers in place and strips
    /// nothing.) The refusal names the member and the nonstandard
    /// finalizers — they are the caller's own objects.
    ForeignFinalizer {
        /// The reviewed registration carrying the nonstandard finalizer.
        registration: String,
        /// That member's nonstandard finalizers, as they stand.
        finalizers: Vec<String>,
    },
    /// The shared review's visible rows do not name exactly the held
    /// registrations — a divergence between the review's own selection rule
    /// and the held set, possible only on inconsistent input. Nothing is
    /// prepared: a plan whose visible rows and held identities disagree
    /// could be confirmed for one set and executed against another.
    ReviewDiverged {
        /// The exact string the caller selected.
        selected: String,
    },
    /// A member of the reviewed set cannot be HELD: it is missing its name,
    /// UID or resourceVersion, its finalizers are not a plain array of
    /// strings, or one of the held facts is blank — so the future executor's
    /// strict preconditions would have nothing to compare. The WHOLE prepare
    /// refuses — deleting around an unholdable member would review a set the
    /// facts cannot vouch for, and skipping it would silently omit one.
    UnholdableIdentity {
        /// The member's own `metadata.name`, when it has one.
        name: Option<String>,
        /// Which identity fact is missing or unusable.
        missing: MissingIdentity,
    },
}

/// The identity fact a reviewed registration is missing or unusable — the
/// exact fact the executor's preconditions would compare and the payload
/// could not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MissingIdentity {
    /// No `metadata.name` (or a blank one) — the row can never be addressed.
    Name,
    /// No `metadata.uid` (or a blank one) — the object's one immutable
    /// identity.
    Uid,
    /// No `metadata.resourceVersion` (or a blank one) — the precondition's
    /// freshness fact.
    ResourceVersion,
    /// `metadata.finalizers` that is not a plain array of strings (a
    /// non-array answer, or one with mixed element types). ABSENT is
    /// legitimately empty — a finalizer-stripped registration — and is held
    /// as `[]`, never refused.
    Finalizers,
}

/// One data-bearing resource a cascade would destroy, as a typed fact: the
/// manifest-declared kinds and the bundle-owned ResourceClaims alike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRef {
    /// The kind as the cluster records it (`ResourceClaim`, `SharedVolume`).
    pub kind: String,
    /// The object's `metadata.name`.
    pub name: String,
    /// The namespace it lives in — the entry's own, else the registration's
    /// destination; `None` is unknown, never a guessed namespace.
    pub namespace: Option<String>,
}

/// The owned-ResourceClaim enumeration's two honest states (the CLI's
/// `ClaimInventory` discipline): "we looked and there is none" and "we could
/// not look" must never collapse into each other — on a destructive preview,
/// an unavailable enumeration rendering as an empty one reads as "no data is
/// at risk".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimInventory {
    /// Every list answered. Each entry names a claim one of THIS bundle's
    /// own workloads owns; an empty vector is a real look that found
    /// nothing.
    Known(Vec<DataRef>),
    /// A list failed, or a workload could not be placed — the bundle was
    /// NOT fully enumerated. Carries the kubectl probe to check by hand
    /// before confirming.
    Unavailable { probe: String },
}

/// One reviewed registration's workload inventory — the measured/unknown
/// distinction the review renders: only a GENUINE `status.resources` array
/// is a measurement; absent, null or non-array is UNKNOWN, never a zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkloadInventory {
    /// A real look, possibly one that found nothing.
    Measured(Vec<WorkloadRef>),
    /// What the registration deploys is not known (never synced, or the
    /// answer is malformed — the review does not guess why).
    Unknown,
}

/// One reviewed registration's data-consequence fact for the chosen cleanup
/// outcome (the payload's typed half; the plan row renders the words).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataConsequence {
    /// keep-data: the synced resources are retained. NO enumeration was
    /// started and none is needed — naming data here would threaten what is
    /// not at risk.
    Retained,
    /// cascade: the data facts known at prepare. `declared` is the
    /// manifest-declared kinds (known from the read object itself, every
    /// cascade); `claims` is the owned-ResourceClaim enumeration — spent
    /// ONLY for a measured multi-workload bundle, `None` otherwise (a
    /// single-workload bundle, where the CLI spends no claim read either).
    Cascade {
        /// The manifest-declared data kinds.
        declared: Vec<DataRef>,
        /// The enumeration, when it was made.
        claims: Option<ClaimInventory>,
    },
}

/// One reviewed registration, held whole: the identity the executor's strict
/// preconditions compare, and the facts the review rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedRegistration {
    /// The exact held identity.
    pub identity: RegistrationIdentity,
    /// The environment label, when the registration declares one.
    pub env: Option<String>,
    /// The workload inventory: measured vs unknown.
    pub workloads: WorkloadInventory,
    /// The data consequence for the chosen cleanup outcome.
    pub data: DataConsequence,
}

/// The exact identity of one reviewed registration — the facts the future
/// executor's preconditions compare (`metadata.name`, `uid`,
/// `resourceVersion`) plus the finalizers the cleanup outcome works through
/// (keep-data strips the cascade finalizer; a plain remove deletes with it
/// in place). Held, never re-read: a lookalike object under the same name
/// fails the comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationIdentity {
    /// The object's own `metadata.name` in Argo CD's namespace.
    pub name: String,
    /// The apiserver-stamped `metadata.uid`.
    pub uid: String,
    /// The `metadata.resourceVersion` at prepare — the freshness the
    /// executor's precondition pins.
    pub resource_version: String,
    /// The `metadata.finalizers`, as they stood at prepare.
    pub finalizers: Vec<String>,
}

/// The private payload a READY remove plan carries — Rust-side only.
/// `Plan`'s `payload` is `#[serde(skip)]`, so none of this crosses IPC: the
/// wire shows the review rows and nothing else. Binding the exact target, the
/// originally selected name, the resolved scope, the keep-data choice and
/// every member's held identity means the future executor can only execute
/// the removal these reads answered — never a re-derived target, never a
/// lookalike set, and (with `Plan`'s missing `Deserialize`) never a plan the
/// wire produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovePlanPayload {
    /// The exact selected target the reads ran against.
    pub target: TargetRef,
    /// The originally selected row name, exactly as the caller gave it to the
    /// prepare (after its trim). PRIVATE to Rust like the rest of the payload:
    /// the executor (WI-1097) re-verifies freshness against THIS name — never
    /// against a name guessed from the held rows, which the cluster may list in
    /// any order, and never against a display row. The single source of the one
    /// identity a re-review must answer as the same object.
    pub selected: String,
    /// The scope, resolved against the actual objects.
    pub scope: RemoveScope,
    /// Retain (strip the cascade finalizer) vs cascade, exactly as chosen.
    pub keep_data: bool,
    /// One held registration per reviewed member, in the reviewed set's
    /// order — the same order the plan's rows name them.
    pub registrations: Vec<ReviewedRegistration>,
}

/// The prepare outcome (WI-1096): a ready destructive plan whose payload is
/// bound, or a typed refusal. Serialisation shows the review and never the
/// payload; cancellation, denial and unavailability are the read's own
/// `Err`, never arms here.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RemovePrepared {
    /// The whole reviewed set was held and the destructive plan is ready to
    /// confirm. No mutation happened and none is planned beyond the review.
    Ready {
        /// The WI-1094 review with [`RemovePlanPayload`] bound.
        plan: Plan<RemovePlanPayload>,
    },
    /// Refused before any plan existed ([`NoRemovePlan`]).
    Refused {
        /// The typed why.
        why: NoRemovePlan,
    },
}

/// The read-only prepare (WI-1096): the exact visible read, the chosen
/// scope resolved against the actual object, every member held whole, and —
/// cascade only — the CLI's data-consequence reads. The caller supplies the
/// selected row's exact name and the explicit choices; the apps visibility
/// is PINNED in Rust ([`APPS_PROJECT`]) — no caller argument can widen or
/// move the collection a destructive prepare reviews under. The target is
/// the caller's own resolved [`TargetRef`] — for the real door that is
/// always the target its [`crate::cluster::ClusterAccess`] was opened with,
/// never a second arbitrary one. The [`Kube`] seam stays crate-internal:
/// this function is the test seam ([`crate::kube::FakeKube`]), the public
/// door is [`crate::cluster::ClusterAccess::app_remove_prepare`]. A refused
/// or cancelled read propagates as the read's own error; every other
/// refusal is typed ([`NoRemovePlan`]). NO write exists on this path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_removal(
    kube: &dyn Kube,
    target: &TargetRef,
    selected: &str,
    choice: RemoveScopeChoice,
    keep_data: bool,
    cancel: &CancellationToken,
) -> CoreResult<RemovePrepared> {
    // (0) A cancel that landed before the prepare is the typed error, before
    // anything is asked (B84's shape at this read's door).
    cancel.check()?;
    // (1) A blank selection is refused before the cluster is asked. Any
    // other shape is judged by the seam's own rule — a name that cannot be a
    // Kubernetes object name answers `None` there, one `Missing` with every
    // other no-match, never a second name rule here.
    let selected = selected.trim();
    if selected.is_empty() {
        return Ok(RemovePrepared::Refused {
            why: NoRemovePlan::InvalidName {
                name: selected.to_string(),
            },
        });
    }
    // (2) The exact visible read at the PINNED apps visibility: the row must
    // BE the visible managed registration — its own name, the
    // `apprafter.io/managed-by=apprafter` label the apps collection is
    // scoped by, an AppProject inside `apps`. Never widened.
    let Some(app) = named_managed_registration(kube, selected, APPS_PROJECT, false, cancel)? else {
        return Ok(RemovePrepared::Refused {
            why: NoRemovePlan::Missing {
                selected: selected.to_string(),
            },
        });
    };
    // (3) The scope, resolved against the ACTUAL object. The group exists
    // only where the actual logical label says so, listed by that exact
    // validated label — never from the caller's strings, never a hyphen
    // split, never a workload.
    let (scope, members): (RemoveScope, Vec<Value>) = match choice {
        RemoveScopeChoice::ThisRegistration => (
            RemoveScope::ExactRegistration {
                registration: selected.to_string(),
            },
            vec![app],
        ),
        RemoveScopeChoice::LogicalGroup => {
            // The label FIRST, from the actual object, and it must be a
            // VALID selector value: the group is listed by
            // `-l apprafter.io/application=<label>`, and a label the
            // selector cannot carry (empty, oversized, or one with
            // characters a value may not have) would build a malformed
            // selector or silently match nothing. A label-less or
            // unselectorable registration has no addressable group and
            // refuses before anything else is read.
            let Some(label) = logical_application(&app)
                .filter(|l| is_selector_value(l))
                .map(str::to_string)
            else {
                return Ok(RemovePrepared::Refused {
                    why: NoRemovePlan::UnaddressableGroup {
                        selected: selected.to_string(),
                    },
                });
            };
            // ONE list, by the exact validated label — the CLI's own group
            // read shape. The label selector answers EVERY registration
            // carrying the label, managed or not, in or out of the apps
            // visibility: each match is validated below, because a whole-
            // group remove may neither silently drop a same-label member nor
            // reach outside the scope to delete one.
            let items = kube.list(
                &KubeList {
                    resource: "application.argoproj.io",
                    selector: &format!("{LOGICAL_LABEL_KEY}={label}"),
                    scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
                },
                cancel,
            )?;
            // Every match must BE a member of this group: the derived label
            // EXACTLY (the selector's own semantics re-checked on each
            // returned object — the answer is external input), the managed
            // label, and the pinned apps visibility. A match that fails any
            // of the three is out of scope — the group refuses WHOLE, and
            // the refusal discloses no identity of the out-of-scope object.
            for member in &items {
                let labelled = logical_application(member) == Some(label.as_str());
                let managed = string_at(member, "/metadata/labels/apprafter.io~1managed-by")
                    .as_deref()
                    == Some("apprafter");
                let visible =
                    member.pointer("/spec/project").and_then(Value::as_str) == Some(APPS_PROJECT);
                if !labelled || !managed || !visible {
                    return Ok(RemovePrepared::Refused {
                        why: NoRemovePlan::CrossScopeGroup { application: label },
                    });
                }
            }
            let members = items;
            // The list must answer the row the exact read just did — as the
            // SAME OBJECT: name, UID and resourceVersion. Name alone is not
            // agreement; an object replaced or rewritten between the two
            // reads is a new object, and only a fresh review may cover it.
            let listed = members
                .iter()
                .find(|member| registration_name(member) == Some(selected));
            let agrees = listed.is_some_and(|member| {
                non_empty_at(member, "/metadata/uid") == non_empty_at(&app, "/metadata/uid")
                    && non_empty_at(member, "/metadata/resourceVersion")
                        == non_empty_at(&app, "/metadata/resourceVersion")
            });
            if !agrees {
                return Ok(RemovePrepared::Refused {
                    why: NoRemovePlan::GroupDisagrees {
                        application: label,
                        selected: selected.to_string(),
                    },
                });
            }
            (RemoveScope::LogicalGroup { application: label }, members)
        }
    };
    // (4) Hold EVERY member whole, or refuse the whole prepare: the payload
    // the executor consumes must carry a complete immutable reviewed set,
    // and a member with an unusable name, UID, resourceVersion or finalizers
    // would sit in a plan that claims to cover it without the facts to vouch
    // for it. The set answers no member twice.
    let mut registrations = Vec::with_capacity(members.len());
    let mut held_names: Vec<String> = Vec::with_capacity(members.len());
    for member in &members {
        let Some(name) = registration_name(member)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
        else {
            return Ok(RemovePrepared::Refused {
                why: NoRemovePlan::UnholdableIdentity {
                    name: None,
                    missing: MissingIdentity::Name,
                },
            });
        };
        if held_names.iter().any(|held| held == &name) {
            return Ok(RemovePrepared::Refused {
                why: NoRemovePlan::DuplicateMember { name },
            });
        }
        let Some(uid) = non_empty_at(member, "/metadata/uid") else {
            return Ok(RemovePrepared::Refused {
                why: NoRemovePlan::UnholdableIdentity {
                    name: Some(name),
                    missing: MissingIdentity::Uid,
                },
            });
        };
        let Some(resource_version) = non_empty_at(member, "/metadata/resourceVersion") else {
            return Ok(RemovePrepared::Refused {
                why: NoRemovePlan::UnholdableIdentity {
                    name: Some(name),
                    missing: MissingIdentity::ResourceVersion,
                },
            });
        };
        let Some(finalizers) = held_finalizers(member) else {
            return Ok(RemovePrepared::Refused {
                why: NoRemovePlan::UnholdableIdentity {
                    name: Some(name),
                    missing: MissingIdentity::Finalizers,
                },
            });
        };
        // keep-data strips EVERY finalizer the transport clears — not only
        // Argo CD's cascade one. A reviewed registration carrying a
        // nonstandard finalizer (possibly another controller's marker)
        // refuses the keep-data prepare, naming the member and the
        // nonstandard finalizers; a plain remove deletes WITH the finalizers
        // in place and is not affected.
        if keep_data {
            let foreign: Vec<String> = finalizers
                .iter()
                .filter(|f| !ARGOCD_CASCADE_FINALIZERS.contains(&f.as_str()))
                .cloned()
                .collect();
            if !foreign.is_empty() {
                return Ok(RemovePrepared::Refused {
                    why: NoRemovePlan::ForeignFinalizer {
                        registration: name,
                        finalizers: foreign,
                    },
                });
            }
        }
        held_names.push(name.clone());
        // The workload inventory: only a GENUINE array is a measurement —
        // unmeasured is never a zero (the review's own rule, as facts).
        let refs = workload_refs(member);
        let workloads = match member.pointer("/status/resources") {
            Some(Value::Array(_)) => WorkloadInventory::Measured(refs),
            _ => WorkloadInventory::Unknown,
        };
        // The data consequence: keep-data retains — no enumeration is
        // started, because nothing it could return affects a consequence
        // that says "retained".
        let data = if keep_data {
            DataConsequence::Retained
        } else {
            let declared = declared_data(member);
            // The owned-claim enumeration, spent exactly where the CLI
            // spends it: a MEASURED multi-workload bundle under cascade.
            let claims = match &workloads {
                WorkloadInventory::Measured(refs)
                    if refs.len() >= CLAIM_ENUMERATION_MIN_WORKLOADS =>
                {
                    Some(read_claim_inventory(kube, member, refs, cancel)?)
                }
                _ => None,
            };
            DataConsequence::Cascade { declared, claims }
        };
        registrations.push(ReviewedRegistration {
            identity: RegistrationIdentity {
                name,
                uid,
                resource_version,
                finalizers,
            },
            env: deployment_environment(member),
            workloads,
            data,
        });
    }
    // (5) The visible plan IS the WI-1094 review — one rule, never
    // re-worded. Before a row is inserted, the review's answer is CHECKED
    // against the held set: one registration row per held member, NAMING
    // exactly the held names in the held order, with the cleanup consequence
    // last. The review re-derives its own selection from the same facts, so
    // a divergence is possible only on inconsistent input — and a plan whose
    // visible rows and held identities disagree could be confirmed for one
    // set and executed against another. It is refused, never papered over
    // with an unreachable assumption.
    let review = destructive_review(selected, &scope, &members, keep_data);
    let RemoveReview::Planned { plan } = review else {
        return Ok(RemovePrepared::Refused {
            why: NoRemovePlan::ReviewDiverged {
                selected: selected.to_string(),
            },
        });
    };
    let Plan {
        class,
        title,
        changes,
        ..
    } = plan;
    // The review's answer must be exactly one registration row per held
    // member — naming exactly the held names, in the held order — with the
    // cleanup consequence LAST.
    let held_names: Vec<&str> = registrations
        .iter()
        .map(|r| r.identity.name.as_str())
        .collect();
    let visible_names: Vec<&str> = changes
        .iter()
        .filter(|row| row.kind == super::REGISTRATION_KIND)
        .map(|row| row.object.as_str())
        .collect();
    if visible_names != held_names
        || changes.len() != registrations.len() + 1
        || changes
            .last()
            .is_none_or(|row| row.kind != super::SYNCED_RESOURCES_KIND)
    {
        return Ok(RemovePrepared::Refused {
            why: NoRemovePlan::ReviewDiverged {
                selected: selected.to_string(),
            },
        });
    }
    let mut changes = changes;
    // The cleanup consequence is the review's LAST row; it stays last, with
    // one data row inserted after each cascade registration's own row.
    let Some(cleanup) = changes.pop() else {
        return Ok(RemovePrepared::Refused {
            why: NoRemovePlan::ReviewDiverged {
                selected: selected.to_string(),
            },
        });
    };
    // The rows: each held registration's own row, with one data row after it
    // under cascade, and the cleanup consequence last.
    let mut rows = Vec::with_capacity(changes.len() + registrations.len());
    for (index, row) in changes.into_iter().enumerate() {
        rows.push(row);
        if !keep_data {
            if let Some(registration) = registrations.get(index) {
                rows.push(data_at_risk_change(registration));
            }
        }
    }
    rows.push(cleanup);
    Ok(RemovePrepared::Ready {
        plan: Plan {
            class,
            title,
            changes: rows,
            payload: RemovePlanPayload {
                target: target.clone(),
                selected: selected.to_string(),
                scope,
                keep_data,
                registrations,
            },
        },
    })
}

/// A non-empty string at `pointer`, or nothing — an apiserver answer always
/// carries uid and resourceVersion, so their absence or emptiness means the
/// "object" is not one the payload can hold.
fn non_empty_at(app: &Value, pointer: &str) -> Option<String> {
    app.pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// `/pointer` as a string, or nothing.
fn string_at(app: &Value, pointer: &str) -> Option<String> {
    app.pointer(pointer)
        .and_then(Value::as_str)
        .map(String::from)
}

/// Whether `value` can stand as a label selector VALUE: the Kubernetes label
/// value rule — 1..=63 characters, ASCII alphanumerics with `-`, `_` and `.`
/// inside, beginning and ending with an alphanumeric. The derived logical
/// label is held to this BEFORE it is interpolated into the group's
/// `-l apprafter.io/application=<label>` selector: a label the selector
/// cannot carry refuses the group
/// ([`NoRemovePlan::UnaddressableGroup`]), never a malformed or silently-
/// unmatching selector.
fn is_selector_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && value.starts_with(|b: char| b.is_ascii_alphanumeric())
        && value.ends_with(|b: char| b.is_ascii_alphanumeric())
}

/// The held finalizers, or nothing when the answer is not holdable: ABSENT
/// is legitimately empty (a finalizer-stripped registration deletes without
/// any cascade — the fact is `[]`), but a non-array answer (null among them)
/// or an array with non-string elements is malformed — the executor must be
/// able to compare the held finalizers against the live object exactly, and
/// a mixed bag is not a fact.
fn held_finalizers(app: &Value) -> Option<Vec<String>> {
    let Some(value) = app.pointer("/metadata/finalizers") else {
        return Some(Vec::new());
    };
    let items = value.as_array()?;
    let mut finalizers = Vec::with_capacity(items.len());
    for item in items {
        finalizers.push(item.as_str()?.to_string());
    }
    Some(finalizers)
}

/// The manifest-declared data-bearing kinds — the CLI's `data_bearing_lines`
/// as typed facts: every `apprafter.io` ResourceClaim/SharedVolume the
/// registration's own `status.resources[]` records, in its own namespace or
/// the destination's. The claims the operator generates from `spec.needs`
/// are NOT here (they are never synced, so Argo CD never records them) —
/// that half is the enumeration, [`read_claim_inventory`].
fn declared_data(app: &Value) -> Vec<DataRef> {
    let dest = destination_namespace(app);
    app.pointer("/status/resources")
        .and_then(Value::as_array)
        .map(|resources| {
            resources
                .iter()
                .filter_map(|r| {
                    let kind = r.get("kind").and_then(Value::as_str)?;
                    if r.get("group").and_then(Value::as_str) != Some("apprafter.io")
                        || !DATA_BEARING_KINDS.contains(&kind)
                    {
                        return None;
                    }
                    let name = r.get("name").and_then(Value::as_str)?;
                    Some(DataRef {
                        kind: kind.to_string(),
                        name: name.to_string(),
                        namespace: r
                            .get("namespace")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or(dest)
                            .map(String::from),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The registration's destination namespace, or nothing — the CLI's `dest`
/// fallback, never a guessed "default".
fn destination_namespace(app: &Value) -> Option<&str> {
    app.pointer("/spec/destination/namespace")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// The ONE namespace-wide ResourceClaim list per resolved bundle namespace,
/// filtered back to the bundle's own workloads — the CLI's
/// `read_claim_inventory` over the [`Kube`] seam. ADR 0062 makes a bundle
/// one namespace, so a namespace-wide list is both sufficient and bounded,
/// and the owner filter ([`claim_owned_by`], the CLI's own test) keeps a
/// neighbouring bundle's claims out of this one's blast radius. Every
/// failure path is [`ClaimInventory::Unavailable`] — including a workload
/// whose namespace cannot be resolved, because an enumeration that silently
/// skipped one workload is indistinguishable from a complete one. A
/// cancelled list is the read's own error, never a made-up fact.
fn read_claim_inventory(
    kube: &dyn Kube,
    app: &Value,
    refs: &[WorkloadRef],
    cancel: &CancellationToken,
) -> CoreResult<ClaimInventory> {
    let dest = destination_namespace(app);
    let probe_for = |namespace: Option<&str>| {
        format!(
            "kubectl get {RESOURCECLAIM_RESOURCE} -n {}",
            namespace.unwrap_or("<namespace>")
        )
    };
    // One namespace by ADR 0062, but derived rather than assumed: if the
    // workloads disagree, or any of them cannot be placed, we cannot claim
    // to have enumerated the bundle.
    let mut namespaces: Vec<&str> = Vec::new();
    for r in refs {
        let Some(ns) = r.namespace.as_deref().or(dest) else {
            return Ok(ClaimInventory::Unavailable {
                probe: probe_for(dest),
            });
        };
        if !namespaces.contains(&ns) {
            namespaces.push(ns);
        }
    }
    // Owners as (namespace, name) pairs: a claim list read in one namespace
    // can only be matched against the workloads actually placed THERE — a
    // same-named workload of the bundle in another namespace is a different
    // object and never an owner of this namespace's claims. (Every ref is
    // placed by the loop above, so the fallback cannot fire.)
    let owners: Vec<(&str, &str)> = refs
        .iter()
        .map(|r| {
            (
                r.namespace.as_deref().or(dest).unwrap_or_default(),
                r.name.as_str(),
            )
        })
        .collect();
    let mut items: Vec<DataRef> = Vec::new();
    for ns in &namespaces {
        let claims = kube.list(
            &KubeList {
                resource: RESOURCECLAIM_RESOURCE,
                selector: "",
                scope: KubeScope::Namespace(ns),
            },
            cancel,
        );
        match claims {
            Ok(payload) => items.extend(owned_claims(&payload, &owners, ns)),
            // A cancelled read is never folded into an inventory fact.
            Err(e @ CoreError::Cancelled) => return Err(e),
            Err(_) => {
                return Ok(ClaimInventory::Unavailable {
                    probe: probe_for(Some(ns)),
                })
            }
        }
    }
    Ok(ClaimInventory::Known(items))
}

/// Every `ResourceClaim` in a namespace-wide list answer that a workload OF
/// THIS NAMESPACE owns — the CLI's `owned_claim_lines` as typed facts,
/// tightened to the namespace: `owners` are the bundle's (namespace, name)
/// pairs, and only the pairs placed in `namespace` may own a claim here. A
/// namespace may hold a second registration's claims, and a bundle may have
/// a same-named workload elsewhere; neither is ever named in this one's
/// blast radius. Ownership itself is the full identity test
/// ([`claim_owned_by`]: the `apprafter.io` group, kind `Application`, and
/// the workload's name). An entry without a name contributes no entry, as
/// the CLI's own `filter_map` does.
fn owned_claims(items: &[Value], owners: &[(&str, &str)], namespace: &str) -> Vec<DataRef> {
    items
        .iter()
        .filter(|c| {
            owners
                .iter()
                .any(|(owner_ns, owner)| *owner_ns == namespace && claim_owned_by(c, owner))
        })
        .filter_map(|c| c.pointer("/metadata/name").and_then(Value::as_str))
        .map(|name| DataRef {
            kind: "ResourceClaim".to_string(),
            name: name.to_string(),
            namespace: Some(namespace.to_string()),
        })
        .collect()
}

/// Ownership of a claim by one workload, by FULL identity: an
/// `ownerReferences[]` entry whose apiVersion carries the `apprafter.io`
/// group, whose kind is `Application` and whose name is the workload's.
/// Never a label, never a bare name — an `argoproj.io/v1alpha1` Application
/// ownerReference names an Argo CD object of the same kind, not the
/// apprafter workload, and never matches.
fn claim_owned_by(claim: &Value, owner: &str) -> bool {
    claim
        .pointer("/metadata/ownerReferences")
        .and_then(Value::as_array)
        .is_some_and(|refs| {
            refs.iter().any(|r| {
                let group = r
                    .get("apiVersion")
                    .and_then(Value::as_str)
                    .is_some_and(|v| {
                        v == APPRAFTER_GROUP || v.starts_with(&format!("{APPRAFTER_GROUP}/"))
                    });
                group
                    && r.get("kind").and_then(Value::as_str) == Some("Application")
                    && r.get("name").and_then(Value::as_str) == Some(owner)
            })
        })
}

/// One reviewed registration's `DataAtRisk` row: the named data a cascade
/// would destroy, the honest "none observed", or the honest "could not
/// check" — with the declared kinds kept alongside an unavailable
/// enumeration, and the not-enumerated state said as such (never collapsed
/// into "nothing at risk").
fn data_at_risk_change(registration: &ReviewedRegistration) -> PlannedChange {
    let DataConsequence::Cascade { declared, claims } = &registration.data else {
        unreachable!("a data row is only built for a cascade")
    };
    // The display order is the reader's, not Argo CD's — the CLI's
    // sort-then-dedup over the merged halves (a manifest-declared claim is
    // ALSO owner-ref'd once the operator adopts it, so the halves overlap).
    let mut merged: Vec<DataRef> = declared.clone();
    let mut unavailable: Option<&str> = None;
    match claims {
        Some(ClaimInventory::Known(items)) => merged.extend(items.iter().cloned()),
        Some(ClaimInventory::Unavailable { probe }) => unavailable = Some(probe),
        None => {}
    }
    merged.sort_by(|a, b| (&a.kind, &a.name, &a.namespace).cmp(&(&b.kind, &b.name, &b.namespace)));
    merged.dedup();
    let mut parts: Vec<String> = merged.iter().map(data_line).collect();
    if let Some(probe) = unavailable {
        // Known facts alongside the enumeration that could not be made:
        // "could not check" never renders as "nothing".
        parts.push(format!(
            "the owned-claim list could NOT be read — check by hand before \
             confirming: {probe}"
        ));
    } else if claims.is_none() {
        // The enumeration was never made (a single-workload bundle): the
        // declared half must not read as the whole answer.
        parts.push(
            if merged.is_empty() {
                "no manifest-declared data kinds — the operator-owned claims \
                 were not enumerated"
            } else {
                "only the manifest-declared kinds are known — the \
                 operator-owned claims were not enumerated"
            }
            .to_string(),
        );
    } else if merged.is_empty() {
        // A real look (and the manifest) named nothing: said positively.
        parts.push(
            "none observed — no manifest-declared kind and no owned \
             ResourceClaim"
                .to_string(),
        );
    }
    PlannedChange {
        kind: DATA_AT_RISK_KIND.to_string(),
        object: registration.identity.name.clone(),
        action: ChangeAction::Delete,
        detail: Some(parts.join("; ")),
    }
}

/// One data resource as the row's bullet: the kind, the name, and the
/// namespace when one is known — an unknown namespace is never guessed.
fn data_line(data: &DataRef) -> String {
    match &data.namespace {
        Some(ns) => format!("{} {} (namespace: {ns})", data.kind, data.name),
        None => format!("{} {}", data.kind, data.name),
    }
}
