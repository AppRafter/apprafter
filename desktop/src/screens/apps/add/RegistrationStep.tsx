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
// advertised while the choice itself is still missing. Nothing here checks a checkout,
// a cluster or a credential, and nothing registers — Review only asks the owner for the
// review/execute path (WI-1075); nothing here says "validated": a namespace read is a
// picker fact, not an app validation.
import { ChoiceCardGroup } from '../../../components/ChoiceCardGroup';
import { TextField } from '../../../components/TextField';
import {
  APP_PROJECTS,
  type AppProject,
  COVERAGE_GATES,
  type CoverageGate,
  dnsNameMessage,
  dnsNameProblem,
  type FieldDraft,
  registrationNameOf,
} from './model';
import type { AddAppDraft, DraftField } from './state';

export interface RegistrationStepProps {
  readonly draft: AddAppDraft;
  readonly onText: (field: DraftField, value: string) => void;
  /** The declared-environments picker's explicit choice: a declared key, or `null` (Base). */
  readonly onDeploy: (env: string | null) => void;
  readonly onProject: (project: AppProject) => void;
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
  draft,
  onText,
  onDeploy,
  onProject,
  onGate,
}: RegistrationStepProps) {
  const nameProblem = dnsNameProblem(draft.logicalName.text.trim());
  const namespaceProblem = dnsNameProblem(draft.namespace.text.trim());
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
              </label>
            </div>
          )}
          <p className="field-hint">
            {choiceMissing
              ? 'Pick a declared environment — or Base. An untouched blank is never a base deploy.'
              : 'From the manifest (cue); picking one fills the field.'}
          </p>
        </fieldset>
      )}
      {proposed !== null && <p className="field-hint">Argo CD will register ‘{proposed}’.</p>}
      <ChoiceCardGroup
        legend="AppProject"
        value={draft.project}
        options={PROJECT_CARDS.map((value) => ({ value, label: value }))}
        hint={
          draft.project === 'apps'
            ? 'The AppProject the registration lands in; apps is the default.'
            : 'The AppProject the registration lands in.'
        }
        onChange={onProject}
      />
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
