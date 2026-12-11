// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The target store's lock on the mock (D.4a §3.14): where its secrets are (`?secrets=files|locking|
// locked|unlocking`; `?vault=lost`, a locked store whose vault is gone: O8, F20), the Security page's
// report, and the three flows — Protect, Finish, Stop
// protecting — on the ops engine, by Rust's rules where the page can tell: Protect runs only with its
// recovery key typed back, Finish only where a Protect was interrupted, Stop protecting asks for the
// store's secret. A protected store opens with MOCK_STORE_PASSWORD or MOCK_RECOVERY_KEY — T24's first
// test vector, a published value that opens nothing real. Copy copies nothing: the mock has no
// clipboard it may write a key to.
import type { InvokeArgs } from '@tauri-apps/api/core';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../generated/errors';
import type { HolderHardening } from '../generated/HolderHardening';
import type { LockOffPlan } from '../generated/LockOffPlan';
import type { LockOnPlan } from '../generated/LockOnPlan';
import type { LockOnWays } from '../generated/LockOnWays';
import type { LockReport } from '../generated/LockReport';
import type { LockSectionInfo } from '../generated/LockSectionInfo';
import type { LockSlotKind } from '../generated/LockSlotKind';
import type { OpId } from '../generated/OpId';
import type { PasswordAdvice } from '../generated/PasswordAdvice';
import type { PlanView } from '../generated/PlanView';
import type { SecretsInfo } from '../generated/SecretsInfo';
import type { SecretsMode } from '../generated/SecretsMode';
import type { SlotAddPlan } from '../generated/SlotAddPlan';
import type { SlotNote } from '../generated/SlotNote';
import type { SlotRef } from '../generated/SlotRef';
import type { SlotView } from '../generated/SlotView';
import type { UiError } from '../generated/UiError';
import type { Handler, MockOps } from './ops';

/** The mock store's lock password: a demo value, nobody's. */
export const MOCK_STORE_PASSWORD = 'correct horse battery staple';

/** T24's first test vector (c1): the mock store's recovery key, and every new one the mock shows. */
export const MOCK_RECOVERY_KEY =
  'APPRAFTER-RECOVERY-KEY-1\nQQQSY-QCYQ5-RQWZQ-FPG9S-CRGWP-UGPZY-SNZS2-3V9CC-RYDPK-8QARC-0SY3K-4UK';

/** The mock store's lock password slot id (32 hex chars; D.4b-g1a). */
export const MOCK_PASSWORD_SLOT_ID = '1a2b3c4d00112233445566778899aabb';

/** The mock store's account-password slot id (32 hex chars; D.4b-g1a). */
export const MOCK_OS_PASSWORD_SLOT_ID = '2a3b4c5d00112233445566778899aabb';

/** The mock store's recovery slot id (32 hex chars; D.4b B80). */
export const MOCK_RECOVERY_SLOT_ID = '3a4b5c6d00112233445566778899aabb';

const STORE = '~/.config/apprafter';
const STORE_ID = '3f9c0a1b7d2e4c56';

/** A release build's protections on Linux, all taken. */
const HARDENED: HolderHardening = {
  nonDumpable: true,
  denyAttach: null,
  coreOff: true,
  memoryLocked: true,
  processDacl: null,
};

/** A recovery key as Rust compares it: case, spaces and dashes aside. */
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

const recoveryKeyInvalid = (reason: string) =>
  uiError(
    CORE_ERROR_CODES.SECRETS_RECOVERY_KEY_INVALID,
    `that recovery key is not right (${reason})`,
    {
      reason,
    },
  );

export interface MockLock {
  /** Where the store keeps its secrets, as app_info reports it. */
  readonly secrets: () => SecretsInfo;
  readonly mode: () => SecretsMode;
  readonly setMode: (next: SecretsMode) => void;
  readonly rotationRunning: () => boolean;
  readonly setRotationRunning: (running: boolean) => void;
  readonly slots: () => readonly SlotView[];
  /** Whether `secret` opens the store: the lock password or the recovery key, as one field takes either. */
  readonly opens: (secret: unknown) => boolean;
  readonly handlers: Readonly<Record<string, Handler>>;
  /** A terminal's `apprafter lock on` under the app: the store is protected from now. */
  readonly lockFromTerminal: () => void;
  /** A terminal's `apprafter lock off` under the app: the secrets are in files from now. */
  readonly unlockFromTerminal: () => void;
}

/** As the core's `lock::on::title` names them: "targets: a, b", or "no targets". */
const namedTargets = (targets: readonly string[]) =>
  targets.length === 0 ? 'no targets' : `targets: ${targets.join(', ')}`;

/**
 * As Rust's core does, the report and the Protect plan's title name the store's targets as
 * they are at each call: `names` reads the mock store (targets.ts `namesIn`).
 */
export function mockLock(
  engine: MockOps,
  initial: SecretsMode,
  names: () => readonly string[],
  vaultLost = false,
  initialRotationRunning = false,
): MockLock {
  let mode: SecretsMode = vaultLost ? 'locked' : initial;
  let keyChangeRunning = initialRotationRunning;
  /**
   * O8's lost vault, as Rust's store read says it (protection.rs): a lock nothing opens, so not
   * protected, and the core's `vault_unreadable` (`missing`) is the page's problem.
   */
  const lost = () => vaultLost && mode === 'locked';
  const vaultMissing = (): UiError => ({
    ...uiError(CORE_ERROR_CODES.SECRETS_VAULT_UNREADABLE, `the vault ${STORE}/vault is missing`, {
      path: `${STORE}/vault`,
      problem: 'missing',
    }),
    help: `store.yaml says this target store is locked, but its vault is gone, and its secrets are nowhere else: restore ${STORE}/vault from a backup.`,
  });
  /** The recovery key of each Protect plan: whether it was saved, and typed back. */
  const keys = new Map<OpId, { saved: boolean; confirmed: boolean }>();
  /** The new slot material of each Add slot plan (`op_plan_slot_add` -> `op_slot_material`). */
  const slotAdds = new Map<OpId, { kind: LockSlotKind; supplied: boolean; label: string }>();
  const protectWays: LockOnWays = {
    way: 'lock_password',
    fallback: 'sandbox',
    refused: null,
    notes: [],
    emptyEntryFallsBack: false,
  };
  const notFound = (opId: unknown) =>
    uiError(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND, `operation ${opId} has no pending plan`, {
      opId: opId as OpId,
    });
  const protectedNow = () => mode !== 'files' && !lost();
  let mockSlots: SlotView[] = [
    {
      id: MOCK_PASSWORD_SLOT_ID,
      kind: 'password',
      label: 'lock password',
      refused: null,
      notes: [],
    },
    {
      id: MOCK_RECOVERY_SLOT_ID,
      kind: 'recovery_key',
      label: 'recovery key',
      refused: null,
      notes: [],
    },
  ];
  const opens = (secret: unknown) =>
    typeof secret === 'string' &&
    (secret === MOCK_STORE_PASSWORD || canonical(secret) === canonical(MOCK_RECOVERY_KEY));

  const report = (): LockReport => ({
    store: STORE,
    storeId: protectedNow() ? STORE_ID : null,
    // As Rust lists them (list_target_names): every name in the store, unreadable ones too, sorted.
    targets: [...names()],
    mode,
    slots: !protectedNow()
      ? []
      : mode === 'locking' || mode === 'unlocking'
        ? mockSlots.map((slot) => ({ ...slot, id: null, refused: null, notes: [] }))
        : mockSlots,
    windowMinutes: 5,
    window: protectedNow() ? { status: 'app' } : { status: 'closed' },
    // What detect_limits reports on Linux (critic A finding 15): scope 0 is the limit (1 to 3 are
    // not), and the same-user row is always there.
    limits: [
      { kind: 'ptrace_scope', value: 0 },
      { kind: 'same_user_programs' },
      { kind: 'secrets_in_use' },
      { kind: 'hibernation' },
    ],
  });

  const stages = (titles: readonly string[]) =>
    titles.map((title, i) => ({
      kind: 'stage' as const,
      index: i + 1,
      total: titles.length,
      title,
    }));

  const argsOf = (args: InvokeArgs | undefined) => (args ?? {}) as Record<string, unknown>;

  const handlers: Record<string, Handler> = {
    // F20: with the vault gone the report cannot be read (Rust: `lock::status` fails on the slots),
    // and the limits come all the same.
    lock_info: (): LockSectionInfo => {
      const r = report();
      return { report: lost() ? null : r, limits: r.limits, app: HARDENED };
    },
    lock_on_ways: (): LockOnWays => protectWays,
    op_plan_lock_on: (args): Promise<LockOnPlan> | LockOnPlan => {
      const { way, secret } = argsOf(args);
      if (way !== 'lock_password' && way !== 'everyday') {
        return Promise.reject(uiError(null, 'choose how this store opens'));
      }
      if (way === 'everyday' && protectWays.way !== 'account_password') {
        return Promise.reject(
          uiError(
            null,
            'this computer cannot use your account password to open this store right now',
          ),
        );
      }
      if (typeof secret !== 'string' || secret === '') {
        return Promise.reject(
          uiError(
            way === 'everyday'
              ? CORE_ERROR_CODES.SECRETS_ACCOUNT_PASSWORD_REFUSED
              : CORE_ERROR_CODES.SECRETS_PASSWORD_REFUSED,
            way === 'everyday' ? 'type your account password' : 'a lock password cannot be empty',
            { reason: way === 'everyday' ? 'no_password' : 'empty' },
          ),
        );
      }
      if (mode !== 'files') {
        return Promise.reject(uiError(null, "this target store's secrets are protected already"));
      }
      const planWay = way === 'everyday' ? 'account_password' : 'lock_password';
      const entry = { saved: false, confirmed: false };
      const plan: PlanView = engine.registerPlan(
        {
          class: 'bounded',
          title: `Protect the target store at ${STORE} (${namedTargets(names())})`,
          changes: [
            {
              kind: 'Vault',
              object: `${STORE}/vault`,
              action: 'create',
              detail:
                planWay === 'account_password'
                  ? 'opened by your account password on this computer or a recovery key'
                  : 'opened by a lock password or a recovery key',
            },
            {
              kind: 'Credentials',
              object: 'prod-eu',
              action: 'move',
              detail: 'credentials.yaml → vault',
            },
          ],
          target: null,
        },
        {
          events: stages([
            'Writing the vault',
            'Checking the vault',
            'Re-encrypting cached secrets',
            'Removing the secrets from files',
          ]),
          end: () => {
            if (!entry.confirmed) return { error: recoveryKeyInvalid('not_confirmed') };
            mode = 'locked';
            mockSlots =
              planWay === 'account_password'
                ? [
                    {
                      id: MOCK_OS_PASSWORD_SLOT_ID,
                      kind: 'os_password',
                      label: 'alex on workstation',
                      refused: null,
                      notes: [{ kind: 'account_password_offline' }, { kind: 'manages_store' }],
                    },
                    {
                      id: MOCK_RECOVERY_SLOT_ID,
                      kind: 'recovery_key',
                      label: 'recovery key',
                      refused: null,
                      notes: [],
                    },
                  ]
                : [
                    {
                      id: MOCK_PASSWORD_SLOT_ID,
                      kind: 'password',
                      label: 'lock password',
                      refused: null,
                      notes: [],
                    },
                    {
                      id: MOCK_RECOVERY_SLOT_ID,
                      kind: 'recovery_key',
                      label: 'recovery key',
                      refused: null,
                      notes: [],
                    },
                  ];
            return { result: { store: STORE, storeId: STORE_ID, alreadyLocked: false } };
          },
        },
      );
      keys.set(plan.opId, entry);
      const chars = Array.from(secret).length;
      const advice: PasswordAdvice | null =
        chars < 15 ? { kind: 'short', chars, recommended: 15 } : null;
      return {
        plan,
        recoveryKey: MOCK_RECOVERY_KEY,
        recoverySlotId: MOCK_RECOVERY_SLOT_ID,
        way: planWay,
        fallback: null,
        advice,
      };
    },
    op_confirm_recovery_key: (args) => {
      const { opId, typed } = argsOf(args);
      const entry = keys.get(opId as OpId);
      if (entry === undefined) return Promise.reject(notFound(opId));
      if (!entry.saved) {
        return Promise.reject(
          uiError(null, 'the recovery key is typed back only once it is saved'),
        );
      }
      if (typeof typed !== 'string' || canonical(typed) !== canonical(MOCK_RECOVERY_KEY)) {
        // As Rust: a retype after the confirm is checked again, and the last one decides.
        entry.confirmed = false;
        return Promise.reject(recoveryKeyInvalid('mismatch'));
      }
      entry.confirmed = true;
      return null;
    },
    copy_recovery_key: (args) => {
      const { opId } = argsOf(args);
      const entry = keys.get(opId as OpId);
      if (entry === undefined) return Promise.reject(notFound(opId));
      if (entry.saved) {
        return Promise.reject(
          uiError(null, 'the recovery key is not copied again once it is saved'),
        );
      }
      return null;
    },
    op_recovery_key_saved: (args) => {
      const { opId } = argsOf(args);
      const entry = keys.get(opId as OpId);
      if (entry === undefined) return Promise.reject(notFound(opId));
      entry.saved = true;
      return null;
    },
    op_plan_lock_finish: (args) => {
      const { password, recovery } = argsOf(args);
      if (mode !== 'locking') {
        return Promise.reject(
          uiError(null, 'there is no interrupted Protect to finish in this target store'),
        );
      }
      // Rust opens each slot by its own kind (open_slot_at): the second field is a recovery key,
      // never the lock password again (critic A finding 16).
      const isKey =
        typeof recovery === 'string' && canonical(recovery) === canonical(MOCK_RECOVERY_KEY);
      if (password !== MOCK_STORE_PASSWORD || !isKey) {
        return Promise.reject(
          uiError(DESKTOP_ERROR_CODES.AUTH_FAILED, 'authentication failed', { exhausted: false }),
        );
      }
      return engine.registerPlan(
        {
          class: 'bounded',
          title: `Finish protecting the target store at ${STORE}`,
          changes: [],
          target: null,
        },
        {
          end: () => {
            mode = 'locked';
            return { result: { store: STORE, storeId: STORE_ID } };
          },
        },
      );
    },
    op_plan_lock_off: (): LockOffPlan => {
      // As Rust's plan_lock_off: a vault to open makes the plan destructive, its gesture the
      // store's secret. With nothing to open — a store in files, which the core plans as not
      // locked — it is a plain confirm (Bounded), as the CLI asks nothing there (critic B
      // finding 25; d4a-g run 4's concern 3).
      const vault = protectedNow();
      if (!vault) {
        const plan: PlanView = engine.registerPlan(
          {
            class: 'bounded',
            title: `The target store at ${STORE} is not locked`,
            changes: [],
            target: null,
          },
          {
            end: () => ({
              result: { store: STORE, notLocked: true, backedOut: false, ageKey: null },
            }),
          },
        );
        return { plan, needsKey: false };
      }
      // Stopping an interrupted Protect backs it out, as the core reports it (`backedOut`; the
      // page's toast says so: UI verifier M3).
      const backedOut = mode === 'locking';
      // The mock's store has no cached secret: no shared age key is used (d4a-f Task 3).
      const plan: PlanView = engine.registerPlan(
        {
          class: 'destructive',
          title: `Stop protecting the target store at ${STORE}`,
          changes: [
            {
              kind: 'Vault',
              object: `${STORE}/vault`,
              action: 'delete',
              detail: 'its secrets back in files',
            },
          ],
          target: null,
        },
        {
          events: stages([
            'Opening the vault',
            'Writing the files',
            'Checking the files',
            'Removing the vault',
          ]),
          end: () => {
            mode = 'files';
            keys.clear();
            return { result: { store: STORE, notLocked: false, backedOut, ageKey: null } };
          },
        },
        'store_secret',
      );
      return { plan, needsKey: false };
    },
    op_plan_slot_remove: (args) => {
      const { given } = argsOf(args);
      if (mode !== 'locked' || lost()) {
        return Promise.reject(
          uiError(
            null,
            `the target store at ${STORE} is not locked, so it has no ways in to change`,
          ),
        );
      }
      if (typeof given !== 'string' || given.trim() === '') {
        return Promise.reject(uiError(null, 'choose a way in to remove'));
      }
      const match = mockSlots.find(
        (slot) => slot.id === given || (slot.id?.startsWith(given) ?? false) || slot.kind === given,
      );
      if (match === undefined) {
        return Promise.reject(uiError(null, `no way in matched "${given}"`));
      }
      if (match.kind === 'recovery_key') {
        return Promise.reject(
          uiError(null, 'a recovery key cannot be removed — New recovery key replaces it'),
        );
      }
      if (mockSlots.filter((s) => s.id !== match.id && s.refused === null).length === 0) {
        return Promise.reject(
          uiError(null, 'removing that way in leaves nothing that opens this store here'),
        );
      }
      return engine.registerPlan(
        {
          class: 'destructive',
          title: `Remove ${match.label} (${match.id?.slice(0, 8) ?? match.kind})`,
          changes: [
            {
              kind: 'Vault',
              object: `${STORE}/vault`,
              action: 'update',
              detail: `remove ${match.label} (${match.id?.slice(0, 8) ?? ''})`,
            },
          ],
          target: null,
        },
        {
          end: () => {
            mockSlots = mockSlots.filter((slot) => slot.id !== match.id);
            const removed = {
              id: match.id ?? MOCK_PASSWORD_SLOT_ID,
              kind: match.kind,
              label: match.label,
            };
            const remains = mockSlots
              .filter((s): s is SlotView & { id: string } => s.id !== null)
              .map((s) => ({ id: s.id, kind: s.kind, label: s.label }));
            return {
              result: {
                store: STORE,
                storeId: STORE_ID,
                removed,
                remains,
                openedWith: {
                  id: MOCK_RECOVERY_SLOT_ID,
                  kind: 'recovery_key',
                  label: 'recovery key',
                },
              },
            };
          },
        },
        'store_secret',
      );
    },
    op_plan_slot_add: (args): Promise<SlotAddPlan> | SlotAddPlan => {
      const { kind } = argsOf(args);
      if (mode !== 'locked' || lost()) {
        return Promise.reject(
          uiError(
            null,
            `the target store at ${STORE} is not locked, so it has no ways in to change`,
          ),
        );
      }
      if (kind !== 'password' && kind !== 'os_password') {
        return Promise.reject(
          uiError(
            null,
            "only a lock password or this computer's account password can be added here",
          ),
        );
      }
      if (kind === 'password' && mockSlots.some((s) => s.kind === 'password')) {
        return Promise.reject(
          uiError(CORE_ERROR_CODES.SECRETS_SLOT_REFUSED, 'this store already has a lock password', {
            reason: 'already_has_password',
          }),
        );
      }
      const replaces: SlotRef[] =
        kind === 'os_password'
          ? mockSlots
              .filter(
                (s): s is SlotView & { id: string } => s.kind === 'os_password' && s.id !== null,
              )
              .map((s) => ({ id: s.id, kind: s.kind, label: s.label }))
          : [];
      const notes: SlotNote[] =
        kind === 'os_password'
          ? [{ kind: 'account_password_offline' }, { kind: 'manages_store' }]
          : [];
      const label = kind === 'os_password' ? 'alex on workstation' : 'lock password';
      const entry = { kind: kind as LockSlotKind, supplied: false, label };
      const plan = engine.registerPlan(
        {
          class: 'bounded',
          title: `Add a way to open secrets of ${STORE}`,
          changes: [
            {
              kind: 'Slot',
              object: kind === 'os_password' ? 'account password' : 'lock password',
              action: 'create',
              detail:
                kind === 'os_password'
                  ? 'your account password on this computer, checked with the system once'
                  : 'a separate lock password',
            },
          ],
          target: null,
        },
        {
          end: () => {
            if (!entry.supplied) {
              return { error: uiError(null, 'the new way in was not supplied before confirming') };
            }
            const addedId =
              kind === 'os_password' ? MOCK_OS_PASSWORD_SLOT_ID : MOCK_PASSWORD_SLOT_ID;
            const addedSlot: SlotView = {
              id: addedId,
              kind: entry.kind,
              label: entry.label,
              refused: null,
              notes,
            };
            const replacedIds = new Set(replaces.map((r) => r.id));
            mockSlots = [
              ...mockSlots.filter((s) => s.id === null || !replacedIds.has(s.id)),
              addedSlot,
            ];
            return {
              result: {
                store: STORE,
                storeId: STORE_ID,
                added: { id: addedId, kind: entry.kind, label: entry.label },
                replaced: replaces,
                openedWith: {
                  id: MOCK_RECOVERY_SLOT_ID,
                  kind: 'recovery_key',
                  label: 'recovery key',
                },
              },
            };
          },
        },
        'store_secret',
      );
      slotAdds.set(plan.opId, entry);
      return { plan, kind, replaces, notes };
    },
    op_slot_material: (args): Promise<PasswordAdvice | null> | PasswordAdvice | null => {
      const { opId, secret } = argsOf(args);
      const entry = slotAdds.get(opId as OpId);
      if (entry === undefined) return Promise.reject(notFound(opId));
      if (typeof secret !== 'string' || secret === '') {
        return Promise.reject(
          uiError(
            entry.kind === 'os_password'
              ? CORE_ERROR_CODES.SECRETS_ACCOUNT_PASSWORD_REFUSED
              : CORE_ERROR_CODES.SECRETS_PASSWORD_REFUSED,
            'a password cannot be empty',
            { reason: entry.kind === 'os_password' ? 'no_password' : 'empty' },
          ),
        );
      }
      entry.supplied = true;
      const chars = Array.from(secret).length;
      return chars < 15 ? { kind: 'short', chars, recommended: 15 } : null;
    },
  };

  return {
    secrets: () => ({
      mode,
      slots: protectedNow() || lost() ? mockSlots.map((slot) => slot.kind) : [],
      protected: protectedNow(),
      store: STORE,
      problem: lost() ? vaultMissing() : null,
      helloHere: false,
      onlyRecoveryHere: false,
      rotationRunning: mode === 'rotating' && keyChangeRunning,
    }),
    mode: () => mode,
    setMode: (next) => {
      mode = next;
    },
    rotationRunning: () => keyChangeRunning,
    setRotationRunning: (running) => {
      keyChangeRunning = running;
    },
    slots: () => mockSlots,
    opens,
    handlers,
    lockFromTerminal: () => {
      mode = 'locked';
    },
    unlockFromTerminal: () => {
      mode = 'files';
    },
  };
}
