// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The pure access panels over the generated H1 fixture pack: no hand-made reach or UiError
// fixtures here (the pack's own failed reach plays the generic rejection), and every callback
// is a spy — a press never makes a call of its own.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ClusterReach } from '../../ipc/generated/ClusterReach';
import { H1_ACCESS_FIXTURES } from '../../ipc/generated/fixtures/h1-access';
import { type AccessActions, AccessState, ReadErrorState } from './AccessState';

const pack = H1_ACCESS_FIXTURES;
// The clock a screen passes: fixed offsets from the pack's own receipt time, never wall time.
const NOW = pack.at + 90_000;
const CONTACT = pack.at - 90_000;

const actions = (): AccessActions => ({
  retry: mock(),
  doctor: mock(),
  openTarget: mock(),
  toolchain: mock(),
});
const withSecurity = (): AccessActions => ({ ...actions(), security: mock() });

/** A reach by catalog id: the pack's keys are closed, so a wrong id fails to compile. */
function reachOf(id: keyof typeof pack.reaches): ClusterReach {
  return pack.reaches[id];
}

function renderReach(reach: ClusterReach, acts: AccessActions, lastContact: number | null = null) {
  return render(
    <AccessState
      target={pack.target}
      reach={reach}
      lastContact={lastContact}
      now={NOW}
      actions={acts}
    />,
  );
}

describe('AccessState', () => {
  test('a reached cluster renders nothing', () => {
    const { container } = renderReach(reachOf('reached'), actions());
    expect(container.firstChild).toBeNull();
  });

  test('unreachable: the API did not answer, the detail and the never-seen, Retry and Run doctor', async () => {
    const acts = actions();
    const { container } = renderReach(reachOf('unreachable'), acts);
    expect(container.querySelector('.state-panel')?.getAttribute('data-tone')).toBe('err');
    expect(screen.getByRole('heading', { name: 'Can’t reach fixture-prod' })).toBeDefined();
    expect(
      screen.getByText(
        'The cluster’s API did not answer: the server may be off, or its address may have changed.',
      ),
    ).toBeDefined();
    expect(
      screen.getByText(
        'the cluster API request failed (unreachable): fixture: the cluster API request got no answer · last seen never',
      ),
    ).toBeDefined();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
    expect(acts.openTarget).not.toHaveBeenCalled();
  });

  test('unauthorized: refused credentials, the stale-kubeconfig hint, the known last seen, its actions', async () => {
    const acts = actions();
    renderReach(reachOf('unauthorized'), acts, CONTACT);
    expect(
      screen.getByRole('heading', { name: 'fixture-prod refused this computer’s credentials' }),
    ).toBeDefined();
    expect(screen.getByText('The cached kubeconfig may be out of date.')).toBeDefined();
    expect(
      screen.getByText(
        'the cluster API request failed (unauthorized): fixture: the cached credential no longer opens the cluster · last seen 3 min ago',
      ),
    ).toBeDefined();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
  });

  test('not bootstrapped: a warning with no last seen, Retry and Run doctor', async () => {
    const acts = actions();
    const { container } = renderReach(reachOf('not_bootstrapped'), acts, CONTACT);
    expect(container.querySelector('.state-panel')?.getAttribute('data-tone')).toBe('warn');
    expect(screen.getByRole('heading', { name: 'Bootstrap is not finished' })).toBeDefined();
    expect(
      screen.getByText(
        'The cluster answers, but it serves no Platform Stack yet: bootstrap has not finished.',
      ),
    ).toBeDefined();
    expect(container.querySelector('.state-meta')).toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
  });

  test('no cluster: the two whys stay apart, and Open the target calls back', async () => {
    const acts = actions();
    const provisioned = renderReach(reachOf('no_cluster_not_provisioned'), acts);
    expect(screen.getByRole('heading', { name: 'No cluster yet' })).toBeDefined();
    expect(screen.getByText('No server is provisioned for this target.')).toBeDefined();
    provisioned.unmount();

    renderReach(reachOf('no_cluster_not_cached'), acts);
    expect(
      screen.getByText('No kubeconfig is cached for this target on this computer.'),
    ).toBeDefined();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Open the target' }));
    expect(acts.openTarget).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Run doctor' })).toBeNull();
  });

  test('store refused: the core’s own sentence, Open Security and Run doctor', async () => {
    const acts = withSecurity();
    const { container } = renderReach(reachOf('store_refused'), acts);
    expect(container.querySelector('.state-panel')?.getAttribute('data-tone')).toBe('warn');
    expect(
      screen.getByRole('heading', { name: 'AppRafter can’t use this target store’s secrets' }),
    ).toBeDefined();
    expect(
      screen.getByText(
        'no age key at fixture-store/age.key; the cached secrets cannot be decrypted',
      ),
    ).toBeDefined();
    expect(container.querySelector('.state-meta')).toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Open Security' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.security).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
    expect(acts.retry).not.toHaveBeenCalled();
  });

  test('without a security callback the store-refused panel offers no Security button', () => {
    const acts = actions();
    renderReach(reachOf('store_refused'), acts);
    expect(screen.queryByRole('button', { name: 'Open Security' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Run doctor' })).toBeDefined();
  });

  test('tool missing: kubectl is unavailable (however core found it), the toolchain shows', async () => {
    const acts = actions();
    const { container } = renderReach(reachOf('tool_missing'), acts);
    expect(container.querySelector('.state-panel')?.getAttribute('data-tone')).toBe('warn');
    expect(screen.getByRole('heading', { name: 'kubectl is unavailable' })).toBeDefined();
    expect(
      screen.getByText(
        '`kubectl` is required by `cluster reads` (read the cluster) but is not on PATH',
      ),
    ).toBeDefined();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Show the toolchain' }));
    expect(acts.toolchain).toHaveBeenCalledTimes(1);
    expect(acts.retry).not.toHaveBeenCalled();
    expect(acts.doctor).not.toHaveBeenCalled();
  });

  test('failed: the core message with the last seen, Retry and Run doctor', async () => {
    const acts = actions();
    const { container } = renderReach(reachOf('failed'), acts, CONTACT);
    expect(container.querySelector('.state-panel')?.getAttribute('data-tone')).toBe('err');
    expect(screen.getByRole('heading', { name: 'Couldn’t read fixture-prod' })).toBeDefined();
    expect(
      screen.getByText(
        'the cluster API request failed (other): fixture: the cluster API request failed for another reason',
      ),
    ).toBeDefined();
    expect(screen.getByText('last seen 3 min ago')).toBeDefined();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
  });
});

describe('ReadErrorState', () => {
  test('the sandbox fence row shows its message with no actions and no meta, even with callbacks', () => {
    const acts = withSecurity();
    const { container } = render(
      <ReadErrorState
        target={pack.target}
        error={pack.fence}
        lastContact={CONTACT}
        now={NOW}
        actions={acts}
      />,
    );
    expect(screen.getByRole('heading', { name: 'Live reads are off in this build' })).toBeDefined();
    expect(
      screen.getByText(
        'This development build reads clusters only of a store inside APPRAFTER_SANDBOX.',
      ),
    ).toBeDefined();
    expect(container.querySelectorAll('button')).toHaveLength(0);
    expect(container.querySelector('.state-meta')).toBeNull();
  });

  test('another rejected read is the generic couldn’t-read panel, not a fabricated reach', async () => {
    const acts = actions();
    const failed = reachOf('failed');
    if (failed.status !== 'failed') throw new Error('the pack’s failed reach was expected');
    const { container } = render(
      <ReadErrorState
        target={pack.target}
        error={failed.error}
        lastContact={CONTACT}
        now={NOW}
        actions={acts}
      />,
    );
    expect(container.querySelector('.state-panel')?.getAttribute('data-tone')).toBe('err');
    expect(screen.getByRole('heading', { name: 'Couldn’t read fixture-prod' })).toBeDefined();
    expect(
      screen.getByText(
        'the cluster API request failed (other): fixture: the cluster API request failed for another reason',
      ),
    ).toBeDefined();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
  });
});

// The second critique: every row a user can read stays source-neutral — no code prefix, no
// command line with a flag, and no quiet green (only a reached cluster is not shown at all).
test('every owned row shows honest copy: no code prefix, no command flags, no quiet green', () => {
  for (const [name, reach] of Object.entries(pack.reaches)) {
    const { container, unmount } = renderReach(reach, withSecurity(), CONTACT);
    if (reach.status === 'reached') {
      expect(container.firstChild, name).toBeNull();
    } else {
      const panel = container.querySelector('.state-panel');
      expect(panel, name).not.toBeNull();
      expect(panel?.getAttribute('data-tone'), name).not.toBe('ok');
      const shown = container.textContent ?? '';
      expect(shown, name).not.toContain('apprafter ');
      expect(shown, name).not.toMatch(/`[^`]*--/);
    }
    unmount();
  }

  const { container: fenced } = render(
    <ReadErrorState
      target={pack.target}
      error={pack.fence}
      lastContact={CONTACT}
      now={NOW}
      actions={withSecurity()}
    />,
  );
  const fenceShown = fenced.textContent ?? '';
  expect(fenceShown).toContain('Live reads are off in this build');
  expect(fenceShown).not.toContain('apprafter ');
  expect(fenceShown).not.toMatch(/`[^`]*--/);
});
