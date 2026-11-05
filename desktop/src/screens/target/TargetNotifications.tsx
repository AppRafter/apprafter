// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One target's Notifications row (WI-819): the producer's own per-target
// enabled value on a switch — never a default, never an optimistic flip.
// What the native pulse does not say stays honest: a refused or missing
// read shows its words with a Retry on the same Shell-owned query, a target
// the notifier has not reported yet waits disabled, and a store whose
// settings cannot be read shows the accepted banner and keeps every switch
// off — no write repairs that state. The standing line is the reported
// secrets mode's policy (O-d1), never a derived lock state. During a write
// the switch waits for the ack and its read-back; a failure toasts and the
// producer's value stands.

import { Button } from '../../components/Button';
import { CardRow } from '../../components/SettingRow';
import { Switch } from '../../components/Switch';
import { uiErrorOf } from '../../ipc/api';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import { useTargetNotifications } from '../../state/notifier';
import { notifierLockPolicyCopy, notifierStateCopy } from '../../state/notifierCopy';

export function TargetNotifications({
  target,
  secretsMode,
}: {
  target: string;
  secretsMode: SecretsMode;
}) {
  const { state: notifier, busy, setEnabled, retry } = useTargetNotifications();
  const pulse = notifier.data?.targets.find((row) => row.target === target) ?? null;
  const unreadable = notifier.data?.state.status === 'settings_unreadable';

  const control = (
    <Switch
      checked={pulse?.enabled ?? false}
      onChange={(next) => setEnabled(target, next)}
      label="Notifications"
      disabled={busy || notifier.isPending || notifier.isError || pulse === null}
    />
  );

  let sub: React.ReactNode = notifierLockPolicyCopy(secretsMode);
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
  } else if (pulse === null) {
    sub = (
      <>
        {notifierLockPolicyCopy(secretsMode)}
        <br />
        <span>The notifier has not reported this target yet.</span>
      </>
    );
  } else if (unreadable) {
    sub = (
      <>
        <span>{notifierStateCopy('settings_unreadable')}</span>
        <br />
        {notifierLockPolicyCopy(secretsMode)}
      </>
    );
  }

  return <CardRow label="Notifications" sub={sub} control={control} disabled={busy} />;
}
