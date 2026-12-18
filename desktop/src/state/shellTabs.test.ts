// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Navigation sequences use the production dispatcher, including batched events and a
// callback retained across a lock. No React effect reconciles or repairs these owners.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { resetLifecycle, sessionLocked, sessionScope } from '../ipc/lifecycle';
import { createShellTabOwners, nextAppReadId, resetAppReadIds } from './shellTabs';

beforeEach(() => {
  resetLifecycle();
  resetAppReadIds();
});
afterEach(() => {
  sessionLocked();
});

describe('the event-owned Shell tabs', () => {
  test('construction and lookups register nothing, while read ids are unique', () => {
    let registrations = 0;
    const owners = createShellTabOwners({
      gone: () => false,
      onGone: () => {
        registrations++;
        return () => {};
      },
    });
    expect(owners.ownerOf('absent')).toBeNull();
    expect(registrations).toBe(0);
    const ids = Array.from({ length: 50 }, nextAppReadId);
    expect(new Set(ids).size).toBe(50);
  });

  test('two same-turn opens and a navigation reuse the actual reducer tab', () => {
    const owners = createShellTabOwners(sessionScope());
    owners.dispatch({ type: 'openTarget', target: 'prod', key: 'a' });
    const first = owners.ownerOf('a');
    const again = owners.dispatch({ type: 'openTarget', target: 'prod', key: 'unused' });
    expect(again?.tabs).toHaveLength(1);
    expect(again?.view).toEqual({ kind: 'tab', key: 'a' });
    expect(owners.ownerOf('unused')).toBeNull();
    expect(owners.ownerOf('a')).toBe(first);
    const next = owners.dispatch({ type: 'navigate', key: 'a', section: 'nodes' });
    expect(next?.tabs[0]?.section).toBe('nodes');
    expect(owners.ownerOf('a')).toBe(first);
  });

  test('rename retains identity/section/Live but replaces the immutable target owner', () => {
    const owners = createShellTabOwners(sessionScope());
    owners.dispatch({ type: 'openTarget', target: 'prod', key: 'a' });
    owners.dispatch({ type: 'navigate', key: 'a', section: 'nodes' });
    owners.dispatch({ type: 'setLive', key: 'a', live: false });
    const old = owners.ownerOf('a');
    const next = owners.dispatch({ type: 'targetRenamed', from: 'prod', to: 'renamed' });
    expect(next?.tabs[0]).toEqual({ key: 'a', target: 'renamed', section: 'nodes', live: false });
    expect(old?.scope.gone()).toBe(true);
    expect(owners.ownerOf('a')?.target).toBe('renamed');
    expect(owners.ownerOf('a')?.scope.gone()).toBe(false);
    old?.nodeHost.open();
    old?.nodeHost.refresh();
    expect(old?.nodeHost.snapshot().starting).toBe(false);
  });

  test('a duplicate destination retires in the same rename event, without an effect', () => {
    const owners = createShellTabOwners(sessionScope());
    owners.dispatch({ type: 'openTarget', target: 'prod', key: 'a' });
    owners.dispatch({ type: 'openTarget', target: 'renamed', key: 'b' });
    const duplicate = owners.ownerOf('b');
    const next = owners.dispatch({ type: 'targetRenamed', from: 'prod', to: 'renamed' });
    expect(next?.tabs).toHaveLength(1);
    expect(next?.tabs[0]?.key).toBe('a');
    expect(duplicate?.scope.gone()).toBe(true);
    expect(owners.ownerOf('b')).toBeNull();
  });

  test('close and removal retire immediately, while hide and section changes retain', () => {
    const owners = createShellTabOwners(sessionScope());
    owners.dispatch({ type: 'openTarget', target: 'prod', key: 'a' });
    const old = owners.ownerOf('a');
    let ends = 0;
    old?.scope.onGone(() => {
      ends++;
    });
    owners.dispatch({ type: 'show', view: { kind: 'targets' } });
    owners.dispatch({ type: 'navigate', key: 'a', section: 'target' });
    expect(old?.scope.gone()).toBe(false);
    owners.dispatch({ type: 'closeTab', key: 'a' });
    expect(old?.scope.gone()).toBe(true);
    owners.dispatch({ type: 'closeTab', key: 'a' });
    expect(ends).toBe(1);
    owners.dispatch({ type: 'openTarget', target: 'prod', key: 'b' });
    const reopened = owners.ownerOf('b');
    owners.dispatch({ type: 'targetRemoved', target: 'prod' });
    expect(reopened?.scope.gone()).toBe(true);
    expect(owners.ownerOf('b')).toBeNull();
  });

  test('a retained dispatcher cannot attach resources to the next unlocked session', () => {
    const owners = createShellTabOwners(sessionScope());
    owners.dispatch({ type: 'openTarget', target: 'prod', key: 'a' });
    const old = owners.ownerOf('a');
    sessionLocked();
    expect(old?.scope.gone()).toBe(true);
    expect(owners.dispatch({ type: 'openTarget', target: 'prod', key: 'stale' })).toBeNull();
    expect(owners.dispatch({ type: 'targetRenamed', from: 'prod', to: 'late' })).toBeNull();
    expect(owners.ownerOf('stale')).toBeNull();
    expect(owners.ownerOf('a')).toBe(old);
    const fresh = createShellTabOwners(sessionScope());
    fresh.dispatch({ type: 'openTarget', target: 'prod', key: 'new' });
    expect(fresh.ownerOf('new')?.scope.gone()).toBe(false);
  });
});
