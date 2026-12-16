// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings › Live data (D.5-h2, O-d1): how often the open views poll, and whether that pauses
// while the window is minimized. Pure presentation: the minimize capability is an explicit prop —
// never read from navigator, a clock, the settings store or a probe — and the secrets mode only
// picks which already-approved sentence (notifierCopy) a row shows. The saved settings are echoed
// as they are; a capability never rewrites them. Every change is one patch callback for the
// container to save; nothing here talks to the notifier or the window.
import { Eyebrow } from '../../components/Eyebrow';
import { SegmentedControl, type SegmentOption } from '../../components/SegmentedControl';
import { SettingRow } from '../../components/SettingRow';
import { Switch } from '../../components/Switch';
import type { Refresh } from '../../ipc/generated/Refresh';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { Settings } from '../../ipc/generated/Settings';
import { notifierLockPolicyCopy } from '../../state/notifierCopy';

/**
 * The caller-supplied minimize reporting capability: the row is offered, unavailable, or
 * unknown. This unwired section queries no source and implies no existing app_info field;
 * absence of a measurement is never called unsupported.
 */
export type MinimizeReporting = 'reported' | 'unsupported' | 'unknown';

export interface LiveDataSectionProps {
  readonly settings: Settings;
  /** The target store's secrets mode: which standing policy sentence a row shows. */
  readonly mode: SecretsMode;
  /** The reported minimize capability, for wording only; never inferred here. */
  readonly minimizeReporting: MinimizeReporting;
  readonly onSave: (change: Partial<Settings>) => void;
  /** While a save is in flight the actual controls are frozen, not only dimmed. */
  readonly busy?: boolean;
}

const REFRESH_OPTIONS = [
  { value: '5', label: '5 s' },
  { value: '15', label: '15 s' },
  { value: '30', label: '30 s' },
  { value: '60', label: '60 s' },
] as const satisfies readonly SegmentOption<Refresh>[];

const PAUSE_LABEL = 'Pause when minimized';
const MINIMIZE_UNSUPPORTED = 'This desktop does not tell apps when they are minimized';
const MINIMIZE_UNKNOWN = 'Whether this desktop reports minimized windows is not known.';

/**
 * The pause row's standing sub, per reported capability and store policy: in files the notifier
 * also covers the lock; on a protected store it names the unlocked app; an interrupted
 * protection change keeps the neutral policy copy; an unreporting desktop says so, and an
 * unmeasured one is unknown — never promised either way.
 */
function pauseSub(mode: SecretsMode, minimizeReporting: MinimizeReporting): string {
  if (minimizeReporting === 'unsupported') return MINIMIZE_UNSUPPORTED;
  if (minimizeReporting === 'unknown') return MINIMIZE_UNKNOWN;
  if (mode === 'files') {
    return 'the notifier keeps checking every 60 s, also while AppRafter is locked';
  }
  if (mode === 'locked') {
    return 'the notifier keeps checking every 60 s while AppRafter is unlocked';
  }
  return notifierLockPolicyCopy(mode);
}

/** Live data: the open views' refresh and its minimized pause (D.5-h2). Presentational only. */
export function LiveDataSection(p: LiveDataSectionProps) {
  const frozen = p.minimizeReporting !== 'reported' || p.busy === true;
  return (
    <>
      <Eyebrow>Live data</Eyebrow>
      <SettingRow
        label="Refresh every"
        sub="the screen you are looking at"
        disabled={p.busy === true}
        control={
          <SegmentedControl
            ariaLabel="Refresh every"
            font="mono"
            value={p.settings.refresh}
            options={REFRESH_OPTIONS}
            disabled={p.busy === true}
            onChange={(refresh) => p.onSave({ refresh })}
          />
        }
      />
      <SettingRow
        label={PAUSE_LABEL}
        sub={pauseSub(p.mode, p.minimizeReporting)}
        disabled={frozen}
        control={
          <Switch
            label={PAUSE_LABEL}
            checked={p.settings.pauseHidden}
            disabled={frozen}
            onChange={(pauseHidden) => p.onSave({ pauseHidden })}
          />
        }
      />
    </>
  );
}
