// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The standalone Scaffold panel's verified receipt (WI-1167), as the operator sees it: the
// real panel mounted over fake wires (the port's own shape — no IPC of its own) and the
// mock plan engine, driven detect → review → confirmed run → `done` receipt. The receipt's
// Next steps must read the manifest's own generated `image:` field: a placeholder ref says
// edit and replace it, a derived ref says verify it against what CI publishes — and the
// two never swap. The validate / commit+push / register steps name the app's real doors.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, within } from '@testing-library/react';
import * as api from '../../../ipc/api';
import type { LocalScaffoldSuggestions } from '../../../ipc/generated/LocalScaffoldSuggestions';
import type { StandaloneScaffoldPlanned } from '../../../ipc/generated/StandaloneScaffoldPlanned';
import type { StandaloneScaffoldReview } from '../../../ipc/generated/StandaloneScaffoldReview';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../../ipc/heldPlans';
import { resetLifecycle } from '../../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../../ipc/mock';
import { resetOperations } from '../../../ipc/operations';
import { renderScreen } from '../../../test/screens';
import { settleIpc } from '../../../test/settle';
import type { ScaffoldWires } from './port';
import { ScaffoldFlow } from './ScaffoldFlow';

beforeEach(async () => {
  installMockIpc({ opDelayMs: 0 });
  await api.unlock();
});
afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  resetHeldPlans();
  resetLifecycle();
  clearMocks();
});

/** The template's own shape, tab-indented exactly as cli-core renders it. */
const bytes = (imageComment: string, imageLine: string): string =>
  [
    'package apprafter',
    '',
    'web: v1alpha1.#Application & {',
    '\tmetadata: {',
    '\t\tname: "web"',
    '\t}',
    '\tspec: base: {',
    imageComment,
    imageLine,
    '\t\treplicas: 1',
    '\t}',
    '}',
  ].join('\n');

const PLACEHOLDER_BYTES = bytes(
  '\t\t// TODO: replace `REPLACE-ME` with your registry owner / org and',
  '\t\timage: "ghcr.io/REPLACE-ME/web:latest"',
);
const DERIVED_BYTES = bytes(
  '\t\t// Derived from your git origin — VERIFY before relying on it.',
  '\t\timage: "ghcr.io/acme/web:latest"',
);

const REVIEW = (content: string): StandaloneScaffoldReview => ({
  project: '/p',
  apprafterDir: '/p/apprafter',
  destination: '/p/apprafter/Application.cue',
  content,
  runtimeSlug: 'bun',
  runtimeDisplay: 'Bun',
  port: 3000,
  name: 'web',
  namespace: 'apprafter',
  needs: [],
  gitignore: { gitignore: 'absent' },
});

const SUGGESTIONS: LocalScaffoldSuggestions = {
  detected: [{ runtime: 'bun', confidence: 'high', marker: 'bun.lock' }],
  runtimes: [{ runtime: 'bun', display: 'Bun' }],
  needs: ['pg', 'redis', 'disk'],
};

const doneResult = (content: string): JsonValue =>
  ({
    generate: 'done',
    outcome: {
      manifest: { manifest: 'created', path: '/p/apprafter/Application.cue', content },
      cleanup: { cleanup: 'absent' },
      gitignore: { gitignore: 'absent' },
    },
  }) as unknown as JsonValue;

/** Fake wires of the port's own shape: the run is a mock-engine plan answering `content`. */
const wiresOf = (content: string): ScaffoldWires => {
  let next = 100;
  return {
    addScaffoldSuggest: mock(() => Promise.resolve(SUGGESTIONS)),
    scaffoldPrepare: mock((): Promise<StandaloneScaffoldPlanned> => {
      const view = mockOps().registerPlan(
        {
          class: 'bounded',
          title: 'Generate the standalone manifest of web',
          target: null,
          changes: [
            {
              kind: 'LocalManifest',
              object: '/p/apprafter/Application.cue',
              action: 'create',
              detail: 'Bun · port 3000 · app web · namespace apprafter',
            },
          ],
        },
        { end: () => ({ result: doneResult(content) }) },
      );
      return Promise.resolve({
        standalone: 'ready',
        plan: { view, review: REVIEW(content) },
      });
    }),
    readCancel: mock(() => Promise.resolve()),
    nextReadId: (): number => ++next,
    onCancelError: mock(),
  };
};

/** Detect → choices (bun preselected) → review → confirmed run → the `done` receipt. */
const driveToReceipt = async (content: string): Promise<void> => {
  const user = renderScreen(<ScaffoldFlow wires={wiresOf(content)} auth={null} onClose={mock()} />);
  await user.type(screen.getByLabelText('Project folder'), '/p');
  await user.click(screen.getByRole('button', { name: 'Detect runtimes' }));
  await screen.findByText('Detected via bun.lock — strong match');
  await user.click(screen.getByRole('button', { name: 'Review the manifest' }));
  const confirm = await screen.findByRole('dialog', {
    name: 'Generate the standalone manifest of web',
  });
  await user.click(within(confirm).getByRole('button', { name: 'Generate manifest' }));
  await screen.findByText('The manifest is written and verified');
};

test('a verified placeholder receipt says to replace the placeholder in the image ref', async () => {
  await driveToReceipt(PLACEHOLDER_BYTES);
  expect(screen.getByText(/replace the REPLACE-ME placeholder in the image ref/)).toBeDefined();
  expect(screen.getByText(/it reads ghcr\.io\/REPLACE-ME\/web:latest/)).toBeDefined();
  // The receipt line and step 1 both name the written path.
  expect(screen.getAllByText(/\/p\/apprafter\/Application\.cue/).length).toBeGreaterThan(0);
  expect(screen.queryByText(/Verify the derived image ref/)).toBeNull();
  // The way on names the doors this app really has — and no commit or registration claim.
  expect(screen.getByText(/Validate manifest door/)).toBeDefined();
  expect(screen.getByText(/Add application/)).toBeDefined();
  expect(screen.getByText(/nothing here commits or pushes/)).toBeDefined();
});

test('a verified usable-image receipt says to verify the derived ref against what CI publishes', async () => {
  await driveToReceipt(DERIVED_BYTES);
  expect(screen.getByText(/Verify the derived image ref/)).toBeDefined();
  expect(screen.getByText(/it reads ghcr\.io\/acme\/web:latest/)).toBeDefined();
  expect(screen.getByText(/CI publishes/)).toBeDefined();
  expect(screen.queryByText(/replace the REPLACE-ME placeholder/)).toBeNull();
});
