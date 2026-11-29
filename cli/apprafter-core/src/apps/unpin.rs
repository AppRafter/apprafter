// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1119 — the read-only UNPIN review: what a Desktop's "release the
//! image pin" confirmation is prepared from, over the same seams as the
//! accepted rollback prepare — and nothing else. The public door is
//! [`crate::cluster::ClusterAccess::app_unpin_prepare`]; there is NO write
//! on this slice (the CLI's unpin apply stays the CLI's, and no GUI wiring
//! exists yet).
//!
//! The flow mirrors [`crate::apps::rollback::prepare`] (WI-1112), read-only
//! end to end — the only transport is the SAME ONE managed-fields GET
//! ([`crate::kube::KubeRollback::get_workload_cr_with_managed_fields`]):
//!
//! 1. A cancel that landed before the prepare is the typed error, before
//!    anything is asked; a blank selection is refused before the cluster is
//!    asked.
//! 2. The EXACT visible read ([`named_managed_registration`]) at the apps
//!    visibility PINNED in Rust ([`APPS_PROJECT`]), the selected row's
//!    `metadata.name` GET'd in Argo CD's namespace, re-checked as the Argo
//!    CD `Application` kind under its own exact name and namespace
//!    (the shared [`answers_as`]) and held with its nonblank apiserver uid
//!    and resourceVersion (the shared [`object_identity`]) in the plan's
//!    private payload — a same-named RECREATED registration can never
//!    authorize an unpin.
//! 3. A workload is resolved ONLY from the registration's own
//!    `status.resources[]` ([`workload_refs`]): an explicitly named
//!    `--workload` answers against THOSE refs alone, and an unnamed pick
//!    resolves only a bundle's UNAMBIGUOUS SOLE workload — never the first
//!    of many, never the registration itself substituted for a workload,
//!    never an unmeasured inventory collapsed into a count. Missing,
//!    duplicated, ambiguous and unplaced selections are typed refusals
//!    ([`NoUnpinPlan`]) that read nothing further.
//! 4. The pin's CR read is the SAME managed-fields GET the pin plan uses
//!    (the shared [`rollback_reads`] transport): `Ok(None)` is only the
//!    apiserver's own NotFound — for THIS verb a refusal
//!    ([`NoUnpinPlan::NotSynced`], the CLI's own "has not synced yet —
//!    there is nothing pinned" state), never a measured absence, because no
//!    CR was read to measure a pin on. A DENIED read is the read's own
//!    classified `Err`, never folded into a fact and never read as
//!    unpinned. A lookalike answer (wrong kind/namespace/name) or an
//!    unholdable one (no uid/resourceVersion) refuses with
//!    [`NoUnpinPlan::UnholdableIdentity`].
//! 5. The pin annotation itself is read in THREE states
//!    ([`current_pin`], one literal-key lookup on a valid metadata object):
//!    the annotations container absent, or the key absent from an
//!    annotations object, are the ONLY two measured absences
//!    ([`UnpinPrepared::AlreadyUnpinned`], no plan, nothing to do); an
//!    annotations container that is null or an array, a pin key present
//!    with an explicit null or any non-string value, or a metadata that is
//!    not an object is MALFORMED and refuses
//!    ([`NoUnpinPlan::UnreadablePin`]) — a pin that cannot be read is not a
//!    pin proven gone; and a blank or whitespace-only string value holds
//!    the key without holding a pin ([`NoUnpinPlan::UnusablePin`]) — never
//!    prepared, never reported as absent.
//! 6. Ownership of that present pin is judged from the ACTUAL managed
//!    fields by the ACCEPTED rollback guards, shared verbatim rather than
//!    re-implemented — per entry by MANAGER + OPERATION + SUBRESOURCE,
//!    because the release apply acts as the pin manager on the MAIN
//!    resource and prunes exactly what a pin-manager MAIN `Apply` entry
//!    owned: no `metadata.managedFields` at all is
//!    [`NoUnpinPlan::UnresolvablePinOwnership`] (unmeasured, never
//!    ownerless), and so is any malformed MAIN entry or main owner with no
//!    nameable manager; an Argo-CD-shaped manager owning either pin
//!    annotation is [`NoUnpinPlan::GitOwnedPin`] (the shared
//!    [`pin_appears_git_managed`] plus the native scan); any OTHER
//!    manager's MAIN entry owning a pin annotation is a genuine main owner
//!    and is named — alone [`NoUnpinPlan::ForeignPinOwner`], beside our
//!    manager or beside another stranger [`NoUnpinPlan::CoOwnedPin`]; a pin
//!    with NO main owner at all is [`NoUnpinPlan::UnownedPin`], because a
//!    pin nobody owns would survive the apply while the caller is told it
//!    is gone; and the pin manager's name under `operation: "Update"`, a
//!    missing/null/invalid operation, or a `subresource` (`status` and
//!    others) proves nothing the main-resource apply needs —
//!    [`NoUnpinPlan::UnprovenApplyOwnership`] when no Apply proof exists,
//!    fail closed, never silently authorized, though a VALID dedicated
//!    main `Apply` owner beside a dedicated `/status` entry on
//!    `status.phase` stays ready (the main apply can neither be authorized
//!    nor pruned by a status entry). A same-name MAIN entry claiming a pin
//!    annotation through a non-Apply operation BESIDE the manager's own
//!    matching `Apply` entry is [`NoUnpinPlan::UnrelinquishablePin`]: the
//!    sparse reapply relinquishes only the Apply entry, so the other
//!    entry's claim may keep the pin alive.
//!    Finally the shared field-set facts
//!    ([`scan_manager_fields`], over the proven MAIN `Apply` entries only)
//!    refuse [`NoUnpinPlan::ExtraPinManagerFields`] when those entries own
//!    any substantive field beyond the two pin annotations — the unpin
//!    apply carries EMPTY annotations, and SSA would prune those fields
//!    too. The FieldsV1 `".": {}` self markers on the maps the document
//!    names (root, `f:metadata`, `f:annotations`) are not such fields and
//!    cost nothing. A pin or tag whose value carries a credential (URL
//!    userinfo, query, fragment) is WITHHELD from the wire and plan rows as
//!    `<redacted>` — a fact measured and hidden, never a fact claimed
//!    absent — the full value staying in the Rust-side payload alone.
//!
//! The ready plan is [`PlanClass::Bounded`]; its visible scope
//! ([`UnpinScope`]) carries the actual current pin reference, the tag the
//! workload resumes following — `None` when the CR records none, explicitly
//! unavailable, never a placeholder word — and the workload and namespace,
//! with the roll-forward warning on the plan row (unpinning can roll the
//! workload FORWARD to whatever the tag now points at, within one
//! reconcile). The private payload ([`UnpinPlanPayload`], `#[serde(skip)]`)
//! holds the target, the ORIGINAL pick, the registration's and the CR's
//! held identities, the pin read at review and the pin manager's measured
//! ownership — never serialised: no uid, no resourceVersion, no
//! managedFields, no raw repo URL ever crosses the wire. A cancellation, a
//! denied or unreachable read is the read's own classified error; every
//! other refusal is typed and yields no ready plan. No write path exists on
//! this slice, and no clock.

/// The confirmed execute (WI-1121): the JOIN of the accepted prepare (this
/// module) and the Unpin write transport
/// ([`crate::kube::rollback::KubeUnpinWrite`]) — the ONE release
/// server-side apply a confirmed plan may send, after the reviewed release
/// freshly re-verified through the SAME prepare. The public door is
/// [`crate::cluster::ClusterAccess::app_unpin_execute`].
pub mod execute;

use serde::Serialize;
use serde_json::Value;

use crate::apps::restart::prepare::ObjectIdentity;
use crate::apps::rollback::pin_appears_git_managed;
use crate::apps::rollback::prepare::{
    answers_as, entry_ownership, is_argo_manager, object_identity, rollback_reads,
    scan_manager_fields, EntryOwnership, PinManagerOwnership, RollbackObject, PIN_FIELD_MANAGER,
};
use crate::apps::{named_managed_registration, workload_refs, WorkloadRef};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::CoreResult;
use crate::kube::Kube;
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// The ONE AppProject an unpin prepare reviews under — the visible managed
/// `apps` collection, the same pin the rollback, restart and remove
/// prepares hold. Pinned in Rust: no caller argument can widen or move the
/// collection an unpin prepare reviews under.
const APPS_PROJECT: &str = "apps";

/// The pin annotation's key, EXACTLY as it sits in `metadata.annotations` —
/// read with a literal map-key lookup (one mechanism per lookup; the
/// `~1`-escaped pointer spelling is for pointer() calls only).
const PIN_ANNOTATION_KEY: &str = "apprafter.io/image-pin";

/// The apiVersion each answered object must carry, pinned in Rust: the Argo
/// CD `Application` in `argocd` and the workload's `apprafter.io/v1alpha1`
/// Application — the same two objects the rollback prepare holds.
const ARGO_APPLICATION_API_VERSION: &str = "argoproj.io/v1alpha1";
const WORKLOAD_CR_API_VERSION: &str = "apprafter.io/v1alpha1";

/// The plan-row kind, named as the rollback and remove reviews name the
/// workload CR.
const WORKLOAD_KIND: &str = "Application";

/// The unpin review's outcome (WI-1119). [`UnpinPrepared::AlreadyUnpinned`]
/// is an ANSWER, not an error and not a refusal: the CR was read, it
/// carries no pin annotation, and there is nothing to plan. Every other
/// no is typed ([`NoUnpinPlan`]); a cancelled, denied or unreachable read
/// is the read's own `Err`, never an arm here. No arm — and no ready plan —
/// carries raw managedFields, an identity or a repo URL. (Not ts-derived,
/// exactly as [`crate::apps::rollback::prepare::RollbackPrepared`] is not:
/// the Rust-side `Plan` payload has no TypeScript shape.)
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum UnpinPrepared {
    /// The pin is real, its ownership is proven to be the dedicated pin
    /// manager's alone, and the ONE sparse apply that releases it is bounded
    /// and ready — executed only by a later slice, after the caller
    /// confirms.
    Ready {
        /// The typed facts a Desktop words its confirmation from.
        scope: UnpinScope,
        /// The bounded plan with [`UnpinPlanPayload`] bound. Boxed: beside
        /// the other arms' nothing, the plan is clippy's
        /// `large_enum_variant`.
        plan: Box<Plan<UnpinPlanPayload>>,
    },
    /// The workload's CR was read and carries NO pin annotation — there is
    /// nothing to release, and no plan exists to show. Carries the
    /// workload and namespace that were checked, so a caller can word the
    /// no-op its own way; carries nothing else, because there is nothing
    /// else.
    AlreadyUnpinned {
        /// The workload whose CR was read.
        workload: String,
        /// The namespace it was read in.
        namespace: String,
    },
    /// Refused before any plan existed ([`NoUnpinPlan`]).
    Refused {
        /// The typed why.
        why: NoUnpinPlan,
    },
}

/// The typed facts a ready unpin review shows (WI-1119): the workload and
/// namespace the ONE apply would touch, the pin annotation's ACTUAL current
/// value, and the tag the workload resumes following once the pin is gone —
/// `None` when the CR records none, explicitly unavailable on the wire,
/// never a guessed or placeholder word. The warning a client must show —
/// unpinning can roll the workload FORWARD to whatever the tag now points
/// at, within one reconcile — rides the plan row's detail beside these
/// facts, worded once for both clients. An image reference and a tag only:
/// no identity, no managedFields, no raw repo URL ever rides here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UnpinScope {
    /// The selected registration the workload belongs to.
    pub application: String,
    /// The workload whose pin is released.
    pub workload: String,
    /// The namespace the registration places it in.
    pub namespace: String,
    /// The pin annotation's value as the review measured it, verbatim —
    /// EXCEPT a value whose shape carries a credential (URL userinfo,
    /// query, fragment), which is withheld as `<redacted>`: a fact
    /// measured and hidden, never a fact claimed absent. The full value
    /// stays in the Rust-side payload alone.
    pub pin: String,
    /// The tag the workload resumes following once unpinned, as the CR's
    /// `status.image.tag` records it; `None` is the CR recording no tag —
    /// explicitly unavailable, never invented. A credential-bearing tag is
    /// withheld as `<redacted>` on the same rule as the pin.
    pub tag: Option<String>,
}

/// Why no unpin plan was prepared (WI-1119). Every arm is a typed `Ok`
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
pub enum NoUnpinPlan {
    /// The selected string is blank — no read is issued for it.
    InvalidName {
        /// The string after trimming, as the caller gave it minus whitespace.
        name: String,
    },
    /// Nothing visible answers the exact name at the fixed apps visibility:
    /// absent, malformed, unmanaged, or outside the pinned collection — the
    /// four are never distinguished, exactly as the rollback and restart
    /// prepares' `Missing` is not.
    Missing {
        /// The exact string the caller selected.
        selected: String,
    },
    /// An explicit workload choice named something the registration does not
    /// deploy. The likeliest cause is a typo, and the available names are
    /// what corrects it — never guessed past.
    UnknownWorkload {
        /// The name the caller asked for.
        asked: String,
        /// Every workload the registration actually tracks, in list order.
        available: Vec<String>,
    },
    /// The registration's own answer tracks the same workload name more than
    /// once — the selection itself is ambiguous, and a plan over it would
    /// hold two identities for one object. Never silently narrowed.
    DuplicateWorkload {
        /// The name two or more tracked entries share.
        name: String,
    },
    /// The registration tracks MORE THAN ONE workload and none was picked:
    /// whose pin to release is exactly the choice this verb does not make.
    /// The whole bundle's names ride along; nothing is narrowed and nothing
    /// is read.
    AmbiguousWorkload {
        /// Every workload the registration tracks, in list order.
        candidates: Vec<String>,
    },
    /// The selected workload names no namespace — neither its
    /// `status.resources[]` entry nor the registration's
    /// `spec.destination.namespace` places it. There is nothing safe to
    /// point the pin read at, and no namespace is guessed.
    UnplaceableWorkload {
        /// The workload no namespace places.
        workload: String,
    },
    /// The registration has not synced the inventory the review needs: an
    /// absent, null or non-array `status.resources` (unmeasured — never read
    /// as a measured zero), a measured-empty one, or a workload whose CR the
    /// apiserver answers NotFound. The CLI words this state "has not synced
    /// yet — there is nothing pinned"; a prepare REFUSES it rather than
    /// claiming an already-unpinned no-op, because no CR was read to
    /// measure a pin on. `workload` is the name the caller asked for when
    /// they named one, and `None` when the sole default was unresolved.
    NotSynced {
        /// The exact string the caller selected.
        selected: String,
        /// The workload the caller named, if any.
        workload: Option<String>,
    },
    /// A read answered, but the answer cannot be HELD as the object it was
    /// requested for — its apiVersion/kind, or its own
    /// `metadata.name`/`metadata.namespace`, is not the identity the read
    /// addressed (a lookalike), or it lacks a holdable identity
    /// (`metadata.uid` or `metadata.resourceVersion` absent or blank). The
    /// arm carries only the REQUESTED object — what the read actually
    /// answered is never on the wire.
    UnholdableIdentity {
        /// Which object the unholdable answer was.
        object: RollbackObject,
    },
    /// The pin annotation is present but its value is not a string —
    /// malformed, unreadable. This is NOT a measured absence: a pin that
    /// cannot be read is never reported as a pin proven gone. The value is
    /// never carried — an unreadable thing is not a fact to repeat.
    UnreadablePin {
        /// The workload whose pin annotation cannot be read.
        workload: String,
    },
    /// The workload's CR carries no `metadata.managedFields` at all —
    /// absent, null or not an array. Ownership is UNMEASURED here, and an
    /// unmeasured answer is never read as an ownerless one: the shared
    /// rollback guard's own rule.
    UnresolvablePinOwnership {
        /// The workload whose CR did not resolve ownership.
        workload: String,
    },
    /// An Argo-CD-shaped field manager owns a pin annotation on this CR:
    /// the user's manifest declares it, the next sync restores it, and
    /// reporting a release would be a lie. The shared rollback guard's own
    /// refusal.
    GitOwnedPin {
        /// The workload whose pin Git owns.
        workload: String,
    },
    /// A field manager this project does not know owns a pin annotation
    /// ALONE — neither an Argo-CD-shaped one nor the CLI's own pin manager.
    /// A foreign owner is never read as permission to prune: the prepare
    /// names the manager it found and refuses, rather than releasing a
    /// field a stranger holds.
    ForeignPinOwner {
        /// The workload whose pin a foreign manager owns.
        workload: String,
        /// The manager the CR's managedFields name as the owner.
        manager: String,
    },
    /// MORE THAN ONE manager owns the pin annotations — two strangers, or
    /// the pin manager alongside a stranger. A sparse apply by one of them
    /// would prune a field the other still holds, and neither owner's
    /// intent can be proven; refused, with every manager named.
    CoOwnedPin {
        /// The workload whose pin fields are co-owned.
        workload: String,
        /// Every manager the CR's managedFields name as an owner of a pin
        /// annotation, in field order.
        managers: Vec<String>,
    },
    /// The pin annotation is present but NO manager owns it (a measured
    /// empty ownership). Server-side apply prunes what ITS manager owns and
    /// no longer lists; a pin nobody owns would survive the release apply
    /// while the caller is told it is gone — the exact silent failure this
    /// verb refuses to risk.
    UnownedPin {
        /// The workload whose pin no manager provably holds.
        workload: String,
    },
    /// The pin manager's NAME appears on the CR's managed fields, but never
    /// as a MAIN-resource `Apply` owner of the pin fields: the entry naming
    /// it carries `operation: "Update"`, a missing, null or otherwise
    /// invalid operation, or a `subresource` (`status` and others) the
    /// release apply does not act on. Such an entry proves nothing the
    /// sparse apply needs — server-side apply prunes only what the pin
    /// manager's MAIN Apply entry owned — so the pin would survive the
    /// release while the caller is told it is gone. Fail closed, never
    /// prepared; the causes are indistinguishable on the wire (the CR's
    /// managedFields are never repeated). When a matching MAIN `Apply`
    /// entry of the same manager DOES exist beside such an entry, the
    /// verdict is [`NoUnpinPlan::UnrelinquishablePin`] instead.
    UnprovenApplyOwnership {
        /// The workload whose pin ownership is unproven.
        workload: String,
    },
    /// The pin manager holds a pin annotation through a MAIN-resource entry
    /// that is NOT a clean `Apply` — `operation: "Update"`, missing, null
    /// or invalid — EVEN BESIDE its own matching `Apply` entry claiming the
    /// same key. A sparse reapply relinquishes ONLY the Apply entry's
    /// ownership; the other same-name entry's claim survives it, so the pin
    /// may survive the release while the caller is told it is gone. The
    /// managed fields must show ONE clean main-Apply holder of the pin and
    /// NOTHING else claiming it — same manager or not.
    UnrelinquishablePin {
        /// The workload whose pin fields a non-Apply entry of the pin
        /// manager also claims.
        workload: String,
    },
    /// The pin annotation's value carries no usable reference — blank or
    /// whitespace only. Readable, and not an absence: something is holding
    /// the annotation key. Never prepared into a release plan, never
    /// reported as already-unpinned; the value is never carried (nothing
    /// readable in it to repeat).
    UnusablePin {
        /// The workload whose pin annotation is blank.
        workload: String,
    },
    /// The pin manager provably owns the pin fields alone — through its
    /// MAIN `Apply` entries, the only entries the release apply prunes
    /// through — but ALSO owns other substantive fields there: another
    /// annotation key, a spec or metadata field, an associative-list
    /// entry. The release apply carries EMPTY annotations, and server-side
    /// apply would prune those fields too. Refused: the unpin may not
    /// silently rewrite anything beyond the two pin annotations. Fields
    /// held on OTHER surfaces (`status` and the rest) are not prunable by
    /// the main apply and never reach this refusal.
    ExtraPinManagerFields {
        /// The workload whose pin manager holds more than the pin.
        workload: String,
    },
}

/// The execute facts a READY unpin plan carries — Rust-side only. `Plan`'s
/// `payload` is `#[serde(skip)]`, so none of this crosses IPC. Binding the
/// exact target, the ORIGINAL pick, both held identities and the pin's
/// ownership facts means the later executor can only release what THIS
/// prepare read and held — never a re-derived workload, never a lookalike,
/// and (with `Plan`'s missing `Deserialize`) never a plan the wire
/// produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnpinPlanPayload {
    /// The exact target the reads ran against — for the real door, always
    /// the target its [`ClusterAccess`] was opened with.
    pub target: TargetRef,
    /// The selected registration, exactly as the caller named it (trimmed).
    pub selected: String,
    /// The registration's OWN held identity — the nonblank apiserver uid
    /// and resourceVersion of the exact object the exact GET answered.
    pub registration: ObjectIdentity,
    /// The ORIGINAL pick the caller made — the `--workload` as typed, or
    /// `None` for the bundle's sole default. Retained privately: the later
    /// executor re-resolves THIS choice on the SAME registration, never a
    /// re-guessed sole pick on a bundle that has since grown.
    pub pick: Option<String>,
    /// The workload whose CR is released.
    pub workload: String,
    /// The namespace the registration places it in.
    pub namespace: String,
    /// The workload CR's held identity at prepare — the executor's strict
    /// precondition, so a replaced or rewritten CR is refused, never
    /// touched.
    pub workload_cr: ObjectIdentity,
    /// The pin annotation's value at prepare — what the executor compares
    /// before releasing: a pin that moved after the review refuses. The
    /// PRIVATE value, verbatim — never the redacted wire text the scope
    /// carried.
    pub pin: String,
    /// The tag the workload resumes following at prepare, as the CR's
    /// `status.image.tag` recorded it; `None` is the CR recording none —
    /// explicitly unavailable. What the executor compares so a tag that
    /// moved after the review (or one that appeared where none was reviewed)
    /// refuses: the roll-forward destination is part of what the
    /// confirmation was about. The PRIVATE value, verbatim — never the
    /// redacted wire text the scope carried.
    pub tag: Option<String>,
    /// The pin manager's measured ownership at prepare (the shared
    /// rollback facts) — the fact the executor's sparse-SSA guard reads.
    pub pin_manager: PinManagerOwnership,
}

impl ClusterAccess {
    /// The unpin review read (WI-1119): the typed answer for releasing ONE
    /// workload's image pin on THIS access's own target, prepared from the
    /// cluster's own answers and nothing else — the exact visible managed
    /// registration the selected row names at the apps visibility PINNED in
    /// the prepare ([`APPS_PROJECT`]), the explicitly named workload or the
    /// bundle's unambiguous sole one, the ONE managed-fields CR read
    /// ([`crate::kube::KubeRollback`]) that answers BOTH the pin and its
    /// ownership from the apiserver's actual state, and the shared rollback
    /// ownership/field-set guards judging it. NOTHING is written: no
    /// apply, no patch, no child beyond the shared seam, no CLI or GUI
    /// here. A cancellation, a denied or unreachable read is the read's own
    /// classified error; every other refusal is typed
    /// ([`NoUnpinPlan`]) and yields no ready plan.
    pub fn app_unpin_prepare(
        &self,
        selected: &str,
        workload: Option<String>,
        cancel: &CancellationToken,
    ) -> CoreResult<UnpinPrepared> {
        prepare_unpin(
            self.kube(),
            self.target(),
            selected,
            workload.as_deref(),
            cancel,
        )
    }
}

/// The read-only unpin review (WI-1119): the exact visible read at the
/// pinned apps visibility, the strict workload resolution over the
/// registration's own placed refs, the ONE managed-fields CR read, and the
/// accepted rollback ownership guards over what it answered. The caller
/// supplies the selected registration's exact name and the explicit
/// workload pick; the target is the caller's own resolved [`TargetRef`] —
/// for the real door that is always the target its [`ClusterAccess`] was
/// opened with, never a second arbitrary one. The [`Kube`] seam stays
/// crate-internal: this function is the test seam
/// ([`crate::kube::FakeKube`]), the public door is
/// [`ClusterAccess::app_unpin_prepare`]. A refused, cancelled or failed
/// read propagates as the read's own error; every other refusal is typed
/// ([`NoUnpinPlan`]). NO write exists on this path, and no clock.
pub(crate) fn prepare_unpin(
    kube: &dyn Kube,
    target: &TargetRef,
    selected: &str,
    workload: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<UnpinPrepared> {
    prepare_unpin_reviewed(kube, target, selected, workload, cancel).map(UnpinReview::into_public)
}

/// The review's PRIVATE result — the public [`UnpinPrepared`]'s inner
/// twin, held crate-internal: every arm the wire sees, plus the exact
/// identities the wire must never see. The confirmed execute compares
/// them, so a same-name replacement that the fresh read answers with a
/// genuine no-pin is still a changed world, never a no-op reported for a
/// stranger's object. No `Serialize` (and no `Deserialize`) exists on
/// this type — the identities cannot cross IPC by construction.
pub(crate) enum UnpinReview {
    /// The ready review, exactly as the wire sees it.
    Ready {
        /// The typed facts a Desktop words its confirmation from.
        scope: UnpinScope,
        /// The bounded plan with [`UnpinPlanPayload`] bound. Boxed: beside
        /// the other arms' nothing, the plan is clippy's
        /// `large_enum_variant`.
        plan: Box<Plan<UnpinPlanPayload>>,
    },
    /// The workload's CR was read and carries NO pin annotation — carrying
    /// the exact identities the fresh reads answered, so the executor can
    /// tell the reviewed objects' genuine no-pin from a replacement's.
    AlreadyUnpinned {
        /// The workload whose CR was read.
        workload: String,
        /// The namespace it was read in.
        namespace: String,
        /// The registration's own held identity at this fresh read.
        registration: ObjectIdentity,
        /// The workload CR's held identity at this fresh read.
        workload_cr: ObjectIdentity,
    },
    /// Refused before any plan existed ([`NoUnpinPlan`]).
    Refused {
        /// The typed why.
        why: NoUnpinPlan,
    },
}

impl UnpinReview {
    /// The wire shape: the private identities dropped, the arms the caller
    /// sees byte-for-byte unchanged.
    fn into_public(self) -> UnpinPrepared {
        match self {
            UnpinReview::Ready { scope, plan } => UnpinPrepared::Ready { scope, plan },
            UnpinReview::AlreadyUnpinned {
                workload,
                namespace,
                ..
            } => UnpinPrepared::AlreadyUnpinned {
                workload,
                namespace,
            },
            UnpinReview::Refused { why } => UnpinPrepared::Refused { why },
        }
    }
}

/// The review itself ([`UnpinReview`]): the exact visible read at the
/// pinned apps visibility, the strict workload resolution over the
/// registration's own placed refs, the ONE managed-fields CR read, and the
/// accepted rollback ownership guards over what it answered. The caller
/// supplies the selected registration's exact name and the explicit
/// workload pick; the target is the caller's own resolved [`TargetRef`] —
/// for the real door that is always the target its [`ClusterAccess`] was
/// opened with, never a second arbitrary one. The [`Kube`] seam stays
/// crate-internal: this function is the test seam
/// ([`crate::kube::FakeKube`]) and the confirmed execute's
/// re-verification, the public door is
/// [`ClusterAccess::app_unpin_prepare`]. A refused, cancelled or failed
/// read propagates as the read's own error; every other refusal is typed
/// ([`NoUnpinPlan`]). NO write exists on this path, and no clock.
pub(crate) fn prepare_unpin_reviewed(
    kube: &dyn Kube,
    target: &TargetRef,
    selected: &str,
    workload: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<UnpinReview> {
    // (0) A cancel that landed before the prepare is the typed error, before
    // anything is asked (B84's shape at this read's door).
    cancel.check()?;
    // (1) A blank selection is refused before the cluster is asked. Any
    // other shape is judged by the seam's own rule — a name that cannot be a
    // Kubernetes object name answers `None` there, one `Missing` with every
    // other no-match, never a second name rule here.
    let selected = selected.trim();
    if selected.is_empty() {
        return Ok(refused(NoUnpinPlan::InvalidName {
            name: selected.to_string(),
        }));
    }
    // (2) The exact visible read at the PINNED apps visibility: the row must
    // BE the visible managed registration — its own name, the
    // `apprafter.io/managed-by=apprafter` label, an AppProject inside `apps`.
    // Never widened, never derived, never fallen back to a list.
    let Some(app) = named_managed_registration(kube, selected, APPS_PROJECT, false, cancel)? else {
        return Ok(refused(NoUnpinPlan::Missing {
            selected: selected.to_string(),
        }));
    };
    // The answer must BE the requested registration — the Argo CD
    // `Application` kind, under its own exact name in Argo CD's namespace —
    // and it must be holdable: the whole review is authorized by THIS
    // object, so its own nonblank uid and resourceVersion are required
    // facts, held privately for the later executor's preconditions.
    if !answers_as(
        &app,
        ARGO_APPLICATION_API_VERSION,
        "Application",
        selected,
        ARGOCD_NAMESPACE,
    ) {
        return Ok(refused(NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Registration,
        }));
    }
    let Some(registration) = object_identity(&app) else {
        return Ok(refused(NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Registration,
        }));
    };
    // (3) The workload, resolved ONLY against this registration's own
    // placed refs — the explicitly named one, or (unnamed) a bundle's
    // UNAMBIGUOUS SOLE one, the only unnamed resolution there is: never a
    // first-of-many pick, never the registration itself standing in for a
    // workload, and an empty or unmeasured inventory is a refusal, never an
    // inventory collapsed into a count and never a measured zero.
    let refs = workload_refs(&app);
    let (name, namespace) = match resolve_workload(&refs, workload, selected) {
        WorkloadResolution::One { name, namespace } => (name, namespace),
        WorkloadResolution::Refused(why) => return Ok(refused(why)),
    };
    // (4) The pin's CR read — the ONE managed-fields GET, the SAME read the
    // pin plan makes (a plain GET would strip managedFields and read as
    // nobody owning the pin, the dead-guard defect). `Ok(None)` is the
    // apiserver's own NotFound: THIS verb refuses it (`NotSynced` — no CR
    // was read to measure a pin on, the CLI's own words for the state),
    // never an already-unpinned no-op; a DENIED read is the read's own
    // classified error, never folded into a fact.
    let reads = rollback_reads(kube)?;
    let Some(cr) = reads.get_workload_cr_with_managed_fields(&name, &namespace, cancel)? else {
        return Ok(refused(NoUnpinPlan::NotSynced {
            selected: selected.to_string(),
            workload: Some(name.clone()),
        }));
    };
    // The answer must BE this workload's apprafter.io Application under the
    // SAME placed identity, and holdable, or the whole review refuses
    // before anything is judged against it.
    if !answers_as(
        &cr,
        WORKLOAD_CR_API_VERSION,
        "Application",
        &name,
        &namespace,
    ) {
        return Ok(refused(NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Application,
        }));
    }
    let Some(cr_identity) = object_identity(&cr) else {
        return Ok(refused(NoUnpinPlan::UnholdableIdentity {
            object: RollbackObject::Application,
        }));
    };
    // (5) The pin itself, in its THREE states: absent is the ONE
    // already-unpinned answer (a typed no-op, no plan); unreadable is a
    // refusal, never a measured absence; a readable-but-blank reference is
    // refused too — it holds the annotation key without holding a pin, and
    // must never be prepared into a release, never reported as gone.
    let pin = match current_pin(&cr) {
        CurrentPin::Absent => {
            // The measured absence — carried to the executor WITH the exact
            // identities this fresh read answered, so a same-name
            // replacement at either level can never report the no-op for a
            // stranger's object. The public wire shape is derived from
            // these, never the reverse.
            return Ok(UnpinReview::AlreadyUnpinned {
                workload: name.clone(),
                namespace: namespace.clone(),
                registration,
                workload_cr: cr_identity,
            });
        }
        CurrentPin::Unreadable => {
            return Ok(refused(NoUnpinPlan::UnreadablePin {
                workload: name.clone(),
            }));
        }
        CurrentPin::Pinned(reference) => {
            if reference.trim().is_empty() {
                return Ok(refused(NoUnpinPlan::UnusablePin {
                    workload: name.clone(),
                }));
            }
            reference
        }
    };
    // (6) Ownership, from the ACTUAL managed fields, judged per entry by
    // MANAGER + OPERATION + SUBRESOURCE — the release apply acts as the pin
    // manager on the MAIN resource, so only a pin-manager MAIN `Apply`
    // entry proves the ownership it needs, and only ITS fields are what
    // that apply would prune. No managedFields answer at all is unmeasured,
    // never ownerless (the repository's `.and_then(Value::as_array)` rule:
    // null and non-array are unmeasured, an empty array is a measured
    // nobody).
    let Some(fields) = cr
        .pointer("/metadata/managedFields")
        .and_then(Value::as_array)
    else {
        return Ok(refused(NoUnpinPlan::UnresolvablePinOwnership {
            workload: name.clone(),
        }));
    };
    // The shared WI-1109 guard first, exactly as the pin plan judges: an
    // Argo-CD-shaped owner of the pin annotation is Git's, and the next
    // sync restores what this verb would release.
    if pin_appears_git_managed(&cr) {
        return Ok(refused(NoUnpinPlan::GitOwnedPin {
            workload: name.clone(),
        }));
    }
    // Then the native scan, one entry at a time:
    //
    // * a MAIN entry is judged by the SAME per-entry rule the pin plan
    //   applies — a malformed entry, or an owner with no nameable manager,
    //   is UNKNOWN ownership and refuses; an Argo-CD-shaped manager owning
    //   a pin annotation is Git's; any OTHER manager owning one is a
    //   genuine main owner and is named (never hidden by an operation or
    //   subresource an answer merely claims);
    // * a pin-manager MAIN entry that is NOT a clean `Apply` (Update,
    //   missing, null, invalid) CLAIMING a pin annotation is a co-owner the
    //   release apply cannot relinquish — recorded as `co_claimed` and
    //   refused EVEN beside the manager's own matching `Apply` entry, whose
    //   ownership is all the apply can let go of; a pin-manager entry on
    //   ANY OTHER surface (`status` and the rest) proves nothing for the
    //   main-resource apply and prunes nothing it can be held to —
    //   recorded as `unproven`, fail closed below when no Apply proof
    //   exists, never silently authorized;
    // * a pin-manager MAIN `Apply` entry — owning the pin keys or not — is
    //   scanned into the field-set facts: its fields are exactly what the
    //   release apply would prune, pin keys or substantive extras alike;
    // * a dedicated non-main entry that owns nothing of the pin (the
    //   apiserver's normal `/status` entry on `status.phase`) is ignored:
    //   the main apply can neither be authorized nor pruned by it.
    let mut facts = PinManagerOwnership::default();
    let mut strangers: Vec<String> = Vec::new();
    let mut unproven = false;
    let mut co_claimed = false;
    for entry in fields {
        let ownership = entry_ownership(entry);
        let ours = entry.get("manager").and_then(Value::as_str) == Some(PIN_FIELD_MANAGER);
        if entry_surface(entry) != EntrySurface::Main {
            if ours {
                if let EntryOwnership::Owner(_) = ownership {
                    // The pin-manager name holds pin-ish fields on a
                    // different write surface — nothing the main apply
                    // proves or prunes.
                    unproven = true;
                }
            }
            continue;
        }
        match ownership {
            EntryOwnership::Malformed | EntryOwnership::Owner(None) => {
                return Ok(refused(NoUnpinPlan::UnresolvablePinOwnership {
                    workload: name.clone(),
                }));
            }
            EntryOwnership::Other => {
                if ours && is_main_apply_entry(entry) {
                    scan_manager_fields(entry, &mut facts);
                }
            }
            EntryOwnership::Owner(Some(manager)) => {
                if is_argo_manager(&manager) {
                    return Ok(refused(NoUnpinPlan::GitOwnedPin {
                        workload: name.clone(),
                    }));
                }
                if manager == PIN_FIELD_MANAGER {
                    if is_main_apply_entry(entry) {
                        scan_manager_fields(entry, &mut facts);
                    } else {
                        // A same-name MAIN entry claiming a pin annotation
                        // through a non-Apply (or unknown) operation: the
                        // release apply cannot relinquish THIS entry, so its
                        // claim survives the release. Verdict below — refused
                        // even when a matching Apply entry exists beside it.
                        co_claimed = true;
                    }
                } else if !strangers.contains(&manager) {
                    strangers.push(manager);
                }
            }
        }
    }
    // The provenance rule, in the CLI's own order: a stranger holding a pin
    // field is named and refused (alone: a foreign owner; beside our
    // manager or beside another stranger: co-owned — the sparse apply would
    // prune a field somebody else still holds). With no stranger: the pin
    // must be proven owned by a pin-manager MAIN Apply entry — "not proven
    // owned" is `UnprovenApplyOwnership` when the manager's name is on the
    // CR through unproven entries, `UnownedPin` when no entry proves
    // anything at all — because a pin the apply cannot prove it owns would
    // survive it while the caller is told it is gone.
    let ours_holds_pin_fields = facts.owns_pin || facts.owns_at;
    match strangers.as_slice() {
        [] => {}
        [one] if !ours_holds_pin_fields => {
            return Ok(refused(NoUnpinPlan::ForeignPinOwner {
                workload: name.clone(),
                manager: one.clone(),
            }));
        }
        _ => {
            // Co-owned: our manager beside a stranger, or strangers alone —
            // every main owner named, never hidden.
            let mut managers = Vec::new();
            if ours_holds_pin_fields {
                managers.push(PIN_FIELD_MANAGER.to_string());
            }
            managers.extend(strangers.iter().cloned());
            return Ok(refused(NoUnpinPlan::CoOwnedPin {
                workload: name.clone(),
                managers,
            }));
        }
    }
    if !facts.owns_pin {
        return Ok(refused(if unproven || co_claimed {
            NoUnpinPlan::UnprovenApplyOwnership {
                workload: name.clone(),
            }
        } else {
            NoUnpinPlan::UnownedPin {
                workload: name.clone(),
            }
        }));
    }
    // The Apply entry's ownership IS proven — but a same-name MAIN entry
    // claiming a pin annotation through a non-Apply operation survives the
    // release apply, which relinquishes only its Apply entry: refuse, even
    // beside that matching Apply entry. (A same-name non-Apply entry
    // owning only OTHER fields never reaches this branch — its fields are
    // not what the apply prunes and it claims nothing of the pin.)
    if co_claimed {
        return Ok(refused(NoUnpinPlan::UnrelinquishablePin {
            workload: name.clone(),
        }));
    }
    // The field-set facts came ONLY from the proven MAIN Apply entries:
    // anything substantive they hold beyond the two pin annotations is
    // exactly what the empty-annotations release apply would prune.
    if facts.owns_other_fields {
        return Ok(refused(NoUnpinPlan::ExtraPinManagerFields {
            workload: name.clone(),
        }));
    }
    let pin_manager = facts;
    // (7) The ready review: the actual pin, the tag it resumes following
    // (explicitly unavailable when the CR records none), and the plan row
    // that warns what unpinning really does — the workload may roll
    // FORWARD to whatever the tag now points at, within one reconcile.
    // A pin or tag whose shape carries a credential (userinfo, query,
    // fragment) is WITHHELD from the wire and the plan rows — the marker
    // says a fact was measured and hidden, never that it is absent — while
    // the full values stay in the Rust-side payload alone.
    let tag = image_tag(&cr);
    let pin_on_wire = if credential_bearing(&pin) {
        REDACTED.to_string()
    } else {
        pin.clone()
    };
    let tag_on_wire = match &tag {
        Some(tag) if credential_bearing(tag) => Some(REDACTED.to_string()),
        other => other.clone(),
    };
    let detail = match &tag_on_wire {
        Some(tag) => format!(
            "namespace {namespace} — held at {pin_on_wire}; releases the pin to follow {tag} \
             again — may roll forward to whatever that now points at, within one reconcile"
        ),
        None => format!(
            "namespace {namespace} — held at {pin_on_wire}; releases the pin to follow its \
             recorded tag again — may roll forward to whatever that now points at, within one \
             reconcile"
        ),
    };
    Ok(UnpinReview::Ready {
        scope: UnpinScope {
            application: selected.to_string(),
            workload: name.clone(),
            namespace: namespace.clone(),
            pin: pin_on_wire,
            tag: tag_on_wire,
        },
        plan: Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!("Un-pin workload '{name}' of application '{selected}'"),
            changes: vec![PlannedChange {
                kind: WORKLOAD_KIND.to_string(),
                object: name.clone(),
                action: ChangeAction::Update,
                detail: Some(detail),
            }],
            payload: UnpinPlanPayload {
                target: target.clone(),
                selected: selected.to_string(),
                registration,
                pick: workload.map(str::to_string),
                workload: name.clone(),
                namespace: namespace.clone(),
                workload_cr: cr_identity,
                pin,
                tag,
                pin_manager,
            },
        }),
    })
}

/// Which workload an unpin addresses, resolved ONLY against the
/// registration's own placed refs — the rollback prepare's resolution,
/// typed for THIS verb's refusals: an explicit name matches those refs
/// alone (uniquely, or the duplication is the refusal), a bundle without a
/// choice is ambiguous (never narrowed, never first-picked), a duplicated
/// tracked name is an ambiguous selection, and a selected workload no
/// namespace places is refused before anything is read — a defaulted
/// namespace would point the pin read (and a later write) at whatever
/// shares the name in the kubeconfig's default.
enum WorkloadResolution {
    One { name: String, namespace: String },
    Refused(NoUnpinPlan),
}

fn resolve_workload(
    refs: &[WorkloadRef],
    asked: Option<&str>,
    selected: &str,
) -> WorkloadResolution {
    if refs.is_empty() {
        // An unmeasured or empty inventory is NOT a measured no-pin: there
        // is no workload to read a CR for, so the pin state is unknown —
        // the CLI's own "has not synced yet" refusal, never
        // `AlreadyUnpinned`.
        return WorkloadResolution::Refused(NoUnpinPlan::NotSynced {
            selected: selected.to_string(),
            workload: asked.map(str::to_string),
        });
    }
    let Some(asked) = asked else {
        // No choice named: exactly one tracked workload resolves to itself;
        // a larger bundle is the ambiguity this verb refuses, never
        // narrowed and never read. A duplicated name among the refs is
        // refused too — the selection itself is ambiguous.
        for (index, r) in refs.iter().enumerate() {
            if refs[index + 1..].iter().any(|other| other.name == r.name) {
                return WorkloadResolution::Refused(NoUnpinPlan::DuplicateWorkload {
                    name: r.name.clone(),
                });
            }
        }
        return match refs {
            [one] => placed(one),
            _ => WorkloadResolution::Refused(NoUnpinPlan::AmbiguousWorkload {
                candidates: refs.iter().map(|r| r.name.clone()).collect(),
            }),
        };
    };
    let matches: Vec<&WorkloadRef> = refs.iter().filter(|r| r.name == asked).collect();
    match matches.as_slice() {
        [] => WorkloadResolution::Refused(NoUnpinPlan::UnknownWorkload {
            asked: asked.to_string(),
            available: refs.iter().map(|r| r.name.clone()).collect(),
        }),
        [one] => placed(one),
        _ => WorkloadResolution::Refused(NoUnpinPlan::DuplicateWorkload {
            name: asked.to_string(),
        }),
    }
}

/// A selected workload no namespace places is refused before anything is
/// read.
fn placed(one: &WorkloadRef) -> WorkloadResolution {
    match one.namespace.as_deref() {
        Some(namespace) => WorkloadResolution::One {
            name: one.name.clone(),
            namespace: namespace.to_string(),
        },
        None => WorkloadResolution::Refused(NoUnpinPlan::UnplaceableWorkload {
            workload: one.name.clone(),
        }),
    }
}

/// Which write surface one managedFields entry addresses. The apiserver
/// omits `subresource` on main-resource entries (an explicit null or empty
/// string says the same); anything else — `status`, `scale`, … — is a
/// different surface the main-resource apply neither proves nor prunes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntrySurface {
    /// The entry's fields live on the object the release apply patches.
    Main,
    /// The entry's fields live on a subresource write.
    Elsewhere,
}

fn entry_surface(entry: &Value) -> EntrySurface {
    match entry.get("subresource") {
        None | Some(Value::Null) => EntrySurface::Main,
        Some(Value::String(s)) if s.is_empty() => EntrySurface::Main,
        Some(_) => EntrySurface::Elsewhere,
    }
}

/// Whether the entry is the shape a sparse Apply by this manager creates on
/// the main resource: `operation` EXACTLY `"Apply"` — the apiserver's own
/// spelling. A missing, null, lowercase or otherwise invalid operation is
/// not that shape; such an entry proves nothing the release apply needs and
/// fails closed downstream.
fn is_main_apply_entry(entry: &Value) -> bool {
    entry.get("operation").and_then(Value::as_str) == Some("Apply")
}

/// The marker a wire carries in place of a withheld pin or tag: a fact the
/// review measured but will not repeat, never a claim that the fact is
/// absent.
const REDACTED: &str = "<redacted>";

/// Whether a pin or tag value is obviously credential-bearing — a URL
/// shape carrying userinfo (`scheme://user:secret@host/…`) or a query or
/// fragment (`?token=…`, `#…`) where a credential can hide. Such a value is
/// shown on the wire and in plan rows as [`REDACTED`] only; the full value
/// stays in the Rust-side payload, which never serialises.
fn credential_bearing(value: &str) -> bool {
    if value.contains(['?', '#']) {
        return true;
    }
    match value.split_once("://") {
        Some((_, rest)) => rest
            .split('/')
            .next()
            .is_some_and(|authority| authority.contains('@')),
        None => false,
    }
}

/// The pin annotation, in the THREE states a review must tell apart, read
/// from the CR's own `metadata`:
///
/// * [`CurrentPin::Pinned`] — the key present with a string value (ANY
///   string, empty or whitespace included: what the CLI's own read calls
///   pinned; a blank one is refused downstream, never prepared);
/// * [`CurrentPin::Absent`] — the ONLY two measured absences: a valid
///   metadata object carrying NO annotations container at all, or an
///   annotations OBJECT without the pin key;
/// * [`CurrentPin::Unreadable`] — everything else, which is NEVER a
///   measured absence: the annotations container null or an array, the pin
///   key present with an explicit JSON null or any non-string value, or a
///   metadata that is not an object. The CLI's plain pointer read renders
///   all of these "not pinned" (a pointer into a null or array container
///   answers nothing), but a typed review must not: an annotation that
///   cannot be read is not an absence that was measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurrentPin {
    /// The pin annotation's string value, verbatim.
    Pinned(String),
    /// The pin annotation is measurably not on the CR.
    Absent,
    /// The pin state cannot be read from this CR — malformed, unmeasured.
    Unreadable,
}

/// The shared pin read ([`CurrentPin`]) — the ONE extraction of the pin
/// annotation, used by the CLI's `plan_unpin` and this review alike, so
/// the two surfaces cannot disagree about what counts as pinned.
pub fn current_pin(cr: &Value) -> CurrentPin {
    let Some(metadata) = cr.pointer("/metadata").and_then(Value::as_object) else {
        return CurrentPin::Unreadable;
    };
    match metadata.get("annotations") {
        None => CurrentPin::Absent,
        Some(Value::Object(annotations)) => match annotations.get(PIN_ANNOTATION_KEY) {
            None => CurrentPin::Absent,
            Some(Value::String(reference)) => CurrentPin::Pinned(reference.clone()),
            Some(_) => CurrentPin::Unreadable,
        },
        Some(_) => CurrentPin::Unreadable,
    }
}

/// The tag the workload resumes following once unpinned — the CR's
/// `status.image/tag`, or `None` when it records none (explicitly
/// unavailable; each client words that absence its own way). The ONE
/// extraction, used by the CLI's `plan_unpin` and this review alike.
pub fn image_tag(cr: &Value) -> Option<String> {
    cr.pointer("/status/image/tag")
        .and_then(Value::as_str)
        .map(String::from)
}

fn refused(why: NoUnpinPlan) -> UnpinReview {
    UnpinReview::Refused { why }
}

#[cfg(test)]
mod tests;
