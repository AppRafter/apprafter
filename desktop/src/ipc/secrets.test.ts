// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The webview side of overview §6.3: the mock IPC holds nothing token-shaped (its fixtures end
// up in screenshots and docs), and no generated IPC type has a string field that could carry a
// token, a password or a secret to the page.
import { expect, test } from 'bun:test';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const TOKEN_SHAPED = /[A-Za-z0-9]{64}/;
/**
 * A property whose name holds token, password or secret anywhere — camelCase (`hetznerToken`),
 * snake_case (`hetzner_token`), quoted or not, any case (review #17: the word boundary let
 * `hetznerToken` through) — whose type has a `string` in it (`string | null`, `Array<string>`).
 */
const SECRET_FIELD =
  /["']?[A-Za-z0-9_]*(?:token|password|secret)[A-Za-z0-9_]*["']?\??\s*:\s*[^,;}\n]*\bstring\b/i;
/**
 * A property named for a recovery key whose type has a `string` in it (D.4a T79). Kept apart from
 * SECRET_FIELD: one generated type carries the new recovery key to the page on purpose, once
 * (`LockOnPlan`), and the test below holds it the only one.
 */
const RECOVERY_FIELD = /["']?[A-Za-z0-9_]*recovery[A-Za-z0-9_]*["']?\??\s*:\s*[^,;}\n]*\bstring\b/i;

async function hits(dir: string, pattern: string, rule: RegExp): Promise<string[]> {
  const found: string[] = [];
  for await (const file of new Bun.Glob(pattern).scan({ cwd: dir })) {
    const match = (await Bun.file(join(dir, file)).text()).match(rule);
    if (match !== null) found.push(`${file}: ${match[0]}`);
  }
  return found;
}

/** EVERY match of `rule` (as a global, case-form-preserving scan) in every file
 *  `pattern` names — not just the first per file: a permit-listed type that grew a
 *  SECOND sensitive field must still be caught, not hidden behind the permitted one. */
async function allHits(dir: string, pattern: string, ruleSource: string): Promise<string[]> {
  const global = new RegExp(ruleSource, 'gi');
  const found: string[] = [];
  for await (const file of new Bun.Glob(pattern).scan({ cwd: dir })) {
    const text = await Bun.file(join(dir, file)).text();
    for (const match of text.matchAll(global)) found.push(`${file}: ${match[0]}`);
  }
  return found.sort();
}

test('the rules see what they look for', () => {
  expect('a'.repeat(64)).toMatch(TOKEN_SHAPED);
  expect('a'.repeat(63)).not.toMatch(TOKEN_SHAPED);
  for (const leak of [
    '  token: string;',
    '  password?: string;',
    'hetznerToken: string | null, ',
    'hetzner_token: string',
    '"apiToken"?: string,',
    'HETZNER_TOKEN: string',
    'clientSecret: Array<string>, ',
    'accessTokens: string[];',
    'region: string, tokenValue: string, ',
  ]) {
    expect(leak).toMatch(SECRET_FIELD);
  }
  for (const leak of ['  recoveryKey: string,', 'newRecovery?: string;']) {
    expect(leak).toMatch(RECOVERY_FIELD);
  }
  expect('recoveryKeyShape: boolean,').not.toMatch(RECOVERY_FIELD);
  for (const fine of [
    '  token: TokenPresence;',
    'passwordField: boolean, };',
    'secretBackend: SecretBackend, account: string',
    'tokenChars: number | null,',
    '{ "kind": "renew_token", target: string, why: RenewWhy, }',
    'token: Verification | null, sshKeyChanged: boolean,',
  ]) {
    expect(fine).not.toMatch(SECRET_FIELD);
  }
});

test('the scan reads the files it names', async () => {
  const mock = join(import.meta.dir, 'mock');
  expect(await hits(mock, '**/*', /MOCK_REPORTS/)).toContain('fixtures.ts: MOCK_REPORTS');
  const generated = join(import.meta.dir, 'generated');
  expect(await hits(generated, '**/*.ts', /export type TokenPresence/)).toContain(
    'TokenPresence.ts: export type TokenPresence',
  );
});

test('nothing under src/ipc/mock is token-shaped', async () => {
  expect(await hits(join(import.meta.dir, 'mock'), '**/*', TOKEN_SHAPED)).toEqual([]);
});

test('no generated IPC type has a string field named like a secret, save the explicit K8s object/namespace name metadata fields', async () => {
  // Permitted string-typed sensitive names are strictly Kubernetes object/namespace NAME metadata
  // (never credential values):
  // - `Backup{EnableExecuted,EnablePrepared,ScheduleConfig}.credentialSecret`: K8s Secret NAME (e.g. `apprafter-backup-creds`)
  // - `BackupSnapshotDetail.secretNamespaces`: namespace names list included in the snapshot manifest
  // - `ResourceClaimFact.secretRef`: claim CRD's `connectionSecretRef` NAME (WI-1160)
  // - `SecretRefFact.secret`: binding's Secret/Key NAME (WI-1160)
  // - `SecretSealExecuted.secretType` / `SecretSealForm.secretType`: Kubernetes Secret `.type` metadata string (`Opaque`, `kubernetes.io/tls`, etc., never credential values) (WI-1216)
  // Inbound restic/S3 credential inputs stay outside generated TS types (separate command arg).
  // The permit is EXACT — the whole all-properties scan must equal it, so any second sensitive
  // field in these types (or anywhere else) still fails this guard.
  expect(await allHits(join(import.meta.dir, 'generated'), '**/*.ts', SECRET_FIELD.source)).toEqual(
    [
      'BackupEnableExecuted.ts: credentialSecret: string',
      'BackupEnablePrepared.ts: credentialSecret: string',
      'BackupScheduleConfig.ts: credentialSecret: string',
      'BackupSnapshotDetail.ts: secretNamespaces: Array<string',
      'ResourceClaimFact.ts: secretRef: string',
      'SecretRefFact.ts: secret: string',
      'SecretSealExecuted.ts: secretType: string',
      'SecretSealForm.ts: secretType?: string',
    ],
  );
});

test('the permit scan reads every sensitive property, not just the first per file', async () => {
  // Synthetic shapes only — no real credential appears anywhere in this file or its
  // fixtures. One temp file mimics the permitted type WITH an added token field, and
  // another file carries a password-shaped property: the all-properties scan surfaces
  // both, so an exact-equality guard cannot be blinded by a permitted first match.
  const dir = await mkdtemp(join(tmpdir(), 'apprafter-secret-guard-'));
  try {
    await writeFile(
      join(dir, 'ResourceClaimFact.ts'),
      'export type ResourceClaimFact = {\nname: string,\nsecretRef: string,\nrenewToken: string,\n}',
    );
    await writeFile(join(dir, 'Other.ts'), 'export type Other = {\ndbPassword?: string,\n}');
    expect(await allHits(dir, '**/*.ts', SECRET_FIELD.source)).toEqual([
      'Other.ts: dbPassword?: string',
      'ResourceClaimFact.ts: renewToken: string',
      'ResourceClaimFact.ts: secretRef: string',
    ]);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('the one generated type that carries a recovery key is LockOnPlan, by design (D.4a T79)', async () => {
  const generated = join(import.meta.dir, 'generated');
  expect(await hits(generated, '**/*.ts', RECOVERY_FIELD)).toEqual([
    'LockOnPlan.ts: recoveryKey: string',
  ]);
});
