// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! CNPG CR builders + claim-derivation pure helpers (Phase 2.4c).
//!
//! Every function here is pure (`-> serde_json::Value` / `String` /
//! `Vec`), so the whole module is unit-testable without a cluster. The
//! reconcile loop (`reconcile.rs`) wires these into SSA-applies +
//! read-modify-write of the shared CNPG `Cluster`.

use serde_json::{json, Value};

/// Max length of a Postgres identifier (`NAMEDATALEN - 1` = 63 bytes).
const PG_IDENT_MAX: usize = 63;

/// The Postgres OPERAND image every provisioner-created CNPG `Cluster` runs,
/// emitted as `spec.imageName` by [`cluster_object`].
///
/// Pinned because customer data must not follow a chart default. Left unset,
/// CNPG fills `spec.imageName` from the image its operator compiles in, so a
/// `cloudnative-pg` chart bump silently changes the Postgres build that NEW
/// clusters get (a fresh install, a recreated `platform-postgres`) while
/// existing ones keep theirs. Chart 0.29.0 (operator 1.30.0) moves that
/// default from 18.3 to 18.4.
///
/// The value is exactly the default of operator 1.29.1, which ships in chart
/// 0.28.2, the only version `component_cloudnative-pg.cue` has ever pinned
/// (`pkg/versions/versions.go` at tag v1.29.1: `DefaultImageName =
/// "ghcr.io/cloudnative-pg/postgresql:18.3-system-trixie"`). CNPG's mutating
/// webhook already stored that string in `spec.imageName` when each existing
/// cluster was created, so emitting it changes no value, bumps no generation
/// and restarts no instance. CNPG rolls a pod only when the requested image
/// differs from `status.pgDataImageInfo.image` (`reconcileImage`) and the
/// pod's image differs from `status.image` (`checkPodImageIsOutdated`).
/// Measured on kind with operator 1.29.1 on 2026-09-22: same pod UID and
/// same `pg_postmaster_start_time()` after the apply.
///
/// **Changing this value is a deliberate Postgres minor upgrade.** CNPG rolls
/// every instance of every provisioner-created Cluster ("the instance is using
/// a different image"), which is downtime on a single-instance cluster. Do it
/// on purpose, in its own release, with a compatibility note. A chart bump
/// with this value unchanged still rolls each instance ONCE, to upgrade the
/// instance manager (the bootstrap image), but the Postgres build stays put.
///
/// **Never delete it from the apply body.** Once this field manager owns
/// `spec.imageName`, an apply that omits it prunes the field, and CNPG's
/// webhook re-defaults it IN THE SAME REQUEST to whatever the running operator
/// compiles in. That is an unplanned minor upgrade (measured: 18.3 to 18.4
/// under operator 1.30.0).
pub const CNPG_OPERAND_IMAGE: &str = "ghcr.io/cloudnative-pg/postgresql:18.3-system-trixie";

/// Derive a deterministic, valid Postgres identifier for a claim's role
/// and database from its `(namespace, name)`.
///
/// The result is `claim_<ns>_<name>` with every character that is not
/// lowercase-ASCII-alphanumeric folded to `_`, lowercased, and truncated
/// to 63 bytes. The `claim_` prefix guarantees a leading letter (Postgres
/// identifiers must start with a letter or underscore), so a claim whose
/// namespace/name begins with a digit is still valid.
///
/// The same claim always derives the same identifier — provisioning is
/// idempotent: a re-reconcile of an already-provisioned claim targets the
/// same role + database.
///
/// Use this ONLY for Postgres-internal names (the role, the database, the
/// `Database.spec.owner`). The Kubernetes object names (`Database` CR and
/// password `Secret` `metadata.name`) use [`k8s_name`] instead — `_` is a
/// valid Postgres identifier char but not a valid DNS-1123 name char.
///
/// TODO(2.x, collision-safety): the fold is not injective (`(ns="a_b",
/// name="c")` and `(ns="a", name="b_c")` both map to `claim_a_b_c`), and
/// 63-byte truncation collides long names. Add a hash suffix before
/// multi-tenant GA.
pub fn pg_identifier(namespace: &str, name: &str) -> String {
    let mut out = String::with_capacity(PG_IDENT_MAX);
    out.push_str("claim_");
    for ch in format!("{namespace}_{name}").chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '_'
        };
        out.push(mapped);
    }
    out.truncate(PG_IDENT_MAX);
    out
}

/// Derive a deterministic, DNS-1123-safe Kubernetes object name for a
/// claim's CNPG `Database` CR and password `Secret` from its
/// `(namespace, name)`.
///
/// Distinct from [`pg_identifier`]: a Kubernetes `metadata.name` must be a
/// DNS-1123 label (`[a-z0-9-]`, start + end alphanumeric), so
/// non-alphanumerics fold to `-` (NOT `_`), and any trailing `-` left by
/// the fold or the 63-byte truncation is trimmed. The `claim-` prefix
/// guarantees a leading letter; trimming guarantees a trailing
/// alphanumeric.
///
/// TODO(2.x, collision-safety): same non-injectivity as [`pg_identifier`]
/// — add a hash suffix before multi-tenant GA.
pub fn k8s_name(namespace: &str, name: &str) -> String {
    operator_core::retained_claim_snapshot_name(namespace, name)
}

/// Build the application DSN for a provisioned role/database against the
/// CNPG cluster's read-write endpoint (`<cluster>-rw`).
pub fn dsn(role: &str, password: &str, db: &str, cluster: &str, ns: &str) -> String {
    format!("postgresql://{role}:{password}@{cluster}-rw.{ns}.svc:5432/{db}")
}

/// Guaranteed backend resources (2.16d). requests==limits (Guaranteed QoS);
/// shared_buffers must be coherent with `memory` (CNPG >=1.19 webhook).
#[derive(Clone, Debug, PartialEq)]
pub struct BackendResources {
    pub cpu: String,
    pub memory: String,
    pub ephemeral_storage: String,
    pub shared_buffers: String,
}
impl BackendResources {
    /// T1 Guaranteed fallback for CNPG Postgres (docs/measurements/2.16d-baseline-2026-08-08.md).
    pub fn cnpg_t1() -> Self {
        Self {
            cpu: "100m".into(),
            memory: "256Mi".into(),
            ephemeral_storage: "1Gi".into(),
            shared_buffers: "32MB".into(),
        }
    }

    /// T1 Guaranteed fallback for the shared Dragonfly (redis) pool instance
    /// (docs/measurements/2.16d-baseline-2026-08-08.md). `memory` (320Mi,
    /// req==limit → Guaranteed QoS) sits ABOVE the ADR-0042 ~287MB structural
    /// floor at the 1024-claim cap; `--maxmemory=256mb` (the Dragonfly server
    /// flag, emitted by `dragonfly_object`) is set BELOW that cgroup limit so
    /// the process caps its own RSS with headroom before the kernel OOM-kills
    /// it. `shared_buffers` is unused (a Postgres-ism Dragonfly ignores) and
    /// left empty here.
    pub fn dragonfly_t1() -> Self {
        Self {
            cpu: "50m".into(),
            memory: "320Mi".into(),
            ephemeral_storage: "1Gi".into(),
            shared_buffers: String::new(),
        }
    }
}

/// Build the CNPG `Cluster` SSA apply body. Sole-owned by the
/// provisioner's field manager — `spec.managed.roles` is appended to via
/// a read-modify-write loop, NOT through this body (the unkeyed list
/// would clobber co-owned entries under SSA).
///
/// `res` gives the pod Guaranteed QoS (requests==limits, incl.
/// `ephemeral-storage`) and a `shared_buffers` that must be coherent with
/// the memory limit — CNPG >=1.19's webhook rejects an incoherent pair.
///
/// The CR carries the `apprafter.io/managed-by` ownership stamp — the same
/// label [`basic_auth_secret`] puts on the role password Secret and
/// `dragonfly_object` puts on a pool instance. This is LOAD-BEARING for the
/// reaper (ADR 0042 §9), not inventory decoration; see the comment on the
/// label itself.
pub fn cluster_object(
    name: &str,
    ns: &str,
    instances: i64,
    storage: &str,
    res: &BackendResources,
) -> Value {
    json!({
        "apiVersion": "postgresql.cnpg.io/v1",
        "kind": "Cluster",
        "metadata": {
            "name": name,
            "namespace": ns,
            // Ownership stamp, spelled exactly as `basic_auth_secret` and
            // `dragonfly::dragonfly_object` spell it. LOAD-BEARING: the
            // reaper (ADR 0042 §9) LISTs its candidates under this selector,
            // so a `Cluster` this operator did not create can never become
            // one — whatever it is called.
            //
            // It is the SECOND of the CNPG arm's two gates. The first is that
            // the name must appear as a value in the reaper's
            // `ProviderIndex.cnpg_cluster` map, i.e. some `ServiceProvider`
            // config points at it; this label is what stops a `Cluster` a
            // user happened to name `platform-postgres` in the CNPG namespace
            // from being reaped on the strength of that name alone.
            //
            // A `Cluster` created before this stamp existed simply stops being
            // a candidate until the provisioner's next SSA apply marks it,
            // which happens on every reconcile of any pg claim — the safe
            // direction, and self-healing.
            "labels": {
                "apprafter.io/managed-by": "apprafter",
            },
        },
        "spec": {
            "instances": instances,
            // The operand image, pinned. See `CNPG_OPERAND_IMAGE` for why,
            // and why this line must never be deleted.
            "imageName": CNPG_OPERAND_IMAGE,
            "storage": {
                "size": storage,
            },
            "resources": {
                "requests": {
                    "cpu": res.cpu,
                    "memory": res.memory,
                    "ephemeral-storage": res.ephemeral_storage,
                },
                "limits": {
                    "cpu": res.cpu,
                    "memory": res.memory,
                    "ephemeral-storage": res.ephemeral_storage,
                },
            },
            "postgresql": {
                "parameters": {
                    "shared_buffers": res.shared_buffers,
                },
            },
        },
    })
}

/// Build the CNPG `Database` SSA apply body. `owner` must reference an
/// existing managed role — create the role first; CNPG retries the
/// Database until the owner exists.
pub fn database_object(
    name: &str,
    ns: &str,
    cluster: &str,
    db: &str,
    owner: &str,
    ensure: &str,
    extensions: &[operator_core::PgExtension],
) -> Value {
    let mut spec = json!({
        "cluster": { "name": cluster },
        "name": db,
        "owner": owner,
        // `present` (provision) or `absent` (GC drop). The GC re-sends
        // the FULL body with `ensure: absent` — NOT a partial SSA apply,
        // which would strip cluster/name/owner that this same field
        // manager owns and break the drop.
        "ensure": ensure,
    });

    // 2.29 (ADR 0066 §4): declarative extensions, emitted only when the
    // claim asks for any — an empty list would be a statement that the
    // database should have NO extensions, which is a different claim from
    // "this manifest does not manage extensions" and would fight anything a
    // user created by hand.
    //
    // `ensure` is not set per entry: the platform expresses removal by
    // dropping the entry from the list, and CNPG's own default is `present`.
    // Nothing here ever asks for a CASCADE — `DROP EXTENSION` failing on a
    // dependent object is the outcome we want surfaced (measured: it names
    // the dependency), because a silent cascade would delete a column
    // default on a manifest edit whose author was tidying a list.
    if !extensions.is_empty() {
        let list: Vec<Value> = extensions
            .iter()
            .map(|e| {
                let mut o = serde_json::Map::new();
                o.insert("name".into(), json!(e.name));
                if let Some(v) = e.version.as_deref() {
                    o.insert("version".into(), json!(v));
                }
                if let Some(s) = e.schema.as_deref() {
                    o.insert("schema".into(), json!(s));
                }
                Value::Object(o)
            })
            .collect();
        spec["extensions"] = Value::Array(list);
    }

    json!({
        "apiVersion": "postgresql.cnpg.io/v1",
        "kind": "Database",
        "metadata": {
            "name": name,
            "namespace": ns,
        },
        "spec": spec,
    })
}

/// Build the `kubernetes.io/basic-auth` password Secret CNPG reads for a
/// managed role. The `cnpg.io/reload: "true"` label makes CNPG pick up a
/// rotated password without an operator restart; the secret lives in the
/// CNPG cluster's namespace.
pub fn basic_auth_secret(name: &str, ns: &str, role: &str, password: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": name,
            "namespace": ns,
            "labels": {
                "cnpg.io/reload": "true",
                "apprafter.io/managed-by": "apprafter",
            },
        },
        "type": "kubernetes.io/basic-auth",
        "stringData": {
            "username": role,
            "password": password,
        },
    })
}

/// Build one `spec.managed.roles[]` entry: a login, non-superuser role
/// whose password lives in the named basic-auth Secret.
pub fn managed_role_entry(role: &str, secret_name: &str) -> Value {
    json!({
        "name": role,
        "ensure": "present",
        "login": true,
        "superuser": false,
        "passwordSecret": { "name": secret_name },
    })
}

fn sha256_8hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(8);
    for b in &hash[..4] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Derive a length-safe (`<= 63` byte) PostgreSQL rotation slot role name
/// (`<base>_a` / `<base>_b`, hashed prefix when `base_role` exceeds 61 bytes).
pub fn rotation_slot_role(base_role: &str, slot: char) -> String {
    if base_role.len() <= PG_IDENT_MAX - 2 {
        format!("{base_role}_{slot}")
    } else {
        format!("{}_{}_{slot}", &base_role[..52], sha256_8hex(base_role))
    }
}

/// Derive a length-safe (`<= 63` byte DNS-1123) basic-auth password Secret
/// name for a CNPG rotation slot (`<object_name>-pw-a` / `-pw-b`).
pub fn rotation_slot_secret_name(object_name: &str, slot: char) -> String {
    if object_name.len() <= PG_IDENT_MAX - 5 {
        format!("{object_name}-pw-{slot}")
    } else {
        format!(
            "{}-{}-pw-{slot}",
            &object_name[..49],
            sha256_8hex(object_name)
        )
    }
}

/// Build a twin login slot `spec.managed.roles[]` entry inheriting from
/// `owner_role` (zero-downtime rotation, WI-223).
pub fn managed_slot_role_entry(slot_role: &str, owner_role: &str, secret_name: &str) -> Value {
    json!({
        "name": slot_role,
        "ensure": "present",
        "login": true,
        "inherit": true,
        "superuser": false,
        "inRoles": [owner_role],
        "passwordSecret": { "name": secret_name },
    })
}

/// Keep the legacy DB-owner role present without LOGIN once rotation moves
/// active traffic onto twin slots (generation 0 -> 1, WI-223).
pub fn managed_owner_nologin_entry(owner_role: &str) -> Value {
    json!({
        "name": owner_role,
        "ensure": "present",
        "login": false,
        "superuser": false,
    })
}

/// The single role CNPG creates on the platform's behalf for SHARED
/// databases (2.29 / ADR 0066 §3.1). Everything else a shared database needs
/// — the two groups, the per-consumer roles, their passwords — is created BY
/// this role over SQL, because a `CREATEROLE` non-superuser may administer
/// only the roles it created itself (measured;
/// `docs/measurements/2.29-shared-database-2026-09-15.md`).
///
/// One role per CLUSTER, not per SharedDatabase: it is the platform's
/// identity on the server, and a second copy would hold admin option on a
/// disjoint set of roles and be unable to touch the first's.
pub const PLATFORM_ROLE: &str = "apprafter_admin";

/// Dedicated database owned by [`PLATFORM_ROLE`].
///
/// CNPG 0.30.0 (operator 1.31.0) / PG 18.3 revokes `PUBLIC` `CONNECT` on
/// `postgres`, `app`, and `template1`, so `apprafter_admin` connects to its
/// own declaratively managed database (works on both fresh and upgraded
/// clusters without touching immutable `spec.bootstrap`).
pub const PLATFORM_DB: &str = PLATFORM_ROLE;

/// `metadata.name` of the basic-auth Secret holding [`PLATFORM_ROLE`]'s
/// password, in the CNPG namespace alongside the cluster it belongs to.
pub fn platform_role_secret_name(cluster: &str) -> String {
    format!("{cluster}-apprafter-admin")
}

/// `metadata.name` of the CNPG `Database` CR backing [`PLATFORM_DB`].
pub fn platform_db_object_name(cluster: &str) -> String {
    format!("{cluster}-apprafter-admin")
}

/// Build the `spec.managed.roles[]` entry for [`PLATFORM_ROLE`].
///
/// `createrole: true` and `superuser: false` is the whole point. The platform
/// needs to create roles; it must not be able to read every tenant's data, and
/// a superuser here would also let `CREATE EXTENSION` run for anything a
/// manifest names rather than only what the provider seed allows.
///
/// `createdb` stays false: databases arrive as CNPG `Database` CRs, so the
/// declarative path stays the only one and a drift between the two cannot open
/// up.
pub fn platform_role_entry(secret_name: &str) -> Value {
    json!({
        "name": PLATFORM_ROLE,
        "ensure": "present",
        "login": true,
        "superuser": false,
        "createrole": true,
        "createdb": false,
        "passwordSecret": { "name": secret_name },
    })
}

/// Build one `spec.managed.roles[]` entry that declares the role
/// ABSENT (Phase 2.4f GC role-drop). CNPG drops a managed role only via
/// an `ensure: absent` entry — pruning the entry merely un-manages it
/// (the role-leak bug B). The entry carries ONLY `name` + `ensure:
/// absent`: no `login` / `superuser` / `passwordSecret`, since CNPG
/// ignores them for a drop and the password Secret is GC'd separately.
///
/// CNPG cannot drop a role that owns a database (it records
/// `cannotReconcile: owner of database …`), so the GC declares the
/// Database `ensure: absent` FIRST, then upserts this entry, then waits
/// until the role appears in `status.managedRolesStatus.byStatus.reconciled`
/// (drop confirmed) before pruning the entry with [`remove_role`].
pub fn managed_role_entry_absent(role: &str) -> Value {
    json!({
        "name": role,
        "ensure": "absent",
    })
}

/// Idempotent read-modify-write helper for the unkeyed
/// `spec.managed.roles` list: replace the entry whose `name` matches
/// `entry`'s, else append it. Foreign entries (other claims' roles, or
/// roles CNPG seeded) are preserved untouched.
pub fn merge_role(existing: Vec<Value>, entry: Value) -> Vec<Value> {
    let entry_name = entry.get("name").and_then(Value::as_str).map(str::to_owned);
    let mut out: Vec<Value> = existing
        .into_iter()
        .filter(|r| r.get("name").and_then(Value::as_str) != entry_name.as_deref())
        .collect();
    out.push(entry);
    out
}

/// Inverse of [`merge_role`] (Phase 2.4f GC): drop the entry whose
/// `name` == `role_name`, preserving every foreign / CNPG-seeded entry.
/// Pure, idempotent — a no-op when the role is already absent, so the
/// GC reconcile can be re-driven safely after a crash.
pub fn remove_role(existing: Vec<Value>, role_name: &str) -> Vec<Value> {
    existing
        .into_iter()
        .filter(|r| r.get("name").and_then(Value::as_str) != Some(role_name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    // --- pg_identifier() ---

    #[test]
    fn pg_identifier_lowercases_and_replaces_non_conforming() {
        assert_eq!(pg_identifier("my-app", "web-db"), "claim_my_app_web_db");
    }

    #[test]
    fn pg_identifier_truncates_to_63_bytes() {
        let long_ns = "a".repeat(80);
        let id = pg_identifier(&long_ns, "x");
        assert!(id.len() <= 63, "len was {}", id.len());
        assert!(id.starts_with("claim_a"));
    }

    #[test]
    fn pg_identifier_starts_with_a_letter() {
        // The `claim_` prefix guarantees a leading letter even when the
        // namespace/name start with a digit.
        let id = pg_identifier("9ns", "0name");
        let first = id.chars().next().unwrap();
        assert!(first.is_ascii_alphabetic(), "id was {id}");
        assert_eq!(id, "claim_9ns_0name");
    }

    #[test]
    fn pg_identifier_uses_only_lowercase_alnum_and_underscore() {
        let id = pg_identifier("My.App", "Web/DB");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "id was {id}"
        );
        assert_eq!(id, "claim_my_app_web_db");
    }

    // --- k8s_name() — DNS-1123 object names (distinct from pg_identifier) ---

    #[test]
    fn k8s_name_is_dns1123_safe_with_no_underscores() {
        // The bug this guards: pg_identifier (underscores) must NOT be used
        // as a Kubernetes object name — the apiserver rejects `_`.
        let n = k8s_name("My.App", "Web/DB");
        assert_eq!(n, "claim-my-app-web-db");
        assert!(!n.contains('_'), "k8s name must not contain '_': {n}");
        assert!(
            n.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "k8s name not DNS-1123: {n}"
        );
        assert!(n.chars().next().unwrap().is_ascii_alphanumeric());
        assert!(n.chars().last().unwrap().is_ascii_alphanumeric());
    }

    #[test]
    fn k8s_name_trims_trailing_dash_after_truncation() {
        let long_ns = "a".repeat(80);
        let n = k8s_name(&long_ns, "x");
        assert!(n.len() <= 63, "len was {}", n.len());
        assert!(!n.ends_with('-'), "trailing dash not trimmed: {n}");
        assert!(n.starts_with("claim-a"));
    }

    #[test]
    fn k8s_name_handles_leading_digit_via_prefix() {
        let n = k8s_name("9ns", "0name");
        assert_eq!(n, "claim-9ns-0name");
        assert!(n.chars().next().unwrap().is_ascii_alphabetic());
    }

    // --- dsn() ---

    #[test]
    fn dsn_renders_the_cnpg_rw_endpoint() {
        let got = dsn(
            "role1",
            "secretpw",
            "db1",
            "platform-postgres",
            "cnpg-system",
        );
        assert_eq!(
            got,
            "postgresql://role1:secretpw@platform-postgres-rw.cnpg-system.svc:5432/db1"
        );
    }

    // --- cluster_object() ---

    #[test]
    fn cluster_object_has_the_cnpg_apply_shape() {
        let c = cluster_object(
            "platform-postgres",
            "cnpg-system",
            1,
            "10Gi",
            &BackendResources::cnpg_t1(),
        );
        assert_eq!(c["apiVersion"], "postgresql.cnpg.io/v1");
        assert_eq!(c["kind"], "Cluster");
        assert_eq!(c["metadata"]["name"], "platform-postgres");
        assert_eq!(c["metadata"]["namespace"], "cnpg-system");
        assert_eq!(c["spec"]["instances"], 1);
        assert_eq!(c["spec"]["storage"]["size"], "10Gi");
    }

    #[test]
    fn cluster_object_emits_guaranteed_resources_and_coherent_shared_buffers() {
        let res = BackendResources::cnpg_t1();
        let v = cluster_object("pg", "ns", 1, "10Gi", &res);
        // Guaranteed: requests == limits
        assert_eq!(
            v["spec"]["resources"]["requests"]["memory"],
            v["spec"]["resources"]["limits"]["memory"]
        );
        assert_eq!(
            v["spec"]["resources"]["requests"]["cpu"],
            v["spec"]["resources"]["limits"]["cpu"]
        );
        assert_eq!(v["spec"]["resources"]["limits"]["memory"], "256Mi");
        // coherent shared_buffers
        assert_eq!(
            v["spec"]["postgresql"]["parameters"]["shared_buffers"],
            "32MB"
        );
        // ephemeral-storage present on requests+limits
        assert_eq!(v["spec"]["resources"]["limits"]["ephemeral-storage"], "1Gi");
    }

    #[test]
    fn cluster_object_pins_the_operand_image() {
        // Customer data must not follow a chart default. Without the pin, a
        // CNPG chart bump changes the Postgres build of every Cluster created
        // after it.
        let c = cluster_object(
            "platform-postgres",
            "cnpg-system",
            1,
            "10Gi",
            &BackendResources::cnpg_t1(),
        );
        assert_eq!(c["spec"]["imageName"], CNPG_OPERAND_IMAGE);
        // `imageName` and `imageCatalogRef` are two answers to one question,
        // and a catalog would put the choice back outside this constant.
        assert!(
            c["spec"].get("imageCatalogRef").is_none(),
            "the operand image must come from the pinned imageName alone: {}",
            c["spec"]
        );
        // The tripwire. This string is what CNPG 1.29.1 (chart 0.28.2) stored
        // in every existing Cluster, so it is the only value that restarts
        // nothing on upgrade. Moving it is a Postgres minor upgrade that rolls
        // every instance, so it must be a decision and never a side effect.
        assert_eq!(
            CNPG_OPERAND_IMAGE, "ghcr.io/cloudnative-pg/postgresql:18.3-system-trixie",
            "moving the operand image rolls every Postgres instance; if that is \
             intended, update this assertion and the compatibility note together"
        );
    }

    #[test]
    fn cluster_cr_is_stamped_with_the_ownership_label() {
        // SAFETY, not inventory: the reaper (ADR 0042 §9) selects its delete
        // candidates on this label, and the CNPG candidate it deletes owns a
        // live database. An unstamped `Cluster` is one whose only protection
        // is that its name failed to appear in a ServiceProvider config.
        //
        // The stamp must match `basic_auth_secret`'s AND
        // `dragonfly::dragonfly_object`'s byte for byte: ONE selector string
        // in the reaper covers both arms, so a divergence here either
        // silently empties the CNPG arm's candidate set (it would then reap
        // nothing — fails safe, but the pool never shrinks) or, if the
        // selector were relaxed to match, widens BOTH arms' candidate sets at
        // once.
        let cluster = cluster_object(
            "platform-postgres",
            "cnpg-system",
            1,
            "10Gi",
            &BackendResources::cnpg_t1(),
        );
        assert_eq!(
            cluster["metadata"]["labels"]["apprafter.io/managed-by"], "apprafter",
            "the shared CNPG Cluster must carry the ownership stamp"
        );
        let secret = basic_auth_secret("approle-pw", "cnpg-system", "approle", "pw");
        assert_eq!(
            cluster["metadata"]["labels"]["apprafter.io/managed-by"],
            secret["metadata"]["labels"]["apprafter.io/managed-by"]
        );
        let dragonfly = crate::dragonfly::dragonfly_object(
            "platform-redis-ephemeral-000",
            "dragonfly-system",
            1024,
            1,
            1,
            false,
            &BackendResources::dragonfly_t1(),
        );
        assert_eq!(
            cluster["metadata"]["labels"]["apprafter.io/managed-by"],
            dragonfly["metadata"]["labels"]["apprafter.io/managed-by"]
        );
    }

    // --- database_object() ---

    #[test]
    fn database_object_has_the_cnpg_apply_shape() {
        let d = database_object(
            "claim-db",
            "cnpg-system",
            "platform-postgres",
            "appdb",
            "approle",
            "present",
            &[],
        );
        assert_eq!(d["apiVersion"], "postgresql.cnpg.io/v1");
        assert_eq!(d["kind"], "Database");
        assert_eq!(d["metadata"]["name"], "claim-db");
        assert_eq!(d["metadata"]["namespace"], "cnpg-system");
        assert_eq!(d["spec"]["cluster"]["name"], "platform-postgres");
        assert_eq!(d["spec"]["name"], "appdb");
        assert_eq!(d["spec"]["owner"], "approle");
        assert_eq!(d["spec"]["ensure"], "present");
    }

    #[test]
    fn database_object_carries_declared_extensions() {
        let d = database_object(
            "claim-db",
            "cnpg-system",
            "platform-postgres",
            "appdb",
            "approle",
            "present",
            &[
                operator_core::PgExtension {
                    name: "vector".into(),
                    ..Default::default()
                },
                operator_core::PgExtension {
                    name: "pg_trgm".into(),
                    version: Some("1.6".into()),
                    schema: Some("public".into()),
                },
            ],
        );
        assert_eq!(d["spec"]["extensions"][0]["name"], "vector");
        // An absent version must not serialize: CNPG would read a null as a
        // request rather than as "whatever the control file says".
        assert!(d["spec"]["extensions"][0].get("version").is_none());
        assert_eq!(d["spec"]["extensions"][1]["version"], "1.6");
        assert_eq!(d["spec"]["extensions"][1]["schema"], "public");
        // `ensure` is never set per entry — removal is expressed by dropping
        // the entry, and CNPG's own default is `present`.
        assert!(d["spec"]["extensions"][0].get("ensure").is_none());
    }

    #[test]
    fn database_object_omits_extensions_entirely_when_none_are_declared() {
        // An empty LIST is a different statement from an ABSENT key: it says
        // this database should have no extensions, which would fight anything
        // a user created by hand. Absent says the manifest does not manage
        // them.
        let d = database_object(
            "claim-db",
            "cnpg-system",
            "platform-postgres",
            "appdb",
            "approle",
            "present",
            &[],
        );
        assert!(
            d["spec"].get("extensions").is_none(),
            "an empty declaration must not become an empty list: {}",
            d["spec"]
        );
    }

    #[test]
    fn database_object_ensure_absent_keeps_the_full_spec_for_the_gc_drop() {
        // The GC re-sends the FULL body with ensure:absent (NOT a partial
        // SSA apply) so cluster/name/owner are preserved and CNPG drops the
        // DB instead of the apiserver rejecting an incomplete spec.
        let d = database_object(
            "claim-db",
            "cnpg-system",
            "platform-postgres",
            "appdb",
            "approle",
            "absent",
            &[],
        );
        assert_eq!(d["spec"]["ensure"], "absent");
        assert_eq!(d["spec"]["cluster"]["name"], "platform-postgres");
        assert_eq!(d["spec"]["name"], "appdb");
        assert_eq!(d["spec"]["owner"], "approle");
    }

    // --- basic_auth_secret() ---

    #[test]
    fn basic_auth_secret_has_the_reload_label_and_credentials() {
        let s = basic_auth_secret("approle-pw", "cnpg-system", "approle", "secretpw");
        assert_eq!(s["apiVersion"], "v1");
        assert_eq!(s["kind"], "Secret");
        assert_eq!(s["metadata"]["name"], "approle-pw");
        assert_eq!(s["metadata"]["namespace"], "cnpg-system");
        assert_eq!(s["metadata"]["labels"]["cnpg.io/reload"], "true");
        assert_eq!(s["type"], "kubernetes.io/basic-auth");
        assert_eq!(s["stringData"]["username"], "approle");
        assert_eq!(s["stringData"]["password"], "secretpw");
    }

    // --- managed_role_entry() ---

    #[test]
    fn managed_role_entry_is_a_login_non_superuser_role() {
        let e = managed_role_entry("approle", "approle-pw");
        assert_eq!(e["name"], "approle");
        assert_eq!(e["ensure"], "present");
        assert_eq!(e["login"], true);
        assert_eq!(e["superuser"], false);
        assert_eq!(e["passwordSecret"]["name"], "approle-pw");
    }

    // --- managed_role_entry_absent() (2.4f GC role-drop) ---

    #[test]
    fn managed_role_entry_absent_is_name_plus_ensure_absent_only() {
        let e = managed_role_entry_absent("approle");
        assert_eq!(e["name"], "approle");
        assert_eq!(e["ensure"], "absent");
        // A drop entry carries ONLY name + ensure:absent — no login /
        // superuser / passwordSecret (CNPG ignores them for a drop, and
        // the password Secret is GC'd separately).
        assert!(e.get("login").is_none(), "absent entry must not set login");
        assert!(
            e.get("superuser").is_none(),
            "absent entry must not set superuser"
        );
        assert!(
            e.get("passwordSecret").is_none(),
            "absent entry must not reference a passwordSecret"
        );
    }

    // --- merge_role() ---

    #[test]
    fn merge_role_appends_when_name_absent() {
        let out = merge_role(vec![], managed_role_entry("a", "a-pw"));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["name"], "a");
    }

    #[test]
    fn merge_role_replaces_when_name_present() {
        let existing = vec![managed_role_entry("a", "old-pw")];
        let out = merge_role(existing, managed_role_entry("a", "new-pw"));
        assert_eq!(out.len(), 1, "same name must not duplicate");
        assert_eq!(out[0]["passwordSecret"]["name"], "new-pw");
    }

    #[test]
    fn merge_role_keeps_distinct_names() {
        let existing = vec![managed_role_entry("a", "a-pw")];
        let out = merge_role(existing, managed_role_entry("b", "b-pw"));
        assert_eq!(out.len(), 2);
        let names: Vec<&str> = out.iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"a") && names.contains(&"b"));
    }

    #[test]
    fn merge_role_preserves_foreign_entries() {
        let foreign = json!({ "name": "keep-me", "login": false });
        let out = merge_role(vec![foreign], managed_role_entry("a", "a-pw"));
        assert_eq!(out.len(), 2);
        assert!(out.iter().any(|r: &Value| r["name"] == "keep-me"));
    }

    #[test]
    fn merge_role_replaces_present_entry_with_an_absent_drop_entry() {
        // 2.4f GC Phase 1: upserting an ensure:absent entry over the
        // existing ensure:present entry REPLACES it in-place (same name)
        // — the role flips to "declared absent", NOT pruned (pruning only
        // un-manages, the role-leak bug). One entry, ensure == "absent".
        let existing = vec![managed_role_entry("r", "r-pw")];
        let out = merge_role(existing, managed_role_entry_absent("r"));
        assert_eq!(
            out.len(),
            1,
            "the absent entry must REPLACE the present one"
        );
        assert_eq!(out[0]["name"], "r");
        assert_eq!(out[0]["ensure"], "absent");
        assert!(
            out[0].get("passwordSecret").is_none(),
            "the present entry's passwordSecret must be gone after the absent upsert"
        );
    }

    // --- remove_role() (2.4f GC inverse of merge_role) ---

    #[test]
    fn remove_role_drops_the_named_entry() {
        let existing = vec![managed_role_entry("a", "a-pw")];
        let out = remove_role(existing, "a");
        assert!(out.is_empty(), "the named role must be dropped");
    }

    #[test]
    fn remove_role_preserves_foreign_entries() {
        let foreign = json!({ "name": "keep-me", "login": false });
        let existing = vec![managed_role_entry("a", "a-pw"), foreign];
        let out = remove_role(existing, "a");
        assert_eq!(out.len(), 1, "only the named role is removed");
        assert_eq!(out[0]["name"], "keep-me");
    }

    #[test]
    fn remove_role_is_a_noop_when_role_absent() {
        let existing = vec![managed_role_entry("b", "b-pw")];
        let out = remove_role(existing, "a");
        assert_eq!(
            out.len(),
            1,
            "removing an absent role keeps the list intact"
        );
        assert_eq!(out[0]["name"], "b");
    }

    #[test]
    fn remove_role_empty_in_empty_out() {
        let out = remove_role(vec![], "a");
        assert!(out.is_empty());
    }
}
