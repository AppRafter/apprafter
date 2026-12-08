// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Mock handlers and stateful in-memory fixtures for the Data screen (D.8).
import { CORE_ERROR_CODES } from '../generated/core-errors';
import type { DbCreateExecuted } from '../generated/DbCreateExecuted';
import type { DbCreateForm } from '../generated/DbCreateForm';
import type { DbCreatePrepared } from '../generated/DbCreatePrepared';
import type { DbRemoveExecuted } from '../generated/DbRemoveExecuted';
import type { DbRemoveForm } from '../generated/DbRemoveForm';
import type { DbRemovePrepared } from '../generated/DbRemovePrepared';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import type { NamedSharedDatabase } from '../generated/NamedSharedDatabase';
import type { PlanView } from '../generated/PlanView';
import type { SharedDatabaseDetail } from '../generated/SharedDatabaseDetail';
import type { SharedDatabaseRow } from '../generated/SharedDatabaseRow';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { UiError } from '../generated/UiError';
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
  extensionUnavailable: null,
  notReadyReason: db.notReadyReason,
  notReadyMessage: db.notReadyMessage,
});

const DNS_1123 = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;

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
  readonly hasTarget: (target: string) => boolean;
  readonly storeRefusal: (target: string) => UiError;
  readonly trace: (kind: string, id: string) => void;
}

export function dataHandlers(ctx: DataMockContext): Record<string, Handler> {
  const dbs = seedDatabases();
  const listFor = (target: string): StoredDb[] => dbs.get(target) ?? [];

  return {
    data_db_list: (args) =>
      ctx.live(
        args,
        (target) => ({
          reach: { status: 'reached' },
          report: listFor(target).map(rowOf),
          at: D5_FIXTURES.at,
        }),
        'data-db',
      ),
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
  };
}

export const DATA_CORE_ERROR_SAMPLE = CORE_ERROR_CODES.TARGET_NOT_FOUND;
