// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Targets view: every target in the local target store (target_list), each opening in its
// own tab; one whose config.yaml cannot be read gets a card saying why, and can be removed
// (WI-458: the same destructive plan as the Target screen's); a CLI default that names no target,
// or one that cannot be read, says so. Make default for the CLI runs the reversible use plan at
// once; the core refuses a target whose files cannot be read (WI-458 review #4), shown here.
// Under the title one line names the store and where its secrets are, with a link to the
// Security page (WI-476): the store's protection is the whole store's. A run's failure shown here
// when a lock comes is kept for after the unlock (WI-483, state/shownFailure.ts).
import { useCallback } from 'react';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { uiErrorOf } from '../../ipc/api';
import type { TargetListReport } from '../../ipc/generated/TargetListReport';
import type { TargetPulse } from '../../ipc/generated/TargetPulse';
import {
  SECURITY_LINK,
  SECURITY_LINK_NAME,
  storeIndicator,
  storeProblemOf,
} from '../../state/lockText';
import { usePlatform } from '../../state/platform';
import { useShownFailure } from '../../state/shownFailure';
import { useTargetList } from '../../state/targets';
import { useMakeDefault, useRemoveTarget } from '../target/actions';
import { AddTargetCard } from './AddTargetCard';
import { TargetCard } from './TargetCard';
import { UnreadableCard } from './UnreadableCard';

export interface TargetsPageProps {
  readonly onOpen: (name: string) => void;
  /** The targets with a tab: their cards switch to it. */
  readonly openTargets: ReadonlySet<string>;
  /** A target was removed here: a tab still open on it closes. */
  readonly onRemoved: (name: string) => void;
  /** Shows the Security page: the line's link (WI-476). */
  readonly onSecurity: () => void;
  /**
   * The standalone Validate manifest route (WI-1132): the header's one entry to the
   * Validate panel, so a developer with no configured cluster can validate a local
   * manifest — the panel needs no target, no workload pick, no reached cluster, and
   * reads about a folder only. Absent, the page advertises no validate anywhere.
   */
  readonly onValidateManifest?: () => void;
  /**
   * The standalone Scaffold route (WI-1135): the header's one entry to the Scaffold
   * panel, beside the Validate door — so a developer with no configured cluster and no
   * Applications can generate (or explicitly replace) a starter manifest from a plain
   * local folder. The panel needs no target, no reached cluster and no registration; it
   * reads and writes about a folder only, under its own review and confirm. Absent, the
   * page advertises no scaffold anywhere.
   */
  readonly onScaffoldProject?: () => void;
  /**
   * The notifier's pulse per target (WI-839), from the Shell's one query; absent while that
   * query has not answered in this session. Matched to each card by the target's name; no
   * pulse is ever asked for, subscribed or derived here.
   */
  readonly pulses?: readonly TargetPulse[] | undefined;
}

export function TargetsPage({
  onOpen,
  openTargets,
  onRemoved,
  onSecurity,
  onValidateManifest,
  onScaffoldProject,
  pulses,
}: TargetsPageProps) {
  const list = useTargetList();
  const [failure, showFailure] = useShownFailure();
  const makeDefault = useMakeDefault(showFailure);
  // The view is not the target's: its tabs close the moment the removal ends (review #5).
  const removeTarget = useRemoveTarget(onRemoved, showFailure, { closeAtOnce: true });
  const onMakeDefault = useCallback(
    (name: string) => {
      showFailure(null);
      void makeDefault(name);
    },
    [makeDefault, showFailure],
  );
  const onRemove = useCallback(
    (name: string) => {
      showFailure(null);
      void removeTarget(name);
    },
    [removeTarget, showFailure],
  );
  return (
    <div className="page">
      <PageHeader
        title="Open a cluster"
        size={22}
        sub="Targets live in your local target store. Each opens in its own tab."
        {...(onValidateManifest !== undefined || onScaffoldProject !== undefined
          ? {
              actions: (
                <>
                  {onScaffoldProject !== undefined && (
                    <Button onClick={onScaffoldProject}>Scaffold project…</Button>
                  )}
                  {onValidateManifest !== undefined && (
                    <Button onClick={onValidateManifest}>Validate manifest…</Button>
                  )}
                </>
              ),
            }
          : {})}
      />
      <StoreLine onSecurity={onSecurity} />
      {failure !== null && <ErrorPanel error={failure.error} />}
      {list.isPending ? (
        <StatePanel icon={SpinnerGapIcon} spin title="Reading the target store…" />
      ) : list.isError ? (
        <ErrorPanel error={uiErrorOf(list.error)} />
      ) : (
        <Store
          report={list.data}
          openTargets={openTargets}
          pulses={pulses}
          onOpen={onOpen}
          onMakeDefault={onMakeDefault}
          onRemove={onRemove}
        />
      )}
    </div>
  );
}

function Store({
  report,
  openTargets,
  pulses,
  onOpen,
  onMakeDefault,
  onRemove,
}: {
  report: TargetListReport;
  openTargets: ReadonlySet<string>;
  pulses?: readonly TargetPulse[] | undefined;
  onOpen: (name: string) => void;
  onMakeDefault: (name: string) => void;
  onRemove: (name: string) => void;
}) {
  const empty = report.targets.length === 0 && report.unreadable.length === 0;
  const pointer = report.cliDefault;
  const cliDefault = pointer.status === 'unset' ? null : pointer.name;
  const unreadableDefault =
    pointer.status === 'set' && report.unreadable.some((target) => target.name === pointer.name);
  return (
    <>
      {pointer.status === 'missing' && (
        <p className="page-notice">
          {`The CLI default points at ${pointer.name}, which is not in the store.`}
        </p>
      )}
      {unreadableDefault && (
        <p className="page-notice">
          {`The CLI default points at ${cliDefault}, which cannot be read: CLI commands that name no target fail until it is fixed.`}
        </p>
      )}
      {empty && (
        <StatePanel
          title="No targets yet"
          text="Add one here, or in a terminal:"
          meta="apprafter target add"
        />
      )}
      <div className="target-grid">
        {report.targets.map((target) => (
          <TargetCard
            key={target.name}
            target={target}
            open={openTargets.has(target.name)}
            pulse={pulses?.find((pulse) => pulse.target === target.name)}
            onOpen={onOpen}
            onMakeDefault={onMakeDefault}
          />
        ))}
        {report.unreadable.map((target) => (
          <UnreadableCard
            key={target.name}
            target={target}
            isCliDefault={target.name === cliDefault}
            onRemove={onRemove}
          />
        ))}
        <AddTargetCard />
      </div>
    </>
  );
}

/**
 * WI-476: the store this page lists, and where its secrets are, in one line; then the link to
 * the Security page, named for a screen reader as the page it opens.
 */
function StoreLine({ onSecurity }: { onSecurity: () => void }) {
  const { secrets } = usePlatform();
  return (
    <div className="store-line">
      <span>{storeIndicator(secrets.store, secrets.mode, storeProblemOf(secrets.problem))}</span>
      <span aria-hidden="true">·</span>
      <Button size={26} variant="ghost" aria-label={SECURITY_LINK_NAME} onClick={onSecurity}>
        {SECURITY_LINK}
      </Button>
    </div>
  );
}
