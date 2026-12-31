// SPDX-License-Identifier: FSL-1.1-Apache-2.0

package v1alpha1

// ExternalSurface declares the platform-managed external contour:
// git host, container registry, access plane, synthetic monitoring,
// backups, notifications. See spec.md §3.5 and phase 4.1.
#ExternalSurface: {
	#TypeMeta
	kind:     "ExternalSurface"
	metadata: #ObjectMeta
	spec: {
		git?: {
			provider: string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			url:      string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			backups?: {
				to:       string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
				schedule: string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
		} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")

		registry?: {
			provider:   string                  @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			url:        string                  @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			retention?: string                  @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			signing?:   "required" | "optional" @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
		} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")

		access?: {
			provider: string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			network?: string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
		} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")

		syntheticMonitoring?: {
			provider:  string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			location?: string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			endpoints?: [...string] @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
		} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")

		backups?: {
			destination: string                  @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			retention?:  string                  @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			encryption?: "required" | "optional" @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
		} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")

		notifications?: {
			providers: [...string] @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			smtp?: {
				host: string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
				from: string @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
			} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
		} @mp(defer, reason="ExternalSurface controller not yet wired (Phase 4.1)")
	}
}
