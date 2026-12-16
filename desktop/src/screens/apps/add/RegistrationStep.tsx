// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's Registration step (WI-1082, manifest-aware in WI-1088):
// the logical application name (the `apprafter.io/application` label), the destination
// namespace, the optional per-environment deploy, the AppProject and the
// credential-coverage gate — the fields a registration is made of, each explicit, none
// derived behind the operator's back. The one local read's manifest half may have
// answered (WI-1088): a detected namespace shows as the field's observed origin, and
// the workload's declared environments show as the deploy picker's real options —
// both still operator-owned, a typed value never overwritten.
//
// WI-1162: once a read declared environments, the deploy is an EXPLICIT choice — each
// declared key beside a deliberate Base, an untouched blank never a silent base deploy —
// and the step shows the exact Argo CD registration name the native prepare will derive
// (`<name>`, or `<name>-<env>`), so the two can never be mistaken. The name is not
// advertised while the choice itself is still missing. WI-1164: the AppProject is the
// three CLI presets beside a Custom card — a typed, Kubernetes-identifier name, judged
// by the same rule as every name here and by the native gate. Nothing here checks a
// checkout, a cluster or a credential, and nothing registers — Review only asks the
// owner for the review/execute path (WI-1075); nothing here says "validated": a
// namespace read is a picker fact, not an app validation.
import { type ReactNode, useId } from 'react';
import { ChoiceCardGroup } from '../../../components/ChoiceCardGroup';
import { TextField } from '../../../components/TextField';
import type { AddHints } from '../../../ipc/generated/AddHints';
import {
  APP_PROJECTS,
  type AppProject,
  COVERAGE_GATES,
  type CoverageGate,
  dnsNameMessage,
  dnsNameProblem,
  type FieldDraft,
  projectNameMessage,
  projectNameProblem,
  registrationNameOf,
} from './model';
import type { AddAppDraft, DraftField } from './state';

export interface RegistrationStepProps {
  /** The route's target, named by the owner: the hints' words name it. */
  readonly target: string;
  /**
   * The route's best-effort target hints (WI-1163), as plain facts — the namespace
   * choices beside the free field, the PlatformStack's default environment as a
   * SUGGESTION only. Every arm shows its own honest words; an unobserved default is
   * `unknown` and says nothing, never a claimed unset. Nothing here writes the
   * draft by itself and nothing gates the review.
   */
  readonly hints: AddHints | null;
  readonly draft: AddAppDraft;
  readonly onText: (field: DraftField, value: string) => void;
  /** The declared-environments picker's explicit choice: a declared key, or `null` (Base). */
  readonly onDeploy: (env: string | null) => void;
  /** A preset AppProject card: that exact project is the registration's. */
  readonly onProject: (project: AppProject) => void;
  /** The picker's Custom card: the typed name below becomes the project. */
  readonly onProjectCustom: () => void;
  /** The custom AppProject field's text, as typed. */
  readonly onProjectText: (value: string) => void;
  readonly onGate: (gate: CoverageGate) => void;
}

const PROJECT_CARDS: readonly AppProject[] = APP_PROJECTS;
const GATE_CARDS: readonly CoverageGate[] = COVERAGE_GATES;

const GATE_DETAIL: Record<CoverageGate, string> = {
  present: 'Never blocks; warn when no credential covers the repository.',
  confirmed: 'Block a private repository until a GitValid credential covers it.',
};

/** Where a name-shaped field's value came from, when it did not come from the operator. */
function nameHint(
  field: FieldDraft,
  problem: string | null,
  observed: string,
  fallback: string,
): string {
  if (problem !== null) return problem;
  if (field.origin === 'observed') return observed;
  if (field.origin === 'default') return `${fallback} (default).`;
  return fallback;
}

export function RegistrationStep({
  target,
  hints,
  draft,
  onText,
  onDeploy,
  onProject,
  onProjectCustom,
  onProjectText,
  onGate,
}: RegistrationStepProps) {
  const nameProblem = dnsNameProblem(draft.logicalName.text.trim());
  const namespaceProblem = dnsNameProblem(draft.namespace.text.trim());
  // The custom AppProject's own rule — the Kubernetes OBJECT name the native gate
  // holds `spec.project` to (dots included); a preset card never carries an invalid
  // name.
  const projectProblem = draft.projectCustom ? projectNameProblem(draft.project.trim()) : null;
  // The manifest half's picker facts, when the read answered with facts: the declared
  // environments are the deploy picker's options — empty means base-only, said as such.
  const manifestFacts =
    draft.manifest.status === 'read' && draft.manifest.read.kind === 'facts'
      ? draft.manifest.read.facts
      : null;
  const declared = manifestFacts?.environments ?? [];
  // WI-1162: the explicit choice is the picker's own (`deployPick`) — a picked declared
  // environment, the Base card, or a typed environment. An untouched blank and a
  // DELETED text are no choice at all, never a silent base deploy.
  const chosen = draft.deployPick !== 'undecided';
  const choiceMissing = declared.length > 0 && !chosen;
  const envText = draft.env.text.trim();
  // The exact Argo CD registration name the native prepare will derive, shown before
  // anything confirms — but never advertised while the choice is still missing: an
  // undecided blank must not be dressed up as the base name it would silently make.
  const proposed =
    nameProblem === null &&
    draft.logicalName.text.trim() !== '' &&
    (chosen || declared.length === 0)
      ? registrationNameOf(draft.logicalName.text.trim(), envText === '' ? null : envText)
      : null;
  // The namespace picker includes every observed name. The target default
  // annotates the environment picker without selecting an environment.
  const namespaceHints = hints?.namespaces ?? null;
  const defaultEnv = hints?.defaultEnvironment ?? null;
  const defaultEnvName =
    defaultEnv !== null && defaultEnv.defaultEnvironment === 'declared' ? defaultEnv.env : null;
  const defaultDeclaredAmongKeys = defaultEnvName !== null && declared.includes(defaultEnvName);
  const baseChosen = draft.deployPick === 'base';
  const baseOnlyManifest = manifestFacts !== null && declared.length === 0;
  return (
    <>
      <TextField
        label="Application name"
        value={draft.logicalName.text}
        placeholder="acme-app"
        aria-invalid={nameProblem !== null && draft.logicalName.text !== '' ? true : undefined}
        hint={nameHint(
          draft.logicalName,
          dnsNameMessage(nameProblem),
          'From the checkout (git).',
          'The logical app every environment shares',
        )}
        onChange={(value) => onText('logicalName', value)}
      />
      <TextField
        label="Destination namespace"
        value={draft.namespace.text}
        placeholder="apprafter"
        aria-invalid={namespaceProblem !== null && draft.namespace.text !== '' ? true : undefined}
        hint={nameHint(
          draft.namespace,
          dnsNameMessage(namespaceProblem),
          'From the manifest (cue).',
          'The namespace Argo CD creates and applies into',
        )}
        onChange={(value) => onText('namespace', value)}
      />
      {namespaceHints !== null &&
        namespaceHints.namespaces === 'listed' &&
        (namespaceHints.names.length === 0 ? (
          <p className="field-hint" role="note">
            Target {target} answers: it lists no namespaces. Type the destination namespace — Argo
            CD creates it on sync.
          </p>
        ) : (
          <NamespacePicker
            target={target}
            names={namespaceHints.names}
            onPick={(name) => onText('namespace', name)}
          />
        ))}
      {namespaceHints !== null && namespaceHints.namespaces === 'denied' && (
        <p className="field-hint" role="note">
          The cluster refused the namespace list on target {target} ({namespaceHints.kind}) — type
          the destination namespace; nothing here needs the list.
        </p>
      )}
      {namespaceHints !== null && namespaceHints.namespaces === 'unknown' && (
        <p className="field-hint" role="note">
          No namespace suggestions right now: target {target} was not reachable for the list. Type
          the destination namespace — nothing here needs it.
        </p>
      )}
      <TextField
        label="Environment"
        value={draft.env.text}
        placeholder="staging"
        hint={
          declared.length > 0
            ? 'Pick a declared environment — or Base — explicitly; the field is never a silent base deploy.'
            : 'Optional: a per-environment deploy; empty is the base deploy.'
        }
        onChange={(value) => onText('env', value)}
      />
      {manifestFacts !== null && (
        <fieldset className="choice-cards">
          <legend className="eyebrow">Declared environments</legend>
          {manifestFacts.environments.length === 0 ? (
            <p className="field-hint" role="note">
              The manifest declares no environments — a base-only deploy.
              {defaultEnvName !== null && (
                <>
                  {' '}
                  The cluster's default environment is {defaultEnvName}; it does not ride a base
                  deploy — the registration stays Base unless you type an environment here.
                </>
              )}
            </p>
          ) : (
            <div className="choice-cards-grid" data-columns={3}>
              {manifestFacts.environments.map((envName) => (
                <label key={envName} className="choice-card">
                  <input
                    type="radio"
                    className="sr-only"
                    name="declared-environments"
                    value={envName}
                    checked={draft.env.text === envName && draft.deployPick === 'env'}
                    onChange={() => onDeploy(envName)}
                  />
                  <span className="choice-card-label">{envName}</span>
                  {envName === defaultEnvName && (
                    <span className="choice-card-sub">the cluster's default</span>
                  )}
                </label>
              ))}
              {/* The deliberate base: the picker's own `null` — distinct from an
                  untouched blank and from a deleted text, both undecided. */}
              <label className="choice-card">
                <input
                  type="radio"
                  className="sr-only"
                  name="declared-environments"
                  value="base"
                  checked={draft.deployPick === 'base'}
                  onChange={() => onDeploy(null)}
                />
                <span className="choice-card-label">Base (no environment)</span>
                {defaultEnvName !== null && (
                  <span className="choice-card-sub">no cluster default</span>
                )}
              </label>
            </div>
          )}
          <p className="field-hint">
            {choiceMissing
              ? 'Pick a declared environment — or Base. An untouched blank is never a base deploy.'
              : 'From the manifest (cue); picking one fills the field.'}
            {defaultEnvName !== null && !baseChosen && !baseOnlyManifest && (
              <>
                {' '}
                {defaultDeclaredAmongKeys
                  ? `${defaultEnvName} is the cluster's default — the choice stays yours; nothing is committed until the review.`
                  : `The cluster's default environment is ${defaultEnvName}, which this manifest does not declare.`}
              </>
            )}
            {baseChosen && defaultEnvName !== null && (
              <>
                {' '}
                This registration is Base — the cluster's default environment ({defaultEnvName})
                does not ride it.
              </>
            )}
          </p>
        </fieldset>
      )}
      {proposed !== null && <p className="field-hint">Argo CD will register ‘{proposed}’.</p>}
      <ChoiceCardGroup
        legend="AppProject"
        value={draft.projectCustom ? 'custom' : draft.project}
        options={[
          ...PROJECT_CARDS.map((value) => ({ value, label: value })),
          { value: 'custom', label: 'Custom' },
        ]}
        hint={
          draft.projectCustom
            ? 'The AppProject the registration lands in; the typed name must be one Kubernetes could have.'
            : draft.project === 'apps'
              ? 'The AppProject the registration lands in; apps is the default.'
              : 'The AppProject the registration lands in.'
        }
        onChange={(value) => {
          if (value === 'custom') onProjectCustom();
          else onProject(value);
        }}
      />
      {draft.projectCustom && (
        <TextField
          label="Custom AppProject"
          value={draft.project}
          placeholder="checkout-dev"
          aria-invalid={projectProblem !== null && draft.project !== '' ? true : undefined}
          hint={
            projectProblem !== null
              ? projectNameMessage(projectProblem)
              : 'A custom AppProject the registration lands in (a Kubernetes name).'
          }
          onChange={onProjectText}
        />
      )}
      <ChoiceCardGroup
        legend="Credential coverage gate"
        value={draft.gate}
        options={GATE_CARDS.map((value) => ({ value, label: value }))}
        hint={GATE_DETAIL[draft.gate]}
        onChange={onGate}
      />
    </>
  );
}

/**
 * The listed namespaces' chooser (WI-1163): ONE ordinary accessible `<select>` over
 * EVERY name the target listed — full discovery, no cap and no "N more" — beside the
 * always-editable namespace field above. Picking a name fills the field; the select
 * then returns to its placeholder, so any name can be picked again and a new name can
 * always be typed instead. Nothing here writes the draft by itself and nothing gates
 * the review: the field above stays the one source of truth.
 */
function NamespacePicker({
  target,
  names,
  onPick,
}: {
  readonly target: string;
  readonly names: readonly string[];
  readonly onPick: (name: string) => void;
}): ReactNode {
  const id = useId();
  return (
    <div className="field-hint">
      <label className="eyebrow" htmlFor={id}>
        {`Existing namespaces on target ${target} (${names.length}) — pick one, or type a new one in the field`}
      </label>
      <select
        id={id}
        value=""
        onChange={(event) => {
          const name = event.target.value;
          if (name !== '') onPick(name);
        }}
      >
        <option value="">Pick an existing namespace…</option>
        {names.map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </select>
    </div>
  );
}
