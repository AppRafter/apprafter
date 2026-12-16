// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Pure copy helpers translating core networking refusals, outcomes, and expiry states (D.9 / WI-1200).
import type { Tone } from '../../components/tone';
import type { CertExpiryKind } from '../../ipc/generated/CertExpiryKind';
import type { CertImportExecuted } from '../../ipc/generated/CertImportExecuted';
import type { DomainAddExecuted } from '../../ipc/generated/DomainAddExecuted';
import type { DomainRemoveExecuted } from '../../ipc/generated/DomainRemoveExecuted';
import type { EgressProfile } from '../../ipc/generated/EgressProfile';
import type { EgressSetExecuted } from '../../ipc/generated/EgressSetExecuted';
import type { FirewallToggleOutcome } from '../../ipc/generated/FirewallToggleOutcome';
import type { NoCertImport } from '../../ipc/generated/NoCertImport';
import type { NoDomainAdd } from '../../ipc/generated/NoDomainAdd';
import type { NoDomainRemove } from '../../ipc/generated/NoDomainRemove';
import type { NoFirewallToggle } from '../../ipc/generated/NoFirewallToggle';
import type { TargetPublicIpState } from '../../ipc/generated/TargetPublicIpState';

export interface OutcomeMessage {
  readonly ok: boolean;
  readonly text: string;
}

export function expiryTone(kind: CertExpiryKind): Tone {
  switch (kind) {
    case 'ok':
      return 'ok';
    case 'near_expiry':
    case 'not_yet_valid':
      return 'warn';
    case 'expired':
      return 'err';
    case 'unknown':
      return 'neutral';
  }
}

export function expiryLabel(kind: CertExpiryKind, daysRemaining: number | null): string {
  switch (kind) {
    case 'ok':
      return daysRemaining === null ? 'Valid' : `Valid (${daysRemaining}d)`;
    case 'near_expiry':
      return daysRemaining === null ? 'Expiring soon' : `Expiring (${daysRemaining}d)`;
    case 'expired':
      return 'Expired';
    case 'not_yet_valid':
      return 'Not yet valid';
    case 'unknown':
      return 'Unknown';
  }
}

export function publicIpSummary(state: TargetPublicIpState): string {
  switch (state.status) {
    case 'ready':
      return `Hetzner server #${state.serverId}`;
    case 'not_provisioned':
      return 'Server has not been provisioned yet.';
    case 'server_missing':
      return `Recorded server #${state.serverId} was not found on Hetzner.`;
    case 'missing_credentials':
      return 'Hetzner API token is not configured for this target.';
    case 'provider_error':
      return state.message;
  }
}

export function describeNoDomainAdd(why: NoDomainAdd): string {
  switch (why.why) {
    case 'invalid_domain':
    case 'invalid_cert_name':
      return why.message;
    case 'platform_stack_missing':
      return 'PlatformStack default in apprafter-system was not found. Bootstrap the target first.';
    case 'cert_not_imported':
      return `Certificate '${why.cert}' is not imported in apprafter-system. Import it first.`;
    case 'already_registered':
      return `Domain '${why.domain}' is already registered on this target.`;
  }
}

export function describeDomainAddOutcome(out: DomainAddExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'added':
      return {
        ok: true,
        text: `Registered domain '${out.domain}' with certificate '${out.cert}'.`,
      };
    case 'platform_stack_missing':
      return { ok: false, text: 'PlatformStack default is missing on the cluster.' };
    case 'cert_not_imported':
      return {
        ok: false,
        text: `Certificate '${out.cert}' disappeared before domain registration finished.`,
      };
    case 'already_registered':
      return { ok: false, text: `Domain '${out.domain}' was already registered.` };
    case 'refused':
      return { ok: false, text: `Cluster refused update (${out.kind}).` };
    case 'unknown':
      return { ok: false, text: 'Domain update confirmation did not arrive before exit.' };
    case 'wrong_target':
      return {
        ok: false,
        text: `Selected target '${out.expected}' does not match reviewed target '${out.carried}'.`,
      };
  }
}

export function describeNoDomainRemove(why: NoDomainRemove): string {
  switch (why.why) {
    case 'platform_stack_missing':
      return 'PlatformStack default in apprafter-system was not found.';
    case 'not_registered':
      return `Domain '${why.domain}' is not registered in PlatformStack.`;
    case 'in_use':
      return `Domain '${why.domain}' is referenced by: ${why.apps.join(', ')}. Enable force remove to override.`;
    case 'apps_check_unavailable':
      return `Could not verify whether apps reference '${why.domain}'. Enable force remove to proceed anyway.`;
  }
}

export function describeDomainRemoveOutcome(out: DomainRemoveExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'removed':
      return {
        ok: true,
        text: `Removed domain '${out.domain}'. ${out.certKept ? 'TLS Secret was kept.' : ''}`.trim(),
      };
    case 'not_registered':
      return { ok: false, text: `Domain '${out.domain}' was already absent.` };
    case 'refused':
      return { ok: false, text: `Cluster refused update (${out.kind}).` };
    case 'unknown':
      return { ok: false, text: 'Domain removal confirmation did not arrive before exit.' };
    case 'wrong_target':
      return {
        ok: false,
        text: `Selected target '${out.expected}' does not match reviewed target '${out.carried}'.`,
      };
  }
}

export function describeNoCertImport(why: NoCertImport): string {
  switch (why.why) {
    case 'invalid_name':
    case 'invalid_namespace':
    case 'invalid_pem_or_mismatch':
      return why.message;
    case 'empty_certificate':
      return 'Paste or choose a PEM certificate before preparing.';
    case 'empty_key':
      return 'Paste or choose a matching private key PEM before preparing.';
    case 'expired':
      return `Certificate expired at ${why.notAfter}.`;
    case 'not_yet_valid':
      return `Certificate is not valid until ${why.notBefore}.`;
    case 'already_exists':
      return `Secret '${why.namespace}/${why.name}' already exists. Enable replace to overwrite it.`;
  }
}

export function describeCertImportOutcome(out: CertImportExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'imported':
      return {
        ok: true,
        text: `${out.replaced ? 'Replaced' : 'Imported'} certificate '${out.namespace}/${out.name}' (valid until ${out.notAfter}).`,
      };
    case 'already_exists':
      return {
        ok: false,
        text: `Secret '${out.namespace}/${out.name}' already exists without replace enabled.`,
      };
    case 'invalid_pem_or_mismatch':
      return { ok: false, text: out.message };
    case 'refused':
      return { ok: false, text: `Cluster refused apply (${out.kind}).` };
    case 'unknown':
      return { ok: false, text: 'Certificate apply confirmation did not arrive before exit.' };
    case 'wrong_target':
      return {
        ok: false,
        text: `Selected target '${out.expected}' does not match reviewed target '${out.carried}'.`,
      };
  }
}

export function describeNoFirewallToggle(why: NoFirewallToggle): string {
  switch (why.why) {
    case 'missing_credentials':
      return `Target '${why.target}' has no stored Hetzner token to update firewall rules.`;
  }
}

export function describeFirewallOutcome(out: FirewallToggleOutcome): OutcomeMessage {
  switch (out.outcome) {
    case 'reconciled': {
      const action = out.enable
        ? `Restricted tcp/80 & tcp/443 on '${out.firewallName}' to Cloudflare IPs.`
        : `Opened tcp/80 & tcp/443 on '${out.firewallName}' to 0.0.0.0/0 & ::/0.`;
      const warn = out.clusterWarning === null ? '' : ` Note: ${out.clusterWarning}`;
      return { ok: true, text: `${action}${warn}` };
    }
    case 'saved_pending_firewall': {
      const warn = out.clusterWarning === null ? '' : ` (${out.clusterWarning})`;
      return {
        ok: true,
        text: `Saved preference locally; Hetzner firewall '${out.firewallName}' was not found yet.${warn}`,
      };
    }
    case 'provider_failed': {
      const prefix = out.localSaved ? 'Saved locally, but Hetzner update failed: ' : '';
      return { ok: false, text: `${prefix}${out.message}` };
    }
    case 'wrong_target':
      return {
        ok: false,
        text: `Selected target '${out.expected}' does not match reviewed target '${out.carried}'.`,
      };
  }
}

export function describeEgressOutcome(out: EgressSetExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'applied':
      return {
        ok: true,
        text: `Updated platform egress profile to '${out.profile}'.${out.gitManaged ? ' Argo CD may overwrite this field if managed in Git.' : ''}`,
      };
    case 'refused':
      return { ok: false, text: `Cluster refused server-side apply (${out.kind}).` };
    case 'unknown':
      return { ok: false, text: 'Egress profile apply confirmation did not arrive before exit.' };
    case 'wrong_target':
      return {
        ok: false,
        text: `Selected target '${out.expected}' does not match reviewed target '${out.carried}'.`,
      };
  }
}

export const EGRESS_PROFILES: readonly {
  readonly id: EgressProfile;
  readonly label: string;
  readonly summary: string;
}[] = [
  { id: 'internet', label: 'internet', summary: 'Open outbound internet + cluster traffic' },
  { id: 'internal', label: 'internal', summary: 'Cluster + approved internal endpoints only' },
  { id: 'strict', label: 'strict', summary: 'Deny all outbound unless explicitly declared' },
];
