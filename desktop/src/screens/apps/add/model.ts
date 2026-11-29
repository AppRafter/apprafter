// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's shared shapes (WI-1082): the exact editable arguments a
// review request carries, the two choices a step offers (AppProject, coverage gate), the
// checkout-facts port the owner plugs in, and the little validation a step does before it
// lets Next on. This module runs nothing: no invoke, no opener, no filesystem — the shapes
// are the component's own contract, deliberately NOT the IPC's (WI-1081 owns that client;
// the route adapts it onto `SourceInspect`). Transport values are built only when Review
// is pressed (`reviewArgsOf`); the wizard's draft keeps raw text, never these.
//
// The port's answer mirrors the core's checkout read (apps/source.rs) in meaning, not in
// wire shape: `repo_url`/`name`/`revision`/`detached_head`/`relative_path` as the three
// git children reported them, every absent fact `null` — never a guessed default — and a
// read that could not happen at all (`no-git`, `unrunnable`) kept apart from an absent
// origin, so a client never renders a tool failure as a fact about the checkout.

/** The AppProjects a registration may land in — the CLI wizard's three choices. */
export const APP_PROJECTS = ['apps', 'platform', 'platform-providers'] as const;
export type AppProject = (typeof APP_PROJECTS)[number];

/** The credential-coverage gate (WI-1077): advisory `present`, strict `confirmed`. */
export const COVERAGE_GATES = ['present', 'confirmed'] as const;
export type CoverageGate = (typeof COVERAGE_GATES)[number];

/** Where the source facts come from: a typed URL, or a checkout read through the port. */
export const SOURCE_KINDS = ['remote', 'local'] as const;
export type SourceKind = (typeof SOURCE_KINDS)[number];

/**
 * The exact editable arguments a review request carries — what the operator set on the
 * two steps, trimmed, and nothing else: no target (the route binds the target it opened
 * the wizard for), no derived Argo object name, no origin stamp. The review/execute path
 * (WI-1075) is the one that derives and writes.
 */
export interface AddAppReviewArgs {
  /** The repository Argo CD clones (`spec.source.repoURL`). */
  readonly repoUrl: string;
  /** The branch, tag or SHA the registration tracks (`spec.source.targetRevision`). */
  readonly revision: string;
  /** The in-repo directory, as typed; empty is the repository root. */
  readonly sourcePath: string;
  /** The logical application name, stamped as the `apprafter.io/application` label. */
  readonly logicalName: string;
  /** The AppProject the registration lands in (`spec.project`). */
  readonly project: AppProject;
  /** The destination namespace (`spec.destination.namespace`). */
  readonly namespace: string;
  /** The deploy environment (ADR 0044); `null` is a base-only deploy. */
  readonly env: string | null;
  /** The coverage gate the operator chose for this registration. */
  readonly gate: CoverageGate;
}

/** One checkout's observed git facts, as the port read them. Absent is `null`, never a guess. */
export interface CheckoutFacts {
  /** The origin URL, normalised and presentable (any embedded login cut). */
  readonly repoUrl: string | null;
  /** The app name the URL suggests (the basename convention), `null` with the URL. */
  readonly name: string | null;
  /** The branch `HEAD` names, `null` when HEAD is detached — never "main" on its own. */
  readonly revision: string | null;
  /** HEAD named no branch while the directory IS a work tree. */
  readonly detachedHead: boolean;
  /** The directory's path relative to the work-tree root, `"/"` at the root. */
  readonly relativePath: string | null;
}

/** Why no facts could be read at all — about the tool, never folded into absent facts. */
export type CheckoutUnavailableWhy = 'no-git' | 'unrunnable';

/**
 * The port's whole answer: the facts, or why the tool could not read. Cancellation is the
 * port's own affair — the wizard retires late answers by generation, so a port need not
 * cancel; a late answer simply lands nowhere.
 */
export type CheckoutRead =
  | { readonly kind: 'facts'; readonly facts: CheckoutFacts }
  | {
      readonly kind: 'unavailable';
      readonly why: CheckoutUnavailableWhy;
      readonly detail?: string;
    };

/**
 * The owner's source-inspection port (WI-1082): read ONE checkout directory's git facts.
 * The wizard calls it with the checkout path the operator entered, once per deliberate
 * read (leaving the field, choosing the local branch with a path already entered, Try
 * again) — never speculatively, never on a timer. The owner adapts the real client's read
 * (WI-1081) onto this; a test passes its own. No other filesystem or opener capability
 * crosses this boundary, in either direction.
 */
export type SourceInspect = (path: string) => Promise<CheckoutRead>;

/** What a wizard field remembers about its text: the value, and who last set it. */
export interface FieldDraft {
  readonly text: string;
  /** `untouched`: never written; `operator`: typed by hand; `observed`: from the checkout. */
  readonly origin: 'untouched' | 'operator' | 'observed';
}

const DNS_LABEL = /^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/;
/** Kubernetes' DNS-1123 label bound (a namespace, an application name). */
const DNS_LABEL_MAX = 63;

/** The one name rule both k8s names here follow: a non-empty lowercase DNS label. */
export type DnsNameProblem = 'empty' | 'too_long' | 'invalid_char' | 'edge_dash';

export function dnsNameProblem(value: string): DnsNameProblem | null {
  if (value === '') return 'empty';
  if (value.length > DNS_LABEL_MAX) return 'too_long';
  if (value.startsWith('-') || value.endsWith('-')) return 'edge_dash';
  if (!DNS_LABEL.test(value)) return 'invalid_char';
  return null;
}

export function dnsNameMessage(problem: DnsNameProblem | null): string | null {
  switch (problem) {
    case null:
      return null;
    case 'empty':
      return 'Enter a name.';
    case 'too_long':
      return `At most ${DNS_LABEL_MAX} characters.`;
    case 'invalid_char':
      return 'Lowercase letters, digits and dashes only.';
    case 'edge_dash':
      return 'No dash at the start or the end.';
  }
}

/** A repository URL is the review's and core's to judge; here only emptiness blocks Next. */
export const repoUrlProblem = (value: string): 'empty' | null => (value === '' ? 'empty' : null);
/** A revision (branch, tag or SHA) must be named; the core resolves it. */
export const revisionProblem = (value: string): 'empty' | null => (value === '' ? 'empty' : null);

/**
 * The review request the draft builds, or `null` while any required field is wrong. The
 * ONE place draft text becomes transport values: trimmed, a blank environment folded to
 * `null` (base deploy), the source path kept as typed (the core normalises `/` and
 * leading slashes to Argo CD's relative shape).
 */
export function reviewArgsOf(draft: {
  readonly repoUrl: FieldDraft;
  readonly revision: FieldDraft;
  readonly sourcePath: FieldDraft;
  readonly logicalName: FieldDraft;
  readonly namespace: FieldDraft;
  readonly env: FieldDraft;
  readonly project: AppProject;
  readonly gate: CoverageGate;
}): AddAppReviewArgs | null {
  const repoUrl = draft.repoUrl.text.trim();
  const revision = draft.revision.text.trim();
  const logicalName = draft.logicalName.text.trim();
  const namespace = draft.namespace.text.trim();
  if (
    repoUrlProblem(repoUrl) !== null ||
    revisionProblem(revision) !== null ||
    dnsNameProblem(logicalName) !== null ||
    dnsNameProblem(namespace) !== null
  ) {
    return null;
  }
  const env = draft.env.text.trim();
  return {
    repoUrl,
    revision,
    sourcePath: draft.sourcePath.text.trim(),
    logicalName,
    namespace,
    env: env === '' ? null : env,
    project: draft.project,
    gate: draft.gate,
  };
}
