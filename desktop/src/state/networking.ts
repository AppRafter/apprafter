// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Networking live reads (D.9 / WI-1200): public IP, domains/certs/firewall inventory,
// and egress posture, each owned by the tab's readId allocator and cancel path.
import { type UseQueryResult, useQuery } from '@tanstack/react-query';
import { useEffect, useMemo, useRef } from 'react';
import { networkDomainsList, networkEgressShow, networkIp, readCancel } from '../ipc/api';
import type { EgressStatus } from '../ipc/generated/EgressStatus';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { NetworkingDomainsReport } from '../ipc/generated/NetworkingDomainsReport';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { TargetPublicIpReport } from '../ipc/generated/TargetPublicIpReport';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { type LiveReadHost, useD5LiveRead } from './live';

export interface NetworkReadShared {
  readonly target: string;
  readonly nextReadId: () => ReadId;
  readonly onCancelError: (reason: unknown) => void;
  readonly refresh: Refresh;
  readonly live: boolean;
  readonly visibility: WindowVisibility;
  readonly pauseHidden: boolean;
}

export function useNetworkIpRead({
  target,
  nextReadId,
  onCancelError,
  readIp = networkIp,
  cancelRead = readCancel,
}: {
  readonly target: string;
  readonly nextReadId: () => ReadId;
  readonly onCancelError: (reason: unknown) => void;
  readonly readIp?: (target: string, readId: ReadId) => Promise<TargetPublicIpReport>;
  readonly cancelRead?: (readId: ReadId) => Promise<void>;
}): UseQueryResult<TargetPublicIpReport> {
  const inflightIdRef = useRef<ReadId | null>(null);
  const nextRef = useRef(nextReadId);
  nextRef.current = nextReadId;
  const cancelRef = useRef(cancelRead);
  cancelRef.current = cancelRead;
  const onCancelRef = useRef(onCancelError);
  onCancelRef.current = onCancelError;

  useEffect(() => {
    return () => {
      const pending = inflightIdRef.current;
      if (pending !== null) {
        inflightIdRef.current = null;
        cancelRef.current(pending).catch(onCancelRef.current);
      }
    };
  }, []);

  return useQuery({
    queryKey: ['network-ip', target],
    retry: false,
    queryFn: async () => {
      const id = nextRef.current();
      inflightIdRef.current = id;
      try {
        return await readIp(target, id);
      } finally {
        if (inflightIdRef.current === id) {
          inflightIdRef.current = null;
        }
      }
    },
  });
}

export function useNetworkDomainsRead({
  target,
  nextReadId,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
  readDomains = networkDomainsList,
  cancelRead = readCancel,
}: NetworkReadShared & {
  readonly readDomains?: (
    target: string,
    readId: ReadId,
  ) => Promise<LiveRead<NetworkingDomainsReport>>;
  readonly cancelRead?: (readId: ReadId) => Promise<void>;
}): UseQueryResult<LiveRead<NetworkingDomainsReport>> {
  const host = useMemo<LiveReadHost<NetworkingDomainsReport>>(
    () => ({
      nextReadId,
      read: (t, id) => readDomains(t, id),
      readCancel: (id) => cancelRead(id),
      onCancelError,
    }),
    [readDomains, nextReadId, cancelRead, onCancelError],
  );
  return useD5LiveRead<NetworkingDomainsReport>({
    target,
    kind: 'network-domains',
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export function useNetworkEgressRead({
  target,
  nextReadId,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
  readEgress = networkEgressShow,
  cancelRead = readCancel,
}: NetworkReadShared & {
  readonly readEgress?: (target: string, readId: ReadId) => Promise<LiveRead<EgressStatus>>;
  readonly cancelRead?: (readId: ReadId) => Promise<void>;
}): UseQueryResult<LiveRead<EgressStatus>> {
  const host = useMemo<LiveReadHost<EgressStatus>>(
    () => ({
      nextReadId,
      read: (t, id) => readEgress(t, id),
      readCancel: (id) => cancelRead(id),
      onCancelError,
    }),
    [readEgress, nextReadId, cancelRead, onCancelError],
  );
  return useD5LiveRead<EgressStatus>({
    target,
    kind: 'network-egress',
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}
