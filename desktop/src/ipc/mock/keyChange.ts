// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Mock IPC for key changes: Replace keys…, New recovery key…, and finishing an unfinished change.
import type { InvokeArgs } from '@tauri-apps/api/core';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../generated/errors';
import type { KeyChangeFinished } from '../generated/KeyChangeFinished';
import type { KeysRotated } from '../generated/KeysRotated';
import type { OpId } from '../generated/OpId';
import type { PasswordAdvice } from '../generated/PasswordAdvice';
import type { RotateAnswered } from '../generated/RotateAnswered';
import type { RotateKind } from '../generated/RotateKind';
import type { RotatePlan } from '../generated/RotatePlan';
import type { RotateQuestionView } from '../generated/RotateQuestionView';
import type { RotateRow } from '../generated/RotateRow';
import type { SecretsMode } from '../generated/SecretsMode';
import type { SlotFate } from '../generated/SlotFate';
import type { SlotRef } from '../generated/SlotRef';
import type { SlotView } from '../generated/SlotView';
import type { UiError } from '../generated/UiError';
import {
  MOCK_PASSWORD_SLOT_ID,
  MOCK_RECOVERY_KEY,
  MOCK_RECOVERY_SLOT_ID,
  MOCK_STORE_PASSWORD,
} from './lock';
import type { Handler, MockOps } from './ops';

const STORE = '~/.config/apprafter';
const STORE_ID = '3f9c0a1b7d2e4c56';
const NEW_PASSWORD_SLOT_ID = '5f60718200112233445566778899aabb';
const NEW_RECOVERY_SLOT_ID = '7e8f90a1b2c3d4e5f60718293a4b5c6d';
const NEW_VAULT_ID = 'b'.repeat(32);

const canonical = (key: string) => key.toLowerCase().replace(/[\s-]/g, '');

const uiError = (
  code: string | null,
  message: string,
  fields: UiError['fields'] = {},
): UiError => ({
  code,
  message,
  help: null,
  causes: [],
  fields,
});

const recoveryKeyInvalid = (reason: string): UiError =>
  uiError(
    CORE_ERROR_CODES.SECRETS_RECOVERY_KEY_INVALID,
    `that recovery key is not right (${reason})`,
    { reason },
  );

const stages = (titles: readonly string[]) =>
  titles.map((title, i) => ({
    kind: 'stage' as const,
    index: i + 1,
    total: titles.length,
    title,
  }));

interface PendingKeyChange {
  readonly kind: RotateKind;
  readonly finishing: boolean;
  readonly storeKey: RotatePlan['storeKey'];
  readonly rows: readonly RotateRow[];
  readonly newLockPassword: boolean;
  opened: boolean;
  openedWith: SlotRef | null;
  steps: RotateQuestionView[];
  current: RotateQuestionView | null;
  newPassword: string | null;
  kept: SlotRef[];
  dropped: { slot: SlotRef; why: 'declined' }[];
  replaced: SlotRef[];
  added: SlotRef[];
  shownKey: { saved: boolean } | null;
}

export interface MockKeyChangeDeps {
  readonly engine: MockOps;
  readonly mode: () => SecretsMode;
  readonly setMode: (next: SecretsMode) => void;
  readonly rotationRunning: () => boolean;
  readonly slots: () => readonly SlotView[];
  readonly verifyStoreSecret: (typed: unknown) => Promise<void>;
}

export interface MockKeyChange {
  readonly owns: (opId: OpId) => boolean;
  readonly handlers: Readonly<Record<string, Handler>>;
}

function slotRefOf(slot: SlotView): SlotRef {
  return {
    id: slot.id ?? MOCK_PASSWORD_SLOT_ID,
    kind: slot.kind,
    label: slot.label,
  };
}

function fateFor(kind: RotateKind, slot: SlotView): SlotFate {
  switch (slot.kind) {
    case 'password':
      return kind === 'rekey' ? { fate: 'replaced' } : { fate: 'kept_if_given' };
    case 'os_password':
      return { fate: 'kept_if_given' };
    case 'recovery_key':
      return kind === 'recovery' ? { fate: 'replaced' } : { fate: 'kept_or_new' };
    default:
      return { fate: 'dropped', why: 'gesture_not_here' };
  }
}

export function mockKeyChange(deps: MockKeyChangeDeps): MockKeyChange {
  const plans = new Map<OpId, PendingKeyChange>();
  let storePassword = MOCK_STORE_PASSWORD;
  const argsOf = (args: InvokeArgs | undefined) => (args ?? {}) as Record<string, unknown>;
  const notFound = (opId: unknown) =>
    uiError(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND, `operation ${opId} has no pending plan`, {
      opId: opId as OpId,
    });

  const planFor = (kind: RotateKind): Promise<RotatePlan> | RotatePlan => {
    const mode = deps.mode();
    if (mode === 'rotating') {
      if (deps.rotationRunning()) {
        return Promise.reject(
          uiError(
            CORE_ERROR_CODES.SECRETS_KEY_CHANGE_RUNNING,
            `a key change of the target store at ${STORE} is running in another AppRafter process — try again when it ends`,
            { store: STORE },
          ),
        );
      }
      const pending: PendingKeyChange = {
        kind,
        finishing: true,
        storeKey: { caches: 0, targets: 0, orphans: 0 },
        rows: [],
        newLockPassword: false,
        opened: false,
        openedWith: null,
        steps: [],
        current: null,
        newPassword: null,
        kept: [],
        dropped: [],
        replaced: [],
        added: [],
        shownKey: null,
      };
      const plan = deps.engine.registerPlan(
        {
          class: 'bounded',
          title: `Finish the key change of the target store at ${STORE}`,
          changes: [
            {
              kind: 'Vault',
              object: `${STORE}/vault`,
              action: 'keep',
              detail: 'the one the key change wrote: nothing in it is re-made',
            },
            {
              kind: 'StoreFile',
              object: 'store.yaml',
              action: 'update',
              detail: '`secrets: locked`: the interrupted key change marked done',
            },
          ],
          target: null,
        },
        {
          events: stages(['Handing over the Windows Hello keys dropped', 'Finishing']),
          end: () => {
            if (!pending.opened || pending.openedWith === null) {
              return {
                error: uiError(null, 'open the store first before finishing the key change'),
              };
            }
            deps.setMode('locked');
            const result: KeyChangeFinished = {
              store: STORE,
              storeId: STORE_ID,
              what: 'finished',
              vaultId: NEW_VAULT_ID,
              openedWith: pending.openedWith,
              cachesResealed: 1,
              cachesLeft: [],
              orphans: [],
              setAside: [],
              helloKeys: [],
            };
            return { result };
          },
        },
      );
      plans.set(plan.opId, pending);
      return {
        plan,
        kind,
        finishing: true,
        interrupted: true,
        rows: [],
        storeKey: { caches: 0, targets: 0, orphans: 0 },
        newLockPassword: false,
      };
    }

    if (mode === 'locking' || mode === 'unlocking') {
      return Promise.reject(
        uiError(
          CORE_ERROR_CODES.SECRETS_LOCK_INCOMPLETE,
          `the target store at ${STORE} has an unfinished lock change`,
        ),
      );
    }
    if (mode !== 'locked') {
      return Promise.reject(uiError(null, `the target store at ${STORE} is not locked`));
    }

    const rows: RotateRow[] = deps.slots().map((slot) => ({
      slot: slotRefOf(slot),
      fate: fateFor(kind, slot),
    }));
    const newLockPassword = kind === 'rekey' && rows.some((r) => r.slot.kind === 'password');
    const storeKey = { caches: 2, targets: 1, orphans: 0 };
    const pending: PendingKeyChange = {
      kind,
      finishing: false,
      storeKey,
      rows,
      newLockPassword,
      opened: false,
      openedWith: null,
      steps: [],
      current: null,
      newPassword: null,
      kept: [],
      dropped: [],
      replaced: [],
      added: [],
      shownKey: null,
    };
    const title =
      kind === 'recovery'
        ? `Make a new recovery key for the target store at ${STORE}`
        : `Replace the keys of the target store at ${STORE}`;
    const plan = deps.engine.registerPlan(
      {
        class: 'bounded',
        title,
        changes: [
          {
            kind: 'Vault',
            object: `${STORE}/vault`,
            action: 'replace',
            detail: 'a new vault key, vault id and store key',
          },
        ],
        target: null,
      },
      {
        events: stages([
          'Marking the key change',
          'Writing the new vault',
          'Re-encrypting cached secrets',
          'Retiring the old store key',
          'Handing over Windows Hello keys of the ways in dropped',
          'Finishing',
        ]),
        end: () => {
          if (!pending.opened || pending.current !== null || pending.openedWith === null) {
            return { error: uiError(null, 'answer every question before starting') };
          }
          if (pending.newPassword !== null) storePassword = pending.newPassword;
          deps.setMode('locked');
          const result: KeysRotated = {
            store: STORE,
            storeId: STORE_ID,
            kind,
            vaultId: NEW_VAULT_ID,
            openedWith: pending.openedWith,
            kept: pending.kept,
            replaced: pending.replaced,
            added: pending.added,
            dropped: pending.dropped,
            cachesResealed: 2,
            cachesLeft: [],
            orphans: [],
            setAside: [],
            helloKeys: [],
          };
          return { result };
        },
      },
    );
    plans.set(plan.opId, pending);
    return {
      plan,
      kind,
      finishing: false,
      interrupted: false,
      rows,
      storeKey,
      newLockPassword,
    };
  };

  const advance = (entry: PendingKeyChange): RotateQuestionView | null => {
    const next = entry.steps.shift() ?? null;
    entry.current = next;
    entry.shownKey = next?.kind === 'new_recovery_key' ? { saved: false } : null;
    return next;
  };

  const handlers: Record<string, Handler> = {
    op_plan_rekey: () => planFor('rekey'),
    op_plan_recovery: () => planFor('recovery'),
    op_key_change_open: async (args): Promise<RotateQuestionView | null> => {
      const { opId, typed } = argsOf(args);
      const entry = plans.get(opId as OpId);
      if (entry === undefined) return Promise.reject(notFound(opId));
      await deps.verifyStoreSecret(typed);
      const isRecovery =
        typeof typed === 'string' && canonical(typed) === canonical(MOCK_RECOVERY_KEY);
      const passwordSlot = entry.rows.find((r) => r.slot.kind === 'password')?.slot ?? {
        id: MOCK_PASSWORD_SLOT_ID,
        kind: 'password' as const,
        label: 'lock password',
      };
      const recoverySlot = entry.rows.find((r) => r.slot.kind === 'recovery_key')?.slot ?? {
        id: MOCK_RECOVERY_SLOT_ID,
        kind: 'recovery_key' as const,
        label: 'recovery key',
      };
      entry.opened = true;
      entry.openedWith = isRecovery ? recoverySlot : passwordSlot;
      if (entry.finishing) return null;

      entry.steps = [];
      if (entry.newLockPassword) {
        entry.steps.push({ kind: 'new_lock_password' });
        entry.replaced.push(passwordSlot);
      }
      for (const row of entry.rows) {
        if (row.fate.fate === 'kept_if_given') {
          if (row.slot.id === entry.openedWith.id) {
            entry.kept.push(row.slot);
          } else {
            entry.steps.push({
              kind: 'keep',
              slot: row.slot,
              onlyRecoveryAfterDrop:
                !entry.newLockPassword &&
                entry.rows.every(
                  (other) => other.slot.id === row.slot.id || other.slot.kind === 'recovery_key',
                ),
            });
          }
        }
      }
      if (entry.kind === 'rekey') {
        const recRow = entry.rows.find((r) => r.fate.fate === 'kept_or_new');
        if (recRow !== undefined) {
          if (entry.openedWith.kind === 'recovery_key') {
            entry.kept.push(recRow.slot);
          } else {
            entry.steps.push({ kind: 'keep_recovery_key', slot: recRow.slot });
          }
        }
      } else {
        const recRow = entry.rows.find((r) => r.slot.kind === 'recovery_key');
        if (recRow !== undefined) entry.replaced.push(recRow.slot);
        entry.steps.push({
          kind: 'new_recovery_key',
          newKey: { recoveryKey: MOCK_RECOVERY_KEY, slotId: NEW_RECOVERY_SLOT_ID },
        });
      }
      return advance(entry);
    },
    op_key_change_answer: (args): Promise<RotateAnswered> | RotateAnswered => {
      const { opId, typed } = argsOf(args);
      const entry = plans.get(opId as OpId);
      if (entry === undefined || !entry.opened || entry.current === null) {
        return Promise.reject(notFound(opId));
      }
      const text = typeof typed === 'string' ? typed : '';
      const q = entry.current;
      switch (q.kind) {
        case 'new_lock_password': {
          if (text === '') {
            return {
              kind: 'again',
              why: {
                kind: 'refused',
                error: uiError(
                  CORE_ERROR_CODES.SECRETS_PASSWORD_REFUSED,
                  'a lock password cannot be empty',
                  { reason: 'empty' },
                ),
              },
            };
          }
          if (text.toUpperCase().startsWith('APPRAFTER-RECOVERY-KEY')) {
            return {
              kind: 'again',
              why: {
                kind: 'refused',
                error: uiError(
                  CORE_ERROR_CODES.SECRETS_PASSWORD_REFUSED,
                  'that has the shape of a recovery key',
                  { reason: 'recovery_key_shape' },
                ),
              },
            };
          }
          entry.newPassword = text;
          entry.added.push({
            id: NEW_PASSWORD_SLOT_ID,
            kind: 'password',
            label: 'lock password',
          });
          const chars = Array.from(text).length;
          const advice: PasswordAdvice | null =
            chars < 15 ? { kind: 'short', chars, recommended: 15 } : null;
          return { kind: 'taken', advice, next: advance(entry) };
        }
        case 'keep': {
          if (text === '') {
            return { kind: 'again', why: { kind: 'empty' } };
          }
          if (text === 'drop') {
            entry.dropped.push({ slot: q.slot, why: 'declined' });
            return { kind: 'taken', advice: null, next: advance(entry) };
          }
          if (text === storePassword) {
            entry.kept.push(q.slot);
            return { kind: 'taken', advice: null, next: advance(entry) };
          }
          return { kind: 'again', why: { kind: 'wrong' } };
        }
        case 'keep_recovery_key': {
          if (text === '') {
            entry.replaced.push(q.slot);
            entry.steps.unshift({
              kind: 'new_recovery_key',
              newKey: { recoveryKey: MOCK_RECOVERY_KEY, slotId: NEW_RECOVERY_SLOT_ID },
            });
            return { kind: 'taken', advice: null, next: advance(entry) };
          }
          if (canonical(text) === canonical(MOCK_RECOVERY_KEY)) {
            entry.kept.push(q.slot);
            return { kind: 'taken', advice: null, next: advance(entry) };
          }
          return { kind: 'again', why: { kind: 'wrong' } };
        }
        case 'new_recovery_key': {
          if (!entry.shownKey?.saved) {
            return Promise.reject(
              uiError(null, 'the recovery key is typed back only once it is saved'),
            );
          }
          if (canonical(text) !== canonical(MOCK_RECOVERY_KEY)) {
            return {
              kind: 'again',
              why: { kind: 'refused', error: recoveryKeyInvalid('mismatch') },
            };
          }
          entry.added.push({
            id: NEW_RECOVERY_SLOT_ID,
            kind: 'recovery_key',
            label: 'recovery key',
          });
          return { kind: 'taken', advice: null, next: advance(entry) };
        }
        case 'confirm_hello':
          return Promise.reject(uiError(null, 'Windows Hello cannot be confirmed here'));
      }
    },
    copy_recovery_key: (args) => {
      const { opId } = argsOf(args);
      const entry = plans.get(opId as OpId);
      if (entry === undefined) return Promise.reject(notFound(opId));
      if (entry.shownKey === null) {
        return Promise.reject(
          uiError(null, 'this key change has no recovery key to copy right now'),
        );
      }
      if (entry.shownKey.saved) {
        return Promise.reject(
          uiError(null, 'the recovery key is not copied again once it is saved'),
        );
      }
      return null;
    },
    op_recovery_key_saved: (args) => {
      const { opId } = argsOf(args);
      const entry = plans.get(opId as OpId);
      if (entry === undefined) return Promise.reject(notFound(opId));
      if (entry.shownKey !== null) entry.shownKey.saved = true;
      return null;
    },
  };

  return {
    owns: (opId) => plans.has(opId),
    handlers,
  };
}
