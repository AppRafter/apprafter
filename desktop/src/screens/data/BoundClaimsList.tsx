// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Renders bound ResourceClaims with their owning Application workload / Argo CD
// registration, linking directly to Applications when navigation is wired.
import type { ReactNode } from 'react';
import { ArrowSquareOutIcon } from '../../components/icons';
import type { BoundClaimRef } from '../../ipc/generated/BoundClaimRef';
import type { AppNavigationTarget } from '../apps/AppsScreenHost';

export interface BoundClaimsListProps {
  readonly boundClaims: readonly BoundClaimRef[] | null | undefined;
  readonly boundApps: readonly string[] | null | undefined;
  readonly refCount?: number;
  readonly onOpenApp?: ((target: AppNavigationTarget) => void) | undefined;
  readonly mode: 'table' | 'detail';
}

export function BoundClaimsList({
  boundClaims,
  boundApps,
  refCount = 0,
  onOpenApp,
  mode,
}: BoundClaimsListProps): ReactNode {
  if (boundClaims == null && boundApps == null) {
    if (mode === 'detail') return 'Unavailable';
    return refCount > 0 ? `${refCount} claim(s)` : '0';
  }

  const entries: readonly BoundClaimRef[] =
    boundClaims != null && boundClaims.length > 0
      ? boundClaims
      : (boundApps ?? []).map((claimName) => ({
          claimName,
          namespace: '',
          workload: null,
          registration: null,
          project: null,
        }));

  if (entries.length === 0) {
    if (mode === 'detail') return '0 (unused)';
    return refCount > 0 ? `${refCount} claim(s)` : '0';
  }

  return (
    <div className="data-chips">
      {entries.map((claim) => {
        const hasApp = claim.registration !== null || claim.workload !== null;
        const primary =
          claim.workload !== null
            ? claim.registration !== null && claim.registration !== claim.workload
              ? `${claim.registration} / ${claim.workload}`
              : claim.workload
            : (claim.registration ?? claim.claimName);
        const claimAddr =
          claim.namespace.length > 0 ? `${claim.namespace}/${claim.claimName}` : claim.claimName;
        const tooltip = hasApp
          ? `Open ${claim.registration ?? claim.workload} in Applications (claim: ${claimAddr})`
          : `Claim ${claimAddr} (no owning Application)`;
        const key = `${claim.namespace}/${claim.claimName}`;

        if (onOpenApp !== undefined && hasApp) {
          return (
            <button
              key={key}
              type="button"
              className="chip data-chip-link"
              title={tooltip}
              onClick={() =>
                onOpenApp({
                  registration: claim.registration ?? undefined,
                  workload: claim.workload ?? undefined,
                  project: claim.project ?? undefined,
                  namespace: claim.namespace.length > 0 ? claim.namespace : undefined,
                })
              }
            >
              <span className="data-chip-text">{primary}</span>
              <ArrowSquareOutIcon className="data-chip-icon" aria-hidden="true" />
            </button>
          );
        }

        return (
          <span key={key} className="chip data-chip-static" title={tooltip}>
            <span className="data-chip-text">{primary}</span>
          </span>
        );
      })}
    </div>
  );
}
