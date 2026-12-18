// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Open section's refusal words (WI-1167): the two "no Service" answers must not read
// alike — a registration with no AppRafter workload (raw YAML, or not synced yet) cannot
// know its primary Service, while a known workload whose labels matched no Service gets
// the valid causes named (render pending, spec.expose omitted, selector override) — and
// the unhealthy refusal keeps the observed verdicts, never invented ones.
import { describe, expect, test } from 'bun:test';
import { decodeAppOpen, noOpenReadWords, syncHealthWords } from './appOpen';

describe('noOpenReadWords — the raw-YAML arm is the unknown-primary answer (WI-1167)', () => {
  test('no_workloads says the primary Service is unknown, and why', () => {
    const words = noOpenReadWords({ why: 'no_workloads' });
    expect(words.title).toBe('The primary Service is unknown');
    expect(words.text).toContain('raw');
    expect(words.text).toContain('primary');
    expect(words.text).toContain('no forward was started');
  });

  test('the unknown-primary answer never reads like the no-match answer', () => {
    const unknown = noOpenReadWords({ why: 'no_workloads' });
    const noMatch = noOpenReadWords({ why: 'no_service_match' });
    expect(unknown.title).not.toBe(noMatch.title);
    expect(unknown.text).not.toBe(noMatch.text);
  });
});

describe('noOpenReadWords — no match names the valid causes (WI-1167)', () => {
  test('no_service_match keeps its title and names all three causes', () => {
    const words = noOpenReadWords({ why: 'no_service_match' });
    expect(words.title).toBe('No Service to forward');
    expect(words.text).toContain('matched no Service');
    expect(words.text).toContain('has not rendered');
    expect(words.text).toContain('spec.expose');
    expect(words.text).toContain('overrides the labels');
    expect(words.tone).toBe('warn');
  });
});

describe('noOpenReadWords — the unhealthy refusal is unchanged (WI-1167 guard)', () => {
  test('it still reports the observed sync/health pair, absent one Unknown', () => {
    const words = noOpenReadWords({ why: 'unhealthy', sync: 'Synced', health: 'Progressing' });
    expect(words.title).toBe('This registration is not Healthy');
    expect(words.text).toContain('sync Synced, health Progressing');
    expect(words.tone).toBe('warn');
    const unknown = noOpenReadWords({ why: 'unhealthy', sync: null, health: null });
    expect(unknown.text).toContain(syncHealthWords(null, null));
  });
});

describe('decodeAppOpen — ServiceInfo accepts declared numeric ports', () => {
  test('resolved, forwarded, and ambiguous_service decode non-empty numeric port arrays', () => {
    const resolved = decodeAppOpen({
      open: 'resolved',
      resolution: {
        namespace: 'web-prod',
        service: { name: 'web-svc', ports: [8080, 8443] },
        workload: 'web',
        containerPort: 8080,
        sync: 'Synced',
        health: 'Healthy',
      },
    });
    expect(resolved).not.toBeNull();
    expect(resolved?.open).toBe('resolved');

    const forwarded = decodeAppOpen({
      open: 'forwarded',
      resolution: {
        namespace: 'web-prod',
        service: { name: 'web-svc', ports: [8080] },
        workload: 'web',
        containerPort: 8080,
        sync: 'Synced',
        health: 'Healthy',
      },
      localPort: 18080,
      end: {
        end: 'stopped',
        counts: { stdoutEvents: 1, stderrEvents: 0, stdoutBytes: 12, stderrBytes: 0 },
      },
    });
    expect(forwarded?.open).toBe('forwarded');

    const ambiguous = decodeAppOpen({
      open: 'refused',
      why: {
        why: 'ambiguous_service',
        candidates: [
          { name: 'svc-a', ports: [80] },
          { name: 'svc-b', ports: [443] },
        ],
      },
    });
    expect(ambiguous?.open).toBe('refused');

    const malformed = decodeAppOpen({
      open: 'refused',
      why: {
        why: 'ambiguous_service',
        candidates: [{ name: 'svc-a', ports: ['8080'] }],
      },
    });
    expect(malformed).toBeNull();
  });
});
