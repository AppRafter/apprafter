---
description: "Every user-facing feature, its status, and the phase it lands in."
# No exemptions, and that is the rule rather than luck: an unbuilt row
# names the CAPABILITY, never the command or the schema key that would
# deliver it. A reader cannot run a command that does not exist, and a
# `needs` type no provider ships is a claim a manifest cannot make. Both
# exemptions this page used to carry were retired by applying that rule
# to the rows that needed them.
---

# Feature status

What AppRafter can do today, what is being built, and which phase each thing lands in.

**Delivery:** `☐` not started · `🚧` partially landed · `✅` delivered **and** verified — a passing
live walk or end-to-end run, not merely committed.

**Properties and policies:** `◆` in force today · `◇` not in force yet. These are architectural
guarantees and published commitments rather than features. They have no ship date, so their Phase
cell is empty: there is no release to subscribe to.

**Phase** links to the roadmap entry on the landing page, where you can subscribe to hear when that
phase ships. Two kinds of row are not links: those already shipped, and those marked `Post-launch` —
post-launch work is not a roadmap phase and has no subscribe control.

---

## Deploying an application

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Shipped | ✅ | Provision and run a cluster from one CLI (`init` → `apply` → `up` → `destroy`) | [Quickstart](operator-guide/quickstart.md) |
| Shipped | ✅ | One-command bootstrap: k3s, Cilium, Gateway API, cert-manager and Argo CD | [Quickstart](operator-guide/quickstart.md) |
| Shipped | ✅ | Deploy from a CUE `Application` manifest through GitOps, including tag→digest auto-deploy | [Writing Application.cue](dev-guide/application-cue.md) |
| Shipped | ✅ | Typed configuration with composition — CUE plus admission-webhook validation | [Writing Application.cue](dev-guide/application-cue.md) |
| Shipped | ✅ | One manifest serves several environments | [Per-environment deploy](how-it-works/per-environment-deploy.md) |
| Shipped | ✅ | Scaffold a starter manifest for an application (`apprafter app scaffold`) | [Developer quickstart](dev-guide/quickstart.md) |
| Shipped | ✅ | Roll back to the previously resolved image and hold there until released | [Rolling back a bad deploy](dev-guide/rollback.md) |
| Shipped | ✅ | Health checks declared in the manifest, with a readiness check by default on an exposed port | [Health checks](dev-guide/health-checks.md) |
| Shipped | 🚧 | Backstage developer portal — application status and a golden-path template | — |

> **Backstage is partial, and further from ready than "opt-in" suggests.** The portal's source and
> a golden-path template are in the repository, and the platform chart carries a component for it —
> but the component is off on the only shipped tier, no release publishes a portal image, the
> template is not registered in any catalogue the platform installs, and `apprafter open` reaches
> Argo CD only and says so. The portal work — the secret-encryption wizard and the approval plugin —
> is in the post-launch bundle.

---

## Data and storage

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Shipped | ✅ | On-demand Postgres (`needs.pg`) | [Postgres](operator-guide/postgres.md) |
| Shipped | ✅ | On-demand Redis-compatible cache (`needs.redis`) | [Redis](operator-guide/redis.md) |
| Shipped | ✅ | Message streams and durable consumers, declared in the manifest (`needs.jetstream`) | [JetStream](operator-guide/jetstream.md) |
| Shipped | ✅ | Redelivery, acknowledgement and retention tuned per stream and per consumer, with a dead-letter queue | — |
| Shipped | ✅ | One Postgres database or cache shared between applications, each consumer with its own credential | [Shared databases](operator-guide/shared-databases.md) |
| Shipped | ✅ | PostgreSQL extensions requested from the manifest, from a bounded list | [Shared databases](operator-guide/shared-databases.md) |
| Shipped | ✅ | On-demand block storage (`needs.disk`) | [Persistent disks](operator-guide/persistent-disk.md) |
| Shipped | ✅ | One volume shared between applications, with removal refused while it is referenced | [Shared volumes](operator-guide/shared-volumes.md) |
| Shipped | ✅ | Back up and restore a whole cluster, or export one dependency's data | [Back up a cluster](operator-guide/backup-restore.md) |
| Shipped | ✅ | Scheduled off-site backups to S3, opt-in | [Back up a cluster](operator-guide/backup-restore.md) |
| Shipped | ✅ | A backup schedule set from flags — the interval, the retention and the integrity check | [Backup maintenance](operator-guide/backup-maintenance.md) |
| Shipped | ✅ | A cache credential survives a restart of the cache | [Redis](operator-guide/redis.md) |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | An analytics store and object storage, declared the same way as the dependencies above | — |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | An event backbone for control-plane operations. A replayable audit log on top of it is exploratory, and available on request | — |

> A cache is ephemeral by declaration and stays out of a backup unless you mark it otherwise. What
> each command captures, and what it does not, is on the backup page.

> A JetStream account belongs to the **namespace**, and applications inside it are separated by
> subject permissions rather than by an account each — so the namespace is the trust boundary. An
> application whose subject prefix is already collected by a neighbour's declared stream is told so
> when it arrives; collecting a neighbour's subjects is a legitimate, approval-gated way to express
> fan-in, so this is a warning rather than a refusal and the application starts normally.
> A namespace's memory budget is reserved on the shared message server when its first application
> arrives, and the server has a fixed amount to give — roughly three JetStream namespaces fit on a
> Solo node today. The reservations are summed against that limit: a namespace that would not fit is
> refused and told so on its own dependency, naming the budget, while every namespace already on the
> server keeps running untouched. A larger per-tier budget is planned.
> A backup carries every stream an application owns — its messages and its consumers with their
> pending state — and a restore replays them. Streams the platform cannot attribute to a
> declaration stay out, as do snapshots taken before capture shipped, which say so when you
> inspect them.

> **A shared database is created as its own resource and deleted as its own resource.** Removing
> an application drops that application's own credential and nothing else; the data is never touched
> by a consumer's lifecycle. Deleting the database itself is refused while anything is bound, by the
> command and by the cluster both, and the refusal names the applications. A read-only consumer is
> read-only to the database server, not by agreement — its writes are refused by PostgreSQL.

> **One tuning field is refused rather than accepted:** a stream-level ceiling on unacknowledged
> messages. The message controller this platform ships never forwards it to the server, so accepting
> it would store a setting nothing reads. The same ceiling set on each consumer does reach the
> server and is the way to express it. Everything else in the tuning surface is confirmed on a
> running server, not merely accepted by a schema.

> An extension request is checked against the database server that is actually running, not against
> the allow list alone. Whether a given extension exists is a property of the image, and an
> application asking for one the image does not carry is told so on its own dependency, naming the
> extension, rather than waiting on a dependency that never becomes ready.

---

## Networking and domains

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Shipped | ✅ | A public URL over HTTPS on your own domain, generated from the manifest | [Connect a domain](operator-guide/connect-a-domain.md) |
| Shipped | ✅ | Egress policy derived from what an application declares it needs | [Egress policy](operator-guide/egress-policy.md) |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | Declarative external surface (`ExternalSurface`) | — |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | Automatic DNS records | — |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | Mutual TLS between your services | — |

> Two hardening defaults ship with the public path rather than as features of their own: a network
> policy is derived from each application's `needs`, and the node's HTTP ports can be restricted to
> your CDN's address ranges so the origin is not reachable around it.

---

## Secrets and credentials

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Shipped | ✅ | Encrypted secrets committed to Git, decrypted only in the cluster | [Secrets](operator-guide/secrets.md) |
| Shipped | ✅ | Reference a secret or a dependency's credential straight from `env` | [Writing Application.cue](dev-guide/application-cue.md) |
| Shipped | ✅ | Deploy from private repositories and registries with one credential | [Private repositories and registries](dev-guide/private-repos-and-registries.md) |
| Shipped | ✅ | See what is sealed and where, and retire one when it is no longer needed | [Secrets](operator-guide/secrets.md) |
| Post-launch | 🚧 | Lock a target store's secrets in an encrypted vault, so that an AI agent that oversteps cannot read or use them without you | [Protecting secrets from agents](operator-guide/protecting-secrets-from-agents.md) |
| Post-launch | ☐ | Defence in depth against a compromised cluster administrator | — |
| Post-launch | ☐ | End-to-end identity propagation, so an audit trail names the workload and not just the node | — |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | A managed secret store on multi-node clusters, in place of sealed secrets | — |

> **The store lock is `🚧`** until it has been walked through on every system. It is built and
> tested on Linux, macOS and Windows, and walked through end to end on Linux, in real terminals
> and desktop sessions and against a real cluster; on macOS and Windows, real terminals, sleep,
> the clipboard and the app's process protections have not yet been checked by hand.
>
> On Linux and macOS the CLI can protect a store with the account password on its enrolling
> computer; a separate lock password is the alternative. Both come with a recovery key.
> `apprafter lock slot list` shows which methods work here. The CLI can replace keys and
> resume an interrupted key change. These flows have been tested in isolated Linux terminals;
> the [OS checks with test accounts](adr/0069-store-lock-everyday-slots-and-key-rotation.md)
> do not qualify installed macOS or Windows builds. For a store with only an account-password
> slot and a recovery key, use the recovery key in Desktop.
>
> The lock protects secrets at rest. A program running as you may still use an unlocked
> window or read a kubeconfig while it is in use. The SSH key that fetches kubeconfigs
> stays outside the lock. The guide explains these limits and how to run an agent under a
> separate account.

---

## Day-2 operations

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Shipped | ✅ | One command for the state of the cluster — version, upgrades, unhealthy conditions, applications in trouble, changes awaiting approval | [CLI reference](reference/cli/status.md) |
| Shipped | ✅ | A failing reconcile is visible without reading the operator log | [Troubleshooting](operator-guide/troubleshooting.md) |
| Shipped | 🚧 | A reconcile that stalls is abandoned at a deadline and retried; the status commands show it for applications and their dependencies, shared volumes, shared databases and the platform | [Troubleshooting](operator-guide/troubleshooting.md#reconcile-timed-out) |
| Shipped | ✅ | Disk pressure on the node is surfaced before it becomes an outage, and clears on its own | [Troubleshooting](operator-guide/troubleshooting.md#node-disk) |
| Shipped | ✅ | Removing a dependency from the manifest releases it onto the documented retention path | [Troubleshooting](operator-guide/troubleshooting.md) |
| Shipped | ✅ | A one-line installer that verifies its own checksum, and a download page | [Quickstart](operator-guide/quickstart.md) |
| Shipped | 🚧 | Replace an application's pods without changing anything else, so a rotated credential takes effect | [Secrets](operator-guide/secrets.md) |
| Shipped | 🚧 | See where the cluster's CPU, memory and disk have gone — per node, and split across the platform, the data services and your applications | [CLI reference](reference/cli/top.md) |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | Built-in metrics, traces, logs and network-flow visibility | — |
| Post-launch | ☐ | A rescue path that does not depend on the platform being healthy | — |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | Notifications sent by the platform | — |

---

## The platform itself

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Shipped | ✅ | The platform updates itself through GitOps — no re-bootstrap for a new release | [Platform upgrades](how-it-works/platform-upgrades.md) |
| Shipped | ✅ | Destructive changes are held until a human approves them, from the CLI or from Argo CD | [When a change needs approval](dev-guide/when-a-change-needs-approval.md) |
| Shipped | ✅ | A documentation site kept true to the code by a gate that runs on every commit | [Publishing this site](operator-guide/publish-the-docs-site.md) |
| Shipped | 🚧 | The landing, this site and the README name the same phases, and every roadmap phase has a subscribe control | — |
| Post-launch | ☐ | Community migration plugins for platforms we do not cover ourselves | — |

> **Phase naming is `🚧`.** The registry, this site, the README and every
> tracked landing file agree, and a test holds them there. Three names on the
> landing still resolve to no registry entry — a fractional `Phase 4.5` for an
> add-on with no roadmap card, and `Phase 1` / `Phase 2` used as era names for
> work already shipped. Each is a known exception with its reason recorded
> beside the check, not a drift nobody noticed.

---

## More machines, and bigger ones

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Shipped | ✅ | Choose the machine at provision time from a live catalogue of regions and sizes | [Choosing the machine](operator-guide/choosing-the-machine.md) |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | A three-node cluster with a highly available control plane | — |
| [Phase 3](https://apprafter.dev/#roadmap-phase-tier2) | ☐ | The same manifest runs on a single node and on a cluster | — |
| [Phase 8](https://apprafter.dev/#roadmap-phase-federation) | ☐ | Move a running application between clusters with a sub-second cutover | — |
| Post-launch | ☐ | Grow a single-node cluster into a multi-node one in place | — |
| Post-launch | ☐ | Approve or reject a held change from the portal, not only the CLI | — |
| [Phase 5](https://apprafter.dev/#roadmap-phase-tier3) | ☐ | A one-time import from another platform, checked before it commits | — |
| [Phase 5](https://apprafter.dev/#roadmap-phase-tier3) | ☐ | Bare metal, for workloads that want the whole machine | — |
| [Phase 5](https://apprafter.dev/#roadmap-phase-tier3) | ☐ | Hard multi-tenancy — many customers on one cluster, isolated from each other | — |
| [Phase 6](https://apprafter.dev/#roadmap-phase-tier4) | ☐ | Confidential computing — workloads the machine's operator cannot read | — |

---

## The managed offering

The launch plan is **Hosted Services**: the portal and the AI-facing layer are hosted, and the
cluster stays an ordinary AppRafter install on your own infrastructure.

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| [Phase 4](https://apprafter.dev/#roadmap-phase-managed) | ☐ | A hosted account and sign-up | — |
| [Phase 4](https://apprafter.dev/#roadmap-phase-managed) | ☐ | Register a cluster with an outbound agent — nothing inbound to open | — |
| [Phase 4](https://apprafter.dev/#roadmap-phase-managed) | ☐ | A hosted portal on your own subdomain | — |
| [Phase 4](https://apprafter.dev/#roadmap-phase-managed) | ☐ | A hosted endpoint for AI clients, proxied to your cluster | — |
| [Phase 4](https://apprafter.dev/#roadmap-phase-managed) | ☐ | A billing view in the portal | — |
| [Phase 5](https://apprafter.dev/#roadmap-phase-tier3) | ☐ | A live playground for trying the platform without installing it | — |

---

## The desktop app

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| Post-launch | 🚧 | A desktop app for Linux, macOS and Windows that works with the same targets as the CLI | [Desktop app](operator-guide/desktop-app.md) · [How Desktop and core work](how-it-works/desktop-and-core.md) |
| Post-launch | 🚧 | The desktop app locks itself, and unlocks with the operating system's own sign-in — Windows Hello or the Windows password, Touch ID or the Mac password, the Linux system password; on a target store whose secrets are protected — from the app's Security page or with `apprafter lock on` — it unlocks with the store's lock password or recovery key | [Desktop app](operator-guide/desktop-app.md) · [How the store lock works](how-it-works/the-store-lock.md) |
| Post-launch | 🚧 | Every CLI command available from the desktop app | [Desktop app](operator-guide/desktop-app.md) · [How Desktop and core work](how-it-works/desktop-and-core.md) |

> The macOS and Windows tray uses Tauri’s native tray icon. In controller tests,
> a newer approval count arriving during registration or repaint replaces the
> older one, and stopping during registration retires the late icon. The macOS
> menu-bar title and Dock label use `?` for unknown counts (`1?` for one known
> approval with incomplete coverage). Windows uses the tray icon, without a
> taskbar overlay. The native adapter has been type-checked for Apple silicon
> and Windows GNU. Appearance and interaction on both systems still need native
> desktop-session checks.

> **The desktop app is `🚧`.** Its window, settings and app lock are built and tested on all
> three systems in CI, and both clients read one target store. Seven of the target commands —
> `target add`, `list`, `show`, `use`, `rename`, `remove` and `machine` — are in the app, as are
> `doctor` and `whoami`. The store lock is in the app too: its Security page protects a target
> store's secrets in the same encrypted vault as `apprafter lock on`, Settings › Lock keeps
> the app's lock settings on while they are protected, and Settings › Live data sets how often
> the open views poll and whether that pauses while the window is minimized — the pause offered
> only once the app has a window-visibility answer for this computer. The Security page also
> discloses, in every store state, what the notifier keeps at rest — target, application and
> approval names and the heads of failure messages, in an owner-only unencrypted file that
> holds no credential — and the lock screen adds the store's standing notification policy
> beside its unlock line. All 96 visible CLI leaves — covering target management (`target add`,
> `list`, `show`, `use`, `rename`, `remove`, `machine`), networking (`ip`, `domain`,
> `cert import`, `firewall`, `egress`), applications, data resources, platform controls and
> component freezes, backups, cluster lifecycle, and `D.4b` store-lock management (`lock slot`,
> `rekey`, `recovery`) — are now mapped in Desktop (`desktop/coverage.toml` holds zero
> `planned` entries). Remaining exclusions stay explicit by design: shell completion stays
> in the CLI; `init` is replaced by adding a target and provisioning it; and `plan`, `login`,
> and `upgrade-tier` are commands the CLI itself does not implement yet. The Notifications view and unread bell are connected to the native inbox,
> including read/unread controls and filters. Target tabs now show Overview, Nodes and Platform
> through the native read commands, with live/manual refresh and native window-visibility gates.
> In **Applications**, select a registration to see its Argo CD sync and health and an
> overview of its workloads before choosing any: each workload's reported phase, image and
> pod readiness. Selecting a workload there opens its detail, with its pods and their
> restarts among it. These are separate observations: a workload can report `Ready` while
> a pod is restarting, and a registration's health is its own Argo CD verdict — shown beside
> the workload counts, never as their roll-up, so the two can disagree. An application's other
> registrations are listed the same way, each with its own namespace, sync and health, and
> each name opens exactly that registration. A read that answered is shown as measured: a
> workload with no pods reads `0/0`, while a pod list the account is not permitted to read
> shows unknown, never as zero — and a refusal on one read leaves every fact that did
> answer on screen. A workload's detail stays inside its own scope: its Services and
> resource claims, and the Secret bindings its manifest declares — environment variable,
> Secret and key names with the binding's scope. Names only: Desktop does not read
> Secrets, and no value is fetched.
> Open **Logs** for a workload or a single pod to read recent output or follow new lines.
> You can choose the container and how many previous lines to show. Stop, leaving the
> selected workload, hiding its tab or locking the app ends the stream.
> In **Open**, choose **Forward only** to copy the local address or **Open browser when ready**
> to have Desktop open it for you. The address appears when the forward for the selected
> workload’s Service starts listening locally. If the registration is unhealthy or its health is unknown,
> review its current sync and health before continuing. Stop, switching workloads, leaving the
> detail, hiding the target tab or locking Desktop closes the forward.
> Choose **Add application** to register a Git repository on the target shown in the
> confirmation. For a local checkout, Desktop reads the branch, source directory,
> manifest namespace and declared environments. If the manifest is missing, **Generate**
> previews the file and any `.gitignore` change. Cancelling before generation writes
> nothing; cancelling after generation leaves those files on disk without staging,
> committing or pushing them. Only **Register application** creates the Argo CD
> registration. After a confirmed creation — once any setup receipt it shows has been
> acknowledged — and after **Check Applications** on an uncertain result, Desktop opens
> the exact registration that was reviewed, by target, AppProject and name; a confirmed
> review is never registered a second time. Choose a preset or custom AppProject for
> the registration. For its workloads, select a suggested destination namespace or type
> a new one; Argo CD requests its creation during sync. If the private repository has
> no matching credential on this target, the result shows the provider's token settings
> and the repository address prefix to register on that target. Desktop does not ask
> for or display the token; enter it in your terminal. The deploy step names the environment
> explicitly: choose
> one of the manifest's declared environments or Base — an untouched field is never a
> silent base deploy. Beside the form, Desktop offers hints bound to the selected target:
> namespace names the target has, and the cluster's declared default environment. Each
> hint is a best-effort read reported on its own — answered, refused, or unknown — and
> no hint is required to register.
> In a registration’s details, **Remove** lets you review that registration or all registrations
> with its application label on the selected target. Choose whether to keep the synced workloads
> and other resources or ask Argo CD to clean them up. After confirmation, the result shows
> which deletion requests were accepted, refused or left uncertain, and which registrations were
> never touched. **Check applications** rereads the list; an accepted request does not prove
> the registration or its workloads are gone.
> **Restart** can target the selected workload or every workload in the registration. The review
> shows each Deployment’s desired replica count. The result distinguishes a restart request from
> its record on the workload’s Application; a failed record does not undo an accepted request.
> **Check status** rereads the registration and the selected workload without restarting again.
> **Roll back…** lets you change the Git revision for the whole registration or pin one workload
> to an image digest. The review names the revision change or the full image reference. If the
> selected workload has no previous image, Desktop does not roll back the whole registration
> instead. A pin stops the workload from following its tag until the pin is released.
> After a request, **Check status** shows the requested and synced Git revisions separately,
> or the workload’s pin alongside its observed image. It does not repeat the write.
> To release a pin, choose the workload and select **Review the pin…**. The review shows the
> pinned image and the tag the workload can follow again. **Release the pin** applies only to
> that workload; Desktop does not remove a pin owned by Git or another manager. If no pin is
> present, there is nothing to release. After an uncertain response, **Check status** reads
> the pin and observed image without sending another request to change them.
> From **Targets** or **Applications**, choose **Validate manifest…** to check a local project
> without a cluster. A folder checks the whole CUE package; choosing a `.cue` file checks only
> that file. The result lists the files evaluated and the workloads found, or shows the CUE
> diagnostics with their original line breaks. A valid package may contain no workloads.
> If CUE is missing, Desktop shows installation guidance.
> **Scaffold project…** creates a starter `apprafter/Application.cue` without registering an
> application. Choose a runtime if detection finds none or more than one. To replace an
> existing manifest, select **Replace** and review its path and size, the new contents, the
> `.gitignore` change and any legacy `apprafter/cue.mod` paths to remove. If cleanup stops
> after the manifest is written, the result identifies what was removed and what remains.
> These eleven Application actions have also been walked together on the current build in
> one Linux Desktop session against a disposable kind cluster, with Argo CD and the
> platform’s operator in the path: 28 fixture checks and 58 of 58 assertions green, with
> no stage left unverified. Registering an application from the Add form created the
> `catalog` registration in AppProject `apps` on the chosen target, and Applications then
> listed both registrations as distinct rows. Cascading cleanup, accepted explicitly,
> removed one registration together with its workload’s custom resource and Deployment,
> while the primary registration and its two workloads were left untouched. A pinned
> workload’s running container verifiably moved to the pinned image, held it through the
> next reconcile and returned to the original image after the pin was released, each time
> on a fresh pod while the sibling workload kept its pod and image; the running container
> content matched the workload’s original OCI manifest and config. The kind cluster was
> torn down afterwards. Recorded on Linux only, and that is the scope: macOS and Windows
> are out of the current scope entirely, with even build-only jobs deferred, so they gate
> neither this verification nor the work that follows. Applications verification is
> complete on Linux; native package verification for macOS and Windows is explicitly
> deferred. On the current UI refresh track, **Applications** now presents a compact search/filter
> toolbar (`All` / `Problems` / `Pinned`, environment selector, and read-scope popover), while each
> application's detail view uses a breadcrumb, header action bar, workload switcher, 2×4 summary
> grid, persistent active-forward strip with modal **Open…** configuration, and four underline tabs
> (`Overview & Pods`, `Resources`, dark terminal `Logs` viewer, and `History & Siblings` with direct
> rollback prefill); live kind re-walk of this refreshed UI and multi-OS packaging remain pending.
> Each Target tab's **Approvals** section (`D.7` complete and verified on Linux) lists every
> `MigrationPlan` across every namespace and phase (`migration list`) in a Master-Detail split
> pane grouped into awaiting approval vs. resolved — choosing a row opens that exact
> `namespace`/`name`'s complete plan detail inline without cross-namespace or name-only
> fallback. Pending plans expose **Approve…** (`migration approve`) with a fresh native-held
> detail review (highlighting any drift since opening) and mandatory OS confirmation gesture
> (`gesture: 'os'`), sending a single conditional `status` subresource merge patch pinned to
> the reviewed `metadata.uid` and `metadata.resourceVersion` and never claiming controller
> execution on receipt. **Reject…** (`migration reject`) is exposed strictly for
> `pending-approval` plans whose own `spec.scope.type === 'platform'` (never inferred from
> `apprafter-system` namespace alone), using the same OS confirmation gesture and conditional
> `status` write. Non-platform plans send zero writes for reject and display the admission
> webhook rules verbatim as guidance keyed strictly on `spec.scope.type`: application-scope
> plans point to reverting the Git change so the `Application` reconciler supersedes the plan
> ([ADR 0027](adr/0027-migrationplan-unification.md)); `SourceCredential`-scope plans point to
> re-widening credential coverage in the spec and are approve-only
> ([ADR 0039](adr/0039-source-credential.md)); unnamed scopes expose no reject action and decided
> plans show no actionable revert step. Server denials (`403` Forbidden, `409` Conflict) and
> ambiguous (`unknown`) responses never retry and offer **Check status** for a single read-only
> inspection. Verified via CLI/core/IPC/Rust/React unit tests plus isolated real Linux WebView
> journeys against loopback fake Kubernetes APIs and `test-build` OS confirmation (macOS and
> Windows builds/packages remain deferred).
> Each Target tab's **Data** section (`D.8` complete and verified on Linux) delivers four live-read
> and guarded-write tabs (`db`, `volume`, `secret`, `repo creds` — 16 CLI leaves): **Shared
> databases** lists `SharedDatabase` resources across namespaces with inline `data_db_status`
> inspection, bounded `Create database` (`pg`/`redis`, extensions, persistence), and active
> `ResourceClaim`-guarded destructive `Remove` (`requireText` + OS gesture); **Shared volumes**
> lists `SharedVolume` resources with honest D29 host-vs-volume capacity labels (`host disk`),
> `CapacityWarning` callouts, `Create volume`, and claim-guarded `Remove`; **Secrets** seals
> key/value pairs client-side against the cluster sealed-secrets controller X.509 cert (RSA-OAEP
> SHA-256 + AES-256-GCM) with full-secret replacement warnings, consuming-app restart advisories,
> zero plaintext in plans or cluster reads, and `requireText` + OS-confirmed removal; and **Source
> credentials** manages `SourceCredential` resources in `apprafter-system` with automatic
> `github.com/<org>/` → `ghcr.io/<org>/` inference, PAT/basic format validation (with explicit
> bypass), in-place `srccred-<name>-material` rotation, zero token exposure in DTOs or plans, and
> Argo CD dependent-application gating with explicit force opt-in on removal. Verified on Linux via
> core/IPC/Rust/React unit tests (`secrets.test.ts` + `coverage.test.ts`) and an isolated real
> Linux WebView acceptance journey against a loopback Kubernetes API server decrypting real
> sealed payloads with the fixture's RSA-2048 private key (macOS and Windows packages remain
> deferred).
> Each Target tab's **Networking** section (`D.9` complete and verified on Linux) surfaces
> public IPv4/IPv6 addresses (`target ip`), registered gateway domains and imported TLS
> Secrets (`target domain {list,add,remove}`, `target cert import`), Hetzner Cloudflare-origin
> firewall posture (`target firewall cloudflare-origin`), and platform egress posture
> (`platform egress {show,set}`) across three header cards plus Domains and TLS certificates
> tables. Certificate import validates keypairs in core memory, previews SANs and expiry,
> excludes private key bytes from IPC prepare forms and review dialogs, and applies
> `kubernetes.io/tls` Secrets via server-side apply (`apprafter-cli`). Domain removal blocks
> on dependent `Application` hostnames unless explicitly forced with OS confirmation while
> leaving the imported Secret intact; enabling the origin firewall fetches Cloudflare IP
> ranges only on enable (never on disable), saves locally first, and updates Hetzner rules
> plus `PlatformStack`; egress switches warn on Argo CD `managedFields` ownership and write
> via `apprafter-cli-egress`. Verified on Linux via core, Rust IPC, React/coverage unit tests
> and an isolated real Linux WebView acceptance journey against loopback Kubernetes and
> Hetzner/Cloudflare APIs with `test-build` OS auth (macOS and Windows packages remain
> deferred).
> Each Target tab's **Platform** section (`D.10` complete and verified on Linux) extends the
> D.5 read-only facts view with live control-plane operations over `PlatformStack/default`
> and Argo CD: **Check updates** (`apprafter.io/recheck-requested` annotation + bounded poll on
> `status.lastChecked`), **Upgrade** (`--to` pin or channel-latest auto-upgrade reset, optional
> `--cached` bypass, upstream recheck before patching), **Freeze** / **Unfreeze** per-component
> version pins (explicit or resolved from live `status.componentVersions` / Argo CD),
> **Autoscaling** (`full` / `up-only` / `off`) and **Default environment** setters, and OS-confirmed
> destructive **Rescue** running the 6-stage Cilium, Argo CD, root `Application`, and
> `PlatformStack` loader via `ToolResolver` (`kubectl`/`helm`). Verified on Linux via core,
> Rust IPC, React/coverage unit tests (`PlatformScreenHost.test.tsx`, `coverage.test.ts` with
> `D.10` closed) and an isolated real Linux WebView acceptance journey (`check:d10:platform`)
> against loopback Kubernetes and Hetzner APIs, an executable `helm` shim, and `test-build` OS
> confirmation (macOS and Windows packages remain deferred).
> Each Target tab's **Backups** section (`D.11` complete and verified on Linux across all 13
> CLI leaves: `backup status`, `enable`, `disable`, `set`, `run`, `list`, `show`, `create`,
> `check`, `unlock`, `prune`, `export`, `restore`) provides three tabs (**Schedule & Status**,
> **Snapshots**, and **Maintenance & Restore**): live CronJob/job/repository status and retention
> policy alerts, `backup set`/`run`/`disable` schedule mutations, `backup enable` with mandatory
> DR passphrase confirmation and client-side RSA-OAEP credential sealing into `apprafter-system`,
> repository snapshot listing (`Cluster S3`, `Local backups`, `Custom repo`, cluster-UID filtering),
> manifest resource inspection (`backup show`), on-demand local/custom snapshot creation
> (`backup create`), plaintext cluster export (`export`), and repository maintenance
> (`backup check`, `unlock`, OS-confirmed destructive `prune`, and `RestoreMode::IntoRunning`
> cluster/data-only `restore` with target-name confirmation, OS gesture, and `ReprovisionDeferred`
> refusal on `--reprovision`). Restics/S3 credentials stay outside generated IPC types and are
> passed separately into `ZeroizedBackupCreds` (`secrets.test.ts` passes cleanly). Verified on
> Linux via `apprafter-core`, Rust IPC, and React/coverage unit tests (`coverage.test.ts` with
> `D.11` closed) plus an isolated real Linux WebView acceptance journey (`check:d11:backups`)
> against a loopback Kubernetes API server, fake `restic` shim, and `test-build` OS confirmation
> (macOS, Windows, and upstream `cli/backup-core` runner changes remain deferred).
> **Lifecycle** (`D.12`, Linux-verified; macOS/Windows deferred): `Target` (**Cluster lifecycle**
> and **Cluster access** cards), **Danger zone** (`Destroy`), and **Nodes** (`Prepare node`)
> cover all 9 `D.12` CLI leaves (`up`, `apply`, `destroy`, `import`, `cluster-bootstrap`,
> `kubeconfig`, `argocd-password`, `open argocd`, and `node prep`), closing the `'D.12'` slice in
> `desktop/coverage.toml` and `coverage.test.ts` with zero `planned` entries remaining in `D.12`.
> `Copy kubeconfig` and `Copy Argo CD password` place sensitive material directly into `SecretClipboard`
> in Rust memory (60s auto-clear + `Clear clipboard` button) without ever exposing raw secrets over
> IPC/DOM; `Destroy` enforces exact target-name confirmation plus an OS gesture; `init` clap help
> text and `docs/reference/cli/` were updated (`superseded`); and honest unavailable indicators cover
> `plan`, `upgrade-tier`, and `login`. Verified on Linux via `apprafter-core`, Rust IPC/desktop,
> and React/coverage unit tests plus an isolated real Linux WebView acceptance journey
> (`check:d12:lifecycle`) against loopback Hetzner Cloud & Kubernetes API servers and fake
> `ssh`/`helm`/`kubectl port-forward`/`xdg-open` shims (macOS, Windows, and owner-run real
> Hetzner `up -> destroy` smoke walk remain outside automated execution scope).
> Each Target page also has a Notifications switch backed by its saved native preference;
> native handler and mounted Shell tests cover saving and reading it back. Each target's pulse
> is shown natively too: a status dot on the target's card and beside its tab, plus a badge
> for approvals waiting. Unknown stays unknown — the dot names the last reported verdict or
> says the status is unavailable, an approval count it cannot say shows ? with the reason,
> and a known zero is shown as nothing rather than dressed up; a target the notifier does not
> read is marked Notifications off rather than presumed healthy, and while an operation is
> running its tab still announces that instead of the pulse. Target tabs' Overview also leads
> with the read's own approvals banner when plans are waiting for a decision, and a node name
> in Overview drills straight into Nodes with exactly that node chosen; the sidebar's section
> items are the only generic navigation between the read sections. The read
> screens are covered by isolated Shell tests and browser tests over generated report
> fixtures, and the desktop check (`cd desktop && bun run check:d5`) runs the bun suite plus
> a Chromium browser gate that drives the real Shell over the mock IPC: unlock, tabs and
> section cycles along the sidebar, the waiting-approvals banner, the drill-down to a chosen
> node, pause and manual refresh with the last-successful-read age, the truthful
> Paused indication on a hidden window, recovery after a refused read, and the shell
> frame's own layout geometry (independent content scroll, stationary sidebar, readable
> card insets). The gate covers
> the browser app on mocked data only — the native tray, OS notifications and real sign-in
> are verified separately — and the WebKit browser projects run only where Playwright's own
> browsers are installed. On Linux the native reads behind these screens have also been
> walked in one real WebView build, making real reads through kubectl against a Kubernetes
> API served on a loopback fixture (a synthetic target store; no live cluster, no kind
> cluster and no real RBAC in the path): a Forbidden platform read keeps the unrelated
> sections' current facts on screen, an Unauthorized response is shown as refused
> credentials rather than an unreachable cluster, and when access is restored the fresh
> platform version returns in the same tab, without a restart.
> The notifier's single-writer lock releases in its owning process, so a fork-inherited copy
> of its file handle can no longer keep the lock held after the app is gone.
> Native-app acceptance now covers the Inbox and read state on Linux: in an actual
> Tauri WebView build making real reads through kubectl against a Kubernetes API served
> on a loopback fixture, with a synthetic target store rather than a live cluster or
> real credentials, an event marked read in the visible Inbox stays read — with no
> duplicate entry and the unread bell still at zero — after the app process exits and a
> fresh process reads it again.
>
> A second Linux test follows a new approval through one running WebView. The Inbox shows
> the unread entry. On the same private desktop bus, the tray menu changes from “no pending
> approvals” to “1 approval pending” and its icon changes. The notification service receives
> one generic notification; its click signal opens the issuing target’s **Approvals** section
> in the window. The next poll of the unchanged plan adds no Inbox entry or notification.
> The test uses an isolated display and a test notification service, not a visible Plasma banner.
> With a file-backed test store, a new approval also reaches the Inbox while the window is
> locked. A click on that notification leaves the lock screen visible. After unlocking,
> the target opens only when the user chooses **Open** on the Inbox entry.
> With a protected test store, the same fixture instead observed no target reads or
> notifications for 75 seconds while the window was locked. After unlock the app
> read the pending approval, wrote one Inbox entry and sent one notification.
> The following poll added neither a second entry nor a second notification.
>
> On Linux, **Settings → Notifications → Notify about new approvals** controls system
> notifications independently of the tray. Approvals found on the first check appear only
> in the Inbox. Later checks send one notification per target with the number of new
> approvals, without plan names. A test notification service on a private D-Bus received
> the notification and sent a click signal; the app handled it once for the issuing target.
> At lock, the same service received close requests for 33 outstanding notifications.
> A later notification from a file-backed store remained open. A notification still queued
> for delivery can arrive after the close requests; locking does not erase OS history.
> Separate window and interface tests cover opening that target’s Approvals section when
> unlocked and showing only the lock screen when locked. A click on a visible notification
> and the appearance of the tray still need desktop-session checks. The Windows sender
> checks that a Start menu shortcut belongs to the running app and reads Windows’ notification
> setting before each send. On Windows, Settings → Notifications applies the same verified
> identity each time the dialog opens and reads the current setting, and the note says what
> the OS records — that Windows allows the notifications, that it is set not to allow them
> (a denial promises no override, since a policy can set it), that the setting could not be
> determined, or that the installation could not be verified. Nothing is requested there and
> no once-per-installation introduction marker is consumed: the ask stays macOS-only. Display
> and click-through in an installed Windows build have not
> yet been verified. The macOS sender checks authorization for the running AppRafter app
> bundle. It does not use Terminal’s permission. In tests with a simulated macOS response,
> the mounted app requested permission only after **Continue** at unlock or after an explicit
> opt-in was saved in Settings. After **Not now**, the introduction stayed dismissed on
> restart; a later opt-in in Settings still worked. A denial showed where to change the system setting.
> The system dialog, banner and click-through in a Mac app bundle have not yet been verified.
> No installer is published yet, and the
> system sign-in has not yet been checked by hand on real Windows, Mac and Linux
> machines. Where a computer does not report screen locks or
> sleep — Windows Subsystem for Linux, or a Linux desktop without a screen saver or logind —
> the app's settings say so next to the lock-on-sleep option.
>
> **Release engineering (`D.13`):** Fixed-page GitHub API window limits were removed across
> CLI `version_check` (paginated `/releases`), `channel_latest` (Git `matching-refs` for
> `platform-stack` version tags), `install.sh`, and the landing Download component (covered by loopback
> smoke tests). On Linux, `os-auth` checks `no_new_privs` (`/proc/self/status` + `prctl`)
> before invoking PAM and surfaces `no_new_privs` cleanly rather than spending attempts or
> hanging on blocked setuid helpers. Packaging, checksum, keyless Cosign signing
> (`.cosign.sig` / `.cosign.pem`), `--latest=false` GitHub Release creation for the Desktop stream,
> Minisign-verified `tauri-plugin-updater` (`desktop-latest/latest.json` + lock-gated
> `update_check` / `update_install` + `Settings -> About -> Updates`), unsigned macOS/Windows
> release publishing with Gatekeeper/SmartScreen notes, landing `/download` Desktop installers,
> `CHANGELOG.md` (`desktop 0.1.0`), release binary test-build marker verification
> (`check-desktop-release-binary.sh`), and `check-desktop-version-bump.sh` are landed alongside
> [the desktop operator guide](operator-guide/desktop-app.md) and
> [Desktop architecture guide](how-it-works/desktop-and-core.md). All 96 visible CLI leaves
> (including the five `D.4b` store-lock management actions `lock slot` / `rekey` / `recovery`)
> are mapped in `desktop/coverage.toml` with zero `planned` entries, and the Linux OS-auth
> container suite (`scripts/test-osauth-linux.sh` inside `nix develop .#desktop`) passed all
> 29/29 cases on Debian 13 (`pkaction` 126, D-Bus 1.16.6, `libpam` 1.7.0-5); publishing
> Desktop 0.1.0 and doing a live three-OS installer walk remain.

---

## Architecture and policy

| Phase | Status | Feature | Documentation |
|---|---|---|---|
| — | ◆ | Source-available core with no exit cost — cancelling a hosted plan leaves the cluster running, with no migration to perform | [License](license.md) |
| — | ◇ | Minimal data exposure — the hosted side sees manifests, status and audit events, never the data your applications hold | — |
| — | ◇ | A short, published list of sub-processors | — |
| — | ◆ | Independent ownership — the roadmap is set by the people running the platform | — |
| — | ◆ | Pricing anchored to cost and published in full | — |

---

## Not on the roadmap

Everything above is either built or planned. These are neither, and they are
listed so that "no row" is not read as "nobody thought about it". Nothing here
has a phase or a subscribe control, because nothing here has a date.

**Wanted, and waiting for someone to want it.** Each is understood and would be
built on demand; none is scheduled, and asking is what would move one:

- Horizontal autoscaling driven by a queue depth or a custom metric, rather
  than by CPU.
- A fixed outbound IP for your applications, for allow-lists on the other side.
- Access grants and single sign-on for the cluster's own surfaces.
- Image vulnerability scanning and a published bill of materials.
- A cost view in the portal.

**Deliberately not built.** These are decisions rather than gaps:

- **A local development mode.** The platform targets a real cluster; running it
  on a laptop would be a second product with its own failure modes.
- **Self-hosted Git, registry or VPN as platform components.** You bring your
  own, and the platform integrates with them.
- **A plugin ecosystem.** Extension exists at the service-provider boundary
  only, and opening more of it would make "one way to do things" untrue.
