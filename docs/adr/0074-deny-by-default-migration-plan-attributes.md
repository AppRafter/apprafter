# ADR 0074: Deny-by-default `@mp(...)` MigrationPlan schema attributes

## Status

`Accepted`

Date: 2026-12-31.

## Context

AppRafter relies on `MigrationPlan` classifiers (ADR 0012, ADR 0027, ADR 0051, ADR 0052) to gate destructive and security-boundary edits before reconcilers apply them. Previously, whether a new or modified CRD spec field needed a migration gate lived only in prose (`spec.md` §3.8) and reviewer memory. Adding a field to `schemas/v1alpha1/*.cue` without deciding its migration behavior silently defaulted to auto-apply ("soft"), which can introduce unreviewed security-boundary expansions or data-loss paths.

Two fields that already existed in `schemas/v1alpha1/application.cue` — `expose.tls` and `needs.disk.class` — had no detector in `operator/operator-controllers/migration/src/strategy.rs`. Five additional security- or migration-sensitive fields are planned in future phases but do not yet exist in `v1alpha1`.

CUE `v0.17.1` ignores unknown field attributes such as `@mp(...)` during `cue export --out openapi` (so rendered CRDs are unaffected) while preserving them verbatim in `cue def ./schemas/v1alpha1`.

## Decision

We adopt a **deny-by-default `@mp(...)` schema attribute contract** on every field inside every `spec` block (and every `#Definition` reachable from a `spec`) in `schemas/v1alpha1/*.cue`, enforced by `crdgen check` (Assertion `R4-M3`).

### 1. Attribute grammar

Every field declaration (including container fields, nested struct fields, and map pattern constraints `[string]: T`) reachable from any CRD `spec:` in `schemas/v1alpha1/*.cue` MUST carry exactly one `@mp(...)` attribute using one of five modes:

| Attribute | Meaning | Required arguments |
| --- | --- | --- |
| `@mp(safe)` | Changing this field cannot cause data loss, downtime, or a security-boundary widening, or the field is an operator-written/immutable-by-envelope container whose inner fields carry their own `@mp(...)` policies. | none |
| `@mp(immutable)` | Changing this field is forbidden after creation (enforced by admission webhook and/or CEL immutability rule). | none |
| `@mp(soft)` or `@mp(soft, reason="...")` | Editing this field auto-applies without a `MigrationPlan`; a non-empty `reason` documents why gating is unnecessary (or why another layer enforces safety, e.g. expansion-only PVC sizing). | optional non-empty `reason` |
| `@mp(gated, trigger="<kebab\|...>", class="<class\|...>")` | Editing this field can trigger one or more named `MigrationPlan` triggers with the given change classification(s). | non-empty `trigger` (`\|`-separated kebab-case names) and `class` (`\|`-separated values from `{safe, requires-restart, data-migration, breaking, security-boundary}`) |
| `@mp(defer, reason="...")` | The owning CRD or field is not yet wired to a live controller or is declared solely to be rejected by the admission webhook. Must be reclassified when wired. | required non-empty `reason` |

Unknown modes, unknown keys, empty `reason`/`trigger`/`class` values, or invalid classification names fail `crdgen check`.

### 2. Machine enforcement (`crdgen check` Assertion `R4-M3`)

`operator/crdgen/src/mp_check.rs` runs `cue def ./schemas/v1alpha1` (honoring `CUE` / `CUE_BIN` before falling back to `PATH` and `nix run nixpkgs#cue --`) and asserts:

1. **100% coverage:** Every field in every CRD `spec` (both the 9 generated CRDs and the 5 schema-only CRDs in `schemas/v1alpha1/`) and every `#Definition` reachable from those specs carries a valid `@mp(...)` attribute. `status`, `metadata`, `apiVersion`, `kind`, and helper-only definitions (`#ClaimFieldsFor`, `#MkClaim`, `*Status`, `*Condition`, `#ExecutedStep`) are out of scope.
2. **Valid grammar & vocabulary:** Every `@mp(...)` conforms to the grammar in §1.
3. **Bidirectional trigger cross-check:**
   - Every trigger named in any `@mp(gated, trigger="...")` MUST exist as a production `trigger_type: "..."` in `operator/operator-controllers/migration/src/strategy.rs` (before `#[cfg(test)]`) or in the reasoned `NON_STRATEGY_TRIGGERS` list (currently only `platform-classification`, emitted by `operator/operator-controllers/platform-stack/src/reconcile.rs`).
   - Every production `trigger_type: "..."` in `strategy.rs` MUST be referenced by at least one `@mp(gated, trigger="...")` in `schemas/v1alpha1/*.cue`.

### 3. Existing fields closed now

- `Application.spec.*.expose.tls`: annotated `@mp(gated, trigger="expose-tls-downgrade", class="security-boundary")` with detector `expose-tls-downgrade` (`security-boundary`) added to `ApplicationMigrationStrategy::detect_all` (defense-in-depth alongside the admission webhook rule rejecting `tls: false` on public apps).
- `Application.spec.*.needs.disk.class`: annotated `@mp(gated, trigger="needs-disk-class-change", class="data-migration")` with detector `needs-disk-class-change` (`data-migration`) added to `ApplicationMigrationStrategy::detect_all`, matching owned disk claims via `operator_core::disk_identity_name` and normalizing absent `class` to `"local"`.

### 4. Binding pre-registration for future fields

The following five fields do not exist in `schemas/v1alpha1/*.cue` yet. Any PR introducing one of them MUST land with the pre-registered `@mp(...)` classification below and its matching `strategy.rs` detector:

| Future field | Required `@mp(...)` annotation | Notes |
| --- | --- | --- |
| `connects.egress.external` | `@mp(gated, trigger="egress-external-add\|egress-external-widen", class="security-boundary")` | Widens pod egress beyond cluster/platform policy. |
| `expose.rewrites` / `expose.paths` | `@mp(gated, trigger="public-path-change\|public-rewrite-add", class="requires-restart\|security-boundary")` | Changes public routing paths or header/path rewrites. |
| `confidential` | `@mp(gated, trigger="confidential-disable", class="security-boundary")` | Dropping confidential compute lowers workload isolation. |
| `egressIP.pool` | `@mp(gated, trigger="egress-ip-pool-change", class="security-boundary")` | Alters outbound identity / allow-listed source IP range. |
| `needs.*.version` (major) | `@mp(gated, trigger="major-version-upgrade", class="data-migration")` | Major stateful service upgrades require backup and migration plan. |

## Consequences

- **Positive:** Every schema change forces an explicit migration-policy decision at review and build time. Silent un-gated additions and dead/typoed trigger names are caught by `just crd-check`.
- **Positive:** Rendered OpenAPI v3 CRDs remain byte-identical because `cue export --out openapi` strips `@mp(...)`.
- **Negative:** Every new `spec` field (including schema-only or webhook-rejected fields) requires an `@mp(...)` tag; `crdgen check` parses `cue def` output, which depends on the pinned `cue v0.17.1` formatting.
- **Neutral:** `MigrationPlan` creation itself still belongs to the reconcilers; `@mp(...)` is a compile/CI-time contract, not a runtime interpreter.

## Alternatives considered

1. **Runtime attribute reader inside the operator:** Rejected — adds CUE runtime evaluation to the reconciliation hot path and duplicates logic already tested in `strategy.rs`.
2. **Separate YAML/TOML manifest mapping fields to triggers:** Rejected — splits policy from schema, inviting drift that `crdgen` would then need a second parser to reconcile. Putting `@mp(...)` directly on each CUE field keeps policy next to the field definition.
3. **Allowlisting unannotated fields:** Rejected — violates deny-by-default and reproduces the exact silent-omission failure mode this ADR closes.

## Risks

- **`cue def` format coupling:** A future CUE upgrade might change formatting of map constraints or block attributes. *Mitigation:* `cue` is flake-pinned (`v0.17.1`), and `mp_check.rs` has unit and mutation tests covering every supported syntax form.
- **Over-broad `safe` / `soft` tags in review:** A reviewer could stamp `@mp(safe)` without thinking. *Mitigation:* The attribute makes the claim explicit in the diff and auditable via `grep '@mp' schemas/v1alpha1/`.

## Owner

AppRafter platform maintainers (migration controller and CRD schema owners).

## Re-evaluation

Revisit when a new CRD controller wires one of the `@mp(defer, ...)` CRDs (`AccessGrant`, `ExternalSurface`, `Infrastructure`, `InfrastructureProviderPlugin`, `ServiceProviderPlugin`), or when any of the five pre-registered fields in §4 lands in `schemas/v1alpha1/`.

## References

- [ADR 0012: MigrationPlan as a first-class concept](./0012-migrationplan-as-first-class.md)
- [ADR 0027: MigrationPlan unification with scope discriminator](./0027-migrationplan-unification.md)
- [ADR 0047: CRD codegen from CUE](./0047-crd-codegen-from-cue.md)
- [ADR 0051: Application-scope destructive-change detection and gating](./0051-app-scope-migration.md)
- [ADR 0052: Application-migration security axis](./0052-migration-security-axis.md)
- `spec.md` §3.8
- `operator/crdgen/src/mp_check.rs`
- `operator/operator-controllers/migration/src/strategy.rs`
