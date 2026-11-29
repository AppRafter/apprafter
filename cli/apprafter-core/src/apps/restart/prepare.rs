// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1103 — the read-only prepare of an application restart: the WI-1102
//! fold and review ([`super`]) connected to a real
//! [`Kube`](crate::kube::Kube) read on ONE named target, so the desktop's
//! restart confirmation is prepared from the cluster's own answers and
//! never from a caller-supplied lookalike.
//!
//! The flow is the remove prepare's ([`crate::apps::remove::prepare`])
//! shape, read-only end to end — the [`Kube`] seam has no write for this
//! slice to make, and nothing here spawns, applies, stamps a clock, or
//! touches IPC or UI:
//!
//! 1. A cancel that landed before the prepare is the typed error, before
//!    anything is asked; a blank selection is refused before the cluster
//!    is asked.
//! 2. The EXACT visible read ([`named_managed_registration`]): the selected
//!    row's `metadata.name` is GET'd in Argo CD's namespace and becomes an
//!    answer only when the object IS the requested visible managed
//!    registration — its own name, the `apprafter.io/managed-by` label, and
//!    an AppProject inside the FIXED apps visibility (`APPS_PROJECT`) the
//!    caller prepares under — and the answer is then re-checked as the
//!    Argo CD `Application` kind under its own exact name and namespace,
//!    and held: a nonblank apiserver uid and resourceVersion are required
//!    facts, carried privately in the plan so a same-named RECREATED
//!    registration can never authorize rolling the workloads. A lookalike
//!    or unholdable answer refuses the whole prepare BEFORE any workload is
//!    read. There is no env derivation (nothing here rebuilds
//!    `<logical>-<env>`; the caller names the exact registration it
//!    selected), no widening flag, and no fallback that could answer a
//!    workload name or a bare logical name with a lookalike: a string that
//!    names no visible registration is one typed [`NoRestartPlan::Missing`].
//! 3. The workloads are resolved ONLY from the registration's own
//!    `status.resources[]`, by the existing placement rules
//!    ([`workload_refs`]: `apprafter.io/Application` entries only — never
//!    an `argoproj.io` app-of-apps child — each namespace the entry's own,
//!    else the destination's, else unknown). A workload name selects ONLY
//!    among those refs and never reaches an arbitrary Deployment or
//!    namespace, and it is never the registration: a name that names no
//!    ref is [`NoRestartPlan::UnknownWorkload`], a ref that no namespace
//!    places is [`NoRestartPlan::UnplaceableWorkload`], and an answer that
//!    tracks the same workload twice is
//!    [`NoRestartPlan::DuplicateWorkload`] (the CLI's first-match would
//!    silently double-write it).
//! 4. Every selected workload's two objects are read the CLI's way, in the
//!    CLI's order: the Deployment FIRST and REQUIRED (it is what the roll
//!    lands on; an absent one is [`NoRestartPlan::MissingDeployment`],
//!    never an invented one), then the Application CR — optional in
//!    exactly the CLI's sense: an ABSENT read (the apiserver's own 404)
//!    plans without the pause and restore facts, while a REFUSED or
//!    failed read is the read's own classified error and never folds
//!    into a fact. EVERY answer is validated as the object the read
//!    addressed — the pinned apiVersion/kind, and its own
//!    `metadata.name`/`metadata.namespace` against the exact identity the
//!    GET named — before it is held: a differently named Deployment, a
//!    same-named workload CR in another namespace, or an `argoproj.io`
//!    app-of-apps child is unholdable, and the prepare refuses before
//!    any further workload read, carrying only the REQUESTED identity on
//!    the wire, never the foreign answer's own.
//! 5. Each workload's fold ([`super::plan_workload`]) and the ONE review
//!    ([`super::restart_review`]) come from WI-1102 unchanged. A review
//!    that would replace no pods (a declared zero, or a restore's
//!    pre-restore record still in flight) refuses the WHOLE request as
//!    [`NoRestartPlan::NothingToReplace`], carrying the refused review —
//!    idle causes and live siblings alike — verbatim; a paused migration
//!    stays a NOTICE on a proceeding review. The ready plan's rows are
//!    derived from the review's own workloads — one derivation, never a
//!    second fold.
//!
//! The visible plan is [`PlanClass::Bounded`] (a restart replaces pods and
//! loses nothing; a plain confirm), and its wire carries the WI-1102 review
//! — names, namespaces, the REAL Deployment replica counts the reads
//! answered — and one roll + record row per workload, with no object JSON
//! anywhere. The exact target, the caller's choice, the registration's own
//! held identity and every selected object's identity (uid and
//! resourceVersion, [`RestartPlanPayload`]) are bound on the
//! `#[serde(skip)]` payload for the later executor's strict preconditions
//! and never serialise — and with `Plan`'s missing `Deserialize`, nothing
//! outside Rust can hand a plan back. An object that answers without a
//! holdable identity — or with an identity that is not the one the read
//! addressed — refuses the whole prepare
//! ([`NoRestartPlan::UnholdableIdentity`]): a plan must not claim to cover
//! a workload it could not vouch for.

use serde::Serialize;
use serde_json::Value;

use super::{plan_workload, restart_review, RestartReview, WorkloadRestart, RESTARTED_AT_ANNOTATION};
use crate::apps::{named_managed_registration, workload_refs, WorkloadRef};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::{Kube, KubeGet, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// The ONE AppProject a restart prepare reviews under — the visible managed
/// `apps` collection, the same pin the remove prepare holds. Pinned in Rust:
/// no caller argument can widen or move the collection a restart prepare
/// reviews under (a registration outside it is not visible here at all).
const APPS_PROJECT: &str = "apps";

/// The plan-row kind for the roll — the rendered `Deployment` whose
/// pod-template annotation replaces the pods.
const DEPLOYMENT_KIND: &str = "Deployment";

/// The plan-row kind for the record — the workload's own
/// `apprafter.io/Application` CR, never the Argo CD registration (which the
/// remove review names `ArgoApplication`). The CR is where the durable
/// record lives because the operator's one-time selector delete-and-recreate
/// drops the Deployment's annotations (WI-1102).
const WORKLOAD_KIND: &str = "Application";

/// The apiVersion each of the three reads must answer with, pinned in Rust:
/// the Argo CD `Application` in `argocd`, the rendered `apps/v1` Deployment
/// and the workload's `apprafter.io/v1alpha1` Application. A GET's answer is
/// external input; one naming anything else is not the object the read asked
/// for — never held, never rolled.
const ARGO_APPLICATION_API_VERSION: &str = "argoproj.io/v1alpha1";
const DEPLOYMENT_API_VERSION: &str = "apps/v1";
const WORKLOAD_CR_API_VERSION: &str = "apprafter.io/v1alpha1";

/// What the restart covers — the caller's explicit choice, carried into the
/// payload exactly as given so the later executor can only roll what the
/// caller selected. Both arms resolve against the SELECTED registration's
/// own refs and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartWorkloadChoice {
    /// Every workload the registration tracks as an `apprafter.io/Application`
    /// — the CLI's bare `app restart <registration>` (ADR 0062 §Scope: a
    /// bundle is deployed, synced and removed together, so a restart of the
    /// application is a restart of its workloads).
    Every,
    /// Exactly one workload, by its workload name. The name answers ONLY
    /// against the selected registration's own refs — it is never the
    /// registration itself (asked as one, it simply names no visible
    /// registration), never another registration's workload, and never a
    /// way to address an arbitrary Deployment in an arbitrary namespace.
    One(String),
}

/// Which of the objects a refusal or a held identity speaks of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RestartObject {
    /// The selected registration itself — the Argo CD `Application` the
    /// whole roll is authorized by.
    Registration,
    /// The rendered `Deployment` the roll annotation addresses.
    Deployment,
    /// The workload's `apprafter.io/Application` CR the record addresses.
    Application,
}

/// Why no restart plan was prepared (WI-1103). Every arm is a typed `Ok`
/// answer the caller words its own way; a cancelled, denied, unreachable or
/// failed read is the read's own `Err` (classified kind), never an arm here.
/// No arm carries facts about an object that was refused — a refusal
/// authorizes nothing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoRestartPlan {
    /// The selected string is blank — no read is issued for it.
    InvalidName {
        /// The string after trimming, as the caller gave it minus whitespace.
        name: String,
    },
    /// Nothing visible answers the exact name: absent, malformed, unmanaged,
    /// or outside the fixed apps visibility — the four are never
    /// distinguished, exactly as the logs read's `Missing` is not. A WORKLOAD
    /// name lands here too when asked as the registration: it names no
    /// registration by its own `metadata.name`, and nothing falls back to
    /// the workload it deploys. The one object that WOULD have answered a
    /// lookalike is never revealed.
    Missing {
        /// The exact string the caller selected.
        selected: String,
    },
    /// No observed inventory to restart: the registration's
    /// `status.resources` is absent, null or not an array (unmeasured), or a
    /// measured array that is genuinely empty. The two are one arm because
    /// the CLI words them one way — the registration has nothing synced to
    /// restart, whatever the reason — and neither reads as a zero count of
    /// anything. Deliberately DISTINCT from [`NoRestartPlan::RawWorkloads`]:
    /// here nothing was observed at all, so "your manifest renders its
    /// workloads directly" would be a false statement about a manifest the
    /// cluster has not answered for.
    NoObservedInventory {
        /// The exact string the caller selected.
        selected: String,
    },
    /// A measured, non-empty `status.resources[]` — and NONE of its entries
    /// is an `apprafter.io/Application`. The registration renders its
    /// workloads directly (raw YAML, Helm or Kustomize): Argo CD owns those
    /// objects, and the pod-template annotation that triggers a rolling
    /// update would be reverted by the next self-heal. A restart here would
    /// report success and then be undone, so it is refused rather than
    /// warned about — the one boundary where both exclusions the roll relies
    /// on stop holding.
    RawWorkloads {
        /// The exact string the caller selected.
        selected: String,
    },
    /// An explicit workload choice named something the registration does not
    /// deploy. The likeliest cause is a typo, and the available names are
    /// what correct it — never guessed past: no near-match adoption, no
    /// fallback to every workload.
    UnknownWorkload {
        /// The name the caller asked for.
        asked: String,
        /// Every workload the registration actually tracks, in list order.
        available: Vec<String>,
    },
    /// A selected workload names no namespace — neither its
    /// `status.resources[]` entry nor the registration's
    /// `spec.destination.namespace` places it. There is nothing safe to
    /// point a read at: the registration HAS synced (it tracks the
    /// workload), so this is never worded as "not synced yet".
    UnplaceableWorkload {
        /// The workload no namespace places.
        workload: String,
    },
    /// The registration's own answer tracks the same workload more than
    /// once — the selected set itself is ambiguous, and a plan over it
    /// would hold two identities for one object and roll it twice. The
    /// CLI's first-match rule would silently pick one; a prepare that holds
    /// identities for a later executor refuses instead.
    DuplicateWorkload {
        /// The name two or more tracked entries share.
        name: String,
    },
    /// A selected workload's Deployment is not there: the roll has nothing
    /// to land on, and applying a partial pod-template annotation to an
    /// absent object would try to CREATE a Deployment. Argo CD tracks the
    /// workload, so the registration HAS synced — the operator has not
    /// rendered the Deployment yet or its reconcile is failing.
    MissingDeployment {
        /// The workload whose Deployment is absent.
        workload: String,
        /// The namespace the read looked in — the workload's own placed
        /// namespace, never a guessed default.
        namespace: String,
    },
    /// A read answered, but the answer cannot be HELD as the object it was
    /// requested for — either it is not that object at all (its
    /// apiVersion/kind, or its own `metadata.name`/`metadata.namespace`, is
    /// not the identity the read addressed: a differently named Deployment,
    /// a same-named workload CR in another namespace, a lookalike in
    /// argocd), or it lacks a holdable identity (`metadata.uid` or
    /// `metadata.resourceVersion` absent or blank, so the later executor's
    /// strict preconditions would have nothing to compare). The WHOLE
    /// prepare refuses — and, for a registration or Deployment answer,
    /// BEFORE any further workload read — rather than hold a plan over an
    /// object it cannot vouch for. The arm carries only the REQUESTED
    /// identity: what the read actually answered is never on the wire.
    UnholdableIdentity {
        /// The workload whose object could not be held; `None` when the
        /// unholdable answer was the registration's own.
        workload: Option<String>,
        /// Which object the unholdable answer was.
        object: RestartObject,
    },
    /// Every selected workload was read, and the WI-1102 review refuses the
    /// WHOLE request: at least one workload would replace no pods (scaled
    /// to zero, or a `restore --data-only` recorded its pre-restore count
    /// and has not scaled back yet). The refused review rides on the arm
    /// verbatim — the idle workloads with their causes and the live
    /// siblings for a per-workload retry — because it is the WI-1102 shape
    /// a client already words, and no second spelling of it may exist.
    NothingToReplace {
        /// The refused review, exactly as WI-1102 computed it.
        review: RestartReview,
    },
}

/// The held identity of one answered object: the apiserver-stamped
/// `metadata.uid` (the object's one immutable identity) and the
/// `metadata.resourceVersion` at prepare (the freshness fact the later
/// executor's preconditions pin). Held, never re-derived: a lookalike
/// object under the same name fails the comparison. The payload never
/// serialises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectIdentity {
    /// `metadata.uid`.
    pub uid: String,
    /// `metadata.resourceVersion` at prepare.
    pub resource_version: String,
}

/// One selected workload, held whole for the later executor: the identity
/// of each object the roll and the record will land on, and the WI-1102
/// fold of the two reads. Rust-side only — the payload never crosses IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldWorkload {
    /// The Deployment the roll addresses, held whole.
    pub deployment: ObjectIdentity,
    /// The workload's Application CR, when the read answered one. `None` is
    /// the CLI's optional-CR arm — the apiserver's own absence (in practice
    /// a deleted CR, whose Deployment cascades with it): the fold plans
    /// without the pause and restore facts, and the executor decides with
    /// this fact what a record write can mean.
    pub application: Option<ObjectIdentity>,
    /// The WI-1102 fold — the workload's name and placed namespace, the
    /// Deployment's ACTUAL replica count, the migration pause and the
    /// restore marker — of exactly the two reads these identities were held
    /// from.
    pub restart: WorkloadRestart,
}

/// The private payload a READY restart plan carries — Rust-side only.
/// `Plan`'s `payload` is `#[serde(skip)]`, so none of this crosses IPC: the
/// wire shows the review rows and nothing else. Binding the exact target,
/// the caller's choice and every selected object's held identity means the
/// later executor can only roll the reads this prepare answered — never a
/// re-derived target, never a lookalike workload, and (with `Plan`'s
/// missing `Deserialize`) never a plan the wire produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartPlanPayload {
    /// The exact target the reads ran against — for the real door, always
    /// the target its [`crate::cluster::ClusterAccess`] was opened with.
    pub target: TargetRef,
    /// The selected registration, exactly as the caller named it (trimmed) —
    /// the string the review and the title carry.
    pub selected: String,
    /// The caller's choice, exactly as given.
    pub choice: RestartWorkloadChoice,
    /// The selected registration's OWN held identity — the nonblank
    /// apiserver `metadata.uid` and `metadata.resourceVersion` of the exact
    /// object the exact GET answered under the selected name. Held beside
    /// the workload identities so the later executor's preconditions can
    /// tell a same-named RECREATED registration from the one this prepare
    /// reviewed: a lookalike under the same name authorizes rolling
    /// nothing.
    pub registration: ObjectIdentity,
    /// One held workload per selected workload, in selection order — the
    /// same order the review and the plan rows name them.
    pub workloads: Vec<HeldWorkload>,
}

/// The prepare outcome (WI-1103): a ready bounded plan whose payload is
/// bound, or a typed refusal. Serialisation shows the review and the plan
/// rows and never the payload; cancellation, denial and unavailability are
/// the read's own `Err`, never arms here.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RestartPrepared {
    /// The selected registration answered, every selected workload's two
    /// objects were read, and the WI-1102 review proceeds. No mutation
    /// happened and none is planned beyond the two annotation writes per
    /// workload — executed only by a later slice, after the caller
    /// confirms.
    Ready {
        /// The WI-1102 review of the request — always its `Proceed` here:
        /// a refused review never reaches a ready plan
        /// ([`NoRestartPlan::NothingToReplace`]). The typed facts a client
        /// words its confirmation from: the exact registration, every
        /// selected workload with its namespace and the REAL Deployment
        /// replica count the read answered, and a paused migration's
        /// notice.
        review: RestartReview,
        /// The bounded plan with [`RestartPlanPayload`] bound. Boxed:
        /// beside `Refused`'s nothing, the plan is clippy's
        /// `large_enum_variant` (serde sees through, as
        /// [`crate::apps::RegistrationPrepared`] does).
        plan: Box<Plan<RestartPlanPayload>>,
    },
    /// Refused before any plan existed ([`NoRestartPlan`]).
    Refused {
        /// The typed why.
        why: NoRestartPlan,
    },
}

/// The read-only prepare (WI-1103): the exact visible read at the pinned
/// apps visibility, the workload selection resolved against the
/// registration's OWN refs only, each selected workload's Deployment
/// (required) and Application CR (optional exactly as the CLI's read is)
/// over the [`Kube`] seam, and the ONE WI-1102 review over the folds. The
/// caller supplies the selected registration's exact name and the explicit
/// choice; the target is the caller's own resolved [`TargetRef`] — for the
/// real door that is always the target its
/// [`crate::cluster::ClusterAccess`] was opened with, never a second
/// arbitrary one. The [`Kube`] seam stays crate-internal: this function is
/// the test seam ([`crate::kube::FakeKube`]), the public door is
/// [`crate::cluster::ClusterAccess::app_restart_prepare`]. A refused,
/// cancelled or failed read propagates as the read's own error; every other
/// refusal is typed ([`NoRestartPlan`]). NO write exists on this path, and
/// no clock: the restart's timestamp is the later executor's to stamp.
pub(crate) fn prepare_restart(
    kube: &dyn Kube,
    target: &TargetRef,
    selected: &str,
    choice: RestartWorkloadChoice,
    cancel: &CancellationToken,
) -> CoreResult<RestartPrepared> {
    // (0) A cancel that landed before the prepare is the typed error, before
    // anything is asked (B84's shape at this read's door).
    cancel.check()?;
    // (1) A blank selection is refused before the cluster is asked. Any
    // other shape is judged by the seam's own rule — a name that cannot be a
    // Kubernetes object name answers `None` there, one `Missing` with every
    // other no-match, never a second name rule here.
    let selected = selected.trim();
    if selected.is_empty() {
        return Ok(RestartPrepared::Refused {
            why: NoRestartPlan::InvalidName {
                name: selected.to_string(),
            },
        });
    }
    // (2) The exact visible read at the PINNED apps visibility: the row must
    // BE the visible managed registration — its own name, the
    // `apprafter.io/managed-by=apprafter` label, an AppProject inside
    // `apps`. Never widened, never derived from a logical name and an env,
    // never fallen back to a list.
    let Some(app) = named_managed_registration(kube, selected, APPS_PROJECT, false, cancel)? else {
        return Ok(RestartPrepared::Refused {
            why: NoRestartPlan::Missing {
                selected: selected.to_string(),
            },
        });
    };
    // The answer must BE the requested registration — the Argo CD
    // `Application` kind, under its own exact name in Argo CD's namespace
    // (`named_managed_registration` has already matched the name, the
    // managed label and the pinned visibility; this re-checks the KIND and
    // identity the read actually answered with) — and it must be holdable:
    // the whole roll is authorized by THIS object, so its own nonblank uid
    // and resourceVersion are required facts, held privately for the later
    // executor's preconditions. A lookalike or an unholdable answer refuses
    // the whole prepare BEFORE any workload is read.
    if !answers_as(
        &app,
        ARGO_APPLICATION_API_VERSION,
        "Application",
        selected,
        ARGOCD_NAMESPACE,
    ) {
        return Ok(RestartPrepared::Refused {
            why: NoRestartPlan::UnholdableIdentity {
                workload: None,
                object: RestartObject::Registration,
            },
        });
    }
    let Some(registration_identity) = object_identity(&app) else {
        return Ok(RestartPrepared::Refused {
            why: NoRestartPlan::UnholdableIdentity {
                workload: None,
                object: RestartObject::Registration,
            },
        });
    };
    // (3) The inventory, measured as the repository measures it: a GENUINE,
    // non-empty `status.resources` array is a measurement; absent, null,
    // non-array, and a measured empty are one honest arm — nothing was
    // observed to restart (the CLI's "has not synced yet", without claiming
    // a count or a reason). A measured array with NO `apprafter.io`
    // Application entry is the other arm: the workloads are tracked but they
    // are not AppRafter's — the raw-manifest boundary the roll refuses.
    match app.pointer("/status/resources") {
        Some(Value::Array(items)) if !items.is_empty() => {}
        _ => {
            return Ok(RestartPrepared::Refused {
                why: NoRestartPlan::NoObservedInventory {
                    selected: selected.to_string(),
                },
            })
        }
    }
    // The refs: ONLY `apprafter.io/Application` entries, namespaces resolved
    // by the existing rules (the entry's own, else the destination's, else
    // unknown — never "default").
    let refs = workload_refs(&app);
    if refs.is_empty() {
        return Ok(RestartPrepared::Refused {
            why: NoRestartPlan::RawWorkloads {
                selected: selected.to_string(),
            },
        });
    }
    // (4) The selection, resolved against the ACTUAL refs — the CLI's
    // `workload_for` rules for `WriteEvery`, kept to the letter: an explicit
    // name is checked even when the registration tracks one workload (a
    // typo must not act on a different object — at N = 1 the registration
    // and workload names are usually the same string, which is exactly where
    // the typo is invisible); `Every` is every ref in list order. A name
    // that answers twice is ambiguous, here and for `Every` — the CLI's
    // first-match would silently write one workload twice.
    let selected_refs: Vec<WorkloadRef> = match &choice {
        RestartWorkloadChoice::One(asked) => {
            let matches: Vec<&WorkloadRef> = refs
                .iter()
                .filter(|r| r.name == asked.as_str())
                .collect();
            match matches.as_slice() {
                [] => {
                    return Ok(RestartPrepared::Refused {
                        why: NoRestartPlan::UnknownWorkload {
                            asked: asked.clone(),
                            available: refs.iter().map(|r| r.name.clone()).collect(),
                        },
                    })
                }
                [one] => vec![(*one).clone()],
                _ => {
                    return Ok(RestartPrepared::Refused {
                        why: NoRestartPlan::DuplicateWorkload { name: asked.clone() },
                    })
                }
            }
        }
        RestartWorkloadChoice::Every => {
            for (index, r) in refs.iter().enumerate() {
                if refs[index + 1..].iter().any(|other| other.name == r.name) {
                    return Ok(RestartPrepared::Refused {
                        why: NoRestartPlan::DuplicateWorkload { name: r.name.clone() },
                    });
                }
            }
            refs.clone()
        }
    };
    // A workload no namespace places refuses before anything is read — a
    // defaulted namespace would point a read (and later a write) at
    // whatever object shares the name in the kubeconfig's default. The
    // FIRST unplaceable one in selection order is the one named, the CLI's
    // own rule.
    let mut placed: Vec<(&str, &str)> = Vec::with_capacity(selected_refs.len());
    for r in &selected_refs {
        let Some(namespace) = r.namespace.as_deref() else {
            return Ok(RestartPrepared::Refused {
                why: NoRestartPlan::UnplaceableWorkload {
                    workload: r.name.clone(),
                },
            });
        };
        placed.push((r.name.as_str(), namespace));
    }
    // (5) Each selected workload's two reads, in selection order — the
    // CLI's order and the CLI's rules. The Deployment is REQUIRED: it is
    // what the roll lands on, and an absent one is the typed refusal, never
    // an invented object. The CR is optional in exactly the CLI's sense:
    // the apiserver's own absence (a 404) plans without the pause and
    // restore facts, while a refused or failed read is the read's own
    // classified error and never folds into a fact.
    let mut held: Vec<HeldWorkload> = Vec::with_capacity(placed.len());
    for (name, namespace) in &placed {
        let deployment = kube.get(&deployment_get(name, namespace), cancel)?;
        let Some(deployment) = deployment else {
            return Ok(RestartPrepared::Refused {
                why: NoRestartPlan::MissingDeployment {
                    workload: (*name).to_string(),
                    namespace: (*namespace).to_string(),
                },
            });
        };
        // The answer must BE this workload's rendered Deployment — the
        // apps/v1 kind under the exact name and the exact placed namespace —
        // and holdable, or the whole prepare refuses BEFORE that workload's
        // CR (and any further workload) is read.
        if !answers_as(
            &deployment,
            DEPLOYMENT_API_VERSION,
            "Deployment",
            name,
            namespace,
        ) {
            return Ok(RestartPrepared::Refused {
                why: NoRestartPlan::UnholdableIdentity {
                    workload: Some((*name).to_string()),
                    object: RestartObject::Deployment,
                },
            });
        }
        let Some(deployment_identity) = object_identity(&deployment) else {
            return Ok(RestartPrepared::Refused {
                why: NoRestartPlan::UnholdableIdentity {
                    workload: Some((*name).to_string()),
                    object: RestartObject::Deployment,
                },
            });
        };
        let cr = kube.get(&workload_cr_get(name, namespace), cancel)?;
        // The optional CR, held only when the answer IS this workload's
        // apprafter.io Application under the SAME placed identity. The
        // apiserver's own absence (a 404) plans without the pause and
        // restore facts; a refused or failed read (a 403, an unreachable
        // server) is the read's own classified error; and a present-but-
        // foreign answer — a same-named CR in another namespace, an
        // argoproj.io app-of-apps child — is unholdable, never silently
        // adopted as the record's target.
        let application_identity = match &cr {
            Some(cr)
                if answers_as(
                    cr,
                    WORKLOAD_CR_API_VERSION,
                    "Application",
                    name,
                    namespace,
                ) =>
            {
                match object_identity(cr) {
                    Some(identity) => Some(identity),
                    None => {
                        return Ok(RestartPrepared::Refused {
                            why: NoRestartPlan::UnholdableIdentity {
                                workload: Some((*name).to_string()),
                                object: RestartObject::Application,
                            },
                        })
                    }
                }
            }
            Some(_) => {
                return Ok(RestartPrepared::Refused {
                    why: NoRestartPlan::UnholdableIdentity {
                        workload: Some((*name).to_string()),
                        object: RestartObject::Application,
                    },
                })
            }
            None => None,
        };
        held.push(HeldWorkload {
            deployment: deployment_identity,
            application: application_identity,
            restart: plan_workload(name, namespace, &deployment, cr.as_ref()),
        });
    }
    // (6) A cancel that landed while the reads ran gets no ready plan, even
    // when every read SUCCEEDED (B84): the confirm is never asked for a
    // prepare the caller already stopped.
    cancel.check()?;
    // (7) The ONE WI-1102 review over the folds — never a second verdict
    // rule. A refusal rides out verbatim, idle causes and live siblings
    // alike; only a proceeding review reaches a ready plan.
    let planned: Vec<WorkloadRestart> = held.iter().map(|h| h.restart.clone()).collect();
    let review = restart_review(selected, &planned);
    if matches!(review, RestartReview::Refused { .. }) {
        return Ok(RestartPrepared::Refused {
            why: NoRestartPlan::NothingToReplace { review },
        });
    }
    let RestartReview::Proceed {
        application,
        workloads,
    } = review
    else {
        unreachable!("the review is exactly Proceed or Refused");
    };
    // The rows derive from the review's OWN workloads — one derivation,
    // never a second fold — one roll row and one record row per workload,
    // in the review's order, with the pause notice carried on the roll row
    // it is true of.
    let changes = restart_rows(&workloads, &held);
    Ok(RestartPrepared::Ready {
        review: RestartReview::Proceed {
            application,
            workloads,
        },
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: plan_title(selected, held.len()),
            changes,
            payload: RestartPlanPayload {
                target: target.clone(),
                selected: selected.to_string(),
                choice,
                registration: registration_identity,
                workloads: held,
            },
        }),
    })
}

/// The EXACT Deployment read every selected workload makes — the CLI's own:
/// the workload's Deployment in its OWN placed namespace (`kubectl get
/// deployment <name> -n <ns> -o json`), never cluster-wide, never in a
/// guessed default namespace.
fn deployment_get<'a>(name: &'a str, namespace: &'a str) -> KubeGet<'a> {
    KubeGet {
        resource: "deployment",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
}

/// The EXACT Application CR read every selected workload makes — the CLI's
/// own: the workload's `apprafter.io/Application` CR under the same placed
/// identity as the roll.
fn workload_cr_get<'a>(name: &'a str, namespace: &'a str) -> KubeGet<'a> {
    KubeGet {
        resource: "application.apprafter.io",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
}

/// The held identity of one answered object, or nothing when it is not
/// holdable: an apiserver answer always carries `metadata.uid` and
/// `metadata.resourceVersion`, so an absent or blank one means the
/// "object" is not one the payload can vouch for
/// ([`NoRestartPlan::UnholdableIdentity`]).
fn object_identity(object: &Value) -> Option<ObjectIdentity> {
    let uid = non_empty_at(object, "/metadata/uid")?;
    let resource_version = non_empty_at(object, "/metadata/resourceVersion")?;
    Some(ObjectIdentity {
        uid,
        resource_version,
    })
}

/// A non-empty string at `pointer`, or nothing.
fn non_empty_at(object: &Value, pointer: &str) -> Option<String> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// A string at `pointer`, or nothing.
fn string_at(object: &Value, pointer: &str) -> Option<String> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(String::from)
}

/// Whether the answered object IS the object the read asked for: its
/// apiVersion and kind name the requested kind, and its own
/// `metadata.name`/`metadata.namespace` ARE the identity the GET addressed.
/// The identity an answer claims is re-checked here, so a differently named
/// Deployment, a same-named workload CR in another namespace or a lookalike
/// in argocd is never held as what it is not.
fn answers_as(
    object: &Value,
    api_version: &str,
    kind: &str,
    name: &str,
    namespace: &str,
) -> bool {
    object.get("apiVersion").and_then(Value::as_str) == Some(api_version)
        && object.get("kind").and_then(Value::as_str) == Some(kind)
        && string_at(object, "/metadata/name").as_deref() == Some(name)
        && string_at(object, "/metadata/namespace").as_deref() == Some(namespace)
}

/// The plan rows: one Deployment roll row per reviewed workload, in the
/// review's order, derived FROM the review — never a second fold. The row
/// REQUESTS the restart (it names the real desired replica count the read
/// answered) and never claims the pods are replaced — that is the
/// controller's doing after the roll. The record's own row exists only
/// where the workload's Application CR was held: a CR that was not there
/// at prepare gets NO fictitious Update row — its absence is said on the
/// workload's one roll row ("no Application found; no record will be
/// written"), exactly what the executor will do. A paused migration's
/// notice rides the roll row it is true of. The details are neutral
/// one-liners (names, namespaces, counts); no timestamp (that is the
/// executor's clock to stamp), no object JSON, no held identity.
fn restart_rows(workloads: &[WorkloadRestart], held: &[HeldWorkload]) -> Vec<PlannedChange> {
    let mut rows = Vec::with_capacity(workloads.len());
    for (w, h) in workloads.iter().zip(held) {
        let mut roll = vec![format!(
            "namespace {} — request restart of the Deployment with {} desired replica(s)",
            w.namespace, w.replicas
        )];
        if let Some(paused) = &w.paused_on {
            // A NOTICE, not a refusal (WI-1102): the roll re-applies the
            // pod template that is already applied, so it cannot push the
            // gated change through.
            roll.push(format!("paused: {paused}"));
        }
        if h.application.is_none() {
            // The CLI's optional-CR arm, said on the one row this workload
            // gets: the record's target was not there at prepare, so the
            // executor writes no record — no fictitious Update row.
            roll.push("no Application found; no record will be written".to_string());
        }
        rows.push(PlannedChange {
            kind: DEPLOYMENT_KIND.to_string(),
            object: w.name.clone(),
            action: ChangeAction::Update,
            detail: Some(roll.join("; ")),
        });
        if h.application.is_some() {
            rows.push(PlannedChange {
                kind: WORKLOAD_KIND.to_string(),
                object: w.name.clone(),
                action: ChangeAction::Update,
                detail: Some(format!(
                    "namespace {} — the record under {RESTARTED_AT_ANNOTATION}",
                    w.namespace
                )),
            });
        }
    }
    rows
}

/// The plan's title: the selected registration, and — for a bundle — how
/// many workloads the review covers. The rows name every one; the title
/// only says what was asked.
fn plan_title(selected: &str, n: usize) -> String {
    if n == 1 {
        format!("Restart application '{selected}'")
    } else {
        format!("Restart application '{selected}' ({n} workloads)")
    }
}

#[cfg(test)]
mod tests;
