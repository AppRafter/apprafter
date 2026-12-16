// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { D5MatrixFixtures } from "../D5MatrixFixtures";
export const D5_MATRIX_FIXTURES = {
  "at": 1700000000000,
  "node": {
    "node-api-forbidden-ssh-active": {
      "result": {
        "report": {
          "apiUnread": {
            "error": {
              "causes": [],
              "code": "apprafter::cluster::kubectl_failed",
              "fields": {
                "detail": "Error from server (Forbidden): nodes is forbidden",
                "kind": "forbidden"
              },
              "help": null,
              "message": "kubectl get nodes failed (exit Some(1)): Error from server (Forbidden): nodes is forbidden"
            },
            "kind": "forbidden"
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
    "node-config-unread": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": "Error from server (InternalError): an error on the server (\"\") has prevented the request from succeeding",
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
              "status": "unknown"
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
    "node-name-other": {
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
            "nodeName": "solo-2",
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
    "node-ssh-failed": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "exit": 255,
            "kind": "failed",
            "line": "ssh: exchanged no banner"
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
    "node-ssh-host-key-changed": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "kind": "host_key_changed"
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
    "node-ssh-host-unknown": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "kind": "host_unknown"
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
    "node-ssh-key-missing": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "kind": "key_missing",
            "path": "/home/fixture/.ssh/id_ed25519"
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
    "node-ssh-key-needs-passphrase": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "kind": "key_needs_passphrase",
            "path": "/home/fixture/.ssh/id_ed25519"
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
    "node-ssh-key-refused": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "kind": "key_refused"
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
    "node-ssh-no-answer": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "kind": "no_answer",
            "secs": 12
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
    "node-ssh-tool-missing": {
      "result": {
        "report": {
          "apiUnread": null,
          "configUnread": null,
          "sshUnread": {
            "error": {
              "causes": [],
              "code": null,
              "fields": {},
              "help": null,
              "message": "no ssh on the tool path"
            },
            "kind": "tool_missing"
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
    "node-ssh-unreachable": {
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
    "node-swap-eligible-not-applied": {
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
              "status": "unknown"
            },
            "sshAvailable": true,
            "state": {
              "status": "eligible_not_applied"
            },
            "swapBehavior": {
              "status": "unknown"
            },
            "swapCapacity": {
              "status": "unknown"
            },
            "swapon": {
              "status": "unknown"
            },
            "swappiness": {
              "status": "known",
              "value": "60"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-swap-ineligible": {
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
              "value": "v1.30.13+k3s1"
            },
            "nodeName": "solo-1",
            "provisionBreadcrumb": {
              "status": "unknown"
            },
            "sshAvailable": true,
            "state": {
              "detail": "k8s <1.34",
              "status": "ineligible"
            },
            "swapBehavior": {
              "status": "unknown"
            },
            "swapCapacity": {
              "status": "unknown"
            },
            "swapon": {
              "status": "unknown"
            },
            "swappiness": {
              "status": "known",
              "value": "60"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-swap-orphan": {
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
              "status": "orphan_swapfile"
            },
            "swapBehavior": {
              "status": "unknown"
            },
            "swapCapacity": {
              "status": "unknown"
            },
            "swapon": {
              "status": "unknown"
            },
            "swappiness": {
              "status": "known",
              "value": "60"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-swap-provision-failed": {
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
              "value": "failed: mkswap exited 1"
            },
            "sshAvailable": true,
            "state": {
              "detail": "mkswap exited 1",
              "status": "provision_failed"
            },
            "swapBehavior": {
              "status": "unknown"
            },
            "swapCapacity": {
              "status": "unknown"
            },
            "swapon": {
              "status": "unknown"
            },
            "swappiness": {
              "status": "known",
              "value": "60"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-swap-skipped-by-env": {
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
              "status": "unknown"
            },
            "sshAvailable": true,
            "state": {
              "status": "skipped_by_env"
            },
            "swapBehavior": {
              "status": "unknown"
            },
            "swapCapacity": {
              "status": "unknown"
            },
            "swapon": {
              "status": "unknown"
            },
            "swappiness": {
              "status": "known",
              "value": "60"
            }
          }
        },
        "status": "read"
      },
      "status": "completed"
    },
    "node-swap-unknown": {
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
          "sshUnread": {
            "kind": "unreachable",
            "line": "ssh: connect to host solo-1 port 22: Connection refused"
          },
          "swap": {
            "failSwapOn": {
              "status": "unknown"
            },
            "gomemlimit": {
              "status": "unknown"
            },
            "kubeletVersion": {
              "status": "unknown"
            },
            "nodeName": null,
            "provisionBreadcrumb": {
              "status": "unknown"
            },
            "sshAvailable": false,
            "state": {
              "status": "unknown"
            },
            "swapBehavior": {
              "status": "unknown"
            },
            "swapCapacity": {
              "status": "unknown"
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
    }
  },
  "status": {
    "status-disk-pressure": {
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
              },
              {
                "lastTransition": "2023-11-14T22:10:20Z",
                "message": "the node's root disk is 96% full",
                "notCurrent": false,
                "polarity": "negative",
                "reason": "DiskFillUp",
                "status": "True",
                "type": "NodeDiskPressure"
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
          "health": "attention",
          "nodeDiskPressure": true,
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
    }
  },
  "top": {
    "top-metrics-name-mismatch": {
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
                "cpuRequest": 50,
                "cpuUse": 3,
                "diskRequest": 0,
                "diskUse": 524288,
                "memRequest": 67108864,
                "memUse": 20971520,
                "pods": 1
              }
            },
            {
              "bucket": "other",
              "totals": {
                "cpuRequest": 0,
                "cpuUse": 0,
                "diskRequest": 0,
                "diskUse": 0,
                "memRequest": 0,
                "memUse": 0,
                "pods": 0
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
                "free": null,
                "inUse": null,
                "requested": 400,
                "schedulable": 1500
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
                "free": null,
                "inUse": null,
                "requested": 738197504,
                "schedulable": 2726834176
              },
              "name": "solo-1",
              "ready": true
            }
          ],
          "otherNamespaces": [],
          "total": {
            "cpuRequest": 400,
            "cpuUse": 9,
            "diskRequest": 0,
            "diskUse": 1572864,
            "memRequest": 738197504,
            "memUse": 62914560,
            "pods": 3
          },
          "unsampledDisk": 0,
          "unsampledUsage": 0,
          "unscheduled": 0
        },
        "status": "report"
      }
    },
    "top-multi-node-second-unmeasured": {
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
                "cpuRequest": 50,
                "cpuUse": 3,
                "diskRequest": 0,
                "diskUse": 524288,
                "memRequest": 67108864,
                "memUse": 20971520,
                "pods": 1
              }
            },
            {
              "bucket": "other",
              "totals": {
                "cpuRequest": 0,
                "cpuUse": 0,
                "diskRequest": 0,
                "diskUse": 0,
                "memRequest": 0,
                "memUse": 0,
                "pods": 0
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
                "requested": 400,
                "schedulable": 1500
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
                "requested": 738197504,
                "schedulable": 2726834176
              },
              "name": "solo-1",
              "ready": true
            },
            {
              "cordoned": false,
              "cpu": {
                "allocatable": 1900,
                "capacity": 2000,
                "free": null,
                "inUse": null,
                "requested": 0,
                "schedulable": 1900
              },
              "disk": {
                "allocatable": 39492531133,
                "capacity": 41567956992,
                "free": 18492531133,
                "inUse": 21000000000,
                "requested": 0,
                "schedulable": 39492531133
              },
              "memory": {
                "allocatable": 3465031680,
                "capacity": 4002426880,
                "free": null,
                "inUse": null,
                "requested": 0,
                "schedulable": 3465031680
              },
              "name": "solo-2",
              "ready": true
            }
          ],
          "otherNamespaces": [],
          "total": {
            "cpuRequest": 400,
            "cpuUse": 9,
            "diskRequest": 0,
            "diskUse": 1572864,
            "memRequest": 738197504,
            "memUse": 62914560,
            "pods": 3
          },
          "unsampledDisk": 0,
          "unsampledUsage": 0,
          "unscheduled": 0
        },
        "status": "report"
      }
    },
    "top-zero-capacity": {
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
                "cpuRequest": 0,
                "cpuUse": 0,
                "diskRequest": 0,
                "diskUse": 0,
                "memRequest": 0,
                "memUse": 0,
                "pods": 0
              }
            },
            {
              "bucket": "integrated",
              "totals": {
                "cpuRequest": 0,
                "cpuUse": 0,
                "diskRequest": 0,
                "diskUse": 0,
                "memRequest": 0,
                "memUse": 0,
                "pods": 0
              }
            },
            {
              "bucket": "applications",
              "totals": {
                "cpuRequest": 0,
                "cpuUse": 0,
                "diskRequest": 0,
                "diskUse": 0,
                "memRequest": 0,
                "memUse": 0,
                "pods": 0
              }
            },
            {
              "bucket": "other",
              "totals": {
                "cpuRequest": 0,
                "cpuUse": 0,
                "diskRequest": 0,
                "diskUse": 0,
                "memRequest": 0,
                "memUse": 0,
                "pods": 0
              }
            }
          ],
          "cpuMemAbsent": null,
          "diskAbsent": null,
          "nodes": [
            {
              "cordoned": false,
              "cpu": {
                "allocatable": 0,
                "capacity": 0,
                "free": 0,
                "inUse": 0,
                "requested": 0,
                "schedulable": 0
              },
              "disk": {
                "allocatable": 0,
                "capacity": 0,
                "free": -11567756288,
                "inUse": 11567756288,
                "requested": 0,
                "schedulable": 0
              },
              "memory": {
                "allocatable": 0,
                "capacity": 0,
                "free": 0,
                "inUse": 0,
                "requested": 0,
                "schedulable": 0
              },
              "name": "solo-1",
              "ready": true
            }
          ],
          "otherNamespaces": [],
          "total": {
            "cpuRequest": 0,
            "cpuUse": 0,
            "diskRequest": 0,
            "diskUse": 0,
            "memRequest": 0,
            "memUse": 0,
            "pods": 0
          },
          "unsampledDisk": 0,
          "unsampledUsage": 0,
          "unscheduled": 0
        },
        "status": "report"
      }
    }
  }
} satisfies D5MatrixFixtures;
