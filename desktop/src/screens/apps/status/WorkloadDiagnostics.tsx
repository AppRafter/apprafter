// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The selected workload's own diagnostics (WI-1159): the typed facts behind what
// `apprafter app status` renders for the drill-in's CR, projected by the core once
// (`apps::diagnostics`) and worded here. Every value shown is what the workload CR
// itself records — the not-Ready reason and its message, the live problem ledger (the
// 24h horizon already applied at the read), the VPA sizing recommendation, the public
// URLs the CR's own `expose` yields, and the probes the pod actually gets (the
// renderer's defaults resolved, `(default)`/`(derived)` labelled) — rendered as plain
// React text nodes under the screen's standing display policy: never a link, never
// fetched, absent facts read as unavailable, never invented. The clock is the page's
// `now` prop (the host's), the same one the list ages against; a fact carries no age.
//
// Old answers stay honest: a read recorded before these facts existed carries no
// `diagnostics` at all — that is unavailable, and is said as such, never read as
// healthy. The pod-side half (each pod's own start stamp aged into an age, and the
// env-config freshness the composed read answered against the CR's `changedAt`) rides
// the pods table on the screen; the freshness words and the rotation note live here.
import type { ReactNode } from 'react';
import { Card } from '../../../components/Card';
import type { CrDiagnostics } from '../../../ipc/generated/CrDiagnostics';
import type { HeldReconcile } from '../../../ipc/generated/HeldReconcile';
import type { LedgerProblem } from '../../../ipc/generated/LedgerProblem';
import type { PodFact } from '../../../ipc/generated/PodFact';
import type { ProbeFact } from '../../../ipc/generated/ProbeFact';

/** How recent a problem must be to read as happening NOW rather than as a timestamp —
 *  the CLI's `PROBLEM_LIVE_SECS`: it must exceed the operator's refresh floor, or a
 *  live failure would spend most of every window reading as stale. */
const PROBLEM_LIVE_SECS = 20 * 60;

/** Kubernetes' universal failure threshold — the value for which the budget words stay
 *  silent, because it is what a reader already assumes (the core's
 *  `PROBE_DEFAULT_FAILURE_THRESHOLD`; the typed fact carries the resolved number). */
const DEFAULT_FAILURE_THRESHOLD = 3;

/** Seconds from an RFC 3339 stamp to the page's clock, or null when it will not parse —
 *  truncated toward zero, the resolution the stamps carry. */
const ageSecs = (stamp: string, nowMs: number): number | null => {
  const t = Date.parse(stamp);
  return Number.isNaN(t) ? null : Math.trunc((nowMs - t) / 1000);
};

/** A probe's failure budget as a compact exact duration: `30s`, `5m`, `1m30s`, `2h`.
 *  Exact, never rounded — this number is a budget someone is about to compare against
 *  their own application's boot time, so `1m30s` has to mean ninety seconds. The CLI's
 *  `humanize_seconds`, word for word. */
export const humanizeSeconds = (total: number): string => {
  if (total <= 0) return `${total}s`;
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  let out = '';
  if (h > 0) out += `${h}h`;
  if (m > 0) out += `${m}m`;
  // Seconds are dropped only when a larger unit already carried the whole value —
  // `300` is `5m`, not `5m0s`.
  if (s > 0 || out === '') out += `${s}s`;
  return out;
};

/** Format a duration from a stamp to the page's clock using kubectl-style shorthand:
 *  `s` under a minute, `m` under an hour, `<h>h<m>m` under a day, `<d>d<h>h` beyond.
 *  Returns the original timestamp string when parsing fails — defensive against shape
 *  drift, exactly the core's `format_pod_age`; a negative age clamps to `0s`. */
export const formatPodAge = (timestamp: string, nowMs: number): string => {
  const secs = ageSecs(timestamp, nowMs);
  if (secs === null) return timestamp;
  const s = Math.max(0, secs);
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) {
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    return m === 0 ? `${h}h` : `${h}h${m}m`;
  }
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  return h === 0 ? `${d}d` : `${d}d${h}h`;
};

/** `now` while the entry is fresh enough that the operator would have refreshed it,
 *  else `<age> ago` — `app status`'s words and the roll-up's. */
export const problemWhen = (p: LedgerProblem, nowMs: number): string => {
  const age = ageSecs(p.lastSeen, nowMs);
  return age !== null && age > PROBLEM_LIVE_SECS ? `${formatPodAge(p.lastSeen, nowMs)} ago` : 'now';
};

/** `, 7x` for a repeated failure, empty for a single sighting. */
const problemTimes = (p: LedgerProblem): string => (p.count > 1 ? `, ${p.count}x` : '');

/** One probe's words, the CLI segment for word: `liveness http /healthz:8080 every 10s`,
 *  the failure budget named only when it is NOT Kubernetes' universal 3 (a derived
 *  startup is `5s × 60` — five minutes to boot — and printing only the period once read
 *  as five SECONDS of startup budget), and the two labels for probes that appear in no
 *  manifest: `(default)` for the TCP readiness an exposed workload gets when it declares
 *  none, `(derived)` for the startup a declared liveness produces. A disabled probe is
 *  said, never silently dropped. */
export const probeWords = (p: ProbeFact): string => {
  if (p.disabled) return `${p.name} disabled`;
  if (p.port === null || p.periodSeconds === null || p.failureThreshold === null) {
    // The core omits an enabled probe whose port cannot resolve; a null here is shape
    // drift, and an empty segment renders nothing rather than a target the pod does
    // not have.
    return '';
  }
  const target = p.httpPath !== null ? `http ${p.httpPath}:${p.port}` : `tcp :${p.port}`;
  const budget =
    p.failureThreshold === DEFAULT_FAILURE_THRESHOLD
      ? ''
      : `, up to ${humanizeSeconds(p.periodSeconds * p.failureThreshold)}`;
  const suffix = p.platformDefault ? ' (default)' : p.derived ? ' (derived)' : '';
  return `${p.name} ${target} every ${p.periodSeconds}s${budget}${suffix}`;
};

/** The hold's words: the reason heading the operator's own explanation, the per-ref
 *  "; " joins split back out one per line — unreadable at three refs as one line, the
 *  same split the CLI makes. Empty never renders (the caller filters). */
export const notReadyWords = (held: HeldReconcile): ReactNode[] => {
  const parts = held.message.split('; ').filter((p) => p !== '');
  const lead = `Not ready — ${held.reason}:`;
  return parts.length <= 1 ? [`${lead} ${held.message}`] : [lead, ...parts.map((p) => p)];
};

/** The VPA sizing recommendation, the CLI line's values: each entry
 *  `limits.memory: 512Mi`, the uncapped value named only when it differs — a
 *  `ResourcePolicy.maxAllowed` cap in effect, and the hint names the resource to
 *  raise — then the updater's not-applied reason. */
export const recommendationWords = (d: CrDiagnostics): string => {
  const fact = d.recommendation;
  if (fact === null || fact.entries.length === 0) return '';
  const parts = fact.entries.map((entry) => {
    let part = `${entry.displayKey}: ${entry.target}`;
    if (entry.uncapped !== null) {
      part += ` · uncapped ${entry.uncapped} — raise \`resources.${entry.displayKey}\``;
    }
    return part;
  });
  let words = `VPA reco: ${parts.join(', ')}`;
  if (fact.notApplied !== null) words += ` · not applied — ${fact.notApplied}`;
  return words;
};

/** A pod row's age cell: the kubelet's own start stamp aged by the page's clock, `?`
 *  when the pod carries none or the stamp will not parse — unknown, never a made-up 0
 *  and never the raw stamp echoed back (the fallback echo is the CLI's own terminal
 *  convention; a cell on the Desktop says `?` instead). Old recorded answers may carry
 *  no stamp field at all (`undefined` on the wire despite the type): unknown all the
 *  same. */
export const podAgeCell = (pod: PodFact, nowMs: number): string =>
  pod.startedAt == null || Number.isNaN(Date.parse(pod.startedAt))
    ? '?'
    : formatPodAge(pod.startedAt, nowMs);

/** The three freshness states as distinct words, independently rendered (WI-1159):
 *  `old config` — the pod predates the last secret rotation and is serving the
 *  previous values; `current` — both stamps resolved and it does not predate;
 *  `unknown` — either stamp is missing or unparseable, the conservative answer that
 *  never reads as stale. An old recorded answer carries no field: unknown. */
export const freshnessWords = (pod: PodFact): string => {
  switch (pod.configFreshness) {
    case 'old':
      return 'old config';
    case 'current':
      return 'current';
    // `undefined` is an old recorded answer whose bytes predate the field; `null` is
    // the bare pods-only read's shape. Both are the unknown — never read as current.
    case 'unknown':
    case undefined:
    case null:
      return 'unknown';
    default: {
      // Exhaustive over the generated union: a new state fails to compile, never
      // quietly renders as a known one.
      const rest: never = pod.configFreshness;
      return rest;
    }
  }
};

/** The rotation note under the pods table, said only when at least one pod IS old —
 *  the mechanism, not a command: an environment variable sourced from a Secret is
 *  resolved once at pod start and never re-read, so a pod started before the change
 *  serves the previous values until it is replaced. Yellow-worded, not an outage: the
 *  pod is healthy and serving — the PREVIOUS values. */
export const StaleConfigNote = ({ pods }: { pods: readonly PodFact[] }): ReactNode => {
  if (!pods.some((p) => p.configFreshness === 'old')) return null;
  return (
    <p style={{ margin: 0, color: 'var(--warn)', fontSize: 12 }} role="note">
      Some pods started before this application's secrets last changed, so they are still serving
      the previous values. An environment variable from a secret is resolved once at pod start and
      never re-read; restarting the workload replaces them once the rotation is complete.
    </p>
  );
};

/** One rendered diagnostic line, plus whether the caller paints it as a warning — the
 *  CLI's `RenderedLine`, so the words stay plain data and the tone stays presentation. */
function DiagnosticLine({ text, warn }: { text: string; warn: boolean }): ReactNode {
  if (text === '') return null;
  return (
    <p className="app-wrap-text" style={warn ? { color: 'var(--warn)' } : undefined} role="note">
      {text}
    </p>
  );
}

/** The selected workload's diagnostics block (WI-1159), on the ordinary status screen.
 *  The order is the CLI's message: the hold names the failure first, its explanation
 *  sits directly underneath, the ledger's live problems follow, the sizing
 *  recommendation comes last of the advisories (a failing reconcile changes what a
 *  sizing advisory means), and the identity facts — the public URLs and the effective
 *  probes — stand apart from them. Every line is independently omitted when its field
 *  is absent, so a healthy application renders nothing at all. */
export function WorkloadDiagnostics({
  diagnostics,
  now,
}: {
  diagnostics: CrDiagnostics | null | undefined;
  now: number;
}): ReactNode {
  // An old recorded answer carries no diagnostics field: unavailable, and said as
  // such — never read as healthy, never read as a refusal.
  if (diagnostics === undefined || diagnostics === null) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        The read carried no diagnostics for this workload, so its CR status details are unavailable.
      </p>
    );
  }
  const held = diagnostics.notReady;
  const reco = recommendationWords(diagnostics);
  const probes = diagnostics.probes.map(probeWords).filter((words) => words !== '');
  const hasAnything =
    (held !== null && held.message !== '') ||
    diagnostics.problems.length > 0 ||
    reco !== '' ||
    diagnostics.publicUrls.length > 0 ||
    probes.length > 0;
  if (!hasAnything) return null;
  return (
    <Card title="Diagnostics">
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6, minWidth: 0 }}>
        {held !== null &&
          held.message !== '' &&
          notReadyWords(held).map((line) => (
            <p
              key={`not-ready:${line}`}
              className="app-wrap-text"
              style={{ color: 'var(--warn)' }}
              role="note"
            >
              {line}
            </p>
          ))}
        {diagnostics.problems.map((p) => (
          <DiagnosticLine
            key={`problem:${p.reason}:${p.lastSeen}`}
            warn
            text={`problem: ${p.reason} (${problemWhen(p, now)}${problemTimes(p)}): ${p.message}`}
          />
        ))}
        <DiagnosticLine text={reco} warn={false} />
        {diagnostics.publicUrls.length > 0 && (
          // Plain text, the standing display policy: the URL is derived from the CR's own
          // hostname fact and is never a link and never fetched.
          <DiagnosticLine text={`Public URL: ${diagnostics.publicUrls.join(', ')}`} warn={false} />
        )}
        {probes.length > 0 && <DiagnosticLine text={`Probes: ${probes.join(', ')}`} warn={false} />}
      </div>
    </Card>
  );
}
