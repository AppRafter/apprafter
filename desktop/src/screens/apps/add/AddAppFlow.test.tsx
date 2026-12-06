// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The mounted Add-application route (WI-1086) over the integrated mock client: the remote
// happy path drives the REAL wizard controls to review, confirms the held bounded plan
// ONCE, and lands created — toast, read-only list readback, closed. A held id cannot
// outlive its form's scope, and an unknown outcome is never a success: its verdict dialog
// offers the read-only Check Applications, which closes the stale form, refreshes the
// selected target's list, and leaves nothing to re-execute. The fresh local re-read's
// gate (`localRefusalOf`) is tested pure, beside the flow that runs it.
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import type { UserEvent } from '@testing-library/user-event';
import { ToastProvider } from '../../../components/Toast';
import * as api from '../../../ipc/api';
import type { AddHints } from '../../../ipc/generated/AddHints';
import type { AppAddForm } from '../../../ipc/generated/AppAddForm';
import { DESKTOP_ERROR_CODES } from '../../../ipc/generated/errors';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../../ipc/heldPlans';
import { resetLifecycle } from '../../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../../ipc/mock';
import { resetOperations } from '../../../ipc/operations';
import { PlatformContext } from '../../../state/platform';
import { createQueryClient } from '../../../state/queryClient';
import { appInfo } from '../../../test/fixtures';
import { renderScreen } from '../../../test/screens';
import { settleIpc } from '../../../test/settle';
import { tabHost } from '../../../test/tab';
import { AddAppFlow, localRefusalOf } from './AddAppFlow';
import { sourceInspectOf } from './adapter';
import type { AddHintsInspect } from './hints';
import type { AddAppReviewArgs, RegistrationReadback, SourceInspect, SourceRead } from './model';

let nextReadId = 500;
/** The owner's port as the host builds it: the real client, this test's ids. */
const inspect = sourceInspectOf({
  addSourceInspect: api.addSourceInspect,
  readCancel: api.readCancel,
  nextReadId: () => (nextReadId += 1),
  onCancelError: (reason: unknown) => console.error('read_cancel failed:', reason),
});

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

const renderFlow = (
  over: {
    readonly refreshList?: () => void;
    readonly onClose?: () => void;
    readonly onRegistered?: (readback: RegistrationReadback) => void;
    readonly onCheckApplications?: (readback: RegistrationReadback) => void;
    readonly hints?: AddHintsInspect;
  } = {},
) => {
  const refreshList = over.refreshList ?? mock();
  const onClose = over.onClose ?? mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspect}
      refreshList={refreshList}
      onRegistered={over.onRegistered}
      onCheckApplications={over.onCheckApplications}
      hints={over.hints}
      onClose={onClose}
    />,
  );
  return { user, refreshList, onClose };
};

/** A hints port whose ONE ask waits for the test: the asks and their cancels kept. */
const deferredHintsPort = (): {
  readonly port: AddHintsInspect;
  readonly asks: {
    target: string;
    resolve: (h: AddHints) => void;
    cancel: ReturnType<typeof mock>;
  }[];
} => {
  const asks: {
    target: string;
    resolve: (h: AddHints) => void;
    cancel: ReturnType<typeof mock>;
  }[] = [];
  const port: AddHintsInspect = (target) => {
    let resolve!: (h: AddHints) => void;
    const answer = new Promise<AddHints>((given) => {
      resolve = given;
    });
    const ask: { target: string; resolve: (h: AddHints) => void; cancel: ReturnType<typeof mock> } =
      { target, resolve, cancel: mock() };
    asks.push(ask);
    return { answer, cancel: () => ask.cancel() };
  };
  return { port, asks };
};

const LISTED: AddHints = {
  defaultEnvironment: { defaultEnvironment: 'unset' },
  namespaces: { namespaces: 'listed', names: ['apprafter', 'web'] },
};

/** The remote form filled through the wizard's own controls, to its Review press. */
const reviewRemote = async (
  user: UserEvent,
  name: string,
  project: 'apps' | 'platform' = 'apps',
) => {
  await user.type(screen.getByLabelText('Repository URL'), 'https://git.example/acme/web');
  await user.click(screen.getByRole('button', { name: 'Continue' }));
  // The URL already suggested a name (the CLI's basename default): the operator's word
  // replaces it, it does not append to it.
  const nameField = screen.getByLabelText('Application name');
  await user.clear(nameField);
  await user.type(nameField, name);
  if (project !== 'apps') {
    await user.click(screen.getByRole('radio', { name: project }));
  }
  await user.click(screen.getByRole('button', { name: 'Review' }));
};

test('remote happy path: review confirms the held plan once — created, readback, closed', async () => {
  const { user, refreshList, onClose } = renderFlow();
  await reviewRemote(user, 'web');
  const confirm = await waitFor(() => screen.getByRole('button', { name: 'Register application' }));
  await user.click(confirm);
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  // The one success, said (the exact name, the target); the readback is the host's
  // read-only list refresh; and the verdict dialog never showed, because nothing here
  // was a verdict.
  expect(screen.getByText('Registered web on target prod-eu.')).toBeDefined();
  expect(refreshList).toHaveBeenCalledTimes(1);
  expect(screen.queryByText(/outcome is unknown/)).toBeNull();
});

test('a created registration outside apps is said whole, and its exact readback is asked', async () => {
  const onRegistered = mock();
  const { user, refreshList } = renderFlow({ onRegistered });
  await reviewRemote(user, 'web', 'platform');
  await user.click(
    await waitFor(() => screen.getByRole('button', { name: 'Register application' })),
  );
  // The toast names the exact derived name, the target and the AppProject; the exact
  // readback carries the same three facts to the host — which owns the close, so the
  // flow closes through it and adds nothing of its own.
  await waitFor(() =>
    expect(
      screen.getByText('Registered web on target prod-eu in AppProject platform.'),
    ).toBeDefined(),
  );
  await waitFor(() => expect(onRegistered).toHaveBeenCalledTimes(1));
  expect(onRegistered.mock.calls[0]?.[0]).toEqual({
    target: 'prod-eu',
    registration: 'web',
    project: 'platform',
  });
  expect(refreshList).toHaveBeenCalledTimes(1);
});

test('a custom AppProject outside the presets rides to the prepare and the created readback', async () => {
  const { forms, prepare } = recordingPrepare();
  const refreshList = mock();
  const onRegistered = mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspect}
      refreshList={refreshList}
      onRegistered={onRegistered}
      prepare={prepare}
      onClose={mock()}
    />,
  );
  // The ordinary controls, a custom project: the wizard's picker takes the Custom card
  // and the typed name — not one of the three presets — and everything else is the
  // ordinary remote path.
  await user.type(screen.getByLabelText('Repository URL'), 'https://git.example/acme/checkout');
  await user.click(screen.getByRole('button', { name: 'Continue' }));
  const nameField = screen.getByLabelText('Application name');
  await user.clear(nameField);
  await user.type(nameField, 'checkout');
  await user.click(screen.getByRole('radio', { name: 'Custom' }));
  await user.type(screen.getByLabelText('Custom AppProject'), 'checkout-dev');
  await user.click(screen.getByRole('button', { name: 'Review' }));
  await waitFor(() => screen.getByRole('button', { name: 'Register application' }));
  expect(forms[0]?.project).toBe('checkout-dev');
  await user.click(screen.getByRole('button', { name: 'Register application' }));
  await waitFor(() =>
    expect(
      screen.getByText('Registered checkout on target prod-eu in AppProject checkout-dev.'),
    ).toBeDefined(),
  );
  await waitFor(() => expect(onRegistered).toHaveBeenCalledTimes(1));
  expect(onRegistered.mock.calls[0]?.[0]).toEqual({
    target: 'prod-eu',
    registration: 'checkout',
    project: 'checkout-dev',
  });
  expect(refreshList).toHaveBeenCalledTimes(1);
});

test('a created registration with no wired readback still closes the accepted way', async () => {
  const { user, refreshList, onClose } = renderFlow();
  await reviewRemote(user, 'web', 'platform');
  await user.click(
    await waitFor(() => screen.getByRole('button', { name: 'Register application' })),
  );
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  expect(
    screen.getByText(/Registered web on target prod-eu in AppProject platform\./),
  ).toBeDefined();
  expect(refreshList).toHaveBeenCalledTimes(1);
});

test('a fresh uncheckable manifest offers the acknowledged manual continuation', async () => {
  const { user } = renderFlow();
  // The local branch: the mock's /no-cue answers Git facts beside an uncheckable manifest.
  await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
  await user.type(screen.getByLabelText('Checkout directory'), '/repo/no-cue');
  await user.tab(); // leaving the field is the read
  await waitFor(() => screen.getByText(/cue is not available on this machine/));
  await user.click(screen.getByRole('button', { name: 'Continue' }));
  // The manifest never answered, so the namespace was not observed: hand entry.
  await user.type(screen.getByLabelText('Destination namespace'), 'apprafter');
  await user.click(screen.getByRole('button', { name: 'Review' }));
  // The fresh re-read says unchecked ONCE, for exactly this selection: acknowledge or go back.
  await waitFor(() => screen.getByText('The manifest was not checked'));
  expect(screen.getByText(/\/repo\/no-cue/)).toBeDefined();
  expect(screen.getByText(/nothing claims the manifest was validated/)).toBeDefined();
  await user.click(screen.getByRole('button', { name: 'Review without manifest facts' }));
  // The prepare starts — no endless Review-again cycle, no validation claim anywhere.
  await waitFor(() => screen.getByRole('button', { name: 'Register application' }));
  expect(screen.queryByText('The manifest was not checked')).toBeNull();
  expect(screen.getByText(/Register Argo CD Application 'landing'/)).toBeDefined();
});

test('a held id cannot outlive its form: the scope end discards it, execute is refused', async () => {
  // The prepare answers ready holding a REAL plan in the same engine, exactly as the
  // mock's own prepare does; the test keeps its id to try the execute afterwards. The
  // flow mounts under a real scope, as the shell hosts it, and that scope's end is what
  // must take the held plan with it.
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Register Argo CD Application 'web'",
      changes: [],
      target: 'prod-eu',
    },
    { end: () => ({ result: { applied: 'created', name: 'web' } as unknown as JsonValue }) },
  );
  const prepare = mock(
    (): Promise<number> =>
      Promise.resolve(
        mockOps().startRead('Add application · web', 'prod-eu', {
          end: () => ({ result: { prepare: 'ready', plan: inner } as unknown as JsonValue }),
        }),
      ),
  );
  const host = tabHost('prod-eu');
  const user = renderScreen(
    <host.Tab>
      <AddAppFlow
        target="prod-eu"
        inspect={inspect}
        refreshList={mock()}
        prepare={prepare}
        onClose={mock()}
      />
    </host.Tab>,
  );
  await reviewRemote(user, 'web');
  await waitFor(() => screen.getByRole('button', { name: 'Register application' }));
  // The form (and its confirm) goes while the plan is only HELD — the tab closes, as the
  // Shell closes one, and the scope's end discards the held plan.
  host.close();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

// WI-1165: a created write whose coverage notice fired lands a PERSISTENT receipt — the
// concrete remedy stands until the operator dismisses it, the list read back once, and
// only the dismissal closes the wizard. The remedy's command never asks for a token and
// says the same-target rule.
test('a coverage notice is a persistent receipt, not a toast alone', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Register Argo CD Application 'web'",
      changes: [],
      target: 'prod-eu',
    },
    {
      end: () => ({
        result: {
          applied: 'created',
          name: 'web',
          notice: {
            notice: 'no_matching_creds',
            repo: 'git.example/acme/web',
            setup: {
              suggestedName: 'github-acme',
              urlPrefix: 'https://git.example/acme',
              patCreationUrl: 'https://git.example/settings/tokens/new',
              readScopes: ['repo', 'read:packages'],
            },
          },
        } as unknown as JsonValue,
      }),
    },
  );
  const prepare = mock(
    (): Promise<number> =>
      Promise.resolve(
        mockOps().startRead('Add application · web', 'prod-eu', {
          end: () => ({ result: { prepare: 'ready', plan: inner } as unknown as JsonValue }),
        }),
      ),
  );
  const refreshList = mock();
  const onClose = mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspect}
      refreshList={refreshList}
      prepare={prepare}
      onClose={onClose}
    />,
  );
  await reviewRemote(user, 'web');
  await user.click(
    await waitFor(() => screen.getByRole('button', { name: 'Register application' })),
  );
  // The receipt, not a gone-by toast: the provider page, the access, the runnable
  // command WITHOUT --token, the same-target rule, the docs.
  await waitFor(() => expect(screen.getByText(/Registered web\./)).toBeDefined());
  expect(screen.getByText(/git\.example\/settings\/tokens\/new/)).toBeDefined();
  expect(screen.getByText(/required access: repo, read:packages/i)).toBeDefined();
  const command = screen.getByText(/apprafter repo creds add github-acme/);
  expect(command.textContent).toContain('--url-prefix https://git.example/acme');
  expect(command.textContent).not.toContain('--token');
  expect(screen.getByText(/same target as this Add/)).toBeDefined();
  expect(screen.getByText(/apprafter target use prod-eu/)).toBeDefined();
  expect(
    screen.getByText(/docs\.apprafter\.dev\/dev-guide\/private-repos-and-registries/),
  ).toBeDefined();
  // The readback happened; the wizard has NOT closed — the receipt stands.
  expect(refreshList).toHaveBeenCalledTimes(1);
  expect(onClose).not.toHaveBeenCalled();
  // The dismissal is the close.
  await user.click(screen.getByRole('button', { name: 'Done' }));
  expect(onClose).toHaveBeenCalledTimes(1);
});

// WI-1165 review: an execute-time coverage refusal (the plan WAS prepared; the write's
// door re-checked coverage and definitively refused) is a verdict, never a success — and
// its remedy names the SAME reviewed target, with the phase-accurate fact that nothing
// was CREATED. The wizard stays; the spent plan cannot re-execute.
test('an execute-time coverage refusal names its target and the one blocked write', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Register Argo CD Application 'web'",
      changes: [],
      target: 'prod-eu',
    },
    {
      end: () => ({
        result: {
          applied: 'refused',
          why: { why: 'coverage_uncovered', repo: 'git.example/acme/web' },
        } as unknown as JsonValue,
      }),
    },
  );
  const prepare = mock(
    (): Promise<number> =>
      Promise.resolve(
        mockOps().startRead('Add application · web', 'prod-eu', {
          end: () => ({ result: { prepare: 'ready', plan: inner } as unknown as JsonValue }),
        }),
      ),
  );
  const refreshList = mock();
  const onClose = mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspect}
      refreshList={refreshList}
      prepare={prepare}
      onClose={onClose}
    />,
  );
  await reviewRemote(user, 'web');
  await user.click(
    await waitFor(() => screen.getByRole('button', { name: 'Register application' })),
  );
  // The verdict names the gap, the phase-accurate fact, and the remedy with the
  // reviewed target — enterable commands, apprafter prefix included.
  await waitFor(() =>
    expect(screen.getByText(/No stored credential covers git\.example\/acme\/web/)).toBeDefined(),
  );
  expect(screen.getByText(/Nothing was created/)).toBeDefined();
  expect(screen.queryByText(/Nothing was prepared/)).toBeNull();
  expect(screen.getByText(/apprafter target use prod-eu/)).toBeDefined();
  expect(screen.getByText(/repo creds add <name> --url-prefix <prefix>/)).toBeDefined();
  // A refusal read nothing back and kept the wizard: an occupied name can be corrected.
  expect(refreshList).not.toHaveBeenCalled();
  expect(onClose).not.toHaveBeenCalled();
  // One write, blocked: the spent plan cannot be executed again.
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('an unknown outcome is never a success: verdict, Check Applications, nothing to re-execute', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Register Argo CD Application 'web'",
      changes: [],
      target: 'prod-eu',
    },
    { end: () => ({ result: { applied: 'unknown', name: 'web' } as unknown as JsonValue }) },
  );
  const prepare = mock(
    (): Promise<number> =>
      Promise.resolve(
        mockOps().startRead('Add application · web', 'prod-eu', {
          end: () => ({ result: { prepare: 'ready', plan: inner } as unknown as JsonValue }),
        }),
      ),
  );
  const refreshList = mock();
  const onClose = mock();
  const onCheckApplications = mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspect}
      refreshList={refreshList}
      onCheckApplications={onCheckApplications}
      prepare={prepare}
      onClose={onClose}
    />,
  );
  await reviewRemote(user, 'web');
  await user.click(
    await waitFor(() => screen.getByRole('button', { name: 'Register application' })),
  );
  // The completed run is NOT a success toast: the verdict says what is not known.
  await waitFor(() => expect(screen.getByText(/outcome is unknown/)).toBeDefined());
  expect(screen.queryByText(/Registered web/)).toBeNull();
  expect(screen.queryByText(/done\./)).toBeNull();
  // The read-only way on: the stale form hands the host the EXACT registration the
  // review derived — the host owns the navigation and the close, the flow adds
  // nothing. Nothing re-executes: the plan was spent by the one confirm.
  await user.click(screen.getByRole('button', { name: 'Check Applications' }));
  await waitFor(() => expect(onCheckApplications).toHaveBeenCalledTimes(1));
  expect(onCheckApplications.mock.calls[0]?.[0]).toEqual({
    target: 'prod-eu',
    registration: 'web',
    project: 'apps',
  });
  expect(onClose).not.toHaveBeenCalled();
  expect(refreshList).not.toHaveBeenCalled();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('an unknown outcome with no wired readback keeps the plain fallback: close, list reads again', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Register Argo CD Application 'web'",
      changes: [],
      target: 'prod-eu',
    },
    { end: () => ({ result: { applied: 'unknown', name: 'web' } as unknown as JsonValue }) },
  );
  const prepare = mock(
    (): Promise<number> =>
      Promise.resolve(
        mockOps().startRead('Add application · web', 'prod-eu', {
          end: () => ({ result: { prepare: 'ready', plan: inner } as unknown as JsonValue }),
        }),
      ),
  );
  const refreshList = mock();
  const onClose = mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspect}
      refreshList={refreshList}
      prepare={prepare}
      onClose={onClose}
    />,
  );
  await reviewRemote(user, 'web');
  await user.click(
    await waitFor(() => screen.getByRole('button', { name: 'Register application' })),
  );
  await waitFor(() => expect(screen.getByText(/outcome is unknown/)).toBeDefined());
  await user.click(screen.getByRole('button', { name: 'Check Applications' }));
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(refreshList).toHaveBeenCalledTimes(1);
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

// --- The fresh local re-read's gate, pure: what may and may not start a review. ---

const args = (over: Partial<AddAppReviewArgs> = {}): AddAppReviewArgs => ({
  repoUrl: 'https://git.example/acme/web',
  revision: 'main',
  sourcePath: '/',
  logicalName: 'web',
  project: 'apps',
  namespace: 'web',
  env: null,
  gate: 'present',
  gitProbe: 'probe',
  sourceKind: 'local',
  localPath: '/repo',
  localRemote: null,
  ...over,
});

const read = (manifest: SourceRead['manifest']): SourceRead => ({
  git: {
    kind: 'facts',
    facts: { repoUrl: null, name: null, revision: null, detachedHead: false, relativePath: null },
  },
  manifest,
});

describe('localRefusalOf — hard refusals, and the acknowledged unchecked continuation', () => {
  test('agreeing facts with no env go on; an env outside declared keys never passes', () => {
    expect(
      localRefusalOf(
        args(),
        read({ kind: 'facts', facts: { namespace: 'web', environments: ['prod'] } }),
      ).kind,
    ).toBe('ok');
    // No namespace declared: the destination namespace applies. But an explicitly chosen
    // environment must still be one of the DECLARED keys — empty declares base only.
    const baseOnly = localRefusalOf(
      args({ env: 'dev' }),
      read({ kind: 'facts', facts: { namespace: null, environments: [] } }),
    );
    expect(baseOnly.kind).toBe('refusal');
    expect(baseOnly.kind === 'refusal' && baseOnly.why).toContain('base only');
  });

  test('a namespace disagreement and an undeclared env are hard refusals', () => {
    const disagree = localRefusalOf(
      args({ namespace: 'other' }),
      read({ kind: 'facts', facts: { namespace: 'web', environments: [] } }),
    );
    expect(disagree.kind === 'refusal' && disagree.why).toContain('declares namespace web');
    const env = localRefusalOf(
      args({ env: 'dev' }),
      read({ kind: 'facts', facts: { namespace: 'web', environments: ['prod', 'staging'] } }),
    );
    expect(env.kind === 'refusal' && env.why).toContain('not among the manifest');
  });

  test('missing and no-workload refuse; unavailable and unreadable offer the acknowledged continuation', () => {
    const missing = localRefusalOf(args(), read({ kind: 'missing' }));
    expect(missing.kind === 'refusal' && missing.why).toContain('no manifest');
    const noWorkload = localRefusalOf(args(), read({ kind: 'no-workload' }));
    expect(noWorkload.kind === 'refusal' && noWorkload.why).toContain('no AppRafter workload');
    const noCue = localRefusalOf(args(), read({ kind: 'unavailable', why: 'no-cue' }));
    expect(noCue.kind).toBe('unchecked');
    expect(noCue.kind === 'unchecked' && noCue.why).toContain('cue is not available');
    const failed = localRefusalOf(args(), read({ kind: 'unreadable', why: 'cue-failed' }));
    expect(failed.kind).toBe('unchecked');
    expect(failed.kind === 'unchecked' && failed.why).toContain('cue ran and refused the manifest');
  });
});

// --- WI-1162 wired regression: the real wizard controls over the REAL prepare wire and
// --- the mock's native-derived registration. A local manifest declaring [dev, prod] is
// --- read BEFORE any deploy choice; the untouched blank can never review as base; an
// --- explicit dev reviews and registers 'checkout-dev'; a deliberate Base reviews
// --- 'checkout' — and nothing prepares before Review, nothing registers before the
// --- one confirm.

const CHECKOUT_FACTS = {
  repoUrl: 'https://git.example/acme/checkout',
  name: 'checkout',
  revision: 'main',
  detachedHead: false,
  relativePath: '/',
};
const DEVPROD_READ: SourceRead = {
  git: { kind: 'facts', facts: CHECKOUT_FACTS },
  manifest: { kind: 'facts', facts: { namespace: 'web', environments: ['dev', 'prod'] } },
};
/** The port answers the model shapes directly: every ask is this checkout's fresh read. */
const inspectDevProd: SourceInspect = () => ({
  answer: Promise.resolve(DEVPROD_READ),
  cancel: () => {},
});

/** The prepare wire the flow really calls, recording every form it was asked with. */
const recordingPrepare = () => {
  const forms: AppAddForm[] = [];
  const prepare = mock((form: AppAddForm): Promise<number> => {
    forms.push(form);
    return api.opStartAppAddPrepare(form);
  });
  return { forms, prepare };
};

/** The local journey through the wizard's own controls, to the Registration step. */
const journeyToRegistration = async (user: UserEvent) => {
  await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
  await user.type(screen.getByLabelText('Checkout directory'), '/repo/landing');
  await user.tab(); // leaving the field is the read: the checkout answers before any choice
  await waitFor(() => screen.getByText(/the checkout’s Git facts filled the fields/));
  await user.click(screen.getByRole('button', { name: 'Continue' }));
  await waitFor(() =>
    expect((screen.getByLabelText('Destination namespace') as HTMLInputElement).value).toBe('web'),
  );
};

test('[dev,prod] read before the choice: explicit dev reviews and registers checkout-dev', async () => {
  const { forms, prepare } = recordingPrepare();
  const refreshList = mock();
  const onClose = mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspectDevProd}
      refreshList={refreshList}
      prepare={prepare}
      onClose={onClose}
    />,
  );
  await journeyToRegistration(user);
  // The untouched blank is no base deploy: no name advertised, the review held, and
  // NOTHING prepared — the journey so far touched no cluster write of any kind.
  expect(screen.queryByText(/Argo CD will register/)).toBeNull();
  expect((screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement).disabled).toBe(true);
  expect(prepare).not.toHaveBeenCalled();
  // The explicit dev choice shows the exact derived name before anything confirms.
  await user.click(screen.getByRole('radio', { name: 'dev' }));
  expect(screen.getByText('Argo CD will register ‘checkout-dev’.')).toBeDefined();
  await user.click(screen.getByRole('button', { name: 'Review' }));
  const confirm = await waitFor(() => screen.getByRole('button', { name: 'Register application' }));
  expect(prepare).toHaveBeenCalledTimes(1);
  expect(forms[0]).toMatchObject({
    target: 'prod-eu',
    logicalName: 'checkout',
    namespace: 'web',
    env: 'dev',
  });
  expect(screen.getByText(/Register Argo CD Application 'checkout-dev'/)).toBeDefined();
  // Register is the ONE write: still nothing created, nothing read back before it.
  expect(refreshList).not.toHaveBeenCalled();
  expect(onClose).not.toHaveBeenCalled();
  await user.click(confirm);
  // The mock's native path derives the SAME name: created 'checkout-dev', read back once.
  await waitFor(() =>
    expect(screen.getByText('Registered checkout-dev on target prod-eu.')).toBeDefined(),
  );
  expect(refreshList).toHaveBeenCalledTimes(1);
  expect(onClose).toHaveBeenCalledTimes(1);
});

test('a deliberate base reviews checkout with env null — and nothing registers before the confirm', async () => {
  const { forms, prepare } = recordingPrepare();
  const refreshList = mock();
  const onClose = mock();
  const user = renderScreen(
    <AddAppFlow
      target="prod-eu"
      inspect={inspectDevProd}
      refreshList={refreshList}
      prepare={prepare}
      onClose={onClose}
    />,
  );
  await journeyToRegistration(user);
  expect((screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement).disabled).toBe(true);
  expect(prepare).not.toHaveBeenCalled();
  // The deliberate Base card: the plain name, shown before the review.
  await user.click(screen.getByRole('radio', { name: 'Base (no environment)' }));
  expect(screen.getByText('Argo CD will register ‘checkout’.')).toBeDefined();
  await user.click(screen.getByRole('button', { name: 'Review' }));
  await waitFor(() => screen.getByRole('button', { name: 'Register application' }));
  expect(prepare).toHaveBeenCalledTimes(1);
  expect(forms).toHaveLength(1);
  expect(forms[0]?.env).toBeNull();
  expect(screen.getByText(/Register Argo CD Application 'checkout'$/)).toBeDefined();
  // The review only PREPARED: no registration, no readback, no close — the held plan
  // runs only on the one confirm, which this arm deliberately never presses.
  expect(refreshList).not.toHaveBeenCalled();
  expect(onClose).not.toHaveBeenCalled();
  expect(screen.queryByText(/Registered /)).toBeNull();
});

// --- The target hints (WI-1163): ONE ask per mount, the route's own target, retired
// --- with the overlay; a late or refused answer is the best-effort end it is — the
// --- hints never overwrite typed values and never gate anything.

test('the hints ask rides once per mount, with the route target, and the wizard shows the answer', async () => {
  const deferred = deferredHintsPort();
  const { user } = renderFlow({ hints: deferred.port });
  // Exactly one ask, named for THIS route's target — never per keystroke.
  await waitFor(() => expect(deferred.asks.length).toBe(1));
  expect(deferred.asks[0]?.target).toBe('prod-eu');
  // The answer lands as plain facts: the namespace picker beside the free field.
  deferred.asks[0]?.resolve(LISTED);
  await user.type(screen.getByLabelText('Repository URL'), 'https://git.example/acme/web');
  await user.click(screen.getByRole('button', { name: 'Continue' }));
  const picker = await screen.findByLabelText(
    'Existing namespaces on target prod-eu (2) — pick one, or type a new one in the field',
  );
  expect((picker as HTMLSelectElement).options.length).toBe(3);
});

test('a LATE hint answer never overwrites typed values and never picks an environment', async () => {
  const deferred = deferredHintsPort();
  const { user } = renderFlow({ hints: deferred.port });
  await waitFor(() => expect(deferred.asks.length).toBe(1));
  await user.type(screen.getByLabelText('Repository URL'), 'https://git.example/acme/web');
  await user.click(screen.getByRole('button', { name: 'Continue' }));
  // The operator types their own namespace while the read is still out.
  await user.clear(screen.getByLabelText('Destination namespace'));
  await user.type(screen.getByLabelText('Destination namespace'), 'team-y');
  // The late answer arrives: listed names AND a declared default environment —
  // neither writes the draft, the typed namespace stands, no env is picked.
  deferred.asks[0]?.resolve({
    defaultEnvironment: { defaultEnvironment: 'declared', env: 'dev' },
    namespaces: { namespaces: 'listed', names: ['apprafter'] },
  });
  await waitFor(() =>
    expect(
      screen.getByLabelText(
        'Existing namespaces on target prod-eu (1) — pick one, or type a new one in the field',
      ),
    ).toBeDefined(),
  );
  expect((screen.getByLabelText('Destination namespace') as HTMLInputElement).value).toBe('team-y');
  const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
  // With no manifest read (a remote review), the env gate is absent — but nothing
  // typed an environment either: the env field is still blank.
  expect((screen.getByLabelText('Environment') as HTMLInputElement).value).toBe('');
  expect(review.disabled).toBe(false);
});

test('a refused hints ask is the best-effort end: no hints, no error, the form reviews on', async () => {
  const deferred = deferredHintsPort();
  const { user, onClose } = renderFlow({ hints: deferred.port });
  await waitFor(() => expect(deferred.asks.length).toBe(1));
  // The read refuses (a cancel, a lock, a closed world — whatever the wire said).
  deferred.asks[0]?.cancel();
  const { user: _unused } = { user };
  await reviewRemote(user, 'web');
  await waitFor(() =>
    expect(screen.getByRole('button', { name: 'Register application' })).toBeDefined(),
  );
  expect(screen.queryByLabelText(/Existing namespaces on target/)).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
});

test('unmounting retires the hints ask through its own cancel', async () => {
  const deferred = deferredHintsPort();
  const { unmount } = render(
    <QueryClientProvider client={createQueryClient()}>
      <PlatformContext value={appInfo()}>
        <ToastProvider>
          <AddAppFlow
            target="prod-eu"
            inspect={inspect}
            refreshList={mock()}
            hints={deferred.port}
            onClose={mock()}
          />
        </ToastProvider>
      </PlatformContext>
    </QueryClientProvider>,
  );
  await waitFor(() => expect(deferred.asks.length).toBe(1));
  unmount();
  expect(deferred.asks[0]?.cancel).toHaveBeenCalledTimes(1);
  await settleIpc();
});

test('unwired hints keep the plain accepted end: no ask, no hint UI', async () => {
  const { user } = renderFlow();
  await user.type(screen.getByLabelText('Repository URL'), 'https://git.example/acme/web');
  await user.click(screen.getByRole('button', { name: 'Continue' }));
  expect(screen.queryByLabelText(/Existing namespaces on target/)).toBeNull();
  expect(screen.queryByText(/No namespace suggestions/)).toBeNull();
});
