// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Platform control-plane IPC wire contracts (D.10 / WI-1203):
//! `platform upgrade` (with upstream recheck), `platform freeze`, `platform unfreeze`,
//! `platform rescue`, `platform autoscale set`, and `platform env set`.

use apprafter_core::platform::AutoscaleMode;
use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformRecheckArgs {
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformUpgradeForm {
    pub target: String,
    pub to: Option<String>,
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformUpgradePrepared {
    Ready {
        to: Option<String>,
        cached: bool,
        current_version: Option<String>,
        current_pin: Option<String>,
        plan: PlanView,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformFreezeForm {
    pub target: String,
    pub component: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformFreezePrepared {
    Ready {
        component: String,
        version: String,
        resolved_from_cluster: bool,
        plan: PlanView,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
    VersionUnknown {
        component: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformUnfreezeForm {
    pub target: String,
    pub component: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformUnfreezePrepared {
    Ready {
        component: String,
        previous_pin: Option<String>,
        plan: PlanView,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformRescueForm {
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformRescuePrepared {
    Ready {
        target: String,
        tier: u8,
        plan: PlanView,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformAutoscaleSetForm {
    pub target: String,
    pub mode: AutoscaleMode,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformAutoscaleSetPrepared {
    Ready {
        mode: AutoscaleMode,
        current_mode: Option<String>,
        plan: PlanView,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlatformEnvSetForm {
    pub target: String,
    pub env: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformEnvSetPrepared {
    Ready {
        env: String,
        current_env: Option<String>,
        plan: PlanView,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
}
