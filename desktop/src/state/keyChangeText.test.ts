// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The key change's words: each fate, line and outcome as the page shows it, plus a guard over every export.
import { describe, expect, test } from 'bun:test';
import type { KeyChangeFinished } from '../ipc/generated/KeyChangeFinished';
import type { KeysRotated } from '../ipc/generated/KeysRotated';
import type { RotatePlan } from '../ipc/generated/RotatePlan';
import type { RotateRow } from '../ipc/generated/RotateRow';
import type { SlotRef } from '../ipc/generated/SlotRef';
import * as text from './keyChangeText';
import {
  DONE,
  DROP_WHY,
  FINISH_WHAT,
  fateLine,
  finishKeyLine,
  KEEP_PREVIOUS_RECOVERY_KEY,
  KEY_CHANGE_LEAVES,
  keyChangeFinishedLines,
  keysRotatedLines,
  NO_LOCK_PASSWORD,
  notTheSecret,
  openerLabel,
  outcomeLines,
  rotateSteps,
  rotateTitle,
  rowLine,
  storeKeyLine,
  UNREAD_OUTCOME,
  WINDOWS_END,
} from './keyChangeText';

const ACCOUNT: SlotRef = {
  id: '5e6f7a8b00112233445566778899aabb',
  kind: 'os_password',
  label: 'account password of rem on laptop',
};
const OTHER: SlotRef = {
  id: '1a2b3c4d00112233445566778899aabb',
  kind: 'os_password',
  label: 'account password of rem on desk',
};
const PASSWORD: SlotRef = {
  id: '9c0d1e2f00112233445566778899aabb',
  kind: 'password',
  label: 'lock password',
};
const NEW_PASSWORD: SlotRef = {
  id: '5f60718200112233445566778899aabb',
  kind: 'password',
  label: 'lock password',
};
const RECOVERY: SlotRef = {
  id: '3a4b5c6d00112233445566778899aabb',
  kind: 'recovery_key',
  label: 'recovery key',
};
const NEW_RECOVERY: SlotRef = {
  id: '7e8f90a1b2c3d4e5f60718293a4b5c6d',
  kind: 'recovery_key',
  label: 'recovery key',
};

function plan(more: Partial<RotatePlan> = {}): RotatePlan {
  return {
    plan: {
      opId: 4,
      class: 'bounded',
      title: 't',
      changes: [],
      target: null,
      expiresAtMs: 600_000,
      gesture: 'store_secret',
    },
    kind: 'rekey',
    finishing: false,
    interrupted: false,
    rows: [],
    storeKey: { caches: 0, targets: 0, orphans: 0 },
    newLockPassword: false,
    ...more,
  };
}

const ROTATED: KeysRotated = {
  store: '~/.config/apprafter',
  storeId: '3f9c0a1b7d2e4c56',
  kind: 'rekey',
  vaultId: 'b'.repeat(32),
  openedWith: ACCOUNT,
  kept: [ACCOUNT],
  replaced: [PASSWORD, RECOVERY],
  added: [NEW_PASSWORD, NEW_RECOVERY],
  dropped: [{ slot: OTHER, why: 'other_computer' }],
  cachesResealed: 4,
  cachesLeft: [
    {
      target: 'lab',
      secret: 'kubeconfig',
      why: 'it is sealed to a key this key change did not have',
    },
  ],
  orphans: [
    'a state folder left by an earlier target remove or rename: ~/.config/apprafter/state/old',
  ],
  setAside: [],
  helloKeys: [
    { slot: 'c'.repeat(32), label: 'Windows Hello on DESK-1', deleted: { kind: 'other_computer' } },
  ],
};

const FINISHED: KeyChangeFinished = {
  store: '~/.config/apprafter',
  storeId: '3f9c0a1b7d2e4c56',
  what: 'finished',
  vaultId: 'd'.repeat(32),
  openedWith: RECOVERY,
  cachesResealed: 1,
  cachesLeft: [],
  orphans: [],
  setAside: [],
  helloKeys: [],
};

describe('the plan', () => {
  test('every way in has its fate in words, and a dropped one says why', () => {
    expect(fateLine({ fate: 'replaced' }, 'password')).toBe(
      'replaced: you set a new lock password',
    );
    expect(fateLine({ fate: 'replaced' }, 'recovery_key')).toBe(
      'replaced: a new recovery key, shown once and typed back',
    );
    expect(fateLine({ fate: 'kept_if_given' }, 'os_password')).toBe(
      'kept if you open the store with it now, or type it when asked; dropped only if you choose Drop it',
    );
    expect(fateLine({ fate: 'kept_or_new' }, 'recovery_key')).toBe(
      'kept if you open the store with it now, or type it when asked; otherwise a new one, shown once and typed back',
    );
    expect(rowLine({ slot: OTHER, fate: { fate: 'dropped', why: 'other_computer' } })).toBe(
      'Account password of rem on desk (1a2b3c4d) — dropped: made on another computer, whose machine id this one does not have',
    );
    expect(DROP_WHY.no_machine_id).toBe('this computer has no machine id to open it with');
    expect(new Set(Object.values(DROP_WHY)).size).toBe(Object.keys(DROP_WHY).length);
  });

  test("the store key's line counts what it re-encrypts; a finish keeps the key on disk", () => {
    expect(storeKeyLine({ caches: 0, targets: 0, orphans: 0 })).toBe(
      "The store's own key: replaced; no cached secret to re-encrypt.",
    );
    expect(storeKeyLine({ caches: 1, targets: 1, orphans: 0 })).toBe(
      "The store's own key: replaced; 1 cached secret re-encrypted, of 1 target.",
    );
    expect(storeKeyLine({ caches: 4, targets: 2, orphans: 1 })).toBe(
      "The store's own key: replaced; 4 cached secrets re-encrypted, of 2 targets and of 1 state folder no target uses.",
    );
    expect(finishKeyLine({ caches: 0, targets: 0, orphans: 0 })).toBe(
      'The store key on disk now is kept; no cached secret to re-encrypt.',
    );
    expect(finishKeyLine({ caches: 3, targets: 2, orphans: 0 })).toContain(
      'of the 3 cached secrets, each one the earlier key change had not re-encrypted',
    );
  });

  test('the title says a new lock password, and a finish asks no question', () => {
    expect(rotateTitle(plan({ newLockPassword: true }))).toBe('Change lock password and keys');
    expect(rotateTitle(plan())).toBe('Replace keys');
    expect(rotateTitle(plan({ kind: 'recovery' }))).toBe('New recovery key');
    expect(rotateTitle(plan({ finishing: true, kind: 'recovery' }))).toBe('Finish the key change');
    expect(rotateSteps(plan())).toEqual([
      'What changes',
      'Open the store',
      'Ways in',
      'Replace keys',
    ]);
    expect(rotateSteps(plan({ finishing: true }))).toEqual([
      'What it finishes',
      'Open the store',
      'Finish',
    ]);
  });

  test("the secret's field names the kinds of secret the store takes", () => {
    expect(openerLabel(['password', 'recovery_key'])).toBe('Lock password or recovery key');
    expect(openerLabel(['os_password', 'recovery_key'])).toBe('Account password or recovery key');
    expect(openerLabel(['os_password', 'password', 'recovery_key'])).toBe(
      'Account password, lock password or recovery key',
    );
    expect(openerLabel(['recovery_key'])).toBe('Recovery key');
    expect(notTheSecret(['os_password', 'recovery_key'])).toBe(
      "That is not this store's account password or recovery key.",
    );
  });

  test('cost before any secret: the key derivations, and what a kept account password or Windows Hello lets its holder do', () => {
    const rows: RotateRow[] = [
      { slot: ACCOUNT, fate: { fate: 'kept_if_given' } },
      { slot: OTHER, fate: { fate: 'dropped', why: 'other_computer' } },
      { slot: PASSWORD, fate: { fate: 'replaced' } },
      { slot: RECOVERY, fate: { fate: 'kept_or_new' } },
    ];
    expect(text.keyDerivations(plan({ rows, newLockPassword: true }))).toBe(7);
    expect(
      text.keyDerivations(plan({ rows: [{ slot: RECOVERY, fate: { fate: 'replaced' } }] })),
    ).toBe(1);
    expect(text.derivationsLine(7)).toContain('This key change derives a key up to 7 times');
    expect(text.managesLines(rows)).toEqual([text.ACCOUNT_PASSWORD_MANAGES]);
    expect(text.managesLines([{ slot: PASSWORD, fate: { fate: 'kept_if_given' } }])).toEqual([]);
    expect(text.ACCOUNT_PASSWORD_MANAGES).toContain('an agent you gave it to for sudo');
    expect(text.ACCOUNT_PASSWORD_MANAGES).toContain('separate OS account or in a sandbox');
  });
});

describe('what a key change did', () => {
  test('Done, what opens the store, every drop with why, every cache and folder it left, and what it does not change', () => {
    expect(keysRotatedLines(ROTATED)).toEqual([
      DONE,
      'Opens with: account password of rem on laptop (5e6f7a8b); lock password (5f607182), new; recovery key (7e8f90a1), new.',
      'Dropped: account password of rem on desk (1a2b3c4d) — made on another computer, whose machine id this one does not have.',
      '4 cached secrets re-encrypted under the new store key.',
      "lab's kubeconfig was left as it was: it is sealed to a key this key change did not have",
      'a state folder left by an earlier target remove or rename: ~/.config/apprafter/state/old',
      "Windows Hello's key of Windows Hello on DESK-1 stays on the computer that made it.",
      WINDOWS_END,
      KEEP_PREVIOUS_RECOVERY_KEY,
      KEY_CHANGE_LEAVES,
    ]);
  });

  test('a key change that made a new recovery key says to keep the previous one; one that kept it does not; Replace keys without a lock password says how to add one', () => {
    const kept: KeysRotated = {
      ...ROTATED,
      kept: [ACCOUNT, RECOVERY],
      replaced: [],
      added: [],
      dropped: [],
      cachesLeft: [],
      orphans: [],
      helloKeys: [],
    };
    const lines = keysRotatedLines(kept);
    expect(lines).not.toContain(KEEP_PREVIOUS_RECOVERY_KEY);
    expect(lines).toContain(NO_LOCK_PASSWORD);
    expect(lines).toContain(WINDOWS_END);
    expect(lines.at(-1)).toBe(KEY_CHANGE_LEAVES);
    expect(keysRotatedLines(ROTATED)).not.toContain(NO_LOCK_PASSWORD);
    expect(keysRotatedLines({ ...kept, kind: 'recovery' })).not.toContain(NO_LOCK_PASSWORD);
  });

  test('a finish says how it ended, never "Done."; opened by a button it says it replaced nothing', () => {
    expect(keyChangeFinishedLines(FINISHED, 'finish')).toEqual([
      FINISH_WHAT.finished,
      'Opened with: recovery key (3a4b5c6d).',
      '1 cached secret re-encrypted to the store key on disk.',
      WINDOWS_END,
    ]);
    const byButton = keyChangeFinishedLines({ ...FINISHED, what: 'already_finished' }, 'recovery');
    expect(byButton).toEqual([
      'Another AppRafter process finished it first: nothing was written here.',
      'This finished an earlier key change and made no new recovery key: choose New recovery key… again for one.',
    ]);
    expect(keyChangeFinishedLines({ ...FINISHED, what: 'not_written' }, 'rekey')[0]).toContain(
      'a recovery key shown then is not valid',
    );
    for (const what of [
      'finished',
      'not_written',
      'already_finished',
      'already_backed_out',
    ] as const) {
      expect(keyChangeFinishedLines({ ...FINISHED, what }, 'rekey')).not.toContain(DONE);
    }
  });

  test('an outcome it cannot read is said, never guessed', () => {
    expect(outcomeLines({}, 'rekey')).toEqual([UNREAD_OUTCOME]);
    expect(outcomeLines(null, 'finish')).toEqual([UNREAD_OUTCOME]);
    expect(outcomeLines(JSON.parse(JSON.stringify(ROTATED)), 'rekey')[0]).toBe(DONE);
    expect(outcomeLines(JSON.parse(JSON.stringify(FINISHED)), 'finish')[0]).toBe(
      FINISH_WHAT.finished,
    );
  });
});

describe('no sentence says more than the lock does, or names what a person cannot use', () => {
  const SAMPLES: Record<string, () => unknown> = {
    shortId: () => text.shortId(RECOVERY.id),
    slotName: () => text.slotName(ACCOUNT),
    waitForLine: () => text.waitForLine('Renew the token of prod'),
    rotateTitle: () =>
      [
        plan(),
        plan({ newLockPassword: true }),
        plan({ kind: 'recovery' }),
        plan({ finishing: true }),
      ].map(rotateTitle),
    rotateSteps: () => [rotateSteps(plan()), rotateSteps(plan({ finishing: true }))],
    runLabel: () => [text.runLabel(plan()), text.runLabel(plan({ finishing: true }))],
    rotateIntro: () =>
      [
        plan(),
        plan({ newLockPassword: true }),
        plan({ kind: 'recovery' }),
        plan({ finishing: true, interrupted: true }),
        plan({ finishing: true }),
      ].map((p) => text.rotateIntro(p, '~/s')),
    fateLine: () => [
      fateLine({ fate: 'replaced' }, 'password'),
      fateLine({ fate: 'replaced' }, 'recovery_key'),
      fateLine({ fate: 'kept_if_given' }, 'password'),
      fateLine({ fate: 'kept_or_new' }, 'recovery_key'),
      fateLine({ fate: 'dropped', why: 'kdf_refused' }, 'password'),
    ],
    rowLine: () => rowLine({ slot: OTHER, fate: { fate: 'dropped', why: 'other_computer' } }),
    storeKeyLine: () =>
      [
        { caches: 0, targets: 0, orphans: 0 },
        { caches: 1, targets: 1, orphans: 0 },
        { caches: 4, targets: 2, orphans: 1 },
      ].map(storeKeyLine),
    finishKeyLine: () =>
      [0, 1, 3].map((caches) => finishKeyLine({ caches, targets: 1, orphans: 0 })),
    managesLines: () =>
      text.managesLines([
        { slot: ACCOUNT, fate: { fate: 'kept_if_given' } },
        {
          slot: {
            id: '6b7c8d9e00112233445566778899aabb',
            kind: 'windows_hello',
            label: 'Windows Hello on DESK-1',
          },
          fate: { fate: 'kept_if_given' },
        },
      ]),
    keyDerivations: () => [],
    derivationsLine: () => text.derivationsLine(7),
    openerLabel: () => openerLabel(['os_password', 'password', 'recovery_key']),
    notTheSecret: () => notTheSecret(['os_password', 'recovery_key']),
    keepIntro: () => text.keepIntro(ACCOUNT),
    keepField: () => [text.keepField('os_password'), text.keepField('password')],
    dropConfirm: () => text.dropConfirm(ACCOUNT),
    keepWrong: () => text.keepWrong(ACCOUNT),
    newKeyIdLine: () => text.newKeyIdLine(NEW_RECOVERY.id),
    chosenLine: () => [text.chosenLine(ACCOUNT, 'kept'), text.chosenLine(PASSWORD, 'dropped')],
    newKeyTypedBack: () => text.newKeyTypedBack(NEW_RECOVERY.id),
    keysRotatedLines: () => keysRotatedLines(ROTATED),
    keyChangeFinishedLines: () =>
      (['finished', 'not_written', 'already_finished', 'already_backed_out'] as const).map((what) =>
        keyChangeFinishedLines({ ...FINISHED, what }, 'rekey'),
      ),
    outcomeLines: () => outcomeLines({}, 'finish'),
  };
  const strings = (v: unknown): string[] =>
    typeof v === 'string'
      ? [v]
      : Array.isArray(v)
        ? v.flatMap(strings)
        : v !== null && typeof v === 'object'
          ? Object.values(v).flatMap(strings)
          : [];

  test('every export, every function sampled: no internal id, never "OS password", no promise the lock cannot keep', () => {
    const functions = Object.entries(text)
      .filter(([, v]) => typeof v === 'function')
      .map(([name]) => name)
      .sort();
    expect(functions).toEqual(Object.keys(SAMPLES).sort());
    const all = Object.entries(text)
      .flatMap(([name, v]) => (typeof v === 'function' ? strings(SAMPLES[name]?.()) : strings(v)))
      .join('\n');
    expect(all.length).toBeGreaterThan(4_000);
    expect(all).not.toMatch(/\bd4b|\bB\d{2}\b|\bWI-\d|\bO-b\d|\bT\d{2}\b|\bF\d{1,2}\b/);
    expect(all).not.toMatch(/OS password/i);
    expect(all).not.toMatch(
      /gets nothing|cannot get|secure|safe from|fully protect|always protect|without you|while it is unlocked|at once|every read/i,
    );
  });
});
