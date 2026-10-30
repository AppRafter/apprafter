// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { H1AccessFixtures } from "../H1AccessFixtures";
export const H1_ACCESS_FIXTURES = {
  "at": 1700000000000,
  "fence": {
    "causes": [],
    "code": "apprafter::desktop::outside_sandbox",
    "fields": {},
    "help": null,
    "message": "This development build reads clusters only of a store inside APPRAFTER_SANDBOX."
  },
  "reaches": {
    "failed": {
      "error": {
        "causes": [],
        "code": "apprafter::cluster::kube_failed",
        "fields": {
          "kind": "other"
        },
        "help": null,
        "message": "the cluster API request failed (other): fixture: the cluster API request failed for another reason"
      },
      "status": "failed"
    },
    "no_cluster_not_cached": {
      "status": "no_cluster",
      "why": "not_cached"
    },
    "no_cluster_not_provisioned": {
      "status": "no_cluster",
      "why": "not_provisioned"
    },
    "not_bootstrapped": {
      "status": "not_bootstrapped"
    },
    "reached": {
      "status": "reached"
    },
    "store_refused": {
      "error": {
        "causes": [],
        "code": "apprafter::secrets::age_key_missing",
        "fields": {
          "path": "fixture-store/age.key"
        },
        "help": null,
        "message": "no age key at fixture-store/age.key; the cached secrets cannot be decrypted"
      },
      "status": "store_refused"
    },
    "tool_missing": {
      "error": {
        "causes": [],
        "code": "apprafter::env::tool_not_found",
        "fields": {
          "neededBy": "cluster reads",
          "purpose": "read the cluster",
          "tool": "kubectl"
        },
        "help": "AppRafter needs kubectl on PATH: install it with your usual package manager.\n\nNothing was sent anywhere and no credential was used: this check runs before any work starts, so trying again after installing is safe.",
        "message": "`kubectl` is required by `cluster reads` (read the cluster) but is not on PATH"
      },
      "status": "tool_missing"
    },
    "unauthorized": {
      "error": {
        "causes": [],
        "code": "apprafter::cluster::kube_failed",
        "fields": {
          "kind": "unauthorized"
        },
        "help": null,
        "message": "the cluster API request failed (unauthorized): fixture: the cached credential no longer opens the cluster"
      },
      "status": "unauthorized"
    },
    "unreachable": {
      "error": {
        "causes": [],
        "code": "apprafter::cluster::kube_failed",
        "fields": {
          "kind": "unreachable"
        },
        "help": null,
        "message": "the cluster API request failed (unreachable): fixture: the cluster API request got no answer"
      },
      "status": "unreachable"
    }
  },
  "target": "fixture-prod"
} satisfies H1AccessFixtures;
