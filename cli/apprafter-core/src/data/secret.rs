// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `SealedSecret` reads and guarded mutations (`secret list`, `secret seal`,
//! `secret remove` — D.8c / ADR 0039 + ADR 0046).

use std::collections::{BTreeMap, BTreeSet};

use cli_providers::k8s::sealing::{
    build_sealed_secret, controller_cert_raw_path, public_key_from_cert_pem,
};
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroize;

use crate::apps::is_dns_label;
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::SecretString;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::{KubeDataApplied, KubeDataDeleteOutcome};
use crate::kube::{Kube, KubeCreated, KubeErrorKind, KubeGet, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

use super::{namespace_exists, text, validate_dns_1123};

/// Summary row for `apprafter secret list`: exposes ONLY key names, never values or ciphertexts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SealedSecretRow {
    pub namespace: String,
    pub name: String,
    pub keys: Vec<String>,
    pub sealed_at: Option<String>,
    pub sealed_by: Option<String>,
    /// Consuming Application names resolving `secret:"<name>/<key>"`; `None` if read failed.
    pub consumer_apps: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSealEntryInput {
    pub key: String,
    pub value: SecretString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSealRequest {
    pub namespace: String,
    pub name: String,
    pub entries: Vec<SecretSealEntryInput>,
    pub create_namespace: bool,
    pub secret_type: String,
    pub sealed_by: String,
    pub stdout_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoSecretSeal {
    InvalidName { name: String, message: String },
    InvalidNamespace { namespace: String, message: String },
    EmptyEntries,
    InvalidKey { key: String, message: String },
    DuplicateKey { key: String },
    NamespaceMissing { namespace: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSealPayload {
    pub target: TargetRef,
    pub namespace: String,
    pub name: String,
    pub entries: Vec<(String, SecretString)>,
    pub create_namespace: bool,
    pub secret_type: String,
    pub sealed_by: String,
    pub stdout_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SecretSealPrepared {
    Ready {
        overwriting: bool,
        existing_keys: Vec<String>,
        consumer_apps: Option<Vec<String>>,
        plan: Box<Plan<SecretSealPayload>>,
    },
    Refused {
        why: NoSecretSeal,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SecretSealExecuted {
    Sealed {
        namespace: String,
        name: String,
        created_namespace: bool,
        consumer_apps: Option<Vec<String>>,
    },
    RenderedYaml {
        namespace: String,
        name: String,
        secret_type: String,
        yaml: String,
    },
    Refused {
        kind: KubeErrorKind,
    },
    CertUnavailable {
        kind: KubeErrorKind,
    },
    InvalidControllerCert,
    Unknown,
    RefusedAtDoor {
        why: NoSecretSeal,
    },
    WrongTarget {
        expected: String,
        carried: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoSecretRemove {
    NamespaceMissing { namespace: String, name: String },
    Missing { namespace: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRemovePayload {
    pub target: TargetRef,
    pub namespace: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SecretRemovePrepared {
    Ready {
        consumer_apps: Option<Vec<String>>,
        plan: Box<Plan<SecretRemovePayload>>,
    },
    Refused {
        why: NoSecretRemove,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SecretRemoveExecuted {
    Removed { namespace: String, name: String },
    AlreadyGone { namespace: String, name: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

fn valid_secret_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 253
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn collect_env_secret_consumers(
    env: Option<&Value>,
    secret_name: &str,
    out: &mut BTreeSet<String>,
    app: &str,
) {
    let Some(map) = env.and_then(Value::as_object) else {
        return;
    };
    for val in map.values() {
        let Some(path) = val.get("secret").and_then(Value::as_str) else {
            continue;
        };
        if let Some((target_secret, _key)) = path.split_once('/') {
            if target_secret == secret_name {
                out.insert(app.to_string());
            }
        }
    }
}

/// Scans `applications.apprafter.io` for `{ "secret": "<name>/<key>" }` bindings across base
/// and per-environment overrides (`apps_consuming` parity with CLI `secret::parse_secret_bindings`).
pub(crate) fn parse_consumers_by_secret(
    apps_json: &Value,
) -> BTreeMap<(String, String), Vec<String>> {
    let mut by_secret: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for item in apps_json
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let Some(app) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let ns = item
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .unwrap_or_default();

        let mut refs_in = |env: Option<&Value>| {
            let Some(map) = env.and_then(Value::as_object) else {
                return;
            };
            for val in map.values() {
                if let Some((sec, _)) = val
                    .get("secret")
                    .and_then(Value::as_str)
                    .and_then(|p| p.split_once('/'))
                {
                    by_secret
                        .entry((ns.to_string(), sec.to_string()))
                        .or_default()
                        .insert(app.to_string());
                }
            }
        };

        refs_in(item.pointer("/spec/base/env"));
        if let Some(envs) = item
            .pointer("/spec/environments")
            .and_then(Value::as_object)
        {
            for env_body in envs.values() {
                refs_in(env_body.get("env"));
            }
        }
    }
    by_secret
        .into_iter()
        .map(|(k, apps)| (k, apps.into_iter().collect()))
        .collect()
}

fn consumers_in_namespace(
    kube: &dyn Kube,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> Option<Vec<String>> {
    let listed = kube
        .get(
            &KubeGet {
                resource: "applications.apprafter.io",
                name: None,
                scope: KubeScope::Namespace(namespace),
            },
            cancel,
        )
        .ok()??;
    let mut apps = BTreeSet::new();
    for item in listed
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        if item.pointer("/metadata/namespace").and_then(Value::as_str) != Some(namespace) {
            continue;
        }
        let Some(app) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        collect_env_secret_consumers(item.pointer("/spec/base/env"), name, &mut apps, app);
        if let Some(envs) = item
            .pointer("/spec/environments")
            .and_then(Value::as_object)
        {
            for env_body in envs.values() {
                collect_env_secret_consumers(env_body.get("env"), name, &mut apps, app);
            }
        }
    }
    Some(apps.into_iter().collect())
}

fn sorted_keys_of(ss: &Value) -> Vec<String> {
    let mut keys: Vec<String> = ss
        .pointer("/spec/encryptedData")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

/// List `SealedSecret` resources within the specified Kubernetes scope, exposing key names only.
fn list_in_scope_with(
    kube: &dyn Kube,
    scope: KubeScope<'_>,
    cancel: &CancellationToken,
) -> CoreResult<Vec<SealedSecretRow>> {
    let listed = kube.get(
        &KubeGet {
            resource: "sealedsecrets",
            name: None,
            scope,
        },
        cancel,
    )?;
    let apps = kube
        .get(
            &KubeGet {
                resource: "applications.apprafter.io",
                name: None,
                scope,
            },
            cancel,
        )
        .ok()
        .flatten()
        .map(|v| parse_consumers_by_secret(&v));

    let items = listed
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut rows: Vec<SealedSecretRow> = items
        .iter()
        .filter_map(|item| {
            let name = text(item, "/metadata/name")?;
            let namespace = text(item, "/metadata/namespace").unwrap_or_default();
            let keys = sorted_keys_of(item);
            let sealed_at = text(item, "/metadata/annotations/apprafter.io~1sealed-at");
            let sealed_by = text(item, "/metadata/annotations/apprafter.io~1sealed-by");
            let consumer_apps = apps.as_ref().map(|map| {
                map.get(&(namespace.clone(), name.clone()))
                    .cloned()
                    .unwrap_or_default()
            });
            Some(SealedSecretRow {
                namespace,
                name,
                keys,
                sealed_at,
                sealed_by,
                consumer_apps,
            })
        })
        .collect();
    rows.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
    Ok(rows)
}

/// List all `SealedSecret` resources across every namespace with key names only.
pub fn list_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<Vec<SealedSecretRow>> {
    list_in_scope_with(kube, KubeScope::AllNamespaces, cancel)
}

/// List `SealedSecret` resources inside `namespace` with key names only (`secret list --namespace`).
pub fn list_in_namespace_with(
    kube: &dyn Kube,
    namespace: &str,
    cancel: &CancellationToken,
) -> CoreResult<Vec<SealedSecretRow>> {
    let ns = namespace.trim();
    if ns.is_empty() {
        return list_in_scope_with(kube, KubeScope::AllNamespaces, cancel);
    }
    list_in_scope_with(kube, KubeScope::Namespace(ns), cancel)
}

pub fn seal_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    req: SecretSealRequest,
    cancel: &CancellationToken,
) -> CoreResult<SecretSealPrepared> {
    cancel.check()?;
    let name = req.name.trim().to_string();
    let namespace = req.namespace.trim().to_string();

    if let Err(message) = validate_dns_1123(&name, "Secret name") {
        return Ok(SecretSealPrepared::Refused {
            why: NoSecretSeal::InvalidName { name, message },
        });
    }
    if let Err(message) = validate_dns_1123(&namespace, "Namespace") {
        return Ok(SecretSealPrepared::Refused {
            why: NoSecretSeal::InvalidNamespace { namespace, message },
        });
    }
    if req.entries.is_empty() {
        return Ok(SecretSealPrepared::Refused {
            why: NoSecretSeal::EmptyEntries,
        });
    }

    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(req.entries.len());
    for entry in req.entries {
        let k = entry.key.trim().to_string();
        if !valid_secret_key(&k) {
            return Ok(SecretSealPrepared::Refused {
                why: NoSecretSeal::InvalidKey {
                    key: k,
                    message: "Key must match ^[-._a-zA-Z0-9]+$ and be 1..253 chars.".to_string(),
                },
            });
        }
        if !seen.insert(k.clone()) {
            return Ok(SecretSealPrepared::Refused {
                why: NoSecretSeal::DuplicateKey { key: k },
            });
        }
        entries.push((k, entry.value));
    }

    let sealed_by = if req.sealed_by.trim().is_empty() {
        "apprafter-desktop".to_string()
    } else {
        req.sealed_by.trim().to_string()
    };
    let secret_type = if req.secret_type.trim().is_empty() {
        "Opaque".to_string()
    } else {
        req.secret_type.trim().to_string()
    };

    if req.stdout_only {
        let key_names: Vec<String> = entries.iter().map(|(k, _)| k.clone()).collect();
        let changes = vec![PlannedChange {
            kind: "SealedSecretYaml".to_string(),
            object: format!("{namespace}/{name}"),
            action: ChangeAction::Create,
            detail: Some(format!(
                "Encrypt keys ({}) locally with controller cert (type {secret_type}, --stdout); cluster is not modified",
                key_names.join(", ")
            )),
        }];
        let plan = Box::new(Plan {
            class: PlanClass::Bounded,
            title: format!("Render SealedSecret YAML · {namespace}/{name}"),
            changes,
            payload: SecretSealPayload {
                target,
                namespace,
                name,
                entries,
                create_namespace: false,
                secret_type,
                sealed_by,
                stdout_only: true,
            },
        });
        return Ok(SecretSealPrepared::Ready {
            overwriting: false,
            existing_keys: Vec::new(),
            consumer_apps: None,
            plan,
        });
    }

    let ns_present = namespace_exists(kube, &namespace, cancel)?;
    if !ns_present && !req.create_namespace {
        return Ok(SecretSealPrepared::Refused {
            why: NoSecretSeal::NamespaceMissing { namespace },
        });
    }

    let existing_ss = if ns_present {
        kube.get(
            &KubeGet {
                resource: "sealedsecret",
                name: Some(&name),
                scope: KubeScope::Namespace(&namespace),
            },
            cancel,
        )?
    } else {
        None
    };
    let existing_plain = if ns_present && existing_ss.is_none() {
        kube.get(
            &KubeGet {
                resource: "secret",
                name: Some(&name),
                scope: KubeScope::Namespace(&namespace),
            },
            cancel,
        )?
    } else {
        None
    };

    let overwriting = existing_ss.is_some() || existing_plain.is_some();
    let existing_keys = existing_ss.as_ref().map(sorted_keys_of).unwrap_or_default();
    let consumer_apps = if ns_present {
        consumers_in_namespace(kube, &namespace, &name, cancel)
    } else {
        Some(Vec::new())
    };

    let key_names: Vec<String> = entries.iter().map(|(k, _)| k.clone()).collect();
    let mut changes = Vec::new();
    if !ns_present {
        changes.push(PlannedChange {
            kind: "Namespace".to_string(),
            object: namespace.clone(),
            action: ChangeAction::Create,
            detail: Some("Explicit opt-in: creates missing target namespace before sealing".into()),
        });
    }
    let type_suffix = if secret_type != "Opaque" {
        format!(", type={secret_type}")
    } else {
        String::new()
    };
    changes.push(PlannedChange {
        kind: "SealedSecret".to_string(),
        object: format!("{namespace}/{name}"),
        action: if overwriting {
            ChangeAction::Replace
        } else {
            ChangeAction::Create
        },
        detail: Some(format!(
            "Seals key names only ({}) client-side via controller RSA-OAEP cert{}",
            key_names.join(", "),
            type_suffix
        )),
    });

    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("Seal secret · {namespace}/{name}"),
        changes,
        payload: SecretSealPayload {
            target,
            namespace,
            name,
            entries,
            create_namespace: req.create_namespace,
            secret_type,
            sealed_by,
            stdout_only: false,
        },
    });
    Ok(SecretSealPrepared::Ready {
        overwriting,
        existing_keys,
        consumer_apps,
        plan,
    })
}

fn render_sealed_secret_cr(
    cert_pem: &str,
    namespace: &str,
    name: &str,
    entries: &[(String, SecretString)],
    secret_type: &str,
    sealed_by: &str,
) -> CoreResult<Option<Value>> {
    let Ok(pub_key) = public_key_from_cert_pem(cert_pem) else {
        return Ok(None);
    };
    let mut data: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (k, v) in entries {
        data.insert(k.clone(), v.expose().as_bytes().to_vec());
    }
    let cr_res = build_sealed_secret(&pub_key, namespace, name, &data, secret_type);
    for v in data.values_mut() {
        v.zeroize();
    }
    let mut cr = cr_res
        .map_err(|e| CoreError::from(cli_core::CliError::Other(format!("seal secret: {e}"))))?;

    if let Some(meta) = cr.pointer_mut("/metadata").and_then(Value::as_object_mut) {
        let ann = meta
            .entry("annotations")
            .or_insert_with(|| Value::Object(Default::default()));
        if let Some(ann_map) = ann.as_object_mut() {
            ann_map.insert(
                "apprafter.io/sealed-by".to_string(),
                Value::String(sealed_by.to_string()),
            );
            ann_map.insert(
                "apprafter.io/sealed-at".to_string(),
                Value::String(jiff::Timestamp::now().to_string()),
            );
        }
    }
    Ok(Some(cr))
}

pub fn seal_execute_with(
    access: &ClusterAccess,
    plan: Plan<SecretSealPayload>,
    cancel: &CancellationToken,
) -> CoreResult<SecretSealExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(SecretSealExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");

    let mut created_namespace = false;
    if !payload.stdout_only && !namespace_exists(access.kube(), &payload.namespace, cancel)? {
        if !payload.create_namespace {
            return Ok(SecretSealExecuted::RefusedAtDoor {
                why: NoSecretSeal::NamespaceMissing {
                    namespace: payload.namespace,
                },
            });
        }
        match writes.create_namespace(&payload.namespace, cancel)? {
            KubeCreated::Created | KubeCreated::AlreadyExists => {
                created_namespace = true;
            }
            KubeCreated::Refused { kind } => return Ok(SecretSealExecuted::Refused { kind }),
            KubeCreated::Unknown => return Ok(SecretSealExecuted::Unknown),
        }
    }

    let pem = match writes.get_raw_text(&controller_cert_raw_path(), cancel)? {
        Ok(p) => p,
        Err((kind, _msg)) => return Ok(SecretSealExecuted::CertUnavailable { kind }),
    };
    let Some(cr) = render_sealed_secret_cr(
        &pem,
        &payload.namespace,
        &payload.name,
        &payload.entries,
        &payload.secret_type,
        &payload.sealed_by,
    )?
    else {
        return Ok(SecretSealExecuted::InvalidControllerCert);
    };

    if payload.stdout_only {
        let yaml = serde_saphyr::to_string(&cr).map_err(|e| {
            CoreError::from(cli_core::CliError::Other(format!(
                "render sealed secret yaml: {e}"
            )))
        })?;
        return Ok(SecretSealExecuted::RenderedYaml {
            namespace: payload.namespace,
            name: payload.name,
            secret_type: payload.secret_type,
            yaml,
        });
    }

    match writes.apply_manifest(&cr, cancel)? {
        KubeDataApplied::Applied => {
            let consumer_apps =
                consumers_in_namespace(access.kube(), &payload.namespace, &payload.name, cancel);
            Ok(SecretSealExecuted::Sealed {
                namespace: payload.namespace,
                name: payload.name,
                created_namespace,
                consumer_apps,
            })
        }
        KubeDataApplied::Refused { kind } => Ok(SecretSealExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(SecretSealExecuted::Unknown),
    }
}

pub fn remove_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<SecretRemovePrepared> {
    cancel.check()?;
    let namespace = namespace.trim();
    let name = name.trim();
    if !is_dns_label(namespace) || !is_dns_label(name) {
        return Ok(SecretRemovePrepared::Refused {
            why: NoSecretRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    if !namespace_exists(kube, namespace, cancel)? {
        return Ok(SecretRemovePrepared::Refused {
            why: NoSecretRemove::NamespaceMissing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let has_ss = kube
        .get(
            &KubeGet {
                resource: "sealedsecret",
                name: Some(name),
                scope: KubeScope::Namespace(namespace),
            },
            cancel,
        )?
        .is_some();
    let has_plain = if has_ss {
        true
    } else {
        kube.get(
            &KubeGet {
                resource: "secret",
                name: Some(name),
                scope: KubeScope::Namespace(namespace),
            },
            cancel,
        )?
        .is_some()
    };
    if !has_ss && !has_plain {
        return Ok(SecretRemovePrepared::Refused {
            why: NoSecretRemove::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    let consumer_apps = consumers_in_namespace(kube, namespace, name, cancel);
    let plan = Box::new(Plan {
        class: PlanClass::Destructive,
        title: format!("Remove secret · {namespace}/{name}"),
        changes: vec![PlannedChange {
            kind: "SealedSecret + Secret".to_string(),
            object: format!("{namespace}/{name}"),
            action: ChangeAction::Delete,
            detail: Some("Deletes SealedSecret and unsealed Secret (--ignore-not-found)".into()),
        }],
        payload: SecretRemovePayload {
            target,
            namespace: namespace.to_string(),
            name: name.to_string(),
        },
    });
    Ok(SecretRemovePrepared::Ready {
        consumer_apps,
        plan,
    })
}

pub fn remove_execute_with(
    access: &ClusterAccess,
    plan: Plan<SecretRemovePayload>,
    cancel: &CancellationToken,
) -> CoreResult<SecretRemoveExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(SecretRemoveExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let writes = access
        .kube()
        .data_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeDataWrite");
    let mut deleted_any = false;
    for kind in ["sealedsecret", "secret"] {
        match writes.delete_ignore_missing(kind, &payload.namespace, &payload.name, cancel)? {
            KubeDataDeleteOutcome::Deleted => deleted_any = true,
            KubeDataDeleteOutcome::AlreadyGone => {}
            KubeDataDeleteOutcome::Refused { kind } => {
                return Ok(SecretRemoveExecuted::Refused { kind });
            }
            KubeDataDeleteOutcome::Unknown => return Ok(SecretRemoveExecuted::Unknown),
        }
    }
    Ok(if deleted_any {
        SecretRemoveExecuted::Removed {
            namespace: payload.namespace,
            name: payload.name,
        }
    } else {
        SecretRemoveExecuted::AlreadyGone {
            namespace: payload.namespace,
            name: payload.name,
        }
    })
}

impl ClusterAccess {
    pub fn data_secret_list(&self, cancel: &CancellationToken) -> CoreResult<Vec<SealedSecretRow>> {
        list_with(self.kube(), cancel)
    }

    pub fn data_secret_list_in_namespace(
        &self,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Vec<SealedSecretRow>> {
        list_in_namespace_with(self.kube(), namespace, cancel)
    }

    pub fn data_secret_seal_prepare(
        &self,
        req: SecretSealRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<SecretSealPrepared> {
        seal_prepare_with(self.kube(), self.target().clone(), req, cancel)
    }

    pub fn data_secret_seal_execute(
        &self,
        plan: Plan<SecretSealPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<SecretSealExecuted> {
        seal_execute_with(self, plan, cancel)
    }

    pub fn data_secret_remove_prepare(
        &self,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<SecretRemovePrepared> {
        remove_prepare_with(self.kube(), self.target().clone(), namespace, name, cancel)
    }

    pub fn data_secret_remove_execute(
        &self,
        plan: Plan<SecretRemovePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<SecretRemoveExecuted> {
        remove_execute_with(self, plan, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::test_target;
    use crate::kube::{FakeKube, FakeReply};
    use serde_json::json;

    const TEST_CERT_PEM: &str = "-----BEGIN CERTIFICATE-----\n\
MIIDEzCCAfugAwIBAgIUEGwALXIt6VVjL69wEPgNvw6fy4IwDQYJKoZIhvcNAQEL\n\
BQAwGTEXMBUGA1UEAwwOc2VhbGVkLXNlY3JldHMwHhcNMjYwNTMwMTA1ODI2WhcN\n\
MzYwNTI3MTA1ODI2WjAZMRcwFQYDVQQDDA5zZWFsZWQtc2VjcmV0czCCASIwDQYJ\n\
KoZIhvcNAQEBBQADggEPADCCAQoCggEBAL+Baum+/DU1rtKMEQjmiHG5HUQSFfEz\n\
FffxQUdQFty5TCUxXZRDCQF/p19xow9j7wzv94XdpNEsdaxkFhPc3GqrazwJCTtN\n\
eRsaIFBbOQcfWAR5tozb5hEY0Acg9/qjNUpqIGyFd+ckrVd5PM4khLAgO+DJPWV7\n\
8xPDDt60ftx35zre2EJ/QaqY3x5P7rp1NXtUe3Djag/wN8Zfd9vW/uErL2vPAoQk\n\
DDwUh6CwzWYDZ6LP2WELWzg5la4GcMDQqunswjiIya8EdLn8tJegUofjKhSK4ItK\n\
KfQ/M2k6Fr4IT45+pjIpP8hchZSU3dQESZY9j4GOir5JsoMhVsImCEMCAwEAAaNT\n\
MFEwHQYDVR0OBBYEFPPlsGrc8nfLIsJTLHu/TlFKFdNqMB8GA1UdIwQYMBaAFPPl\n\
sGrc8nfLIsJTLHu/TlFKFdNqMA8GA1UdEwEB/wQFMAMBAf8wDQYJKoZIhvcNAQEL\n\
BQADggEBAJqdsHhxK1bDHYq2WEip+rbNm12FEowVYeNpKXHzz7iQ01ChyxnWfZB3\n\
HoNFzrWVovjS0rgkVdp8na1UCH7OSDVS5ZNA5MI69kKJDArersx1XJoT+XefO5pM\n\
3+gTqrbwkpxV8i6nYGgPcnbv4iCgPTXMVXY9scNmnH/qPI0cR3w5XmZ13M45GSCa\n\
GxF0B2cjA2v6+pxPGCi24U9Me4SZjPQIoya20GsMDvja337Etp46uSUWiQbVadJ5\n\
S76U0erGx//AVPudbq9NXMPpWtHO+uywxVP+TCpipJjkINNq27apueEQzlFdljJL\n\
vE/RXfo1pEArgO4rXBaZPr9LyWQ0ayM=\n\
-----END CERTIFICATE-----\n";

    #[test]
    fn list_with_never_leaks_ciphertext_and_maps_consumers() {
        let ss = json!({
            "metadata": {
                "namespace": "shop",
                "name": "stripe-keys",
                "annotations": {
                    "apprafter.io/sealed-at": "2026-10-01T12:00:00Z",
                    "apprafter.io/sealed-by": "alice"
                }
            },
            "spec": { "encryptedData": { "WEBHOOK": "AgB_SECRET_CIPHER", "API_KEY": "AgB_OTHER" } }
        });
        let apps = json!({
            "items": [{
                "metadata": { "namespace": "shop", "name": "checkout" },
                "spec": {
                    "base": { "env": { "STRIPE_KEY": { "secret": "stripe-keys/API_KEY" } } }
                }
            }]
        });
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: "sealedsecrets",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(json!({ "items": [ss] }).to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "applications.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(apps.to_string()),
            );
        let rows = list_with(&kube, &CancellationToken::new()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].keys, vec!["API_KEY", "WEBHOOK"]);
        assert_eq!(
            rows[0].consumer_apps.as_deref(),
            Some(&["checkout".to_string()][..])
        );
        let rendered = serde_json::to_string(&rows).unwrap();
        assert!(!rendered.contains("AgB_SECRET_CIPHER"));
    }

    #[test]
    fn seal_prepare_never_emits_plaintext_and_requires_namespace_opt_in() {
        let kube = FakeKube::new().on_get(
            &KubeGet {
                resource: "namespace",
                name: Some("missing-ns"),
                scope: KubeScope::Default,
            },
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): namespaces \"missing-ns\" not found".into(),
            },
        );
        let (_dir, target) = test_target("prod");
        let sentinel = "SUPER_SECRET_SENTINEL_XYZ_987";

        let refused = seal_prepare_with(
            &kube,
            target.clone(),
            SecretSealRequest {
                namespace: "missing-ns".into(),
                name: "app-env".into(),
                entries: vec![SecretSealEntryInput {
                    key: "TOKEN".into(),
                    value: SecretString::new(sentinel),
                }],
                create_namespace: false,
                secret_type: "Opaque".into(),
                sealed_by: "owner".into(),
                stdout_only: false,
            },
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            refused,
            SecretSealPrepared::Refused {
                why: NoSecretSeal::NamespaceMissing { .. }
            }
        ));

        let ready = seal_prepare_with(
            &kube,
            target,
            SecretSealRequest {
                namespace: "missing-ns".into(),
                name: "app-env".into(),
                entries: vec![SecretSealEntryInput {
                    key: "TOKEN".into(),
                    value: SecretString::new(sentinel),
                }],
                create_namespace: true,
                secret_type: "Opaque".into(),
                sealed_by: "owner".into(),
                stdout_only: false,
            },
            &CancellationToken::new(),
        )
        .unwrap();
        let SecretSealPrepared::Ready { plan, .. } = ready else {
            panic!("expected ready seal plan with create_namespace=true");
        };
        let view_json = serde_json::to_string(&(&plan.title, &plan.changes)).unwrap();
        assert!(!view_json.contains(sentinel));
        assert!(view_json.contains("TOKEN"));

        // Verify cert extraction + sealing succeeds cleanly against the RSA-2048 X.509 cert.
        let pub_key = public_key_from_cert_pem(TEST_CERT_PEM).unwrap();
        let mut plain = BTreeMap::new();
        plain.insert("TOKEN".to_string(), sentinel.as_bytes().to_vec());
        let cr = build_sealed_secret(&pub_key, "missing-ns", "app-env", &plain, "Opaque").unwrap();
        let enc = cr["spec"]["encryptedData"]["TOKEN"].as_str().unwrap();
        assert!(!enc.is_empty() && !enc.contains(sentinel));
    }

    #[test]
    fn list_in_namespace_with_scopes_queries_to_namespace() {
        let ss = json!({
            "metadata": { "namespace": "shop", "name": "shop-env" },
            "spec": { "encryptedData": { "KEY": "AgB_1" } }
        });
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: "sealedsecrets",
                    name: None,
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(json!({ "items": [ss] }).to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "applications.apprafter.io",
                    name: None,
                    scope: KubeScope::Namespace("shop"),
                },
                FakeReply::Out(json!({ "items": [] }).to_string()),
            );
        let rows = list_in_namespace_with(&kube, "shop", &CancellationToken::new()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].namespace, "shop");
        assert_eq!(rows[0].name, "shop-env");
    }

    #[test]
    fn seal_prepare_stdout_only_skips_namespace_check_and_renders_typed_yaml() {
        // Empty FakeKube proves namespace check is never issued when stdout_only=true.
        let kube = FakeKube::new();
        let (_dir, target) = test_target("prod");
        let sentinel = "TLS_PRIVATE_KEY_SENTINEL";
        let prepared = seal_prepare_with(
            &kube,
            target,
            SecretSealRequest {
                namespace: "missing-ns".into(),
                name: "origin-cert".into(),
                entries: vec![SecretSealEntryInput {
                    key: "tls.key".into(),
                    value: SecretString::new(sentinel),
                }],
                create_namespace: false,
                secret_type: "kubernetes.io/tls".into(),
                sealed_by: "owner".into(),
                stdout_only: true,
            },
            &CancellationToken::new(),
        )
        .unwrap();
        let SecretSealPrepared::Ready { plan, .. } = prepared else {
            panic!("expected ready stdout plan");
        };
        assert_eq!(plan.class, PlanClass::Bounded);
        assert!(plan.payload.stdout_only);
        assert_eq!(plan.payload.secret_type, "kubernetes.io/tls");
        assert!(!serde_json::to_string(&plan.changes)
            .unwrap()
            .contains(sentinel));

        let cr = render_sealed_secret_cr(
            TEST_CERT_PEM,
            &plan.payload.namespace,
            &plan.payload.name,
            &plan.payload.entries,
            &plan.payload.secret_type,
            &plan.payload.sealed_by,
        )
        .unwrap()
        .expect("valid test cert pem");
        let yaml = serde_saphyr::to_string(&cr).unwrap();
        assert!(yaml.contains("kind: SealedSecret"));
        assert!(yaml.contains("kubernetes.io/tls"));
        assert!(!yaml.contains(sentinel));
    }
}
