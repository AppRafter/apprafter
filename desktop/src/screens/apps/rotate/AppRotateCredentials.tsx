// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The registration detail's Rotate credentials button (WI-1253 / D.6): asks the host
// to open the zero-downtime credential rotation review modal for the current registration.
import type { ReactNode } from 'react';
import { Button } from '../../../components/Button';
import { KeyIcon } from '../../../components/icons';
import type { WorkloadRef } from '../../../ipc/generated/WorkloadRef';

export interface AppRotateCredentialsAsk {
  readonly registration: string;
  readonly knownClaims: readonly string[];
}

export interface AppRotateCredentialsWiring {
  readonly onOpen: (ask: AppRotateCredentialsAsk) => void;
}

export function AppRotateCredentialsSection({
  registration,
  workloads,
  knownClaims,
  wiring,
}: {
  readonly registration: string;
  readonly workloads: readonly WorkloadRef[];
  readonly knownClaims: readonly string[];
  readonly wiring: AppRotateCredentialsWiring;
}): ReactNode {
  if (workloads.length === 0) return null;
  return (
    <Button
      size={28}
      icon={KeyIcon}
      onClick={() => wiring.onOpen({ registration, knownClaims })}
      title="Trigger immediate zero-downtime credential rotation for this registration's claims"
    >
      Rotate credentials…
    </Button>
  );
}
