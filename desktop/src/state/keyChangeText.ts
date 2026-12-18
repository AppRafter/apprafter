// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Every sentence the app shows about changing a target store's keys: Replace keys… and New
// recovery key…, the panel of a key change that has not finished, and what a key change did.

import type { DroppedCache } from '../ipc/generated/DroppedCache';
import type { DropWhy } from '../ipc/generated/DropWhy';
import type { FinishWhat } from '../ipc/generated/FinishWhat';
import type { HelloKeyGone } from '../ipc/generated/HelloKeyGone';
import type { KeyChangeFinished } from '../ipc/generated/KeyChangeFinished';
import type { KeysRotated } from '../ipc/generated/KeysRotated';
import type { LockSlotKind } from '../ipc/generated/LockSlotKind';
import type { RotatePlan } from '../ipc/generated/RotatePlan';
import type { RotateRow } from '../ipc/generated/RotateRow';
import type { SlotFate } from '../ipc/generated/SlotFate';
import type { SlotRef } from '../ipc/generated/SlotRef';
import type { StoreKeyLine } from '../ipc/generated/StoreKeyLine';
import type { JsonValue } from '../ipc/generated/serde_json/JsonValue';

/** What opened a key change: Replace keys…, New recovery key…, or the panel's Finish…. */
export type KeyChangeAction = 'rekey' | 'recovery' | 'finish';

/** How often the panel of a key change that has not finished looks again. */
export const PANEL_POLL_MS = 5_000;

/** The first 8 of a slot id's 32 hex characters, as `apprafter lock slot list` shows it. */
export function shortId(id: string): string {
  return id.slice(0, 8);
}

/** A way in as a key change names it: its label, then its short id. */
export function slotName(slot: SlotRef): string {
  return `${slot.label} (${shortId(slot.id)})`;
}

const capital = (said: string): string => said.charAt(0).toUpperCase() + said.slice(1);
const count = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

export const KEYS_LABEL = 'Keys';
export const KEYS_SUB =
  "Replace this store's keys, or make a new recovery key. Each shows what it changes, then asks for one of its secrets.";
export const REPLACE_KEYS = 'Replace keys…';
export const NEW_RECOVERY_KEY = 'New recovery key…';

/** What both buttons wait for — an operation of this store running in the app. */
export function waitForLine(title: string): string {
  return `Wait for ${title} to end.`;
}

/** The flow's title before its plan answers, and the title of a refusal of its plan. */
export const OPENED_TITLE: Record<KeyChangeAction, string> = {
  rekey: 'Replace keys',
  recovery: 'New recovery key',
  finish: 'Finish the key change',
};

/** The dialog's title: what it changes — a new lock password is said in it. */
export function rotateTitle(plan: RotatePlan): string {
  if (plan.finishing) return OPENED_TITLE.finish;
  if (plan.kind === 'recovery') return OPENED_TITLE.recovery;
  return plan.newLockPassword ? 'Change lock password and keys' : OPENED_TITLE.rekey;
}

/** The dialog's steps; a finish asks one secret and no question. */
export function rotateSteps(plan: RotatePlan): readonly string[] {
  return plan.finishing
    ? ['What it finishes', 'Open the store', 'Finish']
    : ['What changes', 'Open the store', 'Ways in', 'Replace keys'];
}

/** The confirm's button, which starts the run. */
export function runLabel(plan: RotatePlan): string {
  return plan.finishing ? 'Finish' : 'Replace keys';
}

export const FINISH_INTERRUPTED =
  "An earlier key change did not finish; this finishes it and starts no new one. Give one of the store's secrets that opens its vault now: the new ones if the change was written, else the earlier ones.";
export const FINISH_RETIRING =
  'The vault still holds the store key of an earlier key change that did not finish; this finishes it and starts no new one.';
export const PREVIOUS_SECRETS_MAY_OPEN =
  "If the key change was not written yet, the store's previous secrets open it.";

/** The plan's first line: what this run replaces, or which earlier one it finishes. */
export function rotateIntro(plan: RotatePlan, store: string): string {
  if (plan.finishing) return plan.interrupted ? FINISH_INTERRUPTED : FINISH_RETIRING;
  const keys = `the key that encrypts the vault of the target store at ${store}, and the store's own key, which encrypts its cached kubeconfigs and Argo CD passwords: each cached secret is re-encrypted`;
  if (plan.kind === 'recovery') {
    return `Makes a new recovery key: the current one stops opening this store. It also replaces ${keys}.`;
  }
  return `Replaces ${keys}.${plan.newLockPassword ? ' You set a new lock password.' : ''}`;
}

/** Why a key change drops a way in. */
export const DROP_WHY: Record<DropWhy, string> = {
  declined: 'you chose to drop it',
  other_computer: 'made on another computer, whose machine id this one does not have',
  no_machine_id: 'this computer has no machine id to open it with',
  gesture_not_here: 'this AppRafter cannot confirm Windows Hello',
  newer_kind: 'made by a newer AppRafter',
  kdf_refused: 'this AppRafter refuses its key settings',
  second_of_kind: 'a second one of its kind, which no prompt tries',
};

/** A way in's fate, with Drop it for an explicit decline. */
export function fateLine(fate: SlotFate, kind: LockSlotKind): string {
  switch (fate.fate) {
    case 'replaced':
      return kind === 'recovery_key'
        ? 'replaced: a new recovery key, shown once and typed back'
        : 'replaced: you set a new lock password';
    case 'kept_if_given':
      return 'kept if you open the store with it now, or type it when asked; dropped only if you choose Drop it';
    case 'kept_or_new':
      return 'kept if you open the store with it now, or type it when asked; otherwise a new one, shown once and typed back';
    case 'dropped':
      return `dropped: ${DROP_WHY[fate.why]}`;
  }
}

/** One row of the plan: the way in, then its fate. */
export function rowLine(row: RotateRow): string {
  return `${capital(slotName(row.slot))} — ${fateLine(row.fate, row.slot.kind)}`;
}

export const FATES_LABEL = 'Ways in, and what happens to each';
export const VAULT_KEY_LINE = "The vault's key: replaced.";

/** What re-encrypting the store key covers. */
export function storeKeyLine(line: StoreKeyLine): string {
  if (line.caches === 0) return "The store's own key: replaced; no cached secret to re-encrypt.";
  const of: string[] = [];
  if (line.targets > 0) of.push(count(line.targets, 'target', 'targets'));
  if (line.orphans > 0) {
    of.push(count(line.orphans, 'state folder no target uses', 'state folders no target uses'));
  }
  const where = of.length === 0 ? '' : `, of ${of.join(' and of ')}`;
  return `The store's own key: replaced; ${count(line.caches, 'cached secret', 'cached secrets')} re-encrypted${where}.`;
}

/** A finish's store key line: the key on disk is kept. */
export function finishKeyLine(line: StoreKeyLine): string {
  if (line.caches === 0) {
    return 'The store key on disk now is kept; no cached secret to re-encrypt.';
  }
  if (line.caches === 1) {
    return 'The store key on disk now is kept; the one cached secret is re-encrypted to it if the earlier key change had not.';
  }
  return `The store key on disk now is kept; of the ${line.caches} cached secrets, each one the earlier key change had not re-encrypted is re-encrypted to it now.`;
}

export const ACCOUNT_PASSWORD_MANAGES =
  'Anyone who can open this store with your account password — an agent you gave it to for sudo, or one that saw you type it — can also change how it opens: give it a lock password and a recovery key only they know and remove yours, which locks you out of it. Run agents under a separate OS account or in a sandbox; on a computer where an agent gets your account password, use a separate lock password instead.';
export const HELLO_MANAGES =
  'One approval in a Windows Hello dialog — which does not say which program asks — lets that program open this store and change how it opens.';

/** Warning for each kind of way in kept that can also change how the store opens. */
export function managesLines(rows: readonly RotateRow[]): string[] {
  const keeps = (kind: LockSlotKind) =>
    rows.some((row) => row.slot.kind === kind && row.fate.fate === 'kept_if_given');
  return [
    ...(keeps('os_password') ? [ACCOUNT_PASSWORD_MANAGES] : []),
    ...(keeps('windows_hello') ? [HELLO_MANAGES] : []),
  ];
}

/** Upper bound on key derivations when every answer is right. */
export function keyDerivations(plan: RotatePlan): number {
  const tried = plan.rows.filter((row) =>
    row.slot.kind === 'password'
      ? row.fate.fate !== 'dropped'
      : row.slot.kind === 'os_password' && row.fate.fate === 'kept_if_given',
  ).length;
  const kept = plan.rows.filter(
    (row) =>
      (row.slot.kind === 'password' || row.slot.kind === 'os_password') &&
      row.fate.fate === 'kept_if_given',
  ).length;
  return Math.max(tried, 1) + 3 * kept + (plan.newLockPassword ? 2 : 0);
}

/** Cost sentence shown before asking any secret. */
export function derivationsLine(n: number): string {
  return `This key change derives a key up to ${n} times, each about as long as opening the store with a password — once for each lock or account password the secret you type is tried against, three times for each lock or account password it keeps, twice for a new lock password; a recovery key needs none — and once more for each wrong answer.`;
}

export const PLAN_WINDOWS =
  'Terminals unlocked with apprafter unlock lose their window when it is done, and unlock again with the secrets the store has then.';

export const KEY_CHANGE_LEAVES =
  "Copies of the vault made before this — a backup, a snapshot — still open with the old secrets and give the old store key: it decrypts the caches in copies of the targets' state files made before this, and the Hetzner tokens as they are now. Caches written or re-encrypted from now on open only with the new store key. To end the rest: renew each target's token on its Target screen and the cluster credentials at their source, and delete earlier copies you can.";

export const OPEN_INTRO =
  'Open the store with one of its secrets. AppRafter asks for it even though it is unlocked: a change to how the store opens takes a secret typed now, never the key AppRafter holds.';
export const OPEN_LABEL = 'Open the store';
export const TYPE_A_SECRET = "Type one of the store's secrets.";

/** The secret's field: the kinds of typed secret the store's slots take. */
export function openerLabel(slots: readonly LockSlotKind[]): string {
  const kinds: string[] = [];
  if (slots.includes('os_password')) kinds.push('account password');
  if (slots.includes('password')) kinds.push('lock password');
  return capital(kinds.length === 0 ? 'recovery key' : `${kinds.join(', ')} or recovery key`);
}

/** A secret that opens none of the store's slots, said in the field's own words. */
export function notTheSecret(slots: readonly LockSlotKind[]): string {
  return `That is not this store's ${openerLabel(slots).toLowerCase()}.`;
}

export const NEW_PASSWORD_INTRO =
  "Choose the store's new lock password. Only AppRafter's prompts ever see it.";
export const NEW_PASSWORD_FIELD = 'New lock password';
export const NEW_REPEAT_FIELD = 'Repeat the new lock password';

export function keepIntro(slot: SlotRef): string {
  return `${capital(slotName(slot))}: type it to keep it, or choose Drop it.`;
}

export function keepField(kind: LockSlotKind): string {
  return kind === 'os_password' ? 'Account password' : 'Lock password';
}

export const KEEP_IT = 'Keep it';
export const DROP_IT = 'Drop it…';
export const DROP_CONFIRM = 'Drop it';
export const DO_NOT_DROP = 'Do not drop it';

export function dropConfirm(slot: SlotRef): string {
  return `Drop ${slotName(slot)}? It stops opening this store.`;
}

export const ONLY_RECOVERY_AFTER_DROP =
  'If you drop it, the store opens only with the recovery key.';
export const KEEP_EMPTY = 'Type it to keep it, or choose Drop it.';
export const TYPE_DROP = 'Choose Drop it to drop it, or type it to keep it.';

export function keepWrong(slot: SlotRef): string {
  return `That does not open ${slotName(slot)}.`;
}

export const KEEP_RECOVERY_INTRO =
  'Type the recovery key to keep it — typing it exposes it like any typed secret — or leave the field empty for a new one, shown once and typed back.';
export const KEEP_RECOVERY_FIELD = 'Recovery key to keep';
export const MAKE_NEW_KEY = 'Make a new recovery key';
export const RECOVERY_WRONG = "That is not this store's recovery key.";
export const NEW_KEY_VALID_WHEN_DONE =
  'This recovery key opens the store only when AppRafter says Done; keep your current recovery key until then.';
export const NEW_KEY_BODY =
  'It opens this store when its other ways in do not, and it is shown only now. Keep it somewhere other than this computer.';

export function newKeyIdLine(slotId: string): string {
  return `Recovery key · slot ${shortId(slotId)} — write the id on the paper too.`;
}

export const CONFIRM_HELLO_HERE =
  'This AppRafter cannot ask Windows Hello here, so it cannot keep this way in. Close this dialog: nothing has changed.';

export const NOT_YET_CHANGED =
  'Nothing has changed yet. Once started, it can be cancelled until its new vault is being written.';
export const LOCK_DURING_KEY_CHANGE =
  'If AppRafter locks before you start it, nothing changes, and a recovery key shown here is not valid. Once started, it runs to its end or stops with nothing written, and after you unlock AppRafter says how it ended.';
export const FINISH_NOT_YET =
  'Nothing has changed yet. Once started, it can be cancelled only until it begins its first step.';
export const LOCK_DURING_FINISH =
  'If AppRafter locks before you start it, nothing changes. Once started, it runs to its end or stops with nothing written, and after you unlock AppRafter says how it ended.';
export const NEW_PASSWORD_CHOSEN = 'Lock password: the new one you chose.';

export function chosenLine(slot: SlotRef, what: 'kept' | 'dropped'): string {
  return `${capital(slotName(slot))}: ${what}.`;
}

export function newKeyTypedBack(slotId: string): string {
  return `New recovery key (${shortId(slotId)}): typed back.`;
}

export const KEY_CHANGE_CANCELLED =
  'The key change was cancelled before its new vault was written: the store opens as before, and a recovery key shown in it is not valid.';
export const FINISH_CANCELLED = 'The finish was cancelled before it began: nothing was written.';
export const NEW_KEY_NOT_VALID =
  'The key change was not started: the recovery key it showed is not valid, and your current recovery key still opens the store.';
export const NOTHING_TO_FINISH_NOW =
  'There is no key change to finish now: it ended meanwhile, and nothing was changed here. This page shows what opens the store now.';
export const DONE = 'Done.';
export const BACK_TO_SECURITY = 'Back to Security';
export const WINDOWS_END =
  'Windows opened with apprafter unlock in terminals end within 5 seconds; one opened by AppRafter 0.2.80 ends at its next use or its timeout.';
export const KEEP_PREVIOUS_RECOVERY_KEY =
  'Keep the previous recovery key until this store has opened once with the new one.';
export const NO_LOCK_PASSWORD =
  'This store has no lock password: Add a way to open it… on this page adds one.';
export const UNREAD_OUTCOME =
  'The key change ended, and AppRafter could not read what it did: this page shows what opens the store now.';

const CACHE_WORD: Record<DroppedCache['secret'], string> = {
  kubeconfig: 'kubeconfig',
  argocd_password: 'Argo CD password',
};

function helloKeyLine(gone: HelloKeyGone): string {
  switch (gone.deleted.kind) {
    case 'deleted':
      return `Windows Hello's key of ${gone.label} was deleted on this computer.`;
    case 'other_computer':
      return `Windows Hello's key of ${gone.label} stays on the computer that made it.`;
    case 'not_here':
      return `Windows Hello's key of ${gone.label} was not on this computer.`;
    case 'kept':
      return `Windows Hello's key of ${gone.label} was kept on this computer: ${gone.deleted.why}.`;
  }
}

function cacheLines(
  resealed: number,
  to: string,
  left: readonly DroppedCache[],
  orphans: readonly string[],
  setAside: readonly string[],
  hello: readonly HelloKeyGone[],
): string[] {
  const lines = [
    resealed === 0
      ? 'No cached secret needed re-encrypting.'
      : `${count(resealed, 'cached secret', 'cached secrets')} re-encrypted ${to}.`,
  ];
  for (const cache of left) {
    lines.push(`${cache.target}'s ${CACHE_WORD[cache.secret]} was left as it was: ${cache.why}`);
  }
  lines.push(...orphans, ...setAside, ...hello.map(helloKeyLine));
  return lines;
}

/** What a key change did: Done, what opens the store now, every drop with why, the rest. */
export function keysRotatedLines(r: KeysRotated): string[] {
  const opens = [...r.kept.map(slotName), ...r.added.map((slot) => `${slotName(slot)}, new`)];
  const lines = [DONE, `Opens with: ${opens.join('; ')}.`];
  if (r.dropped.length > 0) {
    const dropped = r.dropped.map((d) => `${slotName(d.slot)} — ${DROP_WHY[d.why]}`);
    lines.push(`Dropped: ${dropped.join('; ')}.`);
  }
  lines.push(
    ...cacheLines(
      r.cachesResealed,
      'under the new store key',
      r.cachesLeft,
      r.orphans,
      r.setAside,
      r.helloKeys,
    ),
  );
  if (r.kind === 'rekey' && ![...r.kept, ...r.added].some((slot) => slot.kind === 'password')) {
    lines.push(NO_LOCK_PASSWORD);
  }
  lines.push(WINDOWS_END);
  if (r.added.some((slot) => slot.kind === 'recovery_key')) lines.push(KEEP_PREVIOUS_RECOVERY_KEY);
  lines.push(KEY_CHANGE_LEAVES);
  return lines;
}

/** How a finish ended; never Done: it shows no new key. */
export const FINISH_WHAT: Record<FinishWhat, string> = {
  finished: 'The key change finished: the store opens with the secrets it set.',
  not_written:
    'The key change was not written: the store opens as before, with its earlier secrets, and a recovery key shown then is not valid.',
  already_finished: 'Another AppRafter process finished it first: nothing was written here.',
  already_backed_out:
    'Another AppRafter process put the lock state back first: the proposed keys were never written, nothing was written here, and a recovery key shown then is not valid.',
};

const STARTED_NO_NEW: Record<'rekey' | 'recovery', string> = {
  rekey:
    'This finished an earlier key change and replaced no key itself: choose Replace keys… again to replace them.',
  recovery:
    'This finished an earlier key change and made no new recovery key: choose New recovery key… again for one.',
};

/** What a finish did: how it ended, then which secret opened it. */
export function keyChangeFinishedLines(f: KeyChangeFinished, opened: KeyChangeAction): string[] {
  const lines = [FINISH_WHAT[f.what]];
  if (f.what === 'finished' || f.what === 'not_written') {
    lines.push(`Opened with: ${slotName(f.openedWith)}.`);
    lines.push(
      ...cacheLines(
        f.cachesResealed,
        'to the store key on disk',
        f.cachesLeft,
        f.orphans,
        f.setAside,
        f.helloKeys,
      ),
    );
    lines.push(WINDOWS_END);
  }
  if (opened !== 'finish') lines.push(STARTED_NO_NEW[opened]);
  return lines;
}

const fieldsOf = (v: JsonValue): { [key in string]?: JsonValue } =>
  typeof v === 'object' && v !== null && !Array.isArray(v) ? v : {};

/** A run's result (`KeysRotated` or `KeyChangeFinished`) in words; an unread one is said. */
export function outcomeLines(result: JsonValue, opened: KeyChangeAction): string[] {
  const f = fieldsOf(result);
  if (
    typeof f.what === 'string' &&
    typeof f.vaultId === 'string' &&
    typeof f.openedWith === 'object' &&
    f.openedWith !== null
  ) {
    return keyChangeFinishedLines(result as unknown as KeyChangeFinished, opened);
  }
  if (typeof f.vaultId === 'string' && Array.isArray(f.kept) && Array.isArray(f.added)) {
    return keysRotatedLines(result as unknown as KeysRotated);
  }
  return [UNREAD_OUTCOME];
}

export const KEY_CHANGE_LABEL = 'Key change';
export const KEY_CHANGE_STOPPED =
  'A key change did not finish. Until it does, no secret of this store is used.';
export const KEY_CHANGE_STOPPED_NOTE =
  "Finish asks for one secret that opens the store's vault now: the new ones if the key change was written, else the earlier ones. Return to files puts the secrets back in files instead.";
export const KEY_CHANGE_RUNNING =
  'A key change is running in another AppRafter process. Until it ends, no secret of this store is used.';
export const KEY_CHANGE_LOOKS_AGAIN = 'This page looks again every 5 seconds.';
export const FINISH_KEY_CHANGE = 'Finish…';
export const RETURN_TO_FILES = 'Return to files…';
