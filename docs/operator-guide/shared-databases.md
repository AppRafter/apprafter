---
description: "Letting two applications use one Postgres database or one Redis keyspace without sharing a password: creating the database, binding an application to it read-write or read-only, and what the platform refuses."
---

# Shared databases

Two applications that need the same rows have three options, and only one of
them is good.

They can share a connection string — one password, no way to revoke either
side, no way to make one of them read-only. They can each own a database and
copy data between them. Or one database can exist in its own right, with each
application holding its own credential to it.

A `SharedDatabase` is the third. It works for a PostgreSQL database and for a
Redis keyspace, and can be created in two ways depending on ownership:

- **Declare it in the bundle** when the database belongs to one repository or
  manifest package — keeps the database in the same review and sync as the
  applications that bind it.
- **Create it with `apprafter db create`** when the database must outlive any
  single repository (the case cross-repo sharing exists for).

## Declaring it in the bundle

A `SharedDatabase` is an ordinary namespaced resource, so a manifest package may
declare it right beside the `Application` objects that bind it (both in the same
namespace):

```cue
package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

orders: v1alpha1.#SharedDatabase & {
	metadata: {
		name:      "orders"
		namespace: "shop"
	}
	spec: {
		type: "pg"
		size: "small"
	}
}

web: v1alpha1.#Application & {
	metadata: {
		name:      "web"
		namespace: "shop"
	}
	spec: base: {
		image: "ghcr.io/example/web:v1"
		expose: port: 8080
		needs: pg: ref: "orders"
		env: DATABASE_URL: {claim: "pg.url"}
	}
}
```

The repository ships a complete worked pair in
`examples/applications/shared-database.cue` and
`examples/applications/shared-database-app.cue`. The standalone `#SharedDatabase`
example:

```cue
--8<-- "examples/applications/shared-database.cue"
```

Because the bundle's sync owns the `SharedDatabase` resource, deleting the
declaration alone fails while any consumer is still bound; however, removing the
last consumer *and* the `SharedDatabase` declaration in the same commit drops
the database once nothing references it.

Note that `metadata.name` must be unique within a namespace **regardless of
`spec.type`**: a `pg` and a `redis` database with the same name in one namespace
are still one Kubernetes `SharedDatabase` object (`RepeatedResourceWarning`), so
`apprafter app validate` and render refuse duplicate `(kind, namespace, name)`
triples. Give each backend its own name (e.g. `orders-pg` and `orders-redis`).

## Creating it separately with the CLI

Create a database out of band when it should survive every application bound to
it:

```bash
apprafter db create orders --type pg -n shop
apprafter db list -n shop
```

```text
 NAME     TYPE   READY   BOUND   BACKING
 orders   pg     true    0       shd_shop_orders
```

## Binding an application to it

One line in the application's `needs`:

```cue
spec: base: {
    image: "ghcr.io/example/web:v1"
    needs: pg: ref: "orders"
    env: DATABASE_URL: {claim: "pg.url"}
}
```

`DATABASE_URL` resolves to **this application's own credential** for the
shared database. Same rows, different login. Revoking one application's access
is removing its binding; nothing else changes.

A read-only consumer says so:

```cue
    needs: pg: {
        ref:    "orders"
        access: "ro"
    }
```

`ro` is enforced by the database server, not by agreement. A read-only
consumer's `INSERT` is refused by PostgreSQL itself.

## The first binding needs approval

Attaching an application to a shared database is a one-line edit with a large
consequence — it reaches a neighbour's data, and the neighbour is the one who
bears it. So the first binding of each (application, database) pair pauses for
approval, the same gate destructive changes use:

```bash
apprafter migration list
apprafter migration approve <plan>
```

`migration list` spans every namespace, and `approve` resolves the plan's
namespace from its name.

Not gated: re-deploying an application that is already bound, and narrowing a
binding from read-write to read-only. Gated: widening read-only to
read-write, which is a different exposure from the one that was approved.

Also not gated, and worth knowing: a **brand-new** application whose first
version already declares the `ref`. The gate watches for an application
acquiring reach it did not have, and a new application has no previous state
to compare against. Creating one still requires the ability to deploy into the
namespace that holds the data.

## What sharing a Postgres database actually gives you

A table created by one consumer belongs to a **group** that every consumer of
that database is a member of — not to whichever application happened to run
the migration. Without that, the usual shared-database failure appears as "my
neighbour's migration broke my app" rather than as a permission error anyone
recognises.

It means you can run migrations from either side, and both sides keep working.

## Extensions

Extensions belong to the database rather than a consumer, so two consumers
cannot ask for conflicting sets. In a CUE manifest, each element of
`SharedDatabase.spec.extensions` is a **struct, not a string** (`["vector"]`
fails type validation):

```cue
spec: {
	type: "pg"
	extensions: [
		{name: "vector"},
		{name: "pg_trgm"}, // optional: version, schema
	]
}
```

Fields per entry: `name` (required), `version` (optional; defaults to the
extension's control file), and `schema` (optional). Removing an entry from the
list means absent — there is no `ensure` field. The same flags on the CLI:

```bash
apprafter db create orders --type pg --extension vector --extension pg_trgm -n shop
```

The allow list is bounded (`CREATE EXTENSION` runs with superuser rights on a
cluster every tenant shares): `vector`, `pg_trgm`, `pgcrypto`, `citext`,
`hstore`, `uuid-ossp`, `unaccent`, `btree_gin`, `btree_gist`, `intarray`, and
`ltree`. An extension the running database image does not provide is reported on
the database, naming it.

## A shared cache

Declare a shared Redis keyspace in the bundle (`persistent: true` is optional
and keeps data across deletion):

```cue
spec: {
	type:       "redis"
	persistent: true
}
```

Or create it via the CLI (with `--persistent` if needed — `--persistent` is
refused on `pg` rather than ignored):

```bash
apprafter db create events --type redis --persistent -n shop
```

Bind from an application:

```cue
    needs: redis: ref: "events"
    env: {
        REDIS_URL:            {claim: "redis.url"}
        REDIS_CHANNEL_PREFIX: {claim: "redis.channelPrefix"}
    }
```

Both consumers land on the same keyspace **and the same channel prefix**, so
they can publish to each other. Prefix your channel names with
`REDIS_CHANNEL_PREFIX`; that is the range your credential is allowed to use.

## Deleting one

Refused while anything is bound, by the CLI and by the cluster both:

```text
shared database 'orders' still has 2 bound application(s): reporter-pg, web-pg.
Remove `ref` from each application's `needs` block first — deleting the
database would take their data with it.
```

Removing a consumer — deleting the application, or dropping the `ref` line —
drops **that consumer's credential and nothing else**. The database and its
data are never touched by a consumer's lifecycle. That is the property the
whole thing exists for, and it holds whether the consumer left tidily or was
deleted outright. If revoking that credential cannot complete (after the
five-minute lock wait or when the backend or its admin secret is unreachable),
the delete still finishes and `apprafter db status` prints the leftover role or
ACL user under `Left-behind:` (from the `ConsumerRoleNotDropped` Event on the
`SharedDatabase`).

Once nothing is bound, `apprafter db rm orders -n shop` deletes the database
and its data. Nothing is retained.

## What is not available

- **Sharing across namespaces.** A `ref` that names another namespace is
  refused with its own message. The namespace is the trust boundary.
- **A third access level between `ro` and `rw`.** Ownership of the shared
  objects stays with the platform's group.
- **Arbitrary SQL from a manifest.** Extensions are the bounded exception.

---

The mechanism — how the roles are built, why the platform executes SQL at all,
and what happens on delete — is [Shared databases on a running
cluster](../how-it-works/shared-databases.md).
