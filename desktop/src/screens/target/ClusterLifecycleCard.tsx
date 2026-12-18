// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Target screen card for cluster provisioning, reconciliation, GitOps bootstrap, state import,
// and honest unavailable indicators for CLI commands that are not implemented yet (`plan`,
// `upgrade-tier`).
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { ArrowsClockwiseIcon, CubeIcon, StackIcon, WrenchIcon } from '../../components/icons';
import { CardRow } from '../../components/SettingRow';
import { Tag } from '../../components/Tag';
import type { ClusterAccessStatus } from '../../ipc/generated/ClusterAccessStatus';
import type { UiError } from '../../ipc/generated/UiError';

export interface ClusterLifecycleCardProps {
  readonly access: ClusterAccessStatus | null;
  readonly accessError: UiError | null;
  readonly serverType: string | null;
  readonly onUp: () => void;
  readonly onApply: () => void;
  readonly onBootstrap: () => void;
  readonly onImport: () => void;
}

export function ClusterLifecycleCard({
  access,
  accessError,
  serverType,
  onUp,
  onApply,
  onBootstrap,
  onImport,
}: ClusterLifecycleCardProps) {
  const effectiveSku = access?.serverType ?? serverType;
  const infraSub = access?.provisioned
    ? `Provisioned server ${access.serverName ?? 'control plane'}${effectiveSku ? ` (${effectiveSku})` : ''}`
    : effectiveSku
      ? `Not provisioned yet · default machine ${effectiveSku}`
      : 'Not provisioned yet · set a Hetzner server type when applying';

  return (
    <Card title="Cluster lifecycle">
      {access === null && accessError !== null && (
        <CardRow label="Local state" sub={accessError.message} />
      )}
      <CardRow
        label="Provision & bootstrap"
        sub="Runs apply, SSH kubeconfig fetch, and 6-stage GitOps bootstrap in one flow (`up`)."
        control={
          <Button size={26} variant="primary" icon={CubeIcon} onClick={onUp}>
            Up…
          </Button>
        }
      />
      <CardRow
        label="Infrastructure"
        sub={infraSub}
        value={access?.provisioned ? 'Provisioned' : 'Not provisioned'}
        control={
          <Button size={26} icon={WrenchIcon} onClick={onApply}>
            Apply…
          </Button>
        }
      />
      <CardRow
        label="Control plane"
        sub="Installs Cilium CNI, Argo CD, root Application, CRDs, and PlatformStack (`cluster-bootstrap`)."
        control={
          <Button size={26} icon={StackIcon} onClick={onBootstrap}>
            Bootstrap cluster…
          </Button>
        }
      />
      <CardRow
        label="Recover local state"
        sub="Rebuilds target state.json from live `apprafter=true` Hetzner Cloud resources (`import`)."
        control={
          <Button size={26} icon={ArrowsClockwiseIcon} onClick={onImport}>
            Import state…
          </Button>
        }
      />
      <CardRow
        label="Plan infrastructure"
        sub="Previewing an unapplied `plan` diff is not implemented in AppRafter yet (`apprafter plan`)."
        disabled
        value={<Tag variant="outline">Unavailable</Tag>}
      />
      <CardRow
        label="Upgrade tier"
        sub="Hardware tier upgrades (`apprafter upgrade-tier`) are not implemented in AppRafter yet."
        disabled
        value={<Tag variant="outline">Unavailable</Tag>}
      />
    </Card>
  );
}
