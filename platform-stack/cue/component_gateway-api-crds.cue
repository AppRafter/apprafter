// SPDX-License-Identifier: FSL-1.1-Apache-2.0

package platformstack

// Upstream Gateway API CRDs (EXPERIMENTAL channel). These MUST exist
// before Cilium reconciles `gatewayAPI.enabled: true` — the Cilium
// agent fails to register its Gateway API controller when the
// `gateway.networking.k8s.io` CRDs are absent. So this component
// syncs at wave -25, strictly BEFORE cilium (-20).
//
// We ship the EXPERIMENTAL channel (a strict SUPERSET of standard:
// it adds TCPRoute/UDPRoute and experimental x-k8s policies) for
// upgrade continuity from 1.16.x–1.19.x and to preserve the kustomize
// source. At Gateway API v1.6.3, `TLSRoute`, `BackendTLSPolicy`, and
// `ReferenceGrant` are all `v1` and ship in BOTH channels; Cilium
// 1.20.6's `RequiredGVKs` requires all seven `gateway.networking.k8s.io/v1`
// CRDs (`GatewayClass`, `Gateway`, `HTTPRoute`, `GRPCRoute`, `TLSRoute`,
// `ReferenceGrant`, `BackendTLSPolicy`).
//
// ONE-WAY DOOR: Gateway API v1.6.3 ships
// `gateway.networking.k8s.io_vap_safeupgrades.yaml` (a
// `ValidatingAdmissionPolicy` + Binding named
// `safe-upgrades.gateway.networking.k8s.io`). Once installed, Kubernetes
// admission DENIES rolling `gateway.networking.k8s.io` CRDs back to
// `v1.0..v1.4` (`platform-stack <= 0.2.90`). Recover forward rather
// than rolling back across `0.2.91`.
//
// How the CRDs arrive in each case:
//
//   - New clusters: the CLI loader (`cluster-bootstrap`) installs a
//     minimal Cilium first (its loader values export carries NO
//     gatewayAPI/L2 keys — see `component_cilium.cue`), then hands
//     off to Argo CD. Argo applies this component at -25, the
//     upstream CRDs land, and the wave -20 cilium Application then
//     upgrades Cilium to the full gateway-enabled values.
//   - Existing clusters: this is how the CRDs arrive — the platform
//     auto-update rolls out the new platform-stack version and Argo
//     reconciles this Application into the cluster.
//
// Source is a Git path (not Helm): `config/crd/experimental` under
// the upstream `gateway-api` repo at tag v1.6.3. That directory carries
// a `kustomization.yaml`, so Argo CD renders it via kustomize (including
// `safe-upgrades.gateway.networking.k8s.io`). `version` (→ Argo
// targetRevision) is the upstream git tag and tracks
// `GATEWAY_API_VERSION` in `cli-providers::k8s::kubectl`.
_components: "gateway-api-crds": #Component & {
	name:      "gateway-api-crds"
	namespace: "default" // CRDs are cluster-scoped; namespace is nominal (Argo requires one)
	source: {
		repoURL: "https://github.com/kubernetes-sigs/gateway-api"
		path:    "config/crd/experimental" // experimental channel: kept for continuity + kustomization at v1.6.3 (one-way door via vap_safeupgrades)
	}
	version:  "v1.6.3" // upstream git tag → Argo targetRevision; matches gateway_api_crds_url() in cli-providers
	syncWave: -25      // BEFORE cilium (-20)
	values: {} // non-helm (git directory source) — empty values so the template's lookup doesn't choke
}
