// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { expect, test } from 'bun:test';
import { rotateOutcomeOf, rotateRefusalMessage } from './AppRotateCredentialsFlow';

test('rotateRefusalMessage explains every typed refusal clearly', () => {
  expect(rotateRefusalMessage({ why: 'invalid_name', name: ' ' })).toContain('Invalid');
  expect(rotateRefusalMessage({ why: 'missing', selected: 'web-prod' })).toContain('web-prod');
  expect(rotateRefusalMessage({ why: 'no_observed_inventory', selected: 'web-prod' })).toContain(
    'no observed',
  );
  expect(rotateRefusalMessage({ why: 'no_credential_claims', selected: 'web-prod' })).toContain(
    'no credential-bearing claims',
  );
  expect(
    rotateRefusalMessage({
      why: 'no_matching_claim',
      filter: 'redis',
      available: ['web-pg (pg)'],
    }),
  ).toContain('Available: web-pg (pg)');
});

test('rotateOutcomeOf decodes triggered, stopped, refused, and malformed payloads', () => {
  const triggered = rotateOutcomeOf({
    rotated: 'triggered',
    registration: 'web-prod',
    requestedAt: '2027-01-01T16:00:00Z',
    receipts: [
      {
        name: 'web-pg',
        namespace: 'demo',
        claimType: 'pg',
        outcome: { status: 'triggered' },
      },
    ],
  });
  expect(triggered.rotated).toBe('triggered');

  const stopped = rotateOutcomeOf({
    rotated: 'stopped',
    registration: 'web-prod',
    requestedAt: '2027-01-01T16:00:00Z',
    receipts: [
      {
        name: 'web-pg',
        namespace: 'demo',
        claimType: 'pg',
        outcome: { status: 'triggered' },
      },
      {
        name: 'web-redis',
        namespace: 'demo',
        claimType: 'redis',
        outcome: { status: 'refused', kind: 'forbidden' },
      },
    ],
    notAttempted: ['demo/web-js'],
  });
  expect(stopped.rotated).toBe('stopped');

  const refused = rotateOutcomeOf({ rotated: 'refused', detail: 'target mismatch' });
  expect(refused).toEqual({ rotated: 'refused', detail: 'target mismatch' });

  expect(rotateOutcomeOf({ rotated: 'triggered' })).toEqual({ rotated: 'unreadable' });
  expect(rotateOutcomeOf('unexpected')).toEqual({ rotated: 'unreadable' });
});
