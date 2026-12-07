// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The application detail's Logs section (WI-1063): one pure panel the host wires — the ask's
// identity (the workload pick, the pod, the tail, the container), a finite Read and a Follow,
// and the Stop of the run the section owns. The output is the operations store's own lines,
// each said with its stream (stdout beside stderr), rendered as plain text; the end banner is
// the typed answer's own words (finished / empty / refused / cancelled / failed), never a
// reclassification. Every control is real: a disabled ask says its gate, and an idle section
// claims nothing.
//
// The pod choice (WI-1166) is offered two ways at once, both writing the one `form.pod`: the
// discovered names the status read listed, and a typed name — usable exactly when listing
// was denied or listed nothing, where a pick-list would offer nothing but "all". A typed or
// once-chosen pod is kept verbatim (echoed back in the select when it is not among the
// discovered names) and is never silently dropped back to "all": the read either streams
// that pod or refuses it by name — the native name check's own typed answer.
import { type ReactNode, useId, useState } from 'react';
import { Button } from '../../components/Button';
import { Eyebrow } from '../../components/Eyebrow';
import { SlidersHorizontalIcon, TerminalWindowIcon } from '../../components/icons';
import { StatePanel } from '../../components/StatePanel';
import { TextField } from '../../components/TextField';
import type { OpLine } from '../../ipc/operations';
import {
  type AppLogsForm,
  type AppLogsState,
  appLogsOutcomeWords,
  askWords,
  streamLabel,
} from '../../state/appLogs';

/** The host-owned wiring: the run's state, the store's own lines, and the section's gates. */
export interface AppLogsPanelWiring {
  readonly state: AppLogsState;
  /** The store's own view of the owned id's output; empty while none streamed. */
  readonly lines: readonly OpLine[];
  /** A view exists for the owned id (even a zero-line stream is one). */
  readonly hasView: boolean;
  readonly form: AppLogsForm;
  /** The form's one change path; the next ask carries exactly what the form then says. */
  readonly onForm: (next: AppLogsForm) => void;
  /** Read logs / Follow enabled: the tail parses, the section is shown and its scope alive. */
  readonly askOpen: boolean;
  /** Stop enabled: a run with an answered id is going. */
  readonly stopOpen: boolean;
  /** Ask with the form's identity (an explicit pod overrides the chosen one). */
  readonly onAsk: (follow: boolean, pod?: string) => void;
  readonly onStop: () => void;
}

export interface AppLogsPanelProps extends AppLogsPanelWiring {
  /** The pods the drill-in's read listed, in cluster order — the per-pod control's choices. */
  readonly pods: readonly string[];
  /** The detail's workload pick; null asks the registration's own resolution. */
  readonly workloadPick: string | null;
}

/** The run's identity line, from the ask the wire was given — never from the form. */
function ScopeLine({ state }: { state: AppLogsState }): ReactNode {
  if (state.status === 'idle') return null;
  return (
    <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
      {`Asking: ${askWords(state.ask)}`}
    </p>
  );
}

/** Heuristic severity highlight from stream kind or message prefix — styling only, text is unchanged. */
function lineLevel(line: OpLine): 'err' | 'warn' | 'info' | undefined {
  if (line.kind === 'stderr') return 'err';
  if (line.kind === 'warning') return 'warn';
  if (line.kind === 'notice') return 'info';
  const upper = line.text.slice(0, 64).toUpperCase();
  if (upper.includes('ERROR') || upper.includes('FATAL') || upper.includes('PANIC')) return 'err';
  if (upper.includes('WARN')) return 'warn';
  return undefined;
}

/** The output: dark terminal frame carrying the store's own lines as plain text — never HTML. */
function Output({ lines, hasView }: { lines: readonly OpLine[]; hasView: boolean }): ReactNode {
  if (!hasView) {
    return (
      <div className="log-viewer-empty">
        Select a pod (or keep All) and click Read logs or Follow to stream output.
      </div>
    );
  }
  if (lines.length === 0) {
    return <div className="log-viewer-empty">No output has streamed yet.</div>;
  }
  return (
    <ul aria-label="Log output" className="log-viewer-body">
      {lines.map((line, index) => {
        const label = streamLabel(line);
        const level = lineLevel(line);
        // Position + content: output is append-only within a run, and a re-attach replaces the
        // whole list from the replay — this key stays unique and re-mounts honestly then.
        const key = `${index}:${line.kind}:${line.text}`;
        return (
          <li key={key} className="log-line" data-stream={line.kind} data-level={level}>
            <span className="log-ts">{String(index + 1).padStart(3, '0')}</span>
            <span className="log-sev">{label ?? line.kind}</span>
            {/* Plaintext as text: React renders this as a text node — never markup. */}
            <pre className="log-msg" style={{ margin: 0, whiteSpace: 'pre-wrap' }}>
              {line.text}
            </pre>
          </li>
        );
      })}
    </ul>
  );
}

export function AppLogsPanel({
  state,
  lines,
  hasView,
  form,
  onForm,
  askOpen,
  stopOpen,
  onAsk,
  onStop,
  pods,
  workloadPick,
}: AppLogsPanelProps): ReactNode {
  const [optionsOpen, setOptionsOpen] = useState(false);
  const podChoice = form.pod ?? '';
  const podId = useId();
  const wholeWords = workloadPick === null ? 'All workloads' : `All pods in ${workloadPick}`;
  // A pod that is in the form but not among the discovered names — a typed one, or a
  // once-listed name the last refresh dropped — stays the honest selection: it is echoed
  // back as its own option rather than silently falling back to "all" (WI-1166).
  const typedChoice = form.pod !== null && !pods.includes(form.pod);
  // Keep options open automatically when listing yielded no pods or custom overrides are active.
  const showOptions =
    optionsOpen ||
    pods.length === 0 ||
    typedChoice ||
    form.tail.trim() !== '' ||
    form.container.trim() !== '';

  return (
    <section className="log-viewer" aria-label="Workload logs">
      <div className="log-viewer-head">
        <div className="log-viewer-chips">
          <TerminalWindowIcon style={{ color: 'var(--fg-muted)' }} aria-hidden="true" />
          <button
            type="button"
            className="log-chip"
            aria-pressed={form.pod === null}
            onClick={() => onForm({ ...form, pod: null })}
          >
            {wholeWords}
          </button>
          {pods.map((pod) => (
            <button
              key={pod}
              type="button"
              className="log-chip"
              aria-pressed={form.pod === pod}
              onClick={() => onForm({ ...form, pod: form.pod === pod ? null : pod })}
            >
              {pod}
            </button>
          ))}
        </div>
        <div className="log-viewer-controls">
          <Button size={26} disabled={!askOpen} onClick={() => onAsk(false)}>
            Read logs
          </Button>
          <Button size={26} variant="primary" disabled={!askOpen} onClick={() => onAsk(true)}>
            Follow
          </Button>
          {stopOpen && (
            <Button size={26} variant="danger" onClick={onStop}>
              Stop
            </Button>
          )}
          <Button
            size={26}
            variant="ghost"
            icon={SlidersHorizontalIcon}
            aria-expanded={showOptions}
            onClick={() => setOptionsOpen((open) => !open)}
          >
            Options
          </Button>
        </div>
      </div>

      {showOptions && (
        <div className="log-options-panel">
          <div className="field" style={{ minWidth: 180 }}>
            <Eyebrow as="label" htmlFor={podId}>
              Pod
            </Eyebrow>
            <div className="field-box">
              <select
                id={podId}
                className="input"
                data-mono
                value={podChoice}
                onChange={(event) => {
                  const name = event.target.value;
                  onForm({ ...form, pod: name === '' ? null : name });
                }}
              >
                <option value="">{wholeWords}</option>
                {typedChoice && <option value={podChoice}>{`${podChoice} (typed)`}</option>}
                {pods.map((pod) => (
                  <option key={pod} value={pod}>
                    {pod}
                  </option>
                ))}
              </select>
            </div>
          </div>
          <TextField
            label="Pod name"
            value={podChoice}
            onChange={(name) => onForm({ ...form, pod: name === '' ? null : name })}
            hint="Exact pod name override (kept verbatim even if unlisted)."
          />
          <TextField
            label="Tail"
            value={form.tail}
            onChange={(tail) => onForm({ ...form, tail })}
            hint="Lines (-1 = all, 0 = none)."
          />
          <TextField
            label="Container"
            value={form.container}
            onChange={(container) => onForm({ ...form, container })}
            hint="Optional container name."
          />
        </div>
      )}

      <Output lines={lines} hasView={hasView} />

      {state.status !== 'idle' && (
        <div className="log-viewer-foot">
          <ScopeLine state={state} />
          {state.status === 'starting' && <StatePanel spin title="Starting the log read…" />}
          {state.status === 'running' && (
            <p style={{ margin: 0 }} role="status">
              {state.ask.follow
                ? 'Following — new lines appear as they are written. Press Stop to end it.'
                : 'Reading logs…'}
            </p>
          )}
          {state.status === 'ended' &&
            (() => {
              const words = appLogsOutcomeWords(state.end);
              return <StatePanel tone={words.tone} title={words.title} text={words.text} />;
            })()}
        </div>
      )}
    </section>
  );
}
