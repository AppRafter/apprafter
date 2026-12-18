// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `target domain {list,add,remove}` + imported cert inventory and PlatformStack firewall posture (D.9).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use cli_providers::cert::{expiry_status, inspect_tls_crt_base64, ExpiryStatus};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::CoreResult;
use crate::kube::data::KubeDataApplied;
use crate::kube::{Kube, KubeErrorKind, KubeGet, KubeScope};
use crate::networking::{valid_dns_label, PLATFORMSTACK_NAME, PLATFORMSTACK_NAMESPACE};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CertExpiryKind {
    Ok,
    NearExpiry,
    Expired,
    NotYetValid,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DomainRow {
    pub domain: String,
    pub cert_ref: String,
    pub cert_missing: bool,
    pub apps: Option<Vec<String>>,
    pub added_at: Option<String>,
    pub added_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ImportedCertRow {
    pub name: String,
    pub namespace: String,
    pub sans: Vec<String>,
    pub issuer: Option<String>,
    pub not_before: Option<String>,
    pub not_after: Option<String>,
    pub expiry: CertExpiryKind,
    pub days_remaining: Option<i64>,
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FirewallPosture {
    pub local_enabled: bool,
    pub cluster_recorded: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NetworkingDomainsReport {
    pub platform_stack_missing: bool,
    pub domains: Vec<DomainRow>,
    pub certs: Vec<ImportedCertRow>,
    pub missing_certs: Vec<String>,
    pub firewall: FirewallPosture,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainAddRequest {
    pub domain: String,
    pub cert: String,
    pub added_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoDomainAdd {
    InvalidDomain { domain: String, message: String },
    InvalidCertName { cert: String, message: String },
    PlatformStackMissing,
    CertNotImported { cert: String },
    AlreadyRegistered { domain: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainAddPayload {
    pub target: TargetRef,
    pub domain: String,
    pub cert: String,
    pub added_by: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DomainAddPrepared {
    Ready {
        domain: String,
        cert: String,
        plan: Box<Plan<DomainAddPayload>>,
    },
    Refused {
        why: NoDomainAdd,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DomainAddExecuted {
    Added { domain: String, cert: String },
    PlatformStackMissing,
    CertNotImported { cert: String },
    AlreadyRegistered { domain: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoDomainRemove {
    PlatformStackMissing,
    NotRegistered { domain: String },
    InUse { domain: String, apps: Vec<String> },
    AppsCheckUnavailable { domain: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainRemovePayload {
    pub target: TargetRef,
    pub domain: String,
    pub dependent_apps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DomainRemovePrepared {
    Ready {
        dependent_apps: Vec<String>,
        plan: Box<Plan<DomainRemovePayload>>,
    },
    Refused {
        why: NoDomainRemove,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DomainRemoveExecuted {
    Removed { domain: String, cert_kept: bool },
    NotRegistered { domain: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

/// Validate an apex domain: lower-case RFC-1123 hostname, no `*.` prefix.
pub fn validate_apex_domain(domain: &str) -> Result<(), String> {
    let bad = |msg: &str| Err(format!("invalid domain '{domain}': {msg}"));
    if domain.is_empty() {
        return bad("must not be empty");
    }
    if domain.starts_with("*.") {
        return bad("apex only — drop the '*.' (the wildcard listener is generated from the apex)");
    }
    if domain.starts_with('.') || domain.ends_with('.') {
        return bad("no leading or trailing dot");
    }
    if domain.len() > 253 {
        return bad("too long (max 253 chars)");
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return bad("must be a registrable domain (at least two labels)");
    }
    for label in &labels {
        if !valid_dns_label(label) {
            return bad("labels are 1-63 lower-case [a-z0-9-], no leading/trailing dash");
        }
    }
    Ok(())
}

pub fn hostname_matches_domain(hostname: &str, domain: &str) -> bool {
    if hostname == domain {
        return true;
    }
    match hostname.strip_suffix(domain) {
        Some(prefix) => match prefix.strip_suffix('.') {
            Some(label) => !label.is_empty() && !label.contains('.'),
            None => false,
        },
        None => false,
    }
}

fn collect_hostnames(node: Option<&Value>, out: &mut Vec<String>) {
    match node {
        Some(Value::String(s)) => out.push(s.clone()),
        Some(Value::Array(arr)) => {
            for v in arr {
                if let Some(s) = v.as_str() {
                    out.push(s.to_string());
                }
            }
        }
        _ => {}
    }
}

/// Sorted, deduplicated Application names whose base/per-env `expose.hostname` routes under `domain`.
pub fn apps_using_domain(apps_json: &Value, domain: &str) -> Vec<String> {
    let mut names = BTreeSet::new();
    let items = apps_json
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for app in items {
        let Some(app_name) = app
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut hostnames = Vec::new();
        collect_hostnames(app.pointer("/spec/base/expose/hostname"), &mut hostnames);
        if let Some(envs) = app.pointer("/spec/environments").and_then(Value::as_object) {
            for env in envs.values() {
                collect_hostnames(env.pointer("/expose/hostname"), &mut hostnames);
            }
        }
        if hostnames.iter().any(|h| hostname_matches_domain(h, domain)) {
            names.insert(app_name.to_string());
        }
    }
    names.into_iter().collect()
}

fn read_platformstack(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
    kube.get(
        &KubeGet {
            resource: "platformstack",
            name: Some(PLATFORMSTACK_NAME),
            scope: KubeScope::Namespace(PLATFORMSTACK_NAMESPACE),
        },
        cancel,
    )
}

fn read_allowed_domains(stack: &Value) -> Vec<Value> {
    stack
        .pointer("/spec/values/gateway/allowedDomains")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn allowed_domains_patch(domains: &[Value]) -> Value {
    json!({ "spec": { "values": { "gateway": { "allowedDomains": domains } } } })
}

pub(crate) fn cert_is_imported(object: Option<&Value>) -> bool {
    object
        .and_then(|s| s.pointer("/metadata/labels/apprafter.io~1cert-mode"))
        .and_then(Value::as_str)
        == Some("imported")
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_rfc3339(raw: Option<&str>) -> Option<DateTime<Utc>> {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

fn classify_expiry(
    not_before: Option<DateTime<Utc>>,
    not_after: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> (CertExpiryKind, Option<i64>) {
    let Some(na) = not_after else {
        return (CertExpiryKind::Unknown, None);
    };
    let nb = not_before.unwrap_or(DateTime::<Utc>::MIN_UTC);
    let days = (na - now).num_days();
    let kind = match expiry_status(nb, na, now) {
        ExpiryStatus::Expired => CertExpiryKind::Expired,
        ExpiryStatus::NotYetValid => CertExpiryKind::NotYetValid,
        ExpiryStatus::NearExpiry { .. } => CertExpiryKind::NearExpiry,
        ExpiryStatus::Ok => CertExpiryKind::Ok,
    };
    (kind, Some(days))
}

fn build_imported_cert_row(
    item: &Value,
    bound_domains: &[String],
    now: DateTime<Utc>,
) -> Option<ImportedCertRow> {
    if !cert_is_imported(Some(item)) {
        return None;
    }
    let name = item
        .pointer("/metadata/name")
        .and_then(Value::as_str)?
        .to_string();
    let namespace = item
        .pointer("/metadata/namespace")
        .and_then(Value::as_str)
        .unwrap_or(PLATFORMSTACK_NAMESPACE)
        .to_string();
    let ann_sans = item
        .pointer("/metadata/annotations/apprafter.io~1cert-sans")
        .and_then(Value::as_str)
        .map(split_csv);
    let ann_nb = item
        .pointer("/metadata/annotations/apprafter.io~1cert-not-before")
        .and_then(Value::as_str)
        .map(str::to_string);
    let ann_na = item
        .pointer("/metadata/annotations/apprafter.io~1cert-not-after")
        .and_then(Value::as_str)
        .map(str::to_string);
    let tls_crt = item.pointer("/data/tls.crt").and_then(Value::as_str);
    let parsed = tls_crt.and_then(inspect_tls_crt_base64);

    let sans = match ann_sans {
        Some(v) if !v.is_empty() => v,
        _ => parsed.as_ref().map(|p| p.sans.clone()).unwrap_or_default(),
    };
    let issuer = parsed.as_ref().and_then(|p| p.issuer.clone());
    let nb_dt =
        parse_rfc3339(ann_nb.as_deref()).or_else(|| parsed.as_ref().and_then(|p| p.not_before));
    let na_dt =
        parse_rfc3339(ann_na.as_deref()).or_else(|| parsed.as_ref().and_then(|p| p.not_after));
    let not_before = ann_nb.or_else(|| nb_dt.map(|d| d.to_rfc3339()));
    let not_after = ann_na.or_else(|| na_dt.map(|d| d.to_rfc3339()));
    let (expiry, days_remaining) = classify_expiry(nb_dt, na_dt, now);

    Some(ImportedCertRow {
        name,
        namespace,
        sans,
        issuer,
        not_before,
        not_after,
        expiry,
        days_remaining,
        domains: bound_domains.to_vec(),
    })
}

pub fn list_with(
    kube: &dyn Kube,
    local_cloudflare_origin: bool,
    now: DateTime<Utc>,
    cancel: &CancellationToken,
) -> CoreResult<NetworkingDomainsReport> {
    let Some(stack) = read_platformstack(kube, cancel)? else {
        return Ok(NetworkingDomainsReport {
            platform_stack_missing: true,
            domains: Vec::new(),
            certs: Vec::new(),
            missing_certs: Vec::new(),
            firewall: FirewallPosture {
                local_enabled: local_cloudflare_origin,
                cluster_recorded: None,
            },
        });
    };

    let cluster_recorded = stack
        .pointer("/spec/firewall/cloudflareOrigin")
        .and_then(Value::as_bool);
    let raw_domains = read_allowed_domains(&stack);

    let apps_json = kube
        .get(
            &KubeGet {
                resource: "applications.apprafter.io",
                name: None,
                scope: KubeScope::AllNamespaces,
            },
            cancel,
        )
        .ok()
        .flatten();

    let system_secrets = kube
        .get(
            &KubeGet {
                resource: "secret",
                name: None,
                scope: KubeScope::Namespace(PLATFORMSTACK_NAMESPACE),
            },
            cancel,
        )?
        .and_then(|v| v.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();

    let mut present_secret_names = BTreeSet::new();
    for s in &system_secrets {
        if let Some(n) = s.pointer("/metadata/name").and_then(Value::as_str) {
            present_secret_names.insert(n.to_string());
        }
    }

    let mut domains = Vec::with_capacity(raw_domains.len());
    let mut missing_set = BTreeSet::new();
    let mut domains_by_cert: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();

    for entry in &raw_domains {
        let Some(domain) = entry
            .get("domain")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let cert_ref = entry
            .get("importedCertRef")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let cert_missing = !cert_ref.is_empty() && !present_secret_names.contains(&cert_ref);
        if cert_missing {
            missing_set.insert(cert_ref.clone());
        }
        if !cert_ref.is_empty() {
            domains_by_cert
                .entry(cert_ref.clone())
                .or_default()
                .push(domain.clone());
        }
        let apps = apps_json.as_ref().map(|v| apps_using_domain(v, &domain));
        let added_at = entry
            .get("addedAt")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let added_by = entry
            .get("addedBy")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        domains.push(DomainRow {
            domain,
            cert_ref,
            cert_missing,
            apps,
            added_at,
            added_by,
        });
    }
    domains.sort_by(|a, b| a.domain.cmp(&b.domain));

    let mut certs: Vec<ImportedCertRow> = system_secrets
        .iter()
        .filter_map(|s| {
            let name = s.pointer("/metadata/name").and_then(Value::as_str)?;
            let mut bound = domains_by_cert.get(name).cloned().unwrap_or_default();
            bound.sort();
            bound.dedup();
            build_imported_cert_row(s, &bound, now)
        })
        .collect();
    certs.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(NetworkingDomainsReport {
        platform_stack_missing: false,
        domains,
        certs,
        missing_certs: missing_set.into_iter().collect(),
        firewall: FirewallPosture {
            local_enabled: local_cloudflare_origin,
            cluster_recorded,
        },
    })
}

pub fn add_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    req: &DomainAddRequest,
    cancel: &CancellationToken,
) -> CoreResult<DomainAddPrepared> {
    cancel.check()?;
    let domain = req.domain.trim().to_string();
    let cert = req.cert.trim().to_string();
    if let Err(message) = validate_apex_domain(&domain) {
        return Ok(DomainAddPrepared::Refused {
            why: NoDomainAdd::InvalidDomain { domain, message },
        });
    }
    if let Err(message) = crate::networking::validate_dns_label(&cert, "Certificate name") {
        return Ok(DomainAddPrepared::Refused {
            why: NoDomainAdd::InvalidCertName { cert, message },
        });
    }
    let cert_obj = kube.get(
        &KubeGet {
            resource: "secret",
            name: Some(&cert),
            scope: KubeScope::Namespace(PLATFORMSTACK_NAMESPACE),
        },
        cancel,
    )?;
    if !cert_is_imported(cert_obj.as_ref()) {
        return Ok(DomainAddPrepared::Refused {
            why: NoDomainAdd::CertNotImported { cert },
        });
    }
    let Some(stack) = read_platformstack(kube, cancel)? else {
        return Ok(DomainAddPrepared::Refused {
            why: NoDomainAdd::PlatformStackMissing,
        });
    };
    let current = read_allowed_domains(&stack);
    if current
        .iter()
        .any(|e| e.get("domain").and_then(Value::as_str) == Some(domain.as_str()))
    {
        return Ok(DomainAddPrepared::Refused {
            why: NoDomainAdd::AlreadyRegistered { domain },
        });
    }

    let added_by = req
        .added_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("desktop")
        .to_string();
    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("Add domain · {domain}"),
        changes: vec![PlannedChange {
            kind: "PlatformStack".to_string(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Update,
            detail: Some(format!(
                "Registers apex + *.{domain} in gateway.allowedDomains using imported cert '{cert}'"
            )),
        }],
        payload: DomainAddPayload {
            target,
            domain: domain.clone(),
            cert: cert.clone(),
            added_by,
        },
    });
    Ok(DomainAddPrepared::Ready { domain, cert, plan })
}

pub fn add_execute_with(
    access: &ClusterAccess,
    plan: Plan<DomainAddPayload>,
    cancel: &CancellationToken,
) -> CoreResult<DomainAddExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(DomainAddExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let cert_obj = access.kube().get(
        &KubeGet {
            resource: "secret",
            name: Some(&payload.cert),
            scope: KubeScope::Namespace(PLATFORMSTACK_NAMESPACE),
        },
        cancel,
    )?;
    if !cert_is_imported(cert_obj.as_ref()) {
        return Ok(DomainAddExecuted::CertNotImported { cert: payload.cert });
    }
    let Some(stack) = read_platformstack(access.kube(), cancel)? else {
        return Ok(DomainAddExecuted::PlatformStackMissing);
    };
    let mut domains = read_allowed_domains(&stack);
    if domains
        .iter()
        .any(|e| e.get("domain").and_then(Value::as_str) == Some(payload.domain.as_str()))
    {
        return Ok(DomainAddExecuted::AlreadyRegistered {
            domain: payload.domain,
        });
    }
    domains.push(json!({
        "domain": payload.domain,
        "certMode": "imported",
        "importedCertRef": payload.cert,
        "addedAt": Utc::now().to_rfc3339(),
        "addedBy": payload.added_by,
    }));
    let writes = access
        .kube()
        .networking_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeNetworkingWrite");
    match writes.merge_patch_platformstack(&allowed_domains_patch(&domains), cancel)? {
        KubeDataApplied::Applied => Ok(DomainAddExecuted::Added {
            domain: payload.domain,
            cert: payload.cert,
        }),
        KubeDataApplied::Refused { kind } => Ok(DomainAddExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(DomainAddExecuted::Unknown),
    }
}

pub fn remove_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    domain: &str,
    force: bool,
    cancel: &CancellationToken,
) -> CoreResult<DomainRemovePrepared> {
    cancel.check()?;
    let domain = domain.trim().to_string();
    let Some(stack) = read_platformstack(kube, cancel)? else {
        return Ok(DomainRemovePrepared::Refused {
            why: NoDomainRemove::PlatformStackMissing,
        });
    };
    let current = read_allowed_domains(&stack);
    if !current
        .iter()
        .any(|e| e.get("domain").and_then(Value::as_str) == Some(domain.as_str()))
    {
        return Ok(DomainRemovePrepared::Refused {
            why: NoDomainRemove::NotRegistered { domain },
        });
    }
    let apps = kube
        .get(
            &KubeGet {
                resource: "applications.apprafter.io",
                name: None,
                scope: KubeScope::AllNamespaces,
            },
            cancel,
        )?
        .map(|v| apps_using_domain(&v, &domain));
    let dependent_apps = match apps {
        Some(list) => list,
        None if force => Vec::new(),
        None => {
            return Ok(DomainRemovePrepared::Refused {
                why: NoDomainRemove::AppsCheckUnavailable { domain },
            });
        }
    };
    if !dependent_apps.is_empty() && !force {
        return Ok(DomainRemovePrepared::Refused {
            why: NoDomainRemove::InUse {
                domain,
                apps: dependent_apps,
            },
        });
    }
    let detail = if dependent_apps.is_empty() {
        format!("Removes '{domain}' from gateway.allowedDomains; the imported certificate Secret is kept.")
    } else {
        format!(
            "Removes '{domain}' while applications ({}) still expose hostnames on it (those routes will stop serving); certificate Secret is kept.",
            dependent_apps.join(", ")
        )
    };
    let plan = Box::new(Plan {
        class: PlanClass::Destructive,
        title: format!("Remove domain · {domain}"),
        changes: vec![PlannedChange {
            kind: "PlatformStack".to_string(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Delete,
            detail: Some(detail),
        }],
        payload: DomainRemovePayload {
            target,
            domain,
            dependent_apps: dependent_apps.clone(),
        },
    });
    Ok(DomainRemovePrepared::Ready {
        dependent_apps,
        plan,
    })
}

pub fn remove_execute_with(
    access: &ClusterAccess,
    plan: Plan<DomainRemovePayload>,
    cancel: &CancellationToken,
) -> CoreResult<DomainRemoveExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(DomainRemoveExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let Some(stack) = read_platformstack(access.kube(), cancel)? else {
        return Ok(DomainRemoveExecuted::NotRegistered {
            domain: payload.domain,
        });
    };
    let current = read_allowed_domains(&stack);
    let mut removed = false;
    let remaining: Vec<Value> = current
        .into_iter()
        .filter(|e| {
            let keep = e.get("domain").and_then(Value::as_str) != Some(payload.domain.as_str());
            if !keep {
                removed = true;
            }
            keep
        })
        .collect();
    if !removed {
        return Ok(DomainRemoveExecuted::NotRegistered {
            domain: payload.domain,
        });
    }
    let writes = access
        .kube()
        .networking_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeNetworkingWrite");
    match writes.merge_patch_platformstack(&allowed_domains_patch(&remaining), cancel)? {
        KubeDataApplied::Applied => Ok(DomainRemoveExecuted::Removed {
            domain: payload.domain,
            cert_kept: true,
        }),
        KubeDataApplied::Refused { kind } => Ok(DomainRemoveExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(DomainRemoveExecuted::Unknown),
    }
}

impl ClusterAccess {
    pub fn network_domains_list(
        &self,
        local_cloudflare_origin: bool,
        cancel: &CancellationToken,
    ) -> CoreResult<NetworkingDomainsReport> {
        list_with(self.kube(), local_cloudflare_origin, Utc::now(), cancel)
    }

    pub fn network_domain_add_prepare(
        &self,
        req: &DomainAddRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<DomainAddPrepared> {
        add_prepare_with(self.kube(), self.target().clone(), req, cancel)
    }

    pub fn network_domain_add_execute(
        &self,
        plan: Plan<DomainAddPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<DomainAddExecuted> {
        add_execute_with(self, plan, cancel)
    }

    pub fn network_domain_remove_prepare(
        &self,
        domain: &str,
        force: bool,
        cancel: &CancellationToken,
    ) -> CoreResult<DomainRemovePrepared> {
        remove_prepare_with(self.kube(), self.target().clone(), domain, force, cancel)
    }

    pub fn network_domain_remove_execute(
        &self,
        plan: Plan<DomainRemovePayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<DomainRemoveExecuted> {
        remove_execute_with(self, plan, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::test_target;
    use crate::kube::{FakeKube, FakeReply};

    fn stack_with(domains: Value, cf_origin: Option<bool>) -> Value {
        let mut s = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "PlatformStack",
            "metadata": { "name": "default", "namespace": "apprafter-system" },
            "spec": { "values": { "gateway": { "allowedDomains": domains } } }
        });
        if let Some(cf) = cf_origin {
            s["spec"]["firewall"] = json!({ "cloudflareOrigin": cf });
        }
        s
    }

    #[test]
    fn apex_and_hostname_matching_keep_cli_rules() {
        assert!(validate_apex_domain("acme.dev").is_ok());
        assert!(validate_apex_domain("sub.acme.dev").is_ok());
        assert!(validate_apex_domain("*.acme.dev").is_err());
        assert!(validate_apex_domain("localhost").is_err());

        assert!(hostname_matches_domain("acme.dev", "acme.dev"));
        assert!(hostname_matches_domain("api.acme.dev", "acme.dev"));
        assert!(!hostname_matches_domain("a.b.acme.dev", "acme.dev"));
        assert!(!hostname_matches_domain("notacme.dev", "acme.dev"));
    }

    #[test]
    fn list_with_flags_missing_certs_and_reads_imported_secrets_without_keys() {
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: "platformstack",
                    name: Some("default"),
                    scope: KubeScope::Namespace("apprafter-system"),
                },
                FakeReply::Out(
                    stack_with(
                        json!([
                            { "domain": "acme.dev", "certMode": "imported", "importedCertRef": "cf-acme", "addedAt": "2026-06-01T00:00:00Z", "addedBy": "rem" },
                            { "domain": "ghost.dev", "certMode": "imported", "importedCertRef": "gone-cert" }
                        ]),
                        Some(true),
                    )
                    .to_string(),
                ),
            )
            .on_get(
                &KubeGet {
                    resource: "applications.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(
                    json!({
                        "items": [{
                            "metadata": { "name": "api", "namespace": "shop" },
                            "spec": { "base": { "expose": { "hostname": "api.acme.dev" } } }
                        }]
                    })
                    .to_string(),
                ),
            )
            .on_get(
                &KubeGet {
                    resource: "secret",
                    name: None,
                    scope: KubeScope::Namespace("apprafter-system"),
                },
                FakeReply::Out(
                    json!({
                        "items": [
                            {
                                "metadata": {
                                    "name": "cf-acme",
                                    "namespace": "apprafter-system",
                                    "labels": { "apprafter.io/cert-mode": "imported" },
                                    "annotations": {
                                        "apprafter.io/cert-sans": "acme.dev, *.acme.dev",
                                        "apprafter.io/cert-not-after": "2040-01-01T00:00:00Z"
                                    }
                                }
                            },
                            {
                                "metadata": { "name": "unrelated-secret", "namespace": "apprafter-system" }
                            }
                        ]
                    })
                    .to_string(),
                ),
            );

        let now = DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let report = list_with(&kube, true, now, &CancellationToken::new()).unwrap();
        assert!(!report.platform_stack_missing);
        assert_eq!(report.missing_certs, vec!["gone-cert"]);
        assert_eq!(report.domains.len(), 2);
        assert_eq!(report.domains[0].apps.as_ref().unwrap(), &vec!["api"]);
        assert!(report.domains[1].cert_missing);
        assert_eq!(report.certs.len(), 1);
        assert_eq!(report.certs[0].name, "cf-acme");
        assert_eq!(report.certs[0].domains, vec!["acme.dev"]);
        assert!(report.firewall.local_enabled);
        assert_eq!(report.firewall.cluster_recorded, Some(true));
    }

    #[test]
    fn add_and_remove_prepare_enforce_imported_cert_and_dependent_app_gate() {
        let (_dir, target) = test_target("prod");
        let kube = FakeKube::new()
            .on_get(
                &KubeGet {
                    resource: "secret",
                    name: Some("plain-sec"),
                    scope: KubeScope::Namespace("apprafter-system"),
                },
                FakeReply::Out(json!({ "metadata": { "name": "plain-sec" } }).to_string()),
            )
            .on_get(
                &KubeGet {
                    resource: "platformstack",
                    name: Some("default"),
                    scope: KubeScope::Namespace("apprafter-system"),
                },
                FakeReply::Out(
                    stack_with(
                        json!([{ "domain": "acme.dev", "certMode": "imported", "importedCertRef": "cf-acme" }]),
                        None,
                    )
                    .to_string(),
                ),
            )
            .on_get(
                &KubeGet {
                    resource: "applications.apprafter.io",
                    name: None,
                    scope: KubeScope::AllNamespaces,
                },
                FakeReply::Out(
                    json!({
                        "items": [{
                            "metadata": { "name": "shop-api", "namespace": "shop" },
                            "spec": { "base": { "expose": { "hostname": "api.acme.dev" } } }
                        }]
                    })
                    .to_string(),
                ),
            );

        let refused_cert = add_prepare_with(
            &kube,
            target.clone(),
            &DomainAddRequest {
                domain: "new.dev".into(),
                cert: "plain-sec".into(),
                added_by: None,
            },
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            refused_cert,
            DomainAddPrepared::Refused {
                why: NoDomainAdd::CertNotImported { .. }
            }
        ));

        let blocked_rem = remove_prepare_with(
            &kube,
            target.clone(),
            "acme.dev",
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            blocked_rem,
            DomainRemovePrepared::Refused {
                why: NoDomainRemove::InUse { ref apps, .. }
            } if apps == &vec!["shop-api".to_string()]
        ));

        let forced =
            remove_prepare_with(&kube, target, "acme.dev", true, &CancellationToken::new())
                .unwrap();
        assert!(matches!(forced, DomainRemovePrepared::Ready { .. }));
    }
}
