// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Security page's key change rows: the panel of a key change that has not finished, and
// the Keys row of a locked store.
import { Button } from '../../components/Button';
import { SettingRow } from '../../components/SettingRow';
import {
  FINISH_KEY_CHANGE,
  KEY_CHANGE_LABEL,
  KEY_CHANGE_LOOKS_AGAIN,
  KEY_CHANGE_RUNNING,
  KEY_CHANGE_STOPPED,
  KEY_CHANGE_STOPPED_NOTE,
  KEYS_LABEL,
  KEYS_SUB,
  NEW_RECOVERY_KEY,
  REPLACE_KEYS,
  RETURN_TO_FILES,
  waitForLine,
} from '../../state/keyChangeText';

export interface KeyChangePanelProps {
  /** Another AppRafter process holds the store's write lock (`AppInfo.secrets.rotationRunning`). */
  readonly running: boolean;
  /** Finish…: one secret that opens the vault now, then the rest; absent, it is not offered. */
  readonly onFinish?: () => void;
  /** Return to files…: Stop protecting from the unfinished key change. */
  readonly onReturnToFiles: () => void;
}

/** A key change that has not finished — stopped, or running in another process. */
export function KeyChangePanel({ running, onFinish, onReturnToFiles }: KeyChangePanelProps) {
  if (running) {
    return (
      <SettingRow
        label={KEY_CHANGE_LABEL}
        sub={
          <>
            <span>{KEY_CHANGE_RUNNING}</span> <span>{KEY_CHANGE_LOOKS_AGAIN}</span>
          </>
        }
      />
    );
  }
  return (
    <SettingRow
      label={KEY_CHANGE_LABEL}
      sub={
        <>
          <span data-tone="warn">{KEY_CHANGE_STOPPED}</span> <span>{KEY_CHANGE_STOPPED_NOTE}</span>
        </>
      }
      control={
        <>
          {onFinish !== undefined && (
            <Button size={28} variant="primary" onClick={onFinish}>
              {FINISH_KEY_CHANGE}
            </Button>
          )}
          <Button size={28} variant="danger" onClick={onReturnToFiles}>
            {RETURN_TO_FILES}
          </Button>
        </>
      }
    />
  );
}

export interface KeyChangeActionsProps {
  /** Title of an operation of this store running in the app, or `null` when none runs. */
  readonly busyWith: string | null;
  readonly onAction: (action: 'rekey' | 'recovery') => void;
}

/** The Keys row of a locked store. */
export function KeyChangeActions({ busyWith, onAction }: KeyChangeActionsProps) {
  return (
    <SettingRow
      label={KEYS_LABEL}
      sub={busyWith === null ? KEYS_SUB : waitForLine(busyWith)}
      disabled={busyWith !== null}
      control={
        <>
          <Button size={28} disabled={busyWith !== null} onClick={() => onAction('rekey')}>
            {REPLACE_KEYS}
          </Button>
          <Button size={28} disabled={busyWith !== null} onClick={() => onAction('recovery')}>
            {NEW_RECOVERY_KEY}
          </Button>
        </>
      }
    />
  );
}
