// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Logs section's own panel tests (WI-1166, offline): the pod choice is offered two ways
// at once — the discovered names and a typed name — and the typed name works exactly when
// listing was denied or listed nothing; an explicit (even invalid) pod is carried verbatim
// and never silently falls back to "all"; the bundled read's roster arrives as a notice line
// in the store's own output; the empty stream's end and the Stop are the section's own.
// No IPC anywhere: the form is held the way the host holds it, and each ask is recorded.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import type { OpLine } from '../../ipc/operations';
import type { AppLogsAsk, AppLogsEnd, AppLogsForm, AppLogsState } from '../../state/appLogs';
import { AppLogsPanel, type AppLogsPanelWiring } from './AppLogsPanel';

/** One recorded ask: the follow flag, the explicit pod argument (the pods table's path),
 *  and the form the ask went with — the ask's whole identity. */
interface RecordedAsk {
  readonly follow: boolean;
  readonly pod: string | undefined;
  readonly form: AppLogsForm;
}

/** The one recorded ask, or a failure — indexed access stays honest in tests too. */
function firstAsk(asks: RecordedAsk[]): RecordedAsk {
  if (asks.length !== 1 || asks[0] === undefined) {
    throw new Error(`expected exactly one recorded ask, got ${asks.length}`);
  }
  return asks[0];
}

/** The wiring harness: the form is component state exactly as the host's hook owns it, and
 *  every ask is recorded with the form it carried. */
function Harness(props: {
  readonly pods: readonly string[];
  readonly workloadPick?: string | null;
  readonly state?: AppLogsState;
  readonly lines?: readonly OpLine[];
  readonly hasView?: boolean;
  readonly stopOpen?: boolean;
  readonly asks?: RecordedAsk[];
  readonly onStop?: () => void;
}): React.ReactNode {
  const { pods } = props;
  const recorded = props.asks ?? [];
  const [form, setForm] = useState<AppLogsForm>({ pod: null, tail: '', container: '' });
  const wiring: AppLogsPanelWiring = {
    state: props.state ?? { status: 'idle' },
    lines: props.lines ?? [],
    hasView: props.hasView ?? false,
    form,
    onForm: setForm,
    askOpen: true,
    stopOpen: props.stopOpen ?? false,
    onAsk: (follow, pod) => recorded.push({ follow, pod, form }),
    onStop: props.onStop ?? mock(),
  };
  return <AppLogsPanel {...wiring} pods={pods} workloadPick={props.workloadPick ?? null} />;
}

/** Type a pod name into the section's own typed field. */
async function typePod(name: string): Promise<void> {
  const user = userEvent.setup();
  await user.type(screen.getByLabelText('Pod name'), name);
}

const selectValue = (): string => (screen.getByLabelText('Pod') as HTMLSelectElement).value;

describe('AppLogsPanel — the typed pod choice (WI-1166)', () => {
  test('a known pod name is askable when the listing was denied or listed nothing', async () => {
    const asks: RecordedAsk[] = [];
    const user = userEvent.setup();
    render(<Harness pods={[]} workloadPick="web" asks={asks} />);
    // The typed field is there — the offer does not depend on a listing succeeding —
    // and the select collapses to its honest "all" placeholder.
    expect(screen.getByLabelText('Pod name')).toBeDefined();
    expect(selectValue()).toBe('');
    await typePod('web-7f9a1');
    // The choice is echoed in the select as its own option, never folded into "all".
    expect(selectValue()).toBe('web-7f9a1');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    const made = firstAsk(asks);
    expect(made.follow).toBe(false);
    expect(made.pod).toBeUndefined();
    expect(made.form.pod).toBe('web-7f9a1');
  });

  test('an explicit typed pod is carried verbatim, never fallen back to all', async () => {
    const asks: RecordedAsk[] = [];
    const user = userEvent.setup();
    render(<Harness pods={[]} asks={asks} />);
    await typePod('Not_A_Pod');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    // The ask carries exactly what was typed: the native name check owns the refusal,
    // and the panel does not quietly downgrade the ask to the whole bundle.
    expect(firstAsk(asks).form.pod).toBe('Not_A_Pod');
    expect(selectValue()).toBe('Not_A_Pod');
  });

  test('a once-listed pod stays the selection after a refresh drops it from the list', async () => {
    const asks: RecordedAsk[] = [];
    const user = userEvent.setup();
    const view = render(<Harness pods={['web-aaa', 'web-bbb']} asks={asks} />);
    await user.click(screen.getByRole('button', { name: 'Options' }));
    await user.selectOptions(screen.getByLabelText('Pod'), 'web-aaa');
    // The listing is lost (a refresh that denies or empties it); the choice stands.
    view.rerender(<Harness pods={[]} asks={asks} />);
    expect(selectValue()).toBe('web-aaa');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    expect(firstAsk(asks).form.pod).toBe('web-aaa');
  });

  test('a discovered pod is still chosen from the list or chip, and clearing the name asks all', async () => {
    const asks: RecordedAsk[] = [];
    const user = userEvent.setup();
    render(<Harness pods={['web-aaa', 'web-bbb']} workloadPick="web" asks={asks} />);
    await user.click(screen.getByRole('button', { name: 'Options' }));
    await user.selectOptions(screen.getByLabelText('Pod'), 'web-bbb');
    expect((screen.getByLabelText('Pod name') as HTMLInputElement).value).toBe('web-bbb');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    expect(firstAsk(asks).form.pod).toBe('web-bbb');
    // Clearing the typed name is the explicit way back to the whole bundle.
    await user.clear(screen.getByLabelText('Pod name'));
    expect(selectValue()).toBe('');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    if (asks.length !== 2 || asks[1] === undefined) {
      throw new Error(`expected two recorded asks, got ${asks.length}`);
    }
    expect(asks[1].form.pod).toBe(null);
  });
});

describe('AppLogsPanel — the run, its roster line, its end and its Stop', () => {
  test('the bundled read’s roster arrives as a notice line, said with its stream', () => {
    const lines: OpLine[] = [
      {
        kind: 'notice',
        text: 'Bundled log read: streaming 2 workloads in demo-prod-ns (web, api)',
      },
      { kind: 'stdout', text: 'web-7f9a1 web: hello' },
    ];
    render(<Harness pods={[]} lines={lines} hasView />);
    const roster = screen.getByText(
      'Bundled log read: streaming 2 workloads in demo-prod-ns (web, api)',
    );
    expect(roster.closest('li')?.getAttribute('data-stream')).toBe('notice');
    expect(
      screen.getByText('web-7f9a1 web: hello').closest('li')?.getAttribute('data-stream'),
    ).toBe('stdout');
  });

  test('a finished read that streamed nothing says its empty window, never a refusal', () => {
    const ask: AppLogsAsk = {
      workload: 'web',
      pod: null,
      container: null,
      tail: -1,
      follow: false,
    };
    const end: AppLogsEnd = {
      kind: 'finished',
      facts: {
        logs: 'ran',
        namespace: 'demo-prod-ns',
        workloads: ['web'],
        end: {
          end: 'exited',
          exit: 0,
          counts: { stdoutEvents: 0, stderrEvents: 0, stdoutBytes: 0, stderrBytes: 0 },
        },
      },
    };
    render(<Harness pods={[]} state={{ status: 'ended', ask, opId: 7, end }} />);
    expect(screen.getByText('The read finished with no output in this window.')).toBeDefined();
  });

  test('Stop is the running run’s own control and calls the host once', async () => {
    const onStop = mock();
    const ask: AppLogsAsk = {
      workload: null,
      pod: null,
      container: null,
      tail: -1,
      follow: true,
    };
    const user = userEvent.setup();
    render(
      <Harness pods={[]} state={{ status: 'running', ask, opId: 3 }} stopOpen onStop={onStop} />,
    );
    await user.click(screen.getByRole('button', { name: 'Stop' }));
    expect(onStop).toHaveBeenCalledTimes(1);
  });
});
