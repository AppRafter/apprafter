// SPDX-License-Identifier: FSL-1.1-Apache-2.0

package platformstack

// `_loaderValues` exposes the subset of values the CLI loader
// (`apprafter cluster-bootstrap`) needs to install Cilium +
// Argo CD before Argo CD takes over reconciliation from the
// platform-stack chart. The CLI's `build.rs` reads these
// fields at compile time via `cue export -e _loaderValues.<comp>`
// and emits Rust `const &str` constants the loader uses
// verbatim.
//
// Schema: each component carries
//   - `chartVersion`: upstream Helm chart version (`--version`
//     arg to `helm install`)
//   - `values`: subset of Helm values the loader install
//     passes via `helm install -f`
//
// Why hidden (`_` prefix): operators don't override these. The
// loader is an internal CLI implementation detail; chart
// users interact through `_components.*.values` overlays
// instead.
//
// Walk-fix #6 (v0.1.103) surfaced the duplication-as-drift
// class: `component_cilium.cue` carried `k8sServiceHost:
// "auto"` while the CLI loader carried `"127.0.0.1"`; Argo
// CD applied the chart values on top of the loader's
// Deployment and cilium-operator crashed with `KUBERNETES_SERVICE_HOST=auto`.
// The invariant below makes that crash impossible by
// construction — chart values ≡ loader values for Cilium.
//
// Argo CD differs: the chart adds adopt-time extras on top
// of the loader subset (cue-cmp sidecar in
// `repoServer.extraContainers`, the `cue-cmp-plugin-config`
// ConfigMap in `extraObjects`) that the CLI loader does NOT
// need on first install — Argo CD has to be running first
// before it can pull the chart that defines them. So the
// chart's `component_argocd.cue` derives its `values:` as
// `_loaderValues.argocd.values & { ...sidecar extras... }` —
// unification, not equality. There is no invariant assertion
// for Argo CD; the `& {…}` pattern at the call site already
// encodes the subset relationship.
_loaderValues: {
	cilium: {
		// Upstream Cilium chart version. Bumped in lockstep
		// with Cilium support work (single source per
		// CLAUDE.md "one way to do things").
		chartVersion: "1.19.12"
		// Cilium values — the loader subset of the chart's
		// component values.
		//
		// The literal lives here (not in `component_cilium.cue`)
		// so `build.rs` can lift it via
		// `cue export -e _loaderValues.cilium.values`.
		// `component_cilium.cue` derives its `values:` as
		// `_loaderValues.cilium.values & { ...gateway extras... }`
		// — unification, not equality (mirrors Argo CD below).
		//
		// Field order matches the pre-refactor `component_cilium.cue`
		// `values:` block so YAML export round-trips byte-equivalent
		// (CUE preserves declaration order on export).
		values: {
			kubeProxyReplacement: bool | *true
			k8sServiceHost:       string | *"127.0.0.1"
			k8sServicePort:       int | *6443
			ipv4: enabled:      bool | *true
			ipv6: enabled:      bool | *true
			ipam: mode:         string | *"kubernetes"
			hubble: enabled:    bool | *false
			operator: replicas: int | *1
		}
	}

	argocd: {
		// Upstream Argo CD chart version (argo/argo-cd
		// from https://argoproj.github.io/argo-helm).
		// 10.20.14 ships Argo CD v3.6.7 (fixes CVE-2026-159564,
		// CVE-2026-55797, CVE-2026-159537).
		chartVersion: "10.20.14"
		// Argo CD values — strict subset of `_components.argocd.values`.
		// The chart adds the cue-cmp sidecar + its ConfigMap on
		// top via `& { ... }`; loader doesn't ship those.
		//
		// Field order matches the pre-refactor `component_argocd.cue`
		// `values:` block so YAML export round-trips byte-equivalent
		// (CUE preserves declaration order on export).
		values: {
			// Chart 10.x flipped `global.networkPolicy.create` default
			// false -> true; upstream README explicitly advises Cilium
			// users to disable it. AppRafter is Cilium-only and owns
			// network policy via its own manifests and operator.
			global: networkPolicy: create: false
			controller: replicas: 1
			"redis-ha": enabled:  false
			server: replicas:     1
			server: service: type: "ClusterIP"
			applicationSet: replicaCount: 1
			notifications: enabled:       false
			dex: enabled:                 false
			configs: {
				// Argo CD 3.0 stopped persisting `.status.resources[].health`
				// in the Application CR (moved to Redis only). CLI
				// `app list` (HEALTH column) and `app status --resources`
				// both read `.status.resources[].health` directly from the
				// CR, so persistence must stay explicitly enabled.
				params: "controller.resource.health.persist": "true"
				repositories: apprafter: {
					url:       "ghcr.io/apprafter"
					type:      "helm"
					enableOCI: "true"
				}
				// Second OCI repo for the operator + admission-webhook
				// Helm charts, kept OUT of the org root. The charts
				// share a name with their container images
				// (`apprafter-operator`, `apprafter-admission-webhook`);
				// pushing a chart to `ghcr.io/apprafter/<name>:<ver>`
				// with `<ver>` equal to the image tag overwrites the
				// image with the chart .tgz (the pod then crash-loops
				// `exec: "/<name>": no such file`). Charts therefore
				// publish to `ghcr.io/apprafter/charts/<name>` and the
				// components point their `repoURL` here. Argo CD
				// matches the repository by exact `repoURL`, so this
				// dedicated registration is required for the
				// `enableOCI` treatment on the sub-path.
				repositories: "apprafter-charts": {
					url:       "ghcr.io/apprafter/charts"
					type:      "helm"
					enableOCI: "true"
				}
				// Dragonfly operator chart (`component_dragonfly-operator.cue`,
				// plan.md 2.6-1) is an OCI Helm chart at
				// `ghcr.io/dragonflydb/dragonfly-operator/helm`. Argo CD
				// does NOT infer OCI from the URL scheme — without this
				// `enableOCI: "true"` registration the `dragonfly-operator`
				// Application's `helm pull` is malformed for an OCI registry
				// and fails at runtime (same class as the apprafter charts
				// above). Registered here so it flows to BOTH the CLI loader
				// install (`build.rs` lifts `_loaderValues.argocd.values`)
				// and the steady-state umbrella sync (`component_argocd.cue`
				// unifies the same block into `argocd-cm`).
				repositories: "dragonfly-operator": {
					url:       "ghcr.io/dragonflydb/dragonfly-operator/helm"
					type:      "helm"
					enableOCI: "true"
				}
				// `_appProjects` — shared source of truth between
				// the loader install (this block) and the
				// umbrella's `templates/appprojects.yaml`
				// manifest renderer. Walk-fix #2 post-B.1.79a
				// (v0.1.146 / chart 0.1.41): keeping both sites
				// guarantees AppProjects exist (a) on initial
				// `apprafter cluster-bootstrap` before any
				// umbrella sync has run, AND (b) on every
				// subsequent umbrella sync via standalone
				// manifests at sync-wave -30. Each definition
				// is byte-identical between the two paths.
				projects: _appProjects

				// THE SYNC WAVES DO NOT WORK WITHOUT THIS.
				//
				// Argo CD removed the health assessment of
				// `argoproj.io/Application` in 1.8 (argoproj/argo-cd#3781)
				// and never replaced it (including v3.x): gitops-engine
				// treats a resource with NO health assessment as complete
				// the moment its apply succeeds, so a wave containing only
				// child Applications finishes instantly and the next wave
				// starts after the bare `ARGOCD_SYNC_WAVE_DELAY` (2s). Argo CD's own
				// operator manual prescribes exactly this Lua script for
				// "app-of-apps pattern and orchestrating synchronization
				// using sync waves".
				//
				// What that cost us, measured on a real kind+Cilium cluster
				// (`e2e/gateway-order-probe.sh`): `cilium` (wave -20) rolled
				// its pods at 14:40:12-14 and `gateway-api-crds` (wave -25)
				// created the CRDs at 14:40:15 — two seconds LATE. The
				// cilium-operator logged `Required GatewayAPI resources are
				// not found` and never registered its Gateway API
				// controller, so no Gateway ever reached Programmed — while
				// every Argo CD Application reported Synced/Healthy. Which
				// side of that boundary wins is a coin flip between a git
				// clone of kubernetes-sigs/gateway-api and a helm pull of
				// the cilium chart; the nightly Hetzner e2e and the
				// kind+Cilium networkpolicy e2e lost it on every run.
				//
				// This lives in the LOADER values, not only in
				// `component_argocd.cue`, because the FIRST root sync — the
				// one that decides the -25/-20 order — runs under the Argo
				// CD that `cluster-bootstrap` helm-installs, before the
				// `argocd` component has adopted anything. The component
				// inherits it for free: its `values` are
				// `_loaderValues.argocd.values & {…}`.
				//
				// DO NOT DELETE THIS AS DEAD. It has been deleted once, and
				// the reasoning was sound for the thing it was judged on.
				// `argoproj.io_Application` was added in 0.2.26 (a26fe6f) to
				// render an ADR 0048 "platform update pending approval"
				// banner on the ROOT app's tile, and removed in 0.2.30
				// (5b69f41) once a kind+Argo experiment disproved that:
				// Argo applies the customization only to Applications that
				// appear as CHILDREN in another app's tree, never to a
				// top-level app's own tile. True, and it is exactly why the
				// key belongs here — the wave gate reads CHILD health, which
				// is the half that always worked. That banner script carried
				// the same `obj.status.health.status` fall-through as this
				// one, so from 0.2.26 to 0.2.29 the waves quietly ordered and
				// from 0.2.30 they quietly stopped; it was never in the
				// loader, so a FRESH bootstrap raced either way.
				//
				// What a child Application carrying health changes, since
				// the root tile is a worst-of aggregate over its managed
				// `.status.resources`. The root `platform` App reports
				// Healthy only once every component really is — that is the
				// point, it is the false-positive Healthy window
				// `cluster-bootstrap` step 4c already works around — but a
				// component stuck Degraded now holds every LATER wave rather
				// than being stepped over, which is correct GitOps and a
				// wider blast radius than before. And the ADR 0048 anchor
				// ConfigMap's `Suspended` can now be masked by any child
				// that is merely Progressing: the same masking limit already
				// documented on the pin branch in `component_argocd.cue`,
				// with more ways to trigger it.
				cm: "resource.customizations.health.argoproj.io_Application": """
					hs = {}
					hs.status = "Progressing"
					hs.message = ""
					if obj.status ~= nil then
					  if obj.status.health ~= nil then
					    hs.status = obj.status.health.status
					    if obj.status.health.message ~= nil then
					      hs.message = obj.status.health.message
					    end
					  end
					end
					return hs
					"""
			}
			repoServer: replicas: 1
		}
	}
}

// B.1.71 (1.83a update): the loader subset is the literal above;
// `component_cilium.cue` derives the chart's cilium values as
// `_loaderValues.cilium.values & { gatewayAPI/l2announcements/
// externalIPs: enabled }` — the Argo-managed component carries
// the gateway/L2 extras the CLI loader does NOT need on first
// install (gatewayAPI requires the upstream Gateway API CRDs,
// which the bootstrap installs only after Cilium is up). So
// there is NO cilium equality assertion here, exactly like
// Argo CD: the `& {…}` at the component call site already
// encodes the subset relationship, and the loader export stays
// byte-identical to the v0.1.x bootstrap install (no CLI change).

// B.1.71b invariant: chart's Argo CD upstream chart version IS
// the loader's chart version. Single source of truth.
// (Cilium's version is declared inline in component_cilium.cue
// as `version: _loaderValues.cilium.chartVersion` to preserve
// YAML export field order.)
_components: argocd: version: _loaderValues.argocd.chartVersion
