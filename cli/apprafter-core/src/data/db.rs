// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `SharedDatabase` reads and guarded mutations (`db list`, `db status`,
//! `db create`, `db rm` — D.8a / ADR 0066).

use serde::Serialize;
use serde_json::{json, Value};

use crate::apps::is_dns_label;
use crate::apps::restart::prepare::ObjectIdentity;
use crate::apps::rollback::prepare::object_identity;
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::CoreResult;
use crate::kube::data::DATA_GROUP_VERSION;
use crate::kube::{Kube, KubeCreated, KubeDeleted, KubeErrorKind, KubeGet, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

use std::collections::BTreeMap;

use super::{
    active_claim_names_by_ref, active_claims_for_shared_db, build_bound_claims,
    list_argo_workload_owners, list_resource_claims, namespace_exists, owner_application_name,
    text, validate_dns_1123, ArgoWorkloadOwner, BoundClaimRef,
};

const RESOURCE: &str = "shareddatabase.apprafter.io";
const PLURAL: &str = "shareddatabases";

/// Summary row for `apprafter db list` across all namespaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SharedDatabaseRow {
    pub namespace: String,
    pub name: String,
    pub db_type: String,
    pub size: Option<String>,
    pub extensions: Vec<String>,
    pub persistent: Option<bool>,
    pub ready: bool,
    pub ref_count: i64,
    pub backing: String,
    /// Active claim names in this namespace; `None` when claim list failed.
    pub bound_apps: Option<Vec<String>>,
    /// Active claims enriched with owning workload & Argo CD registration; `None` when claim list failed.
    pub bound_claims: Option<Vec<BoundClaimRef>>,
}

/// Full detail for one `SharedDatabase` (`apprafter db status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SharedDatabaseDetail {
    pub namespace: String,
    pub name: String,
    pub db_type: String,
    pub size: Option<String>,
    pub extensions: Vec<String>,
    pub persistent: Option<bool>,
    pub ready: bool,
    pub ref_count: i64,
    pub backing: String,
    /// `None` when ResourceClaims could not be listed; `Some([])` when measured empty.
    pub bound_apps: Option<Vec<String>>,
    /// Active claims enriched with owning workload & Argo CD registration; `None` when claim list failed.
    pub bound_claims: Option<Vec<BoundClaimRef>>,
    pub extension_unavailable: Option<String>,
    pub not_ready_reason: Option<String>,
    pub not_ready_message: Option<String>,
}

/// Result of querying one `SharedDatabase` by exact `namespace/name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "db", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum NamedSharedDatabase {
    Found { detail: Box<SharedDatabaseDetail> },
    Missing,
}

/// Request to create a new `SharedDatabase` CR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbCreateRequest {
    pub name: String,
    pub namespace: String,
    pub db_type: String,
    pub size: Option<String>,
    pub extensions: Vec<String>,
    pub persistent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoDbCreate {
    InvalidName { name: String, message: String },
    InvalidNamespace { namespace: String, message: String },
    NamespaceMissing { namespace: String },
    InvalidType { db_type: String },
    PersistentOnlyForRedis,
    ExtensionsOnlyForPg,
    AlreadyExists { namespace: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbCreatePayload {
    pub target: TargetRef,
    pub namespace: String,
    pub name: String,
    pub manifest: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DbCreatePrepared {
    Ready { plan: Box<Plan<DbCreatePayload>> },
    Refused { why: NoDbCreate },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DbCreateExecuted {
    Created { namespace: String, name: String },
    AlreadyExists { namespace: String, name: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    RefusedAtDoor { why: NoDbCreate },
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoDbRemove {
    Missing {
        namespace: String,
        name: String,
    },
    InUse {
        namespace: String,
        name: String,
        ref_count: i64,
        bound_apps: Option<Vec<String>>,
    },
    UnholdableIdentity {
        namespace: String,
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbRemovePayload {
    pub target: TargetRef,
    pub namespace: String,
    pub name: String,
    pub identity: ObjectIdentity,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DbRemovePrepared {
    Ready {
        detail: Box<SharedDatabaseDetail>,
        plan: Box<Plan<DbRemovePayload>>,
    },
    Refused {
        why: NoDbRemove,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DbRemoveExecuted {
    Removed {
        namespace: String,
        name: String,
    },
    AlreadyGone {
        namespace: String,
        name: String,
    },
    InUse {
        namespace: String,
        name: String,
        ref_count: i64,
        bound_apps: Option<Vec<String>>,
    },
    Conflict {
        namespace: String,
        name: String,
    },
    Refused {
        kind: KubeErrorKind,
    },
    Unknown {
        namespace: String,
        name: String,
    },
    WrongTarget {
        expected: String,
        carried: String,
    },
}

fn backing_string(db: &Value) -> String {
    let database = db.pointer("/status/database").and_then(Value::as_str);
    let instance = db.pointer("/status/instance").and_then(Value::as_str);
    let dbnum = db.pointer("/status/dbnum").and_then(Value::as_i64);
    match (database, instance, dbnum) {
        (Some(d), _, _) => d.to_string(),
        (None, Some(i), Some(n)) => format!("{i} ${n}"),
        _ => "\u{2014}".to_string(),
    }
}

fn extensions_of(db: &Value) -> Vec<String> {
    db.pointer("/spec/extensions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|e| e.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn true_condition_message(db: &Value, type_: &str) -> Option<String> {
    let conds = db.pointer("/status/conditions").and_then(Value::as_array)?;
    let c = conds
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some(type_))?;
    if c.get("status").and_then(Value::as_str) != Some("True") {
        return None;
    }
    c.get("message").and_then(Value::as_str).map(str::to_string)
}

fn parse_row(
    db: &Value,
    matched: Option<&[&Value]>,
    owners: &BTreeMap<(String, String), ArgoWorkloadOwner>,
) -> SharedDatabaseRow {
    let namespace = text(db, "/metadata/namespace").unwrap_or_default();
    let name = text(db, "/metadata/name").unwrap_or_default();
    let bound_apps = matched.map(|items| {
        let mut names: Vec<String> = items
            .iter()
            .filter_map(|c| {
                c.pointer("/metadata/name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        names.sort();
        names
    });
    let bound_claims = matched.map(|items| build_bound_claims(items, owners, &namespace));
    SharedDatabaseRow {
        namespace,
        name,
        db_type: text(db, "/spec/type").unwrap_or_default(),
        size: text(db, "/spec/size").filter(|s| !s.is_empty()),
        extensions: extensions_of(db),
        persistent: db.pointer("/spec/persistent").and_then(Value::as_bool),
        ready: db
            .pointer("/status/ready")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ref_count: db
            .pointer("/status/refCount")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        backing: backing_string(db),
        bound_apps,
        bound_claims,
    }
}

fn parse_detail(
    db: &Value,
    bound_apps: Option<Vec<String>>,
    bound_claims: Option<Vec<BoundClaimRef>>,
) -> SharedDatabaseDetail {
    let ready = db
        .pointer("/status/ready")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (not_ready_reason, not_ready_message) = if !ready {
        let ready_cond = db
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .and_then(|conds| {
                conds
                    .iter()
                    .find(|c| c.get("type").and_then(Value::as_str) == Some("Ready"))
            });
        (
            ready_cond
                .and_then(|c| c.get("reason").and_then(Value::as_str))
                .map(str::to_string),
            ready_cond
                .and_then(|c| c.get("message").and_then(Value::as_str))
                .map(str::to_string),
        )
    } else {
        (None, None)
    };
    SharedDatabaseDetail {
        namespace: text(db, "/metadata/namespace").unwrap_or_default(),
        name: text(db, "/metadata/name").unwrap_or_default(),
        db_type: text(db, "/spec/type").unwrap_or_else(|| "?".to_string()),
        size: text(db, "/spec/size").filter(|s| !s.is_empty()),
        extensions: extensions_of(db),
        persistent: db.pointer("/spec/persistent").and_then(Value::as_bool),
        ready,
        ref_count: db
            .pointer("/status/refCount")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        backing: backing_string(db),
        bound_apps,
        bound_claims,
        extension_unavailable: true_condition_message(db, "ExtensionUnavailable"),
        not_ready_reason,
        not_ready_message,
    }
}

/// List every `SharedDatabase` across all namespaces with active claim bindings.
pub fn list_with(
    kube: &dyn Kube,
    cancel: &CancellationToken,
) -> CoreResult<Vec<SharedDatabaseRow>> {
    list_in_namespace_with(kube, None, cancel)
}

/// List `SharedDatabase` resources in one namespace (when `namespace` is non-empty) or all
/// namespaces (`None`), with active claim bindings fetched under the same scope.
pub fn list_in_namespace_with(
    kube: &dyn Kube,
    namespace: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<Vec<SharedDatabaseRow>> {
    let scope = match namespace.map(str::trim).filter(|s| !s.is_empty()) {
        Some(ns) => KubeScope::Namespace(ns),
        None => KubeScope::AllNamespaces,
    };
    let q = KubeGet {
        resource: RESOURCE,
        name: None,
        scope,
    };
    let listed = kube.get(&q, cancel)?;
    let items = listed
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let claims = list_resource_claims(kube, scope, cancel);
    let matched_per_db: Vec<Option<Vec<&Value>>> = items
        .iter()
        .map(|db| {
            let ns = text(db, "/metadata/namespace").unwrap_or_default();
            let name = text(db, "/metadata/name").unwrap_or_default();
            claims
                .as_deref()
                .map(|all| active_claims_for_shared_db(all, Some(&ns), &name))
        })
        .collect();
    let any_owned = matched_per_db
        .iter()
        .flatten()
        .any(|matched| matched.iter().any(|c| owner_application_name(c).is_some()));
    let owners = if any_owned {
        list_argo_workload_owners(kube, cancel)
    } else {
        BTreeMap::new()
    };
    let mut rows: Vec<SharedDatabaseRow> = items
        .iter()
        .zip(matched_per_db.iter())
        .map(|(db, matched)| parse_row(db, matched.as_deref(), &owners))
        .collect();
    rows.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
    Ok(rows)
}

/// Read exact `SharedDatabase` detail at `namespace/name`.
pub fn status_with(
    kube: &dyn Kube,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<NamedSharedDatabase> {
    let namespace = namespace.trim();
    let name = name.trim();
    if !is_dns_label(namespace) || !is_dns_label(name) {
        return Ok(NamedSharedDatabase::Missing);
    }
    let q = KubeGet {
        resource: RESOURCE,
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    };
    let Some(db) = kube.get(&q, cancel)? else {
        return Ok(NamedSharedDatabase::Missing);
    };
    if text(&db, "/metadata/namespace").as_deref() != Some(namespace)
        || text(&db, "/metadata/name").as_deref() != Some(name)
    {
        return Ok(NamedSharedDatabase::Missing);
    }
    let claims = list_resource_claims(kube, KubeScope::Namespace(namespace), cancel);
    let matched = claims
        .as_deref()
        .map(|items| active_claims_for_shared_db(items, None, name));
    let owners = match matched.as_deref() {
        Some(m) if m.iter().any(|c| owner_application_name(c).is_some()) => {
            list_argo_workload_owners(kube, cancel)
        }
        _ => BTreeMap::new(),
    };
    let bound_apps = matched.as_deref().map(|items| {
        let mut names: Vec<String> = items
            .iter()
            .filter_map(|c| {
                c.pointer("/metadata/name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        names.sort();
        names
    });
    let bound_claims = matched
        .as_deref()
        .map(|items| build_bound_claims(items, &owners, namespace));
    Ok(NamedSharedDatabase::Found {
        detail: Box::new(parse_detail(&db, bound_apps, bound_claims)),
    })
}

/// Build the `SharedDatabase` manifest JSON matching `platform-cli::commands::db`.
pub fn build_manifest(
    name: &str,
    db_type: &str,
    size: Option<&str>,
    extensions: &[String],
    persistent: bool,
    namespace: &str,
) -> Value {
    let mut spec = json!({ "type": db_type });
    if let Some(s) = size.filter(|s| !s.trim().is_empty()) {
        spec["size"] = json!(s.trim());
    }
    if !extensions.is_empty() {
        spec["extensions"] =
            Value::Array(extensions.iter().map(|e| json!({ "name": e })).collect());
    }
    if persistent {
        spec["persistent"] = json!(true);
    }
    json!({
        "apiVersion": DATA_GROUP_VERSION,
        "kind": "SharedDatabase",
        "metadata": { "name": name, "namespace": namespace },
        "spec": spec,
    })
}

pub fn create_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    req: &DbCreateRequest,
    cancel: &CancellationToken,
) -> CoreResult<DbCreatePrepared> {
    cancel.check()?;
    let name = req.name.trim();
    let namespace = req.namespace.trim();
    let db_type = req.db_type.trim();
    if let Err(message) = validate_dns_1123(name, "Database name") {
        return Ok(DbCreatePrepared::Refused {
            why: NoDbCreate::InvalidName {
                name: name.to_string(),
                message,
            },
        });
    }
    if let Err(message) = validate_dns_1123(namespace, "Namespace") {
        return Ok(DbCreatePrepared::Refused {
            why: NoDbCreate::InvalidNamespace {
                namespace: namespace.to_string(),
                message,
            },
        });
    }
    if db_type != "pg" && db_type != "redis" {
        return Ok(DbCreatePrepared::Refused {
            why: NoDbCreate::InvalidType {
                db_type: db_type.to_string(),
            },
        });
    }
    if req.persistent && db_type != "redis" {
        return Ok(DbCreatePrepared::Refused {
            why: NoDbCreate::PersistentOnlyForRedis,
        });
    }
    let extensions: Vec<String> = req
        .extensions
        .iter()
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect();
    if !extensions.is_empty() && db_type != "pg" {
        return Ok(DbCreatePrepared::Refused {
            why: NoDbCreate::ExtensionsOnlyForPg,
        });
    }
    if !namespace_exists(kube, namespace, cancel)? {
        return Ok(DbCreatePrepared::Refused {
            why: NoDbCreate::NamespaceMissing {
                namespace: namespace.to_string(),
            },
        });
    }
    let get = KubeGet {
        resource: RESOURCE,
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    };
    if kube.get(&get, cancel)?.is_some() {
        return Ok(DbCreatePrepared::Refused {
            why: NoDbCreate::AlreadyExists {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let manifest = build_manifest(
        name,
        db_type,
        req.size.as_deref(),
        &extensions,
        req.persistent,
        namespace,
    );
    let size_note = req
        .size
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!(" · size {s}"))
        .unwrap_or_default();
    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("Create shared database · {namespace}/{name}"),
        changes: vec![PlannedChange {
            kind: "SharedDatabase".to_string(),
            object: format!("{namespace}/{name}"),
            action: ChangeAction::Create,
            detail: Some(format!("type: {db_type}{size_note}")),
        }],
        payload: DbCreatePayload {
            target,
            namespace: namespace.to_string(),
            name: name.to_string(),
            manifest,
        },
    });
    Ok(DbCreatePrepared::Ready { plan })
}

pub fn create_execute_with(
    access: &ClusterAccess,
    plan: Plan<DbCreatePayload>,
    cancel: &CancellationToken,
) -> CoreResult<DbCreateExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(DbCreateExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");
    Ok(match writes.create_manifest(&payload.manifest, cancel)? {
        KubeCreated::Created => DbCreateExecuted::Created {
            namespace: payload.namespace,
            name: payload.name,
        },
        KubeCreated::AlreadyExists => DbCreateExecuted::AlreadyExists {
            namespace: payload.namespace,
            name: payload.name,
        },
        KubeCreated::Refused { kind } => DbCreateExecuted::Refused { kind },
        KubeCreated::Unknown => DbCreateExecuted::Unknown,
    })
}

pub fn remove_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<DbRemovePrepared> {
    cancel.check()?;
    let namespace = namespace.trim();
    let name = name.trim();
    if !is_dns_label(namespace) || !is_dns_label(name) {
        return Ok(DbRemovePrepared::Refused {
            why: NoDbRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let q = KubeGet {
        resource: RESOURCE,
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    };
    let Some(db) = kube.get(&q, cancel)? else {
        return Ok(DbRemovePrepared::Refused {
            why: NoDbRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    };
    if text(&db, "/metadata/namespace").as_deref() != Some(namespace)
        || text(&db, "/metadata/name").as_deref() != Some(name)
    {
        return Ok(DbRemovePrepared::Refused {
            why: NoDbRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let bound_apps = list_resource_claims(kube, KubeScope::Namespace(namespace), cancel)
        .map(|items| active_claim_names_by_ref(&items, None, name));
    let detail = parse_detail(&db, bound_apps.clone(), None);
    if detail.ref_count > 0 {
        return Ok(DbRemovePrepared::Refused {
            why: NoDbRemove::InUse {
                namespace: namespace.to_string(),
                name: name.to_string(),
                ref_count: detail.ref_count,
                bound_apps,
            },
        });
    }
    let Some(identity) = object_identity(&db) else {
        return Ok(DbRemovePrepared::Refused {
            why: NoDbRemove::UnholdableIdentity {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    };
    let plan = Box::new(Plan {
        class: PlanClass::Destructive,
        title: format!("Remove shared database · {namespace}/{name}"),
        changes: vec![PlannedChange {
            kind: "SharedDatabase".to_string(),
            object: format!("{namespace}/{name}"),
            action: ChangeAction::Delete,
            detail: Some(format!(
                "Deletes {} database and all its data; nothing is retained",
                detail.db_type
            )),
        }],
        payload: DbRemovePayload {
            target,
            namespace: namespace.to_string(),
            name: name.to_string(),
            identity,
        },
    });
    Ok(DbRemovePrepared::Ready {
        detail: Box::new(detail),
        plan,
    })
}

pub fn remove_execute_with(
    access: &ClusterAccess,
    plan: Plan<DbRemovePayload>,
    cancel: &CancellationToken,
) -> CoreResult<DbRemoveExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(DbRemoveExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let q = KubeGet {
        resource: RESOURCE,
        name: Some(&payload.name),
        scope: KubeScope::Namespace(&payload.namespace),
    };
    let Some(db) = access.kube().get(&q, cancel)? else {
        return Ok(DbRemoveExecuted::AlreadyGone {
            namespace: payload.namespace,
            name: payload.name,
        });
    };
    let ref_count = db
        .pointer("/status/refCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if ref_count > 0 {
        let bound_apps = list_resource_claims(
            access.kube(),
            KubeScope::Namespace(&payload.namespace),
            cancel,
        )
        .map(|items| active_claim_names_by_ref(&items, None, &payload.name));
        return Ok(DbRemoveExecuted::InUse {
            namespace: payload.namespace,
            name: payload.name,
            ref_count,
            bound_apps,
        });
    }
    let Some(fresh_id) = object_identity(&db) else {
        return Ok(DbRemoveExecuted::Conflict {
            namespace: payload.namespace,
            name: payload.name,
        });
    };
    if fresh_id != payload.identity {
        return Ok(DbRemoveExecuted::Conflict {
            namespace: payload.namespace,
            name: payload.name,
        });
    }
    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");
    Ok(
        match writes.delete_conditional(
            DATA_GROUP_VERSION,
            PLURAL,
            &payload.namespace,
            &payload.name,
            &payload.identity.uid,
            &payload.identity.resource_version,
            cancel,
        )? {
            KubeDeleted::Deleted => DbRemoveExecuted::Removed {
                namespace: payload.namespace,
                name: payload.name,
            },
            KubeDeleted::AlreadyGone => DbRemoveExecuted::AlreadyGone {
                namespace: payload.namespace,
                name: payload.name,
            },
            KubeDeleted::Conflict => DbRemoveExecuted::Conflict {
                namespace: payload.namespace,
                name: payload.name,
            },
            KubeDeleted::Refused { kind } => DbRemoveExecuted::Refused { kind },
            KubeDeleted::Unknown => DbRemoveExecuted::Unknown {
                namespace: payload.namespace,
                name: payload.name,
            },
        },
    )
}

impl ClusterAccess {
    pub fn data_db_list(&self, cancel: &CancellationToken) -> CoreResult<Vec<SharedDatabaseRow>> {
        list_with(self.kube(), cancel)
    }

    pub fn data_db_list_in_namespace(
        &self,
        namespace: Option<&str>,
        cancel: &CancellationToken,
    ) -> CoreResult<Vec<SharedDatabaseRow>> {
        list_in_namespace_with(self.kube(), namespace, cancel)
    }

    pub fn data_db_status(
        &self,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<NamedSharedDatabase> {
        status_with(self.kube(), namespace, name, cancel)
    }

    pub fn data_db_create_prepare(
        &self,
        req: &DbCreateRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<DbCreatePrepared> {
        create_prepare_with(self.kube(), self.target().clone(), req, cancel)
    }

    pub fn data_db_create_execute(
        &self,
        plan: Plan<DbCreatePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<DbCreateExecuted> {
        create_execute_with(self, plan, cancel)
    }

    pub fn data_db_remove_prepare(
        &self,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<DbRemovePrepared> {
        remove_prepare_with(self.kube(), self.target().clone(), namespace, name, cancel)
    }

    pub fn data_db_remove_execute(
        &self,
        plan: Plan<DbRemovePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<DbRemoveExecuted> {
        remove_execute_with(self, plan, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{FakeKube, FakeReply};

    fn db_obj(ns: &str, name: &str, db_type: &str, refs: i64, uid: &str, rv: &str) -> Value {
        json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "SharedDatabase",
            "metadata": { "namespace": ns, "name": name, "uid": uid, "resourceVersion": rv },
            "spec": { "type": db_type, "size": "small", "extensions": [{ "name": "vector" }] },
            "status": {
                "ready": true,
                "refCount": refs,
                "database": format!("{ns}_{name}"),
            }
        })
    }

    #[test]
    fn manifest_omits_persistent_false_for_pg() {
        let m = build_manifest(
            "orders",
            "pg",
            Some("small"),
            &["vector".into()],
            false,
            "shop",
        );
        assert!(m.pointer("/spec/persistent").is_none());
        assert_eq!(m["spec"]["extensions"][0]["name"], "vector");
    }

    #[test]
    fn list_with_distinguishes_measured_binders_from_denied_claims() {
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(
                    json!({
                        "items": [db_obj("shop", "analytics", "pg", 1, "u1", "10")]
                    })
                    .to_string(),
                ),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Fail {
                    exit: 1,
                    stderr: "Error from server (Forbidden): resourceclaims denied".into(),
                },
            );
        let rows = list_with(&kube, &CancellationToken::new()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].bound_apps, None);
    }

    #[test]
    fn list_in_namespace_with_scopes_queries_to_namespace() {
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: None,
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(
                    json!({
                        "items": [db_obj("shop", "analytics", "pg", 1, "u1", "10")]
                    })
                    .to_string(),
                ),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(json!({ "items": [] }).to_string()),
            );
        let rows = list_in_namespace_with(&kube, Some("shop"), &CancellationToken::new()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].namespace, "shop");
        assert_eq!(rows[0].bound_apps, Some(Vec::new()));
    }

    #[test]
    fn create_prepare_refuses_pg_persistent_and_missing_namespace() {
        let (_dir, target) = crate::data::test_target("prod");
        let kube = FakeKube::new().on_get(
            &KubeGet {
                resource: "namespace",
                name: Some("missing"),
                scope: KubeScope::Default,
            },
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): namespaces \"missing\" not found".into(),
            },
        );
        let bad = create_prepare_with(
            &kube,
            target.clone(),
            &DbCreateRequest {
                name: "x".into(),
                namespace: "shop".into(),
                db_type: "pg".into(),
                size: None,
                extensions: vec![],
                persistent: true,
            },
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            bad,
            DbCreatePrepared::Refused {
                why: NoDbCreate::PersistentOnlyForRedis
            }
        ));

        let missing_ns = create_prepare_with(
            &kube,
            target,
            &DbCreateRequest {
                name: "x".into(),
                namespace: "missing".into(),
                db_type: "pg".into(),
                size: None,
                extensions: vec![],
                persistent: false,
            },
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            missing_ns,
            DbCreatePrepared::Refused {
                why: NoDbCreate::NamespaceMissing { .. }
            }
        ));
    }

    #[test]
    fn remove_prepare_refuses_when_ref_count_nonzero_or_unholdable() {
        let (_dir, target) = crate::data::test_target("prod");
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: Some("busy"),
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(db_obj("shop", "busy", "pg", 2, "u1", "5").to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(
                    json!({
                        "items": [
                            { "metadata": { "name": "api-pg" }, "spec": { "sharedRef": "busy" } },
                            { "metadata": { "name": "gone-pg", "deletionTimestamp": "2026-01-01T00:00:00Z" }, "spec": { "sharedRef": "busy" } }
                        ]
                    })
                    .to_string(),
                ),
            );
        let got =
            remove_prepare_with(&kube, target, "shop", "busy", &CancellationToken::new()).unwrap();
        match got {
            DbRemovePrepared::Refused {
                why:
                    NoDbRemove::InUse {
                        ref_count,
                        bound_apps,
                        ..
                    },
            } => {
                assert_eq!(ref_count, 2);
                assert_eq!(bound_apps, Some(vec!["api-pg".to_string()]));
            }
            other => panic!("expected InUse, got {other:?}"),
        }
    }

    #[test]
    fn resolves_bound_claims_workload_and_argocd_registration_with_graceful_fallback() {
        let claim_list = json!({
            "items": [{
                "metadata": {
                    "namespace": "shop",
                    "name": "api-pg",
                    "ownerReferences": [{
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "Application",
                        "name": "api"
                    }]
                },
                "spec": { "sharedRef": "orders" }
            }]
        });
        let argo_list = json!({
            "items": [{
                "metadata": { "namespace": "argocd", "name": "api-prod" },
                "spec": {
                    "project": "commerce",
                    "destination": { "namespace": "shop" }
                },
                "status": {
                    "resources": [{
                        "group": "apprafter.io",
                        "kind": "Application",
                        "namespace": "shop",
                        "name": "api"
                    }]
                }
            }]
        });

        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(
                    json!({ "items": [db_obj("shop", "orders", "pg", 1, "u1", "1")] }).to_string(),
                ),
            )
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: Some("orders"),
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(db_obj("shop", "orders", "pg", 1, "u1", "1").to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(claim_list.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(claim_list.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "application.argoproj.io",
                    name: None,
                    scope: KubeScope::Namespace("argocd"),
                },
                FakeReply::Out(argo_list.to_string()),
            );

        let expected = BoundClaimRef {
            claim_name: "api-pg".to_string(),
            namespace: "shop".to_string(),
            workload: Some("api".to_string()),
            registration: Some("api-prod".to_string()),
            project: Some("commerce".to_string()),
        };
        let rows = list_with(&kube, &CancellationToken::new()).unwrap();
        assert_eq!(
            rows[0].bound_claims.as_deref(),
            Some(&[expected.clone()][..])
        );

        let NamedSharedDatabase::Found { detail } =
            status_with(&kube, "shop", "orders", &CancellationToken::new()).unwrap()
        else {
            panic!("expected database");
        };
        assert_eq!(detail.bound_claims.as_deref(), Some(&[expected][..]));

        let denied_argo = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(
                    json!({ "items": [db_obj("shop", "orders", "pg", 1, "u1", "1")] }).to_string(),
                ),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(claim_list.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "application.argoproj.io",
                    name: None,
                    scope: KubeScope::Namespace("argocd"),
                },
                FakeReply::Fail {
                    exit: 1,
                    stderr: "Forbidden".into(),
                },
            );
        let fallback_rows = list_with(&denied_argo, &CancellationToken::new()).unwrap();
        assert_eq!(
            fallback_rows[0].bound_claims.as_deref(),
            Some(
                &[BoundClaimRef {
                    claim_name: "api-pg".to_string(),
                    namespace: "shop".to_string(),
                    workload: Some("api".to_string()),
                    registration: None,
                    project: None,
                }][..]
            )
        );
    }
}
