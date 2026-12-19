// SPDX-License-Identifier: FSL-1.1-Apache-2.0

package platformstack

// Dragonfly operator — the launch-default in-cluster Redis-compatible
// backend (ADR 0042). Always-on at every tier (the operator is a single
// small Deployment); the actual shared `Dragonfly` instances are NOT
// seeded here — the resourceclaim-provisioner (plan.md 2.6-3) creates a
// pool of shared instances lazily on the first matched redis claim, so
// solo clusters with no redis apps pay no Dragonfly-pod cost. The
// matching `redis-integrated` ServiceProvider CR is seeded by
// `service_providers.cue` via the umbrella's templates.
//
// Chart `dragonfly-operator` v1.6.1 bundles operator appVersion v1.6.1
// and installs the `dragonflydb.io/v1alpha1` CRD bundle (kind
// `Dragonfly`, plural `dragonflies`) the 2.6-3 provisioner manages.
// v1.6.1 adds the missing `configmaps` RBAC (upstream PR #543) that
// prevented v1.6.0 from reconciling CRs after adding `Owns(ConfigMap)`,
// while preserving the hardened NetworkPolicy where port 9999 is limited
// strictly to the operator's namespace (closing cross-namespace label
// exposure) and port 6379 to same-namespace peers. The umbrella pairs it
// with `dragonfly-system/apprafter-dragonfly-client-ingress` (sync-wave
// -10, TCP 6379 ingress) so cross-namespace app pods and the provisioner
// keep reaching Redis clients without weakening port 9999. Note: v1.7.0+
// removes operator-managed NetworkPolicies altogether — do not bump past
// v1.6.x without platform-owned port-9999 protection.
_components: "dragonfly-operator": #Component & {
	name:      "dragonfly-operator"
	enabled:   bool | *true
	namespace: "dragonfly-system"
	project:   "platform-providers"
	source: {
		// OCI Helm chart — repoURL is the oci:// registry path; the
		// umbrella renders an Argo CD Application with chart + version.
		repoURL: "ghcr.io/dragonflydb/dragonfly-operator/helm"
		chart:   "dragonfly-operator"
	}
	version: "v1.6.1" // discovered from the upstream chart's Chart.yaml
	values: {
		// 2.16d resource requests/limits for the operator MANAGER
		// container (measured 16Mi → req 16Mi / limit 64Mi, cpu 25m,
		// no cpu limit). The chart nests the manager under `manager.*`
		// (top-level `resources` is NOT read); its default is `{}`
		// (BestEffort) so this seed is what lifts the pod to Burstable.
		// The chart's kube-rbac-proxy sidecar (`rbacProxy.enabled: true`)
		// already ships its own requests+limits, so it is not
		// BestEffort — but its chart-default request was never pinned
		// here, so it stayed out of the 2.16d D2 budget-close (see the
		// `rbacProxy` block below). This sizes the OPERATOR pod
		// only; the shared Dragonfly instances the provisioner creates get
		// their Guaranteed resources from the redis-integrated
		// ServiceProvider config (service_providers.cue).
		manager: resources: {
			requests: {
				cpu:    "25m"
				memory: "16Mi"
			}
			limits: memory: "64Mi"
		}
		// The kube-rbac-proxy sidecar fronts the operator's /metrics endpoint.
		// It is left ENABLED (disabling it exposes metrics unauthenticated),
		// but its upstream default request of 64Mi is four times its measured
		// footprint (live 9Mi on the dogfood cluster 2026-08-21) and nothing
		// currently consumes what it guards — the chart ships
		// `serviceMonitor.rbacProxyMetricsReader.create: false`, so no Prometheus
		// ServiceAccount is bound to it. That 9Mi is a zero-traffic figure —
		// nothing scrapes this endpoint today. Re-measure under load if
		// serviceMonitor is ever enabled. Leaving it at the chart default
		// (see the comment above) is why this sidecar needed its own pin,
		// added here.
		rbacProxy: resources: {
			requests: memory: "16Mi"
			// ADR 0053 §1: platform components get a CPU request and NO CPU
			// limit — CPU is compressible, so a ceiling only adds latency
			// cliffs with no safety benefit. The chart ships
			// `limits.cpu: 500m`; Helm deletes a key whose user-supplied
			// value is null. The `manager` container above already follows
			// this pattern.
			limits: cpu: null
		}
	}

	// Operator + its CRD bundle must exist before any ServiceProvider CR
	// or (later) the lazily-created shared Dragonfly instances reference
	// the `Dragonfly` kind.
	syncWave: -5

	ignoreDifferences: [{
		group: "apps"
		kind:  "Deployment"
		jsonPointers: ["/status/terminatingReplicas"]
	}]
}
