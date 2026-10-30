// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// What a target tab shows instead of its content: the eight access states of a generated
// ClusterReach, and a separate panel for a rejected read (a UiError that is never dressed
// up as a reach). Pure presentation: the host supplies every callback, the clock comes in
// as a prop, and no query, transport or OS code lives here. Reached shows nothing.
import type { ReactNode } from 'react';
import { Button } from '../../components/Button';
import {
  InfoIcon,
  LockSimpleIcon,
  PlugIcon,
  WarningCircleIcon,
  WrenchIcon,
} from '../../components/icons';
import { StatePanel } from '../../components/StatePanel';
import type { ClusterReach } from '../../ipc/generated/ClusterReach';
import type { NoClusterWhy } from '../../ipc/generated/NoClusterWhy';
import type { UiError } from '../../ipc/generated/UiError';
import { relativeAge } from '../../state/ages';

export interface AccessActions {
  readonly retry: () => void;
  readonly doctor: () => void;
  readonly openTarget: () => void;
  readonly toolchain: () => void;
  /** Shows the Security page; without it the store-refused panel offers no Security button. */
  readonly security?: () => void;
}

export interface AccessStateProps {
  readonly target: string;
  readonly reach: ClusterReach;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  /** The clock this panel ages against — the screen's, never an ambient one. */
  readonly now: number;
  readonly actions: AccessActions;
}

/** A rejected primary read (the read itself failed, not the cluster): all fields but the reach. */
export interface ReadErrorStateProps {
  readonly target: string;
  readonly error: UiError;
  readonly lastContact: number | null;
  readonly now: number;
  readonly actions: AccessActions;
}

/**
 * The fence sample's own code. Display only: whether a build emits this code is the
 * backend's decision — here a rejection carrying it is merely shown, not enforced.
 */
const OUTSIDE_SANDBOX_CODE = 'apprafter::desktop::outside_sandbox';

/** The structured detail some carries, else its message; a payload is never parsed or stringified. */
function detailOf(error: UiError): string {
  const detail = error.fields.detail;
  return typeof detail === 'string' && detail.length > 0 ? detail : error.message;
}

/** The receipt line: the previous successful contact, or 'never' — absent is not 0. */
function lastSeen(lastContact: number | null, now: number): string {
  return `last seen ${lastContact === null ? 'never' : relativeAge(lastContact, now)}`;
}

function retryDoctor(actions: AccessActions): ReactNode {
  return (
    <>
      <Button variant="primary" onClick={actions.retry}>
        Retry
      </Button>
      <Button onClick={actions.doctor}>Run doctor</Button>
    </>
  );
}

/** The two whys stay apart: nothing recorded is not "never was", and no cache is not no server. */
function noClusterWhyText(why: NoClusterWhy): string {
  switch (why) {
    case 'not_provisioned':
      return 'No server is provisioned for this target.';
    case 'not_cached':
      return 'No kubeconfig is cached for this target on this computer.';
    default: {
      // Exhaustive over the generated union: an unknown why fails to compile instead of
      // quietly reading as one of the known ones.
      const rest: never = why;
      return rest;
    }
  }
}

export function AccessState({
  target,
  reach,
  lastContact,
  now,
  actions,
}: AccessStateProps): ReactNode {
  switch (reach.status) {
    case 'reached':
      return null;
    case 'unreachable':
      return (
        <StatePanel
          icon={PlugIcon}
          tone="err"
          title={`Can’t reach ${target}`}
          text="The cluster’s API did not answer: the server may be off, or its address may have changed."
          meta={`${detailOf(reach.error)} · ${lastSeen(lastContact, now)}`}
          actions={retryDoctor(actions)}
        />
      );
    case 'unauthorized':
      return (
        <StatePanel
          icon={LockSimpleIcon}
          tone="err"
          title={`${target} refused this computer’s credentials`}
          text="The cached kubeconfig may be out of date."
          meta={`${detailOf(reach.error)} · ${lastSeen(lastContact, now)}`}
          actions={retryDoctor(actions)}
        />
      );
    case 'not_bootstrapped':
      return (
        <StatePanel
          icon={WarningCircleIcon}
          tone="warn"
          title="Bootstrap is not finished"
          text="The cluster answers, but it serves no Platform Stack yet: bootstrap has not finished."
          actions={retryDoctor(actions)}
        />
      );
    case 'no_cluster':
      return (
        <StatePanel
          icon={InfoIcon}
          tone="neutral"
          title="No cluster yet"
          text={noClusterWhyText(reach.why)}
          actions={<Button onClick={actions.openTarget}>Open the target</Button>}
        />
      );
    case 'store_refused':
      return (
        <StatePanel
          icon={LockSimpleIcon}
          tone="warn"
          title="AppRafter can’t use this target store’s secrets"
          text={reach.error.message}
          actions={
            <>
              {actions.security !== undefined && (
                <Button onClick={actions.security}>Open Security</Button>
              )}
              <Button onClick={actions.doctor}>Run doctor</Button>
            </>
          }
        />
      );
    case 'tool_missing':
      // Core marks kubectl missing both when it is absent and when what is on PATH is not
      // a runnable shim: the title claims neither more than the other.
      return (
        <StatePanel
          icon={WrenchIcon}
          tone="warn"
          title="kubectl is unavailable"
          text={reach.error.message}
          actions={<Button onClick={actions.toolchain}>Show the toolchain</Button>}
        />
      );
    case 'failed':
      return (
        <StatePanel
          icon={WarningCircleIcon}
          tone="err"
          title={`Couldn’t read ${target}`}
          text={reach.error.message}
          meta={lastSeen(lastContact, now)}
          actions={retryDoctor(actions)}
        />
      );
    default: {
      // Exhaustive over the generated union: a new variant fails to compile, never quietly
      // renders as a healthy panel.
      const rest: never = reach;
      return rest;
    }
  }
}

export function ReadErrorState({
  target,
  error,
  lastContact,
  now,
  actions,
}: ReadErrorStateProps): ReactNode {
  if (error.code === OUTSIDE_SANDBOX_CODE) {
    // The fence row: what happened and nothing else — no action pretends to leave the build's
    // fence from inside it, and no receipt is claimed.
    return (
      <StatePanel
        icon={InfoIcon}
        tone="neutral"
        title="Live reads are off in this build"
        text={error.message}
      />
    );
  }
  return (
    <StatePanel
      icon={WarningCircleIcon}
      tone="err"
      title={`Couldn’t read ${target}`}
      text={error.message}
      meta={lastSeen(lastContact, now)}
      actions={retryDoctor(actions)}
    />
  );
}
