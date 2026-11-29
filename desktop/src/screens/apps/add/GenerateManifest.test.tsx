// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The mounted LOCAL Generate modal's typed-end facts (WI-1091), over stub wires beside the
// real plan engine: the truthful partial `written_but_unverified` is distinguishable from a
// run-time `refused` — the partial names the file that now exists and asks the wizard's
// ONE-USE reinspection exactly ONCE, the refusal names no write and asks nothing, and
// neither retries (a spent held id refuses its second dispatch, and no registration is
// ever sent by Generate). The ownership regression: a READY prepare answer that lands
// after the modal went is given up in Rust at once — nobody can confirm it, and its
// op_execute is plan_not_found. The supervisor's real two-path WebView journey runs the
// ordinary user happy/cancel/register paths against the real disk.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import * as api from '../../../ipc/api';
import { DESKTOP_ERROR_CODES } from '../../../ipc/generated/errors';
import type { LocalScaffoldPlanned } from '../../../ipc/generated/LocalScaffoldPlanned';
import type { LocalScaffoldReview } from '../../../ipc/generated/LocalScaffoldReview';
import type { LocalScaffoldSuggestions } from '../../../ipc/generated/LocalScaffoldSuggestions';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../../ipc/heldPlans';
import { resetLifecycle } from '../../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../../ipc/mock';
import { resetOperations } from '../../../ipc/operations';
import { renderScreen } from '../../../test/screens';
import { settleIpc } from '../../../test/settle';
import { GenerateManifest } from './GenerateManifest';
import type { ScaffoldWires } from './scaffold';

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

/** The shared suggestions answer: bun detected strongly (the preselect), the closed set. */
const SUGGESTIONS: LocalScaffoldSuggestions = {
  detected: [{ runtime: 'bun', confidence: 'high', marker: 'bun.lock' }],
  runtimes: [
    { runtime: 'bun', display: 'Bun' },
    { runtime: 'go', display: 'Go' },
  ],
  needs: ['pg', 'redis'],
};

/** The reviewed facts a ready prepare holds, coherent with the stub's choices. */
const REVIEW: LocalScaffoldReview = {
  project: '/picked/landing',
  apprafterDir: '/picked/landing/apprafter',
  destination: '/picked/landing/apprafter/Application.cue',
  content: 'package apprafter\n\nname: "landing"\nnamespace: "apprafter"\nport: 3000\n',
  runtimeSlug: 'bun',
  runtimeDisplay: 'Bun',
  port: 3000,
  name: 'landing',
  namespace: 'apprafter',
  needs: ['pg'],
  gitignore: { gitignore: 'absent' },
};

const stubWires = (
  over: Partial<Pick<ScaffoldWires, 'addScaffoldSuggest' | 'addScaffoldPrepare'>> = {},
): ScaffoldWires => ({
  addScaffoldSuggest: over.addScaffoldSuggest ?? (() => Promise.resolve({ ...SUGGESTIONS })),
  addScaffoldPrepare:
    over.addScaffoldPrepare ?? (() => Promise.resolve({ ...SUGGESTIONS }) as never),
  readCancel: () => Promise.resolve(),
  nextReadId: (() => {
    let next = 700;
    return () => (next += 1);
  })(),
  onCancelError: (reason: unknown) => console.error('read_cancel failed:', reason),
});

/** A REAL single-use plan in the mock engine, whose run ends with `result`. */
const heldPlan = (result: JsonValue) =>
  mockOps().registerPlan(
    {
      class: 'bounded',
      title: 'Generate the local manifest of landing',
      changes: [
        {
          kind: 'LocalManifest',
          object: REVIEW.destination,
          action: 'create',
          detail: 'Bun · port 3000',
        },
      ],
      target: null,
    },
    { end: () => ({ result }) },
  );

/** The modal driven to its confirmed run's end through its own controls. */
const confirmGeneration = async (
  wires: ScaffoldWires,
  reinspect: () => void,
  onClose: () => void,
) => {
  const user = renderScreen(
    <GenerateManifest
      folder="/picked/landing"
      reinspect={reinspect}
      wires={wires}
      auth={null}
      onFailed={mock()}
      onClose={onClose}
    />,
  );
  // The strong detection is the preselect, the marker named; a weak one never chooses.
  await waitFor(() =>
    expect(screen.getByText('Detected via bun.lock — strong match')).toBeDefined(),
  );
  expect((screen.getByRole('radio', { name: 'Bun' }) as HTMLInputElement).checked).toBe(true);
  // The review shows the EXACT bytes and destination before anything is written.
  await user.click(screen.getByRole('button', { name: 'Review the manifest' }));
  await waitFor(() => expect(screen.getByText(/package apprafter/)).toBeDefined());
  expect(screen.getByText(/Writes/)).toBeDefined();
  await user.click(screen.getByRole('button', { name: 'Generate manifest' }));
  return user;
};

test('a truthful partial names the file and reinspects ONCE; the spent id never retries', async () => {
  const reinspect = mock(() => {});
  const onClose = mock();
  const inner = heldPlan({
    generate: 'written_but_unverified',
    path: REVIEW.destination,
    detail: 'the written file could not be reread',
    gitignore: {
      gitignore: 'failed',
      detail: 'not attempted — the manifest could not be verified',
    },
  } as unknown as JsonValue);
  const wires = stubWires({
    addScaffoldPrepare: () =>
      Promise.resolve({ scaffold: 'ready', plan: { view: inner, review: REVIEW } }),
  });
  const user = await confirmGeneration(wires, reinspect, onClose);
  // The partial is the verdict, never a success: the headline says what is NOT known —
  // and it STAYS after the confirm closes (the real-WebView regression: ConfirmDialog
  // closes after onDone as well; a demotion here would offer Review over a written file).
  await waitFor(() =>
    expect(
      screen.getByText('The manifest was written, but it could not be verified'),
    ).toBeDefined(),
  );
  // The file that now exists is named — it remains whatever the operator does next.
  expect(screen.getByText(new RegExp(REVIEW.destination.replace(/\//g, '\\/')))).toBeDefined();
  expect(screen.getByText(/bytes could not be reread/)).toBeDefined();
  // Exactly ONE reinspection, on the effect (a partial included) — never two.
  expect(reinspect).toHaveBeenCalledTimes(1);
  // No retry of any kind: the held id is spent, a second dispatch is plan_not_found.
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
  // The result stays shown for the operator to close; closing it is the separate way out
  // to Register (or cancel) — the Review offer never returns over the written file.
  expect(screen.queryByRole('button', { name: 'Review the manifest' })).toBeNull();
  // The footer Close (not the header's icon button, which shares the name).
  const footerClose = screen
    .getAllByRole('button', { name: 'Close' })
    .find((button) => button.textContent === 'Close');
  if (footerClose === undefined) throw new Error('the result panel has no Close button');
  await user.click(footerClose);
  expect(onClose).toHaveBeenCalledTimes(1);
});

test('a run-time refusal writes nothing: the typed why, and NO reinspection', async () => {
  const reinspect = mock(() => {});
  const inner = heldPlan({
    generate: 'refused',
    why: { why: 'manifest_exists', path: REVIEW.destination },
  } as unknown as JsonValue);
  const wires = stubWires({
    addScaffoldPrepare: () =>
      Promise.resolve({ scaffold: 'ready', plan: { view: inner, review: REVIEW } }),
  });
  await confirmGeneration(wires, reinspect, mock());
  // The refusal is its own honest panel: nothing was written, the existing file named.
  await waitFor(() => expect(screen.getByText('Nothing was written')).toBeDefined());
  expect(screen.getByText(/already exists at/)).toBeDefined();
  // A refusal wrote nothing, so it asks for no fresh read — the callback is never fired.
  expect(reinspect).not.toHaveBeenCalled();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('a READY answer landing after the modal went is discarded at once: execute is plan_not_found', async () => {
  let resolvePrepare: ((planned: LocalScaffoldPlanned) => void) | null = null;
  const inner = heldPlan({
    generate: 'done',
    outcome: {
      manifestPath: REVIEW.destination,
      manifestContent: REVIEW.content,
      gitignore: { gitignore: 'absent' },
    },
  } as unknown as JsonValue);
  const reinspect = mock(() => {});
  const wires = stubWires({
    addScaffoldPrepare: () =>
      new Promise<LocalScaffoldPlanned>((resolve) => {
        resolvePrepare = resolve;
      }),
  });
  const { unmount } = render(
    <GenerateManifest
      folder="/picked/landing"
      reinspect={reinspect}
      wires={wires}
      auth={null}
      onFailed={mock()}
      onClose={mock()}
    />,
  );
  const user = userEvent.setup();
  await waitFor(() => screen.getByRole('radio', { name: 'Bun' }));
  await user.click(screen.getByRole('button', { name: 'Review the manifest' }));
  // Preparing: nothing is held yet, so no confirm can surface.
  expect(screen.queryByRole('button', { name: 'Generate manifest' })).toBeNull();
  // The modal goes before the answer lands: nobody can confirm what arrives.
  act(() => unmount());
  await act(async () => {
    resolvePrepare?.({ scaffold: 'ready', plan: { view: inner, review: REVIEW } });
  });
  await settleIpc();
  // The ownership regression: the late-held plan was given up in Rust, not leaked behind
  // the modal's life; the one write it held can never be dispatched.
  expect(reinspect).not.toHaveBeenCalled();
  const gone = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((gone as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});
