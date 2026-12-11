// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Security › Opened by: every way a store opens (id, refusal, notes), mirror rows without
// actions, and Remove… (D.4b-g1a / g1b).
import { Button } from '../../components/Button';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { SlotView } from '../../ipc/generated/SlotView';
import {
  ONLY_RECOVERY_HERE,
  SLOT_NAMES,
  SLOT_NOTE_LINES,
  SLOT_REFUSALS,
  SLOTS_LABEL,
  shortSlotId,
} from '../../state/lockText';

export interface OpenedByProps {
  readonly slots: readonly SlotView[];
  readonly mode: SecretsMode;
  readonly onlyRecoveryHere?: boolean;
  readonly onRemove?: ((slot: SlotView) => void) | undefined;
}

/**
 * Lists every way in reported by `lock_info`, with its short id, notes, and refusal, plus
 * Remove… on non-recovery slots when the store is `locked` and the slot carries a vault id.
 */
export function OpenedBy({ slots, mode, onlyRecoveryHere = false, onRemove }: OpenedByProps) {
  if (mode === 'files' || slots.length === 0) return null;
  return (
    <div className="setting-row lock-opened-by">
      <div className="setting-meta">
        <span className="setting-label">{SLOTS_LABEL}</span>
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
                  {canRemove && (
                    <Button size={26} variant="danger" onClick={() => onRemove(slot)}>
                      Remove…
                    </Button>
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
