// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { describe, expect, test } from 'bun:test';
import { INITIAL_SESSION, type Session, sessionReducer } from './session';

const open = (state: Session, target: string, key = `key-${target}`) =>
  sessionReducer(state, { type: 'openTarget', target, key });

const three = () => open(open(open(INITIAL_SESSION, 'prod-eu'), 'staging'), 'lab');

describe('sessionReducer', () => {
  test('starts on the Targets view with no tab', () => {
    expect(INITIAL_SESSION).toEqual({ tabs: [], view: { kind: 'targets' } });
  });

  test('opening a target appends its tab on Overview and shows it', () => {
    const state = open(INITIAL_SESSION, 'prod-eu', 'a');
    expect(state.tabs).toEqual([{ key: 'a', target: 'prod-eu', section: 'overview' }]);
    expect(state.view).toEqual({ kind: 'tab', key: 'a' });
  });

  test('opening a target that has a tab shows that tab, with its section kept', () => {
    let state = open(INITIAL_SESSION, 'prod-eu', 'a');
    state = sessionReducer(state, { type: 'navigate', key: 'a', section: 'apps' });
    state = sessionReducer(state, { type: 'show', view: { kind: 'targets' } });
    state = open(state, 'prod-eu', 'b');
    expect(state.tabs).toEqual([{ key: 'a', target: 'prod-eu', section: 'apps' }]);
    expect(state.view).toEqual({ kind: 'tab', key: 'a' });
  });

  test('closing the shown tab shows the one now at its place, else the one before', () => {
    let state = sessionReducer(three(), {
      type: 'show',
      view: { kind: 'tab', key: 'key-staging' },
    });
    state = sessionReducer(state, { type: 'closeTab', key: 'key-staging' });
    expect(state.view).toEqual({ kind: 'tab', key: 'key-lab' });
    state = sessionReducer(state, { type: 'closeTab', key: 'key-lab' });
    expect(state.view).toEqual({ kind: 'tab', key: 'key-prod-eu' });
  });

  test('closing the last tab shows the Targets view', () => {
    let state = open(INITIAL_SESSION, 'prod-eu', 'a');
    state = sessionReducer(state, { type: 'closeTab', key: 'a' });
    expect(state).toEqual({ tabs: [], view: { kind: 'targets' } });
  });

  test('closing a tab that is not shown leaves the view alone', () => {
    let state = three();
    state = sessionReducer(state, { type: 'closeTab', key: 'key-prod-eu' });
    expect(state.view).toEqual({ kind: 'tab', key: 'key-lab' });
    expect(state.tabs.map((t) => t.target)).toEqual(['staging', 'lab']);
  });

  test('a rename keeps the tab and its key, so nothing remounts', () => {
    const state = sessionReducer(three(), { type: 'targetRenamed', from: 'staging', to: 'stage' });
    expect(state.tabs[1]).toEqual({ key: 'key-staging', target: 'stage', section: 'overview' });
  });

  // Review #21: X removed in a terminal leaves its tab open (not found); renaming Y onto X is
  // then allowed, and used to leave two tabs for X — a remove closed the stale one and left the
  // acting tab on a removed target.
  test('a rename onto a name a stale tab holds leaves one tab for it: the renamed one', () => {
    let state = open(open(INITIAL_SESSION, 'x', 'key-x'), 'y', 'key-y');
    state = sessionReducer(state, { type: 'targetRenamed', from: 'y', to: 'x' });
    expect(state.tabs).toEqual([{ key: 'key-y', target: 'x', section: 'overview' }]);
    expect(state.view).toEqual({ kind: 'tab', key: 'key-y' });
    state = sessionReducer(state, { type: 'targetRemoved', target: 'x' });
    expect(state).toEqual({ tabs: [], view: { kind: 'targets' } });
  });

  test('the stale tab shown when the rename lands: the renamed tab is shown in its place', () => {
    let state = open(open(INITIAL_SESSION, 'x', 'key-x'), 'y', 'key-y');
    state = sessionReducer(state, { type: 'show', view: { kind: 'tab', key: 'key-x' } });
    state = sessionReducer(state, { type: 'targetRenamed', from: 'y', to: 'x' });
    expect(state.view).toEqual({ kind: 'tab', key: 'key-y' });
    expect(state.tabs.map((tab) => tab.key)).toEqual(['key-y']);
  });

  test('a remove closes every tab of the target', () => {
    const state: Session = {
      tabs: [
        { key: 'a', target: 'x', section: 'overview' },
        { key: 'b', target: 'y', section: 'overview' },
        { key: 'c', target: 'x', section: 'target' },
      ],
      view: { kind: 'tab', key: 'c' },
    };
    const next = sessionReducer(state, { type: 'targetRemoved', target: 'x' });
    expect(next.tabs.map((tab) => tab.key)).toEqual(['b']);
    expect(next.view).toEqual({ kind: 'tab', key: 'b' });
  });

  test('removing a target closes its tab', () => {
    const state = sessionReducer(three(), { type: 'targetRemoved', target: 'lab' });
    expect(state.tabs.map((t) => t.target)).toEqual(['prod-eu', 'staging']);
    expect(state.view).toEqual({ kind: 'tab', key: 'key-staging' });
  });

  test('a view or tab that does not exist changes nothing', () => {
    const state = three();
    expect(sessionReducer(state, { type: 'show', view: { kind: 'tab', key: 'nope' } })).toBe(state);
    expect(sessionReducer(state, { type: 'closeTab', key: 'nope' })).toBe(state);
    expect(sessionReducer(state, { type: 'navigate', key: 'nope', section: 'apps' })).toBe(state);
    expect(sessionReducer(state, { type: 'targetRemoved', target: 'nope' })).toBe(state);
  });

  test('the Security view is shown as the Targets view is, and a tab closing leaves it shown', () => {
    const opened = sessionReducer(INITIAL_SESSION, {
      type: 'openTarget',
      target: 'prod',
      key: 'a',
    });
    const security = sessionReducer(opened, { type: 'show', view: { kind: 'security' } });
    expect(security.view).toEqual({ kind: 'security' });
    expect(sessionReducer(security, { type: 'closeTab', key: 'a' }).view).toEqual({
      kind: 'security',
    });
  });

  test('the Inbox view is shown as the Security view is, and only the view changes', () => {
    const base = three();
    const inbox = sessionReducer(base, { type: 'show', view: { kind: 'inbox' } });
    expect(inbox.view).toEqual({ kind: 'inbox' });
    expect(inbox.tabs).toEqual(base.tabs);
  });

  test('with the Inbox view shown, closing, renaming and removing targets leave the Inbox shown', () => {
    let state = sessionReducer(three(), { type: 'show', view: { kind: 'inbox' } });
    state = sessionReducer(state, { type: 'closeTab', key: 'key-prod-eu' });
    expect(state.view).toEqual({ kind: 'inbox' });
    state = sessionReducer(state, { type: 'targetRenamed', from: 'staging', to: 'stage' });
    expect(state.view).toEqual({ kind: 'inbox' });
    state = sessionReducer(state, { type: 'targetRemoved', target: 'lab' });
    expect(state.view).toEqual({ kind: 'inbox' });
  });

  test('a target opened from the Inbox view shows its tab, and the Targets view is reachable from the Inbox', () => {
    let state = sessionReducer(three(), { type: 'show', view: { kind: 'inbox' } });
    state = sessionReducer(state, { type: 'openTarget', target: 'new', key: 'k-new' });
    expect(state.view).toEqual({ kind: 'tab', key: 'k-new' });
    state = sessionReducer(state, { type: 'show', view: { kind: 'inbox' } });
    state = sessionReducer(state, { type: 'show', view: { kind: 'targets' } });
    expect(state.view).toEqual({ kind: 'targets' });
    expect(state.tabs).toHaveLength(4);
  });

  test('restore recovers tabs and active tab, deduplicates, falls back to targets, and is idempotent', () => {
    const saved = [
      { key: 'k1', target: 'prod-eu', section: 'apps' as const, live: false },
      { key: 'k1', target: 'prod-eu', section: 'overview' as const },
      { key: 'k2', target: 'staging', section: 'nodes' as const },
      { key: 'k3', target: 'staging', section: 'overview' as const },
    ];
    const restored = sessionReducer(INITIAL_SESSION, {
      type: 'restore',
      tabs: saved,
      activeTabKey: 'k2',
    });
    expect(restored.tabs).toEqual([
      { key: 'k1', target: 'prod-eu', section: 'apps', live: false },
      { key: 'k2', target: 'staging', section: 'nodes' },
    ]);
    expect(restored.view).toEqual({ kind: 'tab', key: 'k2' });

    const fallback = sessionReducer(INITIAL_SESSION, {
      type: 'restore',
      tabs: saved,
      activeTabKey: 'missing',
    });
    expect(fallback.view).toEqual({ kind: 'targets' });

    const alreadyOpen = open(INITIAL_SESSION, 'lab', 'k-lab');
    expect(
      sessionReducer(alreadyOpen, {
        type: 'restore',
        tabs: saved,
        activeTabKey: 'k1',
      }),
    ).toBe(alreadyOpen);
  });
});
