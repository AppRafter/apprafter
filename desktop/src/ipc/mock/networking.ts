// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Stateful in-memory mock handlers for D.9 Networking commands (`target ip`,
// `target domain {list,add,remove}`, `target cert import`,
// `target firewall cloudflare-origin`, `platform egress {show,set}`).

import type { CertImportExecuted } from '../generated/CertImportExecuted';
import type { CertImportForm } from '../generated/CertImportForm';
import type { CertImportPrepared } from '../generated/CertImportPrepared';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import type { DomainAddExecuted } from '../generated/DomainAddExecuted';
import type { DomainAddForm } from '../generated/DomainAddForm';
import type { DomainAddPrepared } from '../generated/DomainAddPrepared';
import type { DomainRemoveExecuted } from '../generated/DomainRemoveExecuted';
import type { DomainRemoveForm } from '../generated/DomainRemoveForm';
import type { DomainRemovePrepared } from '../generated/DomainRemovePrepared';
import type { DomainRow } from '../generated/DomainRow';
import type { EgressProfile } from '../generated/EgressProfile';
import type { EgressSetExecuted } from '../generated/EgressSetExecuted';
import type { EgressSetForm } from '../generated/EgressSetForm';
import type { EgressSetPrepared } from '../generated/EgressSetPrepared';
import type { EgressStatus } from '../generated/EgressStatus';
import type { FirewallToggleForm } from '../generated/FirewallToggleForm';
import type { FirewallToggleOutcome } from '../generated/FirewallToggleOutcome';
import type { FirewallTogglePrepared } from '../generated/FirewallTogglePrepared';
import type { ImportedCertRow } from '../generated/ImportedCertRow';
import type { NetworkingDomainsReport } from '../generated/NetworkingDomainsReport';
import type { PlanView } from '../generated/PlanView';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { TargetPublicIpReport } from '../generated/TargetPublicIpReport';
import type { UiError } from '../generated/UiError';
import type { Handler, MockOps } from './ops';

type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

interface StoredDomain {
  domain: string;
  certRef: string;
  apps: string[];
  addedAt: string | null;
  addedBy: string | null;
}

interface StoredCert {
  name: string;
  namespace: string;
  sans: string[];
  issuer: string | null;
  notBefore: string | null;
  notAfter: string | null;
  expiry: ImportedCertRow['expiry'];
  daysRemaining: number | null;
}

interface TargetNetworkState {
  publicIp: TargetPublicIpReport;
  platformStackMissing: boolean;
  clusterFirewallRecorded: boolean | null;
  domains: StoredDomain[];
  certs: StoredCert[];
  egressProfile: EgressProfile;
  egressExplicit: boolean;
  egressGitManaged: boolean;
}

function seedState(): Map<string, TargetNetworkState> {
  return new Map([
    [
      'prod-eu',
      {
        publicIp: {
          localCloudflareOrigin: false,
          state: {
            status: 'ready',
            serverId: 42,
            ipv4: '203.0.113.42',
            ipv6: '2001:db8:42::1',
          },
        },
        platformStackMissing: false,
        clusterFirewallRecorded: false,
        domains: [
          {
            domain: 'apps.example.com',
            certRef: 'origin-tls',
            apps: ['web-prod'],
            addedAt: '2026-10-01T12:00:00Z',
            addedBy: 'alice',
          },
        ],
        certs: [
          {
            name: 'origin-tls',
            namespace: 'apprafter-system',
            sans: ['example.com', '*.example.com', 'apps.example.com', '*.apps.example.com'],
            issuer: 'CN=Cloudflare Origin CA',
            notBefore: '2026-01-01 00:00 UTC',
            notAfter: '2029-01-01 00:00 UTC',
            expiry: 'ok',
            daysRemaining: 750,
          },
        ],
        egressProfile: 'internet',
        egressExplicit: true,
        egressGitManaged: false,
      },
    ],
    [
      'staging',
      {
        publicIp: {
          localCloudflareOrigin: true,
          state: { status: 'not_provisioned' },
        },
        platformStackMissing: false,
        clusterFirewallRecorded: false,
        domains: [
          {
            domain: 'stage.example.com',
            certRef: 'missing-stage-tls',
            apps: [],
            addedAt: '2026-11-01T09:30:00Z',
            addedBy: 'ci',
          },
        ],
        certs: [],
        egressProfile: 'internal',
        egressExplicit: true,
        egressGitManaged: true,
      },
    ],
  ]);
}

function defaultState(): TargetNetworkState {
  return {
    publicIp: {
      localCloudflareOrigin: false,
      state: { status: 'not_provisioned' },
    },
    platformStackMissing: false,
    clusterFirewallRecorded: null,
    domains: [],
    certs: [],
    egressProfile: 'internet',
    egressExplicit: false,
    egressGitManaged: false,
  };
}

const DNS_LABEL_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

function validApexDomain(domain: string): string | null {
  if (!domain) return 'Domain is empty.';
  if (domain.length > 253) return 'Domain exceeds 253 characters.';
  if (domain.startsWith('*.')) return 'Enter the apex domain without a wildcard prefix.';
  const labels = domain.split('.');
  if (labels.length < 2) return 'Domain must have at least two dot-separated labels.';
  if (!labels.every((l) => DNS_LABEL_RE.test(l))) {
    return 'Each label must match [a-z0-9-] with no leading or trailing dash.';
  }
  return null;
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null;

const asArgsRecord = (raw: unknown): Record<string, unknown> | null => {
  if (!isRecord(raw) || !isRecord(raw.args)) return null;
  return raw.args;
};

function domainAddFormOf(raw: unknown): { args: DomainAddForm } | { invalid: string } {
  const args = asArgsRecord(raw);
  if (args === null) return { invalid: 'invalid args: missing args' };
  const keys = Object.keys(args);
  if (
    keys.some((k) => k !== 'target' && k !== 'domain' && k !== 'cert' && k !== 'addedBy') ||
    typeof args.target !== 'string' ||
    typeof args.domain !== 'string' ||
    typeof args.cert !== 'string' ||
    (args.addedBy !== undefined && args.addedBy !== null && typeof args.addedBy !== 'string')
  ) {
    return { invalid: 'invalid args for op_start_domain_add_prepare' };
  }
  return {
    args: {
      target: args.target,
      domain: args.domain,
      cert: args.cert,
      addedBy: typeof args.addedBy === 'string' ? args.addedBy : null,
    },
  };
}

function domainRemoveFormOf(raw: unknown): { args: DomainRemoveForm } | { invalid: string } {
  const args = asArgsRecord(raw);
  if (args === null) return { invalid: 'invalid args: missing args' };
  const keys = Object.keys(args);
  if (
    keys.some((k) => k !== 'target' && k !== 'domain' && k !== 'force') ||
    typeof args.target !== 'string' ||
    typeof args.domain !== 'string' ||
    typeof args.force !== 'boolean'
  ) {
    return { invalid: 'invalid args for op_start_domain_remove_prepare' };
  }
  return { args: { target: args.target, domain: args.domain, force: args.force } };
}

function certImportArgsOf(
  raw: unknown,
): { args: CertImportForm; certPem: string; keyPem: string } | { invalid: string } {
  if (!isRecord(raw)) return { invalid: 'invalid args' };
  const args = asArgsRecord(raw);
  if (args === null) return { invalid: 'invalid args: missing args' };
  const keys = Object.keys(args);
  if (
    keys.some((k) => k !== 'target' && k !== 'name' && k !== 'namespace' && k !== 'replace') ||
    typeof args.target !== 'string' ||
    typeof args.name !== 'string' ||
    typeof args.namespace !== 'string' ||
    typeof args.replace !== 'boolean' ||
    typeof raw.certPem !== 'string' ||
    typeof raw.keyPem !== 'string'
  ) {
    return { invalid: 'invalid args for op_start_cert_import_prepare' };
  }
  return {
    args: {
      target: args.target,
      name: args.name,
      namespace: args.namespace,
      replace: args.replace,
    },
    certPem: raw.certPem,
    keyPem: raw.keyPem,
  };
}

function firewallToggleFormOf(raw: unknown): { args: FirewallToggleForm } | { invalid: string } {
  const args = asArgsRecord(raw);
  if (args === null) return { invalid: 'invalid args: missing args' };
  const keys = Object.keys(args);
  if (
    keys.some((k) => k !== 'target' && k !== 'enable') ||
    typeof args.target !== 'string' ||
    typeof args.enable !== 'boolean'
  ) {
    return { invalid: 'invalid args for op_start_firewall_toggle_prepare' };
  }
  return { args: { target: args.target, enable: args.enable } };
}

function egressSetFormOf(raw: unknown): { args: EgressSetForm } | { invalid: string } {
  const args = asArgsRecord(raw);
  if (args === null) return { invalid: 'invalid args: missing args' };
  const keys = Object.keys(args);
  if (
    keys.some((k) => k !== 'target' && k !== 'profile') ||
    typeof args.target !== 'string' ||
    (args.profile !== 'internet' && args.profile !== 'internal' && args.profile !== 'strict')
  ) {
    return { invalid: 'invalid args for op_start_egress_set_prepare' };
  }
  return { args: { target: args.target, profile: args.profile } };
}

function targetNotFound(target: string): UiError {
  return {
    code: CORE_ERROR_CODES.TARGET_NOT_FOUND,
    message: `target '${target}' not found`,
    help: null,
    causes: [],
    fields: {},
  };
}

export interface NetworkingMockBridge {
  readonly engine: MockOps;
  readonly live: <T>(
    args: unknown,
    answer: (target: string) => T,
    kind: string,
  ) => Promise<unknown>;
  readonly readArgs: (args: unknown) => { target: string; readId: number } | { invalid: string };
  readonly hasTarget: (target: string) => boolean;
  readonly storeRefusal: (target: string) => UiError;
  readonly trace: (kind: string, id: string) => void;
}

export function networkingHandlers(bridge: NetworkingMockBridge): Record<string, Handler> {
  const byTarget = seedState();

  const getState = (target: string): TargetNetworkState => {
    let entry = byTarget.get(target);
    if (entry === undefined) {
      entry = defaultState();
      byTarget.set(target, entry);
    }
    return entry;
  };

  const domainsReportOf = (target: string): NetworkingDomainsReport => {
    const s = getState(target);
    if (s.platformStackMissing) {
      return {
        platformStackMissing: true,
        domains: [],
        certs: [],
        missingCerts: [],
        firewall: {
          localEnabled: s.publicIp.localCloudflareOrigin,
          clusterRecorded: null,
        },
      };
    }
    const certNames = new Set(s.certs.map((c) => c.name));
    const missing = new Set<string>();
    const domains: DomainRow[] = s.domains.map((d) => {
      const certMissing = !certNames.has(d.certRef);
      if (certMissing) missing.add(d.certRef);
      return {
        domain: d.domain,
        certRef: d.certRef,
        certMissing,
        apps: [...d.apps],
        addedAt: d.addedAt,
        addedBy: d.addedBy,
      };
    });
    const certs: ImportedCertRow[] = s.certs.map((c) => ({
      name: c.name,
      namespace: c.namespace,
      sans: [...c.sans],
      issuer: c.issuer,
      notBefore: c.notBefore,
      notAfter: c.notAfter,
      expiry: c.expiry,
      daysRemaining: c.daysRemaining,
      domains: s.domains.filter((d) => d.certRef === c.name).map((d) => d.domain),
    }));
    return {
      platformStackMissing: false,
      domains,
      certs,
      missingCerts: [...missing].sort(),
      firewall: {
        localEnabled: s.publicIp.localCloudflareOrigin,
        clusterRecorded: s.clusterFirewallRecorded,
      },
    };
  };

  const egressReportOf = (target: string): EgressStatus => {
    const s = getState(target);
    return {
      platformStackMissing: s.platformStackMissing,
      profile: s.egressProfile,
      explicit: s.egressExplicit,
      gitManaged: s.egressGitManaged,
    };
  };

  const startPreparedOp = (
    target: string,
    title: string,
    run: (target: string) => JsonValue,
  ): number => {
    const opId = bridge.engine.startRead(`network · ${target}`, target, {
      end: () => {
        if (!bridge.hasTarget(target)) {
          return { error: bridge.storeRefusal(target) };
        }
        return { result: run(target) };
      },
    });
    bridge.trace(title, String(opId));
    return opId;
  };

  const holdPlan = (
    target: string,
    review: Review,
    destructive: boolean,
    execute: () => JsonValue,
  ): PlanView =>
    bridge.engine.registerPlan(
      review,
      {
        end: () => {
          if (!bridge.hasTarget(target)) {
            return { error: targetNotFound(target) };
          }
          return { result: execute() };
        },
      },
      destructive ? 'os' : undefined,
    );

  return {
    network_ip: (args) => {
      const parsed = bridge.readArgs(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      bridge.trace('network-ip', String(parsed.readId));
      if (!bridge.hasTarget(parsed.target)) {
        return Promise.reject(bridge.storeRefusal(parsed.target));
      }
      return Promise.resolve(structuredClone(getState(parsed.target).publicIp));
    },

    network_domains_list: (args) =>
      bridge.live(args, (target) => domainsReportOf(target), 'network-domains-list'),

    network_egress_show: (args) =>
      bridge.live(args, (target) => egressReportOf(target), 'network-egress-show'),

    op_start_domain_add_prepare: (raw) => {
      const parsed = domainAddFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, domain: rawDomain, cert: rawCert } = parsed.args;
      const domain = rawDomain.trim();
      const cert = rawCert.trim();
      return startPreparedOp(target, 'domain-add-prepare', () => {
        const domainErr = validApexDomain(domain);
        if (domainErr !== null) {
          const refused: DomainAddPrepared = {
            prepare: 'refused',
            why: { why: 'invalid_domain', domain, message: domainErr },
          };
          return refused as unknown as JsonValue;
        }
        if (!DNS_LABEL_RE.test(cert)) {
          const refused: DomainAddPrepared = {
            prepare: 'refused',
            why: {
              why: 'invalid_cert_name',
              cert,
              message: 'Certificate name must match lowercase DNS-1123 label rules.',
            },
          };
          return refused as unknown as JsonValue;
        }
        const s = getState(target);
        if (!s.certs.some((c) => c.name === cert)) {
          const refused: DomainAddPrepared = {
            prepare: 'refused',
            why: { why: 'cert_not_imported', cert },
          };
          return refused as unknown as JsonValue;
        }
        if (s.platformStackMissing) {
          const refused: DomainAddPrepared = {
            prepare: 'refused',
            why: { why: 'platform_stack_missing' },
          };
          return refused as unknown as JsonValue;
        }
        if (s.domains.some((d) => d.domain === domain)) {
          const refused: DomainAddPrepared = {
            prepare: 'refused',
            why: { why: 'already_registered', domain },
          };
          return refused as unknown as JsonValue;
        }
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Add domain · ${domain}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `Registers apex + *.${domain} using imported cert '${cert}'`,
              },
            ],
          },
          false,
          () => {
            s.domains.push({
              domain,
              certRef: cert,
              apps: [],
              addedAt: '2026-12-08T12:00:00Z',
              addedBy: 'desktop',
            });
            const out: DomainAddExecuted = { outcome: 'added', domain, cert };
            return out as unknown as JsonValue;
          },
        );
        const ready: DomainAddPrepared = { prepare: 'ready', domain, cert, plan };
        return ready as unknown as JsonValue;
      });
    },

    op_start_domain_remove_prepare: (raw) => {
      const parsed = domainRemoveFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, domain: rawDomain, force } = parsed.args;
      const domain = rawDomain.trim();
      return startPreparedOp(target, 'domain-remove-prepare', () => {
        const s = getState(target);
        if (s.platformStackMissing) {
          const refused: DomainRemovePrepared = {
            prepare: 'refused',
            why: { why: 'platform_stack_missing' },
          };
          return refused as unknown as JsonValue;
        }
        const idx = s.domains.findIndex((d) => d.domain === domain);
        const entry = idx >= 0 ? s.domains[idx] : undefined;
        if (entry === undefined) {
          const refused: DomainRemovePrepared = {
            prepare: 'refused',
            why: { why: 'not_registered', domain },
          };
          return refused as unknown as JsonValue;
        }
        if (entry.apps.length > 0 && !force) {
          const refused: DomainRemovePrepared = {
            prepare: 'refused',
            why: { why: 'in_use', domain, apps: [...entry.apps] },
          };
          return refused as unknown as JsonValue;
        }
        const plan = holdPlan(
          target,
          {
            class: 'destructive',
            title: `Remove domain · ${domain}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `Removes '${domain}' from gateway.allowedDomains; certificate stays imported.`,
              },
            ],
          },
          true,
          () => {
            const currentIdx = s.domains.findIndex((d) => d.domain === domain);
            if (currentIdx < 0) {
              const out: DomainRemoveExecuted = { outcome: 'not_registered', domain };
              return out as unknown as JsonValue;
            }
            s.domains.splice(currentIdx, 1);
            const out: DomainRemoveExecuted = { outcome: 'removed', domain, certKept: true };
            return out as unknown as JsonValue;
          },
        );
        const ready: DomainRemovePrepared = {
          prepare: 'ready',
          dependentApps: [...entry.apps],
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_cert_import_prepare: (raw) => {
      const parsed = certImportArgsOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, name: rawName, namespace: rawNs, replace } = parsed.args;
      const name = rawName.trim();
      const namespace = rawNs.trim();
      const certPem = parsed.certPem.trim();
      const keyPem = parsed.keyPem.trim();
      return startPreparedOp(target, 'cert-import-prepare', () => {
        if (!DNS_LABEL_RE.test(name)) {
          const refused: CertImportPrepared = {
            prepare: 'refused',
            why: {
              why: 'invalid_name',
              name,
              message: 'Certificate name must be a DNS-1123 label.',
            },
          };
          return refused as unknown as JsonValue;
        }
        if (!DNS_LABEL_RE.test(namespace)) {
          const refused: CertImportPrepared = {
            prepare: 'refused',
            why: {
              why: 'invalid_namespace',
              namespace,
              message: 'Namespace must be a DNS-1123 label.',
            },
          };
          return refused as unknown as JsonValue;
        }
        if (!certPem) {
          const refused: CertImportPrepared = {
            prepare: 'refused',
            why: { why: 'empty_certificate' },
          };
          return refused as unknown as JsonValue;
        }
        if (!keyPem) {
          const refused: CertImportPrepared = { prepare: 'refused', why: { why: 'empty_key' } };
          return refused as unknown as JsonValue;
        }
        if (!certPem.includes('BEGIN CERTIFICATE') || !keyPem.includes('PRIVATE KEY')) {
          const refused: CertImportPrepared = {
            prepare: 'refused',
            why: {
              why: 'invalid_pem_or_mismatch',
              message: 'Certificate and private key must be valid PEM blocks.',
            },
          };
          return refused as unknown as JsonValue;
        }
        const s = getState(target);
        const existingIdx = s.certs.findIndex((c) => c.name === name && c.namespace === namespace);
        if (existingIdx >= 0 && !replace) {
          const refused: CertImportPrepared = {
            prepare: 'refused',
            why: { why: 'already_exists', name, namespace },
          };
          return refused as unknown as JsonValue;
        }
        const sans = ['example.com', '*.example.com'];
        const notAfter = '2029-12-31 00:00 UTC';
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `${replace ? 'Replace' : 'Import'} certificate · ${name}`,
            target,
            changes: [
              {
                kind: 'Secret',
                object: `${namespace}/${name}`,
                action: replace ? 'update' : 'create',
                detail: `SANs: ${sans.join(', ')} · valid until ${notAfter}`,
              },
            ],
          },
          false,
          () => {
            const next: StoredCert = {
              name,
              namespace,
              sans,
              issuer: 'CN=Imported Mock CA',
              notBefore: '2026-01-01 00:00 UTC',
              notAfter,
              expiry: 'ok',
              daysRemaining: 900,
            };
            const idx = s.certs.findIndex((c) => c.name === name && c.namespace === namespace);
            if (idx >= 0) s.certs[idx] = next;
            else s.certs.push(next);
            const out: CertImportExecuted = {
              outcome: 'imported',
              name,
              namespace,
              replaced: replace,
              sans,
              notAfter,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: CertImportPrepared = {
          prepare: 'ready',
          sans,
          notAfter,
          expiryWarning: null,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_firewall_toggle_prepare: (raw) => {
      const parsed = firewallToggleFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, enable } = parsed.args;
      return startPreparedOp(target, 'firewall-toggle-prepare', () => {
        const s = getState(target);
        if (s.publicIp.state.status === 'missing_credentials') {
          const refused: FirewallTogglePrepared = {
            prepare: 'refused',
            why: { why: 'missing_credentials', target },
          };
          return refused as unknown as JsonValue;
        }
        const clusterName = `${target}-cluster`;
        const fwName = `${clusterName}-fw`;
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: enable
              ? `Restrict 80 / 443 to Cloudflare · ${fwName}`
              : `Open 80 / 443 to internet · ${fwName}`,
            target,
            changes: [
              {
                kind: 'Hetzner Firewall + PlatformStack',
                object: fwName,
                action: 'update',
                detail: enable
                  ? 'Restricts tcp/80 + tcp/443 to Cloudflare CIDRs.'
                  : 'Restores 0.0.0.0/0 and ::/0 on tcp/80 + tcp/443.',
              },
            ],
          },
          false,
          () => {
            s.publicIp = { ...s.publicIp, localCloudflareOrigin: enable };
            s.clusterFirewallRecorded = s.platformStackMissing ? null : enable;
            const out: FirewallToggleOutcome = {
              outcome: 'reconciled',
              enable,
              clusterName,
              firewallName: fwName,
              clusterRecorded: !s.platformStackMissing,
              clusterWarning: s.platformStackMissing ? 'PlatformStack missing on cluster.' : null,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: FirewallTogglePrepared = {
          prepare: 'ready',
          enable,
          clusterName,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_egress_set_prepare: (raw) => {
      const parsed = egressSetFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, profile } = parsed.args;
      return startPreparedOp(target, 'egress-set-prepare', () => {
        const s = getState(target);
        if (s.platformStackMissing) {
          const missing: EgressSetPrepared = { prepare: 'platform_stack_missing' };
          return missing as unknown as JsonValue;
        }
        const gitManaged = s.egressGitManaged;
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Set egress profile · ${profile}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `Sets spec.network.egress.profile=${profile}.`,
              },
            ],
          },
          false,
          () => {
            s.egressProfile = profile;
            s.egressExplicit = true;
            const out: EgressSetExecuted = {
              outcome: 'applied',
              profile,
              gitManaged,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: EgressSetPrepared = {
          prepare: 'ready',
          profile,
          gitManaged,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },
  };
}
