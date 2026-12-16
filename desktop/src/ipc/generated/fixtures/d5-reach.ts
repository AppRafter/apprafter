// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { D5ReachFixtures } from "../D5ReachFixtures";
export const D5_REACH_FIXTURES = {
  "at": 1700000000000,
  "serverType": {
    "target-show-server-type": "cx22"
  },
  "status": {
    "status-open-not-provisioned": {
      "at": 1700000000000,
      "reach": {
        "status": "no_cluster",
        "why": "not_provisioned"
      },
      "report": {
        "apps": {
          "status": "not_checked"
        },
        "backups": null,
        "plans": {
          "status": "not_checked"
        },
        "platform": {
          "status": "not_checked"
        },
        "reach": {
          "status": "no_cluster",
          "why": "not_provisioned"
        },
        "summary": {
          "approvals": null,
          "health": "unknown",
          "nodeDiskPressure": false,
          "platformVersion": null,
          "problemApps": null,
          "upgradeAvailable": null
        },
        "target": {
          "clusterName": null,
          "name": "fixture-solo",
          "provider": null,
          "tier": "solo"
        }
      }
    }
  }
} satisfies D5ReachFixtures;
