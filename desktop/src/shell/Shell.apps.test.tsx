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
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { App } from '../App';
import { WINDOW_VISIBILITY } from '../ipc/generated/events';
import type { JsonValue } from '../ipc/generated/serde_json/JsonValue';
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
    const facts = await screen.findByRole('table', { name: 'Registration facts of api-prod' });
    // A fact unique to api-prod's own row: its repo, as the projection renders it.
    expect(within(facts).getByRole('cell', { name: 'ssh://git.example/acme/api' })).toBeDefined();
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
