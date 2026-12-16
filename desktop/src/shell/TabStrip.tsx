// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The open targets as tabs (brief §2): health dot (unknown until the notifier measures it,
// D.5), name, approvals badge (hidden at zero, ? when the count is unknown), close; and "+"
// for the Targets view. A spinner replaces the dot while an operation runs on that target;
// the badge stands beside it (WI-839). The pulse facts arrive as props from the Shell's one
// notifier query, matched by the target's name — never the tab key — and none are derived
// here. The projection runs even when the Shell has no answer: a missing pulse is projected
// too, so silence is never read as a healthy zero or a badge-less tab. The tab's accessible
// name stays the target's name, pinned by aria-label, while its accessible description
// (aria-describedby, a stable id from the tab key) says the projected pulse — or the running
// operation — the exact approval count, reason, or its absence, and the native last check;
// the same sentence is the pointer's title. A live fact never renames a tab, it describes it.
//
// The SHOWN tab may wear its own session's reached Overview read instead (WI-971): when the
// Shell passes that read's known count and verdict, the shown tab's dot, badge and sentence
// carry them with the source named — a fresh foreground zero never masquerades as unknown
// (B23/B37) — while every other tab keeps the pulse's projection, and the pulse's own data
// is nowhere overwritten.
//
// A tab is 184px and shrinks to 96px when the strip is full; past that the strip scrolls
// sideways, and the shown tab is scrolled into view, so every tab stays reachable and its close
// button usable. The keyboard follows the ARIA tabs pattern: one tab stop (the shown tab, or
// the first while the Targets view shows), the arrow keys, Home and End move to a tab and show
// it, wrapping at the ends, and Delete closes the focused tab — the close buttons are for the
// pointer and are no Tab stops — handing the focus to the tab that follows it (the one before
// it for the last, "+" for the only one). Mod+W is not offered: on macOS the app menu's Close
// Window holds it. Each tab controls its view, the tab panel with tabPanelId(key).
import { type KeyboardEvent, useEffect, useRef } from 'react';
import { ApprovalsBadge } from '../components/ApprovalsBadge';
import { Dot } from '../components/Dot';
import { IconButton } from '../components/IconButton';
import { PlusIcon, SpinnerGapIcon, XIcon } from '../components/icons';
import type { Os } from '../ipc/generated/Os';
import type { TargetPulse } from '../ipc/generated/TargetPulse';
import {
  FOREGROUND_SOURCE,
  type ForegroundStatusView,
  projectForegroundStatus,
  projectTargetPulse,
  type TargetPulseView,
} from '../state/pulsePresentation';
import type { TargetTab, View } from '../state/session';
import { shortcutHint } from '../state/shortcuts';

/** The id of a tab's tab element, its description, and of the panel (its view) it controls. */
export const tabId = (key: string) => `tab-${key}`;
export const tabDescId = (key: string) => `tab-desc-${key}`;
export const tabPanelId = (key: string) => `tabpanel-${key}`;

/**
 * The tab's whole native sentence (WI-839): the projected pulse — or, while an operation
 * runs, the spinner in its place — then the approval count exactly as known, named, or
 * unavailable (a known zero is said, its badge stays hidden), and the native last check.
 * Every word is the projection's or the producer's; nothing is inferred, timed or derived.
 */
const tabDescription = (running: boolean, pulseView: TargetPulseView): string => {
  const status = running ? 'An operation is running' : pulseView.label;
  const approvals =
    pulseView.approvals === null
      ? (pulseView.approvalsUnknownReason ?? 'Approval count unavailable')
      : pulseView.approvals > 0
        ? `${pulseView.approvals} approvals waiting`
        : 'no approvals waiting';
  return `${status} · ${approvals} · ${pulseView.checkedAtLabel}`;
};

export interface TabStripProps {
  tabs: readonly TargetTab[];
  view: View;
  os: Os;
  /** Targets with an operation running. */
  running: ReadonlySet<string>;
  /**
   * The notifier's pulse per target (WI-839), from the Shell's one query; absent while that
   * query has not answered in this session. The projection runs regardless: a missing pulse
   * is projected too, so silence never reads as a healthy zero.
   */
  pulses?: readonly TargetPulse[] | undefined;
  /**
   * The SHOWN tab's own reached Overview read (WI-971), when the Shell could answer it from
   * this session: its known count and verdict, carried as they came. The shown tab wears
   * them with the source named; no other tab does, and the pulse's data is not overwritten.
   */
  foreground?: ForegroundStatusView | null | undefined;
  onShow: (view: View) => void;
  onClose: (key: string) => void;
  onNewTab: () => void;
  /** An app overlay covers the window: the strip takes no focus and no click. */
  inert?: boolean;
}

export function TabStrip({
  tabs,
  view,
  os,
  running,
  pulses,
  foreground,
  onShow,
  onClose,
  onNewTab,
  inert = false,
}: TabStripProps) {
  const elements = useRef(new Map<string, HTMLButtonElement>());
  const plus = useRef<HTMLButtonElement>(null);
  /** A tab Delete closed, and the tab the focus goes to once it is gone (null: "+"). */
  const closing = useRef<{ key: string; next: string | null } | null>(null);
  const shown = view.kind === 'tab' ? view.key : null;
  const stop = shown ?? tabs[0]?.key ?? null;

  useEffect(() => {
    if (shown !== null) {
      elements.current.get(shown)?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
    }
  }, [shown]);

  useEffect(() => {
    const closed = closing.current;
    if (closed === null || tabs.some((tab) => tab.key === closed.key)) return;
    closing.current = null;
    const next = closed.next === null ? undefined : elements.current.get(closed.next);
    (next ?? plus.current)?.focus();
  }, [tabs]);

  const onKeyDown = (event: KeyboardEvent, index: number) => {
    if (event.key === 'Delete') {
      const tab = tabs[index];
      if (tab === undefined) return;
      event.preventDefault();
      closing.current = { key: tab.key, next: (tabs[index + 1] ?? tabs[index - 1])?.key ?? null };
      onClose(tab.key);
      return;
    }
    const last = tabs.length - 1;
    const target = {
      ArrowRight: index === last ? 0 : index + 1,
      ArrowLeft: index === 0 ? last : index - 1,
      Home: 0,
      End: last,
    }[event.key];
    const tab = target === undefined ? undefined : tabs[target];
    if (tab === undefined) return;
    event.preventDefault();
    elements.current.get(tab.key)?.focus();
    onShow({ kind: 'tab', key: tab.key });
  };

  return (
    <div className="tabstrip" inert={inert || undefined}>
      <div className="tabs" role="tablist" aria-label="Open clusters">
        {tabs.map((tab, index) => {
          const selected = tab.key === shown;
          // The pulse is matched by the target's name; a tab keeps its identity when the
          // name it shows changes, and the pulse follows the name, never the key (WI-839).
          // A missing pulse is projected too: unavailable stays visible, never a healthy 0.
          const pulse = pulses?.find((candidate) => candidate.target === tab.target);
          const pulseView = projectTargetPulse(pulse);
          // The shown tab may wear its own session's Overview read (WI-971): the sourced
          // count and verdict replace the pulse's for THIS tab alone, named as sourced, and
          // the pulse's facts stand everywhere else. A running operation keeps its own slot.
          const sourced =
            selected && foreground != null ? projectForegroundStatus(foreground) : null;
          const busy = running.has(tab.target);
          const description =
            busy || sourced === null
              ? tabDescription(busy, pulseView)
              : `${sourced.word} · ${sourced.approvalsPhrase} · ${FOREGROUND_SOURCE}`;
          return (
            <div key={tab.key} className="tab" data-selected={selected || undefined}>
              <button
                ref={(element) => {
                  if (element === null) elements.current.delete(tab.key);
                  else elements.current.set(tab.key, element);
                }}
                type="button"
                role="tab"
                id={tabId(tab.key)}
                aria-label={tab.target}
                aria-describedby={tabDescId(tab.key)}
                title={description}
                aria-selected={selected}
                aria-controls={tabPanelId(tab.key)}
                tabIndex={tab.key === stop ? 0 : -1}
                className="tab-main"
                onClick={() => onShow({ kind: 'tab', key: tab.key })}
                onKeyDown={(event) => onKeyDown(event, index)}
              >
                {busy ? (
                  <span className="tab-status" role="img" aria-label="An operation is running">
                    <SpinnerGapIcon className="spin" aria-hidden="true" />
                  </span>
                ) : sourced !== null ? (
                  <Dot tone={sourced.tone} label={sourced.dotLabel} />
                ) : (
                  <Dot tone={pulseView.tone} label={pulseView.label} />
                )}
                <span className="tab-name">{tab.target}</span>
                {sourced !== null ? (
                  <ApprovalsBadge count={sourced.approvals} />
                ) : (
                  <ApprovalsBadge
                    count={pulseView.approvals}
                    reason={pulseView.approvalsUnknownReason}
                  />
                )}
                <span id={tabDescId(tab.key)} className="sr-only">
                  {description}
                </span>
              </button>
              <IconButton
                label={`Close ${tab.target}`}
                icon={XIcon}
                size={22}
                tabIndex={-1}
                onClick={(event) => {
                  event.stopPropagation();
                  onClose(tab.key);
                }}
              />
            </div>
          );
        })}
      </div>
      <IconButton
        ref={plus}
        label="Open a cluster"
        title={`Open a cluster (${shortcutHint('targets', os)})`}
        icon={PlusIcon}
        size={30}
        pressed={view.kind === 'targets'}
        onClick={onNewTab}
      />
    </div>
  );
}
