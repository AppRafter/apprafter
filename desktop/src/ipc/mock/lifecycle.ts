// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Stateful in-memory mock handlers for D.12 cluster & node lifecycle commands:
// target_access_status, up, apply, destroy, import, cluster-bootstrap, kubeconfig,
// argocd-password, open argocd, node prep, and clear_secret_clipboard.

import type { ApplyExecuted } from '../generated/ApplyExecuted';
import type { ClusterAccessStatus } from '../generated/ClusterAccessStatus';
import type { ClusterBootstrapExecuted } from '../generated/ClusterBootstrapExecuted';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import type { DestroyExecuted } from '../generated/DestroyExecuted';
import type { ImportExecuted } from '../generated/ImportExecuted';
import type { LifecycleApplyForm } from '../generated/LifecycleApplyForm';
import type { LifecycleApplyPrepared } from '../generated/LifecycleApplyPrepared';
import type { LifecycleArgocdCredsForm } from '../generated/LifecycleArgocdCredsForm';
import type { LifecycleArgocdCredsOutcome } from '../generated/LifecycleArgocdCredsOutcome';
import type { LifecycleBootstrapForm } from '../generated/LifecycleBootstrapForm';
import type { LifecycleBootstrapPrepared } from '../generated/LifecycleBootstrapPrepared';
import type { LifecycleDestroyForm } from '../generated/LifecycleDestroyForm';
import type { LifecycleDestroyPrepared } from '../generated/LifecycleDestroyPrepared';
import type { LifecycleImportForm } from '../generated/LifecycleImportForm';
import type { LifecycleImportPrepared } from '../generated/LifecycleImportPrepared';
import type { LifecycleKubeconfigForm } from '../generated/LifecycleKubeconfigForm';
import type { LifecycleKubeconfigOutcome } from '../generated/LifecycleKubeconfigOutcome';
import type { LifecycleOpenArgocdForm } from '../generated/LifecycleOpenArgocdForm';
import type { LifecycleUpForm } from '../generated/LifecycleUpForm';
import type { LifecycleUpPrepared } from '../generated/LifecycleUpPrepared';
import type { NodePrepExecuted } from '../generated/NodePrepExecuted';
import type { NodePrepForm } from '../generated/NodePrepForm';
import type { NodePrepPrepared } from '../generated/NodePrepPrepared';
import type { OpId } from '../generated/OpId';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { TargetAccessForm } from '../generated/TargetAccessForm';
import type { UiError } from '../generated/UiError';
import type { UpExecuted } from '../generated/UpExecuted';
import type { Handler, MockOps } from './ops';
import { type MockStore, namesIn } from './targets';

interface MockCacheState {
  kubeconfigCached: boolean;
  kubeconfigEncrypted: boolean;
  argocdCredsCached: boolean;
  lostAgeKey: boolean;
  createdNewKeyCount: number;
  serverId: number;
  clipboardClearedCount: number;
}

const uiError = (code: string, message: string, fields: UiError['fields'] = {}): UiError => ({
  code,
  message,
  help: null,
  causes: [],
  fields,
});

function notFoundError(store: MockStore, target: string): UiError {
  const available = namesIn(store);
  return uiError(
    CORE_ERROR_CODES.TARGET_NOT_FOUND,
    `target \`${target}\` not found (available: ${available.join(', ')})`,
    { name: target, available },
  );
}

function unwrapArgs(raw: unknown): Record<string, unknown> {
  if (typeof raw !== 'object' || raw === null) return {};
  const obj = raw as Record<string, unknown>;
  if ('args' in obj && typeof obj.args === 'object' && obj.args !== null) {
    return obj.args as Record<string, unknown>;
  }
  return obj;
}

function asJson<T>(value: T): JsonValue {
  return value as unknown as JsonValue;
}

/**
 * D.12 lifecycle handlers sharing `MockStore` and `MockOps` state.
 */
export function lifecycleHandlers(engine: MockOps, store: MockStore): Record<string, Handler> {
  const caches = new Map<string, MockCacheState>();

  function cacheOf(target: string): MockCacheState {
    const existing = caches.get(target);
    if (existing) return existing;
    const report = store.reports.get(target);
    const provisioned = report?.provisioned.status === 'provisioned';
    const created: MockCacheState = {
      kubeconfigCached: provisioned,
      kubeconfigEncrypted: provisioned,
      argocdCredsCached: provisioned,
      lostAgeKey: false,
      createdNewKeyCount: 0,
      serverId:
        report?.provisioned.status === 'provisioned'
          ? report.provisioned.server.serverId
          : 4800 + caches.size,
      clipboardClearedCount: 0,
    };
    caches.set(target, created);
    return created;
  }

  function accessStatusOf(target: string): ClusterAccessStatus {
    const report = store.reports.get(target);
    if (!report) {
      throw notFoundError(store, target);
    }
    const cache = cacheOf(target);
    const prov = report.provisioned;
    const isProv = prov.status === 'provisioned';
    return {
      target: report.name,
      provider: report.provider,
      clusterName: report.clusterName ?? 'platform-1',
      region: report.region,
      serverType: isProv ? prov.server.serverType : report.serverType,
      defaultTier: report.defaultTier,
      provisioned: isProv,
      serverId: isProv ? prov.server.serverId : null,
      serverName: isProv ? prov.server.serverName : null,
      networkId: isProv ? 9001 : null,
      firewallId: isProv ? 9002 : null,
      sshKeyCount: isProv ? 1 : 0,
      floatingIpCount: 0,
      kubeconfigCached: isProv && cache.kubeconfigCached,
      kubeconfigEncrypted: isProv && cache.kubeconfigEncrypted,
      argocdCredsCached: isProv && cache.argocdCredsCached,
    };
  }

  function markProvisioned(target: string, serverType: string | null) {
    const report = store.reports.get(target);
    if (!report) return null;
    const cache = cacheOf(target);
    const sku = serverType ?? report.serverType ?? 'cx22';
    const cluster = report.clusterName ?? 'platform-1';
    const serverName = `${cluster}-control-1`;
    store.reports.set(target, {
      ...report,
      serverType: report.serverType ?? sku,
      provisioned: {
        status: 'provisioned',
        server: {
          serverId: cache.serverId,
          serverName,
          serverType: sku,
        },
      },
    });
    return { serverId: cache.serverId, serverName, serverType: sku, cluster };
  }

  function markUnprovisioned(target: string) {
    const report = store.reports.get(target);
    if (!report) return;
    store.reports.set(target, {
      ...report,
      provisioned: { status: 'not_provisioned' },
    });
    const cache = cacheOf(target);
    cache.kubeconfigCached = false;
    cache.argocdCredsCached = false;
  }

  return {
    target_access_status: (raw) => {
      const form = unwrapArgs(raw) as unknown as TargetAccessForm;
      return accessStatusOf(form.target.trim());
    },

    op_start_lifecycle_up_prepare: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleUpForm;
      const target = form.target.trim();
      return engine.startRead(`Provision & bootstrap cluster · ${target}`, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          const serverType = form.serverType?.trim() || report.serverType;
          const alreadyProvisioned = report.provisioned.status === 'provisioned';
          if (!alreadyProvisioned && !serverType) {
            const refused: LifecycleUpPrepared = {
              prepare: 'refused',
              why: { why: 'missing_server_type', target },
            };
            return { result: asJson(refused) };
          }
          const clusterName = report.clusterName ?? 'platform-1';
          const region = report.region ?? 'nbg1';
          const tier = report.tierLevel ?? 1;
          const plan = engine.registerPlan(
            {
              class: 'bounded',
              title: `Provision & bootstrap cluster for ${target}`,
              target,
              changes: [
                {
                  kind: 'Infrastructure',
                  object: `${clusterName} (${region})`,
                  action: alreadyProvisioned ? 'update' : 'create',
                  detail: `Hetzner Cloud ${serverType ?? 'cx22'} + network + firewall`,
                },
                {
                  kind: 'Kubeconfig',
                  object: `state/${target}/kubeconfig`,
                  action: 'create',
                  detail: 'poll SSH for k3s kubeconfig and seal in encrypted cache',
                },
                {
                  kind: 'Platform',
                  object: `PlatformStack/default (tier ${tier})`,
                  action: 'create',
                  detail: 'install Cilium CNI, Argo CD loader, CRDs, and PlatformStack',
                },
              ],
            },
            {
              end: () => {
                const prov = markProvisioned(target, serverType);
                const cache = cacheOf(target);
                cache.kubeconfigCached = true;
                cache.kubeconfigEncrypted = true;
                const executed: UpExecuted = {
                  clusterName,
                  region,
                  serverId: prov?.serverId ?? null,
                  serverType: prov?.serverType ?? serverType,
                  platformVersion: '0.2.30',
                  tier,
                  applyActions: 3,
                  kubeconfigAttempts: 1,
                };
                return { result: asJson(executed) };
              },
            },
          );
          const ready: LifecycleUpPrepared = {
            prepare: 'ready',
            target,
            clusterName,
            region,
            serverType,
            tier,
            alreadyProvisioned,
            plan,
          };
          return { result: asJson(ready) };
        },
      });
    },

    op_start_lifecycle_apply_prepare: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleApplyForm;
      const target = form.target.trim();
      return engine.startRead(`Apply infrastructure · ${target}`, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          const serverType = form.serverType?.trim() || report.serverType;
          const alreadyProvisioned = report.provisioned.status === 'provisioned';
          if (!alreadyProvisioned && !serverType) {
            const refused: LifecycleApplyPrepared = {
              prepare: 'refused',
              why: { why: 'missing_server_type', target },
            };
            return { result: asJson(refused) };
          }
          const clusterName = report.clusterName ?? 'platform-1';
          const region = report.region ?? 'nbg1';
          const plan = engine.registerPlan(
            {
              class: 'bounded',
              title: `Apply infrastructure for ${target}`,
              target,
              changes: [
                {
                  kind: 'Infrastructure',
                  object: `${clusterName} (${region})`,
                  action: alreadyProvisioned ? 'update' : 'create',
                  detail: `Hetzner Cloud ${serverType ?? 'cx22'} + network + firewall`,
                },
              ],
            },
            {
              end: () => {
                const prov = markProvisioned(target, serverType);
                const executed: ApplyExecuted = {
                  clusterName,
                  region,
                  serverId: prov?.serverId ?? null,
                  serverName: prov?.serverName ?? null,
                  serverType: prov?.serverType ?? serverType,
                  actionsApplied: 3,
                  networkId: 9001,
                  firewallId: 9002,
                  sshKeyCount: 1,
                };
                return { result: asJson(executed) };
              },
            },
          );
          const ready: LifecycleApplyPrepared = {
            prepare: 'ready',
            target,
            clusterName,
            region,
            serverType,
            cloudflareOrigin: false,
            alreadyProvisioned,
            plan,
          };
          return { result: asJson(ready) };
        },
      });
    },

    op_start_lifecycle_destroy_prepare: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleDestroyForm;
      const target = form.target.trim();
      return engine.startRead(`Destroy infrastructure · ${target}`, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          if (report.provisioned.status !== 'provisioned') {
            const nothing: LifecycleDestroyPrepared = {
              prepare: 'nothing_to_destroy',
              target,
            };
            return { result: asJson(nothing) };
          }
          const clusterName = report.clusterName ?? 'platform-1';
          const serverName = report.provisioned.server.serverName;
          const serverId = report.provisioned.server.serverId;
          const plan = engine.registerPlan(
            {
              class: 'destructive',
              title: `Destroy ALL apprafter=true Hetzner resources for ${target}`,
              target,
              changes: [
                {
                  kind: 'Server',
                  object: `${serverName} (id ${serverId})`,
                  action: 'delete',
                  detail: 'Hetzner Cloud server labelled apprafter=true',
                },
                {
                  kind: 'Network',
                  object: `${clusterName}-net (id 9001)`,
                  action: 'delete',
                  detail: 'Hetzner Cloud private network',
                },
                {
                  kind: 'Firewall',
                  object: `${clusterName}-fw (id 9002)`,
                  action: 'delete',
                  detail: 'Hetzner Cloud firewall',
                },
                {
                  kind: 'State',
                  object: `targets/${target}/state.json`,
                  action: 'delete',
                  detail: 'clear local provisioned state',
                },
              ],
            },
            {
              end: () => {
                markUnprovisioned(target);
                const executed: DestroyExecuted = {
                  target,
                  destroyedCount: 3,
                  localStateCleared: true,
                };
                return { result: asJson(executed) };
              },
            },
          );
          const ready: LifecycleDestroyPrepared = {
            prepare: 'ready',
            target,
            clusterName,
            resourceCount: 3,
            clearsLocalState: true,
            plan,
          };
          return { result: asJson(ready) };
        },
      });
    },

    op_start_lifecycle_import_prepare: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleImportForm;
      const target = form.target.trim();
      return engine.startRead(`Import cluster state · ${target}`, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          if (report.provisioned.status === 'provisioned' && !form.force) {
            const refused: LifecycleImportPrepared = {
              prepare: 'refused',
              why: {
                why: 'already_imported',
                serverId: report.provisioned.server.serverId,
                serverName: report.provisioned.server.serverName,
              },
            };
            return { result: asJson(refused) };
          }
          const cache = cacheOf(target);
          const clusterName = report.clusterName ?? 'platform-1';
          const serverType = report.serverType ?? 'cx22';
          const serverName = `${clusterName}-control-1`;
          const plan = engine.registerPlan(
            {
              class: 'bounded',
              title: `Import cluster state for ${target}`,
              target,
              changes: [
                {
                  kind: 'State',
                  object: `targets/${target}/state.json`,
                  action: report.provisioned.status === 'provisioned' ? 'update' : 'create',
                  detail: `rebuild state from server ${serverName} (id ${cache.serverId})`,
                },
              ],
            },
            {
              end: () => {
                markProvisioned(target, serverType);
                const executed: ImportExecuted = {
                  clusterName,
                  serverId: cache.serverId,
                  serverName,
                  serverType,
                  networkId: 9001,
                  firewallId: 9002,
                  sshKeyCount: 1,
                  floatingIpCount: 0,
                  movedCorruptState: null,
                };
                return { result: asJson(executed) };
              },
            },
          );
          const ready: LifecycleImportPrepared = {
            prepare: 'ready',
            target,
            clusterName,
            serverId: cache.serverId,
            serverName,
            serverType,
            networkId: 9001,
            firewallId: 9002,
            sshKeyCount: 1,
            floatingIpCount: 0,
            replacingExisting: report.provisioned.status === 'provisioned',
            unreadableState: false,
            plan,
          };
          return { result: asJson(ready) };
        },
      });
    },

    op_start_lifecycle_bootstrap_prepare: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleBootstrapForm;
      const target = form.target.trim();
      return engine.startRead(`Bootstrap cluster · ${target}`, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          const tier = report.tierLevel ?? 1;
          const version = form.platformVersion?.trim() || '0.2.30';
          const plan = engine.registerPlan(
            {
              class: 'bounded',
              title: `Bootstrap platform control plane on ${target}`,
              target,
              changes: [
                {
                  kind: 'HelmRelease',
                  object: 'kube-system/cilium',
                  action: form.skipCilium ? 'update' : 'create',
                  detail: form.skipCilium ? 'Skip Cilium CNI step' : 'Install Cilium CNI loader',
                },
                {
                  kind: 'HelmRelease',
                  object: 'argocd/argocd',
                  action: 'create',
                  detail: 'Install Argo CD + AppRafter root Application & CRDs',
                },
                {
                  kind: 'PlatformStack',
                  object: `default (tier ${tier})`,
                  action: 'create',
                  detail: `Reconcile PlatformStack ${version}`,
                },
              ],
            },
            {
              end: () => {
                const executed: ClusterBootstrapExecuted = {
                  platformVersion: version,
                  tier,
                  stepsCompleted: 6,
                };
                return { result: asJson(executed) };
              },
            },
          );
          const ready: LifecycleBootstrapPrepared = {
            prepare: 'ready',
            target,
            tier,
            plan,
          };
          return { result: asJson(ready) };
        },
      });
    },

    op_start_lifecycle_kubeconfig: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleKubeconfigForm;
      const target = form.target.trim();
      const title = form.refresh
        ? `Refresh & copy kubeconfig · ${target}`
        : `Copy kubeconfig · ${target}`;
      return engine.startRead(title, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          if (report.provisioned.status !== 'provisioned') {
            return {
              error: uiError(
                CORE_ERROR_CODES.TARGET_NOT_PROVISIONED,
                `target \`${target}\` is not provisioned yet`,
                { name: target },
              ),
            };
          }
          const cache = cacheOf(target);
          if (cache.lostAgeKey && !form.replaceLostKey) {
            const lost: LifecycleKubeconfigOutcome = {
              outcome: 'lost_age_key',
              keyPath: '~/.config/apprafter/age.key',
              affectedTargets: [target],
            };
            return { result: asJson(lost) };
          }
          const createdNewKey = cache.lostAgeKey && form.replaceLostKey;
          const wasCached = cache.kubeconfigCached && !form.refresh && !createdNewKey;
          cache.lostAgeKey = false;
          cache.kubeconfigCached = true;
          cache.kubeconfigEncrypted = true;
          const outcome: LifecycleKubeconfigOutcome = {
            outcome: 'copied',
            source: wasCached ? 'cached' : 'fetched',
            clearAfterSecs: 60,
            serverHost: '203.0.113.10',
            createdNewKey,
          };
          return { result: asJson(outcome) };
        },
      });
    },

    op_start_lifecycle_argocd_creds: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleArgocdCredsForm;
      const target = form.target.trim();
      const title = form.refresh
        ? `Refresh & copy Argo CD password · ${target}`
        : `Copy Argo CD password · ${target}`;
      return engine.startRead(title, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          if (report.provisioned.status !== 'provisioned') {
            return {
              error: uiError(
                CORE_ERROR_CODES.TARGET_NOT_PROVISIONED,
                `target \`${target}\` is not provisioned yet`,
                { name: target },
              ),
            };
          }
          const cache = cacheOf(target);
          const wasCached = cache.argocdCredsCached && !form.refresh;
          cache.argocdCredsCached = true;
          const outcome: LifecycleArgocdCredsOutcome = {
            outcome: 'copied',
            source: wasCached ? 'cached' : 'fetched',
            clearAfterSecs: 60,
            username: 'admin',
          };
          return { result: asJson(outcome) };
        },
      });
    },

    op_start_lifecycle_open_argocd: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as LifecycleOpenArgocdForm;
      const target = form.target.trim();
      if (form.localPort === 0) {
        return engine.startRead(`Open Argo CD · ${target}`, target, {
          end: () => ({ result: asJson({ outcome: 'invalid_port' }) }),
        });
      }
      const boundPort = form.localPort ?? 8080;
      return engine.startRead(`Open Argo CD · ${target}`, target, {
        hold: true,
        events: [
          {
            kind: 'ready',
            forward: {
              localPort: boundPort,
              namespace: 'argocd',
              service: 'argocd-server',
              workload: 'argocd-server',
              containerPort: 443,
            },
          },
        ],
        end: () => ({ result: asJson({ outcome: 'stopped', localPort: boundPort }) }),
      });
    },

    op_start_node_prep_prepare: (raw): OpId => {
      const form = unwrapArgs(raw) as unknown as NodePrepForm;
      const target = form.target.trim();
      return engine.startRead(`Prepare node · ${target}`, target, {
        end: () => {
          const report = store.reports.get(target);
          if (!report) return { error: notFoundError(store, target) };
          if (report.provisioned.status !== 'provisioned') {
            const refused: NodePrepPrepared = {
              prepare: 'refused',
              why: { why: 'not_provisioned', target },
            };
            return { result: asJson(refused) };
          }
          const host = '203.0.113.10';
          const plan = engine.registerPlan(
            {
              class: 'bounded',
              title: `Prepare node reservations and swap on ${host}`,
              target,
              changes: [
                {
                  kind: 'NodeConfig',
                  object: `/etc/rancher/k3s/config.yaml.d/10-apprafter-reservations.yaml`,
                  action: 'create',
                  detail: 'Apply memory/CPU system reservations and kubelet OOM score drop-in',
                },
                {
                  kind: 'NodeSwap',
                  object: `${host}:/swapfile`,
                  action: 'create',
                  detail: 'Enable cgroup v2 / Kubernetes >=1.34 NoSwap swapfile if eligible',
                },
              ],
            },
            {
              end: () => {
                const executed: NodePrepExecuted = {
                  outcome: 'completed',
                  host,
                  swapApplied: true,
                  swapAlreadyActive: false,
                  orphanReused: false,
                };
                return { result: asJson(executed) };
              },
            },
          );
          const ready: NodePrepPrepared = {
            prepare: 'ready',
            target,
            host,
            plan,
          };
          return { result: asJson(ready) };
        },
      });
    },

    clear_secret_clipboard: () => null,
  };
}
