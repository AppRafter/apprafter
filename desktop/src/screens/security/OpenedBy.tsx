// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Security › Opened by: every way a store opens (id, refusal, notes), mirror rows without
// actions, Add a way to open it… / Add again…, and Remove… (D.4b-g1/g2).
import { Button } from '../../components/Button';
import type { Os } from '../../ipc/generated/Os';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { SlotView } from '../../ipc/generated/SlotView';
import {
  ADD_SLOT_AGAIN_BUTTON,
  ADD_SLOT_BUTTON,
  ONLY_RECOVERY_HERE,
  SLOT_NAMES,
  SLOT_NOTE_LINES,
  SLOT_REFUSALS,
  SLOTS_LABEL,
  shortSlotId,
} from '../../state/lockText';
import { type AddableSlotKind, addableKinds } from './ways';

export interface OpenedByProps {
  readonly slots: readonly SlotView[];
  readonly mode: SecretsMode;
  readonly os?: Os | undefined;
  readonly onlyRecoveryHere?: boolean;
  readonly onAdd?: ((initialKind?: AddableSlotKind) => void) | undefined;
  readonly onRemove?: ((slot: SlotView) => void) | undefined;
}

/**
 * Lists every way in reported by `lock_info`, with its short id, notes, and refusal, plus
 * Add a way to open it… / Add again… / Remove… on active locked stores.
 */
export function OpenedBy({
  slots,
  mode,
  os = 'linux',
  onlyRecoveryHere = false,
  onAdd,
  onRemove,
}: OpenedByProps) {
  if (mode === 'files' || slots.length === 0) return null;
  const canAdd = mode === 'locked' && onAdd !== undefined && addableKinds(os, slots).length > 0;
  return (
    <div className="setting-row lock-opened-by">
      <div className="setting-meta">
        <div className="lock-slots-head">
          <span className="setting-label">{SLOTS_LABEL}</span>
          {canAdd && (
            <Button size={26} variant="secondary" onClick={() => onAdd()}>
              {ADD_SLOT_BUTTON}
            </Button>
          )}
        </div>
        {onlyRecoveryHere && (
          <p className="lock-notes" data-tone="warn">
            {ONLY_RECOVERY_HERE}
          </p>
        )}
        <ul className="lock-slots-list" aria-label={SLOTS_LABEL}>
          {slots.map((slot, index) => {
            const name = SLOT_NAMES[slot.kind];
            const showLabel = slot.label !== '' && slot.label.toLowerCase() !== name.toLowerCase();
            const canRemove =
              mode === 'locked' &&
              slot.id !== null &&
              slot.kind !== 'recovery_key' &&
              onRemove !== undefined;
            const needsReenrol =
              mode === 'locked' &&
              onAdd !== undefined &&
              slot.kind === 'os_password' &&
              slot.notes.some((note) => note.kind === 'account_password_changed');
            return (
              <li
                key={slot.id ?? `mirror:${slot.kind}:${slot.label}:${index}`}
                className="lock-slot-row"
              >
                <div className="lock-slot-head">
                  <span className="lock-slot-title">
                    <strong>{name}</strong>
                    {showLabel && <span className="lock-slot-label"> — {slot.label}</span>}
                    {slot.id !== null && (
                      <code className="lock-slot-id">{shortSlotId(slot.id)}</code>
                    )}
                  </span>
                  {(needsReenrol || canRemove) && (
                    <div className="lock-slot-actions">
                      {needsReenrol && (
                        <Button size={26} variant="secondary" onClick={() => onAdd('os_password')}>
                          {ADD_SLOT_AGAIN_BUTTON}
                        </Button>
                      )}
                      {canRemove && (
                        <Button size={26} variant="danger" onClick={() => onRemove(slot)}>
                          Remove…
                        </Button>
                      )}
                    </div>
                  )}
                </div>
                {slot.refused !== null && (
                  <p className="lock-slot-refusal" data-tone="warn">
                    {SLOT_REFUSALS[slot.refused]}
                  </p>
                )}
                {slot.notes.length > 0 && (
                  <ul className="lock-slot-notes">
                    {slot.notes.map((note) => (
                      <li key={note.kind}>{SLOT_NOTE_LINES[note.kind]}</li>
                    ))}
                  </ul>
                )}
              </li>
            );
          })}
        </ul>
      </div>
    </div>
  );
}
