// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One target's Notifications row (WI-819): the producer's own per-target
// enabled value on a switch — never a default, never an optimistic flip.
// What the native pulse does not say stays honest. The notifier's CURRENT
// global word leads every settled answer (WI-971): a refused store names
// itself, its carried reason and the retry — never "waiting" — and the
// other quiet states (paused, a second instance, no targets) are said
// before anything per-target. A missing pulse row then waits disabled as a
// genuine not-yet, never an off fact; a store whose settings cannot be read
// shows the accepted banner and keeps every switch off and still — no
// write repairs that state, and nothing can honestly persist there. Where
// a saved preference row exists and the native write can persist (a
// refused target store does not refuse the preference store), the saved
// value toggles both directions — a disabled target included — whatever
// the global refusal says. The standing line is the reported secrets
// mode's policy (O-d1), never a derived lock state. During a write the
// switch waits for the ack and its read-back; a failure toasts and the
// producer's value stands.

import { Button } from '../../components/Button';
import { CardRow } from '../../components/SettingRow';
import { Switch } from '../../components/Switch';
import { uiErrorOf } from '../../ipc/api';
import type { NotifierState } from '../../ipc/generated/NotifierState';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import { useTargetNotifications } from '../../state/notifier';
import { notifierLockPolicyCopy, notifierStateCopy } from '../../state/notifierCopy';

/** The quiet-but-working states the row names before anything per-target (WI-971). */
const QUIET_STATES: ReadonlySet<NotifierState['status']> = new Set([
  'paused',
  'second_instance',
  'no_targets',
]);

export function TargetNotifications({
  target,
  secretsMode,
}: {
  target: string;
  secretsMode: SecretsMode;
}) {
  const { state: notifier, busy, setEnabled, retry } = useTargetNotifications();
  const pulse = notifier.data?.targets.find((row) => row.target === target) ?? null;
  const globalState = notifier.data?.state ?? null;
  const settingsUnreadable = globalState?.status === 'settings_unreadable';
  const policy = notifierLockPolicyCopy(secretsMode);

  // The saved preference toggles exactly where the producer's own row
  // exists (the value is known, so a flip is never optimistic) and the
  // native write can persist (unreadable settings cannot): a refused
  // target store refuses reads, not the preference store (WI-971).
  const toggleable = pulse !== null && !settingsUnreadable;

  const control = (
    <Switch
      checked={pulse?.enabled ?? false}
      onChange={(next) => setEnabled(target, next)}
      label="Notifications"
      disabled={busy || notifier.isPending || notifier.isError || !toggleable}
    />
  );

  let sub: React.ReactNode = policy;
  if (notifier.isPending) {
    sub = 'Reading notification settings…';
  } else if (notifier.isError) {
    sub = (
      <>
        {uiErrorOf(notifier.error).message}
        <br />
        <Button onClick={retry}>Retry</Button>
      </>
    );
  } else if (globalState?.status === 'store_refused') {
    // The current global refusal first: the word, the carried reason, the
    // action — a disabled control that explains instead of waiting.
    sub = (
      <>
        <span>{notifierStateCopy('store_refused')}</span>
        <br />
        <span>{globalState.reason.message}</span>
        <br />
        <Button onClick={retry}>Retry</Button>
      </>
    );
  } else if (settingsUnreadable) {
    sub = (
      <>
        <span>{notifierStateCopy('settings_unreadable')}</span>
        <br />
        {policy}
      </>
    );
  } else if (pulse === null || (globalState !== null && QUIET_STATES.has(globalState.status))) {
    sub = (
      <>
        {globalState !== null && QUIET_STATES.has(globalState.status) && (
          <>
            <span>{notifierStateCopy(globalState.status)}</span>
            <br />
          </>
        )}
        {pulse === null && (
          <>
            <span>The notifier has not reported this target yet.</span>
            <br />
          </>
        )}
        {policy}
      </>
    );
  }

  return <CardRow label="Notifications" sub={sub} control={control} disabled={busy} />;
}
