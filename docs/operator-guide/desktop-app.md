---
description: "Operating AppRafter from the native Desktop app: sharing the CLI target store, unlocking with OS sign-in or a protected vault, and managing clusters, applications, approvals, data, backups, and lifecycle."
---

# AppRafter Desktop

AppRafter Desktop is the native desktop companion to the `apprafter` command
line. Both tools share one core domain library and operate on the same local
target store and clusters.

!!! note "Release status"
    Every workflow below has been built and verified end-to-end on Linux across
    Phase D milestones (`D.2`–`D.12`, plus `D.13` release engineering). Native
    signing/notarization on macOS and Windows, `tauri-plugin-updater`, the five
    store-lock management leaves (`lock slot` / `rekey` / `recovery`), and the
    initial Desktop 0.1.0 publication remain pending.

## Shared target store and CLI parity

Desktop reads and writes the exact same target store as the CLI (`~/.config/apprafter`
by default, or `APPRAFTER_CONFIG_DIR`).

- Targets registered with `apprafter target add` or edited in Desktop appear in
  both tools immediately; see [Managing targets](target-store.md).
- Each window exposes `Settings -> Toolchain` (equivalent to `apprafter doctor`)
  to report detected external binaries without installing or mutating host
  packages: `kubectl`, `helm`, `restic`, `git`, `ssh`, and `cue`.
- Features marked unavailable in the CLI itself (`plan`, `login`, `upgrade-tier`)
  stay explicitly marked unimplemented in Desktop rather than stubbed.

## Locking and OS sign-in

Desktop separates the **app lock** (whether the Desktop window asks to verify you)
from the **store vault** ([Protecting secrets from agents](protecting-secrets-from-agents.md)):

- **File-backed store:** When the app lock is enabled, Desktop unlocks via the
  operating system's own sign-in:
  - **Linux:** polkit first, falling back to Desktop's password field checked
    through PAM when no polkit agent is reachable. In environments that enforce
    `no_new_privs` (for example Flatpak or hardened sandboxes where setuid PAM
    helpers are blocked by the kernel), Desktop reports the restriction cleanly
    through its auth banner and refuses PAM fallback instead of failing silently.
  - **macOS:** LocalAuthentication (Touch ID or account password).
  - **Windows:** Windows Hello or Windows account credential prompt.
- **Protected store (`apprafter lock on` or Security -> Protect secrets):**
  Unlocking requires the store's lock password or recovery key directly. While the
  window is locked on a protected store, Desktop performs zero background cluster
  reads and raises no approval notifications.
- Destructive operations (such as destroying a cluster, removing active data
  resources, or pruning backups) and approval decisions enforce confirmation plus
  an explicit OS authentication gesture (`confirm`).

## Daily workflow by section

Each registered target opens as a tab with focused operational sections:

- **Overview & Nodes:** Cluster pulse, operator/component versions, waiting
  approvals banner, backup freshness, and per-node capacity/preparation controls
  (`Prepare node`).
- **Applications:** Filterable registration list (`All`, `Problems`, `Pinned`),
  environment and read-scope selectors, 2x4 summary, workload detail tabs
  (`Overview & Pods`, `Resources`, `Logs`, `History & Siblings`), live
  port-forward (`Open...`), `Restart`, `Roll back...` / digest pin release,
  plus standalone `Validate manifest...` and `Scaffold project...` actions.
- **Approvals:** Master-detail review of pending and resolved `MigrationPlan`
  objects with conditional `metadata.uid` / `resourceVersion` checks and OS
  confirmation; non-platform scopes explain why `Reject` is gated at the webhook
  boundary.
- **Data:** Four live-read and guarded-write tabs for `SharedDatabase`,
  `SharedVolume`, client-side RSA-OAEP `SealedSecret` creation/rotation/removal,
  and `SourceCredential` management (`github.com` -> `ghcr.io` inference and
  Argo CD dependency checks).
- **Networking:** Public cluster IPs, registered Gateway domains, imported TLS
  keypairs (validated in Rust memory without exposing private key bytes to the
  UI), Hetzner Cloudflare-origin firewall toggles, and cluster egress posture.
- **Platform:** Update checks, channel/pin upgrades, component freezes,
  vertical autoscaling and default environment controls, plus 6-stage cluster
  bootstrap rescue.
- **Backups:** Schedule & repository status, DR passphrase sealing, snapshot
  inspection, on-demand local/custom snapshots, plaintext cluster export,
  integrity checks, prune, and into-running restore.
- **Cluster lifecycle (`Target` & `Danger zone`):** Provision/re-apply (`Apply`),
  `Bootstrap cluster`, `Import state`, `Copy kubeconfig` / `Copy Argo CD password`
  (copied via Rust memory with automatic 60-second clipboard clear), and
  confirmation-gated `Destroy`.
- **Inbox & Notifications:** Unread badge, target/severity filters, acknowledge
  state synced with the native store, and native desktop tray integration.

## Going deeper

For how `apprafter-core`, Tauri IPC boundaries, `NoNewPrivs` detection, and the
background notifier work internally, see [AppRafter Desktop and
`apprafter-core`](../how-it-works/desktop-and-core.md).
