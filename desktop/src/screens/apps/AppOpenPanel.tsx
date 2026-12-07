// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The application detail's Open section (WI-1068): one pure panel the host wires — the ask's
// identity (the workload pick, the two optional port overrides, the browser-on-ready
// choice), a run over the canonical operations store, and the Stop of the forward the
// section owns. The ONE readiness fact is the store's typed `ready` (OpenReady): the panel
// builds the one canonical `http://localhost:<the bound port>` from it and renders it as a
// selectable, copyable read-only field — never as a link, never opened from this page; the
// browser, when chosen, is opened natively by the app itself. The address disappears the
// moment Stop is pressed (the hook's own flag), a terminal clears it, and no leave shows
// another selection's forward. Every end is the typed answer's own words (refused arms,
// forward ends, cancelled, failed), the unhealthy refusal shows the observed sync/health
// and offers Continue for this same selection, and nothing is dressed up as data.
import { type ReactNode, useId } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { Eyebrow } from '../../components/Eyebrow';
import { StatePanel } from '../../components/StatePanel';
import { TextField } from '../../components/TextField';
import type { OpenReady } from '../../ipc/generated/OpenReady';
import type { OpLine } from '../../ipc/operations';
import { type AppOpenState, appOpenOutcomeWords, askWords } from '../../state/appOpen';

/** The host-owned wiring: the run's state, the store's own view, and the section's gates. */
export interface AppOpenPanelWiring {
  readonly state: AppOpenState;
  /** The store's own view of the owned id's output; empty while none streamed. */
  readonly lines: readonly OpLine[];
  /** A view exists for the owned id (even a zero-line run is one). */
  readonly hasView: boolean;
  readonly form: AppOpenFormLike;
  /** The form's one change path; the next ask carries exactly what the form then says. */
  readonly onForm: (next: AppOpenFormLike) => void;
  /** Ask enabled: both port texts parse (blank or 1..65535) and the section is alive. */
  readonly askOpen: boolean;
  /** Stop enabled: a run with or without its answered id is going. */
  readonly stopOpen: boolean;
  /** True from the Stop press until the terminal: the address is already gone. */
  readonly stopping: boolean;
  /**
   * The typed readiness fact of THIS run, or null while there is none: the panel renders
   * the address only from it, and only while it stands.
   */
  readonly ready: OpenReady | null;
  /** The one canonical address the ready fact builds; null hides it, wherever it showed. */
  readonly readyUrl: string | null;
  /** Ask with (or without) the browser-on-ready choice; the selection is the section's. */
  readonly onAsk: (openBrowser: boolean) => void;
  readonly onStop: () => void;
  /** Present only while the shown end is the typed unhealthy refusal of this selection. */
  readonly onContinue: (() => void) | null;
}

/** The form as the panel sees it: the two optional port texts, as typed. */
export interface AppOpenFormLike {
  readonly containerPort: string;
  readonly localPort: string;
}

/** The run's identity line, from the ask the wire was given — never from the form. */
function ScopeLine({ state }: { state: AppOpenState }): ReactNode {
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
  if (lines.length === 0) return null;
  return (
    <ul
      aria-label="Forward output"
      style={{
        margin: 0,
        padding: 0,
        listStyle: 'none',
        display: 'grid',
        gap: 2,
        maxHeight: 200,
        overflow: 'auto',
      }}
    >
      {lines.map((line, index) => {
        const label =
          line.kind === 'stdout' ||
          line.kind === 'stderr' ||
          line.kind === 'warning' ||
          line.kind === 'notice'
            ? line.kind
            : null;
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

/** The ready forward: the Service it hangs off and the one canonical, selectable address. */
function Ready({ ready, address }: { ready: OpenReady; address: string }): ReactNode {
  const addressId = useId();
  return (
    <fieldset
      aria-label="Ready forward"
      style={{
        display: 'grid',
        gap: 8,
        margin: 0,
        minWidth: 0,
        padding: 12,
        borderRadius: 8,
        border: '1px solid var(--border)',
      }}
    >
      <p role="status" style={{ margin: 0 }}>
        {`Forwarding svc/${ready.service} in namespace ${ready.namespace} (workload ${ready.workload}, service port ${ready.containerPort}) to your machine.`}
      </p>
      <div className="field">
        <Eyebrow as="label" htmlFor={addressId}>
          Ready address
        </Eyebrow>
        <div className="field-box">
          <input
            id={addressId}
            className="input"
            data-mono
            readOnly
            value={address}
            aria-describedby={`${addressId}-hint`}
            onFocus={(event) => event.currentTarget.select()}
          />
        </div>
        <div className="field-hint" id={`${addressId}-hint`}>
          Select and copy this address; it is served only while the forward runs.
        </div>
      </div>
    </fieldset>
  );
}

/** Persistent strip below the detail summary grid whenever a port-forward is active,
 *  starting, stopping, or hit an unhealthy refusal that allows Continue anyway. Uses the
 *  exact same read-only selectable Ready address input contract (never a link). */
export function ActiveForwardStrip({
  open,
  onDetails,
}: {
  readonly open: AppOpenPanelWiring;
  readonly onDetails?: () => void;
}): ReactNode {
  const { state, stopOpen, stopping, ready, readyUrl, onStop, onContinue } = open;
  if (!stopping && ready !== null) {
    return (
      <fieldset className="forward-strip" aria-label="Ready forward" style={{ margin: 0 }}>
        <div className="forward-strip-main">
          <span className="forward-strip-meta">
            {`Forwarding svc/${ready.service}:${ready.containerPort} (${ready.namespace}/${ready.workload})`}
          </span>
          <input
            className="input forward-strip-url"
            data-mono
            readOnly
            aria-label="Ready address"
            value={readyUrl ?? ''}
            onFocus={(event) => event.currentTarget.select()}
          />
        </div>
        <div className="forward-strip-actions">
          {onDetails !== undefined && (
            <Button size={26} variant="ghost" onClick={onDetails}>
              Details…
            </Button>
          )}
          {stopOpen && (
            <Button size={26} variant="danger" onClick={onStop}>
              Stop
            </Button>
          )}
        </div>
      </fieldset>
    );
  }
  if (stopping || state.status === 'starting' || state.status === 'running') {
    return (
      <div className="forward-strip" role="status">
        <div className="forward-strip-main">
          <span className="forward-strip-meta">
            {stopping
              ? 'Stopping forward — no address served.'
              : state.status === 'starting'
                ? 'Starting port-forward…'
                : 'Starting forward — no address served yet.'}
          </span>
        </div>
        <div className="forward-strip-actions">
          {onDetails !== undefined && (
            <Button size={26} variant="ghost" onClick={onDetails}>
              Details…
            </Button>
          )}
          {stopOpen && (
            <Button size={26} variant="danger" onClick={onStop}>
              Stop
            </Button>
          )}
        </div>
      </div>
    );
  }
  if (state.status === 'ended' && onContinue !== null) {
    const words = appOpenOutcomeWords(state.end);
    return (
      <AlertCallout
        tone="warn"
        title={words.title}
        actions={
          <>
            {onDetails !== undefined && (
              <Button size={26} variant="ghost" onClick={onDetails}>
                Details…
              </Button>
            )}
            <Button size={26} onClick={onContinue}>
              Continue anyway
            </Button>
          </>
        }
      >
        <p>{words.text}</p>
      </AlertCallout>
    );
  }
  return null;
}

export function AppOpenPanel({
  state,
  lines,
  hasView,
  form,
  onForm,
  askOpen,
  stopOpen,
  stopping,
  ready,
  readyUrl,
  onAsk,
  onStop,
  onContinue,
}: AppOpenPanelWiring): ReactNode {
  return (
    <section style={{ display: 'grid', gap: 12 }}>
      <div
        style={{
          display: 'grid',
          gap: 10,
          gridTemplateColumns: 'repeat(auto-fit, minmax(180px, 1fr))',
        }}
      >
        <TextField
          label="Service port"
          value={form.containerPort}
          onChange={(containerPort) => onForm({ ...form, containerPort })}
          hint="Empty means the Service's first declared port."
        />
        <TextField
          label="Local port"
          value={form.localPort}
          onChange={(localPort) => onForm({ ...form, localPort })}
          hint="Empty means the command's own default and free-port probe."
        />
      </div>
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <Button variant="primary" size={28} disabled={!askOpen} onClick={() => onAsk(true)}>
          Open browser when ready
        </Button>
        <Button size={28} disabled={!askOpen} onClick={() => onAsk(false)}>
          Forward only
        </Button>
        {stopOpen && (
          <Button variant="danger" size={28} onClick={onStop}>
            Stop
          </Button>
        )}
      </div>
      <ScopeLine state={state} />
      {state.status === 'starting' && !stopping && (
        <StatePanel spin title="Starting the forward…" />
      )}
      {stopping && (
        <p style={{ margin: 0 }} role="status">
          Stopping — the address, if one was served, is no longer served.
        </p>
      )}
      {!stopping && ready !== null && <Ready ready={ready} address={readyUrl ?? ''} />}
      {!stopping && state.status === 'running' && ready === null && (
        <p style={{ margin: 0 }} role="status">
          The forward is starting — no address is served yet.
        </p>
      )}
      <Output lines={lines} hasView={hasView} />
      {state.status === 'ended' &&
        (() => {
          const words = appOpenOutcomeWords(state.end);
          const cont = onContinue;
          return (
            <>
              <StatePanel tone={words.tone} title={words.title} text={words.text} />
              {cont !== null && (
                <p
                  style={{
                    margin: 0,
                    display: 'flex',
                    gap: 10,
                    alignItems: 'center',
                    flexWrap: 'wrap',
                  }}
                >
                  <Button onClick={cont}>Continue anyway</Button>
                  <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
                    Re-asks this same selection with exactly the facts shown; the cluster's own
                    fresh read has the final say.
                  </span>
                </p>
              )}
            </>
          );
        })()}
    </section>
  );
}
