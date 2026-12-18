---
description: "How AppRafter Desktop shares apprafter-core with the CLI while enforcing lock gating, secret secrecy, OS sign-in boundaries, and release hygiene."
---

# AppRafter Desktop and `apprafter-core`

AppRafter Desktop is built as a GUI client over the same domain crate that powers
the `apprafter` CLI rather than a shell-wrapper around subprocesses ([ADR
0067](../adr/0067-desktop-app-and-apprafter-core.md)).

## Shared domain (`cli/apprafter-core`)

`cli/platform-cli` and `desktop/src-tauri` both link `cli/apprafter-core` by
path:

- **Purity boundary:** `apprafter-core` never writes to stdout or stderr, never
  prompts interactively, never calls `process::exit`, and never reads
  `std::env` directly. Callers inject explicit `Context`, `TargetRef`, `Reporter`,
  `CancellationToken`, and a `Kube` implementation (single `kubectl`-backed
  client with disk caching disabled per [ADR
  0072](../adr/0072-kubectl-no-disk-cache.md)).
- **Lockfile coherence:** Because two separate Cargo workspaces (`cli/` and
  `desktop/`) link `apprafter-core` and `cli-core`, `scripts/check-desktop-core-lock.sh`
  verifies that every shared dependency in the closure resolves to the exact
  same version in `cli/Cargo.lock` and `desktop/Cargo.lock`.

## Tauri shell, IPC contract, and secrecy boundaries

The desktop workspace splits cleanly into three Rust crates (`desktop/src-tauri`,
Tauri-free `desktop/ipc`, and Tauri-free `desktop/os-auth`) plus a React 19 UI:

- **Typed IPC codegen:** `desktop/ipc` exports TypeScript definitions to
  `desktop/src/ipc/generated/` via `ts-rs`, verified in CI and pre-commit by
  `scripts/check-desktop-ipc-types.sh`.
- **Fail-closed lock gate:** The Rust `LockMachine` evaluates every incoming
  command against `ALLOWED_WHILE_LOCKED`. Lock state is owned in Rust rather than
  browser storage, and sensitive capabilities are omitted from
  `desktop/src-tauri/capabilities/main.json5`.
- **Secret isolation:** Raw kubeconfigs, Argo CD admin passwords, TLS private keys,
  S3/restic backup credentials, and sealed-secret plaintexts never serialize to
  the WebView DOM. Sensitive read actions (`kubeconfig`, `argocd-password`) place
  decoded text into Rust-managed `SecretClipboard` memory with a 60-second
  automatic clear timer.

## OS authentication (`desktop/os-auth`) and release safety

`desktop/os-auth` integrates with each platform's native authentication API:

- **Linux:** Polkit authorization first (`dev.apprafter.desktop.policy`),
  falling back to PAM only when no polkit agent is available. Before invoking
  PAM, `desktop/os-auth/src/linux/pam.rs` checks `/proc/self/status` and
  `prctl(PR_GET_NO_NEW_PRIVS)`: if `NoNewPrivs` is active, PAM returns
  `UnavailableReason::NoNewPrivs` (`no_new_privs`) immediately without reading
  secrets or counting against lockout limits.
- **macOS & Windows:** LocalAuthentication on macOS and Windows Hello / CredUI on
  Windows.
- **Release binary verification:** Test doubles (`FakeAuthenticator`, fast
  Argon2id test KDF from [ADR 0068](../adr/0068-target-store-lock.md)) exist
  only behind the `test-build` feature. `scripts/check-desktop-release-binary.sh`
  checks both `desktop/src-tauri/Cargo.toml` defaults and every built release
  binary so test markers (`INSECURE-FAST-KDF`, `FakeAuthenticator`) can never
  ship in a packaged artifact.

## Background notifier, Inbox, and tray

- **Owner-only atomic store:** Inbox items and poll checkpoints live in an
  owner-only atomic frame on disk ([ADR
  0071](../adr/0071-atomic-desktop-notifier-state.md)). On a protected locked
  store ([ADR 0068](../adr/0068-target-store-lock.md)), the notifier stops all
  target reads until unlocked.
- **Tray integration:** On Linux, the tray renders through `ksni`
  `StatusNotifierItem` over `zbus` ([ADR
  0073](../adr/0073-linux-desktop-tray-ksni.md)); macOS and Windows use Tauri's
  native tray adapter.

## CLI coverage gate and independent release stream

- **Coverage ledger:** `desktop/coverage.toml` maps every visible leaf command in
  `docs/reference/cli/commands.json` to an action in `desktop/src/actions/registry.ts`
  or an explicit disposition (`cli-only`, `unavailable`, `superseded`, `planned`),
  enforced by `desktop/src/actions/coverage.test.ts`.
- **Release pipeline:** `.github/workflows/release-desktop.yml` builds Linux
  (`deb`, `rpm`, `AppImage` with container package verification via
  `scripts/test-desktop-packages.sh`), macOS (universal `dmg`), and Windows
  (`msi`, `nsis`), signs bundles with keyless `cosign`, and creates versioned
  Desktop GitHub Releases (`desktop/v*`) with `--latest=false` so `/releases/latest`
  stays reserved for the CLI stream.
