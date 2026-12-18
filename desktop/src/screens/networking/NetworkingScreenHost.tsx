// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Networking screen (`target ip`, `target domain {list,add,remove}`, `target cert import`,
// `target firewall cloudflare-origin`, `platform egress {show,set}` — D.9 / WI-1200).
import { type ReactNode, useCallback, useMemo, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState, sortRows } from '../../components/DataTable';
import {
  ArrowsClockwiseIcon,
  CopyIcon,
  GlobeHemisphereWestIcon,
  LockSimpleIcon,
  PlusIcon,
  SealCheckIcon,
  ShieldIcon,
  TrashIcon,
  WarningCircleIcon,
} from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Tag } from '../../components/Tag';
import * as api from '../../ipc/api';
import type { CertImportForm } from '../../ipc/generated/CertImportForm';
import type { DomainAddForm } from '../../ipc/generated/DomainAddForm';
import type { DomainRemoveForm } from '../../ipc/generated/DomainRemoveForm';
import type { DomainRow } from '../../ipc/generated/DomainRow';
import type { EgressProfile } from '../../ipc/generated/EgressProfile';
import type { EgressSetForm } from '../../ipc/generated/EgressSetForm';
import type { EgressStatus } from '../../ipc/generated/EgressStatus';
import type { FirewallToggleForm } from '../../ipc/generated/FirewallToggleForm';
import type { ImportedCertRow } from '../../ipc/generated/ImportedCertRow';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NetworkingDomainsReport } from '../../ipc/generated/NetworkingDomainsReport';
import type { OpId } from '../../ipc/generated/OpId';
import type { ReadId } from '../../ipc/generated/ReadId';
import type { TargetPublicIpReport } from '../../ipc/generated/TargetPublicIpReport';
import { sectionInfo } from '../../shell/sections';
import { useCopy } from '../../state/copy';
import {
  useNetworkDomainsRead,
  useNetworkEgressRead,
  useNetworkIpRead,
} from '../../state/networking';
import { formatLocalTimestamp } from '../../state/timestamps';
import {
  DataReadGate,
  dataReadView,
  useDataReadChrome,
  useDataSectionFacts,
} from '../data/dataReadChrome';
import type { ReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import {
  AddDomainModal,
  EgressSetModal,
  FirewallToggleModal,
  ImportCertModal,
  RemoveDomainModal,
} from './NetworkingModals';
import {
  EGRESS_PROFILES,
  expiryLabel,
  expiryTone,
  type OutcomeMessage,
  publicIpSummary,
} from './networkingCopy';

export interface NetworkingScreenHostProps {
  readonly owner: ReadTabPreviewOwner;
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  readonly onOpenTarget: () => void;
  readonly onSecurity: () => void;
  readonly blocked: boolean;
  readonly readIp?: (target: string, readId: ReadId) => Promise<TargetPublicIpReport>;
  readonly readDomains?: (
    target: string,
    readId: ReadId,
  ) => Promise<LiveRead<NetworkingDomainsReport>>;
  readonly readEgress?: (target: string, readId: ReadId) => Promise<LiveRead<EgressStatus>>;
  readonly prepareDomainAdd?: (args: DomainAddForm) => Promise<OpId>;
  readonly prepareDomainRemove?: (args: DomainRemoveForm) => Promise<OpId>;
  readonly prepareCertImport?: (
    args: CertImportForm,
    certPem: string,
    keyPem: string,
  ) => Promise<OpId>;
  readonly prepareFirewallToggle?: (args: FirewallToggleForm) => Promise<OpId>;
  readonly prepareEgressSet?: (args: EgressSetForm) => Promise<OpId>;
}

export function NetworkingScreenHost({
  owner,
  live,
  onLiveChange,
  onOpenTarget,
  onSecurity,
  blocked,
  readIp = api.networkIp,
  readDomains = api.networkDomainsList,
  readEgress = api.networkEgressShow,
  prepareDomainAdd = api.opStartDomainAddPrepare,
  prepareDomainRemove = api.opStartDomainRemovePrepare,
  prepareCertImport = api.opStartCertImportPrepare,
  prepareFirewallToggle = api.opStartFirewallTogglePrepare,
  prepareEgressSet = api.opStartEgressSetPrepare,
}: NetworkingScreenHostProps): ReactNode {
  const facts = useDataSectionFacts({
    owner,
    live,
    onLiveChange,
    onOpenTarget,
    onSecurity,
    blocked,
  });
  const copy = useCopy();
  const [domainSort, setDomainSort] = useState<SortState>({
    column: 'domain',
    direction: 'ascending',
  });
  const [certSort, setCertSort] = useState<SortState>({ column: 'name', direction: 'ascending' });
  const [notice, setNotice] = useState<OutcomeMessage | null>(null);
  const [certModal, setCertModal] = useState<{ open: boolean; initial: ImportedCertRow | null }>({
    open: false,
    initial: null,
  });
  const [addDomainOpen, setAddDomainOpen] = useState(false);
  const [removingDomain, setRemovingDomain] = useState<DomainRow | null>(null);
  const [firewallToggle, setFirewallToggle] = useState<boolean | null>(null);
  const [egressTarget, setEgressTarget] = useState<EgressProfile | null>(null);

  const ipQuery = useNetworkIpRead({
    target: facts.target,
    nextReadId: facts.owner.nextReadId,
    onCancelError: facts.owner.onCancelError,
    readIp,
  });
  const domainsQuery = useNetworkDomainsRead({
    target: facts.target,
    nextReadId: facts.owner.nextReadId,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
    readDomains,
  });
  const egressQuery = useNetworkEgressRead({
    target: facts.target,
    nextReadId: facts.owner.nextReadId,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
    readEgress,
  });

  const refreshAll = useCallback(() => {
    void ipQuery.refetch();
    void domainsQuery.refetch();
    void egressQuery.refetch();
  }, [domainsQuery, egressQuery, ipQuery]);

  const handleMutationDone = useCallback(
    (msg: OutcomeMessage) => {
      setNotice(msg);
      refreshAll();
    },
    [refreshAll],
  );

  const domainsView = dataReadView(domainsQuery, facts.owner);
  const headerActions = (
    <>
      <Button
        icon={LockSimpleIcon}
        onClick={() => facts.runCommand(() => setCertModal({ open: true, initial: null }))}
      >
        Import certificate
      </Button>
      <Button
        variant="primary"
        icon={PlusIcon}
        onClick={() => facts.runCommand(() => setAddDomainOpen(true))}
      >
        Add domain
      </Button>
    </>
  );
  const chrome = useDataReadChrome(domainsQuery, facts, headerActions);

  const domainColumns = useMemo<readonly DataColumn<DomainRow>[]>(
    () => [
      {
        id: 'domain',
        header: 'Domain',
        sortValue: (r) => r.domain,
        title: (r) => `${r.domain} (*.${r.domain})`,
        cell: (r) => (
          <div className="net-domain-cell">
            <span className="data-cell-mono net-domain-primary">{r.domain}</span>
            <span className="net-domain-wild">*.{r.domain}</span>
          </div>
        ),
      },
      {
        id: 'cert',
        header: 'Certificate',
        width: '22%',
        sortValue: (r) => r.certRef,
        title: (r) => (r.certMissing ? `${r.certRef} (missing)` : r.certRef),
        cell: (r) =>
          r.certMissing ? (
            <div className="net-cert-pill">
              <StatusPill tone="warn" dot>
                <span className="net-cert-pill-text">{r.certRef} (missing)</span>
              </StatusPill>
            </div>
          ) : (
            <span className="data-cell-mono data-cell-truncate" title={r.certRef}>
              {r.certRef}
            </span>
          ),
      },
      {
        id: 'apps',
        header: 'Apps using',
        width: '20%',
        title: (r) => (r.apps !== null && r.apps.length > 0 ? r.apps.join(', ') : undefined),
        cell: (r) => {
          if (r.apps === null) return <span className="net-card-sub">Unavailable</span>;
          if (r.apps.length === 0) return <span className="net-card-sub">None</span>;
          return (
            <div className="data-chips">
              {r.apps.map((app) => (
                <span key={app} className="chip" title={app}>
                  <span className="data-chip-text">{app}</span>
                </span>
              ))}
            </div>
          );
        },
      },
      {
        id: 'added',
        header: 'Added',
        width: '175px',
        sortValue: (r) => formatLocalTimestamp(r.addedAt)?.epochMs ?? null,
        title: (r) => {
          const ts = formatLocalTimestamp(r.addedAt);
          const actor = r.addedBy !== null ? `by ${r.addedBy}` : null;
          const full = [ts?.title, actor].filter(Boolean).join(' · ');
          return full.length > 0 ? full : undefined;
        },
        cell: (r) => {
          const ts = formatLocalTimestamp(r.addedAt);
          if (ts === null && r.addedBy === null) return <span>—</span>;
          return (
            <div className="data-timestamp-cell">
              <span className="data-timestamp-main">
                {ts !== null ? ts.display : `by ${r.addedBy}`}
              </span>
              {ts !== null && r.addedBy !== null && (
                <span className="data-timestamp-sub">by {r.addedBy}</span>
              )}
            </div>
          );
        },
      },
      {
        id: 'actions',
        header: 'Actions',
        headerHidden: true,
        align: 'end',
        width: '108px',
        cell: (r) => (
          <div className="data-row-actions">
            <Button
              size={26}
              variant="danger"
              icon={TrashIcon}
              onClick={() => facts.runCommand(() => setRemovingDomain(r))}
            >
              Remove
            </Button>
          </div>
        ),
      },
    ],
    [facts],
  );

  const certColumns = useMemo<readonly DataColumn<ImportedCertRow>[]>(
    () => [
      {
        id: 'name',
        header: 'Secret',
        width: '22%',
        sortValue: (c) => c.name,
        title: (c) => c.name,
        cell: (c) => (
          <span className="data-cell-mono data-cell-truncate" title={c.name}>
            {c.name}
          </span>
        ),
      },
      {
        id: 'namespace',
        header: 'Namespace',
        width: '135px',
        sortValue: (c) => c.namespace,
        title: (c) => c.namespace,
        cell: (c) => (
          <span className="data-cell-mono data-cell-truncate" title={c.namespace}>
            {c.namespace}
          </span>
        ),
      },
      {
        id: 'sans',
        header: 'SANs',
        title: (c) => (c.sans.length > 0 ? c.sans.join('\n') : undefined),
        cell: (c) =>
          c.sans.length > 0 ? (
            <div className="net-sans-list">
              {c.sans.map((san) => (
                <span key={san} className="net-san-item data-cell-mono" title={san}>
                  {san}
                </span>
              ))}
            </div>
          ) : (
            <span>—</span>
          ),
      },
      {
        id: 'validity',
        header: 'Validity',
        width: '145px',
        sortValue: (c) => c.daysRemaining ?? -99999,
        cell: (c) => (
          <StatusPill tone={expiryTone(c.expiry)} dot>
            {expiryLabel(c.expiry, c.daysRemaining)}
          </StatusPill>
        ),
      },
      {
        id: 'domains',
        header: 'Domains',
        width: '18%',
        title: (c) => (c.domains.length > 0 ? c.domains.join(', ') : undefined),
        cell: (c) =>
          c.domains.length === 0 ? (
            <span className="net-card-sub">Unused</span>
          ) : (
            <div className="data-chips">
              {c.domains.map((d) => (
                <span key={d} className="chip" title={d}>
                  <span className="data-chip-text">{d}</span>
                </span>
              ))}
            </div>
          ),
      },
      {
        id: 'actions',
        header: 'Actions',
        headerHidden: true,
        align: 'end',
        width: '108px',
        cell: (c) => (
          <div className="data-row-actions">
            <Button
              size={26}
              icon={ArrowsClockwiseIcon}
              onClick={() => facts.runCommand(() => setCertModal({ open: true, initial: c }))}
            >
              Replace
            </Button>
          </div>
        ),
      },
    ],
    [facts],
  );

  const ipData = ipQuery.data;
  const clusterDomainsReport =
    domainsView.status === 'ready' && domainsView.value.reach.status === 'reached'
      ? domainsView.value.report
      : null;
  const localFirewallEnabled =
    ipData?.localCloudflareOrigin ?? clusterDomainsReport?.firewall.localEnabled ?? false;
  const clusterFirewallRecorded = clusterDomainsReport?.firewall.clusterRecorded ?? null;
  const firewallDrift =
    clusterFirewallRecorded !== null && clusterFirewallRecorded !== localFirewallEnabled;

  const egressReport =
    egressQuery.data?.reach.status === 'reached' ? egressQuery.data.report : null;

  const sub = sectionInfo('network').sub?.(facts.target);

  return (
    <div className="page net-page">
      <PageHeader title="Networking" size={22} sub={sub} actions={chrome.controls} />

      {notice !== null && (
        <AlertCallout
          tone={notice.ok ? 'ok' : 'warn'}
          title={notice.text}
          role="status"
          actions={
            <Button size={26} variant="ghost" onClick={() => setNotice(null)}>
              Dismiss
            </Button>
          }
        />
      )}

      <div className="net-cards">
        <section className="net-card" aria-label="Public address">
          <div className="net-card-head">
            <span className="net-card-title">
              <GlobeHemisphereWestIcon aria-hidden="true" />
              Public address
            </span>
            <Button
              size={26}
              icon={ArrowsClockwiseIcon}
              disabled={ipQuery.isFetching}
              onClick={() => facts.guardedRefresh(() => ipQuery.refetch())}
            >
              Refresh IP
            </Button>
          </div>
          {ipQuery.isPending ? (
            <p className="net-card-sub">Reading Hetzner server addresses…</p>
          ) : ipQuery.isError ? (
            <p className="net-card-sub">{facts.owner.errorOf(ipQuery.error).message}</p>
          ) : ipData?.state.status === 'ready' ? (
            <div className="net-ip-list">
              <div className="net-ip-row">
                <span className="net-ip-label">IPv4</span>
                <span className="net-ip-val">
                  {ipData.state.ipv4 ?? '—'}
                  {ipData.state.ipv4 !== null && (
                    <Button
                      size={26}
                      variant="ghost"
                      icon={CopyIcon}
                      aria-label="Copy IPv4"
                      onClick={() =>
                        copy(
                          ipData.state.status === 'ready' ? (ipData.state.ipv4 ?? '') : '',
                          'IPv4 copied',
                        )
                      }
                    />
                  )}
                </span>
              </div>
              <div className="net-ip-row">
                <span className="net-ip-label">IPv6</span>
                <span className="net-ip-val">
                  {ipData.state.ipv6 ?? '—'}
                  {ipData.state.ipv6 !== null && (
                    <Button
                      size={26}
                      variant="ghost"
                      icon={CopyIcon}
                      aria-label="Copy IPv6"
                      onClick={() =>
                        copy(
                          ipData.state.status === 'ready' ? (ipData.state.ipv6 ?? '') : '',
                          'IPv6 copied',
                        )
                      }
                    />
                  )}
                </span>
              </div>
              <span className="net-card-sub">{publicIpSummary(ipData.state)}</span>
            </div>
          ) : (
            <p className="net-card-sub">
              {ipData !== undefined ? publicIpSummary(ipData.state) : 'Unavailable'}
            </p>
          )}
        </section>

        <section className="net-card" aria-label="Origin firewall">
          <div className="net-card-head">
            <span className="net-card-title">
              <ShieldIcon aria-hidden="true" />
              Origin firewall
            </span>
            <StatusPill tone={localFirewallEnabled ? 'ok' : 'neutral'} dot>
              {localFirewallEnabled ? 'Cloudflare only' : 'Open 80 / 443'}
            </StatusPill>
          </div>
          <p className="net-card-sub">
            {localFirewallEnabled
              ? 'HTTP/HTTPS ports are restricted to Cloudflare proxy CIDRs; SSH (22) & API (6443) stay open.'
              : 'HTTP/HTTPS ports accept 0.0.0.0/0 & ::/0 directly without proxy filtering.'}
          </p>
          {firewallDrift && (
            <AlertCallout tone="warn" title="Local vs cluster drift" role="status">
              Local config says {localFirewallEnabled ? 'enabled' : 'disabled'}, while cluster
              PlatformStack records {clusterFirewallRecorded ? 'enabled' : 'disabled'}.
            </AlertCallout>
          )}
          <div className="net-card-actions">
            <Button
              size={28}
              onClick={() => facts.runCommand(() => setFirewallToggle(!localFirewallEnabled))}
            >
              {localFirewallEnabled ? 'Open to internet' : 'Restrict to Cloudflare'}
            </Button>
            {firewallDrift && (
              <Button
                size={28}
                variant="primary"
                onClick={() => facts.runCommand(() => setFirewallToggle(localFirewallEnabled))}
              >
                Re-apply current policy
              </Button>
            )}
          </div>
        </section>

        <section className="net-card" aria-label="Egress profile">
          <div className="net-card-head">
            <span className="net-card-title">
              <SealCheckIcon aria-hidden="true" />
              Egress profile
            </span>
            {egressReport !== null && !egressReport.platformStackMissing && (
              <Tag>
                {egressReport.explicit ? egressReport.profile : `${egressReport.profile} (default)`}
              </Tag>
            )}
          </div>
          {egressQuery.isPending ? (
            <p className="net-card-sub">Reading PlatformStack egress posture…</p>
          ) : egressQuery.isError ? (
            <p className="net-card-sub">{facts.owner.errorOf(egressQuery.error).message}</p>
          ) : egressReport === null ? (
            <p className="net-card-sub">Cluster egress status unavailable.</p>
          ) : egressReport.platformStackMissing ? (
            <p className="net-card-sub">
              PlatformStack default is not bootstrapped on this target.
            </p>
          ) : (
            <>
              <p className="net-card-sub">
                {EGRESS_PROFILES.find((p) => p.id === egressReport.profile)?.summary}
              </p>
              {egressReport.gitManaged && (
                <AlertCallout tone="warn" title="Git-managed in Argo CD" role="status">
                  PlatformStack egress has an Argo CD managedFields entry and may revert if changed
                  outside Git.
                </AlertCallout>
              )}
              <div className="net-card-actions">
                <div className="net-egress-pills">
                  {EGRESS_PROFILES.map((item) => (
                    <Button
                      key={item.id}
                      size={26}
                      variant={egressReport.profile === item.id ? 'primary' : 'secondary'}
                      disabled={egressReport.profile === item.id}
                      onClick={() => facts.runCommand(() => setEgressTarget(item.id))}
                    >
                      {item.label}
                    </Button>
                  ))}
                </div>
              </div>
            </>
          )}
        </section>
      </div>

      <DataReadGate
        read={domainsView}
        target={facts.target}
        lastContact={chrome.lastReadAt}
        now={facts.now}
        actions={chrome.actions}
        loadingTitle="Reading domains and certificates…"
      >
        {(report) => (
          <>
            {report.platformStackMissing ? (
              <StatePanel
                tone="neutral"
                icon={WarningCircleIcon}
                title="PlatformStack not bootstrapped"
                text={`PlatformStack default in apprafter-system was not found on ${facts.target}. Import TLS certificates once ready, or bootstrap the cluster first.`}
              />
            ) : (
              <>
                {report.missingCerts.length > 0 && (
                  <AlertCallout
                    tone="warn"
                    title="Missing referenced TLS certificates"
                    role="alert"
                    actions={
                      <Button
                        size={26}
                        onClick={() =>
                          facts.runCommand(() => setCertModal({ open: true, initial: null }))
                        }
                      >
                        Import certificate
                      </Button>
                    }
                  >
                    Registered domains reference Secret(s) not present in apprafter-system:{' '}
                    <code>{report.missingCerts.join(', ')}</code>.
                  </AlertCallout>
                )}

                <section className="card" aria-label="Registered domains">
                  <header className="card-head">
                    <h2 className="card-title">Domains</h2>
                    <p className="card-note">
                      {report.domains.length === 1
                        ? '1 apex domain'
                        : `${report.domains.length} apex domains`}
                    </p>
                  </header>
                  <div className="card-body">
                    <DataTable
                      label={`Domains on ${facts.target}`}
                      columns={domainColumns}
                      rows={sortRows(report.domains, domainColumns, domainSort)}
                      rowKey={(r) => r.domain}
                      sort={domainSort}
                      onSort={setDomainSort}
                      empty={
                        <StatePanel
                          tone="neutral"
                          icon={GlobeHemisphereWestIcon}
                          title="No registered domains"
                          text="Import a TLS certificate in apprafter-system, then register an apex domain here."
                          actions={
                            <Button
                              variant="primary"
                              icon={PlusIcon}
                              onClick={() => facts.runCommand(() => setAddDomainOpen(true))}
                            >
                              Add domain
                            </Button>
                          }
                        />
                      }
                    />
                  </div>
                </section>

                <section className="card" aria-label="Imported certificates">
                  <header className="card-head">
                    <h2 className="card-title">TLS certificates</h2>
                    <p className="card-note">
                      {report.certs.length === 1
                        ? '1 Secret in apprafter-system'
                        : `${report.certs.length} Secrets in apprafter-system`}
                    </p>
                  </header>
                  <div className="card-body">
                    <DataTable
                      label={`Imported certificates on ${facts.target}`}
                      columns={certColumns}
                      rows={sortRows(report.certs, certColumns, certSort)}
                      rowKey={(c) => `${c.namespace}/${c.name}`}
                      sort={certSort}
                      onSort={setCertSort}
                      empty={
                        <StatePanel
                          tone="neutral"
                          icon={LockSimpleIcon}
                          title="No imported certificates"
                          text="Import an Origin CA or custom RSA TLS Secret into apprafter-system without exposing key bytes."
                          actions={
                            <Button
                              variant="primary"
                              icon={LockSimpleIcon}
                              onClick={() =>
                                facts.runCommand(() => setCertModal({ open: true, initial: null }))
                              }
                            >
                              Import certificate
                            </Button>
                          }
                        />
                      }
                    />
                  </div>
                </section>
              </>
            )}
          </>
        )}
      </DataReadGate>

      {certModal.open && !facts.blocked && !facts.closed && (
        <ImportCertModal
          target={facts.target}
          initialCert={certModal.initial}
          prepare={prepareCertImport}
          onDone={handleMutationDone}
          onClose={() => setCertModal({ open: false, initial: null })}
        />
      )}

      {addDomainOpen && !facts.blocked && !facts.closed && (
        <AddDomainModal
          target={facts.target}
          certs={clusterDomainsReport?.certs ?? []}
          prepare={prepareDomainAdd}
          onDone={handleMutationDone}
          onClose={() => setAddDomainOpen(false)}
        />
      )}

      {removingDomain !== null && !facts.blocked && !facts.closed && (
        <RemoveDomainModal
          target={facts.target}
          row={removingDomain}
          prepare={prepareDomainRemove}
          onDone={handleMutationDone}
          onClose={() => setRemovingDomain(null)}
        />
      )}

      {firewallToggle !== null && !facts.blocked && !facts.closed && (
        <FirewallToggleModal
          target={facts.target}
          enable={firewallToggle}
          prepare={prepareFirewallToggle}
          onDone={handleMutationDone}
          onClose={() => setFirewallToggle(null)}
        />
      )}

      {egressTarget !== null && !facts.blocked && !facts.closed && (
        <EgressSetModal
          target={facts.target}
          profile={egressTarget}
          prepare={prepareEgressSet}
          onDone={handleMutationDone}
          onClose={() => setEgressTarget(null)}
        />
      )}
    </div>
  );
}
