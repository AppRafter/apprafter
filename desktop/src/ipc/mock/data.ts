// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Mock handlers and stateful in-memory fixtures for the Data screen (D.8).
import type { BoundClaimRef } from '../generated/BoundClaimRef';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import type { DbCreateExecuted } from '../generated/DbCreateExecuted';
import type { DbCreateForm } from '../generated/DbCreateForm';
import type { DbCreatePrepared } from '../generated/DbCreatePrepared';
import type { DbRemoveExecuted } from '../generated/DbRemoveExecuted';
import type { DbRemoveForm } from '../generated/DbRemoveForm';
import type { DbRemovePrepared } from '../generated/DbRemovePrepared';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import type { NamedSharedDatabase } from '../generated/NamedSharedDatabase';
import type { NamedSharedVolume } from '../generated/NamedSharedVolume';
import type { NamedSourceCredential } from '../generated/NamedSourceCredential';
import type { PlanView } from '../generated/PlanView';
import type { RepoCredsAddExecuted } from '../generated/RepoCredsAddExecuted';
import type { RepoCredsAddForm } from '../generated/RepoCredsAddForm';
import type { RepoCredsAddPrepared } from '../generated/RepoCredsAddPrepared';
import type { RepoCredsRemoveExecuted } from '../generated/RepoCredsRemoveExecuted';
import type { RepoCredsRemoveForm } from '../generated/RepoCredsRemoveForm';
import type { RepoCredsRemovePrepared } from '../generated/RepoCredsRemovePrepared';
import type { RepoCredsRotateExecuted } from '../generated/RepoCredsRotateExecuted';
import type { RepoCredsRotateForm } from '../generated/RepoCredsRotateForm';
import type { RepoCredsRotatePrepared } from '../generated/RepoCredsRotatePrepared';
import type { SealedSecretRow } from '../generated/SealedSecretRow';
import type { SecretRemoveExecuted } from '../generated/SecretRemoveExecuted';
import type { SecretRemoveForm } from '../generated/SecretRemoveForm';
import type { SecretRemovePrepared } from '../generated/SecretRemovePrepared';
import type { SecretSealExecuted } from '../generated/SecretSealExecuted';
import type { SecretSealForm } from '../generated/SecretSealForm';
import type { SecretSealPrepared } from '../generated/SecretSealPrepared';
import type { SharedDatabaseDetail } from '../generated/SharedDatabaseDetail';
import type { SharedDatabaseRow } from '../generated/SharedDatabaseRow';
import type { SharedVolumeDetail } from '../generated/SharedVolumeDetail';
import type { SharedVolumeRow } from '../generated/SharedVolumeRow';
import type { SourceCredentialCondition } from '../generated/SourceCredentialCondition';
import type { SourceCredentialDetail } from '../generated/SourceCredentialDetail';
import type { SourceCredentialRow } from '../generated/SourceCredentialRow';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { UiError } from '../generated/UiError';
import type { VolumeCreateExecuted } from '../generated/VolumeCreateExecuted';
import type { VolumeCreateForm } from '../generated/VolumeCreateForm';
import type { VolumeCreatePrepared } from '../generated/VolumeCreatePrepared';
import type { VolumeRemoveExecuted } from '../generated/VolumeRemoveExecuted';
import type { VolumeRemoveForm } from '../generated/VolumeRemoveForm';
import type { VolumeRemovePrepared } from '../generated/VolumeRemovePrepared';
import type { Handler, MockOps } from './ops';

type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

interface StoredDb {
  namespace: string;
  name: string;
  dbType: string;
  size: string | null;
  extensions: string[];
  persistent: boolean | null;
  ready: boolean;
  refCount: number;
  backing: string;
  boundApps: string[];
  boundClaims: BoundClaimRef[];
  notReadyReason: string | null;
  notReadyMessage: string | null;
}

const seedDatabases = (): Map<string, StoredDb[]> =>
  new Map([
    [
      'prod-eu',
      [
        {
          namespace: 'shop',
          name: 'orders-db',
          dbType: 'pg',
          size: 'medium',
          extensions: ['pgvector'],
          persistent: null,
          ready: true,
          refCount: 2,
          backing: 'cluster:orders-db-pg',
          boundApps: ['shop-api', 'shop-worker'],
          boundClaims: [
            {
              claimName: 'shop-api-pg',
              namespace: 'shop',
              workload: 'api',
              registration: 'api-prod',
              project: 'apps',
            },
            {
              claimName: 'shop-worker-pg',
              namespace: 'shop',
              workload: 'worker',
              registration: 'api-prod',
              project: 'apps',
            },
          ],
          notReadyReason: null,
          notReadyMessage: null,
        },
        {
          namespace: 'shop',
          name: 'session-cache',
          dbType: 'redis',
          size: 'small',
          extensions: [],
          persistent: true,
          ready: true,
          refCount: 0,
          backing: 'deploy:session-cache',
          boundApps: [],
          boundClaims: [],
          notReadyReason: null,
          notReadyMessage: null,
        },
      ],
    ],
    [
      'staging',
      [
        {
          namespace: 'default',
          name: 'preview-db',
          dbType: 'pg',
          size: 'small',
          extensions: [],
          persistent: null,
          ready: false,
          refCount: 0,
          backing: 'pending',
          boundApps: [],
          boundClaims: [],
          notReadyReason: 'Provisioning',
          notReadyMessage: 'Waiting for CloudNativePG cluster primary pod.',
        },
      ],
    ],
  ]);

const rowOf = (db: StoredDb): SharedDatabaseRow => ({
  namespace: db.namespace,
  name: db.name,
  dbType: db.dbType,
  size: db.size,
  extensions: [...db.extensions],
  persistent: db.persistent,
  ready: db.ready,
  refCount: db.refCount,
  backing: db.backing,
  boundApps: [...db.boundApps],
  boundClaims: db.boundClaims.map((c) => ({ ...c })),
});

const detailOf = (db: StoredDb): SharedDatabaseDetail => ({
  namespace: db.namespace,
  name: db.name,
  dbType: db.dbType,
  size: db.size,
  extensions: [...db.extensions],
  persistent: db.persistent,
  ready: db.ready,
  refCount: db.refCount,
  backing: db.backing,
  boundApps: [...db.boundApps],
  boundClaims: db.boundClaims.map((c) => ({ ...c })),
  extensionUnavailable: null,
  notReadyReason: db.notReadyReason,
  notReadyMessage: db.notReadyMessage,
});

const DNS_1123 = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;
const SIZE_RE = /^[1-9][0-9]*(Ki|Mi|Gi|Ti|Pi|Ei|k|M|G|T|P|E)?$/;

interface StoredVolume {
  namespace: string;
  name: string;
  size: string;
  ready: boolean;
  refCount: number;
  pvcRef: string | null;
  usedBytes: number | null;
  capacityBytes: number | null;
  capacityScope: string | null;
  capacityWarning: string | null;
  boundApps: string[];
  boundClaims: BoundClaimRef[];
}

const seedVolumes = (): Map<string, StoredVolume[]> =>
  new Map([
    [
      'prod-eu',
      [
        {
          namespace: 'media',
          name: 'uploads',
          size: '20Gi',
          ready: true,
          refCount: 1,
          pvcRef: 'media/pvc-uploads',
          usedBytes: 42_949_672_960,
          capacityBytes: 53_687_091_200,
          capacityScope: 'host',
          capacityWarning: 'Host disk is above 80% — shared local-path filesystem.',
          boundApps: ['cms-web'],
          boundClaims: [
            {
              claimName: 'web-shared-disk-uploads',
              namespace: 'media',
              workload: 'web',
              registration: 'web-prod',
              project: 'apps',
            },
          ],
        },
        {
          namespace: 'media',
          name: 'exports',
          size: '5Gi',
          ready: true,
          refCount: 0,
          pvcRef: 'media/pvc-exports',
          usedBytes: 1_073_741_824,
          capacityBytes: 5_368_709_120,
          capacityScope: 'volume',
          capacityWarning: null,
          boundApps: [],
          boundClaims: [],
        },
      ],
    ],
    [
      'staging',
      [
        {
          namespace: 'default',
          name: 'preview-cache',
          size: '2Gi',
          ready: true,
          refCount: 0,
          pvcRef: 'default/pvc-preview-cache',
          usedBytes: null,
          capacityBytes: null,
          capacityScope: null,
          capacityWarning: null,
          boundApps: [],
          boundClaims: [],
        },
      ],
    ],
  ]);

const volumeRowOf = (v: StoredVolume): SharedVolumeRow => ({
  namespace: v.namespace,
  name: v.name,
  size: v.size,
  ready: v.ready,
  refCount: v.refCount,
  pvcRef: v.pvcRef,
  usedBytes: v.usedBytes,
  capacityBytes: v.capacityBytes,
  capacityScope: v.capacityScope,
  capacityWarning: v.capacityWarning,
  boundApps: [...v.boundApps],
  boundClaims: v.boundClaims.map((c) => ({ ...c })),
});

const volumeDetailOf = (v: StoredVolume): SharedVolumeDetail => ({
  ...volumeRowOf(v),
});

const volumeCreateArgsOf = (args: unknown): { args: VolumeCreateForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the volume create form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter(
    (key) => !['target', 'name', 'namespace', 'size'].includes(key),
  );
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.name !== 'string' ||
    typeof f.namespace !== 'string' ||
    typeof f.size !== 'string'
  ) {
    return { invalid: 'invalid args "args": missing volume create fields' };
  }
  return {
    args: { target: f.target, name: f.name, namespace: f.namespace, size: f.size },
  };
};

const volumeRemoveArgsOf = (args: unknown): { args: VolumeRemoveForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the volume remove form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter((key) => !['target', 'namespace', 'name'].includes(key));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.namespace !== 'string' ||
    typeof f.name !== 'string'
  ) {
    return { invalid: 'invalid args "args": target, namespace and name are required' };
  }
  return { args: { target: f.target, namespace: f.namespace, name: f.name } };
};

const dbCreateArgsOf = (args: unknown): { args: DbCreateForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the db create form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const allowed = ['target', 'name', 'namespace', 'dbType', 'size', 'extensions', 'persistent'];
  const extra = Object.keys(f).filter((key) => !allowed.includes(key));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.name !== 'string' ||
    typeof f.namespace !== 'string' ||
    typeof f.dbType !== 'string' ||
    (f.size !== null && f.size !== undefined && typeof f.size !== 'string') ||
    !Array.isArray(f.extensions) ||
    !f.extensions.every((item) => typeof item === 'string') ||
    typeof f.persistent !== 'boolean'
  ) {
    return { invalid: 'invalid args "args": missing or invalid db create fields' };
  }
  return {
    args: {
      target: f.target,
      name: f.name,
      namespace: f.namespace,
      dbType: f.dbType,
      size: typeof f.size === 'string' ? f.size : null,
      extensions: f.extensions,
      persistent: f.persistent,
    },
  };
};

const dbRemoveArgsOf = (args: unknown): { args: DbRemoveForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the db remove form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter((key) => !['target', 'namespace', 'name'].includes(key));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.namespace !== 'string' ||
    typeof f.name !== 'string'
  ) {
    return { invalid: 'invalid args "args": target, namespace and name are required' };
  }
  return { args: { target: f.target, namespace: f.namespace, name: f.name } };
};

interface StoredSecret {
  namespace: string;
  name: string;
  keys: string[];
  sealedAt: string | null;
  sealedBy: string | null;
  consumerApps: string[] | null;
}

const seedSecrets = (): Map<string, StoredSecret[]> =>
  new Map([
    [
      'prod-eu',
      [
        {
          namespace: 'shop',
          name: 'app-env',
          keys: ['DATABASE_URL', 'STRIPE_KEY'],
          sealedAt: '2026-12-07T18:00:00Z',
          sealedBy: 'apprafter-desktop',
          consumerApps: ['shop-api'],
        },
        {
          namespace: 'shop',
          name: 'worker-env',
          keys: ['QUEUE_TOKEN'],
          sealedAt: '2026-12-06T09:30:00Z',
          sealedBy: 'apprafter-cli',
          consumerApps: [],
        },
      ],
    ],
    [
      'staging',
      [
        {
          namespace: 'default',
          name: 'preview-env',
          keys: ['API_TOKEN'],
          sealedAt: '2026-12-05T12:15:00Z',
          sealedBy: 'apprafter-cli',
          consumerApps: [],
        },
      ],
    ],
  ]);

const secretRowOf = (s: StoredSecret): SealedSecretRow => ({
  namespace: s.namespace,
  name: s.name,
  keys: [...s.keys].sort(),
  sealedAt: s.sealedAt,
  sealedBy: s.sealedBy,
  consumerApps: s.consumerApps === null ? null : [...s.consumerApps],
});

const SECRET_KEY_RE = /^[-._a-zA-Z0-9]+$/;

const secretSealArgsOf = (args: unknown): { args: SecretSealForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the secret seal form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const allowed = [
    'target',
    'namespace',
    'name',
    'entries',
    'createNamespace',
    'secretType',
    'stdoutOnly',
  ];
  const extra = Object.keys(f).filter((key) => !allowed.includes(key));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.namespace !== 'string' ||
    typeof f.name !== 'string' ||
    typeof f.createNamespace !== 'boolean' ||
    (f.secretType !== undefined && typeof f.secretType !== 'string') ||
    (f.stdoutOnly !== undefined && typeof f.stdoutOnly !== 'boolean') ||
    !Array.isArray(f.entries)
  ) {
    return { invalid: 'invalid args "args": missing or invalid secret seal fields' };
  }
  const entries: { key: string; value: string }[] = [];
  for (const item of f.entries) {
    if (typeof item !== 'object' || item === null || Array.isArray(item)) {
      return { invalid: 'invalid args "args.entries": object entries required' };
    }
    const rec = item as Record<string, unknown>;
    const eExtra = Object.keys(rec).filter((k) => k !== 'key' && k !== 'value');
    if (eExtra.length > 0) {
      return { invalid: `invalid args "args.entries[].${eExtra[0]}": an unknown field` };
    }
    if (typeof rec.key !== 'string' || typeof rec.value !== 'string') {
      return { invalid: 'invalid args "args.entries": key and value strings required' };
    }
    entries.push({ key: rec.key, value: rec.value });
  }
  return {
    args: {
      target: f.target,
      namespace: f.namespace,
      name: f.name,
      entries,
      createNamespace: f.createNamespace,
      ...(typeof f.secretType === 'string' ? { secretType: f.secretType } : {}),
      ...(typeof f.stdoutOnly === 'boolean' ? { stdoutOnly: f.stdoutOnly } : {}),
    },
  };
};

const secretRemoveArgsOf = (args: unknown): { args: SecretRemoveForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the secret remove form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter((key) => !['target', 'namespace', 'name'].includes(key));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.namespace !== 'string' ||
    typeof f.name !== 'string'
  ) {
    return { invalid: 'invalid args "args": target, namespace and name are required' };
  }
  return { args: { target: f.target, namespace: f.namespace, name: f.name } };
};

interface StoredRepoCred {
  name: string;
  namespace: string;
  repoPrefixes: string[];
  registryHosts: string[];
  status: string;
  authType: string;
  username: string;
  materialRef: string;
  conditions: SourceCredentialCondition[];
  dependentApps: string[];
}

const seedRepoCreds = (): Map<string, StoredRepoCred[]> =>
  new Map([
    [
      'prod-eu',
      [
        {
          name: 'gh-acme',
          namespace: 'apprafter-system',
          repoPrefixes: ['github.com/acme/'],
          registryHosts: ['ghcr.io/acme/'],
          status: 'git:True registry:True',
          authType: 'pat',
          username: 'git',
          materialRef: 'srccred-gh-acme-material',
          conditions: [
            {
              kind: 'GitPresent',
              status: 'True',
              reason: 'Reconciled',
              message: 'Derived Argo CD repo-cred secret ready.',
            },
            {
              kind: 'RegistryPresent',
              status: 'True',
              reason: 'Reconciled',
              message: 'Derived image pull-secret ready for ghcr.io/acme/.',
            },
          ],
          dependentApps: ['shop-prod'],
        },
        {
          name: 'gitlab-tools',
          namespace: 'apprafter-system',
          repoPrefixes: ['gitlab.com/tools/'],
          registryHosts: [],
          status: 'git:True',
          authType: 'pat',
          username: 'deploy',
          materialRef: 'srccred-gitlab-tools-material',
          conditions: [
            {
              kind: 'GitPresent',
              status: 'True',
              reason: 'Reconciled',
              message: 'Derived Argo CD repo-cred secret ready.',
            },
          ],
          dependentApps: [],
        },
      ],
    ],
    ['staging', []],
  ]);

const credRowOf = (c: StoredRepoCred): SourceCredentialRow => ({
  name: c.name,
  namespace: c.namespace,
  repoPrefixes: [...c.repoPrefixes],
  registryHosts: [...c.registryHosts],
  status: c.status,
  authType: c.authType,
  username: c.username,
});

const credDetailOf = (c: StoredRepoCred): SourceCredentialDetail => ({
  ...credRowOf(c),
  materialRef: c.materialRef,
  conditions: c.conditions.map((cond) => ({ ...cond })),
});

const normalizeGitPrefix = (raw: string): string => {
  const trimmed = raw.trim();
  const idx = trimmed.indexOf('://');
  const noScheme = idx >= 0 ? trimmed.slice(idx + 3) : trimmed;
  return `${noScheme.replace(/\/+$/, '')}/`;
};

const inferRegistryHost = (gitPrefix: string): string | null => {
  if (!gitPrefix.startsWith('github.com/')) return null;
  const org = gitPrefix.slice('github.com/'.length).split('/')[0];
  if (!org) return null;
  return `ghcr.io/${org.toLowerCase()}/`;
};

const validateRepoCredToken = (
  token: string,
  authType: string,
  skipValidation: boolean,
): { empty?: boolean; error?: string } => {
  if (token.length === 0) return { empty: true, error: 'Token cannot be empty.' };
  if (skipValidation) return {};
  if (/\s/.test(token)) {
    return { error: 'Token cannot contain whitespace; check for copied spaces or newlines.' };
  }
  if (authType === 'basic') return {};
  if (token.startsWith('github_pat_')) {
    if (token.length < 80) {
      return {
        error: `GitHub fine-grained PAT length ${token.length} is too short — expected 80+ characters. Enable "Skip token format validation" if you are sure it is valid.`,
      };
    }
    return {};
  }
  if (token.startsWith('ghp_')) {
    if (token.length !== 40) {
      return {
        error: `GitHub classic PAT length ${token.length} != 40 (expected 'ghp_' + 36 alphanumeric characters).`,
      };
    }
    return {};
  }
  if (token.startsWith('glpat-')) {
    if (token.length < 20) {
      return {
        error: `GitLab PAT length ${token.length} is too short — expected 'glpat-' + 20+ characters.`,
      };
    }
    return {};
  }
  if (token.length < 20) {
    return {
      error: `Token shape not recognised and length ${token.length} < 20. Enable "Skip token format validation" for custom self-hosted providers.`,
    };
  }
  return {};
};

const repoCredsAddArgsOf = (
  args: unknown,
): { args: RepoCredsAddForm; token: string } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown; token?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the repo creds add form is required' };
  }
  if (typeof a.token !== 'string') {
    return { invalid: 'invalid args "token": a string token is required' };
  }
  const f = a.args as Record<string, unknown>;
  const allowed = ['target', 'name', 'urlPrefix', 'authType', 'username', 'skipValidation'];
  const extra = Object.keys(f).filter((k) => !allowed.includes(k));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.name !== 'string' ||
    typeof f.urlPrefix !== 'string' ||
    typeof f.authType !== 'string' ||
    typeof f.username !== 'string' ||
    typeof f.skipValidation !== 'boolean'
  ) {
    return { invalid: 'invalid args "args": missing or invalid repo creds add fields' };
  }
  return {
    args: {
      target: f.target,
      name: f.name,
      urlPrefix: f.urlPrefix,
      authType: f.authType,
      username: f.username,
      skipValidation: f.skipValidation,
    },
    token: a.token,
  };
};

const repoCredsRotateArgsOf = (
  args: unknown,
): { args: RepoCredsRotateForm; token: string } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown; token?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the repo creds rotate form is required' };
  }
  if (typeof a.token !== 'string') {
    return { invalid: 'invalid args "token": a string token is required' };
  }
  const f = a.args as Record<string, unknown>;
  const allowed = ['target', 'name', 'skipValidation'];
  const extra = Object.keys(f).filter((k) => !allowed.includes(k));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.name !== 'string' ||
    typeof f.skipValidation !== 'boolean'
  ) {
    return { invalid: 'invalid args "args": missing or invalid repo creds rotate fields' };
  }
  return {
    args: {
      target: f.target,
      name: f.name,
      skipValidation: f.skipValidation,
    },
    token: a.token,
  };
};

const repoCredsRemoveArgsOf = (
  args: unknown,
): { args: RepoCredsRemoveForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the repo creds remove form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const allowed = ['target', 'name', 'force'];
  const extra = Object.keys(f).filter((k) => !allowed.includes(k));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (
    typeof f.target !== 'string' ||
    f.target.length === 0 ||
    typeof f.name !== 'string' ||
    typeof f.force !== 'boolean'
  ) {
    return { invalid: 'invalid args "args": target, name and force are required' };
  }
  return { args: { target: f.target, name: f.name, force: f.force } };
};

export interface DataMockContext {
  readonly engine: MockOps;
  readonly live: (
    args: unknown,
    answer: (target: string) => unknown,
    kind: string,
  ) => Promise<unknown>;
  readonly liveNamed: (
    args: unknown,
    answer: (target: string, namespace: string, name: string) => unknown,
    kind: string,
  ) => Promise<unknown>;
  readonly liveByName: (
    args: unknown,
    answer: (target: string, name: string) => unknown,
    kind: string,
  ) => Promise<unknown>;
  readonly hasTarget: (target: string) => boolean;
  readonly storeRefusal: (target: string) => UiError;
  readonly trace: (kind: string, id: string) => void;
}

export function dataHandlers(ctx: DataMockContext): Record<string, Handler> {
  const dbs = seedDatabases();
  const listFor = (target: string): StoredDb[] => dbs.get(target) ?? [];
  const volumes = seedVolumes();
  const volListFor = (target: string): StoredVolume[] => volumes.get(target) ?? [];
  const secrets = seedSecrets();
  const secretListFor = (target: string): StoredSecret[] => secrets.get(target) ?? [];
  const repoCreds = seedRepoCreds();
  const repoCredListFor = (target: string): StoredRepoCred[] => repoCreds.get(target) ?? [];

  return {
    data_db_list: (args) => {
      const nsRaw = (args as { namespace?: unknown } | undefined)?.namespace;
      const ns = typeof nsRaw === 'string' && nsRaw.trim() !== '' ? nsRaw.trim() : null;
      return ctx.live(
        args,
        (target) => ({
          reach: { status: 'reached' },
          report: listFor(target)
            .filter((row) => ns === null || row.namespace === ns)
            .map(rowOf),
          at: D5_FIXTURES.at,
        }),
        'data-db',
      );
    },
    data_db_status: (args) =>
      ctx.liveNamed(
        args,
        (target, namespace, name) => {
          const found = listFor(target).find(
            (row) => row.namespace === namespace && row.name === name,
          );
          const report: NamedSharedDatabase = found
            ? { db: 'found', detail: detailOf(found) }
            : { db: 'missing' };
          return {
            reach: { status: 'reached' },
            report,
            at: D5_FIXTURES.at,
          };
        },
        'data-db-status',
      ),
    op_start_db_create_prepare: (args) => {
      const parsed = dbCreateArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const target = form.target.trim();
      const ns = form.namespace.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Create shared database · ${ns}/${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          if (!DNS_1123.test(name)) {
            const refused: DbCreatePrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_name',
                name,
                message: 'Must be DNS-1123 lowercase alphanumeric.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (!DNS_1123.test(ns)) {
            const refused: DbCreatePrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_namespace',
                namespace: ns,
                message: 'Must be DNS-1123 lowercase alphanumeric.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (form.dbType !== 'pg' && form.dbType !== 'redis') {
            const refused: DbCreatePrepared = {
              prepare: 'refused',
              why: { why: 'invalid_type', dbType: form.dbType },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (form.persistent && form.dbType !== 'redis') {
            const refused: DbCreatePrepared = {
              prepare: 'refused',
              why: { why: 'persistent_only_for_redis' },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (form.extensions.length > 0 && form.dbType !== 'pg') {
            const refused: DbCreatePrepared = {
              prepare: 'refused',
              why: { why: 'extensions_only_for_pg' },
            };
            return { result: refused as unknown as JsonValue };
          }
          const existing = listFor(target).some((d) => d.namespace === ns && d.name === name);
          if (existing) {
            const refused: DbCreatePrepared = {
              prepare: 'refused',
              why: { why: 'already_exists', namespace: ns, name },
            };
            return { result: refused as unknown as JsonValue };
          }
          const review: Review = {
            class: 'bounded',
            title: `Create shared database '${ns}/${name}'`,
            target,
            changes: [
              {
                kind: 'SharedDatabase',
                object: `${ns}/${name}`,
                action: 'create',
                detail: `${form.dbType}${form.size ? ` · size ${form.size}` : ''}`,
              },
            ],
          };
          const plan = ctx.engine.registerPlan(review, {
            end: () => {
              const items = listFor(target);
              if (!items.some((d) => d.namespace === ns && d.name === name)) {
                items.push({
                  namespace: ns,
                  name,
                  dbType: form.dbType,
                  size: form.size ?? 'small',
                  extensions: [...form.extensions],
                  persistent: form.dbType === 'redis' ? form.persistent : null,
                  ready: true,
                  refCount: 0,
                  backing: form.dbType === 'pg' ? `cluster:${name}-pg` : `deploy:${name}`,
                  boundApps: [],
                  boundClaims: [],
                  notReadyReason: null,
                  notReadyMessage: null,
                });
                dbs.set(target, items);
              }
              const out: DbCreateExecuted = { outcome: 'created', namespace: ns, name };
              return { result: out as unknown as JsonValue };
            },
          });
          const ready: DbCreatePrepared = { prepare: 'ready', plan };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('db-create-start', String(opId));
      return Promise.resolve(opId);
    },
    op_start_db_remove_prepare: (args) => {
      const parsed = dbRemoveArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const target = form.target.trim();
      const ns = form.namespace.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Remove shared database · ${ns}/${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          const found = listFor(target).find((d) => d.namespace === ns && d.name === name);
          if (!found) {
            const refused: DbRemovePrepared = {
              prepare: 'refused',
              why: { why: 'missing', namespace: ns, name },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (found.refCount > 0 || found.boundApps.length > 0) {
            const refused: DbRemovePrepared = {
              prepare: 'refused',
              why: {
                why: 'in_use',
                namespace: ns,
                name,
                refCount: found.refCount,
                boundApps: [...found.boundApps],
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          const detail = detailOf(found);
          const review: Review = {
            class: 'destructive',
            title: `Remove shared database '${ns}/${name}'`,
            target,
            changes: [
              {
                kind: 'SharedDatabase',
                object: `${ns}/${name}`,
                action: 'delete',
                detail: `${detail.dbType} in ${ns} (${detail.backing})`,
              },
            ],
          };
          const plan = ctx.engine.registerPlan(
            review,
            {
              end: () => {
                const current = listFor(target);
                const idx = current.findIndex((d) => d.namespace === ns && d.name === name);
                if (idx === -1) {
                  const out: DbRemoveExecuted = { outcome: 'already_gone', namespace: ns, name };
                  return { result: out as unknown as JsonValue };
                }
                const targetDb = current[idx];
                if (
                  targetDb !== undefined &&
                  (targetDb.refCount > 0 || targetDb.boundApps.length > 0)
                ) {
                  const out: DbRemoveExecuted = {
                    outcome: 'in_use',
                    namespace: ns,
                    name,
                    refCount: targetDb.refCount,
                    boundApps: [...targetDb.boundApps],
                  };
                  return { result: out as unknown as JsonValue };
                }
                current.splice(idx, 1);
                dbs.set(target, current);
                const out: DbRemoveExecuted = { outcome: 'removed', namespace: ns, name };
                return { result: out as unknown as JsonValue };
              },
            },
            'os',
          );
          const ready: DbRemovePrepared = { prepare: 'ready', detail, plan };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('db-remove-start', String(opId));
      return Promise.resolve(opId);
    },
    data_volume_list: (args) => {
      const nsRaw = (args as { namespace?: unknown } | undefined)?.namespace;
      const ns = typeof nsRaw === 'string' && nsRaw.trim() !== '' ? nsRaw.trim() : null;
      return ctx.live(
        args,
        (target) => ({
          reach: { status: 'reached' },
          report: volListFor(target)
            .filter((row) => ns === null || row.namespace === ns)
            .map(volumeRowOf),
          at: D5_FIXTURES.at,
        }),
        'data-volume',
      );
    },
    data_volume_status: (args) =>
      ctx.liveNamed(
        args,
        (target, namespace, name) => {
          const found = volListFor(target).find(
            (row) => row.namespace === namespace && row.name === name,
          );
          const report: NamedSharedVolume = found
            ? { volume: 'found', detail: volumeDetailOf(found) }
            : { volume: 'missing' };
          return {
            reach: { status: 'reached' },
            report,
            at: D5_FIXTURES.at,
          };
        },
        'data-volume-status',
      ),
    op_start_volume_create_prepare: (args) => {
      const parsed = volumeCreateArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const target = form.target.trim();
      const ns = form.namespace.trim();
      const name = form.name.trim();
      const size = form.size.trim();
      const opId = ctx.engine.startRead(`Create shared volume · ${ns}/${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          if (!DNS_1123.test(name)) {
            const refused: VolumeCreatePrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_name',
                name,
                message: 'Must be DNS-1123 lowercase alphanumeric.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (!DNS_1123.test(ns)) {
            const refused: VolumeCreatePrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_namespace',
                namespace: ns,
                message: 'Must be DNS-1123 lowercase alphanumeric.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (!SIZE_RE.test(size)) {
            const refused: VolumeCreatePrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_size',
                size,
                message: 'Expected a Kubernetes storage quantity such as 5Gi or 100Mi.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (volListFor(target).some((v) => v.namespace === ns && v.name === name)) {
            const refused: VolumeCreatePrepared = {
              prepare: 'refused',
              why: { why: 'already_exists', namespace: ns, name },
            };
            return { result: refused as unknown as JsonValue };
          }
          const review: Review = {
            class: 'bounded',
            title: `Create shared volume '${ns}/${name}'`,
            target,
            changes: [
              {
                kind: 'SharedVolume',
                object: `${ns}/${name}`,
                action: 'create',
                detail: `size ${size} in namespace ${ns}`,
              },
            ],
          };
          const plan = ctx.engine.registerPlan(review, {
            end: () => {
              const items = volListFor(target);
              if (!items.some((v) => v.namespace === ns && v.name === name)) {
                items.push({
                  namespace: ns,
                  name,
                  size,
                  ready: true,
                  refCount: 0,
                  pvcRef: `${ns}/pvc-${name}`,
                  usedBytes: null,
                  capacityBytes: null,
                  capacityScope: 'host',
                  capacityWarning: null,
                  boundApps: [],
                  boundClaims: [],
                });
                volumes.set(target, items);
              }
              const out: VolumeCreateExecuted = { outcome: 'created', namespace: ns, name };
              return { result: out as unknown as JsonValue };
            },
          });
          const ready: VolumeCreatePrepared = { prepare: 'ready', plan };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('volume-create-start', String(opId));
      return Promise.resolve(opId);
    },
    op_start_volume_remove_prepare: (args) => {
      const parsed = volumeRemoveArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const target = form.target.trim();
      const ns = form.namespace.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Remove shared volume · ${ns}/${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          const found = volListFor(target).find((v) => v.namespace === ns && v.name === name);
          if (!found) {
            const refused: VolumeRemovePrepared = {
              prepare: 'refused',
              why: { why: 'missing', namespace: ns, name },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (found.refCount > 0 || found.boundApps.length > 0) {
            const refused: VolumeRemovePrepared = {
              prepare: 'refused',
              why: {
                why: 'in_use',
                namespace: ns,
                name,
                refCount: found.refCount,
                boundApps: [...found.boundApps],
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          const detail = volumeDetailOf(found);
          const review: Review = {
            class: 'destructive',
            title: `Remove shared volume '${ns}/${name}'`,
            target,
            changes: [
              {
                kind: 'SharedVolume',
                object: `${ns}/${name}`,
                action: 'delete',
                detail: `${detail.size} in ${ns}`,
              },
            ],
          };
          const plan = ctx.engine.registerPlan(
            review,
            {
              end: () => {
                const current = volListFor(target);
                const idx = current.findIndex((v) => v.namespace === ns && v.name === name);
                if (idx === -1) {
                  const out: VolumeRemoveExecuted = {
                    outcome: 'already_gone',
                    namespace: ns,
                    name,
                  };
                  return { result: out as unknown as JsonValue };
                }
                const tv = current[idx];
                if (tv !== undefined && (tv.refCount > 0 || tv.boundApps.length > 0)) {
                  const out: VolumeRemoveExecuted = {
                    outcome: 'in_use',
                    namespace: ns,
                    name,
                    refCount: tv.refCount,
                    boundApps: [...tv.boundApps],
                  };
                  return { result: out as unknown as JsonValue };
                }
                current.splice(idx, 1);
                volumes.set(target, current);
                const out: VolumeRemoveExecuted = { outcome: 'removed', namespace: ns, name };
                return { result: out as unknown as JsonValue };
              },
            },
            'os',
          );
          const ready: VolumeRemovePrepared = { prepare: 'ready', detail, plan };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('volume-remove-start', String(opId));
      return Promise.resolve(opId);
    },
    data_secret_list: (args) => {
      const nsRaw = (args as { namespace?: unknown } | undefined)?.namespace;
      const ns = typeof nsRaw === 'string' && nsRaw.trim() !== '' ? nsRaw.trim() : null;
      return ctx.live(
        args,
        (target) => ({
          reach: { status: 'reached' },
          report: secretListFor(target)
            .filter((row) => ns === null || row.namespace === ns)
            .map(secretRowOf),
          at: D5_FIXTURES.at,
        }),
        'data-secret',
      );
    },
    op_start_secret_seal_prepare: (args) => {
      const parsed = secretSealArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const target = form.target.trim();
      const ns = form.namespace.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Seal secret · ${ns}/${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          if (!DNS_1123.test(name)) {
            const refused: SecretSealPrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_name',
                name,
                message: 'Must be DNS-1123 lowercase alphanumeric.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (!DNS_1123.test(ns)) {
            const refused: SecretSealPrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_namespace',
                namespace: ns,
                message: 'Must be DNS-1123 lowercase alphanumeric.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (form.entries.length === 0) {
            const refused: SecretSealPrepared = {
              prepare: 'refused',
              why: { why: 'empty_entries' },
            };
            return { result: refused as unknown as JsonValue };
          }
          const seen = new Set<string>();
          const keyNames: string[] = [];
          for (const entry of form.entries) {
            const key = entry.key.trim();
            if (!SECRET_KEY_RE.test(key) || key.length > 253) {
              const refused: SecretSealPrepared = {
                prepare: 'refused',
                why: {
                  why: 'invalid_key',
                  key,
                  message: 'Key must match ^[-._a-zA-Z0-9]+$ and be 1..253 chars.',
                },
              };
              return { result: refused as unknown as JsonValue };
            }
            if (seen.has(key)) {
              const refused: SecretSealPrepared = {
                prepare: 'refused',
                why: { why: 'duplicate_key', key },
              };
              return { result: refused as unknown as JsonValue };
            }
            seen.add(key);
            keyNames.push(key);
          }
          const stdoutOnly = form.stdoutOnly === true;
          const secretType =
            form.secretType && form.secretType.trim() !== '' ? form.secretType.trim() : 'Opaque';
          if (!stdoutOnly && ns === 'missing-ns' && !form.createNamespace) {
            const refused: SecretSealPrepared = {
              prepare: 'refused',
              why: { why: 'namespace_missing', namespace: ns },
            };
            return { result: refused as unknown as JsonValue };
          }
          const existing = stdoutOnly
            ? undefined
            : secretListFor(target).find((s) => s.namespace === ns && s.name === name);
          const overwriting = existing !== undefined;
          const existingKeys = existing ? [...existing.keys] : [];
          const consumerApps = existing?.consumerApps ? [...existing.consumerApps] : [];
          const changes: Review['changes'] = [];
          if (!stdoutOnly && ns === 'missing-ns') {
            changes.push({
              kind: 'Namespace',
              object: ns,
              action: 'create',
              detail: 'Explicit opt-in: creates missing target namespace before sealing',
            });
          }
          changes.push({
            kind: stdoutOnly ? 'SealedSecretYaml' : 'SealedSecret',
            object: `${ns}/${name}`,
            action: overwriting ? 'replace' : 'create',
            detail: stdoutOnly
              ? `Encrypt keys (${keyNames.join(', ')}) locally with controller cert (type ${secretType}, --stdout); cluster is not modified`
              : `Seals key names only (${keyNames.join(', ')}) client-side via controller RSA-OAEP cert${secretType !== 'Opaque' ? `, type=${secretType}` : ''}`,
          });
          const review: Review = {
            class: 'bounded',
            title: stdoutOnly
              ? `Render SealedSecret YAML · ${ns}/${name}`
              : `Seal secret · ${ns}/${name}`,
            target,
            changes,
          };
          const plan = ctx.engine.registerPlan(
            review,
            {
              end: () => {
                if (stdoutOnly) {
                  const encLines = keyNames.map((k) => `    ${k}: AgMOCK_CIPHERTEXT`).join('\n');
                  const yaml = [
                    'apiVersion: bitnami.com/v1alpha1',
                    'kind: SealedSecret',
                    'metadata:',
                    `  name: ${name}`,
                    `  namespace: ${ns}`,
                    'spec:',
                    '  encryptedData:',
                    encLines,
                    '  template:',
                    '    metadata:',
                    `      name: ${name}`,
                    `      namespace: ${ns}`,
                    `    type: ${secretType}`,
                  ].join('\n');
                  const out: SecretSealExecuted = {
                    outcome: 'rendered_yaml',
                    namespace: ns,
                    name,
                    secretType,
                    yaml,
                  };
                  return { result: out as unknown as JsonValue };
                }
                const list = secretListFor(target);
                const idx = list.findIndex((s) => s.namespace === ns && s.name === name);
                const next: StoredSecret = {
                  namespace: ns,
                  name,
                  keys: [...keyNames].sort(),
                  sealedAt: new Date(D5_FIXTURES.at).toISOString(),
                  sealedBy: 'apprafter-desktop',
                  consumerApps: idx >= 0 ? (list[idx]?.consumerApps ?? []) : [],
                };
                if (idx >= 0) {
                  list[idx] = next;
                } else {
                  list.push(next);
                }
                secrets.set(target, list);
                const out: SecretSealExecuted = {
                  outcome: 'sealed',
                  namespace: ns,
                  name,
                  createdNamespace: ns === 'missing-ns' && form.createNamespace,
                  consumerApps: next.consumerApps,
                };
                return { result: out as unknown as JsonValue };
              },
            },
            undefined,
          );
          const ready: SecretSealPrepared = {
            prepare: 'ready',
            overwriting,
            existingKeys,
            consumerApps,
            plan,
          };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('secret-seal-start', String(opId));
      return Promise.resolve(opId);
    },
    op_start_secret_remove_prepare: (args) => {
      const parsed = secretRemoveArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const target = form.target.trim();
      const ns = form.namespace.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Remove secret · ${ns}/${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          const found = secretListFor(target).find((s) => s.namespace === ns && s.name === name);
          if (!found) {
            const refused: SecretRemovePrepared = {
              prepare: 'refused',
              why: { why: 'missing', namespace: ns, name },
            };
            return { result: refused as unknown as JsonValue };
          }
          const consumerApps = found.consumerApps ? [...found.consumerApps] : [];
          const review: Review = {
            class: 'destructive',
            title: `Remove secret · ${ns}/${name}`,
            target,
            changes: [
              {
                kind: 'SealedSecret + Secret',
                object: `${ns}/${name}`,
                action: 'delete',
                detail: 'Deletes SealedSecret and unsealed Secret (--ignore-not-found)',
              },
            ],
          };
          const plan = ctx.engine.registerPlan(
            review,
            {
              end: () => {
                const current = secretListFor(target);
                const idx = current.findIndex((s) => s.namespace === ns && s.name === name);
                if (idx === -1) {
                  const out: SecretRemoveExecuted = {
                    outcome: 'already_gone',
                    namespace: ns,
                    name,
                  };
                  return { result: out as unknown as JsonValue };
                }
                current.splice(idx, 1);
                secrets.set(target, current);
                const out: SecretRemoveExecuted = {
                  outcome: 'removed',
                  namespace: ns,
                  name,
                };
                return { result: out as unknown as JsonValue };
              },
            },
            'os',
          );
          const ready: SecretRemovePrepared = {
            prepare: 'ready',
            consumerApps,
            plan,
          };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('secret-remove-start', String(opId));
      return Promise.resolve(opId);
    },
    data_repo_creds_list: (args) =>
      ctx.live(
        args,
        (target) => ({
          reach: { status: 'reached' },
          report: repoCredListFor(target).map(credRowOf),
          at: D5_FIXTURES.at,
        }),
        'data-repo-creds',
      ),
    data_repo_creds_show: (args) =>
      ctx.liveByName(
        args,
        (target, name) => {
          const found = repoCredListFor(target).find((c) => c.name === name);
          const report: NamedSourceCredential = found
            ? { credential: 'found', detail: credDetailOf(found) }
            : { credential: 'missing' };
          return {
            reach: { status: 'reached' },
            report,
            at: D5_FIXTURES.at,
          };
        },
        'data-repo-creds-detail',
      ),
    op_start_repo_creds_add_prepare: (args) => {
      const parsed = repoCredsAddArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const suppliedToken = parsed.token;
      const target = form.target.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Add source credential · ${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          if (!DNS_1123.test(name)) {
            const refused: RepoCredsAddPrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_name',
                name,
                message: 'Must be DNS-1123 lowercase alphanumeric.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          const trimmedUrl = form.urlPrefix.trim();
          if (trimmedUrl.length === 0 || /\s/.test(trimmedUrl)) {
            const refused: RepoCredsAddPrepared = {
              prepare: 'refused',
              why: {
                why: 'invalid_url_prefix',
                urlPrefix: trimmedUrl,
                message: 'Repository URL prefix must be a non-empty host path without whitespace.',
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          const gitPrefix = normalizeGitPrefix(trimmedUrl);
          if (form.authType !== 'pat' && form.authType !== 'basic') {
            const refused: RepoCredsAddPrepared = {
              prepare: 'refused',
              why: {
                why: 'unsupported_auth_type',
                authType: form.authType,
                message:
                  form.authType === 'ssh'
                    ? "SSH-key auth is not supported yet — choose 'pat' or 'basic' for now."
                    : `Unknown auth type '${form.authType}' — accepted values are 'pat' or 'basic'.`,
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          const username = form.username.trim();
          if (username.length === 0) {
            const refused: RepoCredsAddPrepared = {
              prepare: 'refused',
              why: { why: 'empty_username' },
            };
            return { result: refused as unknown as JsonValue };
          }
          const tokenCheck = validateRepoCredToken(
            suppliedToken,
            form.authType,
            form.skipValidation,
          );
          if (tokenCheck.empty) {
            const refused: RepoCredsAddPrepared = {
              prepare: 'refused',
              why: { why: 'empty_token' },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (tokenCheck.error !== undefined) {
            const refused: RepoCredsAddPrepared = {
              prepare: 'refused',
              why: { why: 'invalid_token_format', message: tokenCheck.error },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (repoCredListFor(target).some((c) => c.name === name)) {
            const refused: RepoCredsAddPrepared = {
              prepare: 'refused',
              why: { why: 'already_exists', name },
            };
            return { result: refused as unknown as JsonValue };
          }
          const inferredRegistryHost = inferRegistryHost(gitPrefix);
          const materialName = `srccred-${name}-material`;
          const review: Review = {
            class: 'bounded',
            title: `Add source credential · ${name}`,
            target,
            changes: [
              {
                kind: 'SealedSecret',
                object: `apprafter-system/${materialName}`,
                action: 'replace',
                detail: `Seals username '${username}' and token client-side via controller RSA-OAEP cert`,
              },
              {
                kind: 'SourceCredential',
                object: `apprafter-system/${name}`,
                action: 'create',
                detail:
                  inferredRegistryHost !== null
                    ? `Git prefix ${gitPrefix} + inferred registry ${inferredRegistryHost}`
                    : `Git prefix ${gitPrefix} (git-only credential)`,
              },
            ],
          };
          const plan = ctx.engine.registerPlan(
            review,
            {
              end: () => {
                const list = repoCredListFor(target);
                if (list.some((c) => c.name === name)) {
                  const out: RepoCredsAddExecuted = { outcome: 'already_exists', name };
                  return { result: out as unknown as JsonValue };
                }
                const next: StoredRepoCred = {
                  name,
                  namespace: 'apprafter-system',
                  repoPrefixes: [gitPrefix],
                  registryHosts: inferredRegistryHost !== null ? [inferredRegistryHost] : [],
                  status: inferredRegistryHost !== null ? 'git:True registry:True' : 'git:True',
                  authType: form.authType,
                  username,
                  materialRef: materialName,
                  conditions: [
                    {
                      kind: 'GitPresent',
                      status: 'True',
                      reason: 'Reconciled',
                      message: 'Derived Argo CD repo-cred secret ready.',
                    },
                  ],
                  dependentApps: [],
                };
                list.push(next);
                repoCreds.set(target, list);
                const out: RepoCredsAddExecuted = {
                  outcome: 'added',
                  name,
                  gitPrefix,
                  registryHost: inferredRegistryHost,
                };
                return { result: out as unknown as JsonValue };
              },
            },
            undefined,
          );
          const ready: RepoCredsAddPrepared = {
            prepare: 'ready',
            gitPrefix,
            inferredRegistryHost,
            plan,
          };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('repo-creds-add-start', String(opId));
      return Promise.resolve(opId);
    },
    op_start_repo_creds_rotate_prepare: (args) => {
      const parsed = repoCredsRotateArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const suppliedToken = parsed.token;
      const target = form.target.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Rotate source credential · ${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          const found = repoCredListFor(target).find((c) => c.name === name);
          if (!found) {
            const refused: RepoCredsRotatePrepared = {
              prepare: 'refused',
              why: { why: 'missing', name },
            };
            return { result: refused as unknown as JsonValue };
          }
          const tokenCheck = validateRepoCredToken(
            suppliedToken,
            found.authType,
            form.skipValidation,
          );
          if (tokenCheck.empty) {
            const refused: RepoCredsRotatePrepared = {
              prepare: 'refused',
              why: { why: 'empty_token' },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (tokenCheck.error !== undefined) {
            const refused: RepoCredsRotatePrepared = {
              prepare: 'refused',
              why: { why: 'invalid_token_format', message: tokenCheck.error },
            };
            return { result: refused as unknown as JsonValue };
          }
          const review: Review = {
            class: 'bounded',
            title: `Rotate source credential · ${name}`,
            target,
            changes: [
              {
                kind: 'SealedSecret',
                object: `apprafter-system/${found.materialRef}`,
                action: 'replace',
                detail: `Re-seals material in place for user '${found.username}'; operator re-derives derived secrets on next reconcile`,
              },
            ],
          };
          const plan = ctx.engine.registerPlan(
            review,
            {
              end: () => {
                const exists = repoCredListFor(target).some((c) => c.name === name);
                const out: RepoCredsRotateExecuted = exists
                  ? { outcome: 'rotated', name }
                  : { outcome: 'missing', name };
                return { result: out as unknown as JsonValue };
              },
            },
            undefined,
          );
          const ready: RepoCredsRotatePrepared = { prepare: 'ready', plan };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('repo-creds-rotate-start', String(opId));
      return Promise.resolve(opId);
    },
    op_start_repo_creds_remove_prepare: (args) => {
      const parsed = repoCredsRemoveArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const target = form.target.trim();
      const name = form.name.trim();
      const opId = ctx.engine.startRead(`Remove source credential · ${name}`, target, {
        end: () => {
          if (!ctx.hasTarget(target)) {
            return { error: ctx.storeRefusal(target) };
          }
          const found = repoCredListFor(target).find((c) => c.name === name);
          if (!found) {
            const refused: RepoCredsRemovePrepared = {
              prepare: 'refused',
              why: { why: 'missing', name },
            };
            return { result: refused as unknown as JsonValue };
          }
          if (!form.force && found.dependentApps.length > 0) {
            const refused: RepoCredsRemovePrepared = {
              prepare: 'refused',
              why: {
                why: 'in_use',
                name,
                dependentApps: [...found.dependentApps],
              },
            };
            return { result: refused as unknown as JsonValue };
          }
          const review: Review = {
            class: 'destructive',
            title: `Remove source credential · ${name}`,
            target,
            changes: [
              {
                kind: 'SourceCredential',
                object: `apprafter-system/${name}`,
                action: 'delete',
                detail: 'Deletes credential registration (UID/resourceVersion guarded)',
              },
              {
                kind: 'SealedSecret',
                object: `apprafter-system/${found.materialRef}`,
                action: 'delete',
                detail: 'Deletes sealed material (--ignore-not-found)',
              },
            ],
          };
          const plan = ctx.engine.registerPlan(
            review,
            {
              end: () => {
                const list = repoCredListFor(target);
                const idx = list.findIndex((c) => c.name === name);
                if (idx === -1) {
                  const out: RepoCredsRemoveExecuted = { outcome: 'already_gone', name };
                  return { result: out as unknown as JsonValue };
                }
                list.splice(idx, 1);
                repoCreds.set(target, list);
                const out: RepoCredsRemoveExecuted = { outcome: 'removed', name };
                return { result: out as unknown as JsonValue };
              },
            },
            'os',
          );
          const ready: RepoCredsRemovePrepared = { prepare: 'ready', plan };
          return { result: ready as unknown as JsonValue };
        },
      });
      ctx.trace('repo-creds-remove-start', String(opId));
      return Promise.resolve(opId);
    },
  };
}

export const DATA_CORE_ERROR_SAMPLE = CORE_ERROR_CODES.TARGET_NOT_FOUND;
