# Changelog — platform-stack

> Operator-facing release notes for the AppRafter platform-stack
> umbrella chart. One entry per published version
> (`platform-stack/v<version>` tag). For source-tree-level changes
> tracked per AppRafter monorepo release, see
> `docs/changelog/history.md`.
>
> Format follows [Keep a Changelog] 1.1.0. Versioning follows
> semver: MAJOR for chart-shape / component-set incompatibilities,
> MINOR for additive component changes, PATCH for bug fixes and
> dependency bumps within the same chart shape.
>
> Each release also gets a `change` classification entry in
> `cue/compatibility.cue` consumed by `PlatformController` (Phase 2+)
> to gate automated upgrades. See [ADR
> 0028](../docs/adr/0028-platform-stack-distribution.md) for the
> distribution model.

## Unreleased

_Nothing pending. Note that this file has sections for 0.1.0,
0.2.56, 0.2.57, 0.2.82, 0.2.83, 0.2.84, 0.2.85 and 0.2.86 only — the versions between them were
never written up here. Their operator-facing notes live in
`cue/compatibility.cue` (read by `PlatformController`, and the
authoritative per-version record) and in
`docs/changelog/history.md`._

**Build-tooling notes (not part of any chart release):**

- The chart version is the **only** field a maintainer needs to
  bump: `platform-stack/cue/platform.cue` →
  `currentVersion: #Version & "<new>"`, then add the matching
  `compatibility.cue` entry. `tier_solo.cue` / `tier_team.cue` /
  the renderer / the workflow all derive from `currentVersion`
  via CUE references — no string-literal drift possible.
- The publish workflow is `workflow_dispatch` only; it **writes
  the `platform-stack/v<version>` tag itself** as the final step
  via `gh release create`. Tag pushes do NOT trigger it. This
  inverts the older "tag → publish" model so an accident tag
  push can't ship a half-baked chart.
- `cue vet -c ./platform-stack/cue/...` enforces
  `compatibility: (currentVersion): #VersionRecord` — i.e. the
  current version MUST have a compatibility entry, caught at
  edit time before any CI runs.

## 0.2.86 — operator v0.2.58 MigrationPlan status materialization and compatibility-driven details

Classification **`safe`**. Operator + admission-webhook charts
`v0.2.57` → `v0.2.58`. `argocd-cue-cmp` stays at `v0.1.30` and
`#BackupValues.image` stays at `v0.2.82`.

**What this release does.**

- `operator` + `admission-webhook` (`v0.2.58`):
  - `MigrationController` materializes an unset `status.phase` to
    `"pending-approval"` on first reconcile.
  - Admission webhook permits external non-admin approval transitions
    from an unset phase (`"" -> "approved"`).
  - `PlatformController` populates platform `MigrationPlan`
    `spec.changes[]`, `spec.plan[]`, `spec.risks.classifications`, and
    `spec.risks.requiresFullBackup` from `compatibility.yaml` (operator
    versions, upgrade notes, references, and intermediate hops).

## 0.2.85 — CNPG 0.29.0, dragonfly-operator v1.6.1 with 6379 ingress policy, and operator v0.2.57

Classification **`requires-restart`**. Operator + admission-webhook charts
`v0.2.56` → `v0.2.57`. `#BackupValues.image` `v0.2.81` → `v0.2.82`.
`argocd-cue-cmp` stays at `v0.1.30`.

**What this release does.**

- `cloudnative-pg` (`0.28.2` → `0.29.0`, operator `1.29.1` → `1.30.0`):
  - Keeps the Postgres operand image pinned in code at
    `ghcr.io/cloudnative-pg/postgresql:18.3-system-trixie`
    (`CNPG_OPERAND_IMAGE`, ADR 0066 §4.2).
  - Enables `config.data.ENABLE_INSTANCE_MANAGER_INPLACE_UPDATES="true"`
    so operator upgrades swap the instance manager in place where
    supported; still conservatively classified `requires-restart` in
    case a single-instance Postgres pod falls back to a one-time restart.
- `dragonfly-operator` (`v1.5.0` → `v1.6.1`):
  - Closes cross-namespace port `9999` (`--admin_nopass`) label exposure
    by scoping the operator-created NetworkPolicy for port `9999`
    strictly to the operator namespace.
  - Adds platform-owned
    `dragonfly-system/apprafter-dragonfly-client-ingress`
    (`NetworkPolicy`, sync-wave `-10`, TCP `6379` from
    `namespaceSelector: {}`) so cross-namespace apps and the provisioner
    keep reaching Redis clients without opening port `9999`. Ensures
    `dragonfly-system` is created at sync-wave `-30` via `_namespaces`.
- `operator` + `admission-webhook` (`v0.2.57`):
  - Per-environment `Application` overrides now deep-merge
    `spec.*.needs` per entry (2.16i): scalar subfields inherit omitted
    fields and `selector` map-merges; arrays match by `name` preserving
    untouched base entries; `disk` matches by derived identity name;
    `jetstream` inherits omitted `streams`/`consume` and merges entries
    by `name` or `(from, stream, durable)`.
  - Admission webhook refuses scalar overrides that silently rename a
    base claim, and `ApplicationMigrationStrategy` gates non-`ref`
    `needs.*.selector` changes as `needs-selector-change`
    (`data-migration`).
- `apprafter-backup` (`v0.2.82`): pins the ADR 0053 `BestEffort`
  helper-pod regression guard release.

## 0.2.84 — stream-scoped JetStream Consumer CR naming and safe legacy retirement

Classification **`safe`**. Operator + admission-webhook charts
`v0.2.55` → `v0.2.56`. `argocd-cue-cmp` stays at `v0.1.30` and
`#BackupValues.image` stays at `v0.2.81`. No CRD, RBAC, or chart-value
shape changes.

**What this release does.**

- `operator` (`v0.2.56`):
  - Scopes NACK `Consumer` CR names by
    `(ns, consumer_app, owner_app, stream, durable)` with an 8-hex
    SHA-256 suffix (`<= 253` chars), fixing the `{ns}-{app}-{durable}`
    collision when one application reuses a `durable` name across
    multiple streams (which surfaced as `ObservedGenerationLag` /
    `AwaitingStreamCreation` on `0.2.83`).
  - Safely retires `apprafter.io/managed-by=apprafter` legacy
    `{ns}-{app}-{durable}` `Consumer` CRs in two passes once all
    stream-scoped replacements are Ready: sets `spec.preventDelete: true`,
    waits for NACK `status.observedGeneration >= metadata.generation`,
    and only then deletes the legacy CR — keeping claims Ready and
    preserving live NATS consumer cursors.
  - Updates `delete_nats_declared_objects`, `RetainedClaim` snapshots
    (`cr:<name>`), and GC to clean up both stream-scoped and legacy
    `Consumer` CRs.
- `admission-webhook` (`v0.2.56`): rejects exact duplicate
  `(from, stream, durable)` entries within one `Application` (including
  omitted `from` vs explicit `from: <app>`), while continuing to allow
  reusing a `durable` across different streams or owners.

**What an upgrading cluster sees.** `apprafter-operator` and
`admission-webhook` restart once onto `v0.2.56`. Affected JetStream
claims converge to stream-scoped `Consumer` CRs, retire legacy CRs
safely with `preventDelete: true`, and return to `Ready` without cursor
loss. No CRD, RBAC, application, Postgres, Dragonfly, or NATS pod
restarts. From `0.2.83` the upgrade is classified `safe` and applies
automatically without approval.

## 0.2.83 — stabilization: webhook TLS hot-reload, controller spin-loop & health fixes, Argo CD approvals, JetStream updates, cue-cmp v0.1.30, backup-runner v0.2.81

Classification **`safe`**. Operator + admission-webhook charts
`v0.2.54` → `v0.2.55`; `argocd-cue-cmp` `v0.1.29` → `v0.1.30`;
`#BackupValues.image` `v0.2.77` → `v0.2.81`. Adds a narrow
`-nats-reclaim` `Role`/`RoleBinding` in `nats-system` (`pods/nats-0`
`delete` only). No CRD or chart-value shape changes.

**What this release does.**

- `operator` + `admission-webhook` (`v0.2.55`):
  - Adds periodic TLS PEM hot-reload (`TlsReloader`, 60 s polling,
    fail-closed on partial or mismatched writes) so cert-manager 90-day
    certificate rotations take effect in-process without pod restarts.
  - Rejects inert `expose.tls` on non-public scopes and blocks
    Git/sync-controller writes of protected approval annotations.
  - Eliminates reconcile spin loops across `SourceCredential`,
    `Application`, `ResourceClaimScheduler`, and `Migration`, adds
    exponential backoff on stalled `MigrationPlan` progress, and
    exposes per-object spin-rate metrics/warnings.
  - Subscribes the `Application` controller to owned Deployments and
    tracks pod readiness/waiting/OOM states (`Progressing`/`Degraded`
    plus problem ledger), surfaces `status.pendingMigration`, and
    short-circuits `MigrationPlan` detection when the raw spec matches
    `status.lastAppliedSpec`.
  - Surfaces `ReconcileTimedOut` Warning Events from `SourceCredential`,
    `MigrationPlan`, and `RetainedClaim`, and `ConsumerRoleNotDropped`
    from `SharedDatabase`.
  - Reconciles declarative `spec.jetstream` updates on already-Ready
    JetStream `ResourceClaim`s via `status.observedGeneration`, and
    automatically recovers from the upstream `nats-server` SIGHUP
    removed-account `max_mem` leak
    ([#5459](https://github.com/nats-io/nats-server/issues/5459)) via
    a rate-limited single-shot `pod/nats-0` restart backed by an
    additive narrow `-nats-reclaim` `Role`/`RoleBinding` in
    `nats-system` (`pods/nats-0` `delete` only).
- `argocd-cue-cmp` (`v0.1.30`): extends intra-bundle duplicate
  `(kind, namespace, name)` checks to `SharedDatabase` and
  `SharedVolume`, and rejects Git-authored approval annotations
  (`apprafter.io/approve-migration`, `apprafter.io/migration-action`).
- `platform-stack` Argo CD component (`component_argocd.cue`): adds
  the `Approve Migration` resource action on `Application`,
  annotation-backed actions on `MigrationPlan`, and updated
  `Application` health Lua.
- `apprafter-backup` (`v0.2.81`): fixes
  `cli/apprafter-backup/Dockerfile` to copy `schemas/v1alpha1/` for
  `cli-core`'s `workspace_schemas!` embed, explicitly unlocks
  `StoreLock` on drop, and splits `KubeRestoreExec` out of `KubeExec`
  to remove the unused kube-rs stdin path.

**What an upgrading cluster sees.** `apprafter-operator`,
`admission-webhook`, and `argocd-repo-server` (cue-cmp sidecar) restart
once; the additive `-nats-reclaim` `Role`/`RoleBinding` is created in
`nats-system`; `argocd-cm` updates resource actions and health Lua;
scheduled backup CronJobs pick up `apprafter-backup:v0.2.81` on their
next run. No application, Postgres, Dragonfly, or NATS pod restarts
and no CRD moves. From `0.2.82` the upgrade is classified `safe` and
applies automatically without approval.

## 0.2.82 — component status discovery and dependency security rebuild

Classification **`safe`**. Operator + admission-webhook charts
v0.2.53 → v0.2.54. Paired with CLI v0.2.80 (required for `apprafter
platform status` to display `status.components` and preserve overrides on
unfreeze). The cue-cmp (`v0.1.29`) and backup-runner (`v0.2.77`) pins do
not move.

**What this release does.** `PlatformController` now populates
`PlatformStack.status.components` from Argo CD component Applications and
preserves sibling `spec.overrides.<component>` fields when unfreezing a pin.
The operator and admission webhook are also rebuilt with `rustls 0.23.46`
(RUSTSEC-2026-0346, -0347, -0348, -0349), `rustls-webpki 0.103.16`, and
dependency security/bugfix patches (`ctutils`, `form_urlencoded`,
`kube* 4.2.1`, `pin-project-lite`, `serde*`, `serde_json`, `tokio`). No CRD,
RBAC, template, or chart-value shape changes.

**Which advisories apply.** RUSTSEC-2026-0349 does: the operator's
TLS clients keep rustls' default session store, which recorded the
key-exchange group a server picked before that server was
authenticated. At worst a later connection loses its post-quantum
key exchange, and only to a server that accepts a classical key
share instead of asking for its preferred group. RUSTSEC-2026-0346
needs a custom client session store and RUSTSEC-2026-0347 needs
Encrypted Client Hello; neither is used. RUSTSEC-2026-0348 needs
rustls' `brotli` feature, which is not enabled.

**What an upgrading cluster sees.** The operator and the admission
webhook restart once. No application, Postgres, Dragonfly or NATS
pod restarts and no CRD moves. From 0.2.81 the upgrade applies
without approval; from 0.2.80 or older it still waits for approval,
because 0.2.81 on the way is `requires-restart`.

## 0.2.57 — shared backends can now shrink (2026-08-21)

Classification **`requires-restart`**. Operator +
admission-webhook charts v0.2.42 → v0.2.43; the operator image
carries new code. No CLI and no cue-cmp release.

**What this release does.** A shared backend that the platform
created lazily is now **deleted once nothing references it**.
Until now nothing anywhere deleted a `Cluster` or a `Dragonfly`:
[ADR 0042](../docs/adr/0042-needs-redis-dragonfly.md) §1 promised
a lazy pool, and lazy-create was built while lazy-*release* was
not — so an instance that had served a claim and no longer served
any kept its full Guaranteed reservation for the lifetime of the
cluster. That is **320Mi** per Dragonfly pool instance and
**256Mi** per shared CNPG cluster, and it was a material part of
the Tier-1 node saturation `0.2.56` documents. On the redis e2e
walk, node allocated memory requests fell **570Mi (2496 →
1926)** across a reap.

**Your volumes are not deleted, ever.** Before deleting the
shared CNPG `Cluster`, the operator strips that Cluster's
`controller` ownerReference off the instance
`PersistentVolumeClaim`, verifies the strip, and only then
deletes. Without that step the delete cascades and the database
is destroyed by the apiserver's garbage collector — measured, not
inferred (ADR 0042 §9.2). With it, the PVC stays `Bound` and the
next provision re-adopts the **same PV** by name with its data
intact; the pg walk asserts exactly that, down to the marker row
still reading `42`. Preservation is unconditional rather than
gated on a safety check, because at the moment of the delete a
truncated LIST lies identically about live claims and retained
ones — the reaper cannot tell a correct reap from an incorrect
one, so it protects both the same way.

**Expect `kubectl get pvc` to show volumes with no owning
cluster.** That is the design, not a leak. Reclaiming the disk
of a backend you are finished with is a deliberate operator
action, not something a sweeper does on your behalf.

**Reclaim latency is asymmetric, by design.** A `RetainedClaim`
snapshot vetoes the reap, so the shared CNPG cluster and a
*persistent* Dragonfly instance come back only after every
claim's 7-day retention grace has elapsed. An *ephemeral*
Dragonfly instance — whose data does not outlive its claim — is
exempt from that veto and is reclaimed roughly one **dwell**
after its last application is deleted. The dwell is 10 minutes;
`APPRAFTER_REAP_DWELL_SECS` on the operator Deployment overrides
it for testing, and production runs unset.

**Nothing of yours is a candidate.** Every delete requires two
independent gates: the instance must be named by platform
configuration **and** carry the
`apprafter.io/managed-by: apprafter` label the provisioner now
stamps. A `Cluster` or `Dragonfly` you created yourself in those
namespaces satisfies neither, and an instance created before the
stamp existed is simply skipped until the platform's next apply
stamps it.

## 0.2.56 — resource governance corrected (2026-08-21)

Reclaims **256Mi of memory and 100m of CPU** in platform requests
on a single-replica (solo) tier, and repairs a defect that made
vertical autoscaling recommend a constant instead of a
measurement. Found on a live ~4GB Tier-1 node that had booked
1952Mi of its 1959Mi allocatable memory in requests, with
Postgres `Pending` for four days and no running instance;
platform infrastructure held 86.9% of those requests, user
application code 13.1%.

**The load-bearing item — VPA's own recommendation floors.** All
five `VerticalPodAutoscaler` objects on that cluster reported an
*identical* `250Mi / 25m` target, across workloads whose real
working sets ranged from 6Mi to 82Mi. That constant is upstream's
own minimum-recommendation floor:
`--pod-recommendation-min-memory-mb` defaults to **250** and
`--pod-recommendation-min-cpu-millicores` to **25** (VPA 1.7.1,
`pkg/recommender/config/config.go`), and neither was ever set.
Upstream applies those floors **first** and clamps into
`[minAllowed, maxAllowed]` **afterwards** — so with
`32 < 250 < 512`, the `minAllowed: 32Mi` the operator renders on
every app VPA could not bind under any input. (`maxAllowed: 512Mi`
is a different case: it still binds whenever a recommendation
exceeds it, and simply never did here because every
recommendation sat at the floor.) Both floors are now pinned on
the recommender: memory to the 32Mi application seed, CPU at the
value it already defaults to. Full account, including the
coupling this creates, in
[ADR 0054](../docs/adr/0054-vpa-vertical-autoscaling.md).

**0.2.55 is yanked.** Its one-string feature-gate fix is correct,
but it started vertical autoscaling for the first time on every
cluster carrying it. With the shipped default `mode: full` and
these floors unset, every managed pod would have been admitted at
250Mi instead of the 32Mi seed. A VPA targets a *Deployment* and
every pod of that Deployment is admitted at the recommendation, so
the five objects above cover five Deployments totalling **eight
pods** (three of the five applications run two replicas):
`8 × (250 − 32)` = +1744Mi on a node with 7Mi free. At a 250Mi
floor the admissible application count on this tier is zero.

Reclaims, each against a measured live footprint:

- **VPA recommender `replicas` 2 → 1** — 64Mi + 50m. Upstream
  defaults all three VPA components to 2; the admission
  controller and updater were already pinned and the recommender
  was missed. Live 19Mi (leader) and 8Mi (standby).
- **sealed-secrets 64Mi → 32Mi** — the 2.16d baseline measured
  22Mi and chose 32Mi; 64Mi shipped by mistake. Live 14Mi.
- **dragonfly kube-rbac-proxy 64Mi → 16Mi** — the upstream
  default, never pinned here. Live 9Mi, and that is a
  zero-traffic figure: nothing scrapes the endpoint it guards
  today. It stays enabled; re-measure if `serviceMonitor` is ever
  turned on.
- **apprafter-operator 128Mi → 64Mi** — 2.16d measured 12Mi and
  live is 15Mi, but **64Mi is deliberate headroom for reconcile
  storms, not a measurement**, and it deviates upward from ADR
  0053's "request ≈ measured RSS × 0.8" rule on purpose. Kubelet
  ranks evictions by usage above request, and this is a
  single-replica control plane.
- **admission-webhook 64Mi → 16Mi** — 2.16d measured 1Mi; live
  falls below `kubectl top`'s 5Mi reporting cutoff.
- **cilium `cni.resources` pinned** — the remaining 50m of CPU. A
  pod's CPU request is `max(sum of containers, max of init
  containers)`, and `install-cni-binaries` inherited the chart
  default of 100m, which shadowed the 50m pinned for the agent.
  Effective pod request goes 100m → 50m; memory was unaffected.

Also in this release:

- **The three VPA PodDisruptionBudgets are disabled.** Upstream
  ships all three `enabled: true` with `minAvailable: 1`, which
  against our pinned `replicas: 1` can never be satisfied —
  `kubectl drain` blocks forever on the node holding the only
  copy. This is valid **only at one replica**: raising any of the
  three above `replicas: 1` must re-enable that component's PDB
  in the same edit.
- **`limits.cpu` removed** from apprafter-operator (500m),
  admission-webhook (200m) and the dragonfly kube-rbac-proxy
  (500m, via a Helm null-override), per ADR 0053 §1 — platform
  components get a modest CPU request and no CPU limit. Memory
  limits are unchanged.
- **The admission-webhook chart pin is corrected v0.2.38 →
  v0.2.42.** It sat four versions behind the shipped chart tree
  through an oversight repeated across three releases. The
  intervening versions were functionally identical republishes,
  so this carries no unreviewed behaviour change — but the
  webhook image on an existing cluster does roll v0.2.38 →
  v0.2.42 on upgrade.

**Upgrade hazard on an already-saturated node.** The VPA chart's
cert-generation Job is a Helm `pre-upgrade` hook (PreSync for
Argo CD) requesting 16Mi, and a hook that cannot schedule means
the sync phase never runs — so the cluster that most needs this
fix is the one that can fail to install it. If the `vpa`
Application hangs with a `Pending` `...admission-certgen-...`
pod, free a little allocatable first
(`apprafter platform autoscale set off`, then reclaim any
orphaned backend) and the sync proceeds.

**Expect application requests to move, and only upward.** This is
also the first release on which app-side right-sizing runs with a
floor that *binds*, and because the pinned floor (32Mi) equals the
seed (32Mi), a fleet that has never been corrected can move in one
direction only: up. It lands at once rather than gradually — the
floors apply at the recommender's output, so the existing
`VerticalPodAutoscalerCheckpoint` histograms already carry ~14 days
of real usage. How much depends on the fleet: with upstream's
default `--recommendation-margin-fraction` of 0.15, anything using
under ~28Mi stays at the 32Mi floor and does not move at all, while
an application measured at 82Mi targets ~94Mi (+62Mi). The 256Mi
reclaimed above is platform-side and real, but the application side
may take a bite out of it — a larger one on a fleet of heavier
applications. Budget for that before upgrading a node that is
already tight. And note that an upward resize the node cannot
satisfy is deferred and retried **silently**: nothing reads
`Deployment.status`, so the application still renders Healthy — the
same shape as the four-day `Pending` Postgres that started this
investigation.

**Change class:** `requires-restart`, **correcting the `safe`
that 0.2.55 shipped**. A cluster-wide mutating admission webhook
on pod CREATE plus an updater that mutates live pods is not a
`safe` auto-sync, and this is the release in which that machinery
first runs with usable floors.

**Operator-version pin:** v0.2.42.

## 0.1.0 (planned — first published chart release)

First published platform-stack version. Minor tracks the
AppRafter monorepo **phase** (Phase 1.5 → chart 0.1.x; chart
MINOR will bump to 0.2.0 alongside the `v0.2.0-services`
milestone when Phase 2 services land). Chart patch versions
are independent of the monorepo's `v0.1.x` patch stream.

Bundles the v0.1.x
cluster-bootstrap component set unchanged, sourced via Argo CD
instead of direct `helm upgrade --install`:

- Cilium 1.16.5 — CNI + kube-proxy replacement.
- cert-manager v1.16.2 — controllers + self-signed
  `ClusterIssuer`.
- Argo CD 7.7.7 — single-replica controllers, Dex off.
- apprafter-operator v0.1.91 — Application reconciler.
- apprafter-admission-webhook v0.1.91 — Application
  validation.
- network-policies — default-deny on `default` namespace, DNS
  allowance, Argo CD egress allowance.
- backstage — declared, default OFF in tier-1 overlay
  (requires `values.backstage.domain`).
- argocd-cue-cmp — declared, default OFF (sidecar wiring
  lands in 1.69).

**Change class:** `safe`. Operators upgrading from v0.1.x
in-tree bootstrap see identical component versions; only the
delivery path changes.

**Operator-version pin:** v0.1.91.

[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
