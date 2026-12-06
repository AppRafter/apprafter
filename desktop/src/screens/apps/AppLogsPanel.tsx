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
import { type ReactNode, useId } from 'react';
import { Button } from '../../components/Button';
import { Eyebrow } from '../../components/Eyebrow';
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

/** The output: the store's own lines, each with its stream, as plain text — nothing is HTML. */
function Output({ lines, hasView }: { lines: readonly OpLine[]; hasView: boolean }): ReactNode {
  if (!hasView) return null;
  if (lines.length === 0) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
        No output has streamed yet.
      </p>
    );
  }
  return (
    <ul
      aria-label="Log output"
      style={{
        margin: 0,
        padding: 0,
        listStyle: 'none',
        display: 'grid',
        gap: 2,
        maxHeight: 320,
        overflow: 'auto',
      }}
    >
      {lines.map((line, index) => {
        const label = streamLabel(line);
        // Position + content: output is append-only within a run, and a re-attach replaces the
        // whole list from the replay — this key stays unique and re-mounts honestly then.
        const key = `${index}:${line.kind}:${line.text}`;
        return (
          <li
            key={key}
            data-stream={line.kind}
            style={{ display: 'flex', gap: 8, alignItems: 'baseline' }}
          >
            {label !== null && (
              <span
                style={{
                  color: 'var(--fg-faint)',
                  fontSize: 11,
                  minWidth: 48,
                  flexShrink: 0,
                }}
              >
                {label}
              </span>
            )}
            {/* Plaintext as text: React renders this as a text node — never markup. */}
            <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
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
  const podChoice = form.pod ?? '';
  const podId = useId();
  const wholeWords = workloadPick === null ? 'All workloads' : `All pods in ${workloadPick}`;
  // A pod that is in the form but not among the discovered names — a typed one, or a
  // once-listed name the last refresh dropped — stays the honest selection: it is echoed
  // back as its own option rather than silently falling back to "all" (WI-1166).
  const typedChoice = form.pod !== null && !pods.includes(form.pod);
  return (
    <section style={{ display: 'grid', gap: 10 }}>
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
        Read recent logs once, or choose Follow to see new lines as they arrive.
      </p>
      <div
        style={{
          display: 'grid',
          gap: 8,
          gridTemplateColumns: 'repeat(auto-fit, minmax(180px, 1fr))',
        }}
      >
        <div className="field">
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
          hint="Or type any pod name — used exactly as given, even when none were listed. The read refuses a name that cannot be a pod."
        />
        <TextField
          label="Tail"
          value={form.tail}
          onChange={(tail) => onForm({ ...form, tail })}
          hint="Lines from the end; empty or -1 means all, 0 keeps no historical lines."
        />
        <TextField
          label="Container"
          value={form.container}
          onChange={(container) => onForm({ ...form, container })}
          hint="Empty means the container the cluster picks."
        />
      </div>
      <p style={{ margin: 0, display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <Button disabled={!askOpen} onClick={() => onAsk(false)}>
          Read logs
        </Button>
        <Button disabled={!askOpen} onClick={() => onAsk(true)}>
          Follow
        </Button>
        {stopOpen && <Button onClick={onStop}>Stop</Button>}
      </p>
      <ScopeLine state={state} />
      {state.status === 'starting' && <StatePanel spin title="Starting the log read…" />}
      {state.status === 'running' && (
        <p style={{ margin: 0 }} role="status">
          {state.ask.follow
            ? 'Following — new lines appear as they are written. Press Stop to end it.'
            : 'Reading logs…'}
        </p>
      )}
      <Output lines={lines} hasView={hasView} />
      {state.status === 'ended' &&
        (() => {
          const words = appLogsOutcomeWords(state.end);
          return <StatePanel tone={words.tone} title={words.title} text={words.text} />;
        })()}
    </section>
  );
}
