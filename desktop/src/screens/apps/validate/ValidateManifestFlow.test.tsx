// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The mounted Validate panel (WI-1132) over fake wires that answer the typed door's own
// shapes (generated/SelectedValidation): the ask carries the exact trimmed selection and an
// owner-allocated id, a valid answer shows the whole roster beside the exact files/scope
// evaluated (a roster of zero said as VALID, undeclared facts as their own words), an
// invalid one shows the tool's findings verbatim with the line breaks preserved, and the
// ends that are not verdicts — missing manifest, missing cue (with the install route only
// where the host wired one), an unreadable input, a cancelled run, a refused read — each
// answer in their own words. The ownership rules are proven on the panel's own controls:
// the Cancel press gives the id up exactly once and the cancelled end is its own verdict,
// a path edit retires the read and clears what it answered, a late answer of a retired or
// superseded ask lands nowhere, and closing the panel cancels the ask it owned. No IPC, no
// mock client: the wires are the boundary, exactly as the hosts hand them over.
import { afterEach, describe, expect, mock, test } from 'bun:test';
import { cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { ReadId } from '../../../ipc/generated/ReadId';
import type { SelectedValidation } from '../../../ipc/generated/SelectedValidation';
import type { UiError } from '../../../ipc/generated/UiError';
import type { ValidateWires } from './port';
import { ValidateManifestFlow } from './ValidateManifestFlow';

interface FakeAsk {
  readonly path: string;
  readonly readId: ReadId;
  readonly resolve: (validation: SelectedValidation) => void;
  readonly reject: (reason: unknown) => void;
}

interface Harness {
  readonly wires: ValidateWires;
  /** Every started ask, in order, still pending until the test settles it. */
  readonly asks: FakeAsk[];
  /** The ids given up through read_cancel, in order. */
  readonly cancels: ReadId[];
}

/** Fake wires with the real port's shape: ids from one counter, cancels recorded. */
const harness = (): Harness => {
  const asks: FakeAsk[] = [];
  const cancels: ReadId[] = [];
  let next: ReadId = 1;
  const wires: ValidateWires = {
    appValidate: (path, readId) =>
      new Promise<SelectedValidation>((resolve, reject) => {
        asks.push({ path, readId, resolve, reject });
      }),
    readCancel: (readId) => {
      cancels.push(readId);
      return Promise.resolve();
    },
    nextReadId: () => next++,
    onCancelError: () => undefined,
  };
  return { wires, asks, cancels };
};

const cancelledError = (): UiError => ({
  code: CORE_ERROR_CODES.OP_CANCELLED,
  message: 'operation cancelled',
  help: null,
  causes: [],
  fields: {},
});

const refusedError = (message: string): UiError => ({
  code: null,
  message,
  help: null,
  causes: [],
  fields: {},
});

const VALID_TWO: SelectedValidation = {
  kind: 'valid',
  scope: { kind: 'project_package', files: ['apprafter.cue', 'environments.cue'] },
  roster: [
    {
      key: 'landing',
      name: 'landing',
      namespace: 'web',
      environment: 'prod',
      environments: ['dev', 'prod'],
    },
    { key: '(package scope)', name: '', namespace: 'web', environment: '', environments: [] },
  ],
};

const INVALID_FOUR: SelectedValidation = {
  kind: 'invalid',
  scope: { kind: 'single_file', files: ['landing.cue'] },
  findings: [
    'landing.cue:4:5: field replicas does not exist',
    'landing.cue:9:3: image.tag conflicts with the digest pin',
    'landing.cue:12:10: environment "stag" is not declared',
    'landing.cue:2:1: metadata.name unset for (package scope)',
  ],
};

const VALID_EMPTY: SelectedValidation = {
  kind: 'valid',
  scope: { kind: 'package_folder', files: ['workload.cue'] },
  roster: [],
};

const renderFlow = (
  h: Harness,
  props: { readonly onInstallHint?: () => void; readonly onClose?: () => void } = {},
): { readonly container: HTMLElement } =>
  render(
    <ValidateManifestFlow
      wires={h.wires}
      {...(props.onInstallHint !== undefined && { onInstallHint: props.onInstallHint })}
      onClose={props.onClose ?? mock(() => undefined)}
    />,
  );

const typeAndValidate = async (
  user: ReturnType<typeof userEvent.setup>,
  path: string,
): Promise<void> => {
  await user.type(screen.getByLabelText('Project, package folder, or .cue file'), path);
  await user.click(screen.getByRole('button', { name: 'Validate' }));
};

afterEach(() => {
  cleanup();
});

describe('the Validate panel verdicts (WI-1132)', () => {
  test('a valid two-workload project answers its roster beside the exact scope', async () => {
    const h = harness();
    const user = userEvent.setup();
    renderFlow(h);
    // No selection, no ask: the entry is disabled, nothing reads on a keystroke.
    expect((screen.getByRole('button', { name: 'Validate' }) as HTMLButtonElement).disabled).toBe(
      true,
    );
    expect(h.asks).toHaveLength(0);
    await typeAndValidate(user, ' /home/me/src/acme/app ');
    // The exact trimmed selection is the whole ask, on an owner-allocated id; while it
    // runs, the Validate entry is the reader's Cancel, never a second submit.
    expect(h.asks).toHaveLength(1);
    expect(h.asks[0]?.path).toBe('/home/me/src/acme/app');
    expect(h.asks[0]?.readId).toBe(1);
    expect(screen.getByText('Validating /home/me/src/acme/app…')).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Validate' })).toBeNull();
    h.asks[0]?.resolve(VALID_TWO);
    expect(await screen.findByText('Valid — 2 workloads')).toBeDefined();
    expect(
      screen.getByText(
        'Evaluated 2 files — the project’s apprafter package: apprafter.cue, environments.cue.',
      ),
    ).toBeDefined();
    const roster = screen.getByRole('table', { name: 'Workloads' });
    expect(within(roster).getAllByRole('row')).toHaveLength(3); // header + the two answers
    // The key and the name are the same declared fact here: two cells carry 'landing'.
    expect(within(roster).getAllByRole('cell', { name: 'landing' })).toHaveLength(2);
    // An undeclared fact is its own word, never an invention; a base-only workload says so.
    expect(within(roster).getByRole('cell', { name: '(not declared)' })).toBeDefined();
    expect(within(roster).getAllByRole('cell', { name: '(base)' })).toHaveLength(2);
    expect(within(roster).getByRole('cell', { name: 'dev, prod' })).toBeDefined();
  });

  test('an explicit one-file scope with four findings shows them verbatim, breaks preserved', async () => {
    const h = harness();
    const user = userEvent.setup();
    const { container } = renderFlow(h);
    await typeAndValidate(user, '/picked/landing.cue');
    h.asks[0]?.resolve(INVALID_FOUR);
    expect(await screen.findByText('Not valid — 4 findings')).toBeDefined();
    expect(
      screen.getByText('Evaluated 1 file — the single selected file: landing.cue.'),
    ).toBeDefined();
    // The tool's exact findings, one per line, selectable text, nothing re-worded.
    const findings = container.querySelector('pre');
    expect(findings?.textContent).toBe(INVALID_FOUR.findings.join('\n'));
  });

  test('a valid supporting CUE with zero workloads is valid — never a missing manifest', async () => {
    const h = harness();
    const user = userEvent.setup();
    renderFlow(h);
    await typeAndValidate(user, '/picked/workload.cue');
    h.asks[0]?.resolve(VALID_EMPTY);
    expect(await screen.findByText('Valid — the bundle declares no workloads')).toBeDefined();
    expect(
      screen.getByText('Evaluated 1 file — the package folder’s own CUE: workload.cue.'),
    ).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('a missing manifest at the chosen path is its own fact, not a verdict of another kind', async () => {
    const h = harness();
    const user = userEvent.setup();
    renderFlow(h);
    await typeAndValidate(user, '/picked/empty');
    h.asks[0]?.resolve({ kind: 'missing' });
    expect(await screen.findByText('Nothing manifest-like here')).toBeDefined();
    expect(
      screen.getByText(
        'No CUE manifest was found at /picked/empty, so there was nothing to evaluate.',
      ),
    ).toBeDefined();
  });

  test('a missing cue is its own outcome, with the install route only where the host wired one', async () => {
    const h = harness();
    const user = userEvent.setup();
    const onInstallHint = mock(() => undefined);
    renderFlow(h, { onInstallHint });
    await typeAndValidate(user, '/picked/landing');
    h.asks[0]?.resolve({ kind: 'unreadable', why: 'cue_unavailable' });
    expect(await screen.findByText('cue is missing')).toBeDefined();
    expect(
      screen.getByText('cue is not available on this machine, so the selection was not evaluated.'),
    ).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Install cue…' }));
    expect(onInstallHint).toHaveBeenCalledTimes(1);
    // Another unreadable input is a DIFFERENT outcome, and advertises no install route.
    await user.type(screen.getByLabelText('Project, package folder, or .cue file'), 'x');
    await user.click(screen.getByRole('button', { name: 'Validate' }));
    h.asks[1]?.resolve({ kind: 'unreadable', why: 'unreadable_input' });
    expect(await screen.findByText('The selection could not be evaluated')).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Install cue…' })).toBeNull();
  });

  test('the typed cue_not_found refusal carries its real install help verbatim, with the route where wired', async () => {
    const h = harness();
    const user = userEvent.setup();
    const onInstallHint = mock(() => undefined);
    renderFlow(h, { onInstallHint });
    await typeAndValidate(user, '/picked/landing');
    // The REAL door's missing-tool end is a REJECTION with this typed code and a nonempty
    // help — never an `unreadable` verdict. The typed error is carried whole.
    h.asks[0]?.reject({
      code: CORE_ERROR_CODES.ENV_CUE_NOT_FOUND,
      message: 'cue is not on PATH for this user.',
      help: 'Install cue from https://cue-lang.org/docs/install/ or with your package manager.',
      causes: [],
      fields: {},
    });
    expect(await screen.findByText('cue is missing')).toBeDefined();
    expect(screen.getByText('cue is not on PATH for this user.')).toBeDefined();
    expect(
      screen.getByText(
        'Install cue from https://cue-lang.org/docs/install/ or with your package manager.',
      ),
    ).toBeDefined();
    // The route is the error's own action mapping, not a guess: the toolchain flow.
    await user.click(screen.getByRole('button', { name: 'Show the toolchain' }));
    expect(onInstallHint).toHaveBeenCalledTimes(1);
    expect(screen.queryByText('The validation could not run')).toBeNull();
    // Without a wired route the same outcome advertises nothing it cannot make.
    cleanup();
    const bare = harness();
    renderFlow(bare);
    await typeAndValidate(user, '/picked/landing');
    bare.asks[0]?.reject({
      code: CORE_ERROR_CODES.ENV_CUE_NOT_FOUND,
      message: 'cue is not on PATH for this user.',
      help: 'Install cue from https://cue-lang.org/docs/install/ or with your package manager.',
      causes: [],
      fields: {},
    });
    expect(await screen.findByText('cue is missing')).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Show the toolchain' })).toBeNull();
  });

  test('a refused read is its own words, and a cancelled run is distinct from every verdict', async () => {
    const h = harness();
    const user = userEvent.setup();
    renderFlow(h);
    await typeAndValidate(user, '/picked/landing');
    h.asks[0]?.reject(refusedError('synthetic refusal'));
    expect(await screen.findByText('The validation could not run')).toBeDefined();
    expect(screen.getByText('synthetic refusal')).toBeDefined();
    // The next run is cancelled by the panel's own control: an ended read's id is never
    // cancelled, the running one is given up once, and the cancelled end is said as a
    // cancelled end — never as a refusal and never as a verdict of the manifest.
    await user.type(screen.getByLabelText('Project, package folder, or .cue file'), 'x');
    await user.click(screen.getByRole('button', { name: 'Validate' }));
    expect(h.cancels).toEqual([]);
    await user.click(screen.getByRole('button', { name: 'Cancel validation' }));
    expect(h.cancels).toEqual([2]);
    h.asks[1]?.reject(cancelledError());
    expect(await screen.findByText('Cancelled')).toBeDefined();
    expect(
      screen.getByText(
        'The validation of /picked/landingx was stopped before it could answer: there is no validation verdict. Your project files were not changed.',
      ),
    ).toBeDefined();
    expect(screen.queryByText('synthetic refusal')).toBeNull();
  });
});

describe('the Validate panel ask ownership (WI-1132)', () => {
  test('a path edit retires the in-flight read; its late answer lands nowhere', async () => {
    const h = harness();
    const user = userEvent.setup();
    renderFlow(h);
    await typeAndValidate(user, '/picked/landing');
    // The edit retires the read about the old selection: the id is given up once, the
    // reading line goes with it, and no verdict of the retired ask can ever show.
    await user.type(screen.getByLabelText('Project, package folder, or .cue file'), '-new');
    expect(h.cancels).toEqual([1]);
    expect(screen.queryByText('Validating /picked/landing…')).toBeNull();
    // A second ask is the newer selection: the first ask's LATE answer never replaces it.
    await user.click(screen.getByRole('button', { name: 'Validate' }));
    expect(h.asks).toHaveLength(2);
    expect(h.asks[1]?.path).toBe('/picked/landing-new');
    expect(h.asks[1]?.readId).toBe(2);
    h.asks[0]?.resolve({
      kind: 'valid',
      scope: { kind: 'project_package', files: ['late.cue'] },
      roster: [{ key: 'late', name: 'late', namespace: 'old', environment: '', environments: [] }],
    });
    expect(await screen.findByText('Validating /picked/landing-new…')).toBeDefined();
    expect(screen.queryByRole('table', { name: 'Workloads' })).toBeNull();
    h.asks[1]?.resolve({
      kind: 'valid',
      scope: { kind: 'project_package', files: ['current.cue'] },
      roster: [
        { key: 'current', name: 'current', namespace: 'web', environment: '', environments: [] },
      ],
    });
    expect(await screen.findByText('Valid — 1 workload')).toBeDefined();
    expect(
      screen.getByText('Evaluated 1 file — the project’s apprafter package: current.cue.'),
    ).toBeDefined();
    // Exact roster row facts: the current answer's key/name (identical strings — two
    // cells) and its namespace, with the retired ask's row nowhere.
    expect(screen.getAllByRole('cell', { name: 'current' })).toHaveLength(2);
    expect(screen.getByRole('cell', { name: 'web' })).toBeDefined();
    // The undeclared environment and the empty declared set both say (base): two cells.
    expect(screen.getAllByRole('cell', { name: '(base)' })).toHaveLength(2);
    expect(screen.queryByRole('cell', { name: 'late' })).toBeNull();
    expect(screen.queryByRole('cell', { name: 'old' })).toBeNull();
    expect(h.cancels).toEqual([1]);
  });

  test('a path edit after an answered read clears the verdict and cancels nothing', async () => {
    const h = harness();
    const user = userEvent.setup();
    renderFlow(h);
    await typeAndValidate(user, '/picked/landing');
    h.asks[0]?.resolve(VALID_TWO);
    expect(await screen.findByText('Valid — 2 workloads')).toBeDefined();
    // The read ended by answering: the edit retires nothing (there is nothing in flight)
    // and clears the verdict that named the old path.
    await user.type(screen.getByLabelText('Project, package folder, or .cue file'), '-new');
    expect(screen.queryByText('Valid — 2 workloads')).toBeNull();
    expect(h.cancels).toEqual([]);
  });

  test('closing the panel retires the ask it owned, exactly once', async () => {
    const h = harness();
    const user = userEvent.setup();
    const onClose = mock(() => undefined);
    renderFlow(h, { onClose });
    await typeAndValidate(user, '/picked/landing');
    expect(h.asks).toHaveLength(1);
    expect(h.cancels).toEqual([]);
    const footerClose = screen
      .getAllByRole('button', { name: 'Close' })
      .find((button) => button.textContent === 'Close');
    if (footerClose === undefined) throw new Error('the panel has no footer Close');
    await user.click(footerClose);
    expect(onClose).toHaveBeenCalledTimes(1);
    cleanup();
    // The unmount's last act: the owned id is given up once — and the late answer of the
    // retired ask has no panel to land in.
    expect(h.cancels).toEqual([1]);
    h.asks[0]?.resolve(VALID_TWO);
    expect(h.cancels).toEqual([1]);
  });
});
