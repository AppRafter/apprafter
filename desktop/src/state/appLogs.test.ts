// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Logs section's state words and decoder (WI-1166, offline, pure): the ask's own line
// carries the typed pod verbatim; the typed answer decodes — an empty stream is `ran` with
// zero counts, a refusal is its typed why — and each arm words itself, never reclassified.
import { describe, expect, test } from 'bun:test';
import {
  type AppLogsAsk,
  type AppLogsEnd,
  appLogsOutcomeWords,
  askWords,
  decodeAppLogs,
} from './appLogs';

const ask = (pod: string | null): AppLogsAsk => ({
  workload: 'web',
  pod,
  container: null,
  tail: -1,
  follow: false,
});

const ranEmpty = (): Extract<AppLogsEnd, { kind: 'finished' }> => ({
  kind: 'finished',
  facts: {
    logs: 'ran',
    namespace: 'demo-prod-ns',
    workloads: ['web'],
    end: {
      end: 'exited',
      exit: 0,
      counts: { stdoutEvents: 0, stderrEvents: 0, stdoutBytes: 0, stderrBytes: 0 },
    },
  },
});

describe('appLogs — the ask’s identity and the typed answer’s words', () => {
  test('the ask line names a typed pod verbatim, and its absence is the bundle’s own', () => {
    expect(askWords(ask('web-7f9a1'))).toBe(
      'app logs · workload web · pod web-7f9a1 · tail all lines',
    );
    expect(askWords(ask(null))).toBe('app logs · workload web · tail all lines');
  });

  test('an empty stream is `ran` with zero counts — decoded whole, worded as its own end', () => {
    const result = {
      logs: 'ran',
      namespace: 'demo-prod-ns',
      workloads: ['web'],
      end: {
        end: 'exited',
        exit: 0,
        counts: { stdoutEvents: 0, stderrEvents: 0, stdoutBytes: 0, stderrBytes: 0 },
      },
    };
    expect(decodeAppLogs(result)).toEqual(ranEmpty().facts);
    const words = appLogsOutcomeWords(ranEmpty());
    expect(words.title).toBe('The log read finished');
    expect(words.text).toBe('The read finished with no output in this window.');
    expect(words.tone).toBe('ok');
  });

  test('a refusal keeps its typed why — an invalid typed pod names the pod', () => {
    const refused = decodeAppLogs({
      logs: 'refused',
      why: { why: 'invalid_identity', name: 'Not_A_Pod', namespace: null },
    });
    expect(refused).toEqual({
      logs: 'refused',
      why: { why: 'invalid_identity', name: 'Not_A_Pod', namespace: null },
    });
    if (refused === null || refused.logs !== 'refused') {
      throw new Error('the refused answer did not decode');
    }
    const words = appLogsOutcomeWords({ kind: 'finished', facts: refused });
    expect(words.title).toBe('No log stream was started');
    expect(words.text).toContain('Not_A_Pod');
    expect(words.text).toContain('nothing was streamed');
  });

  test('a wrong shape is never dressed up as facts', () => {
    expect(decodeAppLogs({ logs: 'ran' })).toBeNull();
    expect(decodeAppLogs({ logs: 'refused', why: { why: 'nope' } })).toBeNull();
    expect(decodeAppLogs(null)).toBeNull();
  });
});
