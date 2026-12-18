<div align="center">
  <img src="docs/apprafter-logo.svg" alt="AppRafter" width="160" />

# AppRafter

**An opinionated, vertically integrated Platform-as-a-Service on Kubernetes.**

**One `Application` manifest, designed to run unchanged from a €5 VDS to multi-node production — a source-available core, with an optional managed cloud on top.**

[![License: FSL-1.1-Apache-2.0](https://img.shields.io/badge/license-FSL--1.1--Apache--2.0-blue.svg)](./LICENSE)
[![Plugins: MIT](https://img.shields.io/badge/plugins-MIT-green.svg)](./LICENSE-MIT)

</div>

---

> **Status:** pre-1.0, under active development. Single-node **Tier 1** — including its control plane, `needs`-based platform services, shared databases and volumes, backups, and public HTTPS ingress — has shipped; multi-node tiers and the managed cloud are in active development. `spec.md` (its `Revision` line) and [Feature status](https://docs.apprafter.dev/status/) are the source of truth — this README states what runs today versus what is on the roadmap.

## What it is

AppRafter fills the gap between a hosted PaaS and vanilla Kubernetes:

- **Hosted PaaS** — easy to start, but tied to one vendor, costly at scale, and not self-hostable.
- **Vanilla Kubernetes** — portable and scalable, but the cognitive load is high and the ecosystem is fragmented.
- **AppRafter** — one `Application` manifest, four hardware tiers, GitOps as the only control surface, and no vendor lock-in at any layer. Deploy via Argo CD and the `apprafter` CLI, with destructive operations gated by a `MigrationPlan` CRD rather than an unguarded `kubectl delete`. (An MCP interface — letting an AI agent drive deploys through the same gate — is on the roadmap.)

The platform is deliberately **opinionated** — one proven component per slot (e.g. Cilium for networking, Argo CD for GitOps) — so there is a single, well-trodden path instead of an assembly project.

## Two products, one platform

AppRafter is a source-available platform first, with a managed cloud as a second product built **on top of** the same core — not a premium fork of it.

### 1. Source-available core — self-host

Everything required to run the platform is source-available or openly licensed and free to run on your own hardware or in your own cloud: the Rust operator and its CRDs, the `apprafter` CLI, the developer portal, the platform services, and observability. The managed cloud adds only a thin convenience layer on top — a self-hosted cluster is **fully functional without it**.

Shipped today on single-node **Tier 1**: `apprafter` provisions a Hetzner VDS, bootstraps the cluster (Cilium, upstream Gateway API, the AppRafter operator, Argo CD, cert-manager), and the operator reconciles your `Application`s through GitOps with public HTTPS ingress (`expose.network: public`, `apprafter target domain`, `apprafter target cert import`), `needs.pg`, `needs.redis`, `needs.jetstream`, `needs.disk`, shared databases and shared volumes, and cluster backup/restore (including scheduled off-site S3 backups). Multi-node tiers are in active development — see [Feature status](https://docs.apprafter.dev/status/).

Licensed under **FSL-1.1-Apache-2.0** (see [License](#license)).

### 2. Managed cloud — on top (in development)

For teams who would rather not run the ops themselves, a managed cloud is in development. Its defining design choice: **your cluster, control plane, operator, and all your data always stay on your own infrastructure.** The managed side hosts only a thin layer on top — the Backstage portal, an account UI, and a hosted MCP endpoint.

Two properties follow directly from that architecture:

- **Anti-vendor-lock by design.** Because the cluster will be a standalone source-available install on your own infrastructure, canceling the subscription leaves it running by design — you lose only the hosted convenience layer, with no migration required.
- **Minimal Data Exposure.** The managed services are designed to see only metadata — manifests applied, status and audit events — never the data in your databases or your secret values.

The managed cloud is planned at three levels of increasing scope — **Hosted Services** (the launch plan) → **Managed Operations** → **Turnkey Cloud** — billed per cluster. A waitlist opens at launch.

> A hardware **tier** (the compute substrate, T1–T4) and a managed **plan** (how much of the operations we run for you) are two independent axes — any tier can run self-hosted or under a managed plan.

## Tier model

The dev-facing API is identical across tiers; moving between tiers is a platform operation, not a manifest rewrite. Tier names denote the **compute substrate** only.

| Tier               | Substrate                                  | Typical use                    | Status              |
| ------------------ | ------------------------------------------ | ------------------------------ | ------------------- |
| **1 · Solo**       | Single VDS (Hetzner CX/CPX-class)          | Side-projects, solo founders   | **Implemented**     |
| **2 · Small team** | 3+ heterogeneous nodes (HA)                | Growing teams, production      | In development      |
| **3 · Production** | Bare metal (dedicated EPYC, Talos)         | Established products           | Roadmap (Phase 5)   |
| **4 · Regulated**  | External hyperscalers (AWS / GCP / Azure)  | Regulatory / sovereignty needs | Roadmap (Phase 6)   |

**Confidential containers** (Kata-CC on TDX / SEV-SNP hardware) are a planned **orthogonal opt-in capability** — available on any tier whose hardware supports it, not a tier of their own.

## Under the hood

Boring, proven components, plus a thin layer of our own code only where no ready solution exists.

- **Components the platform standardizes on (one per slot):** Talos Linux, k3s + Cilium (eBPF networking), Argo CD (GitOps), CloudNativePG, Dragonfly (Redis-compatible), ClickHouse, NATS JetStream, Backstage, cert-manager, external-dns, KEDA. Secrets use SealedSecrets on Tier 1 and OpenBao on Tier 2+; control-plane storage is kine (SQLite on Tier 1), with a NATS JetStream backend and a replayable audit log as the Tier 2+ target.
- **Written here, shipping today:** the Rust operator on kube-rs (reconciling `Application`, `MigrationPlan`, `PlatformStack`, `SourceCredential`, `SharedDatabase`, and `SharedVolume`), a Rust admission webhook enforcing cross-field invariants the CRD schema can't express, the `apprafter` CLI (provisioning, bootstrap, lifecycle, backup/restore, domains/certs), the `MigrationPlan` reconciler that gates destructive changes behind explicit approval, the scheduled off-site S3 backup runner, public HTTPS ingress via Cilium Gateway API, and the `ResourceClaim` / `ServiceProvider` primitives behind `needs.pg`, `needs.redis`, `needs.jetstream`, and `needs.disk`. CUE is the design-time schema layer (`schemas/`), checked with `cue vet`.
- **Designed, landing per the roadmap:** the MCP server with its agentic-safety gate (managed track), and the `AccessGrant` access model, which is understood but not scheduled — see [Feature status](https://docs.apprafter.dev/status/) for what is built and what each phase carries.

## Repository layout

| Directory                                    | Contents                                                       |
| -------------------------------------------- | -------------------------------------------------------------- |
| [`cli/`](./cli/)                             | `apprafter` — Rust CLI for provisioning, bootstrap, lifecycle  |
| [`operator/`](./operator/)                   | In-cluster Rust operator and admission webhook (kube-rs)       |
| [`desktop/`](./desktop/)                     | AppRafter Desktop — the GUI twin of the CLI ([ADR 0067](./docs/adr/0067-desktop-app-and-apprafter-core.md)); unreleased |
| [`schemas/`](./schemas/)                     | CUE schemas for every CRD                                      |
| [`providers/`](./providers/)                 | Built-in `ServiceProvider`s (Postgres, JetStream, ClickHouse, Redis, S3) |
| [`backstage-plugins/`](./backstage-plugins/) | TypeScript plugins for the developer portal                    |
| [`platform-stack/`](./platform-stack/)       | Platform Helm / CUE charts distributed to clusters             |
| [`argocd-cue-cmp/`](./argocd-cue-cmp/)       | Argo CD config-management plugin for CUE app repositories      |
| [`manifests/`](./manifests/)                 | Base platform manifests (Tier 1 today)                         |
| [`landing/`](./landing/)                     | Project website (Astro + Payload CMS)                          |
| [`docs/`](./docs/)                           | TechDocs sources, ADRs, visual assets                          |
| [`examples/`](./examples/)                   | Reference `Application`s and golden-path templates             |

## Quick start

Get the `apprafter` CLI onto your `PATH` — the release binary is the normal path,
no repository checkout required:

```sh
curl -fsSL https://apprafter.dev/install.sh | sh
```

The installer picks the build for your platform, verifies the release
checksum before installing anything, and refuses rather than installing
something it could not verify. Read it first if you prefer —
`curl -fsSL https://apprafter.dev/install.sh -o install.sh`, then
`sh install.sh`. Archives, checksums and the target list are at
[apprafter.dev/download](https://apprafter.dev/download/).

With a cluster running, shipping an application is three commands and one manifest:

```sh
apprafter app scaffold     # writes apprafter/Application.cue for the repo you are in
apprafter app validate     # local cue render check (requires cue on PATH)
apprafter app add          # registers it; Argo CD deploys it and keeps it synced from Git
```

Standing up the cluster itself (provision a Hetzner VDS, bootstrap the platform) is
covered end-to-end in the [operator quickstart](https://docs.apprafter.dev/operator-guide/quickstart/).

Full operator and developer documentation:

- [Operator quickstart](https://docs.apprafter.dev/operator-guide/quickstart/) — provision and bootstrap a Tier-1 cluster.
- [Platform management](https://docs.apprafter.dev/operator-guide/platform-management/) — PlatformStack lifecycle, channels, upgrade and freeze.
- [Migration plans](https://docs.apprafter.dev/operator-guide/migration-plans/) — approve and reject destructive-change gates.
- [Private repos & registries](https://docs.apprafter.dev/dev-guide/private-repos-and-registries/) — registering the credential Argo CD clones with and the node pulls with.
- [Writing Application.cue](https://docs.apprafter.dev/dev-guide/application-cue/) — the CUE manifest format, CMP, and multi-environment patterns.
- [Feature status](https://docs.apprafter.dev/status/) — every user-facing feature, its status, and the phase it lands in.

## Development

Working on AppRafter itself (not just deploying to it) starts from a checkout:

```sh
git clone https://github.com/AppRafter/apprafter
cd apprafter
nix develop          # or open in the VS Code Dev Container
just bootstrap       # install local Git hooks
just lint            # CUE + SPDX + cargo + bun checks
just e2e-up          # local k3d cluster
```

Three setup paths (Nix flake, Dev Container, manual via `mise`) are documented in the
[contributing setup guide](https://docs.apprafter.dev/contributing/setup/).

## License

AppRafter's core is **source-available**; its plugins and documentation are openly licensed:

- **Platform core** (`cli/`, `operator/`, `schemas/`, `manifests/`, `desktop/`) — **FSL-1.1-Apache-2.0**: the Functional Source License, which auto-converts to **Apache 2.0** two years after each release. It permits any use — personal, internal business, and commercial workloads — **except offering AppRafter itself as a managed service to third parties**. Once a release reaches its two-year conversion date, that restriction lifts.
- **Plugins** (`providers/*`, `backstage-plugins/*`, community SDKs) — **MIT** from day one.
- **Documentation** (`docs/`) — **CC-BY-4.0** for prose, **Apache-2.0** for code samples in guides. See [Licensing](./docs/license.md).

See [`LICENSE`](./LICENSE), [`LICENSE-APACHE`](./LICENSE-APACHE), [`LICENSE-MIT`](./LICENSE-MIT), [`LICENSE-CC-BY-4.0`](./LICENSE-CC-BY-4.0), [`NOTICE`](./NOTICE), and ADRs [0001](./docs/adr/0001-license-fsl-1-1-mit.md) (original FSL choice) and [0032](./docs/adr/0032-license-fsl-1-1-apache-2-0.md) (current core license) for the rationale.
