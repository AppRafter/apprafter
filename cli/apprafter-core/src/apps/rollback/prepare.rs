// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1112 — the read-only prepare of an application rollback: the WI-1109
//! target selection and pin documents ([`super`]) connected to a real
//! [`Kube`](crate::kube::Kube) read on ONE named target, so the Desktop's
//! rollback confirmation is prepared from the cluster's own answers and
//! never from a caller-supplied lookalike.
//!
//! The flow is the restart prepare's ([`crate::apps::restart::prepare`])
//! shape, read-only end to end — the only transport this slice adds is
//! [`KubeRollback`](crate::kube::KubeRollback)'s one managed-fields GET, and
//! nothing here patches, applies, stamps a clock, or touches IPC or UI:
//!
//! 1. A cancel that landed before the prepare is the typed error, before
//!    anything is asked; a blank selection is refused before the cluster is
//!    asked.
//! 2. The EXACT visible read ([`named_managed_registration`]) at the apps
//!    visibility PINNED in Rust ([`APPS_PROJECT`]; no caller argument can
//!    widen or move the collection), the selected row's `metadata.name`
//!    GET'd in Argo CD's namespace — and the answer re-checked as the Argo
//!    CD `Application` kind under its own exact name and namespace
//!    ([`answers_as`]) and held: its nonblank apiserver uid and
//!    resourceVersion ([`ObjectIdentity`]) ride in the plan's private
//!    payload, so a same-named RECREATED registration can never authorize a
//!    rollback. Wrong kind/API/name/namespace, or an unholdable answer,
//!    refuses the whole prepare BEFORE any workload is read.
//! 3. The target request is the caller's CLI-equivalent
//!    ([`RollbackRequest`]): `to: None` is the bare "previous" — DISTINCT
//!    from an explicitly blank or unusable revision, which
//!    [`classify_rollback_target`] judges on its own exact words — and
//!    `workload` the optional explicit `--workload`. The ONE classifier,
//!    called at the CLI's own two sites: an explicit `--to` is classified
//!    syntactically first (cr `None`, exactly as the CLI does), so an
//!    explicit Git revision NEVER reads a workload CR — it moves the whole
//!    registration — and an explicit digest falls through to the workload
//!    resolution below.
//! 4. A workload is resolved ONLY from the registration's own
//!    `status.resources[]` ([`workload_refs`], `apprafter.io/Application`
//!    entries only, namespaces resolved by the existing rules): an explicit
//!    name answers against THOSE refs alone (never the registration, never
//!    another bundle's workload, never an arbitrary object), a bundle of
//!    more than one without a choice is
//!    [`NoRollbackPlan::AmbiguousWorkload`] — never silently narrowed — and
//!    an empty or unmeasured inventory is not a measured empty bundle: the
//!    bare request falls through to Git exactly as the CLI's pre-2.27b
//!    behaviour does, and the ready Git scope TYPES the difference
//!    ([`TrackedWorkloads::Measured`] vs [`TrackedWorkloads::Unknown`],
//!    with the visible plan saying the affected workloads are unknown on
//!    this read, not zero).
//! 5. The pin's CR read is [`KubeRollback::get_workload_cr_with_managed_fields`]
//!    — the ONE GET the plain `get` cannot serve, with the CR's ACTUAL
//!    managed fields (`--show-managed-fields`; stripped plain kubectl output
//!    would read as nobody owning the pin annotation, the dead-guard
//!    defect). `Ok(None)` is only the apiserver's own NotFound — an absent
//!    CR, a fact (bare falls through to Git; an explicit digest is
//!    [`NoRollbackPlan::NotSynced`]) — while a DENIED or failed read is the
//!    read's own classified `Err`, never folded into a fact and never read
//!    as absence or as permission. The answer is validated as the object the
//!    read addressed (kind, apiVersion, exact name and placed namespace) and
//!    held with its uid and resourceVersion for the later executor.
//! 6. A BLANK Git revision is unusable wherever it surfaces — a
//!    whitespace-only `--to`, or an empty revision recorded in the history
//!    the bare fall-through picks — and is the typed
//!    [`NoRollbackPlan::UnusableRevision`], never a blank write and never
//!    re-read as "previous".
//! 7. Ownership is judged from those ACTUAL managed fields, in the CLI's
//!    own order: the composed reference ([`compose_pin_reference`], the
//!    CLI's exact refusal bytes on failure) first, then an absent, null or
//!    non-array `metadata.managedFields`
//!    ([`NoRollbackPlan::UnresolvablePinOwnership`]), then an Argo-CD-shaped
//!    owner of either pin annotation ([`pin_appears_git_managed`] and the
//!    native scan — [`NoRollbackPlan::GitOwnedPin`]), then any OTHER foreign
//!    manager owning one ([`NoRollbackPlan::ForeignPinOwner`]) — none of
//!    the three is ever interpreted as permission to overwrite, and a
//!    manager we do not know is never silently force-taken. What is already
//!    running the target is a no-op refusal, Git
//!    ([`NoRollbackPlan::NoOpRevision`]) and pin
//!    ([`NoRollbackPlan::NoOpPin`]) alike.
//!
//! The ready plan is [`PlanClass::Bounded`], and its two possible scopes are
//! typed on the wire ([`RollbackScope`]): the Git revision names the
//! registration with its current → desired revision and the workloads it
//! is KNOWN to track ([`TrackedWorkloads`]); the image pin names ONE
//! namespace and workload with its current → ACTUAL pin target (the
//! composed `repo@sha256:…` reference, whose repository can differ from the
//! current image's) and the tag-following it loses until Unpin. The private
//! payload ([`RollbackPlanPayload`], `#[serde(skip)]`) holds this target,
//! the ORIGINAL caller request, the registration's held identity and the
//! execute facts — the desired revision with the measured workloads, or the
//! pinned workload's held identity, the composed reference, the running
//! image and the pin manager's measured ownership — and never serialises:
//! no uid, no resourceVersion, no managedFields, no raw repo URL ever
//! crosses the wire. A cancellation, a denied or unreachable read is the
//! read's own classified error; every other refusal is typed
//! ([`NoRollbackPlan`]) and yields no ready plan. No write path exists on
//! this slice, and no clock: the pin's timestamp is the later executor's
//! to stamp.

use serde::Serialize;
use serde_json::Value;

use super::{
    classify_rollback_target, compose_pin_reference, pin_appears_git_managed, RollbackTarget,
};
use crate::apps::restart::prepare::ObjectIdentity;
use crate::apps::{named_managed_registration, workload_refs, WorkloadRef};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::{Kube, KubeErrorKind, KubeRollback};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// The ONE AppProject a rollback prepare reviews under — the visible managed
/// `apps` collection, the same pin the restart and remove prepares hold.
/// Pinned in Rust: no caller argument can widen or move the collection a
/// rollback prepare reviews under (a registration outside it is not visible
/// here at all).
const APPS_PROJECT: &str = "apps";

/// The apiVersion each answered object must carry, pinned in Rust: the Argo
/// CD `Application` in `argocd` and the workload's `apprafter.io/v1alpha1`
/// Application. A GET's answer is external input; one naming anything else
/// is not the object the read asked for — never held, never rolled back.
const ARGO_APPLICATION_API_VERSION: &str = "argoproj.io/v1alpha1";
const WORKLOAD_CR_API_VERSION: &str = "apprafter.io/v1alpha1";

/// The plan-row kinds: the registration (the ONE object a Git rollback
/// patches) as the remove and register reviews name it, and the tracked
/// workload (the CR a pin lands on) as the restart rows name it.
const REGISTRATION_KIND: &str = "ArgoApplication";
const WORKLOAD_KIND: &str = "Application";

/// The one field manager a pre-existing pin may already belong to without
/// blocking a re-pin: the CLI's own pin manager. Anything else that owns the
/// pin annotation — an Argo-CD-shaped manager above all — is refused, never
/// force-taken silently. Shared verbatim with the unpin review (WI-1119):
/// the same manager whose fields the sparse unpin apply prunes.
pub(crate) const PIN_FIELD_MANAGER: &str = "apprafter-cli-pin";

/// The pin annotations the pin's SSA write carries — TWO keys, so an owner
/// of either (the pin alone, or only the timestamp) is an owner of the
/// write. These are the FieldsV1 map keys EXACTLY as the apiserver writes
/// them, with the real slash (the accepted shared guard's pointer decodes
/// the JSON-Pointer `~1` to precisely this key; e2e/image-rollback-walk.sh
/// reads the same literal keys off a live cluster).
const PIN_ANNOTATION: &str = "f:apprafter.io/image-pin";
const PIN_AT_ANNOTATION: &str = "f:apprafter.io/image-pinned-at";

/// The rollback the caller asked for, in the CLI's own shapes (ADR 0059,
/// ADR 0062 §Write surfaces): `to: None` is the bare "previous" — a choice
/// the cluster's own answers make (the retained digest, else the previous
/// Git revision) — and `to: Some(v)` is the explicit `--to`, judged by the
/// ONE classifier whatever it holds (so an explicitly blank or unusable
/// revision stays the CLI's own refusal, never rewritten into "previous").
/// `workload` is the optional explicit `--workload`; `None` lets a
/// single-workload bundle resolve to its one workload and refuses a larger
/// one rather than pick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RollbackRequest {
    /// The `--to` the caller typed, exactly as given (`None` = previous).
    pub to: Option<String>,
    /// The `--workload` the caller typed, exactly as given.
    pub workload: Option<String>,
}

/// Which of the objects a refusal or a held identity speaks of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RollbackObject {
    /// The selected registration itself — the Argo CD `Application` whose
    /// `targetRevision` a Git rollback patches and whose identity
    /// authorizes everything this plan may do.
    Registration,
    /// The workload's `apprafter.io/Application` CR — the object a pin
    /// lands on.
    Application,
}

/// Why the resolved rollback widened past the workload the caller named —
/// the CLI's `vet_rollback_scope` shapes, typed (ADR 0062 §Write surfaces).
/// A Git-revision rollback patches the registration's `targetRevision`,
/// which re-renders the WHOLE package; a `--workload` on such a request
/// would silently act on more than it names, at every bundle size.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "fell_to",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum WidenedBy {
    /// The caller's own `--to` named the Git revision: the refusal names
    /// their flag.
    ExplicitRevision {
        /// The revision as the caller typed it (trimmed).
        to: String,
    },
    /// A BARE rollback fell through to Git for want of a retained digest —
    /// nothing the caller typed hints at it, which is exactly why it is
    /// refused rather than widened.
    BareFallThrough,
}

/// Why no rollback plan was prepared (WI-1112). Every arm is a typed `Ok`
/// answer the caller words its own way; a cancelled, denied, unreachable or
/// failed read is the read's own `Err` (classified kind), never an arm here.
/// No arm carries facts about an object that was refused — a refusal
/// authorizes nothing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoRollbackPlan {
    /// The selected string is blank — no read is issued for it.
    InvalidName {
        /// The string after trimming, as the caller gave it minus whitespace.
        name: String,
    },
    /// Nothing visible answers the exact name at the fixed apps visibility:
    /// absent, malformed, unmanaged, or outside the pinned collection — the
    /// four are never distinguished, exactly as the restart prepare's
    /// `Missing` is not. The one object that WOULD have answered a lookalike
    /// is never revealed.
    Missing {
        /// The exact string the caller selected.
        selected: String,
    },
    /// An explicit workload choice named something the registration does not
    /// deploy. The likeliest cause is a typo, and the available names are
    /// what corrects it — never guessed past: no near-match adoption, no
    /// fallback to every workload.
    UnknownWorkload {
        /// The name the caller asked for.
        asked: String,
        /// Every workload the registration actually tracks, in list order.
        available: Vec<String>,
    },
    /// The registration's own answer tracks the same workload name more than
    /// once — the selection itself is ambiguous, and a plan over it would
    /// hold two identities for one object. The CLI's first-match rule would
    /// silently pick one; a prepare that holds identities refuses instead.
    DuplicateWorkload {
        /// The name two or more tracked entries share.
        name: String,
    },
    /// A bare rollback of a bundle that deploys MORE THAN ONE workload: the
    /// caller did not name a workload, so whose CR to read — and whose image
    /// to pin — is exactly the choice this verb does not make. The whole
    /// bundle's names ride along; nothing is narrowed and nothing is read.
    AmbiguousWorkload {
        /// Every workload the registration tracks, in list order.
        candidates: Vec<String>,
    },
    /// A selected workload names no namespace — neither its
    /// `status.resources[]` entry nor the registration's
    /// `spec.destination.namespace` places it. There is nothing safe to
    /// point the pin read at, and no namespace is guessed.
    UnplaceableWorkload {
        /// The workload no namespace places.
        workload: String,
    },
    /// The registration has not synced the inventory the request needs: an
    /// absent, null or non-array `status.resources` (unmeasured — never read
    /// as a measured zero), a measured-empty one, or — for an explicit
    /// digest — no AppRafter CR to pin at all. `workload` is the name the
    /// caller asked for when they named one ("deploys no workload `<w>`"),
    /// and `None` when the request named none ("no resolved image to pin").
    NotSynced {
        /// The exact string the caller selected.
        selected: String,
        /// The workload the caller named, if any.
        workload: Option<String>,
    },
    /// A read answered, but the answer cannot be HELD as the object it was
    /// requested for — its apiVersion/kind, or its own
    /// `metadata.name`/`metadata.namespace`, is not the identity the read
    /// addressed (a lookalike in `argocd`, a differently named or
    /// differently placed CR), or it lacks a holdable identity (`metadata.uid`
    /// or `metadata.resourceVersion` absent or blank, so the later
    /// executor's strict preconditions would have nothing to compare). The
    /// arm carries only the REQUESTED object — what the read actually
    /// answered is never on the wire.
    UnholdableIdentity {
        /// Which object the unholdable answer was.
        object: RollbackObject,
    },
    /// The resolved rollback is a Git revision — the caller's own `--to`, or
    /// a bare fall-through — and the caller ALSO named a workload. A Git
    /// rollback acts on no workload at any bundle size, so the named
    /// workload would silently get the whole bundle: refused before any
    /// write is planned, exactly the CLI's `vet_rollback_scope` rule with no
    /// size exception.
    WidenedWorkload {
        /// What the resolved rollback fell to.
        cause: WidenedBy,
        /// The workload the caller named.
        asked: String,
        /// The Git revision the rollback resolved to.
        revision: String,
        /// The selected registration.
        application: String,
        /// How many tracked workloads the registration deploys.
        workloads: usize,
    },
    /// The desired Git revision equals the registration's current
    /// `spec.source.targetRevision` — rollback would be a no-op, and "rolled
    /// back" over an object that never moved is the exact lie this verb
    /// refuses to tell.
    NoOpRevision {
        /// The selected registration.
        application: String,
        /// The current `spec.source.targetRevision`.
        current: String,
        /// The desired revision (equal to `current`).
        target: String,
    },
    /// The pin's CR carries no `metadata.managedFields` at all — absent,
    /// null or not an array. Ownership is UNMEASURED here, and an unmeasured
    /// answer is never read as an ownerless one: a pin that silently
    /// overwrites an owner the answer simply did not show is the dead-guard
    /// defect this read exists to prevent.
    UnresolvablePinOwnership {
        /// The workload whose CR did not resolve ownership.
        workload: String,
    },
    /// An Argo-CD-shaped field manager already owns the pin annotation on
    /// this CR: the user's own manifest declares it, the next sync reverts
    /// the pin, and reporting a rollback would be a lie. The CLI's own
    /// refusal ([`pin_appears_git_managed`]), unchanged.
    GitOwnedPin {
        /// The workload whose pin Git owns.
        workload: String,
    },
    /// A field manager this project does not know owns the pin annotation —
    /// neither an Argo-CD-shaped one nor the CLI's own pin manager. A
    /// foreign owner is never read as permission to overwrite: the prepare
    /// names the manager it found and refuses, rather than force-taking a
    /// field a stranger holds.
    ForeignPinOwner {
        /// The workload whose pin a foreign manager owns.
        workload: String,
        /// The manager the CR's managedFields name as the owner.
        manager: String,
    },
    /// The workload is already running the composed target reference —
    /// rollback would be a no-op. `current` is what the CR records as
    /// resolved (or `?` when it has resolved nothing, which can never equal
    /// a composed reference and so never fires this arm).
    NoOpPin {
        /// The workload already running the target.
        workload: String,
        /// The reference the CR already resolves to.
        current: String,
    },
    /// The resolved Git revision is BLANK — the caller's `--to` carried
    /// nothing usable (whitespace only), or the history entry the bare
    /// fall-through picked records an empty revision. A blank
    /// `targetRevision` is never written, and a blank `--to` is never
    /// re-read as "previous": the request is refused at every bundle size.
    UnusableRevision {
        /// The caller's `--to` after trimming, when the blank revision came
        /// from an explicit request; `None` when the registration's OWN
        /// history recorded the empty revision the bare fall-through picked.
        to: Option<String>,
    },
}

/// One tracked workload, named for the Git scope's wire: the CR name and the
/// namespace the registration's own answers place it in — `None` UNKNOWN
/// when no answer places it, never a guessed default. Names only: no
/// identity, no manifest, no repo URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TrackedWorkload {
    /// The AppRafter `Application` CR's name.
    pub name: String,
    /// The namespace the registration places it in, when one does.
    pub namespace: Option<String>,
}

/// The workloads the registration is KNOWN to track, as THIS read measured
/// them. [`TrackedWorkloads::Measured`] answers a GENUINE `status.resources`
/// array — empty means the registration records no tracked workload.
/// [`TrackedWorkloads::Unknown`] means the inventory did not answer (the key
/// absent, null or non-array): never a zero — the Git revision still applies
/// to the WHOLE registration, and the affected workloads are simply unknown
/// on this read.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "inventory",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TrackedWorkloads {
    /// `status.resources` answered with an array (possibly empty — a
    /// measured zero, worded as such by the client).
    Measured {
        /// Every tracked workload, in list order.
        workloads: Vec<TrackedWorkload>,
    },
    /// The inventory did not answer: affected workloads are UNKNOWN on this
    /// read, never a measured zero.
    Unknown,
}

/// The scope the request resolved to — the typed facts a Desktop words its
/// confirmation from (ADR 0062: the two branches have OPPOSITE cardinality,
/// and a confirmation that reads the same for both is consent for the wrong
/// operation). Names and revisions only: no identity, no managedFields, no
/// raw repo URL ever rides here.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "scope",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RollbackScope {
    /// A Git revision rollback: the WHOLE registration re-renders, and every
    /// workload it tracks moves with it — as known ([`TrackedWorkloads`]):
    /// an inventory that did not answer leaves the affected workloads
    /// UNKNOWN on this read, never a measured zero.
    GitRevision {
        /// The selected registration.
        application: String,
        /// The current `spec.source.targetRevision` (`?` when absent).
        from: String,
        /// The revision the rollback moves it to.
        to: String,
        /// The workloads the registration is known to track, as this read
        /// measured them.
        workloads: TrackedWorkloads,
    },
    /// An image pin: ONE workload's CR is pinned to a digest and the
    /// application stops following its tag until Unpin.
    ImagePin {
        /// The selected registration the workload belongs to.
        application: String,
        /// The workload being pinned.
        workload: String,
        /// The namespace the registration places it in.
        namespace: String,
        /// What the CR records as running now (`?` when nothing resolved).
        current: String,
        /// The ACTUAL pin target: the composed `repo@sha256:…` reference the
        /// write will carry — its repository can differ from the current
        /// image's, so the review names it whole. An image reference only:
        /// never a raw Git repo URL, never a credential.
        reference: String,
        /// The digest as the request gave it (bare `sha256:…`, or the
        /// retained reference a bare rollback fell back to).
        digest: String,
    },
}

/// The execute facts a READY plan carries — Rust-side only. `Plan`'s
/// `payload` is `#[serde(skip)]`, so none of this crosses IPC. Binding the
/// exact target, the ORIGINAL request, the registration's held identity and
/// the execution scope means the later executor can only act on what THIS
/// prepare read and held — never a re-derived target, never a re-guessed
/// previous choice, never a lookalike, and (with `Plan`'s missing
/// `Deserialize`) never a plan the wire produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackPlanPayload {
    /// The exact target the reads ran against — for the real door, always
    /// the target its [`ClusterAccess`] was opened with.
    pub target: TargetRef,
    /// The selected registration, exactly as the caller named it (trimmed).
    pub selected: String,
    /// The registration's OWN held identity — the nonblank apiserver uid and
    /// resourceVersion of the exact object the exact GET answered. Held so
    /// the later executor can tell a same-named RECREATED registration from
    /// the one this prepare reviewed.
    pub registration: ObjectIdentity,
    /// The ORIGINAL request the prepare resolved (WI-1114), retained
    /// privately: the executor re-evaluates THIS previous/explicit choice on
    /// the SAME registration — never an invented explicit request for the
    /// old digest, and never a second caller opinion. A bare request
    /// re-classifies from the cluster's fresh answers, so a moved history or
    /// a newly retained digest can only refuse at the execute, never switch
    /// the target silently.
    pub request: RollbackRequest,
    /// What a confirmed execute may do — Git revision, or one workload's pin.
    pub scope: RollbackExecution,
}

/// The pin manager's measured ownership of the reviewed CR at prepare
/// (WI-1114) — the facts the executor compares between the review and the
/// fresh answer (a newly owned or disowned pin annotation refuses), and the
/// fact its sparse-SSA guard reads: a pin apply lists ONLY the two
/// annotations, so a pin manager that owns any OTHER field on the object
/// would have that field relinquished/pruned by the apply — the executor
/// refuses rather than silently affecting it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinManagerOwnership {
    /// The pin manager owned `f:apprafter.io/image-pin` at prepare.
    pub owns_pin: bool,
    /// The pin manager owned `f:apprafter.io/image-pinned-at` at prepare.
    pub owns_at: bool,
    /// The pin manager owned ANY field beyond the two pin annotations —
    /// another annotation key, a spec or metadata field, a list entry. The
    /// executor's sparse SSA would prune it; refuse instead.
    pub owns_other_fields: bool,
}

/// The private half of [`RollbackScope`]: the facts execute consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackExecution {
    /// Patch the registration's `targetRevision` to `revision`. The tracked
    /// workloads ride as KNOWN — `None` when the inventory did not answer
    /// (the revision still applies to the whole registration; the affected
    /// workloads were unknown on this read), `Some` (possibly empty) when
    /// `status.resources` measured them. Nothing is read per workload on
    /// this path, so nothing per-workload is held.
    GitRevision {
        /// The registration's `spec.source.targetRevision` at prepare (`?`
        /// when absent) — the review's `from`, which the executor compares:
        /// a revision that moved after the review changes what the
        /// confirmation was about and refuses.
        current: String,
        /// The revision to move `spec.source.targetRevision` to.
        revision: String,
        /// The measured tracked workloads, `None` when unmeasured.
        workloads: Option<Vec<WorkloadRef>>,
    },
    /// Pin ONE workload's CR to the composed reference.
    ImagePin {
        /// The workload whose CR is pinned.
        workload: String,
        /// The namespace the registration places it in.
        namespace: String,
        /// The CR's held identity at prepare — the executor's strict
        /// precondition, so a replaced or rewritten CR is refused, never
        /// overwritten.
        workload_cr: ObjectIdentity,
        /// The composed `repo@sha256:…` reference the pin carries.
        reference: String,
        /// The bare digest (or retained reference) the request resolved to.
        digest: String,
        /// What the CR recorded as running at prepare (`?` when it had
        /// resolved nothing) — the review's `current`, which the executor
        /// compares: an image that moved after the review refuses.
        current: String,
        /// The pin manager's measured ownership at prepare — compared at
        /// execute, and the fact the executor's sparse-SSA guard reads.
        pin_manager: PinManagerOwnership,
    },
}

/// The prepare outcome (WI-1112): a ready bounded plan whose payload is
/// bound, or a typed refusal. Serialisation shows the scope and the plan
/// rows and never the payload; cancellation, denial and unavailability are
/// the read's own `Err`, never arms here.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RollbackPrepared {
    /// The registration answered, the target request resolved against the
    /// cluster's own answers, and the plan is bounded and ready — executed
    /// only by a later slice, after the caller confirms.
    Ready {
        /// The scope the request resolved to: the whole Git revision, or one
        /// workload's image pin.
        scope: RollbackScope,
        /// The bounded plan with [`RollbackPlanPayload`] bound. Boxed:
        /// beside `Refused`'s nothing, the plan is clippy's
        /// `large_enum_variant`.
        plan: Box<Plan<RollbackPlanPayload>>,
    },
    /// Refused before any plan existed ([`NoRollbackPlan`]).
    Refused {
        /// The typed why.
        why: NoRollbackPlan,
    },
}

impl ClusterAccess {
    /// The rollback prepare read (WI-1112): the bounded rollback plan for
    /// THIS access's own target, prepared from the cluster's own answers and
    /// nothing else — the exact visible managed registration the selected
    /// row names at the apps visibility PINNED in the prepare
    /// ([`APPS_PROJECT`]; no caller argument can widen or move the reviewed
    /// collection), the caller's CLI-equivalent target request
    /// ([`RollbackRequest`]: previous vs explicit `--to`, optional explicit
    /// workload) resolved by the ONE shared classifier, the strict workload
    /// binding from the registration's own refs, and — for a pin — the ONE
    /// managed-fields CR read ([`KubeRollback`]) that answers ownership from
    /// the apiserver's actual `metadata.managedFields`. NOTHING is written:
    /// no patch, no apply, no child beyond the shared seam, no CLI or GUI
    /// here. A cancellation, a denied or unreachable read is the read's own
    /// classified error; every other refusal is typed
    /// ([`NoRollbackPlan`]) and yields no ready plan.
    pub fn app_rollback_prepare(
        &self,
        selected: &str,
        request: RollbackRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<RollbackPrepared> {
        prepare_rollback(self.kube(), self.target(), selected, request, cancel)
    }
}

/// The read-only prepare (WI-1112): the exact visible read at the pinned
/// apps visibility, the CLI's own two-site classification over the
/// cluster's answers, the strict workload resolution, and the pin's
/// managed-fields read over the [`Kube`] seam. The caller supplies the
/// selected registration's exact name and the explicit request; the target
/// is the caller's own resolved [`TargetRef`] — for the real door that is
/// always the target its [`ClusterAccess`] was opened with, never a second
/// arbitrary one. The [`Kube`] seam stays crate-internal: this function is
/// the test seam ([`crate::kube::FakeKube`]), the public door is
/// [`ClusterAccess::app_rollback_prepare`]. A refused, cancelled or failed
/// read propagates as the read's own error; every other refusal is typed
/// ([`NoRollbackPlan`]). NO write exists on this path, and no clock.
pub(crate) fn prepare_rollback(
    kube: &dyn Kube,
    target: &TargetRef,
    selected: &str,
    request: RollbackRequest,
    cancel: &CancellationToken,
) -> CoreResult<RollbackPrepared> {
    // (0) A cancel that landed before the prepare is the typed error, before
    // anything is asked (B84's shape at this read's door).
    cancel.check()?;
    // (1) A blank selection is refused before the cluster is asked. Any
    // other shape is judged by the seam's own rule — a name that cannot be a
    // Kubernetes object name answers `None` there, one `Missing` with every
    // other no-match, never a second name rule here.
    let selected = selected.trim();
    if selected.is_empty() {
        return Ok(RollbackPrepared::Refused {
            why: NoRollbackPlan::InvalidName {
                name: selected.to_string(),
            },
        });
    }
    // (2) The exact visible read at the PINNED apps visibility: the row must
    // BE the visible managed registration — its own name, the
    // `apprafter.io/managed-by=apprafter` label, an AppProject inside `apps`.
    // Never widened, never derived, never fallen back to a list.
    let Some(app) = named_managed_registration(kube, selected, APPS_PROJECT, false, cancel)? else {
        return Ok(RollbackPrepared::Refused {
            why: NoRollbackPlan::Missing {
                selected: selected.to_string(),
            },
        });
    };
    // The answer must BE the requested registration — the Argo CD
    // `Application` kind, under its own exact name in Argo CD's namespace —
    // and it must be holdable: the whole rollback is authorized by THIS
    // object, so its own nonblank uid and resourceVersion are required
    // facts, held privately for the later executor's preconditions. A
    // lookalike or an unholdable answer refuses the whole prepare BEFORE any
    // workload is read.
    if !answers_as(
        &app,
        ARGO_APPLICATION_API_VERSION,
        "Application",
        selected,
        ARGOCD_NAMESPACE,
    ) {
        return Ok(refused(NoRollbackPlan::UnholdableIdentity {
            object: RollbackObject::Registration,
        }));
    }
    let Some(registration) = object_identity(&app) else {
        return Ok(refused(NoRollbackPlan::UnholdableIdentity {
            object: RollbackObject::Registration,
        }));
    };
    let refs = workload_refs(&app);
    // (3) Site (a) — an EXPLICIT `--to` is classified syntactically first,
    // with the CR passed as `None` exactly as the CLI does: with a Git
    // revision the branch never reads a workload CR (it moves the whole
    // registration, so there is nothing for `--workload` to select and
    // nothing to refuse over except the widening itself), and its
    // malformed-input refusals are the classifier's exact bytes. A digest
    // falls through to the workload resolution below, as the CLI's does.
    if let Some(to) = request.to.as_deref() {
        if let RollbackTarget::GitRevision(revision) =
            classify_rollback_target(Some(to), None, &app)?
        {
            // A blank revision is unusable BEFORE anything else is judged:
            // never a blank write, never re-read as "previous".
            if let Some(why) = unusable_revision(&revision, Some(to.trim())) {
                return Ok(refused(why));
            }
            if let Some(asked) = request.workload.as_deref() {
                return Ok(widened(
                    WidenedBy::ExplicitRevision {
                        to: to.trim().to_string(),
                    },
                    asked,
                    &revision,
                    selected,
                    &refs,
                ));
            }
            let inventory_measured = app
                .pointer("/status/resources")
                .and_then(Value::as_array)
                .is_some();
            return git_plan(
                target,
                selected,
                &app,
                &refs,
                inventory_measured,
                registration,
                request.clone(),
                &revision,
            );
        }
    }
    // (4) The workload, resolved ONLY against this registration's own refs —
    // one, typed, or none. `None` here means no CR is addressed at all: the
    // bare request falls through to Git exactly as the CLI's does, and an
    // explicit digest has nothing to pin.
    let pinned = match resolve_workload(&refs, request.workload.as_deref(), selected) {
        WorkloadResolution::One { name, namespace } => Some((name, namespace)),
        WorkloadResolution::None => None,
        WorkloadResolution::Refused(why) => return Ok(refused(why)),
    };
    // (5) The pin's CR read — the ONE managed-fields GET (site (b)'s bare
    // path reads it too, because whether a retained digest exists is a fact
    // OF that CR). Absence is the apiserver's own NotFound, a fact; denial
    // and failure are the read's own classified errors, never folded in.
    let held: Option<HeldPin> = match pinned {
        Some((name, namespace)) => {
            let reads = rollback_reads(kube)?;
            match reads.get_workload_cr_with_managed_fields(&name, &namespace, cancel)? {
                Some(cr) => {
                    // The answer must BE this workload's apprafter.io
                    // Application under the SAME placed identity, and
                    // holdable, or the whole prepare refuses before anything
                    // is classified against it.
                    if !answers_as(
                        &cr,
                        WORKLOAD_CR_API_VERSION,
                        "Application",
                        &name,
                        &namespace,
                    ) {
                        return Ok(refused(NoRollbackPlan::UnholdableIdentity {
                            object: RollbackObject::Application,
                        }));
                    }
                    let Some(identity) = object_identity(&cr) else {
                        return Ok(refused(NoRollbackPlan::UnholdableIdentity {
                            object: RollbackObject::Application,
                        }));
                    };
                    Some(HeldPin {
                        name,
                        namespace,
                        cr,
                        identity,
                    })
                }
                None => {
                    // Absent CR. An explicit digest has nothing to pin; a
                    // bare rollback falls through to Git — and when the
                    // caller NAMED a workload, that fall-through is exactly
                    // the silent widening this verb refuses, at every
                    // bundle size.
                    if request.to.is_some() {
                        return Ok(refused(NoRollbackPlan::NotSynced {
                            selected: selected.to_string(),
                            workload: None,
                        }));
                    }
                    if let Some(asked) = request.workload.as_deref() {
                        let revision = fallthrough_git_revision(&app)?;
                        // The blank-revision refusal outranks the widening
                        // vet: a blank write is refused whatever the scope.
                        if let Some(why) = unusable_revision(&revision, None) {
                            return Ok(refused(why));
                        }
                        return Ok(widened(
                            WidenedBy::BareFallThrough,
                            asked,
                            &revision,
                            selected,
                            &refs,
                        ));
                    }
                    None
                }
            }
        }
        // Nothing synced to address: an explicit digest has nothing to pin;
        // a bare rollback falls through to Git (never worded as a measured
        // zero workloads).
        None => {
            if request.to.is_some() {
                return Ok(refused(NoRollbackPlan::NotSynced {
                    selected: selected.to_string(),
                    workload: None,
                }));
            }
            None
        }
    };
    // (6) The ONE classification over the cluster's own answers — site (b),
    // with whatever CR the reads held.
    let target_revision = match held {
        Some(held) => {
            match classify_rollback_target(request.to.as_deref(), Some(&held.cr), &app)? {
                RollbackTarget::Digest(digest) => {
                    return pin_plan(target, selected, &held, registration, request, &digest);
                }
                RollbackTarget::GitRevision(revision) => {
                    // A blank revision from the history fall-through is
                    // refused before anything is widened or planned.
                    if let Some(why) = unusable_revision(&revision, None) {
                        return Ok(refused(why));
                    }
                    // The bare fall-through with a workload NAMED: the CLI's
                    // site (b) vet — refuse, never widen.
                    if let Some(asked) = request.workload.as_deref() {
                        return Ok(widened(
                            WidenedBy::BareFallThrough,
                            asked,
                            &revision,
                            selected,
                            &refs,
                        ));
                    }
                    revision
                }
            }
        }
        None => {
            let revision = fallthrough_git_revision(&app)?;
            // A blank revision from the history fall-through is refused
            // before anything is planned.
            if let Some(why) = unusable_revision(&revision, None) {
                return Ok(refused(why));
            }
            revision
        }
    };
    let inventory_measured = app
        .pointer("/status/resources")
        .and_then(Value::as_array)
        .is_some();
    git_plan(
        target,
        selected,
        &app,
        &refs,
        inventory_measured,
        registration,
        request,
        &target_revision,
    )
}

/// The rollback read transport behind the seam, or the typed internal error
/// when this [`Kube`] carries none (a reads-only substitute): the real
/// access and the test fake both answer `Some`. Shared with the unpin
/// review (WI-1119), whose one CR read is the SAME managed-fields GET.
pub(crate) fn rollback_reads(kube: &dyn Kube) -> CoreResult<&dyn KubeRollback> {
    kube.rollback_reads().ok_or_else(|| CoreError::Kube {
        kind: KubeErrorKind::Other,
        detail: "the rollback prepare found no rollback read transport on this seam".to_string(),
    })
}

/// Which workload a pin addresses, resolved ONLY against the registration's
/// own refs. An empty or unmeasured inventory is not a measured zero: a
/// named workload there is [`NoRollbackPlan::NotSynced`] (the CLI's own
/// words), an unnamed one falls through to Git.
enum WorkloadResolution {
    One {
        name: String,
        namespace: String,
    },
    /// Nothing to address: no tracked workload at all.
    None,
    Refused(NoRollbackPlan),
}

/// The held pin target — the workload the resolution bound, and the CR the
/// managed-fields read answered under the SAME placed identity, with its
/// held apiserver identity.
struct HeldPin {
    name: String,
    namespace: String,
    cr: Value,
    identity: ObjectIdentity,
}

fn resolve_workload(
    refs: &[WorkloadRef],
    asked: Option<&str>,
    selected: &str,
) -> WorkloadResolution {
    if refs.is_empty() {
        return match asked {
            Some(w) => WorkloadResolution::Refused(NoRollbackPlan::NotSynced {
                selected: selected.to_string(),
                workload: Some(w.to_string()),
            }),
            None => WorkloadResolution::None,
        };
    }
    let Some(asked) = asked else {
        // No choice named: exactly one tracked workload resolves to itself;
        // a larger bundle is the ambiguity this verb refuses (the CLI's
        // `WorkloadDemand::Write`), never narrowed and never read. A
        // duplicated name among the refs is refused too — the selection
        // itself is ambiguous.
        for (index, r) in refs.iter().enumerate() {
            if refs[index + 1..].iter().any(|other| other.name == r.name) {
                return WorkloadResolution::Refused(NoRollbackPlan::DuplicateWorkload {
                    name: r.name.clone(),
                });
            }
        }
        return match refs {
            [one] => placed(one),
            _ => WorkloadResolution::Refused(NoRollbackPlan::AmbiguousWorkload {
                candidates: refs.iter().map(|r| r.name.clone()).collect(),
            }),
        };
    };
    let matches: Vec<&WorkloadRef> = refs.iter().filter(|r| r.name == asked).collect();
    match matches.as_slice() {
        [] => WorkloadResolution::Refused(NoRollbackPlan::UnknownWorkload {
            asked: asked.to_string(),
            available: refs.iter().map(|r| r.name.clone()).collect(),
        }),
        [one] => placed(one),
        _ => WorkloadResolution::Refused(NoRollbackPlan::DuplicateWorkload {
            name: asked.to_string(),
        }),
    }
}

/// A selected workload no namespace places is refused before anything is
/// read — a defaulted namespace would point the pin read (and a later
/// write) at whatever shares the name in the kubeconfig's default.
fn placed(one: &WorkloadRef) -> WorkloadResolution {
    match one.namespace.as_deref() {
        Some(namespace) => WorkloadResolution::One {
            name: one.name.clone(),
            namespace: namespace.to_string(),
        },
        None => WorkloadResolution::Refused(NoRollbackPlan::UnplaceableWorkload {
            workload: one.name.clone(),
        }),
    }
}

/// The Git revision a BARE request falls through to with no CR held — the
/// classifier's own previous-revision pick, whose empty-history refusals are
/// the CLI's exact bytes. A bare request without a CR can never classify as
/// a digest.
fn fallthrough_git_revision(app: &Value) -> CoreResult<String> {
    match classify_rollback_target(None, None, app)? {
        RollbackTarget::GitRevision(revision) => Ok(revision),
        RollbackTarget::Digest(_) => {
            unreachable!("a bare request without a CR cannot classify as a digest")
        }
    }
}

/// What ONE managedFields entry answers about the pin write's two
/// annotations, read with LITERAL map-key lookups — the keys exactly as the
/// apiserver writes them (`f:apprafter.io/image-pin`,
/// `f:apprafter.io/image-pinned-at`; the real-slash spelling
/// e2e/image-rollback-walk.sh reads off a live cluster, which the accepted
/// shared guard's JSON-Pointer pointer decodes to):
///
/// * [`EntryOwnership::Other`] — a well-formed entry that owns neither
///   annotation (the common manager owning only `f:spec` fields, say);
/// * [`EntryOwnership::Owner`] — a well-formed entry owning one or both
///   annotations, with the manager it names (`None`: no nameable manager —
///   an UNIDENTIFIABLE owner, never an anonymous one to overwrite);
/// * [`EntryOwnership::Malformed`] — a shape the ownership answer cannot be
///   read from (a non-object entry, a non-object `fieldsV1` /
///   `f:metadata` / `f:annotations`, or an entry with NO `fieldsV1` at
///   all): UNKNOWN, never ownerless.
///
/// Shared verbatim with the unpin review (WI-1119), which must judge a
/// present pin's ownership by the SAME rule the pin plan does — never a
/// second, inconsistent guard.
pub(crate) enum EntryOwnership {
    Other,
    Owner(Option<String>),
    Malformed,
}

pub(crate) fn entry_ownership(entry: &Value) -> EntryOwnership {
    // An entry that is not an object — or names no fieldsV1 at all — says
    // nothing identifiable about who owns what.
    let Some(fields_v1) = entry.get("fieldsV1") else {
        return EntryOwnership::Malformed;
    };
    let Value::Object(fields_v1) = fields_v1 else {
        return EntryOwnership::Malformed;
    };
    // Metadata the entry does not touch is a well-formed non-owner; metadata
    // it touches in a shape annotations cannot be read from is unknown.
    let Some(metadata) = fields_v1.get("f:metadata") else {
        return EntryOwnership::Other;
    };
    let Value::Object(metadata) = metadata else {
        return EntryOwnership::Malformed;
    };
    let Some(annotations) = metadata.get("f:annotations") else {
        return EntryOwnership::Other;
    };
    let Value::Object(annotations) = annotations else {
        return EntryOwnership::Malformed;
    };
    if annotations.contains_key(PIN_ANNOTATION) || annotations.contains_key(PIN_AT_ANNOTATION) {
        EntryOwnership::Owner(
            entry
                .get("manager")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
    } else {
        EntryOwnership::Other
    }
}

/// The Argo-CD-shaped manager predicate of the shared WI-1109 guard
/// ([`pin_appears_git_managed`]), unchanged in meaning, applied by the
/// native scan above to the owners of BOTH pin annotations — the guard
/// itself addresses the pin key only, and stays untouched. Shared verbatim
/// with the unpin review (WI-1119).
pub(crate) fn is_argo_manager(manager: &str) -> bool {
    manager.contains("argocd")
        || manager.contains("argo-cd")
        || manager.contains("application-controller")
}

/// The pin manager's measured ownership of the reviewed CR (WI-1114), read
/// from the SAME actual managed fields the ownership verdict above judged —
/// by then every entry is well formed (a malformed one refused the whole
/// plan), so this scan only unions what the entries naming the pin manager
/// ([`PIN_FIELD_MANAGER`]) own:
///
/// * the two pin annotation keys, each on its own fact — the executor
///   compares them so a pin annotation newly owned or disowned since the
///   review refuses;
/// * the FieldsV1 `".": {}` SELF markers — the map-holds-itself marker the
///   apiserver writes on every map a manager carries — ONLY as empty
///   objects, and ONLY on the ancestor maps the sparse pin document
///   actually names (the root, `f:metadata`, `f:annotations`): the apply
///   carries those maps, so holding them costs nothing and the marker is
///   not a field to prune. A `.` anywhere else, a `.` with any content, or
///   a non-object `.` is not that marker and refuses;
/// * ANY other path the pin manager owns — another annotation key, a spec
///   or metadata field, an associative-list entry (`k:`/`v:` markers
///   included: they mark real fields the apply would prune) — as
///   `owns_other_fields`, because the executor's pin apply lists ONLY the
///   two annotations and server-side apply prunes what its manager owned
///   and no longer lists. The check is narrowly about the field manager the
///   write actually uses; ordinary unrelated managers owning other fields
///   are the common case and never reach this scan.
///
/// Shared verbatim with the unpin review (WI-1119): the unpin apply carries
/// the same empty-annotations document under the same manager, so the SAME
/// field-set facts decide what that apply would prune.
pub(crate) fn pin_manager_ownership(fields: &[Value]) -> PinManagerOwnership {
    let mut facts = PinManagerOwnership::default();
    for entry in fields {
        if entry.get("manager").and_then(Value::as_str) != Some(PIN_FIELD_MANAGER) {
            continue;
        }
        scan_manager_fields(entry, &mut facts);
    }
    facts
}

/// The per-entry half of [`pin_manager_ownership`], shared with the unpin
/// review (WI-1119): ONE entry already known to name the pin manager is
/// scanned into `facts` by the SAME key rules — the two pin annotation
/// keys, the empty `.` self markers on the maps the sparse document names,
/// anything else as `owns_other_fields`. Unpin hands it only the entries it
/// has proven are the pin manager's MAIN-resource `Apply` entries (the
/// surface and operation the release apply actually acts as); the rollback
/// verdict above is unchanged.
pub(crate) fn scan_manager_fields(entry: &Value, facts: &mut PinManagerOwnership) {
    let Some(Value::Object(top)) = entry.get("fieldsV1") else {
        return;
    };
    for (key, value) in top {
        match key.as_str() {
            // The map's own self marker, on the document's named root.
            "." => facts.owns_other_fields |= !is_empty_self_marker(value),
            "f:metadata" => scan_metadata_marker(value, &mut *facts),
            _ => facts.owns_other_fields = true,
        }
    }
}

/// The `f:metadata` level of a pin-manager entry: only the self marker and
/// `f:annotations` are ancestors the pin document names; anything else is a
/// substantive field the sparse apply would prune.
fn scan_metadata_marker(metadata: &Value, facts: &mut PinManagerOwnership) {
    let Some(Value::Object(entries)) = Some(metadata) else {
        facts.owns_other_fields = true;
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "." => facts.owns_other_fields |= !is_empty_self_marker(value),
            "f:annotations" => scan_annotations_marker(value, facts),
            _ => facts.owns_other_fields = true,
        }
    }
}

/// The `f:annotations` level of a pin-manager entry: the self marker plus
/// the two pin keys are what the pin document carries; any other key is a
/// substantive annotation the sparse apply would prune.
fn scan_annotations_marker(annotations: &Value, facts: &mut PinManagerOwnership) {
    let Some(Value::Object(entries)) = Some(annotations) else {
        facts.owns_other_fields = true;
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "." => facts.owns_other_fields |= !is_empty_self_marker(value),
            PIN_ANNOTATION => facts.owns_pin = true,
            PIN_AT_ANNOTATION => facts.owns_at = true,
            _ => facts.owns_other_fields = true,
        }
    }
}

/// ONLY the EMPTY object is the FieldsV1 self marker (`".": {}`): a `.` with
/// any content, or one that is not an object, is not the map-holds-itself
/// marker and is refused as substantive or malformed.
fn is_empty_self_marker(value: &Value) -> bool {
    matches!(value, Value::Object(map) if map.is_empty())
}

/// A blank Git revision is unusable: never a write, never a re-read as
/// "previous". `to` is the caller's trimmed `--to` when the blank came from
/// an explicit request, `None` when it came from the registration's own
/// history.
fn unusable_revision(revision: &str, to: Option<&str>) -> Option<NoRollbackPlan> {
    revision
        .trim()
        .is_empty()
        .then(|| NoRollbackPlan::UnusableRevision {
            to: to.map(str::to_string),
        })
}

/// The Git-revision ready plan: the registration's `targetRevision` moves
/// from `current` to `revision`, and every KNOWN tracked workload is named
/// on the wire as moving with it. An inventory that did not answer leaves
/// the affected workloads UNKNOWN — said on the visible registration row and
/// typed on the scope — never worded as a measured zero. A no-op (desired ==
/// current) is refused, never reported as success. The caller's ORIGINAL
/// request rides the payload, retained for the later execute. (Eight
/// arguments: each is a fact the prepare already resolved and named; a
/// struct would be a second shape beside the payload's.)
#[allow(clippy::too_many_arguments)]
fn git_plan(
    target: &TargetRef,
    selected: &str,
    app: &Value,
    refs: &[WorkloadRef],
    inventory_measured: bool,
    registration: ObjectIdentity,
    request: RollbackRequest,
    revision: &str,
) -> CoreResult<RollbackPrepared> {
    let current = current_target_revision(app);
    if current == revision {
        return Ok(refused(NoRollbackPlan::NoOpRevision {
            application: selected.to_string(),
            current,
            target: revision.to_string(),
        }));
    }
    let workloads = if inventory_measured {
        TrackedWorkloads::Measured {
            workloads: refs
                .iter()
                .map(|r| TrackedWorkload {
                    name: r.name.clone(),
                    namespace: r.namespace.clone(),
                })
                .collect(),
        }
    } else {
        TrackedWorkloads::Unknown
    };
    let mut registration_detail = format!(
        "Git revision {current} → {revision} — the registration re-renders every workload it \
         deploys"
    );
    if !inventory_measured {
        registration_detail.push_str(
            "; the affected workloads are UNKNOWN on this read — the registration's inventory \
             did not answer, not zero",
        );
    }
    let mut changes = vec![PlannedChange {
        kind: REGISTRATION_KIND.to_string(),
        object: selected.to_string(),
        action: ChangeAction::Update,
        detail: Some(registration_detail),
    }];
    let TrackedWorkloads::Measured { workloads: known } = &workloads else {
        // Nothing is known to name: the registration row above carries the
        // unknown fact, and no workload rows are invented.
        return Ok(RollbackPrepared::Ready {
            scope: RollbackScope::GitRevision {
                application: selected.to_string(),
                from: current.clone(),
                to: revision.to_string(),
                workloads,
            },
            plan: Box::new(Plan {
                class: PlanClass::Bounded,
                title: format!("Roll back application '{selected}' to revision '{revision}'"),
                changes,
                payload: RollbackPlanPayload {
                    target: target.clone(),
                    selected: selected.to_string(),
                    registration,
                    request,
                    scope: RollbackExecution::GitRevision {
                        current,
                        revision: revision.to_string(),
                        workloads: None,
                    },
                },
            }),
        });
    };
    for w in known {
        let detail = match w.namespace.as_deref() {
            Some(namespace) => {
                format!("namespace {namespace} — moves with the registration's Git revision")
            }
            None => "moves with the registration's Git revision".to_string(),
        };
        changes.push(PlannedChange {
            kind: WORKLOAD_KIND.to_string(),
            object: w.name.clone(),
            action: ChangeAction::Update,
            detail: Some(detail),
        });
    }
    Ok(RollbackPrepared::Ready {
        scope: RollbackScope::GitRevision {
            application: selected.to_string(),
            from: current.clone(),
            to: revision.to_string(),
            workloads,
        },
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!("Roll back application '{selected}' to revision '{revision}'"),
            changes,
            payload: RollbackPlanPayload {
                target: target.clone(),
                selected: selected.to_string(),
                registration,
                request,
                scope: RollbackExecution::GitRevision {
                    current,
                    revision: revision.to_string(),
                    workloads: Some(refs.to_vec()),
                },
            },
        }),
    })
}

/// The image-pin ready plan: ONE workload's CR pinned to the composed
/// reference, judged in the CLI's own order — the composed reference first
/// (its refusals are the CLI's exact bytes), then ownership from the ACTUAL
/// managed fields (unmeasured never reads as ownerless; Git-owned never
/// writes; a foreign manager is named, never force-taken), then the no-op.
/// The caller's ORIGINAL request and the pin manager's measured ownership
/// ride the payload, retained for the later execute.
fn pin_plan(
    target: &TargetRef,
    selected: &str,
    held: &HeldPin,
    registration: ObjectIdentity,
    request: RollbackRequest,
    digest: &str,
) -> CoreResult<RollbackPrepared> {
    let HeldPin {
        name,
        namespace,
        cr,
        identity: cr_identity,
    } = held;
    let reference = compose_pin_reference(digest, cr)?;
    // Ownership, resolved before anything is concluded. NO managedFields
    // answer at all is unmeasured, never ownerless (the repository's
    // `.and_then(Value::as_array)` rule: null and non-array are unmeasured,
    // an empty array is a measured nobody).
    let Some(fields) = cr
        .pointer("/metadata/managedFields")
        .and_then(Value::as_array)
    else {
        return Ok(refused(NoRollbackPlan::UnresolvablePinOwnership {
            workload: name.to_string(),
        }));
    };
    if pin_appears_git_managed(cr) {
        return Ok(refused(NoRollbackPlan::GitOwnedPin {
            workload: name.to_string(),
        }));
    }
    // A foreign owner is never read as permission to overwrite: a manager
    // this project does not know — neither an Argo-CD-shaped one nor the
    // CLI's own pin manager — holding either annotation means the prepare
    // names it and refuses. The shared guard above stays untouched; this
    // native scan extends the SAME rule to the timestamp key (the guard
    // addresses the pin key only) and reads the FieldsV1 map keys
    // LITERALLY — the exact spelling the walk reads off a live cluster
    // (`f:apprafter.io/image-pin`, with the slash; `~1` is the JSON-Pointer
    // encoding, not a key an apiserver writes). A malformed entry, or an
    // owner with no nameable manager, is UNKNOWN ownership and refuses:
    // unknown is never read as ownerless.
    let owners = fields.iter().map(entry_ownership).collect::<Vec<_>>();
    for owner in owners {
        match owner {
            EntryOwnership::Other => {}
            EntryOwnership::Owner(None) | EntryOwnership::Malformed => {
                return Ok(refused(NoRollbackPlan::UnresolvablePinOwnership {
                    workload: name.to_string(),
                }));
            }
            EntryOwnership::Owner(Some(manager)) => {
                if is_argo_manager(&manager) {
                    return Ok(refused(NoRollbackPlan::GitOwnedPin {
                        workload: name.to_string(),
                    }));
                }
                if manager != PIN_FIELD_MANAGER {
                    return Ok(refused(NoRollbackPlan::ForeignPinOwner {
                        workload: name.to_string(),
                        manager,
                    }));
                }
            }
        }
    }
    let current = cr
        .pointer("/status/image/resolved")
        .and_then(Value::as_str)
        .unwrap_or("?");
    if current == reference {
        return Ok(refused(NoRollbackPlan::NoOpPin {
            workload: name.to_string(),
            current: current.to_string(),
        }));
    }
    Ok(RollbackPrepared::Ready {
        scope: RollbackScope::ImagePin {
            application: selected.to_string(),
            workload: name.to_string(),
            namespace: namespace.to_string(),
            current: current.to_string(),
            reference: reference.clone(),
            digest: digest.to_string(),
        },
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!(
                "Roll back workload '{name}' of application '{selected}' to a pinned digest"
            ),
            changes: vec![PlannedChange {
                kind: WORKLOAD_KIND.to_string(),
                object: name.to_string(),
                action: ChangeAction::Update,
                detail: Some(format!(
                    "namespace {namespace} — {current} → pinned {reference}; stops following \
                     its tag until Unpin"
                )),
            }],
            payload: RollbackPlanPayload {
                target: target.clone(),
                selected: selected.to_string(),
                registration,
                request,
                scope: RollbackExecution::ImagePin {
                    workload: name.to_string(),
                    namespace: namespace.to_string(),
                    workload_cr: cr_identity.clone(),
                    reference,
                    digest: digest.to_string(),
                    current: current.to_string(),
                    pin_manager: pin_manager_ownership(fields),
                },
            },
        }),
    })
}

fn refused(why: NoRollbackPlan) -> RollbackPrepared {
    RollbackPrepared::Refused { why }
}

/// The typed widening refusal: the CLI's `vet_rollback_scope` facts, carried
/// so a client can word both shapes apart (the CLI does — an explicit `--to`
/// names the caller's flag, a bare fall-through names the missing image).
fn widened(
    cause: WidenedBy,
    asked: &str,
    revision: &str,
    selected: &str,
    refs: &[WorkloadRef],
) -> RollbackPrepared {
    refused(NoRollbackPlan::WidenedWorkload {
        cause,
        asked: asked.to_string(),
        revision: revision.to_string(),
        application: selected.to_string(),
        workloads: refs.len(),
    })
}

/// The registration's current `spec.source.targetRevision`, or `?` when it
/// carries none — the CLI's own rule.
fn current_target_revision(app: &Value) -> String {
    app.pointer("/spec/source/targetRevision")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string()
}

/// A string at `pointer`, or nothing.
fn string_at(object: &Value, pointer: &str) -> Option<String> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(String::from)
}

/// A non-empty string at `pointer`, or nothing.
fn non_empty_at(object: &Value, pointer: &str) -> Option<String> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The held identity of one answered object, or nothing when it is not
/// holdable: an apiserver answer always carries `metadata.uid` and
/// `metadata.resourceVersion`, so an absent or blank one means the
/// "object" is not one the payload can vouch for. Shared with the unpin
/// review (WI-1119).
pub(crate) fn object_identity(object: &Value) -> Option<ObjectIdentity> {
    let uid = non_empty_at(object, "/metadata/uid")?;
    let resource_version = non_empty_at(object, "/metadata/resourceVersion")?;
    Some(ObjectIdentity {
        uid,
        resource_version,
    })
}

/// Whether the answered object IS the object the read asked for: its
/// apiVersion and kind name the requested kind, and its own
/// `metadata.name`/`metadata.namespace` ARE the identity the GET addressed.
/// Shared with the unpin review (WI-1119), which holds the same two objects
/// under the same rule.
pub(crate) fn answers_as(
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

#[cfg(test)]
mod tests;
