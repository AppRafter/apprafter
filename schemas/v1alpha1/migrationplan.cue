// SPDX-License-Identifier: FSL-1.1-Apache-2.0

package v1alpha1

// MigrationPlan gates destructive changes — to user Applications
// or to the platform stack — behind explicit approval. The same
// CRD covers both scopes via a discriminator field on
// `spec.scope.type`; per-scope behaviour is implemented through
// a Rust trait dispatch in `MigrationController` (lands in
// B.1.76, see plan.md). B.1.75 ships the CRD schema, admission
// webhook validation, and OpenAPI v3 CRD definition; no
// controller logic.
//
// See spec.md §3.8 and ADR 0027.
//
// Per the project's CUE schema validation philosophy
// (CLAUDE.md), this file declares structural invariants only:
// shapes, enums, required-vs-optional. Cross-field invariants
// (scope-required-fields, approver email format, immutability)
// live in the admission webhook
// (`operator/admission-webhook/src/validator_migrationplan.rs`),
// not as regex stubs here.
#MigrationPlan: {
	#TypeMeta
	kind:     "MigrationPlan"
	metadata: #ObjectMeta
	spec:     #MigrationPlanSpec
	status?:  #MigrationPlanStatus
}

// Spec carries the static description of the migration:
// what's changing, what's at risk, the plan steps, and who
// must approve. Once the plan is created, the spec is
// immutable apart from `approvers` additions (the controller
// + webhook enforce this in B.1.76; webhook only rejects
// scope mutation in 1.75 because that's the field that
// breaks the discriminator and the strategy dispatch).
#MigrationPlanSpec: {
	scope:   #MigrationPlanScope @mp(immutable)
	trigger: #MigrationTrigger   @mp(immutable)
	risks?:  #MigrationRisks     @mp(immutable)

	// 2.16b S1.2: EVERY destructive candidate this spec edit produced —
	// not just the `pick_primary` headline carried by `trigger`. An
	// approver reads this to see the full blast radius so a dangerous op
	// can't be laundered behind a benign-looking primary. The approval
	// content hash (`trigger.approvedSpecHash`) covers this WHOLE set, so
	// attaching a lower-severity destructive op changes the hash and
	// re-gates the edit. App-scope only (platform plans carry one
	// classification with no set to roll up).
	changes?: [...#MigrationChange] @mp(immutable)

	plan?: [...#MigrationStep] @mp(immutable)
	approvers?: [...string] @mp(soft, reason="approver additions do not trigger a nested MigrationPlan")

	// Snapshot of the previous PlatformStack spec (or
	// Application spec for application-scope) at the time
	// the plan was created. Used by the controller to
	// revert on reject (platform scope only) and by audit
	// surfaces to show the diff being approved. Free-form
	// JSON — the controller round-trips it without
	// interpretation in 1.75; B.1.76 + B.1.78 wire it
	// into reject flow.
	previousSpecSnapshot?: {...} @mp(immutable)
}

// Scope discriminator. `type` selects which of the
// scope-specific sub-objects MUST be set. The CUE schema
// expresses the enum + the optionality; the webhook
// enforces "if type=X, scope.X is present and non-empty"
// because CUE cannot express a conditional-required-field
// in a way that round-trips through OpenAPI v3 cleanly.
#MigrationPlanScope: {
	type: "application" | "platform" | "sourcecredential" @mp(immutable)

	application?: {
		ref: {
			name:      string & =~"^[a-z0-9][a-z0-9-]{0,62}[a-z0-9]$" @mp(immutable)
			namespace: string & =~"^[a-z0-9][a-z0-9-]{0,62}[a-z0-9]$" @mp(immutable)
		} @mp(immutable)
		// The empty string is the BASE (unset `spec.environment`) deploy, and
		// is the value the whole operator already uses for it — `env_owned`,
		// `PlanKey`, `plan_name` and `plans_to_delete` all key on "" for base.
		// The pattern used to reject it, so a base-only Application hitting a
		// destructive change produced a MigrationPlan the apiserver refused
		// with 422, forever: the plan could never be created, the gate never
		// engaged, and the reconcile retried every 30s indefinitely. Found by
		// the 2.22b needs-removal walk; app-migration-walk never saw it
		// because all of its Applications carry an environment.
		environment: string & =~"^([a-z0-9][a-z0-9-]{0,62}[a-z0-9])?$" @mp(immutable)
	} @mp(immutable)

	platform?: {
		// Names of the platform-stack components affected by
		// this migration. Empty list is rejected by the
		// admission webhook — a platform-scope plan that
		// touches zero components is nonsensical.
		components: [...string] @mp(immutable)
	} @mp(immutable)

	// 2.16b-sc: gates a destructive coverage change on a
	// SourceCredential (removing a covered repoPrefix / registry
	// host) behind approval. `ref` names the SourceCredential CR
	// being edited. Unlike application scope there is NO
	// `environment` field — a SourceCredential has no per-env
	// dimension. The webhook enforces "if type=sourcecredential,
	// scope.sourcecredential is present with a non-empty ref".
	sourcecredential?: {
		ref: {
			name:      string & =~"^[a-z0-9][a-z0-9-]{0,62}[a-z0-9]$" @mp(immutable)
			namespace: string & =~"^[a-z0-9][a-z0-9-]{0,62}[a-z0-9]$" @mp(immutable)
		} @mp(immutable)
	} @mp(immutable)
}

// What triggered the plan. The `type` field names the
// concrete trigger; per-type payload lives in `field` +
// `from` / `to`. Open string set — new trigger types are
// added by reconcilers without needing to bump the CRD
// schema (CUE/webhook simply require non-empty strings).
#MigrationTrigger: {
	// Examples: "selector-change", "major-version-upgrade",
	// "storage-class-change", "destructive-field",
	// "platform-classification".
	type: string @mp(immutable)

	// JSON Pointer-ish path of the field whose change
	// triggered the plan. Free-form string; example values:
	// "needs.pg.selector", "base.image", "spec.pin".
	field: string @mp(immutable)

	// Old / new values. Free-form JSON — schema does not
	// constrain shape because triggers cover heterogeneous
	// field types.
	from?: _ @mp(immutable)
	to?:   _ @mp(immutable)

	// 2.16b S-4: SHA-256 hex of the destructive change(s) this
	// plan was cut (and approved) for. Binds an app-scope
	// approval to the exact from/to CONTENT so it is never
	// transferable across a different spec edit. Absent on
	// legacy plans (they still consume).
	approvedSpecHash?: string @mp(immutable)
}

// 2.16b S1.2: one detected destructive candidate in the full rollup
// (`spec.changes[]`). `spec.trigger` carries only the primary
// `pick_primary` picks; this row type carries every candidate so an
// approver sees the complete blast radius. `severity` is the ordinal
// from `migration::classification_severity` (security-boundary=4,
// data-migration=3, breaking=2, requires-restart=1, safe=0) so an
// approval UI can sort/threshold without re-deriving the vocabulary.
#MigrationChange: {
	// Trigger kind, e.g. "needs-removal", "scale-to-zero". Same open
	// string set as `#MigrationTrigger.type`.
	type: string @mp(immutable)

	// JSON Pointer-ish path of the changed field, e.g. "needs.pg",
	// "replicas". Same vocabulary as `#MigrationTrigger.field`.
	field: string @mp(immutable)

	// Same change-class enum as `#MigrationRisks.classification`.
	classification: "safe" | "requires-restart" | "data-migration" | "breaking" | "security-boundary" @mp(immutable)

	// Ordinal severity of `classification` (0..4). Non-negative.
	severity: int & >=0 @mp(immutable)

	// Old / new values — free-form JSON, mirrors
	// `#MigrationTrigger.from` / `.to`.
	from?: _ @mp(immutable)
	to?:   _ @mp(immutable)
}

// Risk classification + impact metadata. Operators read
// this to decide whether to approve.
#MigrationRisks: {
	// Mirrors the platform-stack change-class enum from
	// `platform-stack/cue/compatibility.cue` so users see
	// a consistent vocabulary across application + platform
	// migrations. Plus the app-scope `security-boundary` class
	// (2.16b S1.1) — the most severe, for pull-source / boundary changes.
	classification: "safe" | "requires-restart" | "data-migration" | "breaking" | "security-boundary" @mp(immutable)

	// 2.16b S1.2: the DISTINCT classification vocabulary across every
	// detected candidate (`spec.changes[]`), sorted severity desc then
	// name asc. `classification` above is the primary's (the max); this
	// list surfaces the full set so an approver sees that e.g. a
	// data-migration primary also carries a requires-restart op.
	classifications?: [...string] @mp(immutable)

	// Free-form text — human estimate, not a parseable
	// duration. Reconciler-supplied or webhook-supplied;
	// no machine consumes it in 1.75.
	estimatedDowntime?: string @mp(immutable)

	// Free-form text. Example: "12 GB", "~5M rows".
	dataVolume?: string @mp(immutable)

	// Whether the change can be undone after execution
	// (true for selector flips back; false for destructive
	// data drops).
	reversible?: bool @mp(immutable)

	// Whether the operator should take a full backup before
	// approving. Surfaces in approval UI as a "you must
	// have a backup" checkbox.
	requiresFullBackup?: bool @mp(immutable)
}

// One step in the execution plan. Steps run sequentially;
// MigrationController updates `status.executedSteps[]` as
// each completes.
#MigrationStep: {
	// 1-based step number. Required so YAML order doesn't
	// silently change semantics.
	step: int & >0 @mp(immutable)

	// Imperative description shown to the approver. Plain
	// English; no machine semantics in 1.75.
	action: string @mp(immutable)

	// Free-form text — human estimate, see
	// `MigrationRisks.estimatedDowntime`.
	estimatedDuration?: string @mp(immutable)

	// Whether this individual step can be reversed mid-plan.
	// Used by the controller's rollback logic (B.1.76).
	reversible?: bool @mp(immutable)
}

// Status is owned by `MigrationController` (lands in 1.76).
// 1.75 ships the schema only — controller fills it in.
//
// Phase transitions:
//
//   - `pending-approval` (initial; created by detection
//     code in Application reconciler or PlatformController).
//   - `approved` → `executing` → `completed`.
//   - `approved` → `executing` → `failed` (steps errored).
//   - `pending-approval` → `rejected` (platform scope only;
//     application scope has no reject — operator reverts
//     the Git commit instead).
#MigrationPlanStatus: {
	phase?: "pending-approval" | "approved" | "rejected" | "executing" | "completed" | "failed"

	// RFC3339 timestamp of approval. Populated alongside
	// the `pending-approval` → `approved` transition.
	approvedAt?: string

	// Approver identity. Free-form string; the
	// admission webhook + Backstage UI fill it from the
	// authenticated principal.
	approvedBy?: string

	// Step-by-step audit trail. One entry per executed
	// step; appended in order.
	executedSteps?: [...#ExecutedStep]

	// RFC3339 timestamp recording when MigrationController
	// successfully applied `strategy.reject()` for a
	// `phase=rejected` plan. Walk-fix #3 post-B.1.77 marker:
	// without it, operator pod restarts re-invoke
	// `strategy.reject()` on every cold-start cache replay
	// of existing rejected plans, overriding subsequent
	// operator actions on PlatformStack.spec.pin. With the
	// marker set, MigrationController skips reject
	// invocation — plan is sealed.
	rejectedAt?: string
}

#ExecutedStep: {
	step:        int & >0
	startedAt:   string
	finishedAt?: string
	outcome:     "succeeded" | "failed" | "skipped"
	// Free-form note populated on failures.
	message?: string
}
