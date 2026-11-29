// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's component facts (WI-1082): the remote path reviews
// exactly the edited arguments; Enter, Back and Cancel never review; a late checkout
// read lands nowhere after an edit or a source switch; a manual value stands against
// facts, an observed one is said to be observed; and the wizard invents no capability —
// no picker, no credential, no validation badge, no scaffold invitation.
import { afterEach, describe, expect, mock, test } from 'bun:test';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { StrictMode } from 'react';
import { AddAppWizard } from './AddAppWizard';
import type { CheckoutFacts, CheckoutRead, SourceInspect } from './model';

const FACTS_A = {
  repoUrl: 'https://git.example.com/acme/a.git',
  name: 'a-app',
  revision: 'develop',
  detachedHead: false,
  relativePath: 'svc/a',
} satisfies CheckoutFacts;

const FACTS_B = {
  repoUrl: 'https://git.example.com/acme/b.git',
  name: 'b-app',
  revision: 'v2',
  detachedHead: false,
  relativePath: 'svc/b',
} satisfies CheckoutFacts;

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
}

const deferred = <T,>(): Deferred<T> => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((given) => {
    resolve = given;
  });
  return { promise, resolve };
};

/** A port whose reads wait for the test: one deferred per asked path, and the asks kept. */
function portWithDeferredReads(): {
  readonly inspect: SourceInspect;
  readonly read: (path: string) => Deferred<CheckoutRead>;
  readonly asked: string[];
} {
  const reads = new Map<string, Deferred<CheckoutRead>>();
  const asked: string[] = [];
  const inspect: SourceInspect = (path) => {
    asked.push(path);
    const read = deferred<CheckoutRead>();
    reads.set(path, read);
    return read.promise;
  };
  return { inspect, read: (path) => reads.get(path) as Deferred<CheckoutRead>, asked };
}

const port = (answer: CheckoutRead) =>
  mock((_asked: string): Promise<CheckoutRead> => Promise.resolve(answer));

function renderWizard(inspect: SourceInspect) {
  const onReview = mock();
  const onClose = mock();
  render(
    <AddAppWizard target="fixture-prod" inspect={inspect} onReview={onReview} onClose={onClose} />,
  );
  return { user: userEvent.setup(), onReview, onClose, inspect };
}

const field = (label: string) => screen.getByLabelText(label) as HTMLInputElement;
/** The current step's label, without the stepper's number mark. */
const currentStep = () =>
  (document.querySelector('[aria-current="step"]')?.textContent ?? '').replace(/^\d+/, '');

afterEach(() => {
  cleanup();
});

describe('the remote path', () => {
  test('Review asks once, with exactly the edited arguments; corrections review corrected', async () => {
    const { user, onReview } = renderWizard(port({ kind: 'unavailable', why: 'no-git' }));
    expect(screen.getByRole('dialog', { name: 'Add application to fixture-prod' })).toBeDefined();
    expect(screen.queryByText('Add application')).toBeNull();
    await user.type(field('Repository URL'), ' https://git.example.com/acme/app.git ');
    await user.type(field('Revision'), 'main');
    // The remote path never asks the port, and is never said to be validated locally.
    expect(screen.queryByText(/validated/i)).toBeNull();
    expect(screen.queryByText(/From the checkout/)).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.type(field('Application name'), 'acme-app');
    await user.type(field('Destination namespace'), 'apprafter');
    await user.type(field('Environment'), 'staging');
    await user.click(screen.getByRole('radio', { name: 'platform' }));
    await user.click(screen.getByRole('radio', { name: 'confirmed' }));
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview.mock.calls[0]?.[0]).toEqual({
      repoUrl: 'https://git.example.com/acme/app.git',
      revision: 'main',
      sourcePath: '',
      logicalName: 'acme-app',
      namespace: 'apprafter',
      env: 'staging',
      project: 'platform',
      gate: 'confirmed',
    });
    // Back, change the source, review again: the corrected arguments, nothing stale.
    await user.click(screen.getByRole('button', { name: 'Back' }));
    await user.clear(field('Revision'));
    await user.type(field('Revision'), 'v2');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview).toHaveBeenCalledTimes(2);
    expect(onReview.mock.calls[1]?.[0]).toEqual({
      repoUrl: 'https://git.example.com/acme/app.git',
      revision: 'v2',
      sourcePath: '',
      logicalName: 'acme-app',
      namespace: 'apprafter',
      env: 'staging',
      project: 'platform',
      gate: 'confirmed',
    });
  });

  test('the wizard stays after Review; no success of its own is claimed', async () => {
    const { user, onReview } = renderWizard(port({ kind: 'unavailable', why: 'no-git' }));
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.type(field('Revision'), 'main');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.type(field('Application name'), 'acme-app');
    await user.type(field('Destination namespace'), 'apprafter');
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    // The owner mounts the real review path; the wizard claims nothing itself.
    expect(screen.getByRole('dialog', { name: 'Add application to fixture-prod' })).toBeDefined();
    expect(screen.queryByRole('button', { name: /registered|done|success/i })).toBeNull();
  });

  test('Enter and Back and Cancel never review; Review is the one ask', async () => {
    const { user, onReview, onClose } = renderWizard(port({ kind: 'unavailable', why: 'no-git' }));
    // Enter on an incomplete source goes nowhere.
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.type(field('Revision'), '{Enter}');
    expect(currentStep()).toBe('Source');
    expect(onReview).not.toHaveBeenCalled();
    // A complete source: Enter goes to the next step, still without asking.
    await user.clear(field('Revision'));
    await user.type(field('Revision'), 'main');
    await user.type(field('Revision'), '{Enter}');
    expect(currentStep()).toBe('Registration');
    expect(onReview).not.toHaveBeenCalled();
    // Back does not apply anything either.
    await user.click(screen.getByRole('button', { name: 'Back' }));
    expect(currentStep()).toBe('Source');
    expect(onReview).not.toHaveBeenCalled();
    // …and the fields came back as they were left.
    expect(field('Repository URL').value).toBe('https://git.example.com/acme/app.git');
    expect(field('Revision').value).toBe('main');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.click(screen.getByRole('button', { name: 'Close' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onReview).not.toHaveBeenCalled();
  });

  test('the wizard invents no capability: no picker, no credential, no recent projects', () => {
    renderWizard(port({ kind: 'unavailable', why: 'no-git' }));
    expect(screen.queryByRole('button', { name: /browse|pick|folder|recent/i })).toBeNull();
    expect(screen.queryByText(/credential|recent project/i)).toBeNull();
  });
});

describe('the local branch', () => {
  test('a stale read lands nowhere after an edit; the newer read stands', async () => {
    const { inspect, read } = portWithDeferredReads();
    const { user } = renderWizard(inspect);
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    const checkout = field('Checkout directory');
    await user.type(checkout, '/repo/a');
    await user.tab(); // leaving the field asks the port
    expect(read('/repo/a')).toBeDefined();
    await user.clear(checkout);
    await user.type(checkout, '/repo/b');
    await user.tab();
    expect(read('/repo/b')).toBeDefined();
    // The newer read answers first, and fills the fields it had…
    await act(async () => {
      read('/repo/b').resolve({ kind: 'facts', facts: FACTS_B });
    });
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_B.repoUrl));
    expect(field('Revision').value).toBe(FACTS_B.revision);
    expect(field('Source directory').value).toBe(FACTS_B.relativePath);
    // …and the stale answer of the abandoned path cannot overwrite them.
    await act(async () => {
      read('/repo/a').resolve({ kind: 'facts', facts: FACTS_A });
    });
    expect(field('Repository URL').value).toBe(FACTS_B.repoUrl);
    expect(field('Revision').value).toBe(FACTS_B.revision);
    expect(field('Source directory').value).toBe(FACTS_B.relativePath);
    expect(screen.getAllByText('From the checkout (git).').length).toBeGreaterThanOrEqual(2);
  });

  test('a read of a switched-away source cannot overwrite the fields', async () => {
    const { inspect, read, asked } = portWithDeferredReads();
    const { user } = renderWizard(inspect);
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Checkout directory'), '/repo/a');
    await user.tab();
    expect(read('/repo/a')).toBeDefined();
    // The source kind changes while the read is in flight.
    await user.click(screen.getByRole('radio', { name: /Remote repository/ }));
    await act(async () => {
      read('/repo/a').resolve({ kind: 'facts', facts: FACTS_A });
    });
    expect(field('Repository URL').value).toBe('');
    expect(field('Revision').value).toBe('');
    expect(screen.queryByText(/From the checkout/)).toBeNull();
    // And no read was asked after the switch: remote never dials the port.
    expect(asked).toEqual(['/repo/a']);
  });

  test('facts prefill only untouched fields; a manual value stands; a newer read corrects observed', async () => {
    const { inspect, read } = portWithDeferredReads();
    const { user } = renderWizard(inspect);
    // The URL is typed by hand first: no fact may take it.
    await user.type(field('Repository URL'), 'https://manual.example.com/acme/mine.git');
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Checkout directory'), '/repo/a');
    await user.tab();
    await act(async () => {
      read('/repo/a').resolve({ kind: 'facts', facts: FACTS_A });
    });
    await waitFor(() => expect(field('Revision').value).toBe(FACTS_A.revision));
    expect(field('Repository URL').value).toBe('https://manual.example.com/acme/mine.git');
    expect(field('Source directory').value).toBe(FACTS_A.relativePath);
    expect(screen.getAllByText('From the checkout (git).').length).toBe(2); // revision, source path
    expect(screen.getByText('The repository Argo CD clones.')).toBeDefined();
    // A second, different checkout corrects the observed fields, not the manual one.
    await user.clear(field('Checkout directory'));
    await user.type(field('Checkout directory'), '/repo/b');
    await user.tab();
    await act(async () => {
      read('/repo/b').resolve({ kind: 'facts', facts: FACTS_B });
    });
    await waitFor(() => expect(field('Revision').value).toBe(FACTS_B.revision));
    expect(field('Repository URL').value).toBe('https://manual.example.com/acme/mine.git');
    expect(field('Source directory').value).toBe(FACTS_B.relativePath);
  });

  test('a detached HEAD is said, not guessed: no revision arrives, the field waits for the operator', async () => {
    const { inspect, read } = portWithDeferredReads();
    const { user } = renderWizard(inspect);
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Checkout directory'), '/repo/detached');
    await user.tab();
    await act(async () => {
      read('/repo/detached').resolve({
        kind: 'facts',
        facts: { ...FACTS_A, revision: null, detachedHead: true },
      });
    });
    await waitFor(() =>
      expect(screen.getByText(/HEAD is detached/).textContent).toContain('enter it by hand'),
    );
    expect(field('Revision').value).toBe('');
    // The observed fact that exists still prefills.
    expect(field('Repository URL').value).toBe(FACTS_A.repoUrl);
  });

  test('a read that could not run says so, offers the hand entry and a real Try again — never a scaffold', async () => {
    const inspect = port({ kind: 'unavailable', why: 'no-git' });
    const { user } = renderWizard(inspect);
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Checkout directory'), '/repo/a');
    await user.tab();
    await waitFor(() => expect(screen.getByText(/git is not available/)).toBeDefined());
    expect(screen.getByText(/Enter the source fields by hand\./)).toBeDefined();
    expect(screen.queryByText(/scaffold|generate/i)).toBeNull();
    // Try again asks the same path again — a real read, not a pretended one.
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(inspect.mock.calls.length).toBe(2);
    expect(inspect.mock.calls[1]?.[0]).toBe('/repo/a');
  });

  test('two folders: a checkout with no origin and a detached head leaves nothing of the first one behind', async () => {
    const { inspect, read } = portWithDeferredReads();
    const { user } = renderWizard(inspect);
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Checkout directory'), '/repo/a');
    await user.tab();
    await act(async () => {
      read('/repo/a').resolve({ kind: 'facts', facts: FACTS_A });
    });
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_A.repoUrl));
    expect(field('Revision').value).toBe(FACTS_A.revision);
    // The second checkout answers with no origin and a detached HEAD.
    await user.clear(field('Checkout directory'));
    await user.type(field('Checkout directory'), '/repo/b');
    await user.tab();
    await act(async () => {
      read('/repo/b').resolve({
        kind: 'facts',
        facts: {
          repoUrl: null,
          name: null,
          revision: null,
          detachedHead: true,
          relativePath: null,
        },
      });
    });
    await waitFor(() => expect(screen.getByText(/HEAD is detached/)).toBeDefined());
    // A's observed URL and revision are gone — blanks, not defaults for B.
    expect(field('Repository URL').value).toBe('');
    expect(field('Revision').value).toBe('');
    expect(field('Source directory').value).toBe('');
    expect(screen.queryByText(/From the checkout/)).toBeNull();
    // And the manual fallback stands: typing the fields lets the step go on.
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    expect(next.disabled).toBe(true);
    await user.type(field('Repository URL'), 'https://manual.example.com/acme/mine.git');
    await user.type(field('Revision'), 'main');
    expect(next.disabled).toBe(false);
  });

  test('a port that rejects ends the read as unavailable — no stuck spinner, no raw error', async () => {
    const inspect = mock((_asked: string) => Promise.reject(new Error('disk blew up')));
    const { user } = renderWizard(inspect);
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Checkout directory'), '/repo/boom');
    await user.tab();
    await waitFor(() => expect(screen.getByText(/could not be read/)).toBeDefined());
    expect(screen.queryByText(/disk blew up/)).toBeNull();
    expect(screen.queryByText(/Reading \/repo\/boom/)).toBeNull();
    // The hand-entry fallback works after the failure.
    expect(screen.getByText(/Enter the source fields by hand\./)).toBeDefined();
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.type(field('Revision'), 'main');
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    expect(next.disabled).toBe(false);
  });

  test('Enter never bypasses a chosen folder: it starts the read, waits, then goes on', async () => {
    const { inspect, read } = portWithDeferredReads();
    const { user } = renderWizard(inspect);
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.type(field('Revision'), 'main');
    await user.type(field('Checkout directory'), '/repo/a');
    // Enter with an unread folder starts the read; the step does not move.
    await user.type(field('Checkout directory'), '{Enter}');
    expect(read('/repo/a')).toBeDefined();
    expect(screen.getByText('Reading /repo/a…')).toBeDefined();
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    expect(next.disabled).toBe(true);
    // The answer lands, the button waits no more, and only then does Enter go on.
    await act(async () => {
      read('/repo/a').resolve({ kind: 'facts', facts: FACTS_A });
    });
    await waitFor(() => expect(next.disabled).toBe(false));
    await user.type(field('Revision'), '{Enter}');
    expect(currentStep()).toBe('Registration');
  });

  test('under StrictMode the double setup keeps the read alive and landing', async () => {
    const { inspect, read } = portWithDeferredReads();
    const onReview = mock();
    const onClose = mock();
    render(
      <StrictMode>
        <AddAppWizard
          target="fixture-prod"
          inspect={inspect}
          onReview={onReview}
          onClose={onClose}
        />
      </StrictMode>,
    );
    const user = userEvent.setup();
    await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
    await user.type(field('Checkout directory'), '/repo/a');
    await user.tab(); // the keyboard path: leaving the field asks the port
    expect(read('/repo/a')).toBeDefined();
    await act(async () => {
      read('/repo/a').resolve({ kind: 'facts', facts: FACTS_A });
    });
    // The answer of the surviving mount lands on the observed fields.
    await waitFor(() => expect(field('Source directory').value).toBe(FACTS_A.relativePath));
    expect(field('Revision').value).toBe(FACTS_A.revision);
    expect(screen.getAllByText('From the checkout (git).').length).toBeGreaterThanOrEqual(2);
  });
});
