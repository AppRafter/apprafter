// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The standalone Validate panel (WI-1132): the D.6 Validate door's one local read mounted
// as a panel of its own — no target, no workload pick, no healthy cluster, no registration
// or generation write anywhere. The selection is EXPLICIT — the exact folder or `.cue`
// file typed here — and the ask is user-triggered: nothing is read until Validate is
// pressed, never on every keystroke. The typed verdict moves whole into the panel: the
// exact files/scope evaluated, the bundle's workload roster (a roster of zero is VALID —
// never dressed up as a missing manifest), or the vet/export findings verbatim as
// selectable text with the line breaks preserved. The ends that are not verdicts — a
// missing cue (its own outcome, with the install route where the host wired one), a
// selection that could not be read, a cancelled run, a refused read — each answer in
// their own words.
//
// Every ask is OWNED (port.ts): an owner ReadId, cancelled through `read_cancel` exactly
// once. Editing the path or closing the panel retires the old read, and an answer is
// applied only while its ask is still the panel's current one — a late answer can never
// replace a newer selection, and a retired ask's verdict is dropped whole. The panel
// makes no other call: no list, no status, no cluster traffic, and nothing written
// outside Rust's own scratch.
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import type { SortState } from '../../../components/DataTable';
import { type DataColumn, DataTable } from '../../../components/DataTable';
import { ErrorPanel } from '../../../components/ErrorPanel';
import { Modal } from '../../../components/Modal';
import { TextField } from '../../../components/TextField';
import { uiErrorOf } from '../../../ipc/api';
import type { ErrorAction } from '../../../ipc/errors';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { SelectedValidation } from '../../../ipc/generated/SelectedValidation';
import type { UiError } from '../../../ipc/generated/UiError';
import type { ValidationWorkload } from '../../../ipc/generated/ValidationWorkload';
import { useScope } from '../../../state/scope';
import { type ValidateAsk, type ValidateWires, validateAskOf } from './port';
import {
  cancelledLine,
  EMPTY_ROSTER_LINE,
  environmentsCell,
  MISSING_CUE_HEADLINE,
  missingLine,
  rosterFact,
  scopeLine,
  UNREADABLE_LINES,
  unreadableHeadline,
  validHeadline,
} from './words';

export interface ValidateManifestFlowProps {
  /** The owner's real validate port (port.ts) — the one capability this panel has. */
  readonly wires: ValidateWires;
  /**
   * The host's toolchain route (the app's own ToolchainPanel overlay): shown once, on the
   * missing-cue outcome, as the install hint. Absent, the outcome says cue is missing and
   * advertises no route it cannot make.
   */
  readonly onInstallHint?: (() => void) | undefined;
  readonly onClose: () => void;
}

/** What the panel shows under the path field: a verdict, or the end that was not one. */
type Verdict =
  | { readonly kind: 'answered'; readonly path: string; readonly validation: SelectedValidation }
  | { readonly kind: 'cancelled'; readonly path: string }
  | {
      /** The typed missing-tool exception: the read refused with `cue_not_found`, whose
       * `help` is the real install line and is carried whole, verbatim. */
      readonly kind: 'no-cue';
      readonly path: string;
      readonly error: UiError;
    }
  | { readonly kind: 'refused'; readonly path: string; readonly message: string };

/** The roster, verbatim from the answer — the shared roster rows the CLI's success lists. */
const ROSTER_COLUMNS: readonly DataColumn<ValidationWorkload>[] = [
  { id: 'key', header: 'Key', cell: (row) => rosterFact(row.key) },
  { id: 'name', header: 'Name', cell: (row) => rosterFact(row.name) },
  { id: 'namespace', header: 'Namespace', cell: (row) => rosterFact(row.namespace) },
  {
    id: 'environment',
    header: 'Environment',
    cell: (row) => (row.environment === '' ? '(base)' : row.environment),
  },
  { id: 'environments', header: 'Environments', cell: (row) => environmentsCell(row.environments) },
];

/** No roster column invents an order of its own: the answer's order stands. */
const ANSWER_ORDER: SortState = { column: 'key', direction: 'ascending' };

export function ValidateManifestFlow({
  wires,
  onInstallHint,
  onClose,
}: ValidateManifestFlowProps): ReactNode {
  const scope = useScope();
  const alive = useRef(false);
  const ask = useRef<ValidateAsk | null>(null);
  const [path, setPath] = useState('');
  const [reading, setReading] = useState<string | null>(null);
  const [verdict, setVerdict] = useState<Verdict | null>(null);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      // The mount's last act: the ask it owned is cancelled — the port gives the native
      // read's id up through the owner's read_cancel, exactly once.
      ask.current?.cancel();
      ask.current = null;
    };
  }, []);
  // The overlay's scope going (a lock, the panel's view ending) retires the ask the same
  // way; nothing of a retired ask can land afterwards.
  useEffect(
    () =>
      scope.onGone(() => {
        ask.current?.cancel();
        ask.current = null;
      }),
    [scope],
  );

  /** Gives the current ask up (once) and forgets it, so no late answer of it can land. */
  const retireAsk = (): void => {
    const live = ask.current;
    ask.current = null;
    live?.cancel();
  };

  const onPathChange = (value: string): void => {
    setPath(value);
    // Editing the selection retires the read about the old one and clears what it
    // answered — the shown verdict named the old path, and a late answer of the retired
    // ask can never replace the newer selection.
    if (ask.current !== null || verdict !== null || reading !== null) {
      retireAsk();
      setReading(null);
      setVerdict(null);
    }
  };

  const onValidate = (): void => {
    const selection = path.trim();
    if (selection === '' || scope.gone() || !alive.current) return;
    retireAsk();
    setVerdict(null);
    setReading(selection);
    const started = validateAskOf(wires)(selection);
    ask.current = started;
    void started.answer.then(
      (validation) => {
        // ONLY a current, owned ask lands: a superseded ask's late answer is dropped
        // whole (its retirement already cancelled the native read), and an unmounted
        // panel or an ended scope claims nothing.
        if (ask.current !== started || !alive.current || scope.gone()) return;
        ask.current = null;
        setReading(null);
        setVerdict({ kind: 'answered', path: selection, validation });
      },
      (reason: unknown) => {
        if (ask.current !== started || !alive.current || scope.gone()) return;
        ask.current = null;
        setReading(null);
        const error = uiErrorOf(reason);
        setVerdict(
          error.code === CORE_ERROR_CODES.OP_CANCELLED
            ? { kind: 'cancelled', path: selection }
            : error.code === CORE_ERROR_CODES.ENV_CUE_NOT_FOUND
              ? // The typed missing-tool exception: carried whole, its `help` is the
                // real install line and is never cut.
                { kind: 'no-cue', path: selection, error }
              : { kind: 'refused', path: selection, message: error.message },
        );
      },
    );
  };

  /** The reader's own stop: the read is cancelled, and the cancelled end is a verdict. */
  const onCancelRead = (): void => {
    ask.current?.cancel();
  };

  const busy = reading !== null;
  return (
    <Modal
      title="Validate manifest"
      sub="A local read of the folder or .cue file you choose — no target, no cluster, nothing written."
      width={640}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Close</Button>
          {busy ? (
            <Button onClick={onCancelRead}>Cancel validation</Button>
          ) : (
            <Button variant="primary" onClick={onValidate} disabled={path.trim() === ''}>
              Validate
            </Button>
          )}
        </>
      }
    >
      <TextField
        label="Project, package folder, or .cue file"
        value={path}
        placeholder="/home/me/src/acme/app"
        hint="An absolute path on this machine. Nothing is read until you press Validate."
        onChange={onPathChange}
      />
      {reading !== null && (
        <p className="wizard-notice" role="status">
          {`Validating ${reading}…`}
        </p>
      )}
      {verdict !== null && <VerdictPanel verdict={verdict} onInstallHint={onInstallHint} />}
    </Modal>
  );
}

/** One answered ask, whole: the verdict arm in its own words, beside its scope facts. */
function VerdictPanel({
  verdict,
  onInstallHint,
}: {
  verdict: Verdict;
  onInstallHint: (() => void) | undefined;
}): ReactNode {
  if (verdict.kind === 'cancelled') {
    return (
      <>
        <h3 className="modal-sub" role="status">
          Cancelled
        </h3>
        <p className="field-hint" role="note">
          {cancelledLine(verdict.path)}
        </p>
      </>
    );
  }
  if (verdict.kind === 'refused') {
    return (
      <>
        <h3 className="modal-sub" role="alert">
          The validation could not run
        </h3>
        <p className="wizard-notice" role="alert">
          {verdict.message}
        </p>
      </>
    );
  }
  if (verdict.kind === 'no-cue') {
    // The typed missing-tool exception, in the wire's own words: the message, the code,
    // and the real install `help` verbatim — with the host's toolchain route where one
    // was wired (the error's own action mapping: `cue_not_found` leads to the toolchain).
    return (
      <>
        <h3 className="modal-sub">{MISSING_CUE_HEADLINE}</h3>
        <ErrorPanel
          error={verdict.error}
          {...(onInstallHint !== undefined && {
            onAction: (action: ErrorAction) => {
              if (action.kind === 'toolchain') onInstallHint();
            },
          })}
        />
      </>
    );
  }
  const { validation } = verdict;
  if (validation.kind === 'valid') {
    const roster = validation.roster;
    return (
      <>
        <h3 className="modal-sub" role="status">
          {validHeadline(roster.length)}
        </h3>
        <p className="field-hint" role="status">
          {scopeLine(validation.scope)}
        </p>
        {roster.length === 0 ? (
          <p className="field-hint" role="note">
            {EMPTY_ROSTER_LINE}
          </p>
        ) : (
          <DataTable<ValidationWorkload>
            label="Workloads"
            columns={ROSTER_COLUMNS}
            rows={roster}
            rowKey={(row) => `${row.key}\n${row.name}\n${row.namespace}`}
            sort={ANSWER_ORDER}
            onSort={() => undefined}
            empty="No workloads."
          />
        )}
      </>
    );
  }
  if (validation.kind === 'invalid') {
    return (
      <>
        <h3 className="modal-sub" role="alert">
          Not valid — {validation.findings.length}{' '}
          {validation.findings.length === 1 ? 'finding' : 'findings'}
        </h3>
        <p className="field-hint" role="status">
          {scopeLine(validation.scope)}
        </p>
        {/* The tool's exact findings, selectable, line breaks preserved. */}
        <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
          {validation.findings.join('\n')}
        </pre>
      </>
    );
  }
  if (validation.kind === 'missing') {
    return (
      <>
        <h3 className="modal-sub" role="status">
          Nothing manifest-like here
        </h3>
        <p className="field-hint" role="note">
          {missingLine(verdict.path)}
        </p>
      </>
    );
  }
  const why = validation.why;
  return (
    <>
      <h3 className="modal-sub" role="alert">
        {unreadableHeadline(why)}
      </h3>
      <p className="field-hint" role="note">
        {UNREADABLE_LINES[why]}
      </p>
      {why === 'cue_unavailable' && onInstallHint !== undefined && (
        <Button size={26} variant="ghost" onClick={onInstallHint}>
          Install cue…
        </Button>
      )}
    </>
  );
}
