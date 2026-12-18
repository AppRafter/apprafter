// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications route in the actual App (WI-1054): the real ShellTab — owner, scope,
// sidebar dispatch, LockGate, native visibility — over the real typed API and the browser
// IPC mock. What these tests prove that the screen's and state layers' tests cannot: the
// apps section mounts the real read for the SHOWN tab's target (the invoke names it), the
// read ids come from the window's ONE app-unique allocator (no second pool — no id ever
// repeats across reads), a section leave cancels the in-flight read once, Refresh re-reads
// the same target, and another target's Applications answers its own honest empty — never
// the first target's rows. Browserproof only, as Shell.reads.test.tsx is.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { App } from '../App';
import * as api from '../ipc/api';
import { CORE_ERROR_CODES } from '../ipc/generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import { WINDOW_VISIBILITY } from '../ipc/generated/events';
import type { JsonValue } from '../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../ipc/generated/UiError';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { installMockIpc, mockOps } from '../ipc/mock';
import { mockD5 } from '../ipc/mock/d5';
import { resetOperations } from '../ipc/operations';
import { resetAppReadIds } from '../state/shellTabs';
import { resetWindowVisibility } from '../state/windowVisibility';
import { settleIpc, until } from '../test/settle';

const calls: { cmd: string; args: Record<string, unknown> | null }[] = [];

/** Records every invoke after the mock installed, with its args (the reads name a target). */
function interceptInvoke(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    calls.push({
      cmd,
      args: typeof args === 'object' && args !== null ? (args as Record<string, unknown>) : null,
    });
    return invoke(cmd, args, options);
  };
}

const count = (cmd: string) => calls.filter((entry) => entry.cmd === cmd).length;
const appListTargets = (): string[] =>
  calls
    .filter((entry) => entry.cmd === 'app_list')
    .map((entry) => String(entry.args?.target ?? ''));
/** Every app status ask's exact selector triple, in order — the identity the wire saw. */
const appStatusSelectors = (): [string, string, unknown][] =>
  calls
    .filter((entry) => entry.cmd === 'app_status')
    .map((entry) => [
      String(entry.args?.target ?? ''),
      String(entry.args?.registration ?? ''),
      entry.args?.workload,
    ]);

async function setVisible(visible: boolean, minimized: boolean | null = null): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, { visible, minimized } satisfies WindowVisibility);
  });
}

beforeEach(() => {
  resetWindowVisibility();
  resetAppReadIds();
  calls.length = 0;
  installMockIpc({ opDelayMs: 0 });
  interceptInvoke();
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetWindowVisibility();
  resetOperations();
  clearMocks();
});

/** The real app, from its lock screen to the unlocked Targets view. */
async function boot() {
  render(<App />);
  await screen.findByRole('heading', { name: 'AppRafter is locked' });
  const user = userEvent.setup();
  await user.click(screen.getByRole('button', { name: 'Unlock' }));
  await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
  return user;
}

async function openTab(user: ReturnType<typeof userEvent.setup>, name: string) {
  await user.click(screen.getByRole('button', { name: `Open ${name}` }));
  expect(screen.getByRole('tab', { name }).getAttribute('aria-selected')).toBe('true');
  await screen.findByRole('heading', { level: 1, name: 'Overview' });
}

describe('the Applications route in the actual App (WI-1054)', () => {
  test('the shown tab’s target is the read’s target, and the rows are that target’s', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await until('the apps read rides the shown tab', () => count('app_list') >= 1);
    await settleIpc();
    expect(appListTargets()).toEqual(['prod-eu']);
    // prod-eu's genuine demo rows, in list order.
    expect(await screen.findByRole('table', { name: 'Applications' })).toBeDefined();
    expect(screen.getByText('web-prod')).toBeDefined();
    expect(screen.getByText('api-prod')).toBeDefined();
    expect(screen.getByText('docs-prod')).toBeDefined();
    // The pin the fold carries is surfaced on the very row that hides it.
    expect(screen.getByText('Degraded 1/3 · 1 pinned')).toBeDefined();
    // ONE allocator: no read id ever repeats across the reads this window has made.
    const ids = mockD5().trace.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  test('Refresh re-reads the same target through the same allocator', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    const before = count('app_list');
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await until('the manual refresh starts another read', () => count('app_list') >= before + 1);
    await settleIpc();
    expect(appListTargets().every((target) => target === 'prod-eu')).toBe(true);
    const ids = mockD5().trace.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  test('another target’s Applications is its own honest empty — never the first target’s rows', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    // A second tab for a target the demo cluster manages no registrations for.
    await user.click(screen.getByRole('button', { name: /^Targets/ }));
    await user.click(await screen.findByRole('button', { name: 'Open staging' }));
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await until('staging’s own read answers', () => appListTargets().includes('staging'));
    await settleIpc();
    expect(
      await screen.findByRole('heading', {
        name: "No apprafter-managed Applications in AppProject 'apps'",
      }),
    ).toBeDefined();
    // The hidden prod-eu tab keeps its DOM (the Activity's cached view), so the honest
    // checks are role queries: the shown page has no Applications table and no row cells.
    expect(screen.queryByRole('table', { name: 'Applications' })).toBeNull();
    expect(screen.queryByRole('cell', { name: 'web-prod' })).toBeNull();
    expect(screen.queryByRole('cell', { name: 'api-prod' })).toBeNull();
    // Back on prod-eu's tab: its own rows, its own section — never staging's empty.
    await user.click(screen.getByRole('tab', { name: 'prod-eu' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'Applications' })).toBeDefined();
    expect(await screen.findByRole('cell', { name: 'web-prod' })).toBeDefined();
    expect(screen.queryByRole('heading', { name: /No apprafter-managed Applications/ })).toBeNull();
  });

  test('leaving the section cancels the held read once, through the existing read_cancel', async () => {
    // Reinstall with the apps kind held: the read stays pending until something cancels it.
    installMockIpc({ opDelayMs: 0, holdReads: ['apps'] });
    interceptInvoke();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await until('the apps read is held', () => count('app_list') === 1);
    await settleIpc();
    expect(mockD5().trace.some((entry) => entry.kind === 'read-cancel')).toBe(false);
    await user.click(screen.getByRole('button', { name: 'Overview' }));
    await until('the held read cancels on the section leave', () =>
      mockD5().trace.some((entry) => entry.kind === 'read-cancel'),
    );
    const cancelled = mockD5().trace.find((entry) => entry.kind === 'read-cancel')?.id;
    expect(cancelled).toBe(mockD5().trace.find((entry) => entry.kind === 'apps')?.id);
    await settleIpc();
    expect(mockD5().trace.filter((entry) => entry.kind === 'read-cancel').length).toBe(1);
  });
});

describe('the Applications drill-in in the actual App (WI-1058)', () => {
  test('a row opens exactly that registration; the workload pick and pods are its own identity', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    // The row's registration name is the accessible control; opening it asks for that
    // registration alone (no workload pick yet).
    await user.click(screen.getByRole('button', { name: 'api-prod' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'api-prod' })).toBeDefined();
    await until('the status read rides the shown tab’s owner', () => count('app_status') === 1);
    await settleIpc();
    // Three workloads: the registration-alone read answers the typed chooser, and no pods
    // are claimed.
    expect(screen.getByRole('heading', { name: 'Choose a workload' })).toBeDefined();
    expect(screen.queryByRole('table', { name: 'Pods' })).toBeNull();
    // Choosing a workload is a new identity: the same registration, that exact pick.
    await user.click(screen.getByRole('button', { name: 'Read api' }));
    await until('the pick is on the wire', () => count('app_status') === 2);
    await settleIpc();
    // The CR phase and the pods, in the kubelet's own words — including the crash-looping
    // pod's waiting reason, readiness out of its own denominator, and its restart count.
    expect(screen.getByText('The inner Application CR’s phase: Ready.')).toBeDefined();
    const pods = screen.getByRole('table', { name: 'Pods' });
    expect(within(pods).getByRole('cell', { name: 'api-5xq1' })).toBeDefined();
    expect(within(pods).getByRole('cell', { name: 'api-9zr4' })).toBeDefined();
    expect(within(pods).getByText('2/2')).toBeDefined();
    expect(within(pods).getByText('0/2')).toBeDefined();
    expect(within(pods).getByText('CrashLoopBackOff')).toBeDefined();
    expect(within(pods).getByText('7')).toBeDefined();
    // The whole ask sequence: exactly the target, the registration, and each pick (null
    // first — the registration alone).
    expect(appStatusSelectors()).toEqual([
      ['prod-eu', 'api-prod', null],
      ['prod-eu', 'api-prod', 'api'],
    ]);
    // ONE allocator across list and drill-in: no read id ever repeats.
    const ids = mockD5().trace.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  test('back returns to the same list; another registration and pick never answer for the first', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await user.click(screen.getByRole('button', { name: 'web-prod' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'web-prod' })).toBeDefined();
    await settleIpc();
    // The other registration's facts are nowhere: web-prod's page is its own.
    expect(screen.queryByRole('cell', { name: 'api-5xq1' })).toBeNull();
    expect(screen.getByRole('heading', { name: 'Choose a workload' })).toBeDefined();
    // Back is the page's own visible control; the list returns with its rows.
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    expect(await screen.findByRole('table', { name: 'Applications' })).toBeDefined();
    expect(screen.getByRole('button', { name: 'api-prod' })).toBeDefined();
    // A different registration opens its own identity — never the first one's answer.
    await user.click(screen.getByRole('button', { name: 'api-prod' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'api-prod' })).toBeDefined();
    await settleIpc();
    const facts = await screen.findByLabelText('Registration facts of api-prod');
    // A fact unique to api-prod's own row: its repo, as the projection renders it.
    expect(within(facts).getByText('ssh://git.example/acme/api')).toBeDefined();
    expect(screen.queryByRole('table', { name: 'Pods' })).toBeNull();
    // The same registration, a first pick: pods arrive. Then a second pick: a new identity
    // whose honest empty never shows the first pick's pods.
    await user.click(screen.getByRole('button', { name: 'Read api' }));
    expect(await screen.findByRole('table', { name: 'Pods' })).toBeDefined();
    expect(screen.getByRole('cell', { name: 'api-5xq1' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Read api-worker' }));
    await until('the second pick answers', () => count('app_status') >= 4);
    await settleIpc();
    expect(screen.getByRole('table', { name: 'Pods' })).toBeDefined();
    expect(
      screen.getByText(
        'The read succeeded and listed no pods: the workload’s selector matched none.',
      ),
    ).toBeDefined();
    expect(screen.queryByRole('cell', { name: 'api-5xq1' })).toBeNull();
    // Every ask named its exact registration and pick, in the order the reader made them.
    expect(appStatusSelectors()).toEqual([
      ['prod-eu', 'web-prod', null],
      ['prod-eu', 'api-prod', null],
      ['prod-eu', 'api-prod', 'api'],
      ['prod-eu', 'api-prod', 'api-worker'],
    ]);
  });

  test('going back cancels the held drill-in read once, through the existing read_cancel', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['app-status'] });
    interceptInvoke();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await user.click(screen.getByRole('button', { name: 'web-prod' }));
    await until('the drill-in read is held', () => count('app_status') === 1);
    await settleIpc();
    expect(mockD5().trace.some((entry) => entry.kind === 'read-cancel')).toBe(false);
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    await until('the held drill-in read cancels on the back', () =>
      mockD5().trace.some((entry) => entry.kind === 'read-cancel'),
    );
    const appStatus = mockD5().trace.find((entry) => entry.kind === 'app-status')?.id;
    expect(mockD5().trace.find((entry) => entry.kind === 'read-cancel')?.id).toBe(appStatus);
    await settleIpc();
    expect(mockD5().trace.filter((entry) => entry.kind === 'read-cancel').length).toBe(1);
  });

  test('a refused drill-in read is its own couldn’t-read panel; Retry re-asks the same identity', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['app-status'] });
    interceptInvoke();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await user.click(screen.getByRole('button', { name: 'api-prod' }));
    await until('the drill-in read is held', () => count('app_status') === 1);
    const id = mockD5().trace.find((entry) => entry.kind === 'app-status')?.id;
    expect(id).toBeDefined();
    mockD5().pendingReads.get(Number(id))?.settle({
      kind: 'refusal',
      reason: 'synthetic status refusal',
    });
    expect(await screen.findByRole('heading', { name: 'Couldn’t read prod-eu' })).toBeDefined();
    expect(screen.getByText('synthetic status refusal')).toBeDefined();
    // Retry is this drill-in's own guarded refresh: the same identity, asked again.
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await until('the retry asks again', () => count('app_status') >= 2);
    await settleIpc();
    expect(
      appStatusSelectors().every(
        ([target, registration]) => target === 'prod-eu' && registration === 'api-prod',
      ),
    ).toBe(true);
    expect(appStatusSelectors().every(([, , workload]) => workload === null)).toBe(true);
  });
});

/** The drill-in path to a picked workload's pods, as the reader makes it. */
async function openPods(
  user: ReturnType<typeof userEvent.setup>,
  registration: string,
  pick: string,
): Promise<HTMLElement> {
  await user.click(screen.getByRole('button', { name: 'Applications' }));
  await user.click(await screen.findByRole('button', { name: registration }));
  expect(await screen.findByRole('heading', { level: 1, name: registration })).toBeDefined();
  await user.click(await screen.findByRole('button', { name: `Read ${pick}` }));
  return screen.findByRole('table', { name: 'Pods' });
}

describe('the application logs in the actual App (WI-1063)', () => {
  test('a pod row’s Logs ask rides the exact identity; the streams are said apart and the finite read ends honestly', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    const pods = await openPods(user, 'api-prod', 'api');
    // The per-pod control is the row's own ask: exactly that pod, a finite read, no container.
    await user.click(within(pods).getByRole('button', { name: 'Logs api-5xq1' }));
    await until('the exact pod ask rides the wire', () => count('op_start_app_logs') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_start_app_logs')?.args).toEqual({
      target: 'prod-eu',
      registration: 'api-prod',
      workload: 'api',
      pod: 'api-5xq1',
      follow: false,
      tail: -1,
      container: null,
    });
    // The output arrives before the end, each line with its own stream.
    expect(await screen.findByText('[api-5xq1] serving requests')).toBeDefined();
    expect(screen.getByText('[api-prod] one warning line')).toBeDefined();
    const output = screen.getByRole('list', { name: 'Log output' });
    expect(within(output).getByText('stdout')).toBeDefined();
    expect(within(output).getByText('stderr')).toBeDefined();
    // The finite read ends with the typed answer's own words.
    expect(await screen.findByRole('heading', { name: 'The log read finished' })).toBeDefined();
    expect(screen.getByText(/The log command exited 0\./)).toBeDefined();
    await settleIpc();
    expect(count('op_cancel')).toBe(0);
    // A second ask supersedes the first: the new identity's lines only, and the old ask's
    // operation is given up exactly once (it had ended, so it is discarded, not cancelled).
    await user.click(screen.getByRole('button', { name: 'Options' }));
    await user.selectOptions(screen.getByRole('combobox', { name: 'Pod' }), 'api-9zr4');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    await until('the second ask rides the wire', () => count('op_start_app_logs') === 2);
    expect(calls.filter((entry) => entry.cmd === 'op_start_app_logs')[1]?.args).toEqual({
      target: 'prod-eu',
      registration: 'api-prod',
      workload: 'api',
      pod: 'api-9zr4',
      follow: false,
      tail: -1,
      container: null,
    });
    expect(await screen.findByText('[api-9zr4] serving requests')).toBeDefined();
    expect(screen.queryByText('[api-5xq1] serving requests')).toBeNull();
    await settleIpc();
    expect(count('op_cancel')).toBe(0);
    expect(
      calls
        .filter((entry) => entry.cmd === 'op_discard')
        .map((entry) => entry.args?.opId)
        .map(String),
    ).toEqual([String(mockD5().trace.find((entry) => entry.kind === 'app-logs-start')?.id)]);
  });

  test('tail 0 asks for zero on the wire and its empty end is said as its own fact', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openPods(user, 'api-prod', 'api');
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    await user.click(screen.getByRole('button', { name: 'Options' }));
    await user.type(screen.getByLabelText('Tail'), '0');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    await until('the zero-tail ask rides the wire', () => count('op_start_app_logs') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_start_app_logs')?.args?.tail).toBe(0);
    await settleIpc();
    expect(await screen.findByText(/finished with no output in this window/)).toBeDefined();
    expect(screen.queryByText('[api] serving requests')).toBeNull();
    await settleIpc();
    expect(count('op_cancel')).toBe(0);
  });

  test('Follow keeps streaming until Stop, and Stop cancels the owned operation exactly once', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openPods(user, 'api-prod', 'api');
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    await user.click(screen.getByRole('button', { name: 'Follow' }));
    await until('the follow ask rides the wire', () => count('op_start_app_logs') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_start_app_logs')?.args?.follow).toBe(true);
    expect(await screen.findByText('[api] serving requests')).toBeDefined();
    expect(
      screen.getByText('Following — new lines appear as they are written. Press Stop to end it.'),
    ).toBeDefined();
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-logs-start')?.id);
    await user.click(screen.getByRole('button', { name: 'Stop' }));
    await until('the stop rides the wire', () => count('op_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_cancel')?.args?.opId).toBe(id);
    expect(await screen.findByRole('heading', { name: 'Stopped' })).toBeDefined();
    expect(screen.getByText('The log stream ended when you pressed Stop.')).toBeDefined();
    await settleIpc();
    expect(count('op_cancel')).toBe(1);
    expect(count('op_start_app_logs')).toBe(1);
  });

  test('a refused ask is the typed answer’s own words, with no stream invented', async () => {
    // One registration the demo logs table does not hold, answered by the same engine.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'op_start_app_logs') {
        const opId = mockOps().startRead('App logs · docs-prod', 'prod-eu', {
          end: () => ({
            result: { logs: 'refused', why: { why: 'missing' } } as unknown as JsonValue,
          }),
        });
        return Promise.resolve(opId);
      }
      return invoke(cmd, args, options);
    };
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await user.click(await screen.findByRole('button', { name: 'docs-prod' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'docs-prod' })).toBeDefined();
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    expect(await screen.findByRole('heading', { name: 'No log stream was started' })).toBeDefined();
    expect(screen.getByText(/nothing answers for this registration/)).toBeDefined();
    expect(screen.queryByRole('list', { name: 'Log output' })).toBeNull();
    await settleIpc();
    expect(count('op_cancel')).toBe(0);
  });

  test('a stream that fails says the failure it ended with', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openPods(user, 'api-prod', 'api');
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    await user.click(screen.getByRole('button', { name: 'Follow' }));
    await until('the follow ask rides the wire', () => count('op_start_app_logs') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-logs-start')?.id);
    mockOps().settleRead(id, { kind: 'refusal', reason: 'synthetic kubectl failure' });
    expect(await screen.findByRole('heading', { name: 'The log read failed' })).toBeDefined();
    expect(screen.getByText(/synthetic kubectl failure/)).toBeDefined();
    await settleIpc();
    expect(count('op_cancel')).toBe(0);
  });

  test('back while a follow runs cancels it exactly once, and another workload never shows its lines', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openPods(user, 'api-prod', 'api');
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    await user.click(screen.getByRole('button', { name: 'Follow' }));
    await until('the follow ask rides the wire', () => count('op_start_app_logs') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-logs-start')?.id);
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    await until('the back cancels the owned stream', () => count('op_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_cancel')?.args?.opId).toBe(id);
    await settleIpc();
    expect(count('op_cancel')).toBe(1);
    // Another workload's own detail: its own ask, its own lines — the first run's are nowhere.
    await user.click(await screen.findByRole('button', { name: 'api-prod' }));
    await user.click(await screen.findByRole('button', { name: 'Read api-worker' }));
    await screen.findByRole('table', { name: 'Pods' });
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    expect(await screen.findByRole('combobox', { name: 'Pod' })).toBeDefined();
    expect(screen.getByRole('option', { name: 'All pods in api-worker' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    await until('the second workload’s ask rides the wire', () => count('op_start_app_logs') === 2);
    expect(calls.filter((entry) => entry.cmd === 'op_start_app_logs')[1]?.args).toEqual({
      target: 'prod-eu',
      registration: 'api-prod',
      workload: 'api-worker',
      pod: null,
      follow: false,
      tail: -1,
      container: null,
    });
    expect(await screen.findByText('[api-worker] serving requests')).toBeDefined();
    expect(screen.queryByText('[api] serving requests')).toBeNull();
    await settleIpc();
    expect(count('op_cancel')).toBe(1);
  });

  test('a start that answers after the back is cancelled and discarded once, never shown', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openPods(user, 'api-prod', 'api');
    // Hold the start's answer: the operation runs in the engine, the page knows no id yet.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    // The answer is held until the test releases it; the mock's own op id is captured when the
    // real handler answered, so the late id is the engine's own.
    const gate: { id: number | null; release: (() => void) | null } = { id: null, release: null };
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'op_start_app_logs') {
        void Promise.resolve(invoke(cmd, args, options)).then((opId) => {
          gate.id = Number(opId);
        });
        return new Promise<number>((resolve) => {
          gate.release = () => resolve(gate.id ?? -1);
        });
      }
      return invoke(cmd, args, options);
    };
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    await user.click(screen.getByRole('button', { name: 'Follow' }));
    await until('the held ask rides the wire', () => count('op_start_app_logs') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-logs-start')?.id);
    expect(screen.getByRole('heading', { name: 'Starting the log read…' })).toBeDefined();
    // The leave comes first; the answer lands after it.
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    gate.release?.();
    await settleIpc();
    expect(
      calls.filter((entry) => entry.cmd === 'op_cancel').map((entry) => entry.args?.opId),
    ).toEqual([id]);
    expect(
      calls.filter((entry) => entry.cmd === 'op_discard').map((entry) => entry.args?.opId),
    ).toEqual([id]);
    expect(screen.queryByRole('list', { name: 'Log output' })).toBeNull();
  });

  test('the lock ends a held follow exactly once, through the owned id', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openPods(user, 'api-prod', 'api');
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    await user.click(screen.getByRole('button', { name: 'Follow' }));
    await until('the follow ask rides the wire', () => count('op_start_app_logs') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-logs-start')?.id);
    await user.click(screen.getByRole('button', { name: /^Lock/ }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await until('the lock cancels the owned stream', () => count('op_cancel') >= 1);
    await settleIpc();
    const cancels = calls.filter((entry) => entry.cmd === 'op_cancel');
    expect(cancels.map((entry) => entry.args?.opId)).toEqual([id]);
  });
});

/** The drill-in path to an Open section ready for its asks (WI-1068). */
async function openForOpen(
  user: ReturnType<typeof userEvent.setup>,
  registration: string,
  pick: string | null,
): Promise<void> {
  await user.click(screen.getByRole('button', { name: 'Applications' }));
  await user.click(await screen.findByRole('button', { name: registration }));
  expect(await screen.findByRole('heading', { level: 1, name: registration })).toBeDefined();
  if (pick !== null) {
    await user.click(await screen.findByRole('button', { name: `Read ${pick}` }));
    await screen.findByRole('table', { name: 'Pods' });
  }
  await user.click(await screen.findByRole('button', { name: 'Open…' }));
}

describe('the application open in the actual App (WI-1068)', () => {
  test('forward-only with port overrides rides the exact ask, serves the bound address, and Stop removes it before the cancel even answers', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    await user.type(screen.getByLabelText('Service port'), '8443');
    await user.type(screen.getByLabelText('Local port'), '9090');
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the open ask rides the wire', () => count('op_start_app_open') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_start_app_open')?.args).toEqual({
      target: 'prod-eu',
      registration: 'web-prod',
      workload: 'web',
      containerPort: 8443,
      localPort: 9090,
      ack: null,
      openBrowser: false,
    });
    expect(mockD5().trace.some((entry) => entry.kind === 'app-open-browser')).toBe(false);
    // The typed ready fact's own address: the port actually bound, never another.
    const address = (await screen.findByLabelText('Ready address')) as HTMLInputElement;
    expect(address.value).toBe('http://localhost:9090');
    expect(screen.getByText(/Forwarding svc\/web in namespace web/)).toBeDefined();
    expect(screen.getByText('[web] forwarding on loopback')).toBeDefined();
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    // Hold the cancel: no terminal can arrive, so what disappears now does so on the click alone.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const held: { release: (() => void) | null } = { release: null };
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'op_cancel') {
        return new Promise((resolve) => {
          held.release = () => resolve(invoke(cmd, args, options));
        });
      }
      return invoke(cmd, args, options);
    };
    await user.click(screen.getByRole('button', { name: 'Stop' }));
    expect(screen.queryByLabelText('Ready address')).toBeNull();
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    expect(
      screen.getByText('Stopping — the address, if one was served, is no longer served.'),
    ).toBeDefined();
    held.release?.();
    await until('the stop cancels the owned forward', () => count('op_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_cancel')?.args?.opId).toBe(id);
    expect(await screen.findByRole('heading', { name: 'Stopped' })).toBeDefined();
    expect(screen.getByText('The forward ended when you pressed Stop.')).toBeDefined();
    await settleIpc();
    expect(count('op_cancel')).toBe(1);
    expect(count('op_start_app_open')).toBe(1);
  });

  test('Open browser when ready traces the choice and serves the address as a selectable field — the page opens nothing itself', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    await user.click(screen.getByRole('button', { name: 'Open browser when ready' }));
    await until('the browser ask rides the wire', () => count('op_start_app_open') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_start_app_open')?.args?.openBrowser).toBe(true);
    const startId = mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id ?? '';
    expect(mockD5().trace).toContainEqual({ kind: 'app-open-browser', id: startId });
    const address = (await screen.findByLabelText('Ready address')) as HTMLInputElement;
    expect(address.value).toBe('http://localhost:8080');
    // A selectable, copyable field — never a link, never an opener on this page.
    expect(address.tagName).toBe('INPUT');
    expect(address.readOnly).toBe(true);
    expect(document.querySelector('a[href="http://localhost:8080"]')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Stop' }));
    await until('the stop cancels the owned forward', () => count('op_cancel') === 1);
    await settleIpc();
  });

  test('the unhealthy refusal shows the observed facts, and Continue re-asks this selection with exactly that pair', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'api-prod', 'api');
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the refused ask rides the wire', () => count('op_start_app_open') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_start_app_open')?.args).toMatchObject({
      target: 'prod-eu',
      registration: 'api-prod',
      workload: 'api',
      ack: null,
    });
    expect(
      await screen.findByRole('heading', { name: 'This registration is not Healthy' }),
    ).toBeDefined();
    expect(screen.getByText(/sync Synced, health Degraded/)).toBeDefined();
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Continue anyway' }));
    await until('the continued ask rides the wire', () => count('op_start_app_open') === 2);
    expect(calls.filter((entry) => entry.cmd === 'op_start_app_open')[1]?.args).toEqual({
      target: 'prod-eu',
      registration: 'api-prod',
      workload: 'api',
      containerPort: null,
      localPort: null,
      ack: { sync: 'Synced', health: 'Degraded' },
      openBrowser: false,
    });
    // The honoured continue reaches the real forward, on the typed ready fact.
    const address = (await screen.findByLabelText('Ready address')) as HTMLInputElement;
    expect(address.value).toBe('http://localhost:8080');
    expect(screen.getByText(/Forwarding svc\/api in namespace api/)).toBeDefined();
    await settleIpc();
    // The ended refusal's operation was discarded, never cancelled; the forward runs on.
    expect(count('op_cancel')).toBe(0);
    expect(
      calls
        .filter((entry) => entry.cmd === 'op_discard')
        .map((entry) => entry.args?.opId)
        .map(String),
    ).toEqual([String(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id)]);
    await user.click(screen.getByRole('button', { name: 'Stop' }));
    await settleIpc();
    // Close the modal and switch workload pick: the shown refusal and its Continue go with it.
    await user.click(screen.getByRole('button', { name: 'Close' }));
    await user.click(screen.getByRole('button', { name: 'Read api-worker' }));
    await until('the pick change discards the ended forward', () => count('op_discard') === 2);
    expect(screen.queryByRole('button', { name: 'Continue anyway' })).toBeNull();
    expect(screen.queryByRole('heading', { name: 'This registration is not Healthy' })).toBeNull();
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    expect(count('op_cancel')).toBe(1);
  });

  test('Stop while the id is still being answered lands once the id arrives — and no address is ever claimed', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const gate: { id: number | null; release: (() => void) | null } = { id: null, release: null };
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'op_start_app_open') {
        void Promise.resolve(invoke(cmd, args, options)).then((opId) => {
          gate.id = Number(opId);
        });
        return new Promise<number>((resolve) => {
          gate.release = () => resolve(gate.id ?? -1);
        });
      }
      return invoke(cmd, args, options);
    };
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the held ask rides the wire', () => count('op_start_app_open') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    expect(screen.getByText('Starting the forward…')).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Stop' }));
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    gate.release?.();
    await until('the stop lands on the late id once', () => count('op_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_cancel')?.args?.opId).toBe(id);
    expect(await screen.findByRole('heading', { name: 'Stopped' })).toBeDefined();
    await settleIpc();
    expect(screen.queryByLabelText('Ready address')).toBeNull();
    expect(count('op_cancel')).toBe(1);
  });

  test('back cancels the owned forward exactly once and leaves no stale address behind', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the ask rides the wire', () => count('op_start_app_open') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    await screen.findByLabelText('Ready address');
    await user.click(screen.getByRole('button', { name: 'Close' }));
    // Persistent ActiveForwardStrip remains visible outside the modal until leaving.
    await screen.findByLabelText('Ready address');
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    await until('the back cancels the owned forward', () => count('op_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_cancel')?.args?.opId).toBe(id);
    await screen.findByRole('table', { name: 'Applications' });
    expect(screen.queryByLabelText('Ready address')).toBeNull();
    // The same registration again: a fresh section, no carried run.
    await user.click(await screen.findByRole('button', { name: 'web-prod' }));
    await screen.findByRole('heading', { level: 1, name: 'web-prod' });
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Open…' }));
    expect(
      (screen.getByRole('button', { name: 'Forward only' }) as HTMLButtonElement).disabled,
    ).toBe(false);
    await settleIpc();
    expect(count('op_cancel')).toBe(1);
  });

  test('a pick change cancels the running forward once, and the next ask names the new pick alone', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the first ask rides the wire', () => count('op_start_app_open') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    await screen.findByLabelText('Ready address');
    await user.click(screen.getByRole('button', { name: 'Close' }));
    await user.click(screen.getByRole('button', { name: 'Read web-worker' }));
    await until('the pick change cancels the owned forward', () => count('op_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_cancel')?.args?.opId).toBe(id);
    expect(screen.queryByLabelText('Ready address')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Open…' }));
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the new pick’s ask rides the wire', () => count('op_start_app_open') === 2);
    expect(calls.filter((entry) => entry.cmd === 'op_start_app_open')[1]?.args?.workload).toBe(
      'web-worker',
    );
    const address = (await screen.findByLabelText('Ready address')) as HTMLInputElement;
    expect(address.value).toBe('http://localhost:8080');
    expect(screen.getByText(/Forwarding svc\/web-worker in namespace web/)).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Stop' }));
    await settleIpc();
    expect(count('op_cancel')).toBe(2);
  });

  test('the lock cancels the owned forward exactly once', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the ask rides the wire', () => count('op_start_app_open') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    await user.click(screen.getByRole('button', { name: 'Close' }));
    await user.click(screen.getByRole('button', { name: /^Lock/ }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await until('the lock cancels the owned forward', () => count('op_cancel') >= 1);
    await settleIpc();
    expect(
      calls.filter((entry) => entry.cmd === 'op_cancel').map((entry) => entry.args?.opId),
    ).toEqual([id]);
  });

  test('a start that answers after the back is cancelled and discarded once, never shown', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const gate: { id: number | null; release: (() => void) | null } = { id: null, release: null };
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'op_start_app_open') {
        void Promise.resolve(invoke(cmd, args, options)).then((opId) => {
          gate.id = Number(opId);
        });
        return new Promise<number>((resolve) => {
          gate.release = () => resolve(gate.id ?? -1);
        });
      }
      return invoke(cmd, args, options);
    };
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the held ask rides the wire', () => count('op_start_app_open') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    await user.click(screen.getByRole('button', { name: 'Close' }));
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    gate.release?.();
    await settleIpc();
    expect(
      calls.filter((entry) => entry.cmd === 'op_cancel').map((entry) => entry.args?.opId),
    ).toEqual([id]);
    expect(
      calls.filter((entry) => entry.cmd === 'op_discard').map((entry) => entry.args?.opId),
    ).toEqual([id]);
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    expect(screen.queryByLabelText('Ready address')).toBeNull();
  });

  test('the honest refusals: a bundle with no pick is the chooser, a raw-YAML registration says its primary Service is unknown, and an empty-Service answer is its own words', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await user.click(await screen.findByRole('button', { name: 'web-prod' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'web-prod' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Open…' }));
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the chooser ask rides the wire', () => count('op_start_app_open') === 1);
    expect(await screen.findByRole('heading', { name: 'Choose a workload first' })).toBeDefined();
    expect(screen.getByText(/deploys 2 workloads \(web, web-worker\)/)).toBeDefined();
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Close' }));
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    await user.click(await screen.findByRole('button', { name: 'docs-prod' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'docs-prod' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Open…' }));
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the legacy ask rides the wire', () => count('op_start_app_open') === 2);
    // The raw-YAML answer names the unknown primary Service and the no-guess fact — it must
    // never read as the workload-identified "no Service to forward" answer beside it.
    expect(
      await screen.findByRole('heading', { name: 'The primary Service is unknown' }),
    ).toBeDefined();
    expect(screen.getByText(/renders raw Kubernetes resources/)).toBeDefined();
    expect(screen.getByText(/none is guessed/)).toBeDefined();
    expect(screen.queryByRole('heading', { name: 'No Service to forward' })).toBeNull();
    // The empty-Service answer, intercepted: the matched Service declares no ports.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'op_start_app_open') {
        const opId = mockOps().startRead('App open · web-prod', 'prod-eu', {
          end: () => ({
            result: {
              open: 'refused',
              why: { why: 'no_service_port', service: 'web' },
            } as unknown as JsonValue,
          }),
        });
        return Promise.resolve(opId);
      }
      return invoke(cmd, args, options);
    };
    await user.click(screen.getByRole('button', { name: 'Close' }));
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    await user.click(await screen.findByRole('button', { name: 'web-prod' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'web-prod' })).toBeDefined();
    await user.click(await screen.findByRole('button', { name: 'Read web' }));
    await screen.findByRole('table', { name: 'Pods' });
    await user.click(screen.getByRole('button', { name: 'Open…' }));
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    expect(
      await screen.findByRole('heading', { name: 'Service “web” declares no ports' }),
    ).toBeDefined();
    expect(screen.getByText(/unless you override the service port above/i)).toBeDefined();
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    await settleIpc();
  });

  test('a forward that fails early says the failure it ended with, and claims no address', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the ask rides the wire', () => count('op_start_app_open') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    mockOps().settleRead(id, { kind: 'refusal', reason: 'synthetic forward failure' });
    expect(await screen.findByRole('heading', { name: 'The forward failed' })).toBeDefined();
    expect(screen.getByText('synthetic forward failure')).toBeDefined();
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    await settleIpc();
    expect(count('op_cancel')).toBe(0);
  });

  test('a refreshed missing detail keeps one reachable Stop for the running forward, and nothing else of the Open section', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await openForOpen(user, 'web-prod', 'web');
    await user.click(screen.getByRole('button', { name: 'Forward only' }));
    await until('the ask rides the wire', () => count('op_start_app_open') === 1);
    const id = Number(mockD5().trace.find((entry) => entry.kind === 'app-open-start')?.id);
    await screen.findByLabelText('Ready address');
    // The next refresh's read answers the typed `missing` for the shown registration.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'app_status') {
        return invoke(
          cmd,
          { ...(args as Record<string, unknown>), registration: 'nope-prod' },
          options,
        );
      }
      return invoke(cmd, args, options);
    };
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    // The Found body is gone: the typed missing answer is the page's own honest panel.
    expect(
      await screen.findByRole('heading', { name: 'Nothing answers for “web-prod”' }),
    ).toBeDefined();
    // The Open section went with it — and no stale address is claimed anywhere.
    expect(screen.queryByRole('button', { name: 'Forward only' })).toBeNull();
    expect(screen.queryByRole('group', { name: 'Ready forward' })).toBeNull();
    expect(screen.queryByLabelText('Ready address')).toBeNull();
    // The already-active owned forward keeps exactly one reachable Stop.
    await user.click(screen.getByRole('button', { name: 'Stop the forward' }));
    await until('the strip’s stop cancels the owned forward', () => count('op_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'op_cancel')?.args?.opId).toBe(id);
    // The end retires the strip: nothing of the run remains offered.
    await settleIpc();
    expect(screen.queryByRole('button', { name: 'Stop the forward' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
    expect(count('op_cancel')).toBe(1);
    expect(count('op_start_app_open')).toBe(1);
  });
});

/** The mounted Validate panel's dialog, opened from `name`'s entry button. */
async function openValidate(user: ReturnType<typeof userEvent.setup>): Promise<HTMLElement> {
  await user.click(screen.getByRole('button', { name: 'Validate manifest…' }));
  const dialog = await screen.findByRole('dialog', { name: 'Validate manifest' });
  // The no-selection gate: nothing reads until a path is typed and Validate is pressed.
  expect(
    (within(dialog).getByRole('button', { name: 'Validate' }) as HTMLButtonElement).disabled,
  ).toBe(true);
  return dialog;
}

/** Wraps app_validate so its REAL mock answer is delivered only when the test releases it. */
function holdValidates(): { readonly release: () => void } {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  const held: Array<() => void> = [];
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    if (cmd === 'app_validate') {
      const real = invoke(cmd, args, options);
      return new Promise((resolve, reject) => {
        held.push(() => {
          // The real end, whatever it was: an answer resolves, a cancelled read rejects.
          void Promise.resolve(real).then(resolve, reject);
        });
      });
    }
    return invoke(cmd, args, options);
  };
  return { release: () => held.shift()?.() };
}

/** Wraps app_validate so the wire itself refuses with the typed missing-tool error. */
function refuseValidates(error: UiError): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    if (cmd === 'app_validate') return Promise.reject(error);
    return invoke(cmd, args, options);
  };
}

/**
 * Holds app_validate before the mock sees it, and lets a read_cancel for that ask end it
 * cancelled — exactly the end the real door answers when read_cancel trips a running read
 * (proven at the wire in d5.test.ts). Deterministic where the bare mock is not: it settles
 * a validate on its own macrotask, so a late hold would race the panel's Cancel.
 */
function holdValidateUntilCancelled(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  let endAsk: ((reason: unknown) => void) | null = null;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    if (cmd === 'app_validate') {
      // The ask never reaches the mock (it is held before it), so it is recorded here,
      // exactly as the recorder would have.
      calls.push({
        cmd,
        args: typeof args === 'object' && args !== null ? (args as Record<string, unknown>) : null,
      });
      return new Promise((_resolve, reject) => {
        endAsk = reject;
      });
    }
    if (cmd === 'read_cancel' && endAsk !== null) {
      const result = invoke(cmd, args, options);
      const end = endAsk;
      endAsk = null;
      end({
        code: CORE_ERROR_CODES.OP_CANCELLED,
        message: 'operation cancelled',
        help: null,
        causes: [],
        fields: {},
      });
      return result;
    }
    return invoke(cmd, args, options);
  };
}

/** The typed missing-tool end the real door answers when no cue is installed (WI-1131). */
const NO_CUE_REFUSAL: UiError = {
  code: CORE_ERROR_CODES.ENV_CUE_NOT_FOUND,
  message: 'cue is not on PATH for this user.',
  help: 'Install cue from https://cue-lang.org/docs/install/ or with your package manager.',
  causes: [],
  fields: {},
};

describe('the standalone Validate route in the actual App (WI-1132)', () => {
  test('the Targets view validates a local manifest with no target and no cluster at all', async () => {
    const user = await boot();
    // No tab anywhere: the global view carries the route, and validating touches neither.
    await user.click(screen.getByRole('button', { name: 'Validate manifest…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Validate manifest' });
    await user.type(
      within(dialog).getByLabelText('Project, package folder, or .cue file'),
      '/picked/landing',
    );
    const asked = calls.length;
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    await until('the validate read rides the wire', () => count('app_validate') === 1);
    await settleIpc();
    // The explicit selection is the whole ask — no target field, no cluster arg beside it.
    const args = calls.find((entry) => entry.cmd === 'app_validate')?.args ?? {};
    expect(args.path).toBe('/picked/landing');
    expect(Number.isSafeInteger(args.readId)).toBe(true);
    // The typed verdict, whole: the scope files in the answer's own words and the roster.
    expect(await within(dialog).findByText('Valid — 1 workload')).toBeDefined();
    expect(
      within(dialog).getByText(
        'Evaluated 2 files — the project’s apprafter package: apprafter.cue, environments.cue.',
      ),
    ).toBeDefined();
    const roster = within(dialog).getByRole('table', { name: 'Workloads' });
    expect(within(roster).getAllByRole('cell', { name: 'landing' })).toHaveLength(2);
    expect(within(roster).getByRole('cell', { name: 'web' })).toBeDefined();
    expect(within(roster).getByRole('cell', { name: 'prod' })).toBeDefined();
    expect(within(roster).getByRole('cell', { name: 'dev, prod' })).toBeDefined();
    // Nothing but the validate read was asked: no cluster traffic, no writes of any kind.
    const during = calls.slice(asked).map((entry) => entry.cmd);
    expect(during.every((cmd) => cmd === 'app_validate')).toBe(true);
    expect(mockD5().trace.every((entry) => entry.kind === 'validate')).toBe(true);
  });

  test('the Applications route shows the tool’s exact findings, over the owner’s ids', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    const before = mockD5().trace.length;
    const dialog = await openValidate(user);
    await user.type(
      within(dialog).getByLabelText('Project, package folder, or .cue file'),
      '/picked/broken',
    );
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    await until('the validate read rides the section’s owner', () => count('app_validate') === 1);
    await settleIpc();
    expect(await within(dialog).findByText('Not valid — 1 finding')).toBeDefined();
    expect(
      within(dialog).getByText('Evaluated 1 file — the single selected file: landing.cue.'),
    ).toBeDefined();
    // The diagnostic verbatim, as the read answered it — selectable, nothing re-worded.
    expect(
      within(dialog).getByText('landing.cue:4:5: field replicas does not exist'),
    ).toBeDefined();
    // The window adds exactly ONE read — the validate ask — and ONE allocator spans the
    // list read and the validate read: no id ever repeats.
    const added = mockD5().trace.slice(before);
    expect(added).toHaveLength(1);
    expect(added[0]?.kind).toBe('validate');
    const ids = mockD5().trace.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  test('a path edit retires the held read once, and its late answer lands nowhere', async () => {
    const user = await boot();
    const hold = holdValidates();
    const dialog = await openValidate(user);
    await user.type(
      within(dialog).getByLabelText('Project, package folder, or .cue file'),
      '/picked/broken',
    );
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    await until('the first ask rides the wire', () => count('app_validate') === 1);
    const first = mockD5().trace.find((entry) => entry.kind === 'validate')?.id;
    // The edit retires the read about the old selection through the existing read_cancel.
    await user.type(within(dialog).getByLabelText('Project, package folder, or .cue file'), 'x');
    await until('the edit cancels the retired ask', () => count('read_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'read_cancel')?.args?.readId).toBe(Number(first));
    // The newer selection asks on its own id.
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    await until('the second ask rides the wire', () => count('app_validate') === 2);
    // The first ask's late answer is dropped whole: no findings of the old selection.
    hold.release();
    await settleIpc();
    expect(within(dialog).queryByText('Not valid — 1 finding')).toBeNull();
    expect(within(dialog).queryByText(/field replicas does not exist/)).toBeNull();
    expect(mockD5().trace.filter((entry) => entry.kind === 'read-cancel')).toHaveLength(1);
    // The newer selection's own answer is the one that lands.
    hold.release();
    expect(await within(dialog).findByText('Valid — 1 workload')).toBeDefined();
    expect(
      within(dialog).getByText(
        'Evaluated 2 files — the project’s apprafter package: apprafter.cue, environments.cue.',
      ),
    ).toBeDefined();
    await settleIpc();
  });

  test('the panel’s own Cancel press gives the id up once and the cancelled end is its own words', async () => {
    const user = await boot();
    holdValidateUntilCancelled();
    const dialog = await openValidate(user);
    await user.type(
      within(dialog).getByLabelText('Project, package folder, or .cue file'),
      '/picked/landing',
    );
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    await until('the ask rides the wire', () => count('app_validate') === 1);
    const id = Number(calls.find((entry) => entry.cmd === 'app_validate')?.args?.readId);
    await user.click(within(dialog).getByRole('button', { name: 'Cancel validation' }));
    await until('the cancel gives the owned id up', () => count('read_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'read_cancel')?.args?.readId).toBe(Number(id));
    // The cancelled end, distinct from every verdict and from a refusal: stopped before a
    // result, no validation verdict, and no project file touched.
    expect(await within(dialog).findByText('Cancelled')).toBeDefined();
    expect(
      within(dialog).getByText(
        'The validation of /picked/landing was stopped before it could answer: there is no validation verdict. Your project files were not changed.',
      ),
    ).toBeDefined();
    await settleIpc();
    expect(count('read_cancel')).toBe(1);
    expect(count('app_validate')).toBe(1);
  });

  test('closing the panel retires the held read exactly once', async () => {
    const user = await boot();
    const hold = holdValidates();
    const dialog = await openValidate(user);
    await user.type(
      within(dialog).getByLabelText('Project, package folder, or .cue file'),
      '/picked/landing',
    );
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    await until('the ask rides the wire', () => count('app_validate') === 1);
    const id = mockD5().trace.find((entry) => entry.kind === 'validate')?.id;
    // The footer Close (not the header's icon button, which shares the name).
    const footerClose = within(dialog)
      .getAllByRole('button', { name: 'Close' })
      .find((button) => button.textContent === 'Close');
    if (footerClose === undefined) throw new Error('the panel has no footer Close');
    await user.click(footerClose);
    await until('the close cancels the owned read', () => count('read_cancel') === 1);
    expect(calls.find((entry) => entry.cmd === 'read_cancel')?.args?.readId).toBe(Number(id));
    expect(screen.queryByRole('dialog', { name: 'Validate manifest' })).toBeNull();
    hold.release();
    await settleIpc();
    expect(count('read_cancel')).toBe(1);
  });

  test('the typed cue_not_found refusal, from the Targets entry: the real install help verbatim and the toolchain route', async () => {
    const user = await boot();
    refuseValidates(NO_CUE_REFUSAL);
    const dialog = await openValidate(user);
    await user.type(
      within(dialog).getByLabelText('Project, package folder, or .cue file'),
      '/picked/landing',
    );
    const asked = calls.length;
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    // The missing tool is its own outcome, said in the wire's own words — never dressed
    // up as a verdict of the manifest, never as a generic refusal.
    expect(await within(dialog).findByText('cue is missing')).toBeDefined();
    expect(within(dialog).getByText('cue is not on PATH for this user.')).toBeDefined();
    expect(
      within(dialog).getByText(
        'Install cue from https://cue-lang.org/docs/install/ or with your package manager.',
      ),
    ).toBeDefined();
    // The install route is wired here (the Shell's toolchain panel): it really opens.
    await user.click(within(dialog).getByRole('button', { name: 'Show the toolchain' }));
    expect(await screen.findByRole('dialog', { name: 'Toolchain' })).toBeDefined();
    // A refusal ends nothing beside itself: no read id was ever reserved, and nothing
    // write-shaped or cluster-riding was asked.
    expect(
      calls
        .slice(asked)
        .every(
          (entry) =>
            !entry.cmd.startsWith('op_') &&
            entry.cmd !== 'cluster_status' &&
            entry.cmd !== 'app_list' &&
            entry.cmd !== 'app_status',
        ),
    ).toBe(true);
    await settleIpc();
  });

  test('the same typed refusal from the Applications entry shows the same verbatim help', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    refuseValidates(NO_CUE_REFUSAL);
    const dialog = await openValidate(user);
    await user.type(
      within(dialog).getByLabelText('Project, package folder, or .cue file'),
      '/picked/landing',
    );
    await user.click(within(dialog).getByRole('button', { name: 'Validate' }));
    expect(await within(dialog).findByText('cue is missing')).toBeDefined();
    expect(
      within(dialog).getByText(
        'Install cue from https://cue-lang.org/docs/install/ or with your package manager.',
      ),
    ).toBeDefined();
    // The section wires the toolchain route too; nothing was started beyond the read —
    // no registration prepare, no execute, no write of any kind.
    expect(within(dialog).getByRole('button', { name: 'Show the toolchain' })).toBeDefined();
    await settleIpc();
    expect(count('op_start_app_add_prepare')).toBe(0);
    expect(count('op_execute')).toBe(0);
  });
});

/** The mounted Scaffold panel's dialog, opened from the Targets view's entry button. */
async function openScaffold(user: ReturnType<typeof userEvent.setup>): Promise<HTMLElement> {
  await user.click(screen.getByRole('button', { name: 'Scaffold project…' }));
  return screen.findByRole('dialog', { name: 'Scaffold a project' });
}

/** Types the folder and presses the ONE lookup; the choices answer is awaited. */
async function detect(
  user: ReturnType<typeof userEvent.setup>,
  dialog: HTMLElement,
  folder: string,
): Promise<void> {
  // Nothing reads while the path is typed: the lookup is the explicit press.
  await user.type(within(dialog).getByLabelText('Project folder'), folder);
  expect(count('add_scaffold_suggest')).toBe(0);
  await user.click(within(dialog).getByRole('button', { name: 'Detect runtimes' }));
  await until('the detection rode the wire', () => count('add_scaffold_suggest') === 1);
  await within(dialog).findByText('Detected via bun.lock — strong match');
}

describe('the standalone Scaffold route in the actual App (WI-1135)', () => {
  test('the lookup only reads; the review prepares; the confirm runs once and the receipt outlives its dialog', async () => {
    const user = await boot();
    expect(count('add_scaffold_suggest')).toBe(0);
    const dialog = await openScaffold(user);
    const asked = calls.length;
    await detect(user, dialog, '/picked/demo');
    // The lookup alone rode the wire: nothing was prepared, nothing was executed, and no
    // target anywhere was touched.
    expect(calls.slice(asked).every((entry) => entry.cmd === 'add_scaffold_suggest')).toBe(true);
    expect(count('scaffold_prepare')).toBe(0);
    expect(count('op_execute')).toBe(0);
    expect(count('app_list')).toBe(0);
    expect(count('op_start_app_add_prepare')).toBe(0);
    // The strong detection is the preselect, the marker named; the folder suggested the name.
    expect((within(dialog).getByRole('radio', { name: 'Bun' }) as HTMLInputElement).checked).toBe(
      true,
    );
    expect((within(dialog).getByLabelText('Application name') as HTMLInputElement).value).toBe(
      'demo',
    );
    // Create is the default intent — never a replace by default.
    expect(
      (
        within(dialog).getByRole('radio', {
          name: 'Create a new manifest',
        }) as HTMLInputElement
      ).checked,
    ).toBe(true);
    // The one deliberate review press prepares the held plan.
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the standalone prepare rode the wire', () => count('scaffold_prepare') === 1);
    const askedPrepare = calls.find((entry) => entry.cmd === 'scaffold_prepare')?.args ?? {};
    expect(askedPrepare.args).toEqual({
      folder: '/picked/demo',
      intent: 'create',
      runtimeSlug: 'bun',
      name: 'demo',
      namespace: 'apprafter',
      needs: [],
    });
    expect(Number.isSafeInteger(askedPrepare.readId)).toBe(true);
    // The review shows the EXACT bytes before anything is written.
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    expect(within(confirmDialog).getByText(/package apprafter/)).toBeDefined();
    expect(within(confirmDialog).getByText(/Writes/)).toBeDefined();
    // The one confirm press executes ONCE; the receipt survives the dialog's own close.
    await user.click(within(confirmDialog).getByRole('button', { name: 'Generate manifest' }));
    await until('the execute rode the wire', () => count('op_execute') === 1);
    await settleIpc();
    expect(count('op_execute')).toBe(1);
    expect(await within(dialog).findByText('The manifest is written and verified')).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Generate manifest' })).toBeNull();
    expect(
      within(dialog).getByText(/Created \/picked\/demo\/apprafter\/Application\.cue/),
    ).toBeDefined();
    expect(within(dialog).getByText(/There is no \.gitignore: none was created\./)).toBeDefined();
    expect(
      within(dialog).getByText(/[Nn]othing was registered, committed or pushed\./),
    ).toBeDefined();
    // One execution, then the replay cleanup: ONE op_execute of the held id, and its ONE
    // op_discard after the shown end — never a second dispatch, never an earlier discard.
    const executed = Number(calls.find((entry) => entry.cmd === 'op_execute')?.args?.opId);
    expect(Number.isSafeInteger(executed)).toBe(true);
    expect(
      calls.filter((entry) => entry.cmd === 'op_execute' && entry.args?.opId === executed),
    ).toHaveLength(1);
    const executeAt = calls.findIndex(
      (entry) => entry.cmd === 'op_execute' && entry.args?.opId === executed,
    );
    const cleanups = calls
      .map((entry, index) => ({ entry, index }))
      .filter(({ entry }) => entry.cmd === 'op_discard' && entry.args?.opId === executed)
      .map(({ index }) => index);
    expect(cleanups).toHaveLength(1);
    expect(cleanups[0]).toBeGreaterThan(executeAt);
    // ONE allocator across the reads this window made: no id ever repeats.
    const ids = mockD5().trace.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  test('an existing manifest refuses the default create; only the explicit replace reviews it, then replaces', async () => {
    const user = await boot();
    const dialog = await openScaffold(user);
    await detect(user, dialog, '/picked/exists');
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the refused create rode the wire', () => count('scaffold_prepare') === 1);
    expect(calls.find((entry) => entry.cmd === 'scaffold_prepare')?.args).toMatchObject({
      args: { intent: 'create' },
    });
    // The typed refusal, nothing held, nothing executed: the standing file is named.
    expect(
      await within(dialog).findByText(
        'A manifest already exists at /picked/exists/apprafter/Application.cue — nothing was written over it.',
      ),
    ).toBeDefined();
    expect(count('op_discard')).toBe(0);
    expect(count('op_execute')).toBe(0);
    // The one explicit way on: the replace intent, still review-gated.
    await user.click(within(dialog).getByRole('button', { name: 'Review a replace instead' }));
    expect(
      (
        within(dialog).getByRole('radio', {
          name: 'Replace an existing manifest',
        }) as HTMLInputElement
      ).checked,
    ).toBe(true);
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the replace prepare rode the wire', () => count('scaffold_prepare') === 2);
    expect(calls.filter((entry) => entry.cmd === 'scaffold_prepare')[1]?.args).toMatchObject({
      args: { intent: 'replace', folder: '/picked/exists' },
    });
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    // The review names the standing file and its MEASURED size beside the exact bytes.
    expect(within(confirmDialog).getByText(/Replaces the standing manifest/)).toBeDefined();
    expect(within(confirmDialog).getByText(/10 bytes as measured/)).toBeDefined();
    expect(within(confirmDialog).getByText(/package apprafter/)).toBeDefined();
    await user.click(within(confirmDialog).getByRole('button', { name: 'Replace manifest' }));
    await until('the replace execute rode the wire', () => count('op_execute') === 1);
    await settleIpc();
    expect(count('op_execute')).toBe(1);
    expect(await within(dialog).findByText('The manifest is written and verified')).toBeDefined();
    expect(
      within(dialog).getByText(/Replaced \/picked\/exists\/apprafter\/Application\.cue/),
    ).toBeDefined();
    // The held-plan lifecycle, exact: ONE execute of the held id; a discard of it only
    // AFTER the execute — the run's shown-end replay cleanup (startPlan's `ended` handler,
    // ipc/plans.ts: "forget an ended operation whose result was shown") — never before it.
    const executed = Number(calls.find((entry) => entry.cmd === 'op_execute')?.args?.opId);
    expect(Number.isSafeInteger(executed)).toBe(true);
    const executeAt = calls.findIndex(
      (entry) => entry.cmd === 'op_execute' && entry.args?.opId === executed,
    );
    const cleanups = calls
      .map((entry, index) => ({ entry, index }))
      .filter(({ entry }) => entry.cmd === 'op_discard' && entry.args?.opId === executed)
      .map(({ index }) => index);
    expect(cleanups).toHaveLength(1);
    expect(cleanups[0]).toBeGreaterThan(executeAt);
  });

  test('a held plan its confirm cancels is discarded exactly once; the next review prepares a fresh one', async () => {
    const user = await boot();
    const dialog = await openScaffold(user);
    await detect(user, dialog, '/picked/demo');
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the first plan is held', () => count('scaffold_prepare') === 1);
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    await user.click(within(confirmDialog).getByRole('button', { name: 'Cancel' }));
    await until('the discard rode the wire', () => count('op_discard') === 1);
    await settleIpc();
    expect(count('op_discard')).toBe(1);
    expect(count('op_execute')).toBe(0);
    // The PRE-RUN discard is what prevents execution: the held id was deleted in Rust with
    // it, so a dispatch of that exact id is plan_not_found — it can never run now. (The
    // refused probe itself is no execution: the plan was already gone.)
    const discarded = Number(calls.find((entry) => entry.cmd === 'op_discard')?.args?.opId);
    expect(Number.isSafeInteger(discarded)).toBe(true);
    const refused = await api
      .opExecute(discarded, new Channel())
      .catch((reason: unknown) => reason);
    expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
    // The fresh confirm's own execute, counted from here — past the refused probe.
    const afterProbe = calls.length;
    // The choices stand and review again — a FRESH plan.
    expect(within(dialog).getByRole('button', { name: 'Review the manifest' })).toBeDefined();
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the second prepare rode the wire', () => count('scaffold_prepare') === 2);
    const fresh = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    expect(within(fresh).getByText(/package apprafter/)).toBeDefined();
    await user.click(within(fresh).getByRole('button', { name: 'Generate manifest' }));
    await until('the fresh execute rode the wire', () =>
      calls.slice(afterProbe).some((entry) => entry.cmd === 'op_execute'),
    );
    await settleIpc();
    // Exactly ONE execution past the probe, of the FRESH plan's id — never the discarded
    // one — and its only cleanup is the post-run replay discard after the shown end.
    const executed = Number(
      calls.slice(afterProbe).find((entry) => entry.cmd === 'op_execute')?.args?.opId,
    );
    expect(Number.isSafeInteger(executed)).toBe(true);
    expect(executed).not.toBe(discarded);
    expect(
      calls
        .slice(afterProbe)
        .filter((entry) => entry.cmd === 'op_execute' && entry.args?.opId === executed),
    ).toHaveLength(1);
    const executeAt =
      afterProbe + calls.slice(afterProbe).findIndex((entry) => entry.cmd === 'op_execute');
    const cleanups = calls
      .map((entry, index) => ({ entry, index }))
      .filter(({ entry }) => entry.cmd === 'op_discard' && entry.args?.opId === executed)
      .map(({ index }) => index);
    expect(cleanups).toHaveLength(1);
    expect(cleanups[0]).toBeGreaterThan(executeAt);
    expect(await within(dialog).findByText('The manifest is written and verified')).toBeDefined();
  });

  test('the reviewed vendored module is named path by path, and the receipt lists exactly what was removed', async () => {
    const user = await boot();
    const dialog = await openScaffold(user);
    await detect(user, dialog, '/picked/legacy');
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the prepare rode the wire', () => count('scaffold_prepare') === 1);
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    expect(within(confirmDialog).getByText(/Removes the stale vendored module/)).toBeDefined();
    // The count is said in the review's own words (the plan's change row says it too).
    expect(within(confirmDialog).getAllByText(/2 reviewed paths/).length).toBeGreaterThan(0);
    expect(within(confirmDialog).getByText(/apprafter\/cue\.mod\/pkg\.cue/)).toBeDefined();
    await user.click(within(confirmDialog).getByRole('button', { name: 'Generate manifest' }));
    await until('the execute rode the wire', () => count('op_execute') === 1);
    await settleIpc();
    expect(await within(dialog).findByText('The manifest is written and verified')).toBeDefined();
    // The cleanup receipt, exact: children first, the .gitignore absent fact beside it.
    expect(
      within(dialog).getByText(
        /The stale vendored module was removed — 2 paths, children first: apprafter\/cue\.mod\/pkg\.cue, apprafter\/cue\.mod\./,
      ),
    ).toBeDefined();
  });

  test('a persisted manifest that cannot be verified is the truthful partial: the effects that never ran are named', async () => {
    const user = await boot();
    const dialog = await openScaffold(user);
    await detect(user, dialog, '/picked/demo-unverified');
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the prepare rode the wire', () => count('scaffold_prepare') === 1);
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    await user.click(within(confirmDialog).getByRole('button', { name: 'Generate manifest' }));
    await until('the execute rode the wire', () => count('op_execute') === 1);
    await settleIpc();
    expect(
      await within(dialog).findByText('The manifest was written, but it could not be verified'),
    ).toBeDefined();
    expect(within(dialog).getByText(/now exists, but its bytes could not be reread/)).toBeDefined();
    expect(within(dialog).getByText(/The legacy cleanup was not attempted/)).toBeDefined();
    expect(within(dialog).getByText(/\.gitignore was not touched/)).toBeDefined();
    // The partial is never the success headline, and nothing was ever registered.
    expect(screen.queryByText('The manifest is written and verified')).toBeNull();
    expect(
      within(dialog).getByText(/[Nn]othing was registered, committed or pushed\./),
    ).toBeDefined();
  });

  test('a stale run refusal is its own honest end: nothing is claimed, nothing retried', async () => {
    const user = await boot();
    // The panel's prepare is answered by a REAL held plan whose run ends in the typed
    // stale refusal — the exact shape the engine hands back when a re-checked fact moved.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    const destination = '/picked/exists/apprafter/Application.cue';
    const review = {
      project: '/picked/exists',
      apprafterDir: '/picked/exists/apprafter',
      destination,
      content: 'package apprafter\n',
      replaces: { path: destination, sizeBytes: 10 },
      runtimeSlug: 'bun',
      runtimeDisplay: 'Bun',
      port: 3000,
      name: 'demo',
      namespace: 'apprafter',
      needs: [],
      gitignore: { gitignore: 'absent' },
    };
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'scaffold_prepare') {
        const view = mockOps().registerPlan(
          {
            class: 'bounded',
            title: 'Generate the standalone manifest of demo',
            target: null,
            changes: [
              {
                kind: 'LocalManifest',
                object: destination,
                action: 'replace',
                detail: 'Bun · port 3000',
              },
            ],
          },
          {
            end: () => ({
              result: {
                generate: 'refused',
                why: {
                  why: 'replacement_changed',
                  path: destination,
                  detail: 'the bytes are no longer the reviewed ones',
                },
              } as unknown as JsonValue,
            }),
          },
        );
        return Promise.resolve({ standalone: 'ready', plan: { view, review } });
      }
      return invoke(cmd, args, options);
    };
    const dialog = await openScaffold(user);
    await detect(user, dialog, '/picked/exists');
    // The explicit replace intent, then the review of the synthesized plan.
    await user.click(within(dialog).getByRole('radio', { name: 'Replace an existing manifest' }));
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    expect(within(confirmDialog).getByText(/Replaces the standing manifest/)).toBeDefined();
    await user.click(within(confirmDialog).getByRole('button', { name: 'Replace manifest' }));
    await until('the execute rode the wire', () => count('op_execute') === 1);
    await settleIpc();
    expect(count('op_execute')).toBe(1);
    // The stale refusal: the headline never says written, the file stands as found.
    expect(await within(dialog).findByText('Nothing was written')).toBeDefined();
    expect(within(dialog).getByText(/no longer matches the reviewed bytes/)).toBeDefined();
    expect(within(dialog).getByText(/the file stands exactly as it was found/)).toBeDefined();
    expect(screen.queryByText('The manifest is written and verified')).toBeNull();
    // A spent plan is never retried: the receipt stands, no second execute anywhere.
    await settleIpc();
    expect(count('op_execute')).toBe(1);
  });

  test('the reviewed .gitignore append is the exact effect, and the receipt says what actually happened', async () => {
    const user = await boot();
    const dialog = await openScaffold(user);
    await detect(user, dialog, '/picked/demo-gitignore');
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the prepare rode the wire', () => count('scaffold_prepare') === 1);
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    expect(
      within(confirmDialog).getByText(
        /\.gitignore is here: the review plans to append the one apprafter local entry/,
      ),
    ).toBeDefined();
    // The exact entry, spelled in this door's preview (the CLI's own review never shows it).
    expect(within(confirmDialog).getByText(/\.apprafter\/local\//)).toBeDefined();
    expect(
      within(confirmDialog).getByText(
        /a newline separator goes in first when the file does not end with one/,
      ),
    ).toBeDefined();
    await user.click(within(confirmDialog).getByRole('button', { name: 'Generate manifest' }));
    await until('the execute rode the wire', () => count('op_execute') === 1);
    await settleIpc();
    expect(await within(dialog).findByText('The manifest is written and verified')).toBeDefined();
    expect(
      within(dialog).getByText(/\.gitignore was appended: it now carries the apprafter local line/),
    ).toBeDefined();
  });

  test('an ambiguous detection preselects nothing: both strong markers stay visible and Review waits for the explicit pick', async () => {
    const user = await boot();
    // A folder whose markers genuinely disagree: bun.lock AND Cargo.toml, both strong —
    // the shape the CLI explicitly asks about. The detection is answered by the SAME wire
    // shape, only with the two strong hits.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'add_scaffold_suggest') {
        return Promise.resolve({
          detected: [
            { runtime: 'bun', confidence: 'high', marker: 'bun.lock' },
            { runtime: 'rust', confidence: 'high', marker: 'Cargo.toml' },
          ],
          runtimes: [
            { runtime: 'bun', display: 'Bun' },
            { runtime: 'rust', display: 'Rust' },
          ],
          needs: ['pg', 'redis', 'disk'],
        });
      }
      return invoke(cmd, args, options);
    };
    const dialog = await openScaffold(user);
    await user.type(within(dialog).getByLabelText('Project folder'), '/picked/mixed');
    await user.click(within(dialog).getByRole('button', { name: 'Detect runtimes' }));
    // Both strong candidates are shown with their own markers; NEITHER is preselected.
    expect(await within(dialog).findByText('Detected via bun.lock — strong match')).toBeDefined();
    expect(within(dialog).getByText('Detected via Cargo.toml — strong match')).toBeDefined();
    expect((within(dialog).getByRole('radio', { name: 'Bun' }) as HTMLInputElement).checked).toBe(
      false,
    );
    expect((within(dialog).getByRole('radio', { name: 'Rust' }) as HTMLInputElement).checked).toBe(
      false,
    );
    // Review waits for the explicit pick: the control is off until a runtime is chosen,
    // and a press on it starts nothing.
    const review = within(dialog).getByRole('button', {
      name: 'Review the manifest',
    }) as HTMLButtonElement;
    expect(review.disabled).toBe(true);
    await user.click(review);
    expect(count('scaffold_prepare')).toBe(0);
    // The explicit pick is the one that enables the review — and the one that rides.
    await user.click(within(dialog).getByRole('radio', { name: 'Rust' }));
    expect((review as HTMLButtonElement).disabled).toBe(false);
    await user.click(review);
    await until('the explicit pick’s prepare rode the wire', () => count('scaffold_prepare') === 1);
    expect(calls.find((entry) => entry.cmd === 'scaffold_prepare')?.args).toMatchObject({
      args: { folder: '/picked/mixed', runtimeSlug: 'rust', intent: 'create' },
    });
    // Leave nothing held: the confirm's own cancel gives the fresh plan up at once.
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    await user.click(within(confirmDialog).getByRole('button', { name: 'Cancel' }));
    await until('the held plan is discarded', () => count('op_discard') === 1);
    await settleIpc();
    expect(count('op_execute')).toBe(0);
  });

  test('a folder that detects nothing preselects nothing: blank is an explicit pick, never a default', async () => {
    const user = await boot();
    const dialog = await openScaffold(user);
    await user.type(within(dialog).getByLabelText('Project folder'), '/picked/no-lock');
    await user.click(within(dialog).getByRole('button', { name: 'Detect runtimes' }));
    await until('the detection rode the wire', () => count('add_scaffold_suggest') === 1);
    // The honest fallback, shown with its own words — and never chosen for the operator.
    expect(await within(dialog).findByText('no marker matched')).toBeDefined();
    expect((within(dialog).getByRole('radio', { name: 'blank' }) as HTMLInputElement).checked).toBe(
      false,
    );
    expect(
      (
        within(dialog).getByRole('button', {
          name: 'Review the manifest',
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    // The blank pick is the operator's own explicit choice.
    await user.click(within(dialog).getByRole('radio', { name: 'blank' }));
    expect(
      (
        within(dialog).getByRole('button', {
          name: 'Review the manifest',
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(false);
    await settleIpc();
    expect(count('scaffold_prepare')).toBe(0);
  });

  test('the Applications route’s own entry mounts the same panel over the tab owner’s ids', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    const before = mockD5().trace.length;
    // The section header's one scaffold entry — beside Validate, above the read's states.
    await user.click(screen.getByRole('button', { name: 'Scaffold project…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Scaffold a project' });
    await detect(user, dialog, '/picked/demo');
    await user.click(within(dialog).getByRole('button', { name: 'Review the manifest' }));
    await until('the prepare rode the section owner', () => count('scaffold_prepare') === 1);
    expect(calls.find((entry) => entry.cmd === 'scaffold_prepare')?.args).toMatchObject({
      args: { folder: '/picked/demo', intent: 'create', runtimeSlug: 'bun' },
    });
    const confirmDialog = await screen.findByRole('dialog', {
      name: /Generate the standalone manifest of /,
    });
    await user.click(within(confirmDialog).getByRole('button', { name: 'Generate manifest' }));
    await until('the execute rode the wire', () =>
      calls.slice(before).some((entry) => entry.cmd === 'op_execute'),
    );
    await settleIpc();
    expect(await within(dialog).findByText('The manifest is written and verified')).toBeDefined();
    // The list read and both scaffold asks rode ONE owner allocator: no id ever repeats.
    const ids = mockD5()
      .trace.slice(before)
      .map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(count('op_start_app_add_prepare')).toBe(0);
    expect(count('app_list')).toBe(1);
  });
});

/** The exact-readback stories of the Add route (WI-1164): the confirmed creation and the
 *  uncertain verdict both read the EXACT derived registration in the EXACT reviewed
 *  AppProject's scope through the section's own drill-in query; a denied read and a
 *  missing one stay distinct and neither implies the create did not happen nor retries
 *  it; a lock or a target change before Check never opens the original name anywhere.
 *  The production path is the real shell, the real prepare and the real single-use plan;
 *  the found/missing/403/late answers are safe injected responses at the invoke boundary
 *  (the demo mock itself is untouched — its state resets per install and no target table
 *  is shared). */
describe('the Add route — exact readback, and the guards around Check (WI-1164)', () => {
  /** The injected `found` answer for `checkout` in project `checkout-dev`: an
   *  apprafter-managed registration a custom AppProject holds, nothing synced yet, so
   *  the answer's own eligibility fact reads read-only (outside `apps`). */
  const FOUND_CHECKOUT = {
    reach: { status: 'reached' },
    report: {
      registration: 'found',
      status: {
        row: {
          name: 'checkout',
          env: null,
          destinationNamespace: 'apprafter',
          workloads: null,
          repo: 'git.example/acme/checkout',
          sync: null,
          health: { source: 'registration', status: null },
        },
        application: 'checkout',
        workloads: [],
        operationsEligible: false,
        siblings: { siblings: 'listed', rows: [] },
        selected: { selected: 'not_asked', why: { why: 'not_synced' } },
      },
    },
    at: 1_700_000_000_000,
  };

  /** The injected denied read — a 403 on the named registration's GET, at its REAL
   *  wire shape (offline Rust evidence, `cluster.rs` + `error.rs`): the read's GET
   *  error is the CLI's classified kubectl child failure, `kube_error_kind` reads it
   *  `Forbidden`, and `ClusterReach::from_error` maps a 403 to `Failed` — never
   *  `Unauthorized` (that is a 401's own reach) — with the code, the whole stderr
   *  sentence and empty fields the `UiError` projection carries for it, no report. */
  const DENIED_CHECKOUT = {
    reach: {
      status: 'failed',
      error: {
        code: 'apprafter::cluster::kubectl_failed',
        message:
          'kubectl get application.argoproj.io failed (exit Some(1)): Error from server (Forbidden): applications.argoproj.io "checkout" is forbidden: User "system:serviceaccount:apprafter:apprafter" cannot get resource "applications.argoproj.io" in the namespace "argocd"',
        help: null,
        causes: [],
        fields: {},
      },
    },
    report: null,
    at: 1_700_000_000_000,
  };

  /**
   * Answers every `app_status` for the named registration with `answer` (a typed
   * LiveRead<NamedRegistration> shape), recording each ask's selectors; every other
   * command rides the real stack underneath. Installed at the invoke boundary — the
   * production path is untouched.
   */
  function injectAppStatus(registration: string, answer: unknown): void {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (
        cmd === 'app_status' &&
        (args as { registration?: string } | null)?.registration === registration
      ) {
        // Recorded like the boundary recorder records, so the exact selectors the
        // section asked are asserted on the same log as every other command's.
        calls.push({
          cmd,
          args:
            typeof args === 'object' && args !== null ? (args as Record<string, unknown>) : null,
        });
        return Promise.resolve(answer);
      }
      return invoke(cmd, args, options);
    };
  }

  /** Rewrites the ONE finished execute outcome whose typed result says `created` into
   *  the late/unknown verdict — after a REAL prepare and a REAL one-shot dispatch, the
   *  answer the page decodes is injected, as a lost response reads. */
  function injectUnknownOutcome(): void {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          runCallback?: (id: number, data: { index: number; message: unknown }) => void;
        };
      }
    ).__TAURI_INTERNALS__;
    const runCallback = internals.runCallback;
    if (runCallback === undefined) throw new Error('no runCallback');
    internals.runCallback = (id, data) => {
      const message = data.message as {
        kind?: string;
        outcome?: { status?: string; result?: { applied?: string; name?: string } | null };
      };
      if (
        message.kind === 'finished' &&
        message.outcome?.status === 'completed' &&
        message.outcome.result?.applied === 'created'
      ) {
        data.message = {
          kind: 'finished',
          outcome: {
            status: 'completed',
            result: { applied: 'unknown', name: message.outcome.result.name },
          },
        };
      }
      return runCallback(id, data);
    };
  }

  /** Rewrites the ONE finished execute outcome whose typed result says plain `created`
   *  into the SAME create carrying the advisory coverage notice — after a REAL prepare
   *  and a REAL one-shot dispatch, so the receipt's journey is the production one and
   *  only the answer's payload carries the notice a present-mode confirmation missed. */
  function injectNoticeOutcome(): void {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          runCallback?: (id: number, data: { index: number; message: unknown }) => void;
        };
      }
    ).__TAURI_INTERNALS__;
    const runCallback = internals.runCallback;
    if (runCallback === undefined) throw new Error('no runCallback');
    internals.runCallback = (id, data) => {
      const message = data.message as {
        kind?: string;
        outcome?: { status?: string; result?: { applied?: string; name?: string } | null };
      };
      if (
        message.kind === 'finished' &&
        message.outcome?.status === 'completed' &&
        message.outcome.result?.applied === 'created'
      ) {
        data.message = {
          kind: 'finished',
          outcome: {
            status: 'completed',
            result: {
              applied: 'created',
              name: message.outcome.result.name,
              notice: {
                notice: 'no_matching_creds',
                repo: 'git.example/acme/checkout',
                setup: {
                  suggestedName: 'github-acme',
                  urlPrefix: 'https://git.example/acme',
                  patCreationUrl: 'https://git.example/settings/tokens/new',
                  readScopes: ['repo', 'read:packages'],
                },
              },
            },
          },
        };
      }
      return runCallback(id, data);
    };
  }

  /** The remote custom-project journey through the REAL wizard to its confirm button:
   *  checkout, base deploy, AppProject `checkout-dev` typed on the Custom card. */
  async function driveToConfirm(user: ReturnType<typeof userEvent.setup>): Promise<void> {
    await user.click(screen.getByRole('button', { name: 'Add application' }));
    const dialog = await screen.findByRole('dialog', { name: 'Add application to prod-eu' });
    await user.type(
      within(dialog).getByLabelText('Repository URL'),
      'https://git.example/acme/checkout',
    );
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    const nameField = within(dialog).getByLabelText('Application name');
    await user.clear(nameField);
    await user.type(nameField, 'checkout');
    await user.click(within(dialog).getByRole('radio', { name: 'Custom' }));
    await user.type(within(dialog).getByLabelText('Custom AppProject'), 'checkout-dev');
    await user.click(within(dialog).getByRole('button', { name: 'Review' }));
    await until('the prepare rode the wire', () => count('op_start_app_add_prepare') === 1);
    await screen.findByRole('dialog', { name: "Register Argo CD Application 'checkout'" });
    // The review alone never wrote: still exactly one prepare, zero executes.
    expect(count('op_execute')).toBe(0);
  }

  /** The executed plan's opId, from the recorded calls. */
  const executedPlanId = (): number => {
    const id = calls.find((entry) => entry.cmd === 'op_execute')?.args?.opId;
    if (typeof id !== 'number') throw new Error('no execute recorded');
    return id;
  };

  test('a confirmed creation reads the exact registration in the exact project scope', async () => {
    injectAppStatus('checkout', FOUND_CHECKOUT);
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await driveToConfirm(user);
    await user.click(screen.getByRole('button', { name: 'Register application' }));
    // The one success, said whole: the exact derived name, the target, the project.
    expect(
      await screen.findByText('Registered checkout on target prod-eu in AppProject checkout-dev.'),
    ).toBeDefined();
    // The exact readback: the section's own drill-in opened on the derived name, and
    // its scoped query named the exact registration in the reviewed AppProject.
    await until('the exact readback rode the wire', () => count('app_status') === 1);
    expect(calls.find((entry) => entry.cmd === 'app_status')?.args).toMatchObject({
      target: 'prod-eu',
      registration: 'checkout',
      project: 'checkout-dev',
    });
    // The wizard is gone; the drill-in shows the injected facts and, the registration
    // being outside `apps`, its read-only state — never a write section.
    expect(screen.queryByRole('dialog', { name: 'Add application to prod-eu' })).toBeNull();
    expect(await screen.findByText(/Read-only: this registration is outside/)).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Remove application' })).toBeNull();
    // No second create: one dispatch, and the spent plan is gone.
    expect(count('op_execute')).toBe(1);
    await settleIpc();
    const refused = await api.opExecute(executedPlanId(), new Channel()).catch((e: unknown) => e);
    expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
  });

  test('a coverage notice stands first; only its acknowledgement drills into the exact registration', async () => {
    injectNoticeOutcome();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await driveToConfirm(user);
    await user.click(screen.getByRole('button', { name: 'Register application' }));
    // The receipt, not the toast and not the drill-in: the write succeeded, but the
    // advisory stands FIRST — no success line, no exact read anywhere, the overlay
    // not closed, and the receipt's own remedy is the whole remedy.
    expect(await screen.findByText(/git\.example\/settings\/tokens\/new/)).toBeDefined();
    expect(screen.queryByText(/Registered checkout on target prod-eu/)).toBeNull();
    expect(count('app_status')).toBe(0);
    // The acknowledgement is the drill-in's moment: the toast says the whole created
    // fact, and the exact registration reads in the exact reviewed AppProject's scope.
    await user.click(screen.getByRole('button', { name: 'Done' }));
    // The acknowledgement's toast: the created fact — and the notice rides it as what
    // it is (no coverage claim) — while the exact readback opens beside it.
    expect(
      await screen.findByText(
        'Registered checkout on target prod-eu in AppProject checkout-dev. No credential covering git.example/acme/checkout was found — the registration carries no confirmed coverage.',
      ),
    ).toBeDefined();
    await until('the exact readback rode the wire', () => count('app_status') === 1);
    expect(calls.find((entry) => entry.cmd === 'app_status')?.args).toMatchObject({
      target: 'prod-eu',
      registration: 'checkout',
      project: 'checkout-dev',
    });
    expect(screen.queryByRole('dialog', { name: 'Add application to prod-eu' })).toBeNull();
    // No second create: one dispatch, and the spent plan is gone.
    expect(count('op_execute')).toBe(1);
    await settleIpc();
    const refused = await api.opExecute(executedPlanId(), new Channel()).catch((e: unknown) => e);
    expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
  });

  /** The injected LOCAL checkout answer (WI-1163's journey): Git facts for
   *  `checkout` beside a manifest declaring `[dev, prod]` in namespace `web` —
   *  the real wire shape at the invoke boundary, the production inspect untouched. */
  const LOCAL_CHECKOUT = {
    git: {
      suggestion: {
        repoUrl: 'https://git.example/acme/checkout',
        name: 'checkout',
        revision: 'main',
        detachedHead: false,
        relativePath: '/',
      },
    },
    manifest: { read: { kind: 'facts', namespace: 'web', environments: ['dev', 'prod'] } },
  };

  /** Answers every `add_source_inspect` for the named folder with `answer`. */
  function injectAddSource(path: string, answer: unknown): void {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'add_source_inspect' && (args as { path?: string } | null)?.path === path) {
        calls.push({
          cmd,
          args:
            typeof args === 'object' && args !== null ? (args as Record<string, unknown>) : null,
        });
        return Promise.resolve(answer);
      }
      return invoke(cmd, args, options);
    };
  }

  /** The LOCAL journey to its confirm button: checkout from the injected folder,
   *  dev picked explicitly (never a silent base), AppProject `team.checkout` typed
   *  on the Custom card — the derived registration `checkout-dev` in a DIFFERENT
   *  project than the suffix suggests, shown before anything confirms. */
  async function driveLocalToConfirm(user: ReturnType<typeof userEvent.setup>): Promise<void> {
    await user.click(screen.getByRole('button', { name: 'Add application' }));
    const dialog = await screen.findByRole('dialog', { name: 'Add application to prod-eu' });
    await user.click(within(dialog).getByRole('radio', { name: /Local checkout/ }));
    await user.type(within(dialog).getByLabelText('Checkout directory'), '/repo/checkout');
    await user.tab();
    // The local read's facts land: the suggested name, the declared envs.
    await within(dialog).findByText(/The manifest was read: namespace web/);
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    // The Registration step: the git-suggested name stands; dev is an EXPLICIT pick.
    expect((within(dialog).getByLabelText('Application name') as HTMLInputElement).value).toBe(
      'checkout',
    );
    await user.click(within(dialog).getByRole('radio', { name: 'dev' }));
    // The hints rode the real wire and never blocked: the picker names the demo
    // cluster's namespaces beside the editable field (the manifest's `web` stays).
    expect(
      within(dialog).getByLabelText(
        'Existing namespaces on target prod-eu (3) — pick one, or type a new one in the field',
      ),
    ).toBeDefined();
    expect((within(dialog).getByLabelText('Destination namespace') as HTMLInputElement).value).toBe(
      'web',
    );
    await user.click(within(dialog).getByRole('radio', { name: 'Custom' }));
    await user.type(within(dialog).getByLabelText('Custom AppProject'), 'team.checkout');
    await user.click(within(dialog).getByRole('button', { name: 'Review' }));
    await until('the prepare rode the wire', () => count('op_start_app_add_prepare') === 1);
    await screen.findByRole('dialog', { name: "Register Argo CD Application 'checkout-dev'" });
    // The review alone never wrote: still exactly one prepare, zero executes.
    expect(count('op_execute')).toBe(0);
  }

  test('the acknowledged advisory then the exact read: checkout-dev in team.checkout (local journey)', async () => {
    injectAddSource('/repo/checkout', LOCAL_CHECKOUT);
    injectNoticeOutcome();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await driveLocalToConfirm(user);
    await user.click(screen.getByRole('button', { name: 'Register application' }));
    // The advisory stands FIRST: the receipt, not the toast, not the drill-in.
    expect(await screen.findByText(/git\.example\/settings\/tokens\/new/)).toBeDefined();
    expect(screen.queryByText(/Registered checkout-dev on target prod-eu/)).toBeNull();
    expect(count('app_status')).toBe(0);
    // The acknowledgement is the drill-in's moment: the whole created fact in the
    // toast, and the EXACT derived registration reads in the EXACT reviewed
    // AppProject's scope — `checkout-dev` in `team.checkout`, never a sibling.
    await user.click(screen.getByRole('button', { name: 'Done' }));
    expect(
      await screen.findByText(
        'Registered checkout-dev on target prod-eu in AppProject team.checkout. No credential covering git.example/acme/checkout was found — the registration carries no confirmed coverage.',
      ),
    ).toBeDefined();
    await until('the exact readback rode the wire', () => count('app_status') === 1);
    expect(calls.find((entry) => entry.cmd === 'app_status')?.args).toMatchObject({
      target: 'prod-eu',
      registration: 'checkout-dev',
      project: 'team.checkout',
    });
    expect(screen.queryByRole('dialog', { name: 'Add application to prod-eu' })).toBeNull();
    // No second create: one dispatch, and the spent plan is gone.
    expect(count('op_execute')).toBe(1);
    await settleIpc();
    const refused = await api.opExecute(executedPlanId(), new Channel()).catch((e: unknown) => e);
    expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
  });

  test('a late write reads the exact registration and answers missing — said, never retried', async () => {
    injectUnknownOutcome();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await driveToConfirm(user);
    await user.click(screen.getByRole('button', { name: 'Register application' }));
    // The lost response is the typed verdict, never a success.
    expect(await screen.findByText(/outcome is unknown/)).toBeDefined();
    expect(screen.queryByText(/Registered checkout/)).toBeNull();
    // The acknowledged way on: the exact registration reads in the exact scope.
    await user.click(screen.getByRole('button', { name: 'Check Applications' }));
    await until('the exact readback rode the wire', () => count('app_status') === 1);
    expect(calls.find((entry) => entry.cmd === 'app_status')?.args).toMatchObject({
      target: 'prod-eu',
      registration: 'checkout',
      project: 'checkout-dev',
    });
    // Missing is ITS OWN answer — a reached no-match that infers nothing about the
    // create and offers no retry.
    expect(await screen.findByText(/Nothing answers for “checkout”/)).toBeDefined();
    expect(
      await screen.findByText(/may have been removed or renamed, or it is not a registration/),
    ).toBeDefined();
    expect(count('op_execute')).toBe(1);
    await settleIpc();
    const refused = await api.opExecute(executedPlanId(), new Channel()).catch((e: unknown) => e);
    expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
  });

  test('a denied (403) read is its own failed state — the read refused, nothing implied', async () => {
    injectUnknownOutcome();
    injectAppStatus('checkout', DENIED_CHECKOUT);
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await driveToConfirm(user);
    await user.click(screen.getByRole('button', { name: 'Register application' }));
    await screen.findByText(/outcome is unknown/);
    await user.click(screen.getByRole('button', { name: 'Check Applications' }));
    await until('the exact readback rode the wire', () => count('app_status') === 1);
    expect(calls.find((entry) => entry.cmd === 'app_status')?.args).toMatchObject({
      target: 'prod-eu',
      registration: 'checkout',
      project: 'checkout-dev',
    });
    // The 403 is the FAILED read state, in the read's own words: the exact
    // registration's GET was refused — denied/not allowed — and it is NOT the 401
    // credentials heading, NOT the missing answer, and no verdict about the create.
    expect(await screen.findByText('Couldn’t read prod-eu')).toBeDefined();
    expect(await screen.findByText(/Error from server \(Forbidden\)/)).toBeDefined();
    expect(
      await screen.findByText(
        /cannot get resource "applications.argoproj.io" in the namespace "argocd"/,
      ),
    ).toBeDefined();
    expect(screen.queryByText(/refused this computer/)).toBeNull();
    expect(screen.queryByText(/Nothing answers for “checkout”/)).toBeNull();
    // The refused read asks for no second create: one dispatch, nothing retried.
    expect(count('op_execute')).toBe(1);
  });

  test('a lock before Check takes the verdict and never opens the name; an unlock brings the list back', async () => {
    injectUnknownOutcome();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await driveToConfirm(user);
    await user.click(screen.getByRole('button', { name: 'Register application' }));
    await screen.findByText(/outcome is unknown/);
    // The lock before Check: the overlay — verdict included — goes with its scope.
    await act(async () => {
      await api.lockNow();
    });
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    expect(screen.queryByRole('button', { name: 'Check Applications' })).toBeNull();
    await act(async () => {
      await api.unlock();
    });
    await screen.findByRole('button', { name: 'Open prod-eu' });
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    // The section is the LIST again — no drill-in opened, no exact read ever rode.
    expect(await screen.findByRole('table', { name: 'Applications' })).toBeDefined();
    expect(count('app_status')).toBe(0);
    expect(screen.queryByText(/Nothing answers for “checkout”/)).toBeNull();
  });

  test('a target change before Check opens nothing anywhere; Check stays bound to its own target', async () => {
    injectUnknownOutcome();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    await driveToConfirm(user);
    await user.click(screen.getByRole('button', { name: 'Register application' }));
    await screen.findByText(/outcome is unknown/);
    // Another target while the verdict stands: through the Targets dispatch, its view
    // opens, and the verdict's read follows nowhere — no exact read on staging, none on
    // prod-eu either.
    await user.click(screen.getByRole('button', { name: /^Targets/ }));
    await user.click(await screen.findByRole('button', { name: 'Open staging' }));
    await screen.findByRole('heading', { level: 1, name: 'Overview' });
    await settleIpc();
    expect(count('app_status')).toBe(0);
    // Back on prod-eu the acknowledged check is still this target's own: the readback
    // names prod-eu, the derived name and the reviewed project — never staging.
    await user.click(screen.getByRole('tab', { name: 'prod-eu' }));
    await user.click(screen.getByRole('button', { name: 'Check Applications' }));
    await until('the exact readback rode the wire', () => count('app_status') === 1);
    expect(calls.find((entry) => entry.cmd === 'app_status')?.args).toMatchObject({
      target: 'prod-eu',
      registration: 'checkout',
      project: 'checkout-dev',
    });
    expect(await screen.findByText(/Nothing answers for “checkout”/)).toBeDefined();
  });
});
