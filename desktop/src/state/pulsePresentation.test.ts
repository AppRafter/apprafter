// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The projection is pure: every test hands it a literal pulse (or none) and reads the view that
// comes back. No clock is sampled — the formatted times are the supplied epochs, said back.
import { describe, expect, test } from 'bun:test';
import type { TargetPulse } from '../ipc/generated/TargetPulse';
import { projectForegroundStatus, projectTargetPulse } from './pulsePresentation';

/** A never-read pulse as the native mock builds one, with every fact the test overrides. */
const pulse = (over: Partial<TargetPulse> = {}): TargetPulse => ({
  target: 'lab',
  health: 'unknown',
  approvals: null,
  approvalsUnknownReason: null,
  reach: null,
  platformVersion: null,
  checkedAt: null,
  lastContact: null,
  nextCheck: null,
  enabled: true,
  ...over,
});

describe('a missing pulse', () => {
  const view = projectTargetPulse(undefined);

  test('status is unavailable, the dot unlit', () => {
    expect(view.tone).toBe('unknown');
    expect(view.label).toBe('Status unavailable');
  });

  test('the approval count is null, never a zero invented from silence', () => {
    expect(view.approvals).toBeNull();
    expect(view.approvals).not.toBe(0);
    expect(view.approvalsUnknownReason).toBeNull();
  });

  test('every supplied time and value stays unavailable', () => {
    expect(view.checkedAtLabel).toBe('Last check unavailable');
    expect(view.reachLabel).toBe('Reach unavailable');
    expect(view.platformVersionLabel).toBe('Version unavailable');
    expect(view.lastContactLabel).toBe('Last contact unavailable');
    expect(view.nextCheckLabel).toBe('Next check unavailable');
  });
});

describe('the health verdict, said back as Core computed it', () => {
  // ok=>ok, attention=>warn, failing=>err, unknown=>unknown; nothing is re-derived.
  test.each([
    ['ok', 'ok', 'Healthy (last reported)'],
    ['attention', 'warn', 'Needs attention (last reported)'],
    ['failing', 'err', 'Failing (last reported)'],
    ['unknown', 'unknown', 'Health unavailable'],
  ] as const)('health %s → tone %s, %s', (health, tone, label) => {
    const view = projectTargetPulse(pulse({ health }));
    expect(view.tone).toBe(tone);
    expect(view.label).toBe(label);
  });

  test('a measured health is annotated as last reported, never as current polling', () => {
    for (const health of ['ok', 'attention', 'failing'] as const) {
      expect(projectTargetPulse(pulse({ health })).label).toContain('(last reported)');
    }
  });

  test('unknown health is unavailable, not presumed never checked (GOTCHA-576)', () => {
    const label = projectTargetPulse(pulse({ health: 'unknown' })).label;
    expect(label).toBe('Health unavailable');
    expect(label).not.toMatch(/never/i);
    expect(label).not.toMatch(/not checked/i);
  });
});

describe('enabled:false stays orthogonal to health', () => {
  test('the label says notifications are off and keeps the health fact, tone unchanged', () => {
    const off = projectTargetPulse(pulse({ enabled: false, health: 'ok' }));
    expect(off.tone).toBe('ok');
    expect(off.label).toBe('Notifications off · Healthy (last reported)');

    const offUnknown = projectTargetPulse(pulse({ enabled: false, health: 'unknown' }));
    expect(offUnknown.tone).toBe('unknown');
    expect(offUnknown.label).toBe('Notifications off · Health unavailable');

    const offFailing = projectTargetPulse(pulse({ enabled: false, health: 'failing' }));
    expect(offFailing.tone).toBe('err');
    expect(offFailing.label).toBe('Notifications off · Failing (last reported)');
  });

  test('enabled does not turn an unknown health into a measured one', () => {
    const on = projectTargetPulse(pulse({ enabled: true, health: 'unknown' }));
    expect(on.label).toBe('Health unavailable');
    expect(on.label).not.toContain('Notifications off');
  });
});

describe('the supplied times and values, formatted as they arrived', () => {
  const at = 1_762_368_000_000;
  const view = projectTargetPulse(
    pulse({
      checkedAt: at,
      lastContact: at + 5,
      nextCheck: at + 60_000,
      platformVersion: 'v1.2.3',
      reach: { status: 'reached' },
    }),
  );

  test('checkedAt null stays distinct: Last check unavailable', () => {
    expect(projectTargetPulse(pulse({ checkedAt: null })).checkedAtLabel).toBe(
      'Last check unavailable',
    );
  });

  test('a supplied epoch is formatted, with no clock or cadence of its own', () => {
    expect(view.checkedAtLabel).toBe(`Last check ${new Date(at).toISOString()}`);
    expect(view.lastContactLabel).toBe(`Last contact ${new Date(at + 5).toISOString()}`);
    expect(view.nextCheckLabel).toBe(`Next check ${new Date(at + 60_000).toISOString()}`);
  });

  test('reach and version are shown as supplied, never inferred', () => {
    expect(view.reachLabel).toBe('Reach reached');
    expect(view.platformVersionLabel).toBe('Version v1.2.3');
    const refused = pulse({
      reach: {
        status: 'unreachable',
        error: { code: null, message: 'timed out', help: null, causes: [], fields: {} },
      },
    });
    expect(projectTargetPulse(refused).reachLabel).toBe('Reach unreachable');
    expect(projectTargetPulse(pulse({ platformVersion: null })).platformVersionLabel).toBe(
      'Version unavailable',
    );
  });
});

describe('approvals pass through exactly as the pulse supplied them', () => {
  test('a known zero stays zero — hiding it is the badge’s job', () => {
    expect(projectTargetPulse(pulse({ approvals: 0 })).approvals).toBe(0);
  });

  test('a count rides with no reason', () => {
    const view = projectTargetPulse(pulse({ approvals: 2, approvalsUnknownReason: null }));
    expect(view.approvals).toBe(2);
    expect(view.approvalsUnknownReason).toBeNull();
  });

  test('an unknown count keeps its native reason, word for word', () => {
    const view = projectTargetPulse(
      pulse({ approvals: null, approvalsUnknownReason: 'no kubectl on this computer' }),
    );
    expect(view.approvals).toBeNull();
    expect(view.approvalsUnknownReason).toBe('no kubectl on this computer');
  });
});

test('the projection is deterministic: the same pulse projects to the same view', () => {
  const one = pulse({ health: 'attention', approvals: 7, checkedAt: 1_762_368_000_000 });
  expect(projectTargetPulse(one)).toEqual(projectTargetPulse(one));
});

describe('a shown tab sourced from its own Overview read (WI-971)', () => {
  test('the count is carried, said once, and the source is named', () => {
    const view = projectForegroundStatus({ approvals: 3, health: 'attention' });
    expect(view.tone).toBe('warn');
    expect(view.approvals).toBe(3);
    expect(view.approvalsPhrase).toBe('3 approvals waiting');
    expect(view.word).toBe('Needs attention');
    expect(view.dotLabel).toBe('Needs attention · from the current Overview read');
  });

  test('a known zero is said as zero, never as unknown', () => {
    const view = projectForegroundStatus({ approvals: 0, health: 'ok' });
    expect(view.approvals).toBe(0);
    expect(view.approvalsPhrase).toBe('no approvals waiting');
    expect(view.tone).toBe('ok');
  });

  test('the read’s own unknown verdict stays unknown, worded as unavailable', () => {
    const view = projectForegroundStatus({ approvals: 1, health: 'unknown' });
    expect(view.tone).toBe('unknown');
    expect(view.word).toBe('Health unavailable');
  });
});
