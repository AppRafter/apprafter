// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { D5FixturePack } from "../D5FixturePack";
export const D5_FIXTURES = {
  "at": 1700000000000,
  "node": {
    "node-active-full": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": null,
          "swap": {
            "failSwapOn": {
              "status": "known",
              "value": "false"
            },
            "gomemlimit": {
              "status": "known",
              "value": "2GiB"
            },
            "kubeletVersion": {
              "status": "known",
              "value": "v1.35.5+k3s1"
            },
            "nodeName": "solo-1",
            "provisionBreadcrumb": {
              "status": "known",
              "value": "applied: /swapfile 4G, swappiness 10"
            },
            "sshAvailable": true,
            "state": {
              "size": "4G",
              "status": "active"
            },
            "swapBehavior": {
              "status": "known",
              "value": "NoSwap"
            },
            "swapCapacity": {
              "status": "known",
              "value": "4294967296"
            },
            "swapon": {
              "status": "known",
              "value": "/swapfile file 4G 0B -2"
            },
            "swappiness": {
              "status": "known",
              "value": "10"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-api-active-ssh-unavailable": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "kind": "unreachable",
            "line": "ssh: connect to host solo-1 port 22: Connection refused"
          },
          "swap": {
            "failSwapOn": {
              "status": "known",
              "value": "false"
            },
            "gomemlimit": {
              "status": "unknown"
            },
            "kubeletVersion": {
              "status": "known",
              "value": "v1.35.5+k3s1"
            },
            "nodeName": "solo-1",
            "provisionBreadcrumb": {
              "status": "unknown"
            },
            "sshAvailable": false,
            "state": {
              "size": null,
              "status": "active"
            },
            "swapBehavior": {
              "status": "known",
              "value": "NoSwap"
            },
            "swapCapacity": {
              "status": "known",
              "value": "4294967296"
            },
            "swapon": {
              "status": "unknown"
            },
            "swappiness": {
              "status": "unknown"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-kube-unavailable-ssh-active": {
      "result": {
        "report": {
          "apiUnread": {
            "kind": "not_reached",
            "reach": {
              "status": "no_cluster",
              "why": "not_cached"
            }
          },
          "configUnread": null,
          "sshUnread": null,
          "swap": {
            "failSwapOn": {
              "status": "unknown"
            },
            "gomemlimit": {
              "status": "known",
              "value": "2GiB"
            },
            "kubeletVersion": {
              "status": "unknown"
            },
            "nodeName": "solo-1",
            "provisionBreadcrumb": {
              "status": "known",
              "value": "applied: /swapfile 4G, swappiness 10"
            },
            "sshAvailable": true,
            "state": {
              "size": "4G",
              "status": "active"
            },
            "swapBehavior": {
              "status": "unknown"
            },
            "swapCapacity": {
              "status": "unknown"
            },
            "swapon": {
              "status": "known",
              "value": "/swapfile file 4G 0B -2"
            },
            "swappiness": {
              "status": "known",
              "value": "10"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-no-address": {
      "result": {
        "serverId": 7,
        "status": "no_address"
      },
      "status": "completed"
    }
  },
  "platform": {
    "platform-no-stack": {
      "at": 1700000000000,
      "reach": {
        "status": "not_bootstrapped"
      },
      "report": {
        "stack": null
      }
    },
    "platform-stack": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "stack": {
          "autoUpgrade": false,
          "channel": "stable",
          "components": {
            "rows": [],
            "versionsReported": false
          },
          "defaults": {
            "autoscale": null,
            "defaultEnvironment": null
          },
          "history": [
            {
              "appliedAt": "2023-11-11T22:13:20Z",
              "outcome": "succeeded",
              "version": "1.4.2"
            },
            {
              "appliedAt": "2023-11-02T22:13:20Z",
              "outcome": "succeeded",
              "version": "1.3.7"
            }
          ],
          "pin": null,
          "tier": 1,
          "view": {
            "backups": {
              "enabled": false,
              "lastPrune": null,
              "operatorReports": true
            },
            "conditions": [
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Healthy",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Healthy",
                "status": "True",
                "type": "Ready"
              },
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Synced",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Synced",
                "status": "True",
                "type": "Synced"
              },
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "no newer release on channel stable",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "UpToDate",
                "status": "False",
                "type": "UpgradeAvailable"
              }
            ],
            "versions": {
              "available": "1.4.2",
              "current": "1.4.2",
              "lastUpstreamCheck": "2023-11-14T19:13:20Z",
              "target": "1.4.2"
            }
          }
        }
      }
    }
  },
  "status": {
    "status-backups-failing": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "apps": {
          "status": "read",
          "value": {
            "checked": 1,
            "namingFailed": false,
            "pinned": [],
            "problems": [],
            "windowHours": 24
          }
        },
        "backups": {
          "enabled": true,
          "health": {
            "checkVerdict": false,
            "reason": "RunnerOOMKilled",
            "since": "2023-11-14T19:13:20Z",
            "status": "failing"
          },
          "retention": {
            "attention": true,
            "condition": {
              "lastTransition": "2023-11-05T22:13:20Z",
              "message": "the last prune failed",
              "notCurrent": false,
              "polarity": "reported_elsewhere",
              "reason": "PruneFailed",
              "status": "False",
              "type": "BackupRetention"
            },
            "lastPrune": null
          }
        },
        "plans": {
          "status": "read",
          "value": {
            "plans": []
          }
        },
        "platform": {
          "status": "read",
          "value": {
            "backups": {
              "enabled": true,
              "lastPrune": null,
              "operatorReports": true
            },
            "conditions": [
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Healthy",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Healthy",
                "status": "True",
                "type": "Ready"
              },
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Synced",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Synced",
                "status": "True",
                "type": "Synced"
              },
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "no newer release on channel stable",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "UpToDate",
                "status": "False",
                "type": "UpgradeAvailable"
              },
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "the backup runner was killed at its memory limit",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "RunnerOOMKilled",
                "status": "False",
                "type": "BackupHealthy"
              },
              {
                "lastTransition": "2023-11-05T22:13:20Z",
                "message": "the last prune failed",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "PruneFailed",
                "status": "False",
                "type": "BackupRetention"
              }
            ],
            "versions": {
              "available": "1.4.2",
              "current": "1.4.2",
              "lastUpstreamCheck": "2023-11-14T19:13:20Z",
              "target": "1.4.2"
            }
          }
        },
        "reach": {
          "status": "reached"
        },
        "summary": {
          "approvals": 0,
          "health": "failing",
          "nodeDiskPressure": false,
          "platformVersion": "1.4.2",
          "problemApps": 0,
          "upgradeAvailable": null
        },
        "target": {
          "clusterName": "fixture-cluster",
          "name": "fixture-prod",
          "provider": "hetzner-cloud",
          "tier": "tier-1"
        }
      }
    },
    "status-healthy": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "apps": {
          "status": "read",
          "value": {
            "checked": 1,
            "namingFailed": false,
            "pinned": [],
            "problems": [],
            "windowHours": 24
          }
        },
        "backups": {
          "enabled": false,
          "health": null,
          "retention": null
        },
        "plans": {
          "status": "read",
          "value": {
            "plans": []
          }
        },
        "platform": {
          "status": "read",
          "value": {
            "backups": {
              "enabled": false,
              "lastPrune": null,
              "operatorReports": true
            },
            "conditions": [
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Healthy",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Healthy",
                "status": "True",
                "type": "Ready"
              },
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Synced",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Synced",
                "status": "True",
                "type": "Synced"
              },
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "no newer release on channel stable",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "UpToDate",
                "status": "False",
                "type": "UpgradeAvailable"
              }
            ],
            "versions": {
              "available": "1.4.2",
              "current": "1.4.2",
              "lastUpstreamCheck": "2023-11-14T19:13:20Z",
              "target": "1.4.2"
            }
          }
        },
        "reach": {
          "status": "reached"
        },
        "summary": {
          "approvals": 0,
          "health": "ok",
          "nodeDiskPressure": false,
          "platformVersion": "1.4.2",
          "problemApps": 0,
          "upgradeAvailable": null
        },
        "target": {
          "clusterName": "fixture-cluster",
          "name": "fixture-prod",
          "provider": "hetzner-cloud",
          "tier": "tier-1"
        }
      }
    },
    "status-platform-forbidden": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "apps": {
          "status": "read",
          "value": {
            "checked": 0,
            "namingFailed": false,
            "pinned": [],
            "problems": [],
            "windowHours": 24
          }
        },
        "backups": null,
        "plans": {
          "status": "read",
          "value": {
            "plans": []
          }
        },
        "platform": {
          "error": {
            "causes": [],
            "code": "apprafter::cluster::kubectl_failed",
            "fields": {
              "detail": "Error from server (Forbidden): platformstacks.apprafter.io \"default\" is forbidden",
              "kind": "forbidden"
            },
            "help": null,
            "message": "kubectl get platformstack failed (exit Some(1)): Error from server (Forbidden): platformstacks.apprafter.io \"default\" is forbidden"
          },
          "status": "not_read"
        },
        "reach": {
          "status": "reached"
        },
        "summary": {
          "approvals": 0,
          "health": "attention",
          "nodeDiskPressure": false,
          "platformVersion": null,
          "problemApps": 0,
          "upgradeAvailable": null
        },
        "target": {
          "clusterName": "fixture-cluster",
          "name": "fixture-prod",
          "provider": "hetzner-cloud",
          "tier": "tier-1"
        }
      }
    },
    "status-unreachable": {
      "at": 1700000000000,
      "reach": {
        "error": {
          "causes": [],
          "code": "apprafter::cluster::kube_failed",
          "fields": {
            "kind": "unreachable"
          },
          "help": null,
          "message": "the cluster API request failed (unreachable): no answer within 12 s"
        },
        "status": "unreachable"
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
          "error": {
            "causes": [],
            "code": "apprafter::cluster::kube_failed",
            "fields": {
              "kind": "unreachable"
            },
            "help": null,
            "message": "the cluster API request failed (unreachable): no answer within 12 s"
          },
          "status": "not_read"
        },
        "reach": {
          "error": {
            "causes": [],
            "code": "apprafter::cluster::kube_failed",
            "fields": {
              "kind": "unreachable"
            },
            "help": null,
            "message": "the cluster API request failed (unreachable): no answer within 12 s"
          },
          "status": "unreachable"
        },
        "summary": {
          "approvals": null,
          "health": "failing",
          "nodeDiskPressure": false,
          "platformVersion": null,
          "problemApps": null,
          "upgradeAvailable": null
        },
        "target": {
          "clusterName": "fixture-cluster",
          "name": "fixture-prod",
          "provider": "hetzner-cloud",
          "tier": "tier-1"
        }
      }
    },
    "status-upgrade-available": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "apps": {
          "status": "read",
          "value": {
            "checked": 1,
            "namingFailed": false,
            "pinned": [],
            "problems": [],
            "windowHours": 24
          }
        },
        "backups": {
          "enabled": false,
          "health": null,
          "retention": null
        },
        "plans": {
          "status": "read",
          "value": {
            "plans": []
          }
        },
        "platform": {
          "status": "read",
          "value": {
            "backups": {
              "enabled": false,
              "lastPrune": null,
              "operatorReports": true
            },
            "conditions": [
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Healthy",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Healthy",
                "status": "True",
                "type": "Ready"
              },
              {
                "lastTransition": "2023-11-11T22:13:20Z",
                "message": "the platform Application is Synced",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Synced",
                "status": "True",
                "type": "Synced"
              },
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "no newer release on channel stable",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "UpToDate",
                "status": "False",
                "type": "UpgradeAvailable"
              }
            ],
            "versions": {
              "available": "1.5.0",
              "current": "1.4.2",
              "lastUpstreamCheck": "2023-11-14T19:13:20Z",
              "target": "1.4.2"
            }
          }
        },
        "reach": {
          "status": "reached"
        },
        "summary": {
          "approvals": 0,
          "health": "ok",
          "nodeDiskPressure": false,
          "platformVersion": "1.4.2",
          "problemApps": 0,
          "upgradeAvailable": "1.5.0"
        },
        "target": {
          "clusterName": "fixture-cluster",
          "name": "fixture-prod",
          "provider": "hetzner-cloud",
          "tier": "tier-1"
        }
      }
    }
  },
  "top": {
    "top-measured-with-other": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "report": {
          "buckets": [
            {
              "bucket": "platform",
              "totals": {
                "cpuRequest": 100,
                "cpuUse": 3,
                "diskRequest": 0,
                "diskUse": 524288,
                "memRequest": 134217728,
                "memUse": 20971520,
                "pods": 1
              }
            },
            {
              "bucket": "integrated",
              "totals": {
                "cpuRequest": 250,
                "cpuUse": 3,
                "diskRequest": 0,
                "diskUse": 524288,
                "memRequest": 536870912,
                "memUse": 20971520,
                "pods": 1
              }
            },
            {
              "bucket": "applications",
              "totals": {
                "cpuRequest": 100,
                "cpuUse": 3,
                "diskRequest": 0,
                "diskUse": 524288,
                "memRequest": 134217728,
                "memUse": 20971520,
                "pods": 2
              }
            },
            {
              "bucket": "other",
              "totals": {
                "cpuRequest": 25,
                "cpuUse": 3,
                "diskRequest": 0,
                "diskUse": 524288,
                "memRequest": 33554432,
                "memUse": 20971520,
                "pods": 1
              }
            }
          ],
          "cpuMemAbsent": null,
          "diskAbsent": null,
          "nodes": [
            {
              "cordoned": false,
              "cpu": {
                "allocatable": 1900,
                "capacity": 2000,
                "free": 1487,
                "inUse": 413,
                "requested": 425,
                "schedulable": 1475
              },
              "disk": {
                "allocatable": 39492531133,
                "capacity": 41567956992,
                "free": 27924774845,
                "inUse": 11567756288,
                "requested": 0,
                "schedulable": 39492531133
              },
              "memory": {
                "allocatable": 3465031680,
                "capacity": 4002426880,
                "free": 2176541696,
                "inUse": 1288489984,
                "requested": 771751936,
                "schedulable": 2693279744
              },
              "name": "solo-1",
              "ready": true
            }
          ],
          "otherNamespaces": [
            "skunkworks"
          ],
          "total": {
            "cpuRequest": 475,
            "cpuUse": 12,
            "diskRequest": 0,
            "diskUse": 2097152,
            "memRequest": 838860800,
            "memUse": 83886080,
            "pods": 5
          },
          "unsampledDisk": 0,
          "unsampledUsage": 0,
          "unscheduled": 1
        },
        "status": "report"
      }
    },
    "top-no-node-list": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "status": "no_node_list"
      }
    },
    "top-no-nodes": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "status": "no_nodes"
      }
    },
    "top-store-refused": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
    },
    "top-unmeasured-with-other": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "report": {
          "buckets": [
            {
              "bucket": "platform",
              "totals": {
                "cpuRequest": 100,
                "cpuUse": null,
                "diskRequest": 0,
                "diskUse": null,
                "memRequest": 134217728,
                "memUse": null,
                "pods": 1
              }
            },
            {
              "bucket": "integrated",
              "totals": {
                "cpuRequest": 250,
                "cpuUse": null,
                "diskRequest": 0,
                "diskUse": null,
                "memRequest": 536870912,
                "memUse": null,
                "pods": 1
              }
            },
            {
              "bucket": "applications",
              "totals": {
                "cpuRequest": 50,
                "cpuUse": null,
                "diskRequest": 0,
                "diskUse": null,
                "memRequest": 67108864,
                "memUse": null,
                "pods": 1
              }
            },
            {
              "bucket": "other",
              "totals": {
                "cpuRequest": 25,
                "cpuUse": null,
                "diskRequest": 0,
                "diskUse": null,
                "memRequest": 33554432,
                "memUse": null,
                "pods": 1
              }
            }
          ],
          "cpuMemAbsent": "Error from server (NotFound): the server could not find the requested resource",
          "diskAbsent": "solo-1: Error from server (NotFound): the server could not find the requested resource",
          "nodes": [
            {
              "cordoned": false,
              "cpu": {
                "allocatable": 1900,
                "capacity": 2000,
                "free": null,
                "inUse": null,
                "requested": 425,
                "schedulable": 1475
              },
              "disk": {
                "allocatable": 39492531133,
                "capacity": 41567956992,
                "free": null,
                "inUse": null,
                "requested": 0,
                "schedulable": 39492531133
              },
              "memory": {
                "allocatable": 3465031680,
                "capacity": 4002426880,
                "free": null,
                "inUse": null,
                "requested": 771751936,
                "schedulable": 2693279744
              },
              "name": "solo-1",
              "ready": true
            }
          ],
          "otherNamespaces": [
            "skunkworks"
          ],
          "total": {
            "cpuRequest": 425,
            "cpuUse": null,
            "diskRequest": 0,
            "diskUse": null,
            "memRequest": 771751936,
            "memUse": null,
            "pods": 4
          },
          "unsampledDisk": 0,
          "unsampledUsage": 0,
          "unscheduled": 0
        },
        "status": "report"
      }
    }
  }
} satisfies D5FixturePack;
