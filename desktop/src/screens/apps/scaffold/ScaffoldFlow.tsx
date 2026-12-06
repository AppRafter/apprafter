// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The standalone Scaffold panel (WI-1135): the D.6 standalone door's one local flow,
// mounted over every view from the global Targets view — reachable with no cluster, no
// tab and no Applications, exactly where the Validate door is. It is the desktop twin of
// `apprafter app scaffold`, and it is NOT the Add wizard's Generate: the intent is
// EXPLICIT and closed on the wire — Create is the default and a create at an existing
// file is refused; only a deliberate Replace review, prepared with intent `replace`,
// may overwrite, and its review names the standing file before anything runs.
//
// The flow, one deliberate press each: the folder is typed here; `Detect runtimes` is
// the ONE lookup (`add_scaffold_suggest` — the shared detection beside the closed
// registry and the closed `--needs` set, one answer), and it never prepares or submits
// anything. A genuine strong detection (high confidence, the marker named) is the
// preselect; a weak or fallback detection never chooses for the operator. `Review the
// manifest` prepares and HOLDS the plan (`scaffold_prepare`, the exact closed intent
// riding the arguments): `ready` shows the reviewed facts — the exact destination, the
// EXACT new bytes, the reviewed replacement (path and measured size), the reviewed
// legacy module's relative paths, the reviewed `.gitignore` effect — beside the generic
// PlanConfirm, whose one confirm runs the held id ONCE through the existing manager
// (`startPlan`, heldPlans on this overlay's scope: a lock, a closed panel or a dismissed
// confirm discards it in Rust, and no byte is ever written).
//
// The run's typed result is decoded VALIDATED (words.ts): `done` is the verified
// receipt — the created-or-replaced manifest fact, the legacy module's exact cleanup
// (full, PARTIAL with what remained, or absent) and the `.gitignore` effect as it ended
// up; the truthful partial `written_but_unverified` names the file that now exists and
// the cleanup and gitignore that never ran; `refused` says its typed why with the
// project left as the refusal found it — a stale re-check (the replacement's or the
// legacy tree's bytes moved) is never a success and never a retry. A result that is
// none of these is claimed neither way. No registration, no cluster traffic, no commit,
// no push rides any of it.
//
// Late and stale answers land nowhere: every ask is OWNED (an owner ReadId, cancelled
// through `read_cancel` exactly once), a retired ask's answer is dropped whole by
// identity, a ready answer nobody can confirm any more is discarded in Rust at once, and
// a gone overlay or scope is checked before anything lands. The receipt survives the
// inner confirm's own close (ConfirmDialog calls onClose after a settled run too): the
// phase is marked synchronously in onDone, and the close's demotion never descends past
// `held`.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { RadioList } from '../../../components/RadioList';
import { TextField } from '../../../components/TextField';
import { opDiscard } from '../../../ipc/api';
import type { AuthInfo } from '../../../ipc/generated/AuthInfo';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { HeldStandaloneScaffold } from '../../../ipc/generated/HeldStandaloneScaffold';
import type { LocalScaffoldConfidence } from '../../../ipc/generated/LocalScaffoldConfidence';
import type { LocalScaffoldSuggestions } from '../../../ipc/generated/LocalScaffoldSuggestions';
import type { StandaloneScaffoldArgs } from '../../../ipc/generated/StandaloneScaffoldArgs';
import type { StandaloneScaffoldGenerated } from '../../../ipc/generated/StandaloneScaffoldGenerated';
import type { StandaloneScaffoldIntent } from '../../../ipc/generated/StandaloneScaffoldIntent';
import type { StandaloneScaffoldPlanned } from '../../../ipc/generated/StandaloneScaffoldPlanned';
import type { StandaloneScaffoldReview } from '../../../ipc/generated/StandaloneScaffoldReview';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { holdPlan } from '../../../ipc/heldPlans';
import { failureOf, reportUnlessLocked } from '../../../ipc/plans';
import { useScope } from '../../../state/scope';
import { dnsNameMessage, dnsNameProblem, suggestedFolderNameOf } from '../add/model';
import { type ScaffoldAsk, type ScaffoldWires, scaffoldPrepareOf, scaffoldSuggestOf } from './port';
import {
  scaffoldNextSteps,
  standaloneGeneratedHeadline,
  standaloneGeneratedLine,
  standaloneGeneratedOf,
  standaloneGitignorePreviewLine,
  standaloneRefusalLine,
} from './words';

export interface ScaffoldFlowProps {
  /** The owner's real scaffold commands over the owner's ids, as the host builds them. */
  readonly wires: ScaffoldWires;
  /** AppInfo.auth, for the confirm's gesture wording, as the Add confirm takes it. */
  readonly auth: AuthInfo | null;
  readonly onClose: () => void;
}

/** The panel's step, said exactly once each: idle, reading, choosing, holding, reporting. */
type Phase =
  | { readonly kind: 'idle' }
  | { readonly kind: 'suggesting' }
  | { readonly kind: 'failed'; readonly line: string }
  | { readonly kind: 'choices' }
  | { readonly kind: 'preparing' }
  | { readonly kind: 'held' }
  | { readonly kind: 'result' };

/** What the result panel reports: a decoded typed arm, or an honest unreadable line. */
type Outcome =
  | { readonly kind: 'generated'; readonly generated: StandaloneScaffoldGenerated }
  | { readonly kind: 'unreadable'; readonly line: string };

/** The completed run whose result is not the typed answer — nothing is claimed, ever. */
const RESULT_UNREADABLE =
  'The plan ran, but its result was not the scaffold answer’s typed shape. Nothing is claimed here — the folder’s own read says what is on disk.';

/** A detection's confidence, in the CLI's words. */
const CONFIDENCE_WORDS: Record<LocalScaffoldConfidence, string> = {
  fallback: 'no marker matched',
  low: 'weak match',
  medium: 'moderate match',
  high: 'strong match',
};

/** The standing namespace the CLI's wizard prefills — a default, never an observed fact. */
const DEFAULT_NAMESPACE = 'apprafter';

/** The intent the panel opens with: Create — a replace is always an explicit move. */
const DEFAULT_INTENT: StandaloneScaffoldIntent = 'create';

/** The exact refusal whose typed answer offers the one explicit way on. */
type RefusalHint = 'manifest_exists' | 'nothing_to_replace' | null;

/** The typed why of a prepare refusal, `null` for the shapes this panel never splits on. */
const refusalWhyOf = (
  refusal: Extract<StandaloneScaffoldPlanned, { standalone: 'refused' }>['why'],
): RefusalHint => {
  if (!('why' in refusal)) return null;
  return refusal.why === 'manifest_exists'
    ? 'manifest_exists'
    : refusal.why === 'nothing_to_replace'
      ? 'nothing_to_replace'
      : null;
};

/** A ready answer nobody can confirm any more: its held plan goes in Rust at once. */
const discardHeld = (held: HeldStandaloneScaffold): void => {
  const opId = held.view.opId;
  opDiscard(opId).catch(reportUnlessLocked(`op_discard ${opId}`));
};

export function ScaffoldFlow({ wires, auth, onClose }: ScaffoldFlowProps): ReactNode {
  const scope = useScope();
  const alive = useRef(false);
  const suggestAsk = useRef<ScaffoldAsk<LocalScaffoldSuggestions> | null>(null);
  const prepareAsk = useRef<ScaffoldAsk<StandaloneScaffoldPlanned> | null>(null);
  const [folder, setFolder] = useState('');
  const [phase, setPhase] = useState<Phase>({ kind: 'idle' });
  const [suggestions, setSuggestions] = useState<LocalScaffoldSuggestions | null>(null);
  const [runtime, setRuntime] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [namespace, setNamespace] = useState('');
  const [needs, setNeeds] = useState<readonly string[]>([]);
  const [intent, setIntent] = useState<StandaloneScaffoldIntent>(DEFAULT_INTENT);
  // The held plan beside the intent it was prepared under: the confirm's label is the
  // reviewed intent's own action, never the panel's current draft.
  const [held, setHeld] = useState<{
    readonly plan: HeldStandaloneScaffold;
    readonly intent: StandaloneScaffoldIntent;
  } | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  // A typed refusal of the prepare, or a refused ask: said in the choices view, where the
  // draft stands and the operator can correct and review again. Nothing was held or written.
  const [note, setNote] = useState<string | null>(null);
  const [refusalHint, setRefusalHint] = useState<RefusalHint>(null);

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
  // The overlay's scope going (a lock, the panel's close) retires the asks the same way;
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

  /** The one shared detection ask: user-triggered only, never on a keystroke. */
  const onDetect = useCallback((): void => {
    const selection = folder.trim();
    if (selection === '' || scope.gone() || !alive.current) return;
    const live = suggestAsk.current;
    suggestAsk.current = null;
    live?.cancel();
    const livePrepare = prepareAsk.current;
    prepareAsk.current = null;
    livePrepare?.cancel();
    setRefusalHint(null);
    setPhase({ kind: 'suggesting' });
    const ask = scaffoldSuggestOf(wires)(selection);
    suggestAsk.current = ask;
    void ask.answer.then(
      (answer) => {
        // ONLY a current, owned ask lands: a superseded ask's late answer is dropped whole.
        if (suggestAsk.current !== ask || !alive.current || scope.gone()) return;
        suggestAsk.current = null;
        // The preselect is a GENUINE strong detection, and an UNAMBIGUOUS one: exactly one
        // high-confidence hit (the marker named). Two strong markers at once — bun.lock
        // beside Cargo.toml — never choose for the operator: both stay visible and Review
        // waits for the explicit pick, exactly as the CLI asks here. A weak or fallback
        // detection never preselects either; blank stays a manual choice.
        const strong = answer.detected.filter((detection) => detection.confidence === 'high');
        setSuggestions(answer);
        setRuntime(strong.length === 1 ? (strong[0]?.runtime ?? null) : null);
        setName(suggestedFolderNameOf(selection) ?? '');
        setNamespace(DEFAULT_NAMESPACE);
        setNeeds([]);
        setIntent(DEFAULT_INTENT);
        setNote(null);
        setRefusalHint(null);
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

  /** Editing the selection retires what the old one answered — a late answer lands nowhere. */
  const onFolderChange = (value: string): void => {
    setFolder(value);
    if (phase.kind === 'idle') return;
    const live = suggestAsk.current;
    suggestAsk.current = null;
    live?.cancel();
    const livePrepare = prepareAsk.current;
    prepareAsk.current = null;
    livePrepare?.cancel();
    setSuggestions(null);
    setRuntime(null);
    setOutcome(null);
    setNote(null);
    setRefusalHint(null);
    setPhase({ kind: 'idle' });
  };

  const onReview = (): void => {
    if (suggestions === null || runtime === null) return;
    const selection = folder.trim();
    const trimmedName = name.trim();
    const trimmedNamespace = namespace.trim();
    if (
      selection === '' ||
      dnsNameProblem(trimmedName) !== null ||
      dnsNameProblem(trimmedNamespace) !== null
    )
      return;
    const live = prepareAsk.current;
    prepareAsk.current = null;
    live?.cancel();
    setNote(null);
    setRefusalHint(null);
    setPhase({ kind: 'preparing' });
    // The choices are the only input — folder, closed intent, runtime, name, namespace,
    // needs: the bytes, the destinations, the replacement's facts and the gitignore effect
    // are Rust's to render and bind — never accepted back from this page.
    const args: StandaloneScaffoldArgs = {
      folder: selection,
      intent,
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
        if (planned.standalone === 'ready') {
          if (!current) {
            // Nobody can confirm this any more (the panel went, the scope ended): the
            // held plan is given up in Rust at once — never left behind the overlay's life.
            discardHeld(planned.plan);
            return;
          }
          // The held plan rides this overlay's scope: the panel's going (closed, lock)
          // discards it with the same registration — never a stale review.
          holdPlan(scope, planned.plan.view.opId);
          setHeld({ plan: planned.plan, intent: args.intent });
          setPhase({ kind: 'held' });
          return;
        }
        if (!current) return;
        // A typed refusal with nothing held and nothing touched. A create at an existing
        // file (or a replace with nothing standing) offers exactly the other intent — an
        // explicit move, never a silent widening of this review's intent.
        setNote(standaloneRefusalLine(planned.why));
        setRefusalHint(refusalWhyOf(planned.why));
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

  /** The one explicit move a typed refusal offers: the other intent, still review-gated. */
  const switchIntent = (next: StandaloneScaffoldIntent): void => {
    setIntent(next);
    setNote(
      next === 'replace'
        ? 'Switched to Replace. Review again to see the standing file beside the exact new bytes; the replace runs only after its own confirm.'
        : 'Switched to Create. Review again; a create refuses any standing file.',
    );
    setRefusalHint(null);
  };

  /** The confirmed run's end, decoded: the raw result is never shown as success or failure.
   *  Synchronous, before the confirm's own close lands — the receipt survives it. */
  const runDone = (result: JsonValue): void => {
    setHeld(null);
    const decoded = standaloneGeneratedOf(result);
    if (decoded === null) {
      setOutcome({ kind: 'unreadable', line: RESULT_UNREADABLE });
      setPhase({ kind: 'result' });
      return;
    }
    setOutcome({ kind: 'generated', generated: decoded });
    setPhase({ kind: 'result' });
  };

  /** A run that never delivered its typed receipt: an honest line, never a success. */
  const runFailed = (error: UiError): void => {
    setHeld(null);
    setPhase({ kind: 'choices' });
    setNote(
      error.code === CORE_ERROR_CODES.OP_CANCELLED
        ? 'The generate was cancelled before any effect ran — nothing was written, and the reviewed plan is gone.'
        : `The run ended in an error before its receipt: ${error.message} Nothing is claimed here — the folder’s own state is the truth about what stands.`,
    );
  };

  const nameProblem = dnsNameProblem(name.trim());
  const namespaceProblem = dnsNameProblem(namespace.trim());
  const reviewing = phase.kind === 'preparing';
  const reviewReady =
    phase.kind === 'choices' &&
    folder.trim() !== '' &&
    runtime !== null &&
    nameProblem === null &&
    namespaceProblem === null;
  const busy = phase.kind === 'suggesting' || reviewing;
  const detectOpen = phase.kind === 'idle' || phase.kind === 'failed';
  const showResult = phase.kind === 'result' && outcome !== null;
  const suggesting = phase.kind === 'suggesting';

  const choicesBody = (): ReactNode => {
    if (phase.kind === 'suggesting') {
      return (
        <p className="wizard-notice" role="status">
          {`Reading the runtimes of ${folder.trim()}…`}
        </p>
      );
    }
    if (phase.kind === 'failed') {
      return (
        <p className="wizard-notice" role="note">
          {phase.line}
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
          Pick the runtime, name the workload, and the reviewed bytes are shown before anything is
          written. The manifest is rendered by AppRafter — nothing is written before you confirm the
          held plan.
        </p>
        <RadioList<'create' | 'replace'>
          legend="Manifest intent"
          value={intent}
          items={[
            {
              value: 'create',
              ariaLabel: 'Create a new manifest',
              label: 'Create a new manifest',
              detail:
                'Writes apprafter/Application.cue only where none stands; an existing file is refused.',
            },
            {
              value: 'replace',
              ariaLabel: 'Replace an existing manifest',
              label: 'Replace an existing manifest',
              detail:
                'Reviews the standing file first; the replace runs only after its own confirm names it.',
            },
          ]}
          onChange={(value) => {
            setIntent(value);
            setNote(null);
            setRefusalHint(null);
          }}
        />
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
        {refusalHint === 'manifest_exists' && (
          <Button size={26} variant="ghost" onClick={() => switchIntent('replace')}>
            Review a replace instead
          </Button>
        )}
        {refusalHint === 'nothing_to_replace' && (
          <Button size={26} variant="ghost" onClick={() => switchIntent('create')}>
            Review a create instead
          </Button>
        )}
      </>
    );
  };

  return (
    <>
      <Modal
        title="Scaffold a project"
        sub="A local scaffold of the folder you choose — no target, no cluster, nothing written before the review confirms it."
        width={640}
        onClose={onClose}
        footer={
          showResult ? (
            <Button size={30} onClick={onClose}>
              Close
            </Button>
          ) : (
            <>
              {phase.kind === 'failed' && (
                <Button size={30} onClick={onDetect} disabled={busy}>
                  Try again
                </Button>
              )}
              <Button size={30} onClick={onClose} disabled={busy}>
                Cancel
              </Button>
              {detectOpen && (
                <Button
                  size={30}
                  variant="primary"
                  onClick={onDetect}
                  disabled={folder.trim() === '' || busy}
                  pending={suggesting}
                >
                  {suggesting ? 'Reading…' : 'Detect runtimes'}
                </Button>
              )}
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
        <TextField
          label="Project folder"
          value={folder}
          placeholder="/home/me/src/acme/app"
          hint="An absolute path on this machine. Nothing is read until you press Detect runtimes."
          onChange={onFolderChange}
        />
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
          view={held.plan.view}
          title={held.plan.view.title}
          confirmLabel={held.intent === 'replace' ? 'Replace manifest' : 'Generate manifest'}
          auth={auth}
          body={<ReviewFacts review={held.plan.review} />}
          onDone={runDone}
          onFailed={(error) => runFailed(error)}
          onClose={() => {
            // The confirm closed. After a cancel it discarded its own plan, and the
            // choices stand, correctable. But a completed run's end has already moved the
            // phase past `held` (done, partial, refused, failed — ConfirmDialog closes
            // after onDone/onFailed as well): demoting from `held` ONLY, never over a
            // later phase, or the receipt would vanish and a written manifest would be
            // offered Review again (the real-WebView regression GenerateManifest guards).
            setHeld(null);
            setPhase((current) => (current.kind === 'held' ? { kind: 'choices' } : current));
          }}
        />
      )}
    </>
  );
}

/**
 * The reviewed facts, said once each: the destination, the reviewed replacement (when the
 * intent was Replace and a regular manifest stood there — its path and MEASURED size, its
 * bytes never crossing), the reviewed legacy module's exact relative paths, the reviewed
 * `.gitignore` effect, the runtime facts, and the EXACT bytes this confirm writes.
 */
function ReviewFacts({ review }: { readonly review: StandaloneScaffoldReview }): ReactNode {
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
        Writes <strong>{review.destination}</strong> into {review.project}; the apprafter folder is
        created when absent.{' '}
        {review.replaces !== undefined && (
          <>
            Replaces the standing manifest at <strong>{review.replaces.path}</strong> —{' '}
            {review.replaces.sizeBytes} bytes as measured.{' '}
          </>
        )}
        {review.legacyModule !== undefined && (
          <>
            Removes the stale vendored module beneath apprafter/cue.mod —{' '}
            {review.legacyModule.paths.length} reviewed{' '}
            {review.legacyModule.paths.length === 1 ? 'path' : 'paths'}, parents first.{' '}
          </>
        )}
        {standaloneGitignorePreviewLine(review.gitignore)}
      </p>
      {review.legacyModule !== undefined && (
        <p>
          The exact reviewed paths, removed only after this confirm:
          <br />
          {review.legacyModule.paths.join('\n')}
        </p>
      )}
      <p>{facts.join(' · ')}.</p>
      <p>The exact bytes this confirm writes:</p>
      <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
        {review.content}
      </pre>
    </>
  );
}

/**
 * The run's typed end, in the panel: `done` is the verified receipt — the created or
 * replaced manifest, the legacy module's exact cleanup (a partial names what remained),
 * the `.gitignore` effect as it ended up; the truthful partial names the file that now
 * exists and the effects that never ran; a refusal (a stale re-check included) says the
 * project stands as it was found. Whatever the operator does next, nothing was
 * registered, committed or pushed.
 */
function ResultPanel({
  generated,
}: {
  readonly generated: StandaloneScaffoldGenerated;
}): ReactNode {
  const done = generated.generate === 'done';
  return (
    <>
      <h3 className="modal-sub" role={done ? 'status' : 'alert'}>
        {standaloneGeneratedHeadline(generated)}
      </h3>
      <p className="field-hint">{standaloneGeneratedLine(generated)}</p>
      {done && (
        <>
          <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
            {generated.outcome.manifest.content}
          </pre>
          {/* WI-1167: the CLI's "Next steps", from the receipt's own facts — the image
              field's placeholder or derived ref decides step 1; the doors named are the
              app's own (Validate manifest, Add application). */}
          <div style={{ display: 'grid', gap: 4 }}>
            <p className="eyebrow" style={{ margin: 0 }}>
              Next steps
            </p>
            <ul style={{ margin: 0, paddingLeft: 18, display: 'grid', gap: 4 }}>
              {scaffoldNextSteps(generated.outcome.manifest).map((step) => (
                <li key={step}>{step}</li>
              ))}
            </ul>
          </div>
        </>
      )}
    </>
  );
}
