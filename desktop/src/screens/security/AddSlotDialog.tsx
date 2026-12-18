// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Add a way to open secrets (`lock slot add`, D.4b §7.1):
// (1) pick an addable kind for this OS and store (or auto-plan when fixed/unique);
// (2) show replacement warnings (B77) and slot costs (B61/Q1/B70/B76) BEFORE any secret, then
//     collect + validate material via `op_slot_material` (and confirm B2 on short account pw);
// (3) hand `SlotAddPlan.plan` (`Gesture::StoreSecret`) to `PlanConfirm` for a fresh secret.
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { Button } from '../../components/Button';
import { ChoiceCardGroup } from '../../components/ChoiceCardGroup';
import { ErrorPanel } from '../../components/ErrorPanel';
import { Modal } from '../../components/Modal';
import { PasswordField } from '../../components/PasswordField';
import { PlanConfirm } from '../../components/PlanConfirm';
import { useToast } from '../../components/Toast';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import type { AuthInfo } from '../../ipc/generated/AuthInfo';
import type { LockSlotKind } from '../../ipc/generated/LockSlotKind';
import type { OpId } from '../../ipc/generated/OpId';
import type { Os } from '../../ipc/generated/Os';
import type { PasswordAdvice } from '../../ipc/generated/PasswordAdvice';
import type { SlotAddPlan } from '../../ipc/generated/SlotAddPlan';
import type { SlotView } from '../../ipc/generated/SlotView';
import type { UiError } from '../../ipc/generated/UiError';
import { holdPlan, releasePlan } from '../../ipc/heldPlans';
import {
  ACCOUNT_CHECK_ONCE_NOTE,
  ACCOUNT_PASSWORD_FIELD,
  ACCOUNT_PASSWORD_WAY_LABEL,
  ACCOUNT_PASSWORD_WAY_SUB,
  ADD_ANYWAY,
  ADD_SLOT_TITLE,
  LOCK_PASSWORD_WAY_LABEL,
  LOCK_PASSWORD_WAY_SUB,
  PASSWORD_FIELD,
  PASSWORD_HINT,
  PASSWORDS_DIFFER,
  REPEAT_FIELD,
  SLOT_NOTE_LINES,
  shortAccountPasswordAsk,
  shortWarning,
  slotAddedSummary,
  slotReplacesLine,
  TYPE_A_PASSWORD,
  typedSlotKinds,
} from '../../state/lockText';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import { type AddableSlotKind, addableKinds } from './ways';

export interface AddSlotDialogProps {
  readonly os: Os;
  readonly slots: readonly SlotView[];
  readonly onlyRecoveryHere: boolean;
  readonly auth: AuthInfo | null;
  readonly initialKind?: AddableSlotKind | undefined;
  readonly plan: (kind: LockSlotKind) => Promise<SlotAddPlan>;
  readonly supplyMaterial: (opId: OpId, secret: string) => Promise<PasswordAdvice | null>;
  readonly onDone: () => void;
  readonly onClose: () => void;
}

export function AddSlotDialog(p: AddSlotDialogProps) {
  const scope = useScope();
  const toast = useToast();
  const choices = addableKinds(p.os, p.slots);
  const autoKind =
    p.initialKind !== undefined && choices.includes(p.initialKind)
      ? p.initialKind
      : choices.length === 1
        ? choices[0]
        : undefined;
  const [selectedKind, setSelectedKind] = useState<AddableSlotKind | null>(
    autoKind ?? choices[0] ?? null,
  );
  const [addPlan, setAddPlan] = useState<SlotAddPlan | null>(null);
  const [materialReady, setMaterialReady] = useState(false);
  const [pendingShort, setPendingShort] = useState<PasswordAdvice | null>(null);
  const [secret, setSecret] = useState('');
  const [repeat, setRepeat] = useState('');
  const [busy, setBusy] = useState(autoKind !== undefined);
  const [line, setLine] = useState<string | null>(null);
  const [error, setError] = useState<UiError | null>(null);
  const [failure, showFailure] = useShownFailure();
  const failed = useRef(false);
  const autoPlanned = useRef(false);

  const dropHeld = (heldPlan: SlotAddPlan | null) => {
    if (heldPlan === null) return;
    const id = heldPlan.plan.opId;
    releasePlan(id);
    api.opDiscard(id).catch((e: unknown) => console.error(`op_discard ${id} failed:`, e));
  };

  const close = () => {
    dropHeld(addPlan);
    p.onClose();
  };

  const startPlan = async (kind: LockSlotKind) => {
    setBusy(true);
    setLine(null);
    setError(null);
    try {
      const got = await p.plan(kind);
      if (scope.gone()) {
        api.opDiscard(got.plan.opId).catch(() => {});
        return;
      }
      holdPlan(scope, got.plan.opId);
      setAddPlan(got);
    } catch (reason) {
      setError(uiErrorOf(reason));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (autoKind === undefined || autoPlanned.current) return;
    autoPlanned.current = true;
    void startPlan(autoKind);
  });

  if (failure !== null) {
    return (
      <Modal title={ADD_SLOT_TITLE} width={520} onClose={p.onClose}>
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  if (addPlan !== null && materialReady) {
    const storeKinds = typedSlotKinds(
      p.slots.map((s) => s.kind),
      p.onlyRecoveryHere,
    );
    return (
      <PlanConfirm
        view={addPlan.plan}
        title={ADD_SLOT_TITLE}
        confirmLabel="Add"
        auth={p.auth}
        storeKinds={storeKinds}
        body={
          addPlan.notes.length > 0 ? (
            <ul className="lock-slot-notes">
              {addPlan.notes.map((n) => (
                <li key={n.kind}>{SLOT_NOTE_LINES[n.kind]}</li>
              ))}
            </ul>
          ) : undefined
        }
        onDone={(result) => {
          toast({ message: slotAddedSummary(result), end: 'done' });
          p.onDone();
        }}
        onFailed={(err, change) => {
          failed.current = true;
          showFailure(err, change);
          p.onDone();
        }}
        onClose={() => {
          if (!failed.current) p.onClose();
        }}
      />
    );
  }

  const submitMaterial = async (event: FormEvent) => {
    event.preventDefault();
    if (addPlan === null || busy || pendingShort !== null) return;
    setLine(null);
    setError(null);
    if (addPlan.kind === 'password') {
      if (secret === '') {
        setLine(TYPE_A_PASSWORD);
        return;
      }
      if (secret !== repeat) {
        setLine(PASSWORDS_DIFFER);
        return;
      }
    } else if (secret === '') {
      setLine('Type your account password.');
      return;
    }
    const sent = secret;
    setSecret('');
    setRepeat('');
    setBusy(true);
    try {
      const advice = await p.supplyMaterial(addPlan.plan.opId, sent);
      if (addPlan.kind === 'os_password' && advice?.kind === 'short') {
        setPendingShort(advice);
      } else {
        setMaterialReady(true);
      }
    } catch (reason) {
      setError(uiErrorOf(reason));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={ADD_SLOT_TITLE} width={520} onClose={close}>
      {addPlan === null ? (
        <div className="lock-add">
          {error !== null ? (
            <ErrorPanel error={error} />
          ) : choices.length === 0 ? (
            <p className="lock-notes">No additional ways to open secrets can be added here.</p>
          ) : autoKind !== undefined ? (
            <p className="lock-notes">Preparing…</p>
          ) : (
            <>
              <ChoiceCardGroup<AddableSlotKind>
                legend="Choose a way to add"
                value={selectedKind}
                columns={2}
                options={choices.map((kind) =>
                  kind === 'os_password'
                    ? {
                        value: 'os_password',
                        label: ACCOUNT_PASSWORD_WAY_LABEL,
                        sub: ACCOUNT_PASSWORD_WAY_SUB,
                      }
                    : {
                        value: 'password',
                        label: LOCK_PASSWORD_WAY_LABEL,
                        sub: LOCK_PASSWORD_WAY_SUB,
                      },
                )}
                onChange={(kind) => setSelectedKind(kind)}
              />
              <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 12 }}>
                <Button size={28} onClick={close} disabled={busy}>
                  Cancel
                </Button>
                <Button
                  size={28}
                  variant="primary"
                  disabled={busy || selectedKind === null}
                  onClick={() => {
                    if (selectedKind !== null) void startPlan(selectedKind);
                  }}
                >
                  Continue
                </Button>
              </div>
            </>
          )}
        </div>
      ) : (
        <form
          className="lock-add"
          onSubmit={(event) => {
            void submitMaterial(event);
          }}
        >
          {addPlan.replaces.length > 0 && (
            <p className="lock-notes" data-tone="warn">
              {slotReplacesLine(addPlan.replaces)}
            </p>
          )}
          {addPlan.notes.length > 0 && (
            <ul className="lock-slot-notes">
              {addPlan.notes.map((n) => (
                <li key={n.kind}>{SLOT_NOTE_LINES[n.kind]}</li>
              ))}
            </ul>
          )}
          {addPlan.kind === 'os_password' ? (
            <>
              <p className="lock-notes">{ACCOUNT_CHECK_ONCE_NOTE}</p>
              <PasswordField
                label={ACCOUNT_PASSWORD_FIELD}
                value={secret}
                onChange={setSecret}
                mono={false}
                readOnly={busy || pendingShort !== null}
              />
              {pendingShort !== null && pendingShort.kind === 'short' && (
                <div className="lock-advice" role="alert">
                  <p data-tone="warn">
                    {shortAccountPasswordAsk(pendingShort.chars, pendingShort.recommended)}
                  </p>
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginTop: 8 }}>
                    <Button
                      size={28}
                      variant="primary"
                      onClick={() => {
                        setPendingShort(null);
                        setMaterialReady(true);
                      }}
                    >
                      {ADD_ANYWAY}
                    </Button>
                    <Button size={28} onClick={close}>
                      Cancel
                    </Button>
                  </div>
                </div>
              )}
            </>
          ) : (
            <>
              <PasswordField
                label={PASSWORD_FIELD}
                value={secret}
                onChange={setSecret}
                hint={
                  shortWarning(secret) === null ? (
                    PASSWORD_HINT
                  ) : (
                    <span data-tone="warn">{shortWarning(secret)}</span>
                  )
                }
                mono={false}
                readOnly={busy}
              />
              <PasswordField
                label={REPEAT_FIELD}
                value={repeat}
                onChange={setRepeat}
                mono={false}
                readOnly={busy}
              />
            </>
          )}
          {line !== null && (
            <p className="lock-line" role="alert">
              {line}
            </p>
          )}
          {error !== null && <ErrorPanel error={error} />}
          {pendingShort === null && (
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 12 }}>
              <Button size={28} onClick={close} disabled={busy}>
                Cancel
              </Button>
              <Button type="submit" size={28} variant="primary" disabled={busy}>
                Continue
              </Button>
            </div>
          )}
        </form>
      )}
    </Modal>
  );
}
