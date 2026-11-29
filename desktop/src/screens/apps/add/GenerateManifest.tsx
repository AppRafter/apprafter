// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add wizard's LOCAL Generate (WI-1091): the real native generator's modal, opened by
// the wizard's one Generate press on a genuinely `missing` manifest verdict — with the
// exact selected folder and the ONE-USE reinspection callback bound to that selection
// (WI-1092). The choices are real, closed and shared: `add_scaffold_suggest` answers the
// folder's own detection beside every registry preset and the closed `--needs` set (one
// answer, so the choices and the detection cannot drift apart), and a genuine strong
// detection (high confidence, the marker named) is the preselect — a weak or fallback
// detection never chooses for the operator. The Review press prepares and HOLDS the plan
// (`add_scaffold_prepare`): `ready` shows the reviewed facts — the exact destination, the
// EXACT bytes, the reviewed `.gitignore` effect — beside the generic PlanConfirm, whose one
// confirm runs the held id ONCE through the existing manager (startPlan, heldPlans on this
// overlay's scope: a lock, a closed tab or a dismissed confirm discards it in Rust, and no
// byte is ever written). The run's typed result is decoded VALIDATED: `done` names the
// verified file, the truthful partial `written_but_unverified` names the file that now
// exists and is never dressed up as a success, `refused` says its typed why with nothing
// touched — and a result that is none of these is never claimed either way. On done or
// partial the reinspection callback is asked ONCE for a fresh read of the same folder and
// remote — the form's own port, the same generations, manual edits preserved — and the
// result panel names the files that remain, even once the operator closes everything
// without registering: no register, no commit, no push rides Generate.
//
// Late and stale answers land nowhere: every ask is OWNED (an owner ReadId, cancelled
// through `read_cancel` exactly once), a retired ask's answer is dropped whole by identity,
// a ready answer nobody can confirm any more is discarded in Rust at once, and a gone
// overlay or scope is checked before anything lands.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { RadioList } from '../../../components/RadioList';
import { TextField } from '../../../components/TextField';
import { opDiscard } from '../../../ipc/api';
import type { AuthInfo } from '../../../ipc/generated/AuthInfo';
import type { HeldLocalScaffold } from '../../../ipc/generated/HeldLocalScaffold';
import type { LocalScaffoldArgs } from '../../../ipc/generated/LocalScaffoldArgs';
import type { LocalScaffoldConfidence } from '../../../ipc/generated/LocalScaffoldConfidence';
import type { LocalScaffoldGenerated } from '../../../ipc/generated/LocalScaffoldGenerated';
import type { LocalScaffoldPlanned } from '../../../ipc/generated/LocalScaffoldPlanned';
import type { LocalScaffoldReview } from '../../../ipc/generated/LocalScaffoldReview';
import type { LocalScaffoldSuggestions } from '../../../ipc/generated/LocalScaffoldSuggestions';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { holdPlan } from '../../../ipc/heldPlans';
import { failureOf, reportUnlessLocked } from '../../../ipc/plans';
import { useScope } from '../../../state/scope';
import { dnsNameMessage, dnsNameProblem, suggestedFolderNameOf } from './model';
import {
  type ScaffoldAsk,
  type ScaffoldWires,
  scaffoldPrepareOf,
  scaffoldSuggestOf,
} from './scaffold';
import {
  generatedHeadline,
  generatedLine,
  generatedOf,
  gitignorePlannedLine,
  scaffoldRefusalLine,
} from './words';

export interface GenerateManifestProps {
  /** The exact selected folder this modal generates for — never an unbound path. */
  readonly folder: string;
  /**
   * The wizard's ONE-USE reinspection callback bound to this exact selection (WI-1092):
   * asked once, only after a confirmed write (a partial result included) — a dismissal
   * with no write calls nothing.
   */
  readonly reinspect: () => void;
  /** The owner's real scaffold commands over the owner's ids, as the host builds them. */
  readonly wires: ScaffoldWires;
  /** AppInfo.auth, for the confirm's gesture wording, as the registration confirm takes it. */
  readonly auth: AuthInfo | null;
  /**
   * A confirmed run that failed or was cancelled, shown where the action started — the
   * flow's failure keeper, so a lock while it shows keeps the line for after the unlock.
   */
  readonly onFailed: (error: UiError, change: string) => void;
  readonly onClose: () => void;
}

/** The modal's step, said exactly once each: reading, choosing, holding, reporting. */
type Phase =
  | { readonly kind: 'suggesting' }
  | { readonly kind: 'failed'; readonly line: string }
  | { readonly kind: 'choices' }
  | { readonly kind: 'preparing' }
  | { readonly kind: 'held' }
  | { readonly kind: 'result' };

/** What the result panel reports: a decoded typed arm, or an honest unreadable line. */
type Outcome =
  | { readonly kind: 'generated'; readonly generated: LocalScaffoldGenerated }
  | { readonly kind: 'unreadable'; readonly line: string };

/** The completed run whose result is not the typed answer — nothing is claimed, ever. */
const RESULT_UNREADABLE =
  'The plan ran, but its result was not the generate answer’s typed shape. Nothing is claimed here — the folder’s own read says what is on disk.';

/** A detection's confidence, in the CLI's words. */
const CONFIDENCE_WORDS: Record<LocalScaffoldConfidence, string> = {
  fallback: 'no marker matched',
  low: 'weak match',
  medium: 'moderate match',
  high: 'strong match',
};

/** The standing namespace the CLI's wizard prefills — a default, never an observed fact. */
const DEFAULT_NAMESPACE = 'apprafter';

/** A ready answer nobody can confirm any more: its held plan goes in Rust at once. */
const discardHeld = (held: HeldLocalScaffold): void => {
  const opId = held.view.opId;
  opDiscard(opId).catch(reportUnlessLocked(`op_discard ${opId}`));
};

export function GenerateManifest({
  folder,
  reinspect,
  wires,
  auth,
  onFailed,
  onClose,
}: GenerateManifestProps): ReactNode {
  const scope = useScope();
  const alive = useRef(false);
  const suggestAsk = useRef<ScaffoldAsk<LocalScaffoldSuggestions> | null>(null);
  const prepareAsk = useRef<ScaffoldAsk<LocalScaffoldPlanned> | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: 'suggesting' });
  const [suggestions, setSuggestions] = useState<LocalScaffoldSuggestions | null>(null);
  const [runtime, setRuntime] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [namespace, setNamespace] = useState('');
  const [needs, setNeeds] = useState<readonly string[]>([]);
  const [held, setHeld] = useState<HeldLocalScaffold | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  // A typed refusal of the prepare, or a refused ask: said in the choices view, where the
  // draft stands and the operator can correct and review again. Nothing was held or written.
  const [note, setNote] = useState<string | null>(null);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      // The mount's last act: the asks it owned are cancelled — the port gives the native
      // reads' ids up through the owner's read_cancel, exactly as the wizard retires its own.
      suggestAsk.current?.cancel();
      suggestAsk.current = null;
      prepareAsk.current?.cancel();
      prepareAsk.current = null;
    };
  }, []);
  // The overlay's scope going (a lock, the overlay's end) retires the asks the same way;
  // the held plan, if any, is discarded by its own scope registration (heldPlans).
  useEffect(
    () =>
      scope.onGone(() => {
        suggestAsk.current?.cancel();
        suggestAsk.current = null;
        prepareAsk.current?.cancel();
        prepareAsk.current = null;
      }),
    [scope],
  );

  /** The one shared suggestions ask: started with the mount, and again on Try again. */
  const askSuggestions = useCallback((): void => {
    const live = suggestAsk.current;
    suggestAsk.current = null;
    live?.cancel();
    setPhase({ kind: 'suggesting' });
    const ask = scaffoldSuggestOf(wires)(folder);
    suggestAsk.current = ask;
    void ask.answer.then(
      (answer) => {
        // ONLY a current, owned ask lands: a superseded ask's late answer is dropped whole.
        if (suggestAsk.current !== ask || !alive.current || scope.gone()) return;
        suggestAsk.current = null;
        // The preselect is a GENUINE strong detection only: high confidence, the marker
        // named. A weak or fallback detection never chooses a runtime for the operator.
        const strong = answer.detected.find((detection) => detection.confidence === 'high');
        setSuggestions(answer);
        setRuntime(strong?.runtime ?? null);
        setName(suggestedFolderNameOf(folder) ?? '');
        setNamespace(DEFAULT_NAMESPACE);
        setNeeds([]);
        setNote(null);
        setPhase({ kind: 'choices' });
      },
      (reason: unknown) => {
        if (suggestAsk.current !== ask || !alive.current || scope.gone()) return;
        suggestAsk.current = null;
        setSuggestions(null);
        setPhase({
          kind: 'failed',
          line: `The runtimes could not be read: ${failureOf(reason).message} Nothing was planned, nothing was touched.`,
        });
      },
    );
  }, [folder, scope, wires]);

  useEffect(() => {
    askSuggestions();
  }, [askSuggestions]);

  const onReview = (): void => {
    if (suggestions === null || runtime === null) return;
    const trimmedName = name.trim();
    const trimmedNamespace = namespace.trim();
    if (dnsNameProblem(trimmedName) !== null || dnsNameProblem(trimmedNamespace) !== null) return;
    const live = prepareAsk.current;
    prepareAsk.current = null;
    live?.cancel();
    setNote(null);
    setPhase({ kind: 'preparing' });
    // The choices are the only input: the bytes, the destination and the gitignore effect
    // are Rust's to render and bind — never accepted back from this page.
    const args: LocalScaffoldArgs = {
      folder,
      runtimeSlug: runtime,
      name: trimmedName,
      namespace: trimmedNamespace,
      needs: [...needs],
    };
    const ask = scaffoldPrepareOf(wires)(args);
    prepareAsk.current = ask;
    void ask.answer.then(
      (planned) => {
        const current = prepareAsk.current === ask && alive.current && !scope.gone();
        prepareAsk.current = null;
        if (planned.scaffold === 'ready') {
          if (!current) {
            // Nobody can confirm this any more (the modal went, the scope ended): the
            // held plan is given up in Rust at once — never left behind the overlay's life.
            discardHeld(planned.plan);
            return;
          }
          // The held plan rides this overlay's scope: the overlay's going (closed, tab
          // closed, lock) discards it with the same registration — never a stale review.
          holdPlan(scope, planned.plan.view.opId);
          setHeld(planned.plan);
          setPhase({ kind: 'held' });
          return;
        }
        if (!current) return;
        setNote(scaffoldRefusalLine(planned.why));
        setPhase({ kind: 'choices' });
      },
      (reason: unknown) => {
        if (prepareAsk.current !== ask || !alive.current || scope.gone()) return;
        prepareAsk.current = null;
        setNote(
          `The plan could not be prepared: ${failureOf(reason).message} Nothing was planned, nothing was touched.`,
        );
        setPhase({ kind: 'choices' });
      },
    );
  };

  /** The confirmed run's end, decoded: the raw result is never shown as success or failure. */
  const runDone = (result: JsonValue): void => {
    setHeld(null);
    const decoded = generatedOf(result);
    if (decoded === null) {
      setOutcome({ kind: 'unreadable', line: RESULT_UNREADABLE });
      setPhase({ kind: 'result' });
      return;
    }
    // A confirmed write — a truthful partial included — asks the wizard's one-use callback
    // ONCE for a fresh read of the same folder and remote (WI-1092). A refusal wrote
    // nothing, so it asks nothing; a result this mount cannot read claims nothing either.
    if (decoded.generate === 'done' || decoded.generate === 'written_but_unverified') reinspect();
    setOutcome({ kind: 'generated', generated: decoded });
    setPhase({ kind: 'result' });
  };

  const runFailed = (error: UiError, change: string): void => {
    setHeld(null);
    setPhase({ kind: 'choices' });
    // The flow's failure keeper shows it — a lock while it shows keeps the line (WI-483).
    onFailed(error, change);
  };

  const nameProblem = dnsNameProblem(name.trim());
  const namespaceProblem = dnsNameProblem(namespace.trim());
  const reviewing = phase.kind === 'preparing';
  const reviewReady =
    phase.kind === 'choices' &&
    runtime !== null &&
    nameProblem === null &&
    namespaceProblem === null;
  const busy = phase.kind === 'suggesting' || reviewing;

  const choicesBody = (): ReactNode => {
    if (phase.kind === 'suggesting') {
      return (
        <p className="wizard-notice" role="status">
          {`Reading the runtimes of ${folder}…`}
        </p>
      );
    }
    if (phase.kind === 'failed') {
      return (
        <p className="wizard-notice" role="note">
          {phase.line}
          <br />
          <Button size={26} variant="ghost" onClick={askSuggestions}>
            Try again
          </Button>
        </p>
      );
    }
    if (suggestions === null) return null;
    const detectedLine = (marker: string | null, confidence: LocalScaffoldConfidence): string =>
      marker === null
        ? CONFIDENCE_WORDS[confidence]
        : `Detected via ${marker} — ${CONFIDENCE_WORDS[confidence]}`;
    return (
      <>
        <p className="field-hint" role="note">
          No manifest is here yet: pick the runtime, name the workload, and the reviewed bytes are
          shown before anything is written. The manifest is rendered by AppRafter — nothing is
          written before you confirm the held plan.
        </p>
        <RadioList
          legend="Runtime"
          value={runtime}
          items={suggestions.runtimes.map((choice) => {
            const hit = suggestions.detected.find(
              (detection) => detection.runtime === choice.runtime,
            );
            return {
              value: choice.runtime,
              ariaLabel: choice.display,
              label: choice.display,
              detail: hit === undefined ? undefined : detectedLine(hit.marker, hit.confidence),
              meta: choice.runtime,
            };
          })}
          onChange={(value) => {
            setRuntime(value);
            setNote(null);
          }}
        />
        <TextField
          label="Application name"
          value={name}
          placeholder="acme-app"
          aria-invalid={nameProblem !== null && name !== '' ? true : undefined}
          hint={
            nameProblem !== null
              ? dnsNameMessage(nameProblem)
              : `metadata.name — the folder suggested ${suggestedFolderNameOf(folder) ?? 'nothing'}; a default, never an observed fact.`
          }
          onChange={setName}
        />
        <TextField
          label="Namespace"
          value={namespace}
          placeholder={DEFAULT_NAMESPACE}
          aria-invalid={namespaceProblem !== null && namespace !== '' ? true : undefined}
          hint={
            namespaceProblem !== null
              ? dnsNameMessage(namespaceProblem)
              : `metadata.namespace — ${DEFAULT_NAMESPACE} is the standing default; a default, never an observed fact.`
          }
          onChange={setNamespace}
        />
        <fieldset className="choice-cards">
          <legend className="eyebrow">Needs</legend>
          <div className="choice-cards-grid" data-columns={3}>
            {suggestions.needs.map((need) => (
              <label key={need} className="choice-card">
                <input
                  type="checkbox"
                  className="sr-only"
                  checked={needs.includes(need)}
                  onChange={(event) =>
                    setNeeds(
                      event.target.checked
                        ? [...needs, need]
                        : needs.filter((kept) => kept !== need),
                    )
                  }
                />
                <span className="choice-card-label">{need}</span>
              </label>
            ))}
          </div>
          <p className="field-hint">
            Optional launch needs from the closed set; the review lists what lands in the manifest.
          </p>
        </fieldset>
        {note !== null && (
          <p className="wizard-notice" role="alert">
            {note}
          </p>
        )}
      </>
    );
  };

  const showResult = phase.kind === 'result' && outcome !== null;
  return (
    <>
      <Modal
        title="Generate the manifest"
        sub={folder}
        width={640}
        layer="dialog"
        onClose={onClose}
        footer={
          showResult ? (
            <Button size={30} onClick={onClose}>
              Close
            </Button>
          ) : (
            <>
              {phase.kind === 'failed' && (
                <Button size={30} onClick={askSuggestions} disabled={busy}>
                  Try again
                </Button>
              )}
              <Button size={30} onClick={onClose} disabled={busy}>
                Cancel
              </Button>
              {(phase.kind === 'choices' ||
                phase.kind === 'preparing' ||
                phase.kind === 'held') && (
                <Button
                  size={30}
                  variant="primary"
                  onClick={onReview}
                  disabled={!reviewReady}
                  pending={reviewing}
                >
                  {reviewing ? 'Reviewing…' : 'Review the manifest'}
                </Button>
              )}
            </>
          )
        }
      >
        {showResult ? (
          outcome.kind === 'unreadable' ? (
            <p className="wizard-notice" role="alert">
              {outcome.line}
            </p>
          ) : (
            <ResultPanel generated={outcome.generated} />
          )
        ) : (
          choicesBody()
        )}
      </Modal>
      {held !== null && (
        <PlanConfirm
          view={held.view}
          title={held.view.title}
          confirmLabel="Generate manifest"
          auth={auth}
          body={<ReviewFacts review={held.review} />}
          onDone={runDone}
          onFailed={runFailed}
          onClose={() => {
            // The confirm closed. After a cancel it discarded its own plan, and the
            // choices stand, correctable. But a completed run's end has already moved the
            // phase past `held` (done, partial, refused, failed — ConfirmDialog closes
            // after onDone/onFailed as well): demoting from `held` ONLY, never over a
            // later phase, or the result panel would vanish and a written manifest would
            // be offered Review again (the real-WebView regression this guards).
            setHeld(null);
            setPhase((current) => (current.kind === 'held' ? { kind: 'choices' } : current));
          }}
        />
      )}
    </>
  );
}

/** The reviewed facts, said once each: the destination, the facts, the effect, the exact bytes. */
function ReviewFacts({ review }: { readonly review: LocalScaffoldReview }): ReactNode {
  const facts = [
    review.runtimeDisplay,
    `port ${review.port}`,
    `app ${review.name}`,
    `namespace ${review.namespace}`,
    review.needs.length === 0 ? null : `needs: ${review.needs.join(', ')}`,
  ].filter((part) => part !== null);
  return (
    <>
      <p>
        Writes <strong>{review.destination}</strong>; the apprafter folder is created when absent.{' '}
        {gitignorePlannedLine(review.gitignore)}
      </p>
      <p>{facts.join(' · ')}.</p>
      <p>The exact bytes this confirm writes:</p>
      <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
        {review.content}
      </pre>
    </>
  );
}

/**
 * The run's typed end, in the modal: `done` names the file left behind; the truthful
 * partial names the file that now exists and is never a success; a refusal says nothing
 * was touched. These files remain whatever the operator does next — closing without
 * registering keeps them, and Git stays theirs.
 */
function ResultPanel({ generated }: { readonly generated: LocalScaffoldGenerated }): ReactNode {
  const done = generated.generate === 'done';
  return (
    <>
      <h3 className="modal-sub" role={done ? 'status' : 'alert'}>
        {generatedHeadline(generated)}
      </h3>
      <p className="field-hint">{generatedLine(generated)}</p>
      {done && (
        <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
          {generated.outcome.manifestContent}
        </pre>
      )}
    </>
  );
}
