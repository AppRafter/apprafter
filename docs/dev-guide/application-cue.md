---
description: "Field-by-field guide to the CUE manifest that describes an application — image, expose, resources, needs, and per-environment overrides."
---

# Writing Application.cue

AppRafter applications are described by a CUE manifest that lives in the
`apprafter/` directory of your repository. Edit it, commit, push — there is no
rendered-output branch to maintain and no local pre-commit step to run. What
happens between the push and a running Deployment is
[GitOps and the CUE plugin](../how-it-works/gitops-and-the-cue-cmp.md).

## The canonical filename

Put your manifest at `apprafter/Application.cue`, in the root of your
repository or in the path you registered with `apprafter app add`.

Two things are compiled, not one: **every** `.cue` file under an `apprafter/`
directory, whatever it is called, and **any** file whose own name starts with
`apprafter`. So keep stray CUE out of both — an `apprafter-notes.cue` beside
your source will be compiled and will fail the build. Why it works that way is
[GitOps and the CUE plugin](../how-it-works/gitops-and-the-cue-cmp.md#what-makes-a-repository-cue).

For a monorepo, each service gets its own `apprafter/Application.cue`.

## Minimal manifest

```cue
// apprafter/Application.cue
package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

app: v1alpha1.#Application & {
    metadata: {
        name:      "my-service"
        namespace: "apprafter"   // CLI default; use one namespace per product/repo (see Choosing a namespace)
    }
    spec: base: {
        image:    "ghcr.io/my-org/my-service:1.0.0"
        replicas: 1
        expose: {
            port:    8080
            network: "internal"
        }
        env: {
            LOG_LEVEL: "info"
        }
    }
}
```

### Field reference

All fields live under `spec.base` (or `spec.environments.<env>` for
overrides — see below).

| Field             | Type                        | Notes                                               |
| ----------------- | --------------------------- | --------------------------------------------------- |
| `image`           | `string`                    | OCI image reference. Required (via base or all envs). |
| `imagePolicy.resolve` | `"digest" \| "off"` (default `"digest"`) | `digest`: the operator re-resolves the tag to its current registry digest every reconcile, so pushing a moved tag rolls the Deployment. `off`: render the reference verbatim. |
| `replicas`        | `int & >=0`                 | Zero is valid (scale-to-zero). Defaults to 1 at render time. |
| `resources.requests` / `resources.limits` | `[string]: string` | Optional. Omitting `resources` is not an omission: the platform supplies defaults and VPA vertically right-sizes the running pod; writing any `resources` block is an **opt-out from VPA** for that application and environment ([Resources and autoscaling](resources-and-autoscaling.md)). Keys are `cpu`, `memory`, `ephemeral-storage`; the webhook checks quantities (`"100m"`, `"128Mi"`) and `request <= limit`. |
| `expose.port`     | `int & >0 & <=65535`        | Container listen port (`targetPort`). The rendered Kubernetes Service always listens on port `80` and forwards to `expose.port`. Required when `expose` is set on `base`. |
| `expose.network`  | `"public" \| "internal" \| "vpn"` (default `"internal"`) | Visibility. `public` emits an HTTPRoute on the platform Gateway; `internal` is ClusterIP only; `vpn` is reserved and rejected by the webhook today. |
| `expose.hostname` | `string \| [...string]`     | One or more public hostnames. Read only when `network: "public"`, where the webhook requires it and checks each is a DNS-1123 subdomain. |
| `expose.tls`      | `bool` (default `true`)     | Read only when `network: "public"`, where it defaults to `true` (writing `tls: true` is unnecessary; `tls: false` is webhook-rejected because the route attaches to `:443`). Setting `expose.tls` without `network: "public"` is rejected as inert — internal traffic never uses it ([The public route](../how-it-works/the-public-route.md)). |
| `env`             | `[string]: string \| {claim: string} \| {secret: string}` | A literal string, or a reference to a claim field or a sealed secret — see *Referencing claims and secrets* below. |
| `needs`           | `#Needs`                    | Declared platform-service dependencies — see *Declaring dependencies* below. |
| `environments`    | `[string]: override`        | Per-environment overrides. Lives under `spec`, not `spec.base` — see *Multi-environment patterns* below. |

The admission webhook enforces non-empty `image` and the
cross-field rule (image must be reachable through `spec.base.image`
or every `spec.environments[*].image`). The CRD OpenAPI schema
rejects negative replicas and out-of-range port numbers.

Two complete manifests, if you would rather read one than a field table:
[this documentation site](../how-it-works/deploying-the-docs-site.md#the-manifest-in-full)
is little more than `image`, `replicas` and a public `expose`, and
[the landing site and its CMS](../how-it-works/deploying-the-landing-and-cms.md#the-manifests-in-full)
adds a `needs.pg`, one `env` value bound to a claim field and another bound to a
sealed secret. Each page also says what its manifest deliberately leaves out,
which is the half a field table cannot show you.

### Declaring dependencies — the `needs` block

`spec.base.needs` declares the backing services and storage your
workload requires. The operator provisions each on demand (a
`ResourceClaim` per entry), pauses the Application until they are
ready, and writes the connection details to a `Secret`. Nothing is
injected into your container automatically: you name the env-vars you
want and bind them to claim fields yourself (see *Referencing claims
and secrets* below).

```mermaid
flowchart TD
    N["needs entry"] --> RC["ResourceClaim<br/>(one per entry)"]
    RC --> P["provisioner creates<br/>the backend"]
    P --> S["connection Secret<br/>(url, user, pass,<br/>host, port, db)"]
    S --> E["env var bound to<br/>claim.&lt;need&gt;.&lt;field&gt;"]
    E --> C["your container"]
```

The Application stays paused at `AwaitingResourceClaim` until every
claim is ready, so your container never starts without the connection
details it binds.

```cue
spec: base: {
    image:    "ghcr.io/my-org/api:1.0.0"
    replicas: 1
    needs: {
        pg:    { selector: { tier: "integrated" }, size: "small" }
        redis: { selector: { tier: "integrated" } }
        disk:  { size: "1Gi", mountPath: "/data" }
    }
}
```

| Need | What you get | How you reach it |
| ---- | ------------ | ---------------- |
| `pg` | A Postgres database + role (CloudNativePG). | A connection `Secret` keyed `url`, `user`, `pass`, `host`, `port`, `db` — referenced as `claim.pg.<field>`. |
| `redis` | An isolated Redis-compatible logical DB (Dragonfly). | A connection `Secret` keyed `url`, `user`, `pass`, `host`, `port`, `db`, `channelPrefix` — referenced as `claim.redis.<field>`. |
| `disk` | A persistent `ReadWriteOnce` volume. | Mounted at `mountPath` (pins `replicas: 1`, `strategy: Recreate`). |

**Named, multiple dependencies.** Each key accepts a single entry
(above) **or an array of named entries**. A named entry provisions
its own claim, addressed by name as `claim.<type>.<name>.<field>`:

```cue
needs: {
    pg: [
        { name: "primary",   selector: { tier: "integrated" } },
        { name: "analytics", selector: { tier: "integrated" } },
    ]
    disk: [
        { name: "uploads", size: "5Gi", mountPath: "/var/uploads" },
        { name: "cache",   size: "1Gi", mountPath: "/var/cache" },
    ]
}
```

Here the two databases are reached as `claim.pg.primary.url` and
`claim.pg.analytics.url` (an unnamed single `pg` stays plain
`claim.pg.url`). Each disk mounts at its own path. Within a type,
every `name` (or, for an unnamed disk, the last `mountPath` segment)
must be unique, and at most one entry per type may be unnamed.

`apprafter app scaffold --needs <pg|redis|disk>` (repeatable) emits
a starter `needs` block for you. To bind a standalone
`SharedDatabase` instead of provisioning an app-owned one, use
`needs.<type>.ref: "<db-name>"` (with optional `access: "ro"` or
`"rw"` — defaults to `"rw"`), covered in [shared databases](../operator-guide/shared-databases.md).
The full operational guides —
provisioning, isolation, retention, and GC — live in the operator
guide: [Postgres](../operator-guide/postgres.md),
[Redis](../operator-guide/redis.md),
[persistent disk](../operator-guide/persistent-disk.md).

### Referencing claims and secrets

An `env` value is one of three things: a literal string, a **claim
reference**, or an **external secret reference**. The operator resolves
the latter two into a Kubernetes `secretKeyRef`, so the value itself
never appears in your manifest or in Git.

```cue
spec: base: {
    image: "ghcr.io/my-org/api:1.0.0"
    needs: {
        pg:    { selector: { tier: "integrated" } }
        redis: { selector: { tier: "integrated" } }
    }
    env: {
        LOG_LEVEL:    "info"                    // literal
        DATABASE_URL: claim.pg.url              // claim reference
        DB_HOST:      claim.pg.host             // any decomposed field
        REDIS_URL:    claim.redis.url
        STRIPE_KEY:   secret: "stripe/api-key"  // external secret
    }
}
```

**You choose the env-var names.** Declaring `needs.pg` provisions a
database and writes its connection `Secret`; it does not put anything in
your container's environment. An app that wants `DATABASE_URL` must bind
it, as above.

`claim.<type>.<field>` — or `claim.<type>.<name>.<field>` for a named
entry — is a bare CUE selector. The `claim` value is generated from your
own `needs` block by the CUE CMP at render time, and by `apprafter app
validate` locally, so referencing a field you did not provision is a
compile error rather than a runtime surprise. The available fields are
exactly the connection-`Secret` keys listed in the table above; `disk`
has none, since a volume is mounted rather than referenced.

`secret: "<name>/<key>"` reads a `Secret` **in the application's own
namespace**. Create it with
[`apprafter secret seal`](../reference/cli/secret.md) — and pass that
namespace explicitly, because `secret seal` defaults to
`apprafter-system` (where platform credentials live). A sealed secret is
bound to the namespace it was sealed for; if the app cannot find it the
operator reports `EnvSecretMissing`.

### Egress profiles — `needs` also gates the network

Declaring a network need does more than wire a connection string: it
opens the **only** path your pods have to that backend. The operator
emits one egress `CiliumNetworkPolicy` per Application that selects your
pods on egress (making them default-deny on egress) and allows DNS,
same-namespace traffic, the external internet, and exactly the in-cluster
services you declared. An app with `needs.pg` can reach the shared
Postgres; an app **without** it cannot — the attempt is dropped at the
Cilium datapath. So if a workload talks to an in-cluster backend, declare
it as a need; an undeclared reach is denied by design.

How wide the baseline is depends on a cluster-wide posture, the
`PlatformStack.spec.network.egress.profile`, which a platform operator
sets with `apprafter platform egress set <profile>`:

| Profile | Baseline allows (besides your declared needs) |
| --- | --- |
| `internet` (default) | DNS + same-namespace + the external internet. |
| `internal` | DNS + same-namespace (no external internet). |
| `strict` | DNS only (even same-namespace egress is denied). |

The per-need allow rules are emitted at **every** profile — tightening the
profile never blocks a declared dependency. `needs.disk` adds no egress
rule (a mounted volume has no network target). The full guide — observing a
Hubble drop, flipping the profile — is the operator guide's
[egress gated by declared dependencies](../operator-guide/egress-policy.md).

### Calling a sibling service

Every exposed application gets a ClusterIP Service on **port `80`**, forwarding
to `expose.port` inside the pod. To call a sibling service from `env`, use the
Service hostname without appending `expose.port`:

```cue
env: {
    API_URL:        "http://api"                 // same namespace, port 80
    BILLING_URL:    "http://billing.finance.svc" // explicit namespace, port 80
}
```

## Choosing a namespace

The AppRafter operator reconciles `Application` CRs in **any** namespace — it
is not restricted to `apprafter`. `apprafter` is only the CLI and scaffold
default for quick evaluation, not the place where unrelated workloads belong.

Use **one namespace per product, repository, or manifest bundle**:

- Every workload in a manifest package shares one `metadata.namespace`, so sibling
  services reach each other cleanly (`http://<app>`) and `SharedDatabase`,
  `SharedVolume`, and `JetStream` boundaries stay scoped to that product.
- Put separate products or teams in separate namespaces so they do not share a
  JetStream account or network trust boundary.
- If you deploy the same manifest to multiple environments on one cluster, omit
  `metadata.namespace` from the file and supply it per deployment with
  `apprafter app add --namespace` — see [Deploying more than one environment](environments.md).

## Multi-environment patterns

`spec.environments` holds per-environment overrides. Which one applies
is a property of the deployment, not of the cluster: `apprafter app add
--env staging` registers a deployment carrying
`spec.environment: "staging"`, and the operator unifies
`spec.environments.staging` onto `spec.base` before rendering
Register the same manifest twice with different `--env`
values and you get two independent deployments from one file — [Deploying
more than one environment](environments.md) covers that end to end,
including the namespaces the two deployments need.

Merge rules, per field:

- `image`, `replicas` — **replace**: a value set in the environment
  overwrites the base value.
- `expose`, `imagePolicy` — **merge per subfield**: fields the
  environment sets win, fields it omits inherit from base — so an
  environment overriding only `network` keeps the base `port`.
- `resources` — **merge per key** inside `requests` and `limits`, so an
  environment setting `limits.memory` does not drop the base
  `limits.cpu`.
- `env` — **merge with override-wins**: base env-vars are preserved
  and environment-specific vars are added; if the same key appears
  in both, the environment value wins.
- `needs` — **deep-merge per entry**: scalar service subfields override
  base while omitted subfields inherit (`selector` map-merges with
  override-wins); arrays match by `name` (keeping untouched base
  entries); `disk` matches by derived identity name; `jetstream`
  inherits omitted `streams`/`consume` and merges entries by `name` or
  `(from, stream, durable)`. Scalar overrides refuse a silent `name`
  rename (omit/repeat `name`, or use array syntax to add another claim).

```cue
// apprafter/Application.cue
package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

app: v1alpha1.#Application & {
    // No `metadata.namespace` here on purpose: a manifest that pins
    // one renders the same object for every environment, so the two
    // deployments would collide. Leave it out and each deployment
    // takes the namespace you pass to `apprafter app add --namespace`.
    metadata: name: "parser"
    spec: {
        base: {
            image:    "ghcr.io/my-org/parser:1.2.0"
            replicas: 2
            expose: {
                port:    8080
                network: "internal"
            }
            env: {
                LOG_LEVEL: "info"
                DB_HOST:   "postgres.svc"
            }
        }
        environments: {
            dev: {
                replicas: 1
                env: {
                    LOG_LEVEL: "debug"   // overrides base LOG_LEVEL
                }
            }
            prod: {
                replicas: 5
                expose: {
                    // `port` inherits from base (subfield merge)
                    network:  "public"
                    hostname: "parser.example.com"
                }
            }
        }
    }
}
```

Registered with `apprafter app add --env dev`, the operator renders:

- `image`: `ghcr.io/my-org/parser:1.2.0` (from base, no dev override)
- `replicas`: 1 (dev overrides base)
- `expose`: `port: 8080`, `network: "internal"` (base unchanged)
- `env`: `{ LOG_LEVEL: "debug", DB_HOST: "postgres.svc" }` (merge, dev wins on LOG_LEVEL)

With `--env prod`:

- `image`: `ghcr.io/my-org/parser:1.2.0`
- `replicas`: 5
- `expose`: `port: 8080` inherited from base, `network: "public"` and
  `hostname` from prod (subfield merge)
- `env`: `{ LOG_LEVEL: "info", DB_HOST: "postgres.svc" }` (base unchanged)

Registered without `--env`, the operator uses `spec.base` directly
without applying any environment overlay.

## Troubleshooting compile errors

When CUE compilation fails, Argo CD surfaces the error in the
Application sync status. The sync operation shows `ComparisonError`
or `SyncError`; the full error output is in the sync log.

### Viewing the error

In the Argo CD UI: open the Application → click the sync status
badge → expand the error accordion. The CMP wrapper normalizes
CUE errors to a single-line summary in the badge, with the full
`cue export` stderr in the expandable details.

Reading the same thing from a shell, including the plugin's own log, is on
[GitOps and the CUE plugin](../how-it-works/gitops-and-the-cue-cmp.md#reading-it-when-it-goes-wrong).

### Common errors

**`package "apprafter.io/schemas/v1alpha1" not found`**

The import path must match exactly. Confirm the `package` directive
at the top of your file and the import string.

Do **not** vendor the schemas into your repository: whatever you put under
your own `<your-repo>/cue.mod/pkg/` is overwritten at sync time and only diverges from what
actually renders
([why](../how-it-works/gitops-and-the-cue-cmp.md#what-the-sidecar-does-to-your-checkout)).
To run `cue` by hand, use `apprafter app validate` — it lays out the same
workspace the sidecar does.

**`field not allowed: <field-name>`**

The CUE schema uses `close()` semantics in some contexts. Check that
every field you write appears in the [field reference](#field-reference)
above.
`needs` is supported (see *Declaring dependencies* above); fields
from future spec versions (`autoscale`, `confidential`) are not yet
in v1alpha1 and will produce this error.

**`conflicting values ... (mismatched types)`**

A CUE unification conflict. Typically caused by assigning a string
to an integer field or vice versa. Check `expose.port` (integer),
`replicas` (integer), and `env` values (a literal string, or a `claim` /
`secret` reference — see *Referencing claims and secrets*).

**Admission-webhook rejection after sync**

If CUE compiles cleanly but the operator status shows a webhook
error, the issue is a cross-field invariant the CRD OpenAPI schema
cannot express. Common causes:

- `image` is empty in `spec.base` and not present in every
  `spec.environments[*]` entry. Every environment that lacks its own
  `image` inherits from base; if base has no image either, the
  webhook rejects the CR.
- `env` key does not match `^[A-Z_][A-Z0-9_]*$`. Lowercase or
  special characters in env-var keys are rejected.
- `env` key contains a character outside DNS-1123 (dot, slash, etc.).

## Registering your application

After committing and pushing `apprafter/Application.cue`, register
the repository with Argo CD so it tracks your repo:

```sh
# From the root of your application repository:
apprafter app add

# Or with an explicit URL:
apprafter app add https://github.com/my-org/my-service.git
```

`app add` creates an Argo CD `Application` CR that points at your
repository. The CUE CMP kicks in on the first sync and the
AppRafter operator reconciles the generated `Application` CR into
a running Deployment.

## Where to look next

- [Per-environment deploy](../how-it-works/per-environment-deploy.md) —
  what the operator folds onto `spec.base` when it renders, field by
  field, and why the environment belongs to the deployment rather than
  to the manifest.
- [GitOps and the CUE plugin](../how-it-works/gitops-and-the-cue-cmp.md) —
  what happens between the push and a running Deployment, and why the
  `claim` binding resolves without you declaring it.
- [Worked example: the landing site and its CMS](../how-it-works/deploying-the-landing-and-cms.md)
  — two manifests from this repository in full, with a declared Postgres
  dependency, per-environment overrides on both, and a second copy of one
  application at another hostname.
- [Worked example: this documentation site](../how-it-works/deploying-the-docs-site.md)
  — the simplest shape there is, and a section on what its manifest
  deliberately leaves out.
- [Developer quickstart](./quickstart.md) — scaffold and
  register a first Application end-to-end.
