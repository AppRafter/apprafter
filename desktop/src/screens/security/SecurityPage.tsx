// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Security page (WI-476; D.4a §3.14; D.4b-g1/g2): the target store's protection as a view
// of its own beside Targets. Flows open as the app's own overlays outside <Activity> (GOTCHA-158).
import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef } from 'react';
import { PageHeader } from '../../components/PageHeader';
import { uiErrorOf } from '../../ipc/api';
import type { SlotView } from '../../ipc/generated/SlotView';
import { refreshList, useOperations } from '../../ipc/operations';
import { reportUnlessLocked } from '../../ipc/plans';
import { useAppOverlay } from '../../shell/AppOverlays';
import { runningTitle, useKeyChangePoll } from '../../state/keyChange';
import type { KeyChangeAction } from '../../state/keyChangeText';
import { rereadLock, useLockInfo } from '../../state/lockInfo';
import { type ProtectAction, SECURITY_SUB, SECURITY_TITLE } from '../../state/lockText';
import { rereadAppInfo, usePlatform } from '../../state/platform';
import { storeTargetNames, useTargetList } from '../../state/targets';
import { KeyChangeFlow } from './KeyChangeFlow';
import { AddSlotFlow, LockFlow, RemoveSlotFlow } from './LockFlow';
import { StoreProtection, StoreScope } from './StoreProtection';
import type { AddableSlotKind } from './ways';

export function SecurityPage() {
  const info = usePlatform();
  const client = useQueryClient();
  const report = useLockInfo();
  const list = useTargetList();
  const showApp = useAppOverlay();
  const page = useRef<HTMLDivElement>(null);
  useEffect(() => rereadAppInfo(client, false), [client]);
  useEffect(() => {
    page.current?.querySelector<HTMLElement>('h1[tabindex="-1"]')?.focus();
  }, []);
  const slots: readonly SlotView[] =
    report.data?.report?.slots ??
    info.secrets.slots.map((kind) => ({
      id: null,
      kind,
      label: '',
      refused: null,
      notes: [],
    }));
  const open = (action: ProtectAction) =>
    showApp((close) => <LockFlow action={action} onClose={close} />);
  const openKeyChange = (action: KeyChangeAction) =>
    showApp((close) => <KeyChangeFlow action={action} onClose={close} />);
  useKeyChangePoll(info.secrets.mode === 'rotating');
  const busyWith = runningTitle(useOperations());
  useEffect(() => {
    refreshList().catch(reportUnlessLocked('op_list'));
  }, []);
  const openAdd = (initialKind?: AddableSlotKind) =>
    showApp((close) => (
      <AddSlotFlow
        slots={slots}
        {...(initialKind !== undefined && { initialKind })}
        onDone={() => rereadLock(client)}
        onClose={close}
      />
    ));
  const openRemove = (slot: SlotView) =>
    showApp((close) => (
      <RemoveSlotFlow slot={slot} onDone={() => rereadLock(client)} onClose={close} />
    ));
  return (
    <div className="page" ref={page}>
      <PageHeader title={SECURITY_TITLE} size={22} sub={SECURITY_SUB} />
      <div className="security">
        <StoreScope
          store={info.secrets.store}
          targets={list.data === undefined ? null : storeTargetNames(list.data)}
          error={list.isError ? uiErrorOf(list.error) : null}
        />
        <StoreProtection
          os={info.os}
          mode={info.secrets.mode}
          protectedStore={info.secrets.protected}
          onlyRecoveryHere={info.secrets.onlyRecoveryHere}
          problem={info.secrets.problem}
          info={report.data ?? null}
          error={report.isError ? uiErrorOf(report.error) : null}
          onAction={open}
          rotationRunning={info.secrets.rotationRunning}
          busyWith={busyWith}
          onKeyChange={openKeyChange}
          onAddSlot={openAdd}
          onRemoveSlot={openRemove}
        />
      </div>
    </div>
  );
}
