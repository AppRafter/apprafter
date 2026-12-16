// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { H1ScreenFixtures } from "../H1ScreenFixtures";
export const H1_SCREEN_FIXTURES = {
  "at": 1700000000000,
  "fence": {
    "causes": [],
    "code": "apprafter::desktop::outside_sandbox",
    "fields": {},
    "help": null,
    "message": "This development build reads clusters only of a store inside APPRAFTER_SANDBOX."
  },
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
    "platform-ctor-failed": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
    },
    "platform-ctor-no-cluster-not-cached": {
      "at": 1700000000000,
      "reach": {
        "status": "no_cluster",
        "why": "not_cached"
      },
      "report": null
    },
    "platform-ctor-no-cluster-not-provisioned": {
      "at": 1700000000000,
      "reach": {
        "status": "no_cluster",
        "why": "not_provisioned"
      },
      "report": null
    },
    "platform-ctor-store-refused": {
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
    "platform-ctor-tool-missing": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
    },
    "platform-ctor-unauthorized": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
    },
    "platform-ctor-unreachable": {
      "at": 1700000000000,
      "reach": {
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
      },
      "report": null
    },
    "platform-legacy-rollback": {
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
              "enabled": true,
              "lastPrune": null,
              "operatorReports": false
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
                "notCurrent": true,
                "polarity": "reported_elsewhere",
                "reason": "RunnerOOMKilled",
                "status": "False",
                "type": "BackupHealthy"
              },
              {
                "lastTransition": "2023-11-05T22:13:20Z",
                "message": "the last prune failed",
                "notCurrent": true,
                "polarity": "reported_elsewhere",
                "reason": "PruneFailed",
                "status": "False",
                "type": "BackupRetention"
              },
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "the last reconcile hit its deadline",
                "notCurrent": true,
                "polarity": "negative",
                "reason": "DeadlineExceeded",
                "status": "True",
                "type": "ReconcileStalled"
              }
            ],
            "versions": {
              "available": "1.4.2",
              "current": "0.2.9",
              "lastUpstreamCheck": "2023-11-14T19:13:20Z",
              "target": "0.2.9"
            }
          }
        }
      }
    },
    "platform-no-stack": {
      "at": 1700000000000,
      "reach": {
        "status": "not_bootstrapped"
      },
      "report": {
        "stack": null
      }
    },
    "platform-rich": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "stack": {
          "autoUpgrade": true,
          "channel": "stable",
          "components": {
            "rows": [
              {
                "frozenAt": "1.4.2",
                "name": "ingress",
                "version": "1.11.2"
              },
              {
                "frozenAt": null,
                "name": "postgres",
                "version": "16.2"
              }
            ],
            "versionsReported": true
          },
          "defaults": {
            "autoscale": "up-only",
            "defaultEnvironment": "prod"
          },
          "history": [
            {
              "appliedAt": "2023-11-11T22:13:20Z",
              "outcome": "succeeded",
              "version": "1.4.2"
            },
            {
              "appliedAt": "2023-11-06T22:13:20Z",
              "outcome": "succeeded",
              "version": "1.4.1"
            },
            {
              "appliedAt": "2023-11-01T22:13:20Z",
              "outcome": "succeeded",
              "version": "1.4.0"
            },
            {
              "appliedAt": "2023-10-27T22:13:20Z",
              "outcome": "succeeded",
              "version": "1.3.7"
            },
            {
              "appliedAt": "2023-10-22T22:13:20Z",
              "outcome": "failed",
              "version": "1.3.6"
            },
            {
              "appliedAt": "2023-10-17T22:13:20Z",
              "outcome": "succeeded",
              "version": "0.2.9"
            }
          ],
          "pin": "1.4.2",
          "tier": 1,
          "view": {
            "backups": {
              "enabled": false,
              "lastPrune": null,
              "operatorReports": true
            },
            "conditions": [
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "the platform Application is Degraded",
                "notCurrent": false,
                "polarity": "positive",
                "reason": "Degraded",
                "status": "False",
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
                "message": "the last reconcile hit its deadline",
                "notCurrent": false,
                "polarity": "negative",
                "reason": "DeadlineExceeded",
                "status": "True",
                "type": "ReconcileStalled"
              },
              {
                "lastTransition": "2023-11-14T19:13:20Z",
                "message": "no signal",
                "notCurrent": false,
                "polarity": null,
                "reason": "Quiet",
                "status": "False",
                "type": "FutureSignal"
              }
            ],
            "versions": {
              "available": "1.5.0",
              "current": "1.4.2",
              "lastUpstreamCheck": "2023-11-14T19:13:20Z",
              "target": "1.4.2"
            }
          }
        }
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
  "projectionOnly": {
    "platform": [
      "platform-ctor-failed",
      "platform-ctor-no-cluster-not-cached",
      "platform-ctor-no-cluster-not-provisioned",
      "platform-ctor-store-refused",
      "platform-ctor-tool-missing",
      "platform-ctor-unauthorized",
      "platform-ctor-unreachable"
    ],
    "status": [
      "status-ctor-failed",
      "status-ctor-no-cluster-not-cached",
      "status-ctor-no-cluster-not-provisioned",
      "status-ctor-store-refused",
      "status-ctor-tool-missing"
    ],
    "top": [
      "top-ctor-failed",
      "top-ctor-no-cluster-not-cached",
      "top-ctor-no-cluster-not-provisioned",
      "top-ctor-store-refused",
      "top-ctor-tool-missing",
      "top-store-refused"
    ]
  },
  "status": {
    "status-applications-attention": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "apps": {
          "status": "read",
          "value": {
            "checked": 12,
            "namingFailed": false,
            "pinned": [
              {
                "name": "workload-01",
                "namespace": "shop",
                "reference": "registry.example.invalid/shop@sha256:1111111111111111111111111111111111111111111111111111111111111111"
              }
            ],
            "problems": [
              {
                "held": {
                  "message": "secret shop/db not found",
                  "reason": "EnvSecretMissing",
                  "since": "2023-11-14T19:13:20Z"
                },
                "ledgerCount": 1,
                "name": "workload-00",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-00",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-01",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-01",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-02",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-02",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-03",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-03",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-04",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-04",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-05",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-05",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-06",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-06",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-07",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-07",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-08",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-08",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-09",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-09",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-10",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": {
                  "application": "app-10",
                  "environment": "prod"
                }
              },
              {
                "held": null,
                "ledgerCount": 1,
                "name": "workload-11",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": null
              }
            ],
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
          "health": "attention",
          "nodeDiskPressure": false,
          "platformVersion": "1.4.2",
          "problemApps": 12,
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
    "status-applications-forbidden": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "apps": {
          "error": {
            "causes": [],
            "code": "apprafter::cluster::kubectl_failed",
            "fields": {
              "detail": "Error from server (Forbidden): application.apprafter.io is forbidden",
              "kind": "forbidden"
            },
            "help": null,
            "message": "kubectl get application.apprafter.io -l  failed (exit Some(1)): Error from server (Forbidden): application.apprafter.io is forbidden"
          },
          "status": "not_read"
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
          "health": "attention",
          "nodeDiskPressure": false,
          "platformVersion": "1.4.2",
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
    "status-approvals-pending": {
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
            "plans": [
              {
                "classification": "destructive",
                "created": "2023-11-14T19:13:20Z",
                "name": "docs-migration",
                "namespace": "shop"
              },
              {
                "classification": null,
                "created": "2023-11-14T19:13:20Z",
                "name": "keys-rotation",
                "namespace": "shop"
              }
            ]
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
          "approvals": 2,
          "health": "attention",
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
    "status-backup-not-known": {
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
            "reason": "AwaitingFirstRun",
            "status": "not_known"
          },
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
                "message": "not yet judged",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "AwaitingFirstRun",
                "status": "Unknown",
                "type": "BackupHealthy"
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
    "status-backup-not-reported": {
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
            "predates": null,
            "staleLeft": false,
            "status": "not_reported"
          },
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
    "status-backup-working": {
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
            "lastSuccess": "2023-11-14T19:13:20Z",
            "status": "working"
          },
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
                "message": "the backup finished",
                "notCurrent": false,
                "polarity": "reported_elsewhere",
                "reason": "RunnerHealthy",
                "status": "True",
                "type": "BackupHealthy"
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
    "status-ctor-failed": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
    },
    "status-ctor-no-cluster-not-cached": {
      "at": 1700000000000,
      "reach": {
        "status": "no_cluster",
        "why": "not_cached"
      },
      "report": null
    },
    "status-ctor-no-cluster-not-provisioned": {
      "at": 1700000000000,
      "reach": {
        "status": "no_cluster",
        "why": "not_provisioned"
      },
      "report": null
    },
    "status-ctor-store-refused": {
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
    "status-ctor-tool-missing": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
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
    "status-naming-forbidden": {
      "at": 1700000000000,
      "reach": {
        "status": "reached"
      },
      "report": {
        "apps": {
          "status": "read",
          "value": {
            "checked": 1,
            "namingFailed": true,
            "pinned": [],
            "problems": [
              {
                "held": null,
                "ledgerCount": 1,
                "name": "shop-api",
                "namespace": "shop",
                "newest": {
                  "count": 4,
                  "firstSeen": "2023-11-14T22:10:20Z",
                  "lastSeen": "2023-11-14T22:10:20Z",
                  "message": "killed at its memory limit",
                  "reason": "OOMKilled"
                },
                "registration": null
              }
            ],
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
          "health": "attention",
          "nodeDiskPressure": false,
          "platformVersion": "1.4.2",
          "problemApps": 1,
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
    "status-not-bootstrapped": {
      "at": 1700000000000,
      "reach": {
        "status": "not_bootstrapped"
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
        "backups": null,
        "plans": {
          "status": "read",
          "value": {
            "plans": []
          }
        },
        "platform": {
          "status": "read",
          "value": null
        },
        "reach": {
          "status": "not_bootstrapped"
        },
        "summary": {
          "approvals": 0,
          "health": "failing",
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
    "status-plans-forbidden": {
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
          "error": {
            "causes": [],
            "code": "apprafter::cluster::kubectl_failed",
            "fields": {
              "detail": "Error from server (Forbidden): migrationplans.apprafter.io is forbidden",
              "kind": "forbidden"
            },
            "help": null,
            "message": "kubectl get migrationplan failed (exit Some(1)): Error from server (Forbidden): migrationplans.apprafter.io is forbidden\na second line of the server's answer"
          },
          "status": "not_read"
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
          "approvals": null,
          "health": "attention",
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
    "status-unauthorized": {
      "at": 1700000000000,
      "reach": {
        "error": {
          "causes": [],
          "code": "apprafter::cluster::kubectl_failed",
          "fields": {
            "detail": "error: You must be logged in to the server (Unauthorized)",
            "kind": "unauthorized"
          },
          "help": null,
          "message": "kubectl get platformstack failed (exit Some(1)): error: You must be logged in to the server (Unauthorized)"
        },
        "status": "unauthorized"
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
              "detail": "error: You must be logged in to the server (Unauthorized)",
              "kind": "unauthorized"
            },
            "help": null,
            "message": "kubectl get platformstack failed (exit Some(1)): error: You must be logged in to the server (Unauthorized)"
          },
          "status": "not_read"
        },
        "reach": {
          "error": {
            "causes": [],
            "code": "apprafter::cluster::kubectl_failed",
            "fields": {
              "detail": "error: You must be logged in to the server (Unauthorized)",
              "kind": "unauthorized"
            },
            "help": null,
            "message": "kubectl get platformstack failed (exit Some(1)): error: You must be logged in to the server (Unauthorized)"
          },
          "status": "unauthorized"
        },
        "summary": {
          "approvals": 0,
          "health": "failing",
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
  "target": "fixture-prod",
  "top": {
    "top-cpu-overcommitted": {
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
                "cpuRequest": 3000,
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
                "free": -600,
                "inUse": 2500,
                "requested": 3350,
                "schedulable": -1450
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
            }
          ],
          "otherNamespaces": [],
          "total": {
            "cpuRequest": 3350,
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
    "top-ctor-failed": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
    },
    "top-ctor-no-cluster-not-cached": {
      "at": 1700000000000,
      "reach": {
        "status": "no_cluster",
        "why": "not_cached"
      },
      "report": null
    },
    "top-ctor-no-cluster-not-provisioned": {
      "at": 1700000000000,
      "reach": {
        "status": "no_cluster",
        "why": "not_provisioned"
      },
      "report": null
    },
    "top-ctor-store-refused": {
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
    "top-ctor-tool-missing": {
      "at": 1700000000000,
      "reach": {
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
      "report": null
    },
    "top-forbidden": {
      "at": 1700000000000,
      "reach": {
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
        "status": "failed"
      },
      "report": null
    },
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
    "top-not-ready-cordoned": {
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
              "cordoned": true,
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
              "ready": false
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
    "top-unauthorized": {
      "at": 1700000000000,
      "reach": {
        "error": {
          "causes": [],
          "code": "apprafter::cluster::kubectl_failed",
          "fields": {
            "detail": "error: You must be logged in to the server (Unauthorized)",
            "kind": "unauthorized"
          },
          "help": null,
          "message": "kubectl get nodes failed (exit Some(1)): error: You must be logged in to the server (Unauthorized)"
        },
        "status": "unauthorized"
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
    },
    "top-unreachable": {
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
      "report": null
    }
  }
} satisfies H1ScreenFixtures;
