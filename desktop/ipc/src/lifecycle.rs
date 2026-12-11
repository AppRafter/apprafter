// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Cluster & node lifecycle IPC contracts (D.12 / WI-440).

use apprafter_core::lifecycle::{
    NoApply, NoDestroy, NoImport, NoNodePrep, NoUp, SecretFetchSource,
};
use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetAccessForm {
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleUpForm {
    pub target: String,
    pub server_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LifecycleUpPrepared {
    Ready {
        target: String,
        cluster_name: String,
        region: String,
        server_type: Option<String>,
        tier: u8,
        already_provisioned: bool,
        plan: PlanView,
    },
    Refused {
        why: NoUp,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleApplyForm {
    pub target: String,
    pub server_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LifecycleApplyPrepared {
    Ready {
        target: String,
        cluster_name: String,
        region: String,
        server_type: Option<String>,
        cloudflare_origin: bool,
        already_provisioned: bool,
        plan: PlanView,
    },
    Refused {
        why: NoApply,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleDestroyForm {
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LifecycleDestroyPrepared {
    Ready {
        target: String,
        cluster_name: String,
        resource_count: usize,
        clears_local_state: bool,
        plan: PlanView,
    },
    NothingToDestroy {
        target: String,
    },
    Refused {
        why: NoDestroy,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleImportForm {
    pub target: String,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[allow(clippy::large_enum_variant)]
pub enum LifecycleImportPrepared {
    Ready {
        target: String,
        cluster_name: String,
        server_id: u64,
        server_name: String,
        server_type: Option<String>,
        network_id: Option<u64>,
        firewall_id: Option<u64>,
        ssh_key_count: usize,
        floating_ip_count: usize,
        replacing_existing: bool,
        unreadable_state: bool,
        plan: PlanView,
    },
    NothingFound {
        cluster_name: String,
    },
    Refused {
        why: NoImport,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleBootstrapForm {
    pub target: String,
    pub skip_cilium: Option<bool>,
    pub cilium_ipv4_only: Option<bool>,
    pub platform_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LifecycleBootstrapPrepared {
    Ready {
        target: String,
        tier: u8,
        plan: PlanView,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleKubeconfigForm {
    pub target: String,
    pub refresh: bool,
    pub replace_lost_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LifecycleKubeconfigOutcome {
    Copied {
        source: SecretFetchSource,
        clear_after_secs: u64,
        server_host: String,
        created_new_key: bool,
    },
    LostAgeKey {
        key_path: String,
        affected_targets: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleArgocdCredsForm {
    pub target: String,
    pub refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LifecycleArgocdCredsOutcome {
    Copied {
        source: SecretFetchSource,
        clear_after_secs: u64,
        username: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleOpenArgocdForm {
    pub target: String,
    pub all_projects: bool,
    #[serde(default)]
    pub project: Option<String>,
    pub local_port: Option<u16>,
    pub open_browser: bool,
    pub copy_credentials: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodePrepForm {
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NodePrepPrepared {
    Ready {
        target: String,
        host: String,
        plan: PlanView,
    },
    Refused {
        why: NoNodePrep,
    },
}
