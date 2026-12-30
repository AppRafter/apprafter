// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Modals, inspectors, and PlanConfirm flows for all D.11 Backups / Export / Restore operations (WI-1207).
import { type ReactNode, useCallback, useEffect, useId, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import {
  ClockCounterClockwiseIcon,
  LockSimpleIcon,
  ShieldIcon,
  TrashIcon,
  WarningCircleIcon,
} from '../../components/icons';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { StatusPill } from '../../components/StatusPill';
import { TextField } from '../../components/TextField';
import type { BackupCredsParam } from '../../ipc/api';
import * as api from '../../ipc/api';
import type { BackupCheckExecuted } from '../../ipc/generated/BackupCheckExecuted';
import type { BackupCheckForm } from '../../ipc/generated/BackupCheckForm';
import type { BackupCheckPrepared } from '../../ipc/generated/BackupCheckPrepared';
import type { BackupCreateExecuted } from '../../ipc/generated/BackupCreateExecuted';
import type { BackupCreateForm } from '../../ipc/generated/BackupCreateForm';
import type { BackupCreatePrepared } from '../../ipc/generated/BackupCreatePrepared';
import type { BackupDisableExecuted } from '../../ipc/generated/BackupDisableExecuted';
import type { BackupDisableForm } from '../../ipc/generated/BackupDisableForm';
import type { BackupDisablePrepared } from '../../ipc/generated/BackupDisablePrepared';
import type { BackupEnableExecuted } from '../../ipc/generated/BackupEnableExecuted';
import type { BackupEnableForm } from '../../ipc/generated/BackupEnableForm';
import type { BackupEnablePrepared } from '../../ipc/generated/BackupEnablePrepared';
import type { BackupExportExecuted } from '../../ipc/generated/BackupExportExecuted';
import type { BackupExportForm } from '../../ipc/generated/BackupExportForm';
import type { BackupExportPrepared } from '../../ipc/generated/BackupExportPrepared';
import type { BackupPruneExecuted } from '../../ipc/generated/BackupPruneExecuted';
import type { BackupPruneForm } from '../../ipc/generated/BackupPruneForm';
import type { BackupPrunePrepared } from '../../ipc/generated/BackupPrunePrepared';
import type { BackupRepoSource } from '../../ipc/generated/BackupRepoSource';
import type { BackupRestoreExecuted } from '../../ipc/generated/BackupRestoreExecuted';
import type { BackupRestoreForm } from '../../ipc/generated/BackupRestoreForm';
import type { BackupRestorePrepared } from '../../ipc/generated/BackupRestorePrepared';
import type { BackupRunExecuted } from '../../ipc/generated/BackupRunExecuted';
import type { BackupRunForm } from '../../ipc/generated/BackupRunForm';
import type { BackupRunPrepared } from '../../ipc/generated/BackupRunPrepared';
import type { BackupScheduleConfig } from '../../ipc/generated/BackupScheduleConfig';
import type { BackupSetExecuted } from '../../ipc/generated/BackupSetExecuted';
import type { BackupSetForm } from '../../ipc/generated/BackupSetForm';
import type { BackupSetPrepared } from '../../ipc/generated/BackupSetPrepared';
import type { BackupShowForm } from '../../ipc/generated/BackupShowForm';
import type { BackupSnapshotDetail } from '../../ipc/generated/BackupSnapshotDetail';
import type { BackupSnapshotRow } from '../../ipc/generated/BackupSnapshotRow';
import type { BackupStagingMode } from '../../ipc/generated/BackupStagingMode';
import type { BackupUnlockExecuted } from '../../ipc/generated/BackupUnlockExecuted';
import type { BackupUnlockForm } from '../../ipc/generated/BackupUnlockForm';
import type { BackupUnlockPrepared } from '../../ipc/generated/BackupUnlockPrepared';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { RestoreSchedulePolicy } from '../../ipc/generated/RestoreSchedulePolicy';
import { holdPlan } from '../../ipc/heldPlans';
import { reportUnlessLocked } from '../../ipc/plans';
import { usePlatform } from '../../state/platform';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import { storeTargetNames, useTargetList } from '../../state/targets';
import { formatLocalTimestamp } from '../../state/timestamps';
import { TargetCataloguePicker } from '../target/LifecycleModals';
import {
  BACKUP_SET_KEY_SPECS,
  describeCheckOutcome,
  describeCreateOutcome,
  describeDisableOutcome,
  describeEnableOutcome,
  describeExportOutcome,
  describeNoBackupCreate,
  describeNoBackupDisable,
  describeNoBackupEnable,
  describeNoBackupExport,
  describeNoBackupPrune,
  describeNoBackupRestore,
  describeNoBackupRun,
  describeNoBackupSet,
  describeNoMaintenance,
  describePruneOutcome,
  describeRestoreOutcome,
  describeRunOutcome,
  describeSetOutcome,
  describeUnlockOutcome,
  formatBytes,
  type OutcomeMessage,
  repoSourceLabel,
} from './backupCopy';

interface PreparedEnvelope {
  readonly prepare: string;
}

function useDiscardReady() {
  return useCallback(<T extends PreparedEnvelope & { plan?: PlanView }>(prepared: T): void => {
    if (prepared.prepare !== 'ready' || prepared.plan === undefined) return;
    opDiscardSafe(prepared.plan.opId);
  }, []);
}

function opDiscardSafe(opId: OpId): void {
  api.opDiscard(opId).catch(reportUnlessLocked(`op_discard ${opId}`));
}

export interface CredsDraft {
  readonly passphrase: string;
  readonly s3AccessKeyId: string;
  readonly s3SecretAccessKey: string;
  readonly s3Region: string;
  readonly credentialFile: string;
}

export const EMPTY_CREDS: CredsDraft = {
  passphrase: '',
  s3AccessKeyId: '',
  s3SecretAccessKey: '',
  s3Region: '',
  credentialFile: '',
};

export function toCredsInput(draft: CredsDraft): BackupCredsParam | null {
  const pass = draft.passphrase.trim();
  const key = draft.s3AccessKeyId.trim();
  const secret = draft.s3SecretAccessKey.trim();
  const region = draft.s3Region.trim();
  const file = draft.credentialFile.trim();
  if (pass === '' && key === '' && secret === '' && region === '' && file === '') return null;
  return {
    passphrase: pass !== '' ? pass : null,
    s3AccessKeyId: key !== '' ? key : null,
    s3SecretAccessKey: secret !== '' ? secret : null,
    s3Region: region !== '' ? region : null,
    credentialFile: file !== '' ? file : null,
  };
}

export function CredsFields({
  draft,
  onChange,
  title,
}: {
  readonly draft: CredsDraft;
  readonly onChange: (next: CredsDraft) => void;
  readonly title?: string;
}): ReactNode {
  return (
    <div className="data-note-box data-dynamic-rows">
      <div className="data-kv-item-title">
        {title ?? 'Optional restic / S3 credentials override'}
      </div>
      <TextField
        label="Restic passphrase"
        type="password"
        value={draft.passphrase}
        onChange={(v) => onChange({ ...draft, passphrase: v })}
        placeholder="Leave blank to use cluster Secret or cred file"
      />
      <div className="data-form-row">
        <TextField
          label="S3 access key ID"
          type="password"
          value={draft.s3AccessKeyId}
          onChange={(v) => onChange({ ...draft, s3AccessKeyId: v })}
          placeholder="Optional"
        />
        <TextField
          label="S3 secret access key"
          type="password"
          value={draft.s3SecretAccessKey}
          onChange={(v) => onChange({ ...draft, s3SecretAccessKey: v })}
          placeholder="Optional"
        />
      </div>
      <div className="data-form-row">
        <TextField
          label="S3 region"
          value={draft.s3Region}
          onChange={(v) => onChange({ ...draft, s3Region: v })}
          placeholder="us-east-1 or eu-central-1"
        />
        <TextField
          label="Credential file (.env)"
          value={draft.credentialFile}
          onChange={(v) => onChange({ ...draft, credentialFile: v })}
          placeholder="Optional path on this computer"
        />
      </div>
    </div>
  );
}

function parseNamespacesCsv(raw: string): { namespaces: string[]; select: boolean } {
  const namespaces = raw
    .split(',')
    .map((s) => s.trim())
    .filter((s) => s !== '');
  return { namespaces, select: namespaces.length > 0 };
}

function optTrim(s: string): string | null {
  const t = s.trim();
  return t === '' ? null : t;
}

function optInt(s: string): number | null {
  const t = s.trim();
  if (t === '') return null;
  const n = Number(t);
  return Number.isInteger(n) && n >= 0 ? n : null;
}

function defaultLocalTimezone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
  } catch {
    return 'UTC';
  }
}

export function EnableBackupModal({
  target,
  initialConfig,
  prepare = api.opStartBackupEnablePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly initialConfig: BackupScheduleConfig | null;
  readonly prepare?:
    | ((args: BackupEnableForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [bucket, setBucket] = useState(initialConfig?.bucket ?? '');
  const [endpoint, setEndpoint] = useState('');
  const [prefix, setPrefix] = useState('');
  const [credentialName, setCredentialName] = useState(initialConfig?.credentialSecret ?? '');
  const [clusterName, setClusterName] = useState(initialConfig?.clusterName ?? target);
  const [at, setAt] = useState(initialConfig?.schedule ?? '03:00');
  const [check, setCheck] = useState(initialConfig?.checkSchedule ?? '06:00');
  const [timezone, setTimezone] = useState(initialConfig?.timeZone ?? defaultLocalTimezone());
  const [keepDaily, setKeepDaily] = useState(String(initialConfig?.keepDaily ?? 7));
  const [keepWeekly, setKeepWeekly] = useState(String(initialConfig?.keepWeekly ?? 4));
  const [keepMonthly, setKeepMonthly] = useState(String(initialConfig?.keepMonthly ?? 6));
  const [enforce, setEnforce] = useState(initialConfig?.enforce ?? 'check');
  const [stagingMode, setStagingMode] = useState(initialConfig?.stagingMode ?? 'sequential');
  const [failureWebhook, setFailureWebhook] = useState(initialConfig?.failureWebhook ?? '');
  const [creds, setCreds] = useState<CredsDraft>(EMPTY_CREDS);
  const [drConfirmed, setDrConfirmed] = useState(false);
  const [runInitial, setRunInitial] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupEnablePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const drId = useId();
  const initialId = useId();

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    if (bucket.trim() === '') {
      setRefusal('Enter a bucket URL (s3:https://...) or bucket name.');
      return;
    }
    setPreparing(true);
    const form: BackupEnableForm = {
      target,
      bucket: bucket.trim(),
      endpoint: optTrim(endpoint),
      prefix: optTrim(prefix),
      credentialName: optTrim(credentialName),
      clusterName: optTrim(clusterName),
      at: optTrim(at),
      check: optTrim(check),
      timezone: timezone.trim() || 'UTC',
      keepDaily: optInt(keepDaily),
      keepWeekly: optInt(keepWeekly),
      keepMonthly: optInt(keepMonthly),
      enforce: optTrim(enforce),
      stagingMode: optTrim(stagingMode),
      failureWebhook: optTrim(failureWebhook),
      iHaveSavedCredentials: drConfirmed,
      runInitialBackup: runInitial,
    };
    const prepared = await prepareRead.run(
      () => prepare(form, toCredsInput(creds)),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupEnable(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Enable scheduled backups"
        confirmLabel="Enable backups"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeEnableOutcome(res as unknown as BackupEnableExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Enable scheduled backups'}
        width={520}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Enable scheduled backups · ${target}`}
      width={620}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <div className="data-form-row">
          <TextField
            label="Bucket or s3: URL"
            value={bucket}
            onChange={setBucket}
            placeholder="s3:https://nbg1.your-objectstorage.com/my-bucket"
          />
          <TextField
            label="S3 endpoint (if bare bucket name)"
            value={endpoint}
            onChange={setEndpoint}
            placeholder="nbg1.your-objectstorage.com"
          />
        </div>
        <div className="data-form-row">
          <TextField
            label="Key prefix"
            value={prefix}
            onChange={setPrefix}
            placeholder="clusters/prod"
          />
          <TextField
            label="Cluster label"
            value={clusterName}
            onChange={setClusterName}
            placeholder={target}
          />
        </div>
        <div className="data-form-row">
          <TextField label="Daily backup time" value={at} onChange={setAt} placeholder="03:00" />
          <TextField
            label="Verify schedule"
            value={check}
            onChange={setCheck}
            placeholder="06:00"
          />
        </div>
        <div className="data-form-row">
          <TextField
            label="IANA timezone"
            value={timezone}
            onChange={setTimezone}
            placeholder="Europe/Berlin"
          />
          <TextField
            label="Credential Secret name"
            value={credentialName}
            onChange={setCredentialName}
            placeholder="apprafter-backup-s3"
          />
        </div>
        <div className="data-form-row">
          <TextField label="Keep daily" value={keepDaily} onChange={setKeepDaily} placeholder="7" />
          <TextField
            label="Keep weekly"
            value={keepWeekly}
            onChange={setKeepWeekly}
            placeholder="4"
          />
        </div>
        <div className="data-form-row">
          <TextField
            label="Keep monthly"
            value={keepMonthly}
            onChange={setKeepMonthly}
            placeholder="6"
          />
          <TextField
            label="Failure webhook (optional)"
            value={failureWebhook}
            onChange={setFailureWebhook}
            placeholder="https://hooks.example/backup-fail"
          />
        </div>
        <div className="data-form-row">
          <div className="data-segment">
            <span className="bak-kv-label">Enforce mode (--enforce)</span>
            <fieldset
              className="data-segment-row"
              aria-label="Enforce mode"
              style={{ border: 0, padding: 0, margin: 0 }}
            >
              {(['check', 'cluster', 'operator'] as const).map((opt) => (
                <Button
                  key={opt}
                  size={26}
                  variant={enforce === opt ? 'primary' : 'secondary'}
                  onClick={() => setEnforce(opt)}
                >
                  {opt}
                </Button>
              ))}
            </fieldset>
          </div>
          <div className="data-segment">
            <span className="bak-kv-label">Staging mode (--staging-mode)</span>
            <fieldset
              className="data-segment-row"
              aria-label="Staging mode"
              style={{ border: 0, padding: 0, margin: 0 }}
            >
              {(['sequential', 'monolithic'] as const).map((opt) => (
                <Button
                  key={opt}
                  size={26}
                  variant={stagingMode === opt ? 'primary' : 'secondary'}
                  onClick={() => setStagingMode(opt)}
                >
                  {opt}
                </Button>
              ))}
            </fieldset>
          </div>
        </div>
        <CredsFields
          draft={creds}
          onChange={setCreds}
          title="Repository & S3 credentials (sealed on cluster if provided)"
        />
        <label className="data-checkbox-row" htmlFor={initialId}>
          <input
            id={initialId}
            type="checkbox"
            checked={runInitial}
            onChange={(e) => setRunInitial(e.target.checked)}
          />
          <span>Trigger an initial scheduled backup immediately after enabling</span>
        </label>
        <label className="data-checkbox-row" htmlFor={drId}>
          <input
            id={drId}
            type="checkbox"
            checked={drConfirmed}
            onChange={(e) => setDrConfirmed(e.target.checked)}
          />
          <span>I have saved the restic passphrase and bucket credentials off-cluster</span>
        </label>
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot enable backups">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function DisableBackupModal({
  target,
  prepare = api.opStartBackupDisablePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly prepare?: ((args: BackupDisableForm) => Promise<OpId>) | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupDisablePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const prepared = await prepareRead.run(() => prepare({ target }), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupDisable(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Disable scheduled backups"
        confirmLabel="Disable backups"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeDisableOutcome(res as unknown as BackupDisableExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Disable backups'}
        width={480}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Disable scheduled backups · ${target}`}
      width={480}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <AlertCallout tone="info" icon={ShieldIcon} title="Snapshots remain preserved">
          Sets spec.backup.enabled=false on PlatformStack. Existing restic snapshots and off-site
          repository credentials stay untouched.
        </AlertCallout>
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot disable backups">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

function configValueForKey(
  key: string,
  cfg: BackupScheduleConfig | null | undefined,
  enabled: boolean | undefined,
  fallback: string,
): string {
  if (!cfg) return fallback;
  switch (key) {
    case 'enabled':
      return enabled === undefined ? fallback : String(enabled);
    case 'at':
      return cfg.schedule ?? fallback;
    case 'check':
      return cfg.checkSchedule ?? fallback;
    case 'check-depth':
      return cfg.checkReadData ? 'full' : 'metadata';
    case 'timezone':
      return cfg.timeZone ?? fallback;
    case 'keep-daily':
      return cfg.keepDaily !== null ? String(cfg.keepDaily) : fallback;
    case 'keep-weekly':
      return cfg.keepWeekly !== null ? String(cfg.keepWeekly) : fallback;
    case 'keep-monthly':
      return cfg.keepMonthly !== null ? String(cfg.keepMonthly) : fallback;
    case 'enforce':
      return cfg.enforce ?? fallback;
    case 'staging-mode':
      return cfg.stagingMode ?? fallback;
    case 'staging-size-limit':
      return cfg.stagingSizeLimit ?? fallback;
    case 'failure-webhook':
      return cfg.failureWebhook ?? fallback;
    case 'deadline':
      return cfg.activeDeadlineSeconds !== null
        ? `${Math.round(cfg.activeDeadlineSeconds / 60)}m`
        : fallback;
    case 'check-deadline':
      return cfg.checkActiveDeadlineSeconds !== null
        ? `${Math.round(cfg.checkActiveDeadlineSeconds / 60)}m`
        : fallback;
    case 'cluster-name':
      return cfg.clusterName ?? fallback;
    default:
      return fallback;
  }
}

export function BackupSetModal({
  target,
  initialConfig,
  enabled,
  prepare = api.opStartBackupSetPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly initialConfig?: BackupScheduleConfig | null | undefined;
  readonly enabled?: boolean | undefined;
  readonly prepare?: ((args: BackupSetForm) => Promise<OpId>) | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const initialSpec = BACKUP_SET_KEY_SPECS[0];
  const [selectedKey, setSelectedKey] = useState(initialSpec?.key ?? 'at');
  const [value, setValue] = useState(
    configValueForKey(
      initialSpec?.key ?? 'at',
      initialConfig,
      enabled,
      initialSpec?.example ?? 'true',
    ),
  );
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupSetPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const currentSpec = BACKUP_SET_KEY_SPECS.find((s) => s.key === selectedKey);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const prepared = await prepareRead.run(
      () => prepare({ target, key: selectedKey, value: value.trim() }),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupSet(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Update backup ${selectedKey}`}
        confirmLabel="Apply setting"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeSetOutcome(res as unknown as BackupSetExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Update backup setting'}
        width={500}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Edit backup setting · ${target}`}
      width={560}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <div className="data-segment">
          <span className="bak-kv-label">Setting key (`backup set`)</span>
          <div className="data-segment-row">
            {BACKUP_SET_KEY_SPECS.map((spec) => (
              <Button
                key={spec.key}
                size={26}
                variant={selectedKey === spec.key ? 'primary' : 'secondary'}
                onClick={() => {
                  setSelectedKey(spec.key);
                  setValue(configValueForKey(spec.key, initialConfig, enabled, spec.example));
                  setRefusal(null);
                }}
              >
                {spec.key}
              </Button>
            ))}
          </div>
        </div>
        {currentSpec?.options !== undefined && currentSpec.options.length > 0 && (
          <div className="data-segment">
            <span className="bak-kv-label">Allowed values</span>
            <div className="data-segment-row">
              {currentSpec.options.map((opt) => (
                <Button
                  key={opt}
                  size={26}
                  variant={value.trim() === opt ? 'primary' : 'secondary'}
                  onClick={() => setValue(opt)}
                >
                  {opt}
                </Button>
              ))}
            </div>
          </div>
        )}
        <TextField
          label={`Value for ${selectedKey}${currentSpec ? ` (${currentSpec.hint})` : ''}`}
          value={value}
          onChange={setValue}
          placeholder={currentSpec?.example ?? ''}
        />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Invalid setting">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function BackupRunModal({
  target,
  prepare = api.opStartBackupRunPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly prepare?: ((args: BackupRunForm) => Promise<OpId>) | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [wait, setWait] = useState(true);
  const [timeoutMinutes, setTimeoutMinutes] = useState('60');
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupRunPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const waitId = useId();

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const prepared = await prepareRead.run(
      () =>
        prepare({
          target,
          wait,
          timeoutMinutes: optInt(timeoutMinutes),
        }),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupRun(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Run scheduled backup now"
        confirmLabel="Start backup job"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeRunOutcome(res as unknown as BackupRunExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Run scheduled backup'}
        width={480}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Run scheduled backup · ${target}`}
      width={480}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <label className="data-checkbox-row" htmlFor={waitId}>
          <input
            id={waitId}
            type="checkbox"
            checked={wait}
            onChange={(e) => setWait(e.target.checked)}
          />
          <span>Wait for manual Job completion and report final status</span>
        </label>
        <TextField
          label="Wait timeout (minutes)"
          value={timeoutMinutes}
          onChange={setTimeoutMinutes}
          placeholder="60"
        />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot start backup run">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function BackupCreateModal({
  target,
  prepare = api.opStartBackupCreatePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly prepare?:
    | ((args: BackupCreateForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [namespacesRaw, setNamespacesRaw] = useState('');
  const [repo, setRepo] = useState('');
  const [stagingMode, setStagingMode] = useState<BackupStagingMode>('sequential');
  const [creds, setCreds] = useState<CredsDraft>(EMPTY_CREDS);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupCreatePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const { namespaces, select } = parseNamespacesCsv(namespacesRaw);
    const prepared = await prepareRead.run(
      () =>
        prepare(
          {
            target,
            namespaces,
            select,
            repo: optTrim(repo),
            stagingMode,
          },
          toCredsInput(creds),
        ),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupCreate(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Create on-demand snapshot"
        confirmLabel="Create snapshot"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeCreateOutcome(res as unknown as BackupCreateExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Create snapshot'}
        width={520}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Create on-demand backup · ${target}`}
      width={580}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <TextField
          label="Namespaces (comma-separated, leave blank for all)"
          value={namespacesRaw}
          onChange={setNamespacesRaw}
          placeholder="web, api"
        />
        <TextField
          label="Custom restic repository (optional; blank uses local dir)"
          value={repo}
          onChange={setRepo}
          placeholder="s3:https://... or /path/to/repo"
        />
        <div className="data-segment">
          <span className="bak-kv-label">Claim staging mode</span>
          <div className="data-segment-row">
            {(['sequential', 'monolithic'] as const).map((m) => (
              <Button
                key={m}
                size={26}
                variant={stagingMode === m ? 'primary' : 'secondary'}
                onClick={() => setStagingMode(m)}
              >
                {m}
              </Button>
            ))}
          </div>
        </div>
        <CredsFields draft={creds} onChange={setCreds} title="Restic passphrase / S3 credentials" />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot create snapshot">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function BackupExportModal({
  target,
  prepare = api.opStartBackupExportPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly prepare?: ((args: BackupExportForm) => Promise<OpId>) | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [namespacesRaw, setNamespacesRaw] = useState('');
  const [outDir, setOutDir] = useState('');
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupExportPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const { namespaces, select } = parseNamespacesCsv(namespacesRaw);
    const prepared = await prepareRead.run(
      () => prepare({ target, namespaces, select, outDir: optTrim(outDir) }),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupExport(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Export unencrypted bundle"
        confirmLabel="Export files"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeExportOutcome(res as unknown as BackupExportExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Export snapshot'}
        width={500}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Export unencrypted snapshot · ${target}`}
      width={520}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <AlertCallout tone="warn" icon={WarningCircleIcon} title="Unencrypted plaintext output">
          Export writes plaintext database, volume, Redis, and JetStream payload dumps to the chosen
          directory with owner-only permissions — no Kubernetes CRs and no Secrets are exported.
        </AlertCallout>
        <TextField
          label="Namespaces (comma-separated, blank for all)"
          value={namespacesRaw}
          onChange={setNamespacesRaw}
          placeholder="web, api"
        />
        <TextField
          label="Output directory (optional; blank uses config backups dir)"
          value={outDir}
          onChange={setOutDir}
          placeholder={`/tmp/${target}-export`}
        />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot export">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function BackupCheckModal({
  target,
  source,
  prepare = api.opStartBackupCheckPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly source: BackupRepoSource;
  readonly prepare?:
    | ((args: BackupCheckForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [readData, setReadData] = useState(false);
  const [creds, setCreds] = useState<CredsDraft>(EMPTY_CREDS);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupCheckPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const readDataId = useId();

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const prepared = await prepareRead.run(
      () => prepare({ target, source, readData }, toCredsInput(creds)),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoMaintenance(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Verify backup repository"
        confirmLabel="Run check"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeCheckOutcome(res as unknown as BackupCheckExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Verify repository'}
        width={500}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Verify backup repository · ${target}`}
      width={540}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <div className="data-note-box">Source: {repoSourceLabel(source)}</div>
        <label className="data-checkbox-row" htmlFor={readDataId}>
          <input
            id={readDataId}
            type="checkbox"
            checked={readData}
            onChange={(e) => setReadData(e.target.checked)}
          />
          <span>Verify full data packs (`--read-data`, downloads pack blobs from storage)</span>
        </label>
        <CredsFields draft={creds} onChange={setCreds} />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot check repository">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function BackupUnlockModal({
  target,
  source,
  prepare = api.opStartBackupUnlockPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly source: BackupRepoSource;
  readonly prepare?:
    | ((args: BackupUnlockForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [creds, setCreds] = useState<CredsDraft>(EMPTY_CREDS);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupUnlockPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const prepared = await prepareRead.run(
      () => prepare({ target, source }, toCredsInput(creds)),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoMaintenance(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Remove stale restic locks"
        confirmLabel="Unlock repository"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeUnlockOutcome(res as unknown as BackupUnlockExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Unlock repository'}
        width={500}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Remove stale locks · ${target}`}
      width={520}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <AlertCallout tone="info" icon={LockSimpleIcon} title="Safe restic lock cleanup">
          Removes stale lock files left by crashed or interrupted backup runs on{' '}
          {repoSourceLabel(source)}.
        </AlertCallout>
        <CredsFields draft={creds} onChange={setCreds} />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot unlock repository">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function BackupPruneModal({
  target,
  source,
  initialConfig,
  prepare = api.opStartBackupPrunePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly source: BackupRepoSource;
  readonly initialConfig: BackupScheduleConfig | null;
  readonly prepare?:
    | ((args: BackupPruneForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [keepDaily, setKeepDaily] = useState(String(initialConfig?.keepDaily ?? 7));
  const [keepWeekly, setKeepWeekly] = useState(String(initialConfig?.keepWeekly ?? 4));
  const [keepMonthly, setKeepMonthly] = useState(String(initialConfig?.keepMonthly ?? 6));
  const [timezone, setTimezone] = useState(initialConfig?.timeZone ?? 'UTC');
  const [uidOverride, setUidOverride] = useState('');
  const [creds, setCreds] = useState<CredsDraft>(EMPTY_CREDS);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupPrunePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    const prepared = await prepareRead.run(
      () =>
        prepare(
          {
            target,
            source,
            keepDaily: optInt(keepDaily),
            keepWeekly: optInt(keepWeekly),
            keepMonthly: optInt(keepMonthly),
            timezone: optTrim(timezone),
            clusterUidOverride: optTrim(uidOverride),
          },
          toCredsInput(creds),
        ),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupPrune(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title="Prune old snapshots"
        confirmLabel="Prune snapshots"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describePruneOutcome(res as unknown as BackupPruneExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Prune snapshots'}
        width={520}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Prune snapshots · ${target}`}
      width={560}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="danger" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Calculating plan…' : 'Review prune plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <AlertCallout tone="warn" icon={TrashIcon} title="Permanent retention removal">
          Forgets snapshots outside the retention buckets on {repoSourceLabel(source)} and requires
          OS authentication on execution.
        </AlertCallout>
        <div className="data-form-row">
          <TextField label="Keep daily" value={keepDaily} onChange={setKeepDaily} placeholder="7" />
          <TextField
            label="Keep weekly"
            value={keepWeekly}
            onChange={setKeepWeekly}
            placeholder="4"
          />
        </div>
        <div className="data-form-row">
          <TextField
            label="Keep monthly"
            value={keepMonthly}
            onChange={setKeepMonthly}
            placeholder="6"
          />
          <TextField label="Timezone" value={timezone} onChange={setTimezone} placeholder="UTC" />
        </div>
        <TextField
          label="Cluster UID override (offline only)"
          value={uidOverride}
          onChange={setUidOverride}
          placeholder="Optional canonical kube-system UID"
        />
        <CredsFields draft={creds} onChange={setCreds} />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot prepare prune">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function BackupRestoreModal({
  target,
  source,
  initialSnapshot,
  availableSnapshots,
  prepare = api.opStartBackupRestorePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly source: BackupRepoSource;
  readonly initialSnapshot: string | null;
  readonly availableSnapshots?: readonly BackupSnapshotRow[] | undefined;
  readonly prepare?:
    | ((args: BackupRestoreForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly onDone: (msg: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const targetListQuery = useTargetList();
  const availableTargets = (() => {
    const names = targetListQuery.data ? storeTargetNames(targetListQuery.data) : [];
    return names.includes(target) ? names : [target, ...names];
  })();
  const [destTarget, setDestTarget] = useState(target);
  const [snapshot, setSnapshot] = useState(initialSnapshot ?? '');
  const [dataOnly, setDataOnly] = useState(false);
  const [reprovision, setReprovision] = useState(false);
  const [serverType, setServerType] = useState('');
  const [catalogueOpen, setCatalogueOpen] = useState(false);
  const [schedulePolicy, setSchedulePolicy] = useState<RestoreSchedulePolicy>('discard');
  const [confirmTarget, setConfirmTarget] = useState('');
  const [creds, setCreds] = useState<CredsDraft>(EMPTY_CREDS);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<BackupRestorePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const snapSelectId = useId();
  const destSelectId = useId();

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') setRefusal('Preparation cancelled.');
  }, [prepareRead.state, scope, showFailure]);

  const effectiveDest = destTarget.trim() === '' ? target : destTarget.trim();
  const targetMatches = confirmTarget.trim() === effectiveDest;

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    if (!targetMatches) {
      setRefusal(`Type "${effectiveDest}" to confirm destructive restore against this target.`);
      return;
    }
    setPreparing(true);
    const trimmedSku = optTrim(serverType);
    const prepared = await prepareRead.run(
      () =>
        prepare(
          {
            target,
            source,
            snapshot: optTrim(snapshot),
            dataOnly,
            reprovision,
            schedulePolicy: dataOnly ? null : schedulePolicy,
            ...(effectiveDest !== target ? { destTarget: effectiveDest } : {}),
            ...(reprovision && trimmedSku !== null ? { serverType: trimmedSku } : {}),
          },
          toCredsInput(creds),
        ),
      discardIfReady,
    );
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoBackupRestore(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={
          reprovision
            ? 'Execute reprovision & restore'
            : dataOnly
              ? 'Execute data-only restore'
              : 'Execute full cluster restore'
        }
        confirmLabel="Restore cluster"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeRestoreOutcome(res as unknown as BackupRestoreExecuted));
          onClose();
        }}
        onFailed={(err, change) => {
          setPlan(null);
          showFailure(err, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Restore backup'}
        width={540}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Restore snapshot · ${effectiveDest}`}
      width={catalogueOpen ? 760 : 600}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button
            variant="danger"
            disabled={preparing || !targetMatches}
            onClick={() => void handlePrepare()}
          >
            {preparing ? 'Preparing…' : 'Review restore plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <AlertCallout
          tone="warn"
          icon={ClockCounterClockwiseIcon}
          title={
            reprovision ? 'Provisions fresh cluster and restores' : 'Overwrites live cluster state'
          }
        >
          {reprovision
            ? `Provisions a fresh cluster on ${effectiveDest}, installs PlatformStack, and replays ${repoSourceLabel(source)}. Requires OS authentication.`
            : `Restoring from ${repoSourceLabel(source)} onto ${effectiveDest} pauses workloads, replays database/volume/Redis/JetStream data, and resumes applications. Requires OS authentication.`}
        </AlertCallout>
        <div>
          <label className="bak-kv-label" htmlFor={destSelectId}>
            Destination target (--target)
          </label>
          <select
            id={destSelectId}
            className="net-select"
            value={effectiveDest}
            onChange={(e) => {
              setDestTarget(e.target.value);
              setConfirmTarget('');
            }}
          >
            {availableTargets.map((t) => (
              <option key={t} value={t}>
                {t === target ? `${t} (current)` : t}
              </option>
            ))}
          </select>
        </div>
        {availableSnapshots !== undefined && availableSnapshots.length > 0 && (
          <div>
            <label className="bak-kv-label" htmlFor={snapSelectId}>
              Choose loaded snapshot
            </label>
            <select
              id={snapSelectId}
              className="net-select"
              value={
                snapshot.trim() === ''
                  ? ''
                  : availableSnapshots.some(
                        (s) => s.id === snapshot.trim() || s.shortId === snapshot.trim(),
                      )
                    ? (availableSnapshots.find(
                        (s) => s.id === snapshot.trim() || s.shortId === snapshot.trim(),
                      )?.id ?? snapshot)
                    : '__custom__'
              }
              onChange={(e) => {
                const val = e.target.value;
                if (val === '') setSnapshot('');
                else if (val !== '__custom__') setSnapshot(val);
              }}
            >
              <option value="">Latest complete run</option>
              {availableSnapshots.map((s) => {
                const ts = formatLocalTimestamp(s.time)?.display ?? s.time;
                return (
                  <option key={s.id} value={s.id}>
                    {s.shortId} · {ts} ({s.hostname})
                  </option>
                );
              })}
              <option value="__custom__">Custom snapshot ID…</option>
            </select>
          </div>
        )}
        <TextField
          label="Snapshot ID (leave blank for latest complete run)"
          value={snapshot}
          onChange={setSnapshot}
          placeholder="latest"
        />
        <div className="data-segment">
          <span className="bak-kv-label">Restore mode</span>
          <div className="data-segment-row">
            <Button
              size={26}
              variant={!dataOnly && !reprovision ? 'primary' : 'secondary'}
              onClick={() => {
                setDataOnly(false);
                setReprovision(false);
                setCatalogueOpen(false);
              }}
            >
              Full into running cluster
            </Button>
            <Button
              size={26}
              variant={dataOnly ? 'primary' : 'secondary'}
              onClick={() => {
                setDataOnly(true);
                setReprovision(false);
                setCatalogueOpen(false);
              }}
            >
              Data only (claims &amp; databases)
            </Button>
            <Button
              size={26}
              variant={reprovision ? 'primary' : 'secondary'}
              onClick={() => {
                setDataOnly(false);
                setReprovision(true);
              }}
            >
              Reprovision fresh cluster (--reprovision)
            </Button>
          </div>
        </div>
        {reprovision && (
          <div className="data-form">
            <TextField
              label="Hetzner server type (--server-type, optional)"
              value={serverType}
              onChange={setServerType}
              placeholder="cx22"
            />
            <TargetCataloguePicker
              target={effectiveDest}
              sku={serverType}
              onPickSku={setServerType}
              onExpandedChange={setCatalogueOpen}
            />
          </div>
        )}
        {!dataOnly && (
          <div className="data-segment">
            <span className="bak-kv-label">Source backup schedule policy</span>
            <div className="data-segment-row">
              <Button
                size={26}
                variant={schedulePolicy === 'discard' ? 'primary' : 'secondary'}
                onClick={() => setSchedulePolicy('discard')}
              >
                Discard schedule (recommended; keep paused)
              </Button>
              <Button
                size={26}
                variant={schedulePolicy === 'keep' ? 'primary' : 'secondary'}
                onClick={() => setSchedulePolicy('keep')}
              >
                Keep source schedule enabled
              </Button>
            </div>
          </div>
        )}
        <TextField
          label={`Confirm target name ("${effectiveDest}")`}
          value={confirmTarget}
          onChange={setConfirmTarget}
          placeholder={effectiveDest}
        />
        <CredsFields draft={creds} onChange={setCreds} />
        {refusal !== null && (
          <AlertCallout tone="warn" icon={WarningCircleIcon} title="Cannot prepare restore">
            {refusal}
          </AlertCallout>
        )}
      </div>
    </Modal>
  );
}

export function SnapshotDetailModal({
  target,
  source,
  snapshotId,
  creds,
  prepareShow = api.opStartBackupShow,
  onRestore,
  onClose,
}: {
  readonly target: string;
  readonly source: BackupRepoSource;
  readonly snapshotId: string;
  readonly creds: CredsDraft;
  readonly prepareShow?:
    | ((args: BackupShowForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly onRestore: (snapshotId: string) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const showRead = useRead<BackupSnapshotDetail>();
  const [detail, setDetail] = useState<BackupSnapshotDetail | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const alive = useRef(true);
  const loadRef = useRef({ scope, showRead, prepareShow, source, creds });
  loadRef.current = { scope, showRead, prepareShow, source, creds };

  useEffect(() => {
    alive.current = true;
    let cancelled = false;
    void (async () => {
      const current = loadRef.current;
      const result = await current.showRead.run(() =>
        current.prepareShow(
          {
            target,
            source: current.source,
            snapshot: snapshotId,
          },
          toCredsInput(current.creds),
        ),
      );
      if (cancelled || !alive.current || current.scope.gone()) return;
      if (result !== null) setDetail(result);
    })();
    return () => {
      cancelled = true;
      alive.current = false;
    };
  }, [snapshotId, target]);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (showRead.state.status === 'failed') {
      setErrorMsg(showRead.state.error.message);
    } else if (showRead.state.status === 'cancelled') {
      setErrorMsg('Snapshot inspection cancelled.');
    }
  }, [scope, showRead.state]);

  const createdTs = detail !== null ? formatLocalTimestamp(detail.createdAt) : null;

  return (
    <Modal
      title={`Snapshot ${snapshotId.slice(0, 8)} · ${target}`}
      width={660}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Close</Button>
          {detail !== null && (
            <Button
              variant="primary"
              icon={ClockCounterClockwiseIcon}
              onClick={() => onRestore(detail.snapshotId)}
            >
              Restore this snapshot
            </Button>
          )}
        </>
      }
    >
      <div className="data-form">
        {detail === null && errorMsg === null && (
          <div className="data-note-box">Loading snapshot manifest from repository…</div>
        )}
        {errorMsg !== null && (
          <AlertCallout tone="err" icon={WarningCircleIcon} title="Snapshot inspection failed">
            {errorMsg}
          </AlertCallout>
        )}
        {detail !== null && (
          <>
            <div className="bak-detail-meta">
              <div className="bak-kv-item">
                <span className="bak-kv-label">Snapshot ID</span>
                <span className="bak-kv-val bak-kv-mono" title={detail.snapshotId}>
                  {detail.snapshotId}
                </span>
              </div>
              <div className="bak-kv-item">
                <span className="bak-kv-label">Created</span>
                <span className="bak-kv-val" title={createdTs?.title ?? detail.createdAt}>
                  {createdTs?.display ?? detail.createdAt}
                </span>
              </div>
              <div className="bak-kv-item">
                <span className="bak-kv-label">Total size</span>
                <span className="bak-kv-val">{formatBytes(detail.sizeBytes)}</span>
              </div>
              <div className="bak-kv-item">
                <span className="bak-kv-label">Platform version</span>
                <span className="bak-kv-val bak-kv-mono">
                  v{detail.platformVersion} (manifest v{detail.manifestVersion})
                </span>
              </div>
              <div className="bak-kv-item">
                <span className="bak-kv-label">Namespaces</span>
                <span className="bak-kv-val" title={detail.namespaces.join(', ')}>
                  {detail.namespaces.join(', ') || '—'}
                </span>
              </div>
              <div className="bak-kv-item">
                <span className="bak-kv-label">Sealed secrets</span>
                <span className="bak-kv-val">{detail.secretFileCount} encrypted file(s)</span>
              </div>
            </div>
            {detail.passedOverUnfinished.length > 0 && (
              <AlertCallout
                tone="warn"
                icon={WarningCircleIcon}
                title="Skipped newer unfinished backup run(s)"
              >
                {detail.passedOverUnfinished.map((u) => `${u.tag} (${u.snapshots})`).join(', ')}
              </AlertCallout>
            )}
            <div className="data-kv-item">
              <span className="bak-kv-label">
                Captured manifest resources ({detail.resources.length})
              </span>
              {detail.resources.length === 0 ? (
                <div className="data-note-box">No manifest resources recorded.</div>
              ) : (
                <div className="data-dynamic-rows">
                  {detail.resources.map((res) => (
                    <div
                      key={`${res.kind}/${res.namespace}/${res.name}`}
                      className="net-card-actions"
                    >
                      <span
                        className="data-cell-mono"
                        title={`${res.kind} ${res.namespace}/${res.name}`}
                      >
                        {res.kind} · {res.namespace}/{res.name}
                      </span>
                      <StatusPill tone={res.noData ? 'warn' : 'neutral'}>
                        {res.claimType ?? (res.noData ? 'no-data' : 'CR')}
                      </StatusPill>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </>
        )}
      </div>
    </Modal>
  );
}
