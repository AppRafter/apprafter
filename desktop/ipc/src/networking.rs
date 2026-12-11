// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Networking IPC wire contracts (D.9 / WI-1200): `target ip`, `target domain {list,add,remove}`,
//! `target cert import`, `target firewall cloudflare-origin`, and `platform egress {show,set}`.
//!
//! PEM bodies (`certPem` / `keyPem`) are intentionally omitted from [`CertImportForm`] and
//! [`CertImportPrepared`] so private key material never sits inside form structs or `PlanView`
//! echoes; they cross `op_start_cert_import_prepare` as dedicated top-level arguments and are
//! zeroized natively.

use apprafter_core::networking::{
    EgressProfile, NoCertImport, NoDomainAdd, NoDomainRemove, NoFirewallToggle,
};
use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DomainAddForm {
    pub target: String,
    pub domain: String,
    pub cert: String,
    #[serde(default)]
    pub added_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DomainAddPrepared {
    Ready {
        domain: String,
        cert: String,
        plan: PlanView,
    },
    Refused {
        why: NoDomainAdd,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DomainRemoveForm {
    pub target: String,
    pub domain: String,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DomainRemovePrepared {
    Ready {
        dependent_apps: Vec<String>,
        plan: PlanView,
    },
    Refused {
        why: NoDomainRemove,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CertImportForm {
    pub target: String,
    pub name: String,
    pub namespace: String,
    pub replace: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum CertImportPrepared {
    Ready {
        sans: Vec<String>,
        not_after: String,
        expiry_warning: Option<String>,
        plan: PlanView,
    },
    Refused {
        why: NoCertImport,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirewallToggleForm {
    pub target: String,
    pub enable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum FirewallTogglePrepared {
    Ready {
        enable: bool,
        cluster_name: String,
        plan: PlanView,
    },
    Refused {
        why: NoFirewallToggle,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EgressSetForm {
    pub target: String,
    pub profile: EgressProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum EgressSetPrepared {
    Ready {
        profile: EgressProfile,
        git_managed: bool,
        plan: PlanView,
    },
    PlatformStackMissing,
}

#[cfg(test)]
mod tests {
    use super::{
        CertImportForm, DomainAddForm, DomainRemoveForm, EgressSetForm, FirewallToggleForm,
    };
    use apprafter_core::networking::EgressProfile;
    use serde_json::json;

    #[test]
    fn forms_round_trip_and_refuse_unknown_fields() {
        let add: DomainAddForm = serde_json::from_value(json!({
            "target": "prod",
            "domain": "apps.example.com",
            "cert": "wildcard-tls"
        }))
        .unwrap();
        assert_eq!(add.domain, "apps.example.com");
        assert_eq!(add.added_by, None);
        let add_with_actor: DomainAddForm = serde_json::from_value(json!({
            "target": "prod",
            "domain": "apps.example.com",
            "cert": "wildcard-tls",
            "addedBy": "ci-bot"
        }))
        .unwrap();
        assert_eq!(add_with_actor.added_by.as_deref(), Some("ci-bot"));
        assert!(serde_json::from_value::<DomainAddForm>(json!({
            "target": "prod",
            "domain": "apps.example.com",
            "cert": "wildcard-tls",
            "unknownField": "spoof"
        }))
        .is_err());

        let rm: DomainRemoveForm = serde_json::from_value(json!({
            "target": "prod",
            "domain": "apps.example.com",
            "force": false
        }))
        .unwrap();
        assert!(!rm.force);
        assert!(serde_json::from_value::<DomainRemoveForm>(json!({
            "target": "prod",
            "domain": "apps.example.com",
            "force": false,
            "extra": 1
        }))
        .is_err());

        let cert: CertImportForm = serde_json::from_value(json!({
            "target": "prod",
            "name": "wildcard-tls",
            "namespace": "apprafter-system",
            "replace": true
        }))
        .unwrap();
        assert!(cert.replace);
        assert!(serde_json::from_value::<CertImportForm>(json!({
            "target": "prod",
            "name": "wildcard-tls",
            "namespace": "apprafter-system",
            "replace": true,
            "keyPem": "inline"
        }))
        .is_err());

        let fw: FirewallToggleForm = serde_json::from_value(json!({
            "target": "prod",
            "enable": true
        }))
        .unwrap();
        assert!(fw.enable);
        assert!(serde_json::from_value::<FirewallToggleForm>(json!({
            "target": "prod",
            "enable": true,
            "ips": []
        }))
        .is_err());

        let egress: EgressSetForm = serde_json::from_value(json!({
            "target": "prod",
            "profile": "strict"
        }))
        .unwrap();
        assert_eq!(egress.profile, EgressProfile::Strict);
        assert!(serde_json::from_value::<EgressSetForm>(json!({
            "target": "prod",
            "profile": "strict",
            "extra": true
        }))
        .is_err());
    }
}
