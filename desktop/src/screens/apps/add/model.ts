// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's shared shapes (WI-1082, wired to the real read in
// WI-1088): the exact editable arguments a review request carries, the choices a step
// offers (AppProject, coverage gate, the Git reachability probe), the owner's
// source-inspection port — ONE folder's Git half beside its manifest half, each kept
// apart, with the ask's own cancel — and the little validation a step does before it
// lets Next on. This module runs nothing: no invoke, no opener, no filesystem — the
// shapes are the component's own contract, deliberately NOT the IPC's (WI-1081 owns
// that client; `adapter.ts` maps it onto `SourceInspect`). Transport values are built
// only when Review is pressed (`reviewArgsOf`); the wizard's draft keeps raw text,
// never these.
//
// The port's Git answer mirrors the core's checkout read (apps/source.rs) in meaning,
// not in wire shape; its manifest answer mirrors the core's selected-manifest read
// (apps/manifest_source.rs). The two halves of one native read land whole and
// together, but never fold into each other: a missing `cue` does not erase a Git
// branch, and a missing Git does not erase the manifest's verdict. Every absent fact
// is `null` — never a guessed default — and a read that could not happen at all is
// kept apart from an absent fact, so a client never renders a tool failure as a fact
// about the checkout or the manifest. None of this is app validation: a namespace
// read is the pickers' preselect, never a 'manifest validated' claim.

/**
 * The AppProject a registration lands in (`spec.project`): the CLI wizard's three
 * presets (`APP_PROJECTS`) beside any custom, CLI-compatible name the operator
 * types — validated as a Kubernetes identifier (a DNS-1123 label) before the
 * review may start, the same rule the form's other identities and the native gate
 * hold. A plain string, not a closed union: an AppProject is the operator's own.
 */
export const APP_PROJECTS = ['apps', 'platform', 'platform-providers'] as const;
export type AppProject = string;

/** The credential-coverage gate (WI-1077): advisory `present`, strict `confirmed`. */
export const COVERAGE_GATES = ['present', 'confirmed'] as const;
export type CoverageGate = (typeof COVERAGE_GATES)[number];

/** Where the source facts come from: a typed URL, or a checkout read through the port. */
export const SOURCE_KINDS = ['remote', 'local'] as const;
export type SourceKind = (typeof SOURCE_KINDS)[number];

/**
 * The Git reachability choice the review carries (WI-1088): the CLI `app add`'s
 * default probe — `git ls-remote` must answer before anything writes — against the
 * explicit skip its `--no-ping` flag buys. The native review/execute adapter (the
 * owner's, WI-1075) maps `skip` onto that flag; the choice reaches review as an
 * editable argument, and the wizard itself never contacts a repository.
 */
export const GIT_PROBES = ['probe', 'skip'] as const;
export type GitProbeChoice = (typeof GIT_PROBES)[number];

/**
 * The exact editable arguments a review request carries — what the operator set on the
 * two steps, trimmed, and nothing else: no target (the route binds the target it opened
 * the wizard for), no derived Argo object name, no origin stamp. The review/execute path
 * (WI-1075) is the one that derives and writes. The EXACT source selection rides too,
 * so the owning route can validate it against the facts this wizard read: the mode,
 * the selected checkout folder (`null` for the remote branch or no folder), the named
 * remote the local read asked (`null` is the native `origin` default; always `null` on
 * the remote branch), and the Git-check choice.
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
  /**
   * The AppProject the registration lands in (`spec.project`): a preset or a
   * custom, Kubernetes-identifier-shaped name the operator typed.
   */
  readonly project: AppProject;
  /** The destination namespace (`spec.destination.namespace`). */
  readonly namespace: string;
  /** The deploy environment (ADR 0044); `null` is a base-only deploy. */
  readonly env: string | null;
  /** The coverage gate the operator chose for this registration. */
  readonly gate: CoverageGate;
  /** Whether the native path runs the CLI's Git reachability probe before writing. */
  readonly gitProbe: GitProbeChoice;
  /** Where the source facts come from: a typed URL, or the local checkout. */
  readonly sourceKind: SourceKind;
  /** The exact selected checkout folder the facts were read for; `null` when remote. */
  readonly localPath: string | null;
  /** The named remote the local read asked; `null` is the `origin` default. */
  readonly localRemote: string | null;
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

/** Why no Git facts could be read at all — about the tool, never folded into absent facts. */
export type CheckoutUnavailableWhy = 'no-git' | 'unrunnable';

/**
 * The Git half's whole answer: the facts, or why the tool could not read. A cancelled
 * native read never becomes an answer here — it is the ask's rejection, and the
 * generation rules drop it whole.
 */
export type CheckoutRead =
  | { readonly kind: 'facts'; readonly facts: CheckoutFacts }
  | {
      readonly kind: 'unavailable';
      readonly why: CheckoutUnavailableWhy;
      readonly detail?: string;
    };

/** The manifest half's picker facts (WI-1079): the namespace preselect and the env options. */
export interface ManifestFacts {
  /**
   * `metadata.namespace` of the workload, when the manifest declares one; `null`
   * inherits the registration's destination namespace (ADR 0062).
   */
  readonly namespace: string | null;
  /** `spec.environments` keys, sorted. EMPTY IS BASE-ONLY — a successful read, never a failure. */
  readonly environments: readonly string[];
}

/** Why a present manifest cannot be read or evaluated — the wire's closed why, kebab-cased. */
export type ManifestUnreadableWhy =
  | 'link-out-of-selection'
  | 'unreadable-input'
  | 'empty-bundle'
  | 'cue-unavailable'
  | 'cue-failed'
  | 'cue-timed-out';

/** Why the manifest read could not run at all — a missing tool, an unusable selection. */
export type ManifestUnavailableWhy = 'no-cue' | 'invalid-selection' | 'unreadable-folder';

/**
 * The manifest half's whole answer, kept apart from the Git half: the two picker facts,
 * the three honest non-fact verdicts (`missing` — and ONLY it — may invite a scaffold;
 * `no-workload` never does, the source is present; `unreadable` never does, nothing
 * failed), or why the read could not run at all.
 */
export type ManifestRead =
  | { readonly kind: 'facts'; readonly facts: ManifestFacts }
  | { readonly kind: 'missing' }
  | { readonly kind: 'no-workload' }
  | { readonly kind: 'unreadable'; readonly why: ManifestUnreadableWhy }
  | { readonly kind: 'unavailable'; readonly why: ManifestUnavailableWhy };

/**
 * The whole typed answer of ONE inspection: the Git half beside the manifest half,
 * never folded — each half stands on its own when the other could not answer.
 */
export interface SourceRead {
  readonly git: CheckoutRead;
  readonly manifest: ManifestRead;
}

/**
 * One ask the wizard owns until its answer lands or the ask is retired. `cancel` is
 * the port's own cancellation: the wizard calls it when the ask stops being current
 * (a folder or remote edit, a source switch, a newer ask, the mount going away), and
 * the port gives the native read's id up through the owner's `read_cancel`. A late
 * answer of a cancelled ask is still dropped whole by the draft's generations.
 */
export interface SourceInspectAsk {
  readonly answer: Promise<SourceRead>;
  readonly cancel: () => void;
}

/**
 * The owner's source-inspection port (WI-1082, made real in WI-1088): read ONE checkout
 * directory — keyed by the exact folder and the named remote (`null` is the native
 * `origin` default), once per deliberate read (leaving the field, choosing the local
 * branch with a path already entered, Try again) — never speculatively, never on a
 * timer. The owner adapts the real client's read (WI-1081) onto this; a test passes its
 * own. No other filesystem or opener capability crosses this boundary, in either
 * direction.
 */
export type SourceInspect = (path: string, remote: string | null) => SourceInspectAsk;

/**
 * The owner's actual native generator entry (WI-1089/WI-1091 own the generator's modal,
 * consent and results — this type is only the form's way in, not those DTOs): asked with
 * THIS wizard's exact currently selected folder and a ONE-USE reinspection callback bound
 * to that exact form selection. When the generator actually wrote a file (a partial
 * result included), it may call the callback ONCE to ask the form's existing inspection
 * port for a fresh read of the same folder and remote; a dismissal with no write calls
 * nothing. The callback is no new capability — no additional command or permission, only
 * today's owned `addSourceInspect` — and it answers only while its selection still is:
 * a retired selection (folder or named remote edited — A→B→A included —, a source
 * switch, a newer read), a gone mount or a frame held still re-reads nothing.
 */
export type GenerateEntry = (path: string, reinspect: () => void) => void;

/** What a wizard field remembers about its text: the value, and who last set it. */
export interface FieldDraft {
  readonly text: string;
  /**
   * `untouched`: never written; `operator`: typed by hand; `observed`: from the
   * checkout or the manifest; `default`: the CLI's standing default for a remote
   * input, prefilled and editable — clearly a default, never an observed fact.
   */
  readonly origin: 'untouched' | 'operator' | 'observed' | 'default';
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

/** A Kubernetes object name bound (an AppProject): 253 characters in all. */
const DNS_SUBDOMAIN_MAX = 253;

/**
 * Why an AppProject name is unusable — the Kubernetes OBJECT name rule the native
 * gate holds `spec.project` to (the core's `apps::is_dns_subdomain`, mirrored): an
 * RFC 1123 subdomain of dot-separated DNS-1123 labels, 253 characters in all. Not
 * the label rule — dots are part of the actual shape, and refusing them here would
 * be an extra restriction the cluster does not have.
 */
export type ProjectNameProblem =
  | 'empty'
  | 'too_long'
  | 'segment_too_long'
  | 'edge_dot'
  | 'edge_dash'
  | 'invalid_char';

export function projectNameProblem(value: string): ProjectNameProblem | null {
  if (value === '') return 'empty';
  if (value.length > DNS_SUBDOMAIN_MAX) return 'too_long';
  for (const segment of value.split('.')) {
    if (segment === '') return 'edge_dot';
    if (segment.length > DNS_LABEL_MAX) return 'segment_too_long';
    if (segment.startsWith('-') || segment.endsWith('-')) return 'edge_dash';
    if (!DNS_LABEL.test(segment)) return 'invalid_char';
  }
  return null;
}

export function projectNameMessage(problem: ProjectNameProblem | null): string | null {
  switch (problem) {
    case null:
      return null;
    case 'empty':
      return 'Enter a name.';
    case 'too_long':
      return `At most ${DNS_SUBDOMAIN_MAX} characters.`;
    case 'segment_too_long':
      return `Each part between dots is at most ${DNS_LABEL_MAX} characters.`;
    case 'edge_dot':
      return 'No dot at the start or the end, and none doubled.';
    case 'edge_dash':
      return 'No dash at the start or the end.';
    case 'invalid_char':
      return 'Lowercase letters, digits, dashes and dots only.';
  }
}

/** A repository URL is the review's and core's to judge; here only emptiness blocks Next. */
export const repoUrlProblem = (value: string): 'empty' | null => (value === '' ? 'empty' : null);
/** A revision (branch, tag or SHA) must be named; the core resolves it. */
export const revisionProblem = (value: string): 'empty' | null => (value === '' ? 'empty' : null);

/**
 * The CLI wizard's suggested logical name for a typed URL (the core's
 * `derive_app_name`): the basename convention — `.git` cut, the last path segment
 * kept, every other character a dash, trimmed and lowercased, `app` when nothing
 * survives. `null` for a blank URL: no suggestion from nothing.
 */
export function suggestedNameOf(repoUrl: string): string | null {
  const url = repoUrl.trim();
  if (url === '') return null;
  const stripped = url.endsWith('.git') ? url.slice(0, -'.git'.length) : url;
  const lastSegment = stripped.split('/').pop() ?? '';
  const cleaned = lastSegment.replace(/[^a-zA-Z0-9-]/g, '-');
  const trimmed = cleaned.replace(/^-+|-+$/g, '');
  return trimmed === '' ? 'app' : trimmed.toLowerCase();
}

/**
 * The local Generate form's suggested application name (WI-1091): the selected folder's
 * basename through the same convention as `suggestedNameOf` — every other character a
 * dash, trimmed and lowercased, `app` when nothing survives. `null` for a path with no
 * basename (a root, or a bare separator run): no suggestion from nothing.
 */
export function suggestedFolderNameOf(folder: string): string | null {
  const base =
    folder
      .trim()
      .replace(/[/\\]+$/, '')
      .split(/[/\\]/)
      .pop() ?? '';
  return suggestedNameOf(base);
}

/**
 * The exact Argo CD registration name the native prepare derives (WI-1162): the logical
 * name alone for a base deploy, `<name>-<env>` when a deploy environment is carried —
 * never typed twice, never guessed elsewhere. The steps show it BEFORE anything
 * confirms, so `<name>` and `<name>-<env>` can never be mistaken for each other.
 */
export function registrationNameOf(logicalName: string, env: string | null): string {
  return env === null ? logicalName : `${logicalName}-${env}`;
}

/**
 * The exact registration a confirmed review would make (WI-1164): the selected target,
 * the derived Argo CD Application name (`registrationNameOf`) and the reviewed
 * AppProject — the three facts an exact readback in that scope needs, carried through
 * the created toast and the uncertain verdict's Check Applications alike. Plain data:
 * the flow builds it once at the review, and the host reads with it, never re-derives.
 */
export interface RegistrationReadback {
  /** The selected target the registration was prepared against. */
  readonly target: string;
  /** The derived Argo CD Application name (`<name>` / `<name>-<env>`). */
  readonly registration: string;
  /** The reviewed AppProject the registration lands in. */
  readonly project: string;
}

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
  /** The effective AppProject: a preset, or the custom name as typed. */
  readonly project: AppProject;
  readonly gate: CoverageGate;
  readonly gitProbe: GitProbeChoice;
  readonly sourceKind: SourceKind;
  readonly localPath: string;
  readonly localRemote: string;
}): AddAppReviewArgs | null {
  const repoUrl = draft.repoUrl.text.trim();
  const revision = draft.revision.text.trim();
  const logicalName = draft.logicalName.text.trim();
  const namespace = draft.namespace.text.trim();
  const project = draft.project.trim();
  if (
    repoUrlProblem(repoUrl) !== null ||
    revisionProblem(revision) !== null ||
    dnsNameProblem(logicalName) !== null ||
    dnsNameProblem(namespace) !== null ||
    projectNameProblem(project) !== null
  ) {
    return null;
  }
  const env = draft.env.text.trim();
  const localPath = draft.localPath.trim();
  const localRemote = draft.localRemote.trim();
  return {
    repoUrl,
    revision,
    sourcePath: draft.sourcePath.text.trim(),
    logicalName,
    namespace,
    env: env === '' ? null : env,
    project,
    gate: draft.gate,
    gitProbe: draft.gitProbe,
    // The exact selection, as the route will validate it: the folder and the named
    // remote belong to the local branch only; `null` is no selection / the origin
    // default, never a guess.
    sourceKind: draft.sourceKind,
    localPath: draft.sourceKind === 'local' && localPath !== '' ? localPath : null,
    localRemote: draft.sourceKind === 'local' && localRemote !== '' ? localRemote : null,
  };
}
