// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Target screen card for cluster access credentials and tunnels:
// - Kubeconfig copy/refresh (Rust concealed clipboard, 60s auto-clear, never transmitted via IPC)
// - Argo CD initial admin password copy/refresh (`admin`, Rust concealed clipboard, 60s auto-clear)
// - Argo CD loopback port-forward tunnel (`open argocd`)
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import {
  ArrowSquareOutIcon,
  ArrowsClockwiseIcon,
  CopyIcon,
  KeyIcon,
  XCircleIcon,
} from '../../components/icons';
import { CardRow } from '../../components/SettingRow';
import { StatusPill } from '../../components/StatusPill';
import type { ClusterAccessStatus } from '../../ipc/generated/ClusterAccessStatus';
import type { OpenReady } from '../../ipc/generated/OpenReady';

export interface ArgocdTunnelState {
  readonly allProjects: boolean;
  readonly project?: string | null;
  readonly ready: OpenReady | null;
}

export interface ClusterAccessCardProps {
  readonly access: ClusterAccessStatus | null;
  readonly kubeconfigCopying: boolean;
  readonly argocdCopying: boolean;
  readonly kubeconfigCopyNotice: string | null;
  readonly argocdCopyNotice: string | null;
  readonly hasCopiedSecret: boolean;
  readonly tunnel: ArgocdTunnelState | null;
  readonly onCopyKubeconfig: (refresh: boolean) => void;
  readonly onCopyArgocdPassword: (refresh: boolean) => void;
  readonly onClearClipboard: () => void;
  readonly onOpenArgocd: () => void;
  readonly onStopArgocd: () => void;
}

export function buildArgocdLocalUrl(
  localPort: number,
  allProjects: boolean,
  project?: string | null,
): string {
  const base = `https://localhost:${localPort}`;
  if (allProjects) return base;
  const trimmed = project?.trim();
  return trimmed
    ? `${base}/applications?proj=${trimmed}`
    : `${base}/applications?proj=apps,default`;
}

export function ClusterAccessCard({
  access,
  kubeconfigCopying,
  argocdCopying,
  kubeconfigCopyNotice,
  argocdCopyNotice,
  hasCopiedSecret,
  tunnel,
  onCopyKubeconfig,
  onCopyArgocdPassword,
  onClearClipboard,
  onOpenArgocd,
  onStopArgocd,
}: ClusterAccessCardProps) {
  const kubeSub =
    kubeconfigCopyNotice ??
    (access?.kubeconfigCached
      ? access.kubeconfigEncrypted
        ? 'Cached locally (age-encrypted). Copied directly in Rust with 60s auto-clear.'
        : 'Cached locally. Copied directly in Rust with 60s auto-clear.'
      : 'Fetches /etc/rancher/k3s/k3s.yaml over SSH and seals it in encrypted cache.');

  const argoSub =
    argocdCopyNotice ??
    (access?.argocdCredsCached
      ? 'Username `admin`. Admin password is cached in age-encrypted state.'
      : 'Username `admin`. Fetches argocd-initial-admin-secret and seals it in encrypted cache.');

  const tunnelUrl =
    tunnel?.ready != null
      ? buildArgocdLocalUrl(tunnel.ready.localPort, tunnel.allProjects, tunnel.project)
      : null;

  return (
    <Card title="Cluster access">
      <CardRow
        label="Kubeconfig"
        sub={kubeSub}
        value={access?.kubeconfigCached ? 'Cached' : 'Not cached'}
        control={
          <>
            <Button
              size={26}
              icon={CopyIcon}
              pending={kubeconfigCopying}
              onClick={() => onCopyKubeconfig(false)}
            >
              Copy kubeconfig
            </Button>
            <Button
              size={26}
              icon={ArrowsClockwiseIcon}
              pending={kubeconfigCopying}
              onClick={() => onCopyKubeconfig(true)}
            >
              Refresh kubeconfig
            </Button>
          </>
        }
      />
      <CardRow
        label="Argo CD credentials"
        sub={argoSub}
        value={access?.argocdCredsCached ? 'Cached (admin)' : 'Not cached'}
        control={
          <>
            <Button
              size={26}
              icon={KeyIcon}
              pending={argocdCopying}
              onClick={() => onCopyArgocdPassword(false)}
            >
              Copy Argo CD password
            </Button>
            <Button
              size={26}
              icon={ArrowsClockwiseIcon}
              pending={argocdCopying}
              onClick={() => onCopyArgocdPassword(true)}
            >
              Refresh password
            </Button>
          </>
        }
      />
      {hasCopiedSecret && (
        <CardRow
          label="Secret clipboard"
          sub="AppRafter holds copied credentials only in concealed clipboard memory and clears them after 60s or on lock."
          control={
            <Button size={26} icon={XCircleIcon} onClick={onClearClipboard}>
              Clear clipboard
            </Button>
          }
        />
      )}
      <CardRow
        label="Argo CD UI"
        sub={
          tunnel !== null
            ? tunnelUrl !== null
              ? `Forwarding https://localhost:${tunnel.ready?.localPort} -> svc/argocd-server:443`
              : 'Starting loopback port-forward to argocd/argocd-server…'
            : 'Opens a managed loopback `kubectl port-forward` to the Argo CD dashboard.'
        }
        value={
          tunnel !== null ? (
            <StatusPill tone={tunnelUrl !== null ? 'ok' : 'warn'} dot>
              {tunnelUrl ?? 'Starting…'}
            </StatusPill>
          ) : undefined
        }
        control={
          tunnel !== null ? (
            <Button size={26} variant="danger" icon={XCircleIcon} onClick={onStopArgocd}>
              Stop tunnel
            </Button>
          ) : (
            <Button size={26} icon={ArrowSquareOutIcon} onClick={onOpenArgocd}>
              Open Argo CD…
            </Button>
          )
        }
      />
    </Card>
  );
}
