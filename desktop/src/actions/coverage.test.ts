// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { expect, test } from 'bun:test';
import { API_COMMANDS } from '../ipc/api';
import { ACTION_COMMANDS, ACTION_IDS, CLOSED_SLICES } from './registry';

type Node = { path: string[]; hidden: boolean };
type Entry = { action?: string; status?: string; slice?: string };

const commands: { commands: Node[] } = await Bun.file(
  new URL('../../../docs/reference/cli/commands.json', import.meta.url),
).json();
const coverage = Bun.TOML.parse(
  await Bun.file(new URL('../../coverage.toml', import.meta.url)).text(),
) as { leaf?: Record<string, Entry> };

const STATUSES: readonly string[] = ['planned', 'cli-only', 'unavailable', 'superseded'];

/** A planned leaf's slice: a step of the desktop track, with a sub-step letter where the step is split (D.4a, D.4b). */
const PLANNED_SLICE = /^D\.\d+[a-z]?$/;

test('a planned slice may name a sub-step', () => {
  const named = (slices: string[]) => slices.filter((s) => PLANNED_SLICE.test(s));
  expect(named(['D.4', 'D.4a', 'D.4b', 'D.13'])).toEqual(['D.4', 'D.4a', 'D.4b', 'D.13']);
  expect(named(['D.', 'D.4ab', 'd.4', 'D.4A', '4a'])).toEqual([]);
});

/** Visible leaves: not hidden, no hidden ancestor, nothing one segment longer below. */
function visibleLeaves(nodes: Node[]): string[] {
  const key = (p: string[]) => p.join(' ');
  const hidden = new Set(nodes.filter((n) => n.hidden).map((n) => key(n.path)));
  const hasHiddenAncestor = (p: string[]) => p.some((_, i) => hidden.has(key(p.slice(0, i + 1))));
  const isParent = (p: string[]) =>
    nodes.some((n) => n.path.length === p.length + 1 && key(n.path.slice(0, p.length)) === key(p));
  return nodes
    .filter((n) => n.path.length > 0 && !hasHiddenAncestor(n.path) && !isParent(n.path))
    .map((n) => key(n.path))
    .sort();
}

const leaves = visibleLeaves(commands.commands);
const entries = coverage.leaf ?? {};

test('every visible CLI leaf is mapped, and nothing else is', () => {
  expect(Object.keys(entries).sort()).toEqual(leaves);
});

test('each entry is either an action or a status, never both', () => {
  for (const [leaf, e] of Object.entries(entries)) {
    const hasAction = typeof e.action === 'string';
    const hasStatus = typeof e.status === 'string';
    expect({ leaf, exactlyOne: hasAction !== hasStatus }).toEqual({ leaf, exactlyOne: true });
    if (hasStatus) {
      expect({ leaf, known: STATUSES.includes(e.status ?? '') }).toEqual({ leaf, known: true });
    }
    if (e.status === 'planned') {
      expect({ leaf, slice: PLANNED_SLICE.test(e.slice ?? '') }).toEqual({ leaf, slice: true });
    }
  }
});

test('every action id exists in the registry', () => {
  const known = new Set<string>(ACTION_IDS);
  for (const [leaf, e] of Object.entries(entries)) {
    if (e.action !== undefined) {
      expect({ leaf, known: known.has(e.action) }).toEqual({ leaf, known: true });
    }
  }
});

test('every action id runs a command the shell registers', () => {
  expect(Object.keys(ACTION_COMMANDS).sort()).toEqual([...ACTION_IDS].sort());
  const commands = new Set<string>(API_COMMANDS);
  for (const id of ACTION_IDS) {
    expect({ id, registered: commands.has(ACTION_COMMANDS[id]) }).toEqual({ id, registered: true });
  }
});

test('a closed slice has no planned leaf left', () => {
  for (const [leaf, e] of Object.entries(entries)) {
    if (e.slice !== undefined && CLOSED_SLICES.includes(e.slice)) {
      expect({ leaf, status: e.status ?? null }).not.toEqual({ leaf, status: 'planned' });
    }
  }
});

/** D.3's nine leaves, each with the action that covers it (docs/status.md names them). */
const D3_LEAVES = [
  ['target add', 'target.add'],
  ['target list', 'target.list'],
  ['target show', 'target.show'],
  ['target use', 'target.use'],
  ['target rename', 'target.rename'],
  ['target remove', 'target.remove'],
  ['target machine', 'target.machine'],
  ['doctor', 'doctor.run'],
  ['whoami', 'whoami.show'],
] as const;

// The closed-slice check above sees only the leaves of a slice it is told is closed: D.3 must
// stay closed, and its nine leaves stay actions in it — re-planned under a later slice, or
// back to planned, a leaf the app shows would no longer be held to its action.
test('D.3 stays closed, and its nine leaves stay actions in it', () => {
  expect(CLOSED_SLICES).toContain('D.3');
  for (const [leaf, id] of D3_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.3', status: null });
  }
  const inD3 = Object.entries(entries)
    .filter(([, e]) => e.slice === 'D.3')
    .map(([leaf]) => leaf)
    .sort();
  expect(inD3).toEqual(D3_LEAVES.map(([leaf]) => leaf).sort());
});

/** D.4a's five leaves, each with the action that covers it (overview §3.15, T82). */
const D4A_LEAVES = [
  ['lock on', 'lock.protect'],
  ['lock off', 'lock.unprotect'],
  ['lock status', 'lock.status'],
  ['lock now', 'lock.now'],
  ['unlock', 'lock.unlock'],
] as const;

// As for D.3: the closed-slice check above refuses a leaf planned again under D.4a; this test
// also holds the five leaves to their actions, so one re-planned under another slice (D.4) fails.
test('D.4a stays closed, and its five leaves stay actions in it', () => {
  expect(CLOSED_SLICES).toContain('D.4a');
  for (const [leaf, id] of D4A_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.4a', status: null });
  }
  const inD4a = Object.entries(entries)
    .filter(([, e]) => e.slice === 'D.4a')
    .map(([leaf]) => leaf)
    .sort();
  expect(inD4a).toEqual(D4A_LEAVES.map(([leaf]) => leaf).sort());
});

/** D.4b's five leaves, each with the action that covers it. */
const D4B_LEAVES = [
  ['lock slot list', 'lock.slot.list'],
  ['lock slot add', 'lock.slot.add'],
  ['lock slot remove', 'lock.slot.remove'],
  ['lock rekey', 'lock.rekey'],
  ['lock recovery', 'lock.recovery'],
] as const;

test('D.4b stays closed, and its five leaves stay actions in it', () => {
  expect(CLOSED_SLICES).toContain('D.4b');
  for (const [leaf, id] of D4B_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.4b', status: null });
  }
  const inD4b = Object.entries(entries)
    .filter(([, e]) => e.slice === 'D.4b')
    .map(([leaf]) => leaf)
    .sort();
  expect(inD4b).toEqual(D4B_LEAVES.map(([leaf]) => leaf).sort());
});

/** D.5's six read leaves, each with the action that covers it (WI-816; overview §4.12).
 *  The slice stays OPEN until the whole of D.5 ships, so these are held to their actions
 *  without the closed-slice check: one re-planned under a later slice fails here. */
const D5_LEAVES = [
  ['status', 'cluster.status'],
  ['top', 'cluster.top'],
  ['node status', 'node.status'],
  ['platform status', 'platform.status'],
  ['platform autoscale show', 'platform.autoscale.show'],
  ['platform env show', 'platform.env.show'],
] as const;

test('D.5 stays open, and its six read leaves stay actions in it', () => {
  expect(CLOSED_SLICES).not.toContain('D.5');
  for (const [leaf, id] of D5_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.5', status: null });
  }
});

/** Every Application CLI leaf has a mounted action. Closing D.6 additionally needs its kind walk. */
const D6_LEAVES = [
  ['app list', 'app.list'],
  ['app status', 'app.status'],
  ['app logs', 'app.logs'],
  ['app open', 'app.open'],
  ['app add', 'app.add'],
  ['app remove', 'app.remove'],
  ['app restart', 'app.restart'],
  ['app rollback', 'app.rollback'],
  ['app unpin', 'app.unpin'],
  ['app validate', 'app.validate'],
  ['app scaffold', 'app.scaffold'],
] as const;

test('all Application leaves have actions while the D.6 kind walk is open', () => {
  expect(CLOSED_SLICES).not.toContain('D.6');
  // Exclude leaves newly added in later slices marked `planned` (e.g. `app rotate-credentials`).
  expect(
    leaves.filter((leaf) => leaf.startsWith('app ') && entries[leaf]?.status !== 'planned').sort(),
  ).toEqual(D6_LEAVES.map(([leaf]) => leaf).sort());
  for (const [leaf, id] of D6_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.6', status: null });
  }
});

/** D.7 is closed and its migration leaves (list, show, approve, platform reject) are covered actions. */
const D7_LEAVES = [
  ['migration list', 'migration.list'],
  ['migration show', 'migration.show'],
  ['migration approve', 'migration.approve'],
  ['migration reject', 'migration.reject'],
] as const;

test('D.7 is closed and all migration leaves are covered actions', () => {
  expect(CLOSED_SLICES).toContain('D.7');
  expect(leaves.filter((leaf) => leaf.startsWith('migration ')).sort()).toEqual(
    D7_LEAVES.map(([leaf]) => leaf).sort(),
  );
  for (const [leaf, id] of D7_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.7', status: null });
  }
});

/** D.8 is closed and all 16 Data leaves (`db`, `volume`, `secret`, `repo creds`) are covered actions. */
const D8_LEAVES = [
  ['db create', 'db.create'],
  ['db list', 'db.list'],
  ['db rm', 'db.remove'],
  ['db status', 'db.status'],
  ['volume create', 'volume.create'],
  ['volume list', 'volume.list'],
  ['volume rm', 'volume.remove'],
  ['volume status', 'volume.status'],
  ['secret list', 'secret.list'],
  ['secret remove', 'secret.remove'],
  ['secret seal', 'secret.seal'],
  ['repo creds add', 'repo.creds.add'],
  ['repo creds list', 'repo.creds.list'],
  ['repo creds remove', 'repo.creds.remove'],
  ['repo creds rotate', 'repo.creds.rotate'],
  ['repo creds show', 'repo.creds.show'],
] as const;

test('D.8 is closed and all 16 Data leaves are covered actions', () => {
  expect(CLOSED_SLICES).toContain('D.8');
  expect(
    leaves
      .filter(
        (leaf) =>
          leaf.startsWith('db ') ||
          leaf.startsWith('volume ') ||
          leaf.startsWith('secret ') ||
          leaf.startsWith('repo creds '),
      )
      .sort(),
  ).toEqual(D8_LEAVES.map(([leaf]) => leaf).sort());
  for (const [leaf, id] of D8_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.8', status: null });
  }
});

/** D.9 is closed and all 8 Networking leaves (`target ip/domain/cert/firewall`, `platform egress`) are covered actions. */
const D9_LEAVES = [
  ['target ip', 'target.ip'],
  ['target domain list', 'target.domain.list'],
  ['target domain add', 'target.domain.add'],
  ['target domain remove', 'target.domain.remove'],
  ['target cert import', 'target.cert.import'],
  ['target firewall cloudflare-origin', 'target.firewall.cloudflare_origin'],
  ['platform egress show', 'platform.egress.show'],
  ['platform egress set', 'platform.egress.set'],
] as const;

test('D.9 is closed and all 8 Networking leaves are covered actions', () => {
  expect(CLOSED_SLICES).toContain('D.9');
  expect(
    leaves
      .filter(
        (leaf) =>
          leaf === 'target ip' ||
          leaf.startsWith('target domain ') ||
          leaf === 'target cert import' ||
          leaf === 'target firewall cloudflare-origin' ||
          leaf.startsWith('platform egress '),
      )
      .sort(),
  ).toEqual(D9_LEAVES.map(([leaf]) => leaf).sort());
  for (const [leaf, id] of D9_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.9', status: null });
  }
});

/** D.10 is closed and all 6 mutating Platform leaves are covered actions (`status`/`autoscale show`/`env show` remain on D.5). */
const D10_LEAVES = [
  ['platform autoscale set', 'platform.autoscale.set'],
  ['platform env set', 'platform.env.set'],
  ['platform freeze', 'platform.freeze'],
  ['platform rescue', 'platform.rescue'],
  ['platform unfreeze', 'platform.unfreeze'],
  ['platform upgrade', 'platform.upgrade'],
] as const;

test('D.10 is closed and all 6 mutating Platform leaves are covered actions', () => {
  expect(CLOSED_SLICES).toContain('D.10');
  for (const [leaf, id] of D10_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.10', status: null });
  }
});

/** D.11 is closed and all 13 Backups / export / restore leaves are covered actions. */
const D11_LEAVES = [
  ['backup check', 'backup.check'],
  ['backup create', 'backup.create'],
  ['backup disable', 'backup.disable'],
  ['backup enable', 'backup.enable'],
  ['backup list', 'backup.list'],
  ['backup prune', 'backup.prune'],
  ['backup run', 'backup.run'],
  ['backup set', 'backup.set'],
  ['backup show', 'backup.show'],
  ['backup status', 'backup.status'],
  ['backup unlock', 'backup.unlock'],
  ['export', 'backup.export'],
  ['restore', 'backup.restore'],
] as const;

test('D.11 is closed and all 13 Backups leaves are covered actions', () => {
  expect(CLOSED_SLICES).toContain('D.11');
  expect(
    leaves
      .filter((leaf) => leaf.startsWith('backup ') || leaf === 'export' || leaf === 'restore')
      .sort(),
  ).toEqual(D11_LEAVES.map(([leaf]) => leaf).sort());
  for (const [leaf, id] of D11_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.11', status: null });
  }
});

/** D.12 is closed and all 9 Lifecycle & node prep leaves are covered actions. */
const D12_LEAVES = [
  ['up', 'lifecycle.up'],
  ['apply', 'lifecycle.apply'],
  ['destroy', 'lifecycle.destroy'],
  ['import', 'lifecycle.import'],
  ['cluster-bootstrap', 'lifecycle.cluster_bootstrap'],
  ['kubeconfig', 'lifecycle.kubeconfig'],
  ['argocd-password', 'lifecycle.argocd_password'],
  ['open argocd', 'lifecycle.open_argocd'],
  ['node prep', 'node.prep'],
] as const;

test('D.12 is closed and all 9 Lifecycle leaves are covered actions', () => {
  expect(CLOSED_SLICES).toContain('D.12');
  for (const [leaf, id] of D12_LEAVES) {
    expect({
      leaf,
      action: entries[leaf]?.action,
      slice: entries[leaf]?.slice,
      status: entries[leaf]?.status ?? null,
    }).toEqual({ leaf, action: id, slice: 'D.12', status: null });
  }
});

test('the fixed markers stay what the spec decided', () => {
  expect(entries.completion?.status).toBe('cli-only');
  for (const leaf of ['plan', 'login', 'upgrade-tier']) {
    expect(entries[leaf]?.status).toBe('unavailable');
  }
  expect(entries.init?.status).toBe('superseded');
});

test('report how much is still planned', () => {
  const planned = Object.values(entries).filter((e) => e.status === 'planned').length;
  console.log(`coverage: ${leaves.length} visible leaves, ${planned} planned`);
  expect(leaves.length).toBeGreaterThan(0);
});
