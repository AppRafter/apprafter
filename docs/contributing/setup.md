---
description: "Three ways to get a working toolchain — Nix flake, dev container, manual install — and the bootstrap and local-cluster steps that follow."
---

# Local development setup

> **TL;DR.** Pick **one** of the three install paths below, then run
> `just bootstrap && just e2e-up`.

There is no single "blessed" install path — Nix flake, dev container,
and manual install all work. Pick the one that matches your machine.

## Path A — Nix flake (recommended)

If you have [Nix](https://nixos.org/download.html) with flakes
enabled, a single command gives you a fully pinned shell:

```sh
nix develop
```

You get Rust + Bun + CUE + kubectl + k9s + helm + argocd + talosctl
+ k3d + cosign + syft + trivy + grype + just + lefthook + age + sops
+ jq + git + restic, all from the same `nixpkgs` revision recorded in
`flake.lock`. restic is on the minor the in-cluster backup runner uses,
and the shell warns when a `flake.lock` update would move it off.

### Path A2 — Desktop shell (Linux, x86-64)

Desktop work (Tauri/WebKitGTK under `desktop/`) has its own shell, so the
default one above stays free of a GTK closure:

```sh
nix develop .#desktop
```

It is pinned to a separate `nixpkgs-desktop` input at the nixpkgs revision
this host's NixOS runs (26.11, `02c087f…`), so the GTK/PAM libraries the
app loads share one glibc with the host's login stack; the desktop shell
does not extend an ambient `LD_LIBRARY_PATH`. The default shell stays on
`nixos-26.05` and is unchanged. The pin was chosen because it matches this
machine — compatible symbol versions are what matter, not exact-revision
equality, and the diagnostic below checks the built binary's real runtime.

Enter the desktop shell to build **and launch** the app (its
`LD_LIBRARY_PATH` is the launch environment the binary needs). After
building, and before launching, run the runtime ABI diagnostic against
that same launch environment:

```sh
nix develop .#desktop
python3 scripts/check-desktop-linux-runtime.py \
  desktop/target/release/apprafter-desktop --library-path="$LD_LIBRARY_PATH"
# --pam-module PATH checks explicit modules instead of the default
# auth stacks (/etc/pam.d + /usr/lib/pam.d common-auth/system-auth/login);
# --json for machine output
```

Without `--library-path` the tool performs a bare-launch check of the
binary's default resolution only — it does **not** validate the desktop
shell's launch environment. The tool compares the exact GLIBC symbol
versions the binary, its PAM modules and their loader-listed dependencies
require against the providers the app process would use (`readelf` plus
the app interpreter's `--list`; it never runs the app, a PAM module, or
`ldd`). Exit codes: 0 compatible, 1 incompatible, 3 inconclusive. This is
a build-time diagnostic over public ELF metadata: it does not run
authentication, and a pass does not promise a successful unlock. Unit
tests (pure, mocked, no system PAM):
`python3 -I -B scripts/test-desktop-linux-runtime.py`.

At runtime on Linux, AppRafter Desktop also performs an automatic
pure-Rust, read-only ELF and PAM auth-stack ABI preflight before showing
or accepting the system password field (checking the running process's
resident libraries and active PAM `auth` modules and their transitive
dependencies without calling `pam_start`, `pam_authenticate`,
`getpwuid_r`, or incrementing password failure backoff). When the host
PAM stack is incompatible or unverifiable (reported as
`auth_backend_incompatible`), the app keeps any configured app lock
enforced fail-closed, surfaces a pre-input remedy before showing the
password field, and keeps protected-store password/recovery unlock
independent.

## Path B — VS Code Dev Container

If you use VS Code, install the **Dev Containers** extension, open
the repo, and pick "Reopen in Container". The container layout lives
in `.devcontainer/devcontainer.json` and the post-create script
fetches the rest (CUE, k3d, Bun, just, lefthook, cosign).

## Path C — Manual install

`mise.toml` covers Rust, Bun, Go, Node, and just. Install the rest
from upstream:

| Tool       | Where                                                 |
| ---------- | ----------------------------------------------------- |
| CUE ≥ 0.10 | <https://cuelang.org/docs/install/>                   |
| kubectl    | <https://kubernetes.io/docs/tasks/tools/>             |
| helm       | <https://helm.sh/docs/intro/install/>                 |
| k3d        | <https://k3d.io/v5.x/#installation>                   |
| just       | <https://just.systems/>                               |
| lefthook   | <https://lefthook.dev/>                               |
| cosign     | <https://docs.sigstore.dev/cosign/installation/>      |
| age, sops  | distro packages                                       |
| restic 0.18 | <https://restic.readthedocs.io/en/stable/020_installation.html> (the CLI's backup verbs) |
| (optional) | k9s, argocd CLI, talosctl, syft, trivy, grype         |

Then:

```sh
mise install
```

## Bootstrap

After dependencies are present:

```sh
just bootstrap     # installs lefthook git hooks
just lint          # CUE + SPDX + docs + conditional Rust/TS
just test          # conditional Rust/TS
```

## Local cluster

`just e2e-up` provisions a local k3d cluster ready for the platform
manifests:

```sh
just e2e-up
kubectl get nodes
# ... iterate ...
just e2e-down
```

The cluster is created **without** traefik and servicelb; Cilium and
Gateway API are installed later by the platform bootstrap.

## Common issues

- **`cue: command not found`** after `nix develop`: the tool is in
  `$PATH` only inside the dev shell. Re-enter via `nix develop`.
- **Docker socket unavailable in container**: the Dev Container uses
  `docker-in-docker`; on macOS, allow VS Code to access Docker
  Desktop's daemon in its settings.
- **Lefthook hooks not running**: run `just bootstrap` once after
  installing lefthook; the hooks live in `.git/hooks/`.
- **`just lint` fails with "docs-check needs nix"** on Path B/C: the
  docs gate needs the flake.lock-pinned mkdocs (no system fallback),
  even from a non-Nix install path. Either install Nix (Path A), or
  skip it locally and rely on the `docs` workflow to gate the PR.
