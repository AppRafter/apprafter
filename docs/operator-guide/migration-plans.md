---
description: "What the platform treats as a destructive change, how to see a pending plan, and how to approve or reject one."
---

# Migration plans

Some changes — to a user application, to a `SourceCredential`, or to the
platform stack itself — are held for approval instead of being applied. The
previous version keeps running until you act.

Why the gate exists and why the three scopes behave differently is
[How the approval gate works](../how-it-works/the-approval-gate.md). The
developer-facing half — the nineteen manifest edits that hold, written as edits
rather than as trigger names — is
[When a change needs approval](../dev-guide/when-a-change-needs-approval.md).

## What counts as destructive

The `MigrationController` classifies changes into five risk levels,
ordered by severity — the number is the `severity` each entry in the
plan's `spec.changes[]` carries beside its `classification`:

| Classification      | Sev | Examples                                                   |
| ------------------- | --- | ---------------------------------------------------------- |
| `safe`              | 0   | Env-var literal edits, replica count changes, label updates. |
| `requires-restart`  | 1   | Losing a public hostname, scale-to-zero, major Argo CD bump. |
| `breaking`          | 2   | Kubernetes minor upgrade, Cilium major version change, narrowing a `SourceCredential`. |
| `data-migration`    | 3   | Storage-class change, `needs.pg` removal.                  |
| `security-boundary` | 4   | Anything that changes **what gets pulled or who can reach it**: an image *repository* move, publishing a new public hostname, going public, wiring in a new `secret:` reference. |

Only `requires-restart` and above create a `MigrationPlan`. Safe
changes are applied immediately.

`security-boundary` is the class to know: it is the most severe, it
outranks a co-occurring `data-migration` for the plan's headline, and
several of the edits that carry it *look* additive. A plan whose
`spec.changes[]` holds more than one candidate lists them all, so a
severe op cannot ride along behind a benign-looking primary.

Platform-stack specific triggers (applied when diffing a
`PlatformStack` upgrade):

- Any diff classified as `requires-restart`, `data-migration`, or
  `breaking` in the chart's compatibility metadata. Those four (with
  `safe`) are the whole vocabulary on that side — the chart's
  `#ChangeClass` has no `security-boundary`, which is an
  application- and credential-scope class only.

### Application triggers

For an application edit, the diff is taken between the last applied
spec and the new spec, each evaluated under its own environment, so a
change in one environment gates only that environment's deployment.
Nineteen edits gate. Read the `security-boundary` half twice: several
of them are things people think of as additions.

| The edit | Trigger | Class |
| --- | --- | --- |
| Removing a `needs.*` dependency — the backing claim and its data are garbage-collected | `needs-removal` | `data-migration` |
| Changing a non-`ref` `needs.*.selector` — re-targeting a claim onto another provider can move or strand its data | `needs-selector-change` | `data-migration` |
| `expose.network` `public` → non-public (`internal` / `vpn`) — external reachability withdrawn | `network-visibility-change` | `requires-restart` |
| A publicly-routed app **loses** a hostname (removed, or swapped for another) | `domain-change` | `requires-restart` |
| `replicas` N → 0 — a deliberate outage | `scale-to-zero` | `requires-restart` |
| Removing an env key whose value is a reference (`claim.…` or `secret:"name/key"`) | `env-ref-removal` | `requires-restart` |
| `expose.network` non-public → **`public`** — the app is now on the public Gateway | `network-visibility-escalation` | `security-boundary` |
| A public app **gains** a hostname — including its first, and including a second one beside an existing one | `public-hostname-add` | `security-boundary` |
| A public app's `expose.port` changes — the public route now targets something else | `public-port-retarget` | `security-boundary` |
| The image **repository** changes (the path, not the tag) — a different pull source | `image-path-change` | `security-boundary` |
| `imagePolicy.resolve` `off` → anything else on a tag-referenced image — a pinned reference goes back to floating | `image-policy-relaxation` | `security-boundary` |
| An env key becomes a `secret:"name/key"` reference — from absent, from a literal, or from a `claim.…` reference | `env-secret-ref-add` | `security-boundary` |
| An env key stops being a reference and becomes a literal | `env-ref-downgrade` | `security-boundary` |
| An env key's `secret:` reference is re-pointed at a different secret | `env-secret-ref-retarget` | `security-boundary` |
| A `needs.jetstream.consume` entry is added that names **another** application — the two now share that stream | `jetstream-consume-add` | `security-boundary` |
| `needs.jetstream.dynamicStreams` goes from off (or absent) to **on** — the app can then read every stream in its namespace and drain every work queue in it | `jetstream-dynamic-streams-enable` | `security-boundary` |
| A declared stream gains a subject outside the application's own prefix, or `allowPurge` is set on a stream that already carries one | `jetstream-foreign-subject` | `security-boundary` |
| Adding a `needs.<type>.ref` binding to a `SharedDatabase` — the app gains access to shared data in the namespace | `shared-database-bind` | `security-boundary` |
| Widening an existing `needs.<type>.ref` binding from `access: "ro"` to `"rw"` — write access granted on a shared database | `shared-database-access-widen` | `security-boundary` |

A hostname swap `{a}` → `{b}` on a public app fires **two** — `a` was
lost (`domain-change`) and `b` was gained (`public-hostname-add`) —
and the plan's headline is the more severe of the two.

Approving a `needs-removal` puts the backing claim on the same seven-day
retention path `apprafter app remove` uses. The order is deliberate: the
new spec is applied first, then the claim this application no longer
declares is deleted, and the provisioner's finalizer writes a
`RetainedClaim` snapshot on the way out — so the clock starts at approval,
not at the edit. Nothing is deleted while the plan is still pending.

These edits do **not** gate — they auto-apply, and the soft-destructive
ones emit a `SoftDestructiveChange` Kubernetes Event you can see with
`kubectl get events`:

- Adding a `needs`, or an env var that is a **literal** or a
  `claim.…` reference. (An added `secret:` reference gates — the row
  above. So does a first `needs.jetstream` that already carries
  `dynamicStreams: true`, a foreign `consume` or a foreign subject: the
  three jetstream rows above are about the capability, not about when it
  arrived, and absent counts as off.)
- Any hostname or port edit on a **non-public** app: nothing is routed,
  so nothing changes externally.
- Scaling from zero (0 → N) or down to a non-zero count.
- Removing an env *literal* (a plain string, not a reference).
- Changing only the image **tag** on the same repository — the operator
  resolves the tag to a digest and rolls it out automatically.
- Turning `imagePolicy.resolve` **off** (pinning the tag verbatim) —
  that is hardening, not relaxation.
- Changing `needs.*.size` — storage is expansion-only, so a shrink is
  rejected at the provisioner layer.
- Shared-database non-gated edits: re-deploying an already-bound
  application, narrowing `needs.<type>.ref` access from `rw` to `ro`,
  and deploying a brand-new application whose first version already
  declares `needs.<type>.ref`.

### SourceCredential triggers

**Narrowing a `SourceCredential` is gated, and it pauses derivation.**
Removing a covered `repoPrefix` or registry `host` — including dropping
a whole `git` or `registry` half — raises a `coverage-removal` trigger
classified `breaking`, and the controller creates a plan **before**
either derivation half runs.

While it is pending, the credential reports
`status.phase: AwaitingMigrationApproval` with `Ready=False` /
`MigrationPending=True` (both messages name the plan), and the
previously derived, **wider** Secrets are deliberately left in place —
so in-flight applications keep cloning and pulling. Nothing is derived
from the narrowed spec until you act:

```sh
apprafter migration list                     # the plan, in the credential's namespace
apprafter migration approve <plan-name>      # derive with the narrowed coverage
```

Re-widening the spec also clears it: the stale plan is garbage-collected
and derivation proceeds. There is no reject — see below.

Adding coverage, creating a credential, and rotating the material
(`apprafter repo creds rotate`, which replaces the sealed material and
leaves the spec untouched) are **not** destructive and do not gate.

## Acting on a plan

Three commands, and which of them you may use depends on the plan's scope: a
platform-scope plan can be rejected, and the other two scopes are undone by
changing what produced them rather than by overriding it from the side.

### CLI surface

```sh
# List MigrationPlans across ALL namespaces, with namespace, name,
# scope, classification, phase, and change summary. Platform-scope plans
# live in apprafter-system; application-scope plans live in the
# application's own namespace; sourcecredential-scope plans live in
# the credential's namespace.
apprafter migration list

# Inspect full details of one plan: scope target, trigger, risk flags,
# every entry in spec.changes[], and execution steps (`--json` for raw JSON).
apprafter migration show <plan-name>

# Approve a plan. The namespace is resolved automatically from the
# listing (pass -n <namespace> to disambiguate). MigrationController
# transitions it through executing → completed.
apprafter migration approve <plan-name>

# Reject a plan (platform scope only). Reverts spec.pin to the
# previous value. Application- and sourcecredential-scope plans have
# no reject — revert the change in Git, or re-widen the credential.
apprafter migration reject <plan-name>
```

??? note "Reading and approving a plan without the CLI"

    The status-subresource patch is the authoritative approval — the CLI
    and the Argo CD button both perform it — so this is a genuine
    break-glass path rather than a second, weaker one. It is here for
    when the CLI is unavailable, not as an everyday alternative:

    **`--subresource=status` is not optional.** The CRD declares the
    status subresource, so without the flag the API server drops the
    `status` stanza, `kubectl` prints `patched` and exits 0, and the plan
    does not move. Silent, on the one path you reach for when nothing
    else works.

    **This needs a cluster-admin kubeconfig.** A non-admin holding
    `patch migrationplans/status` is admitted only for a
    `pending-approval → approved` transition, and a freshly created plan
    has no status at all until something writes one — so the first write
    is the one a non-admin cannot make. There is no dedicated approver
    role yet.
    approving by hand skips nothing, but it also records nothing about
    who approved beyond the Kubernetes audit log.

    Use the plan's own namespace — `apprafter-system` for platform and
    sourcecredential scope, the application's namespace for application
    scope:

    ```sh
    kubectl get migrationplans -A
    kubectl describe migrationplan <plan-name> -n <namespace>

    kubectl patch migrationplan <plan-name> -n <namespace> \
        --subresource=status --type=merge -p '{"status":{"phase":"approved"}}'
    ```

## Approval authority (write ≠ approve)

Write access to Git manifests alone can **never** approve a `MigrationPlan` or
bypass the gate by forging status fields. Two separate boundaries enforce this:

1. **RBAC scoping.** Only the operator's own `ClusterRole` (bound exclusively to
   the `apprafter-operator` ServiceAccount) grants write verbs on
   `applications/status` and `migrationplans/status`. Scoped CLI roles such as
   `credential-author` hold no status-write verbs on either resource, and CI
   enforces this invariant on every pull request.
2. **Admission webhook identity checks.** Server-Side Apply field managers are
   caller-supplied metadata, not authentication tokens. The admission webhook
   therefore validates the Kubernetes-authenticated `request.userInfo.username`:
   - **`Application/status`** (`status.lastAppliedSpec`, the diff baseline):
     writable **only** by the `apprafter-operator` ServiceAccount. Any other
     writer is rejected, preventing a caller from zeroing `lastAppliedSpec` to
     disarm destructive-change detection.
   - **`MigrationPlan/status`**: the `apprafter-operator` ServiceAccount (and
     cluster-admin break-glass) may update controller-owned fields (`phase`,
     `executedSteps`, `approvedAt`, `approvedBy`, `rejectedAt`). Any other
     subject holding `patch migrationplans/status` may perform **only** the
     single-field transition `status.phase: pending-approval → approved`; edits
     to any other status field (including forging `approvedBy` or skipping
     phases) are rejected.
   - **Approval annotations** (`apprafter.io/approve-migration`,
     `apprafter.io/migration-action`): writable only by `argocd-server` (UI
     resource actions), the operator ServiceAccount, or cluster-admin — never by
     `argocd-application-controller` during GitOps sync.

A named non-admin approver role (`apprafter:migration-approver`) and
controller-stamped `status.approvedBy`/`approvedAt` caller attribution remain
scoped to the managed track (`spec.md` §3.8).

## Approval surfaces — today and later

Two approval surfaces ship today:

- **CLI** — `apprafter migration list/show/approve/reject` and direct
  `kubectl` access to the `MigrationPlan` CR.
- **Argo CD UI** — Lua resource actions on both `Application` ("Approve
  Migration" when `status.phase == AwaitingMigrationApproval`) and
  `MigrationPlan` ("Approve", plus "Reject" on `platform`-scope plans),
  paired with a Degraded health signal showing the plan name and risk
  classifications. Under the hood, UI actions write a protected
  annotation (`apprafter.io/approve-migration` or
  `apprafter.io/migration-action`) that only `argocd-server`, the
  operator, or a cluster-admin can set; `cue-cmp` refuses those
  annotations in Git manifests and the admission webhook rejects them from
  GitOps sync controllers.

Later approval surface (not yet shipped):

- **Backstage** — a MigrationPlan queue view across both scopes with
  approve buttons, surfacing the risk breakdown, estimated downtime,
  and data-volume information from the plan. Follows in the post-launch
  portal bundle.

## Where to look next

- [How the approval gate works](../how-it-works/the-approval-gate.md) — the
  scopes, why only one can be rejected, where a plan lives, and its lifecycle.
- [When a change needs approval](../dev-guide/when-a-change-needs-approval.md) —
  the developer's view of the same gate.
- [Platform management](./platform-management.md) — upgrade strategy, and the
  conditions under which a destructive platform diff is created.
