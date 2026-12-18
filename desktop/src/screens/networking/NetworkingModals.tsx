// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Modals and reviewed-plan flows for Networking mutations (D.9 / WI-1200):
// domain add/remove, TLS certificate import/replace, firewall toggle, and egress profile update.
import {
  type ChangeEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
} from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { TextField } from '../../components/TextField';
import {
  opDiscard,
  opStartCertImportPrepare,
  opStartDomainAddPrepare,
  opStartDomainRemovePrepare,
  opStartEgressSetPrepare,
  opStartFirewallTogglePrepare,
} from '../../ipc/api';
import type { CertImportExecuted } from '../../ipc/generated/CertImportExecuted';
import type { CertImportForm } from '../../ipc/generated/CertImportForm';
import type { CertImportPrepared } from '../../ipc/generated/CertImportPrepared';
import type { DomainAddExecuted } from '../../ipc/generated/DomainAddExecuted';
import type { DomainAddForm } from '../../ipc/generated/DomainAddForm';
import type { DomainAddPrepared } from '../../ipc/generated/DomainAddPrepared';
import type { DomainRemoveExecuted } from '../../ipc/generated/DomainRemoveExecuted';
import type { DomainRemoveForm } from '../../ipc/generated/DomainRemoveForm';
import type { DomainRemovePrepared } from '../../ipc/generated/DomainRemovePrepared';
import type { DomainRow } from '../../ipc/generated/DomainRow';
import type { EgressProfile } from '../../ipc/generated/EgressProfile';
import type { EgressSetExecuted } from '../../ipc/generated/EgressSetExecuted';
import type { EgressSetForm } from '../../ipc/generated/EgressSetForm';
import type { EgressSetPrepared } from '../../ipc/generated/EgressSetPrepared';
import type { FirewallToggleForm } from '../../ipc/generated/FirewallToggleForm';
import type { FirewallToggleOutcome } from '../../ipc/generated/FirewallToggleOutcome';
import type { FirewallTogglePrepared } from '../../ipc/generated/FirewallTogglePrepared';
import type { ImportedCertRow } from '../../ipc/generated/ImportedCertRow';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import { holdPlan } from '../../ipc/heldPlans';
import { reportUnlessLocked } from '../../ipc/plans';
import { usePlatform } from '../../state/platform';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import {
  describeCertImportOutcome,
  describeDomainAddOutcome,
  describeDomainRemoveOutcome,
  describeEgressOutcome,
  describeFirewallOutcome,
  describeNoCertImport,
  describeNoDomainAdd,
  describeNoDomainRemove,
  describeNoFirewallToggle,
  type OutcomeMessage,
} from './networkingCopy';

interface PreparedEnvelope {
  readonly prepare: string;
}

function useDiscardReady() {
  return useCallback(<T extends PreparedEnvelope & { plan?: PlanView }>(prepared: T): void => {
    if (prepared.prepare !== 'ready' || prepared.plan === undefined) return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);
}

export function ImportCertModal({
  target,
  initialCert,
  prepare = opStartCertImportPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly initialCert: ImportedCertRow | null;
  readonly prepare?: (args: CertImportForm, certPem: string, keyPem: string) => Promise<OpId>;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const replacing = initialCert !== null;
  const [name, setName] = useState(initialCert?.name ?? '');
  const [namespace, setNamespace] = useState(initialCert?.namespace ?? 'apprafter-system');
  const [replace, setReplace] = useState(replacing);
  const [certPem, setCertPem] = useState('');
  const [keyPem, setKeyPem] = useState('');
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<{
    view: PlanView;
    sans: string[];
    notAfter: string;
    expiryWarning: string | null;
  } | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<CertImportPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const certId = useId();
  const keyId = useId();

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

  const readFileText = async (
    event: ChangeEvent<HTMLInputElement>,
    apply: (text: string) => void,
  ) => {
    const file = event.target.files?.[0];
    if (file === undefined) return;
    apply(await file.text());
  };

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    setPreparing(true);
    const form: CertImportForm = {
      target,
      name: name.trim(),
      namespace: namespace.trim(),
      replace,
    };
    const prepared = await prepareRead.run(() => prepare(form, certPem, keyPem), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoCertImport(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan({
      view: prepared.plan,
      sans: prepared.sans,
      notAfter: prepared.notAfter,
      expiryWarning: prepared.expiryWarning,
    });
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan.view}
        title={`${replace ? 'Replace' : 'Import'} certificate · ${name.trim()}`}
        body={
          <p style={{ margin: '0 0 10px' }}>
            SANs: <code>{plan.sans.join(', ')}</code> · Valid until {plan.notAfter}
            {plan.expiryWarning ? ` · ${plan.expiryWarning}` : ''}
          </p>
        }
        confirmLabel={replace ? 'Replace certificate' : 'Import certificate'}
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          setKeyPem('');
          onDone(describeCertImportOutcome(res as unknown as CertImportExecuted));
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
        title={failure.change ?? 'Import TLS certificate'}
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
      title={replacing ? `Replace certificate · ${initialCert.name}` : 'Import TLS certificate'}
      width={560}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Validating keypair…' : 'Review import'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot prepare certificate import" role="alert">
            {refusal}
          </AlertCallout>
        )}
        <div className="data-form-row">
          <TextField
            label="Secret name"
            value={name}
            onChange={setName}
            disabled={replacing}
            placeholder="cf-origin-tls"
          />
          <TextField
            label="Namespace"
            value={namespace}
            onChange={setNamespace}
            disabled={replacing}
            placeholder="apprafter-system"
          />
        </div>
        {!replacing && (
          <label className="data-checkbox-row">
            <input
              type="checkbox"
              checked={replace}
              onChange={(e) => setReplace(e.target.checked)}
            />
            Replace existing TLS Secret if one with this name already exists
          </label>
        )}
        <div>
          <div className="net-file-row">
            <label className="net-field-label" htmlFor={certId}>
              Certificate PEM
            </label>
            <input
              type="file"
              aria-label="Choose certificate PEM file"
              accept=".pem,.crt,.cer"
              onChange={(e) => void readFileText(e, setCertPem)}
            />
          </div>
          <textarea
            id={certId}
            className="net-textarea"
            value={certPem}
            onChange={(e) => setCertPem(e.target.value)}
            placeholder="-----BEGIN CERTIFICATE-----"
            autoComplete="off"
          />
        </div>
        <div>
          <div className="net-file-row">
            <label className="net-field-label" htmlFor={keyId}>
              Private key PEM
            </label>
            <input
              type="file"
              aria-label="Choose private key PEM file"
              accept=".pem,.key"
              onChange={(e) => void readFileText(e, setKeyPem)}
            />
          </div>
          <textarea
            id={keyId}
            className="net-textarea"
            value={keyPem}
            onChange={(e) => setKeyPem(e.target.value)}
            placeholder="-----BEGIN PRIVATE KEY-----"
            autoComplete="off"
          />
          <p className="net-card-sub" style={{ margin: '4px 0 0' }}>
            Private key bytes stay in memory for validation and server-side apply only; the review
            dialog omits key material.
          </p>
        </div>
      </div>
    </Modal>
  );
}

export function AddDomainModal({
  target,
  certs,
  prepare = opStartDomainAddPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly certs: readonly ImportedCertRow[];
  readonly prepare?: (args: DomainAddForm) => Promise<OpId>;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [domain, setDomain] = useState('');
  const [cert, setCert] = useState(certs[0]?.name ?? '');
  const [addedBy, setAddedBy] = useState('');
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<DomainAddPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const selectId = useId();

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
    setPreparing(true);
    const trimmedAddedBy = addedBy.trim();
    const form: DomainAddForm = {
      target,
      domain: domain.trim(),
      cert: cert.trim(),
      addedBy: trimmedAddedBy === '' ? null : trimmedAddedBy,
    };
    const prepared = await prepareRead.run(() => prepare(form), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoDomainAdd(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Register domain · ${domain.trim()}`}
        confirmLabel="Add domain"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeDomainAddOutcome(res as unknown as DomainAddExecuted));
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
        title={failure.change ?? 'Add domain'}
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
      title="Add domain"
      width={480}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Checking cluster…' : 'Review domain'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot register domain" role="alert">
            {refusal}
          </AlertCallout>
        )}
        <TextField
          label="Apex domain"
          value={domain}
          onChange={setDomain}
          placeholder="apps.example.com"
        />
        {certs.length > 0 ? (
          <div>
            <label className="net-field-label" htmlFor={selectId}>
              Imported TLS certificate
            </label>
            <select
              id={selectId}
              className="net-select"
              value={cert}
              onChange={(e) => setCert(e.target.value)}
            >
              {certs.map((c) => (
                <option key={`${c.namespace}/${c.name}`} value={c.name}>
                  {c.name} ({c.namespace})
                </option>
              ))}
            </select>
          </div>
        ) : (
          <TextField
            label="Imported TLS certificate name"
            value={cert}
            onChange={setCert}
            placeholder="origin-tls"
          />
        )}
        <TextField
          label="Added by (optional, --added-by)"
          value={addedBy}
          onChange={setAddedBy}
          placeholder="desktop"
        />
      </div>
    </Modal>
  );
}

export function RemoveDomainModal({
  target,
  row,
  prepare = opStartDomainRemovePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly row: DomainRow;
  readonly prepare?: (args: DomainRemoveForm) => Promise<OpId>;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [force, setForce] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<{ view: PlanView; dependentApps: string[] } | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<DomainRemovePrepared>();
  const prepareRunRef = useRef(prepareRead.run);
  prepareRunRef.current = prepareRead.run;
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const initialStarted = useRef(false);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const runPrepare = useCallback(
    async (withForce: boolean) => {
      setRefusal(null);
      showFailure(null);
      setPreparing(true);
      const prepared = await prepareRunRef.current(
        () => prepare({ target, domain: row.domain, force: withForce }),
        discardIfReady,
      );
      setPreparing(false);
      if (prepared === null) return;
      if (!alive.current || scope.gone()) {
        discardIfReady(prepared);
        return;
      }
      if (prepared.prepare === 'refused') {
        setRefusal(describeNoDomainRemove(prepared.why));
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan({ view: prepared.plan, dependentApps: prepared.dependentApps });
    },
    [discardIfReady, prepare, row.domain, scope, showFailure, target],
  );

  useEffect(() => {
    if (initialStarted.current) return;
    initialStarted.current = true;
    void runPrepare(false);
  }, [runPrepare]);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan.view}
        title={`Remove domain · ${row.domain}`}
        body={
          <p style={{ margin: '0 0 10px' }}>
            {plan.dependentApps.length > 0
              ? `Forced removal: referenced by ${plan.dependentApps.join(', ')}. Certificate '${row.certRef}' stays imported.`
              : `Certificate '${row.certRef}' will stay imported in apprafter-system.`}
          </p>
        }
        confirmLabel="Remove domain"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeDomainRemoveOutcome(res as unknown as DomainRemoveExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={onClose}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? `Remove domain · ${row.domain}`}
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
      title={`Remove domain · ${row.domain}`}
      width={480}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          {refusal !== null && (
            <Button
              variant="danger"
              disabled={!force || preparing}
              onClick={() => void runPrepare(true)}
            >
              {preparing ? 'Checking…' : 'Review forced removal'}
            </Button>
          )}
        </>
      }
    >
      <div className="data-form">
        {preparing && (
          <p style={{ margin: 0 }}>Checking dependent applications for {row.domain}…</p>
        )}
        {refusal !== null && (
          <>
            <AlertCallout tone="warn" title="Domain removal blocked" role="alert">
              {refusal}
            </AlertCallout>
            <label className="data-checkbox-row">
              <input type="checkbox" checked={force} onChange={(e) => setForce(e.target.checked)} />
              Force remove this domain even while applications reference it
            </label>
          </>
        )}
      </div>
    </Modal>
  );
}

export function FirewallToggleModal({
  target,
  enable,
  prepare = opStartFirewallTogglePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly enable: boolean;
  readonly prepare?: (args: FirewallToggleForm) => Promise<OpId>;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<{ view: PlanView; clusterName: string } | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<FirewallTogglePrepared>();
  const prepareRunRef = useRef(prepareRead.run);
  prepareRunRef.current = prepareRead.run;
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    void (async () => {
      const prepared = await prepareRunRef.current(
        () => prepare({ target, enable }),
        discardIfReady,
      );
      if (!active || prepared === null) return;
      if (!alive.current || scope.gone()) {
        discardIfReady(prepared);
        return;
      }
      if (prepared.prepare === 'refused') {
        setRefusal(describeNoFirewallToggle(prepared.why));
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan({ view: prepared.plan, clusterName: prepared.clusterName });
    })();
    return () => {
      active = false;
    };
  }, [discardIfReady, enable, prepare, scope, target]);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan.view}
        title={enable ? 'Restrict HTTP/HTTPS to Cloudflare' : 'Open HTTP/HTTPS to internet'}
        body={
          <p style={{ margin: '0 0 10px' }}>
            Cluster {plan.clusterName} · SSH (22), Kubernetes API (6443), and WireGuard stay
            unchanged.
          </p>
        }
        confirmLabel={enable ? 'Restrict to Cloudflare' : 'Open to internet'}
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeFirewallOutcome(res as unknown as FirewallToggleOutcome));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={onClose}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Update origin firewall'}
        width={520}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  if (refusal !== null) {
    return (
      <Modal
        title="Cannot update origin firewall"
        width={480}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <AlertCallout tone="warn" title="Credentials required" role="alert">
          {refusal}
        </AlertCallout>
      </Modal>
    );
  }

  return (
    <Modal title="Preparing firewall change" width={420} layer="form" onClose={onClose}>
      <p style={{ margin: 0 }}>Preparing firewall rule change for {target}…</p>
    </Modal>
  );
}

export function EgressSetModal({
  target,
  profile,
  prepare = opStartEgressSetPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly profile: EgressProfile;
  readonly prepare?: (args: EgressSetForm) => Promise<OpId>;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<{ view: PlanView; gitManaged: boolean } | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<EgressSetPrepared>();
  const prepareRunRef = useRef(prepareRead.run);
  prepareRunRef.current = prepareRead.run;
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    void (async () => {
      const prepared = await prepareRunRef.current(
        () => prepare({ target, profile }),
        discardIfReady,
      );
      if (!active || prepared === null) return;
      if (!alive.current || scope.gone()) {
        discardIfReady(prepared);
        return;
      }
      if (prepared.prepare === 'platform_stack_missing') {
        setRefusal('PlatformStack default in apprafter-system was not found.');
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan({ view: prepared.plan, gitManaged: prepared.gitManaged });
    })();
    return () => {
      active = false;
    };
  }, [discardIfReady, prepare, profile, scope, target]);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan.view}
        title={`Set egress profile · ${profile}`}
        body={
          plan.gitManaged ? (
            <p style={{ margin: '0 0 10px' }}>
              Git-managed warning: PlatformStack egress is owned by Argo CD and may reconcile back
              unless updated in Git.
            </p>
          ) : undefined
        }
        confirmLabel={`Set egress to ${profile}`}
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeEgressOutcome(res as unknown as EgressSetExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={onClose}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Set egress profile'}
        width={520}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  if (refusal !== null) {
    return (
      <Modal
        title="Cannot update egress profile"
        width={480}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <AlertCallout tone="warn" title="PlatformStack missing" role="alert">
          {refusal}
        </AlertCallout>
      </Modal>
    );
  }

  return (
    <Modal title="Preparing egress profile change" width={420} layer="form" onClose={onClose}>
      <p style={{ margin: 0 }}>Checking PlatformStack managedFields on {target}…</p>
    </Modal>
  );
}
