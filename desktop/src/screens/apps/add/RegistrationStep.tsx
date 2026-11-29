// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's Registration step (WI-1082): the logical application name
// (the `apprafter.io/application` label), the destination namespace, the optional
// per-environment deploy, the AppProject and the credential-coverage gate — the fields a
// registration is made of, each explicit, none derived behind the operator's back. A
// remote-only registration is not labelled validated locally and needs no local
// manifest: nothing here checks a checkout, a cluster or a credential, and nothing
// registers — Review only asks the owner for the review/execute path (WI-1075).
import { ChoiceCardGroup } from '../../../components/ChoiceCardGroup';
import { TextField } from '../../../components/TextField';
import {
  APP_PROJECTS,
  type AppProject,
  COVERAGE_GATES,
  type CoverageGate,
  dnsNameMessage,
  dnsNameProblem,
} from './model';
import type { AddAppDraft, DraftField } from './state';

export interface RegistrationStepProps {
  readonly draft: AddAppDraft;
  readonly onText: (field: DraftField, value: string) => void;
  readonly onProject: (project: AppProject) => void;
  readonly onGate: (gate: CoverageGate) => void;
}

const PROJECT_CARDS: readonly AppProject[] = APP_PROJECTS;
const GATE_CARDS: readonly CoverageGate[] = COVERAGE_GATES;

const GATE_DETAIL: Record<CoverageGate, string> = {
  present: 'Never blocks; warn when no credential covers the repository.',
  confirmed: 'Block a private repository until a GitValid credential covers it.',
};

export function RegistrationStep({ draft, onText, onProject, onGate }: RegistrationStepProps) {
  const nameProblem = dnsNameProblem(draft.logicalName.text.trim());
  const namespaceProblem = dnsNameProblem(draft.namespace.text.trim());
  return (
    <>
      <TextField
        label="Application name"
        value={draft.logicalName.text}
        placeholder="acme-app"
        aria-invalid={nameProblem !== null && draft.logicalName.text !== '' ? true : undefined}
        hint={
          draft.logicalName.origin === 'observed'
            ? (dnsNameMessage(nameProblem) ?? 'From the checkout (git).')
            : (dnsNameMessage(nameProblem) ?? 'The logical app every environment shares.')
        }
        onChange={(value) => onText('logicalName', value)}
      />
      <TextField
        label="Destination namespace"
        value={draft.namespace.text}
        placeholder="apprafter"
        aria-invalid={namespaceProblem !== null && draft.namespace.text !== '' ? true : undefined}
        hint={dnsNameMessage(namespaceProblem) ?? 'The namespace Argo CD creates and applies into.'}
        onChange={(value) => onText('namespace', value)}
      />
      <TextField
        label="Environment"
        value={draft.env.text}
        placeholder="staging"
        hint="Optional: a per-environment deploy; empty is the base deploy."
        onChange={(value) => onText('env', value)}
      />
      <ChoiceCardGroup
        legend="AppProject"
        value={draft.project}
        options={PROJECT_CARDS.map((value) => ({ value, label: value }))}
        hint="The AppProject the registration lands in."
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
