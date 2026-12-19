// SPDX-License-Identifier: MIT
//
// cue-cmp intra-bundle consistency fixture (WI-288) — TWO SharedDatabase
// manifests (pg and redis) in one package sharing one (namespace, name).
//
// Because SharedDatabase covers both `type: "pg"` and `type: "redis"`,
// naming both `atm` in namespace `atm` collides onto a single Kubernetes
// object (`RepeatedResourceWarning` / silent overwrite). Both layers
// must reject it before sync.

package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

pgDb: v1alpha1.#SharedDatabase & {
	metadata: {
		name:      "atm"
		namespace: "atm"
	}
	spec: type: "pg"
}

redisDb: v1alpha1.#SharedDatabase & {
	metadata: {
		name:      "atm"
		namespace: "atm"
	}
	spec: type: "redis"
}
