// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `SharedVolume` reads and guarded mutations (`volume list`, `volume status`,
//! `volume create`, `volume rm` — D.8b / D29 capacity scope honesty).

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
    active_claims_for_shared_volume, active_volume_claim_names, build_bound_claims,
    list_argo_workload_owners, list_resource_claims, namespace_exists, owner_application_name,
    text, validate_dns_1123, ArgoWorkloadOwner, BoundClaimRef,
};

const RESOURCE: &str = "sharedvolume.apprafter.io";
const PLURAL: &str = "sharedvolumes";

/// Summary row for `apprafter volume list` across all namespaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SharedVolumeRow {
    pub namespace: String,
    pub name: String,
    pub size: String,
    pub ready: bool,
    pub ref_count: i64,
    pub pvc_ref: Option<String>,
    pub used_bytes: Option<i64>,
    pub capacity_bytes: Option<i64>,
    /// D29: `"host"` when backed by node local-path (shared host filesystem).
    pub capacity_scope: Option<String>,
    pub capacity_warning: Option<String>,
    /// Active claim names in this namespace; `None` when claim list failed.
    pub bound_apps: Option<Vec<String>>,
    /// Active claims enriched with owning workload & Argo CD registration; `None` when claim list failed.
    pub bound_claims: Option<Vec<BoundClaimRef>>,
}

/// Full detail for one `SharedVolume` (`apprafter volume status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SharedVolumeDetail {
    pub namespace: String,
    pub name: String,
    pub size: String,
    pub ready: bool,
    pub ref_count: i64,
    pub pvc_ref: Option<String>,
    pub used_bytes: Option<i64>,
    pub capacity_bytes: Option<i64>,
    pub capacity_scope: Option<String>,
    pub capacity_warning: Option<String>,
    /// `None` when ResourceClaims could not be listed; `Some([])` when measured empty.
    pub bound_apps: Option<Vec<String>>,
    /// Active claims enriched with owning workload & Argo CD registration; `None` when claim list failed.
    pub bound_claims: Option<Vec<BoundClaimRef>>,
}

/// Result of querying one `SharedVolume` by exact `namespace/name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "volume",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NamedSharedVolume {
    Found { detail: Box<SharedVolumeDetail> },
    Missing,
}

/// Request to create a new `SharedVolume` CR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeCreateRequest {
    pub name: String,
    pub namespace: String,
    pub size: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoVolumeCreate {
    InvalidName { name: String, message: String },
    InvalidNamespace { namespace: String, message: String },
    InvalidSize { size: String, message: String },
    NamespaceMissing { namespace: String },
    AlreadyExists { namespace: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeCreatePayload {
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
pub enum VolumeCreatePrepared {
    Ready {
        plan: Box<Plan<VolumeCreatePayload>>,
    },
    Refused {
        why: NoVolumeCreate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum VolumeCreateExecuted {
    Created { namespace: String, name: String },
    AlreadyExists { namespace: String, name: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    RefusedAtDoor { why: NoVolumeCreate },
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoVolumeRemove {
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
pub struct VolumeRemovePayload {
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
pub enum VolumeRemovePrepared {
    Ready {
        detail: Box<SharedVolumeDetail>,
        plan: Box<Plan<VolumeRemovePayload>>,
    },
    Refused {
        why: NoVolumeRemove,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum VolumeRemoveExecuted {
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

fn capacity_warning_message(sv: &Value) -> Option<String> {
    let conds = sv.pointer("/status/conditions")?.as_array()?;
    let cond = conds
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("CapacityWarning"))?;
    if cond.get("status").and_then(Value::as_str) != Some("True") {
        return None;
    }
    cond.get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn parse_row(
    sv: &Value,
    matched: Option<&[&Value]>,
    owners: &BTreeMap<(String, String), ArgoWorkloadOwner>,
) -> SharedVolumeRow {
    let namespace = text(sv, "/metadata/namespace").unwrap_or_default();
    let name = text(sv, "/metadata/name").unwrap_or_default();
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
    SharedVolumeRow {
        namespace,
        name,
        size: text(sv, "/spec/size").unwrap_or_default(),
        ready: sv
            .pointer("/status/ready")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ref_count: sv
            .pointer("/status/refCount")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        pvc_ref: text(sv, "/status/pvcRef").filter(|s| !s.is_empty()),
        used_bytes: sv
            .pointer("/status/capacity/usedBytes")
            .and_then(Value::as_i64),
        capacity_bytes: sv
            .pointer("/status/capacity/capacityBytes")
            .and_then(Value::as_i64),
        capacity_scope: text(sv, "/status/capacity/scope").filter(|s| !s.is_empty()),
        capacity_warning: capacity_warning_message(sv),
        bound_apps,
        bound_claims,
    }
}

fn parse_detail(
    sv: &Value,
    bound_apps: Option<Vec<String>>,
    bound_claims: Option<Vec<BoundClaimRef>>,
) -> SharedVolumeDetail {
    SharedVolumeDetail {
        namespace: text(sv, "/metadata/namespace").unwrap_or_default(),
        name: text(sv, "/metadata/name").unwrap_or_default(),
        size: text(sv, "/spec/size").unwrap_or_default(),
        ready: sv
            .pointer("/status/ready")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ref_count: sv
            .pointer("/status/refCount")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        pvc_ref: text(sv, "/status/pvcRef").filter(|s| !s.is_empty()),
        used_bytes: sv
            .pointer("/status/capacity/usedBytes")
            .and_then(Value::as_i64),
        capacity_bytes: sv
            .pointer("/status/capacity/capacityBytes")
            .and_then(Value::as_i64),
        capacity_scope: text(sv, "/status/capacity/scope").filter(|s| !s.is_empty()),
        capacity_warning: capacity_warning_message(sv),
        bound_apps,
        bound_claims,
    }
}

/// List every `SharedVolume` across all namespaces with active claim bindings.
pub fn list_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<Vec<SharedVolumeRow>> {
    list_in_namespace_with(kube, None, cancel)
}

/// List `SharedVolume` resources in one namespace (when `namespace` is non-empty) or all
/// namespaces (`None`), with active claim bindings fetched under the same scope.
pub fn list_in_namespace_with(
    kube: &dyn Kube,
    namespace: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<Vec<SharedVolumeRow>> {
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
    let matched_per_vol: Vec<Option<Vec<&Value>>> = items
        .iter()
        .map(|sv| {
            let ns = text(sv, "/metadata/namespace").unwrap_or_default();
            let name = text(sv, "/metadata/name").unwrap_or_default();
            claims
                .as_deref()
                .map(|all| active_claims_for_shared_volume(all, Some(&ns), &name))
        })
        .collect();
    let any_owned = matched_per_vol
        .iter()
        .flatten()
        .any(|matched| matched.iter().any(|c| owner_application_name(c).is_some()));
    let owners = if any_owned {
        list_argo_workload_owners(kube, cancel)
    } else {
        BTreeMap::new()
    };
    let mut rows: Vec<SharedVolumeRow> = items
        .iter()
        .zip(matched_per_vol.iter())
        .map(|(sv, matched)| parse_row(sv, matched.as_deref(), &owners))
        .collect();
    rows.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
    Ok(rows)
}

/// Read exact `SharedVolume` detail at `namespace/name`.
pub fn status_with(
    kube: &dyn Kube,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<NamedSharedVolume> {
    let namespace = namespace.trim();
    let name = name.trim();
    if !is_dns_label(namespace) || !is_dns_label(name) {
        return Ok(NamedSharedVolume::Missing);
    }
    let q = KubeGet {
        resource: RESOURCE,
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    };
    let Some(sv) = kube.get(&q, cancel)? else {
        return Ok(NamedSharedVolume::Missing);
    };
    if text(&sv, "/metadata/namespace").as_deref() != Some(namespace)
        || text(&sv, "/metadata/name").as_deref() != Some(name)
    {
        return Ok(NamedSharedVolume::Missing);
    }
    let claims = list_resource_claims(kube, KubeScope::Namespace(namespace), cancel);
    let matched = claims
        .as_deref()
        .map(|items| active_claims_for_shared_volume(items, None, name));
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
    Ok(NamedSharedVolume::Found {
        detail: Box::new(parse_detail(&sv, bound_apps, bound_claims)),
    })
}

fn valid_quantity(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.len() > 32 {
        return false;
    }
    let digits_end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_end == 0 || s[..digits_end].parse::<u64>().ok() == Some(0) {
        return false;
    }
    let suffix = &s[digits_end..];
    suffix.is_empty()
        || matches!(
            suffix,
            "Ki" | "Mi" | "Gi" | "Ti" | "Pi" | "Ei" | "k" | "M" | "G" | "T" | "P" | "E"
        )
}

pub fn build_manifest(name: &str, size: &str, namespace: &str) -> Value {
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "SharedVolume",
        "metadata": { "name": name, "namespace": namespace },
        "spec": { "size": size }
    })
}

pub fn create_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    req: &VolumeCreateRequest,
    cancel: &CancellationToken,
) -> CoreResult<VolumeCreatePrepared> {
    cancel.check()?;
    let name = req.name.trim();
    let namespace = req.namespace.trim();
    let size = req.size.trim();

    if let Err(message) = validate_dns_1123(name, "Volume name") {
        return Ok(VolumeCreatePrepared::Refused {
            why: NoVolumeCreate::InvalidName {
                name: name.to_string(),
                message,
            },
        });
    }
    if let Err(message) = validate_dns_1123(namespace, "Namespace") {
        return Ok(VolumeCreatePrepared::Refused {
            why: NoVolumeCreate::InvalidNamespace {
                namespace: namespace.to_string(),
                message,
            },
        });
    }
    if !valid_quantity(size) {
        return Ok(VolumeCreatePrepared::Refused {
            why: NoVolumeCreate::InvalidSize {
                size: size.to_string(),
                message: "Expected a Kubernetes storage quantity such as 5Gi or 100Mi.".to_string(),
            },
        });
    }
    if !namespace_exists(kube, namespace, cancel)? {
        return Ok(VolumeCreatePrepared::Refused {
            why: NoVolumeCreate::NamespaceMissing {
                namespace: namespace.to_string(),
            },
        });
    }
    let existing = kube.get(
        &KubeGet {
            resource: RESOURCE,
            name: Some(name),
            scope: KubeScope::Namespace(namespace),
        },
        cancel,
    )?;
    if existing.is_some() {
        return Ok(VolumeCreatePrepared::Refused {
            why: NoVolumeCreate::AlreadyExists {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let manifest = build_manifest(name, size, namespace);
    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("Create shared volume · {namespace}/{name}"),
        changes: vec![PlannedChange {
            kind: "SharedVolume".to_string(),
            object: format!("{namespace}/{name}"),
            action: ChangeAction::Create,
            detail: Some(format!("size {size} in namespace {namespace}")),
        }],
        payload: VolumeCreatePayload {
            target,
            namespace: namespace.to_string(),
            name: name.to_string(),
            manifest,
        },
    });
    Ok(VolumeCreatePrepared::Ready { plan })
}

pub fn create_execute_with(
    access: &ClusterAccess,
    plan: Plan<VolumeCreatePayload>,
    cancel: &CancellationToken,
) -> CoreResult<VolumeCreateExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(VolumeCreateExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    if !namespace_exists(access.kube(), &payload.namespace, cancel)? {
        return Ok(VolumeCreateExecuted::RefusedAtDoor {
            why: NoVolumeCreate::NamespaceMissing {
                namespace: payload.namespace,
            },
        });
    }
    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");
    Ok(match writes.create_manifest(&payload.manifest, cancel)? {
        KubeCreated::Created => VolumeCreateExecuted::Created {
            namespace: payload.namespace,
            name: payload.name,
        },
        KubeCreated::AlreadyExists => VolumeCreateExecuted::AlreadyExists {
            namespace: payload.namespace,
            name: payload.name,
        },
        KubeCreated::Refused { kind } => VolumeCreateExecuted::Refused { kind },
        KubeCreated::Unknown => VolumeCreateExecuted::Unknown,
    })
}

pub fn remove_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<VolumeRemovePrepared> {
    cancel.check()?;
    let namespace = namespace.trim();
    let name = name.trim();
    if !is_dns_label(namespace) || !is_dns_label(name) {
        return Ok(VolumeRemovePrepared::Refused {
            why: NoVolumeRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let Some(sv) = kube.get(
        &KubeGet {
            resource: RESOURCE,
            name: Some(name),
            scope: KubeScope::Namespace(namespace),
        },
        cancel,
    )?
    else {
        return Ok(VolumeRemovePrepared::Refused {
            why: NoVolumeRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    };
    if text(&sv, "/metadata/namespace").as_deref() != Some(namespace)
        || text(&sv, "/metadata/name").as_deref() != Some(name)
    {
        return Ok(VolumeRemovePrepared::Refused {
            why: NoVolumeRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let bound_apps = list_resource_claims(kube, KubeScope::Namespace(namespace), cancel)
        .map(|items| active_volume_claim_names(&items, None, name));
    let detail = parse_detail(&sv, bound_apps.clone(), None);
    if detail.ref_count > 0 {
        return Ok(VolumeRemovePrepared::Refused {
            why: NoVolumeRemove::InUse {
                namespace: namespace.to_string(),
                name: name.to_string(),
                ref_count: detail.ref_count,
                bound_apps,
            },
        });
    }
    let Some(identity) = object_identity(&sv) else {
        return Ok(VolumeRemovePrepared::Refused {
            why: NoVolumeRemove::UnholdableIdentity {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    };
    let plan = Box::new(Plan {
        class: PlanClass::Destructive,
        title: format!("Remove shared volume · {namespace}/{name}"),
        changes: vec![PlannedChange {
            kind: "SharedVolume".to_string(),
            object: format!("{namespace}/{name}"),
            action: ChangeAction::Delete,
            detail: Some(format!(
                "Deletes {} SharedVolume and its PVC data",
                detail.size
            )),
        }],
        payload: VolumeRemovePayload {
            target,
            namespace: namespace.to_string(),
            name: name.to_string(),
            identity,
        },
    });
    Ok(VolumeRemovePrepared::Ready {
        detail: Box::new(detail),
        plan,
    })
}

pub fn remove_execute_with(
    access: &ClusterAccess,
    plan: Plan<VolumeRemovePayload>,
    cancel: &CancellationToken,
) -> CoreResult<VolumeRemoveExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(VolumeRemoveExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let q = KubeGet {
        resource: RESOURCE,
        name: Some(&payload.name),
        scope: KubeScope::Namespace(&payload.namespace),
    };
    let Some(current) = access.kube().get(&q, cancel)? else {
        return Ok(VolumeRemoveExecuted::AlreadyGone {
            namespace: payload.namespace,
            name: payload.name,
        });
    };
    let ref_count = current
        .pointer("/status/refCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if ref_count > 0 {
        let bound = list_resource_claims(
            access.kube(),
            KubeScope::Namespace(&payload.namespace),
            cancel,
        )
        .map(|items| active_volume_claim_names(&items, None, &payload.name));
        return Ok(VolumeRemoveExecuted::InUse {
            namespace: payload.namespace,
            name: payload.name,
            ref_count,
            bound_apps: bound,
        });
    }
    let Some(fresh_id) = object_identity(&current) else {
        return Ok(VolumeRemoveExecuted::Conflict {
            namespace: payload.namespace,
            name: payload.name,
        });
    };
    if fresh_id != payload.identity {
        return Ok(VolumeRemoveExecuted::Conflict {
            namespace: payload.namespace,
            name: payload.name,
        });
    }
    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");
    let outcome = writes.delete_conditional(
        DATA_GROUP_VERSION,
        PLURAL,
        &payload.namespace,
        &payload.name,
        &payload.identity.uid,
        &payload.identity.resource_version,
        cancel,
    )?;
    Ok(match outcome {
        KubeDeleted::Deleted => VolumeRemoveExecuted::Removed {
            namespace: payload.namespace,
            name: payload.name,
        },
        KubeDeleted::AlreadyGone => VolumeRemoveExecuted::AlreadyGone {
            namespace: payload.namespace,
            name: payload.name,
        },
        KubeDeleted::Conflict => VolumeRemoveExecuted::Conflict {
            namespace: payload.namespace,
            name: payload.name,
        },
        KubeDeleted::Refused { kind } => VolumeRemoveExecuted::Refused { kind },
        KubeDeleted::Unknown => VolumeRemoveExecuted::Unknown {
            namespace: payload.namespace,
            name: payload.name,
        },
    })
}

impl ClusterAccess {
    pub fn data_volume_list(&self, cancel: &CancellationToken) -> CoreResult<Vec<SharedVolumeRow>> {
        list_with(self.kube(), cancel)
    }

    pub fn data_volume_list_in_namespace(
        &self,
        namespace: Option<&str>,
        cancel: &CancellationToken,
    ) -> CoreResult<Vec<SharedVolumeRow>> {
        list_in_namespace_with(self.kube(), namespace, cancel)
    }

    pub fn data_volume_status(
        &self,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<NamedSharedVolume> {
        status_with(self.kube(), namespace, name, cancel)
    }

    pub fn data_volume_create_prepare(
        &self,
        req: &VolumeCreateRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<VolumeCreatePrepared> {
        create_prepare_with(self.kube(), self.target().clone(), req, cancel)
    }

    pub fn data_volume_create_execute(
        &self,
        plan: Plan<VolumeCreatePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<VolumeCreateExecuted> {
        create_execute_with(self, plan, cancel)
    }

    pub fn data_volume_remove_prepare(
        &self,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<VolumeRemovePrepared> {
        remove_prepare_with(self.kube(), self.target().clone(), namespace, name, cancel)
    }

    pub fn data_volume_remove_execute(
        &self,
        plan: Plan<VolumeRemovePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<VolumeRemoveExecuted> {
        remove_execute_with(self, plan, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::test_target;
    use crate::kube::{FakeKube, FakeReply};

    #[test]
    fn preserves_d29_host_capacity_scope_and_warning_condition() {
        let vol = json!({
            "metadata": {
                "namespace": "media",
                "name": "uploads",
                "uid": "v-1",
                "resourceVersion": "9"
            },
            "spec": { "size": "20Gi" },
            "status": {
                "ready": true,
                "refCount": 1,
                "pvcRef": "media/pvc-uploads",
                "capacity": {
                    "usedBytes": 1000,
                    "capacityBytes": 5000,
                    "scope": "host"
                },
                "conditions": [{
                    "type": "CapacityWarning",
                    "status": "True",
                    "message": "Host disk 85% full"
                }]
            }
        });
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(json!({ "items": [vol] }).to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(
                    json!({
                        "items": [{
                            "metadata": { "namespace": "media", "name": "cms-uploads" },
                            "spec": { "sharedRef": "uploads" }
                        }]
                    })
                    .to_string(),
                ),
            );
        let rows = list_with(&kube, &CancellationToken::new()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].capacity_scope.as_deref(), Some("host"));
        assert_eq!(
            rows[0].capacity_warning.as_deref(),
            Some("Host disk 85% full")
        );
        assert_eq!(
            rows[0].bound_apps.as_deref(),
            Some(&["cms-uploads".to_string()][..])
        );
    }

    #[test]
    fn list_in_namespace_with_scopes_queries_to_namespace() {
        let vol = json!({
            "metadata": { "namespace": "media", "name": "uploads", "uid": "v-1", "resourceVersion": "9" },
            "spec": { "size": "20Gi" },
            "status": { "ready": true, "refCount": 0 }
        });
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: None,
                    scope: KubeScope::Namespace("media"),
                },
                FakeReply::Out(json!({ "items": [vol] }).to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::Namespace("media"),
                },
                FakeReply::Out(json!({ "items": [] }).to_string()),
            );
        let rows = list_in_namespace_with(&kube, Some("media"), &CancellationToken::new()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].namespace, "media");
        assert_eq!(rows[0].bound_apps, Some(Vec::new()));
    }

    #[test]
    fn create_validates_size_quantity_and_remove_refuses_in_use() {
        let vol = json!({
            "metadata": { "namespace": "shop", "name": "assets", "uid": "u", "resourceVersion": "1" },
            "spec": { "size": "5Gi" },
            "status": { "ready": true, "refCount": 1 }
        });
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: "namespace",
                    name: Some("shop"),
                    scope: KubeScope::Default,
                },
                FakeReply::Out(json!({ "metadata": { "name": "shop" } }).to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: Some("assets"),
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(vol.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(json!({ "items": [] }).to_string()),
            );
        let (_dir, target) = test_target("prod");
        let bad = create_prepare_with(
            &kube,
            target.clone(),
            &VolumeCreateRequest {
                name: "v1".into(),
                namespace: "shop".into(),
                size: "0Gi".into(),
            },
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            bad,
            VolumeCreatePrepared::Refused {
                why: NoVolumeCreate::InvalidSize { .. }
            }
        ));

        let rem = remove_prepare_with(&kube, target, "shop", "assets", &CancellationToken::new())
            .unwrap();
        assert!(matches!(
            rem,
            VolumeRemovePrepared::Refused {
                why: NoVolumeRemove::InUse { ref_count: 1, .. }
            }
        ));
    }

    #[test]
    fn matches_shared_volume_label_and_resolves_bound_claims_registration() {
        let vol = json!({
            "metadata": { "namespace": "media", "name": "uploads", "uid": "v-1", "resourceVersion": "2" },
            "spec": { "size": "20Gi" },
            "status": { "ready": true, "refCount": 1 }
        });
        let claims = json!({
            "items": [{
                "metadata": {
                    "namespace": "media",
                    "name": "cms-shared-disk-uploads",
                    "labels": { "apprafter.io/shared-volume": "uploads" },
                    "ownerReferences": [{
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "Application",
                        "name": "cms"
                    }]
                },
                "spec": { "type": "shared-disk" }
            }]
        });
        let argo = json!({
            "items": [{
                "metadata": { "namespace": "argocd", "name": "cms-prod" },
                "spec": {
                    "project": "media-apps",
                    "destination": { "namespace": "media" }
                },
                "status": {
                    "resources": [{
                        "group": "apprafter.io",
                        "kind": "Application",
                        "namespace": "media",
                        "name": "cms"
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
                FakeReply::Out(json!({ "items": [vol] }).to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: RESOURCE,
                    name: Some("uploads"),
                    scope: KubeScope::Namespace("media"),
                },
                FakeReply::Out(vol.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(claims.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "resourceclaim.apprafter.io",
                    name: None,
                    scope: KubeScope::Namespace("media"),
                },
                FakeReply::Out(claims.to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "application.argoproj.io",
                    name: None,
                    scope: KubeScope::Namespace("argocd"),
                },
                FakeReply::Out(argo.to_string()),
            );

        let expected = BoundClaimRef {
            claim_name: "cms-shared-disk-uploads".to_string(),
            namespace: "media".to_string(),
            workload: Some("cms".to_string()),
            registration: Some("cms-prod".to_string()),
            project: Some("media-apps".to_string()),
        };
        let rows = list_with(&kube, &CancellationToken::new()).unwrap();
        assert_eq!(
            rows[0].bound_apps.as_deref(),
            Some(&["cms-shared-disk-uploads".to_string()][..])
        );
        assert_eq!(
            rows[0].bound_claims.as_deref(),
            Some(&[expected.clone()][..])
        );

        let NamedSharedVolume::Found { detail } =
            status_with(&kube, "media", "uploads", &CancellationToken::new()).unwrap()
        else {
            panic!("expected volume");
        };
        assert_eq!(detail.bound_claims.as_deref(), Some(&[expected][..]));
    }
}
