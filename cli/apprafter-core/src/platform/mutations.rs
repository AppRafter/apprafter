// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Platform control-plane mutations shared between CLI and AppRafter Desktop (D.10):
//!
//! * `platform autoscale set <full|up-only|off>`
//! * `platform env set <env>`
//! * `platform freeze <component> [--version <ver>]`
//! * `platform unfreeze <component>`
//! * `platform upgrade [--to <ver>] [--cached]` (with upstream recheck annotation & poll)

use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::KubeDataApplied;
use crate::kube::{Kube, KubeErrorKind, KubeGet, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::platform::{NAME as PLATFORMSTACK_NAME, NAMESPACE as PLATFORMSTACK_NAMESPACE, STACK};
use crate::report::{Event, Reporter};
use crate::target_ref::TargetRef;

pub const RECHECK_REQUESTED_ANNOTATION: &str = "apprafter.io/recheck-requested";
pub const RECHECK_TIMEOUT: Duration = Duration::from_secs(30);
pub const RECHECK_POLL_INTERVAL: Duration = Duration::from_secs(1);

const ARGOCD_NAMESPACE: &str = "argocd";
const ARGOCD_APPLICATION_RESOURCE: &str = "application.argoproj.io";
const SOFT_ENV_NOTE: &str =
    "Note: spec.defaultEnvironment sets the soft default preselect hint for `app add`; \
     changing it does not trigger a rollout of existing applications.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum AutoscaleMode {
    Full,
    UpOnly,
    Off,
}

impl AutoscaleMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::UpOnly => "up-only",
            Self::Off => "off",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "full" => Some(Self::Full),
            "up-only" => Some(Self::UpOnly),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RecheckOutcome {
    Completed,
    SkippedCached,
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformAutoscalePayload {
    pub target: TargetRef,
    pub mode: AutoscaleMode,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformAutoscalePrepared {
    Ready {
        mode: AutoscaleMode,
        current_mode: Option<String>,
        plan: Box<Plan<PlatformAutoscalePayload>>,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformAutoscaleExecuted {
    Applied { mode: AutoscaleMode },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformEnvPayload {
    pub target: TargetRef,
    pub env: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformEnvPrepared {
    Ready {
        env: String,
        current_env: Option<String>,
        plan: Box<Plan<PlatformEnvPayload>>,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformEnvExecuted {
    Applied { env: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformFreezePayload {
    pub target: TargetRef,
    pub component: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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
        plan: Box<Plan<PlatformFreezePayload>>,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
    VersionUnknown {
        component: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformFreezeExecuted {
    Applied { component: String, version: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformUnfreezePayload {
    pub target: TargetRef,
    pub component: String,
    pub preserve_other_overrides: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformUnfreezePrepared {
    Ready {
        component: String,
        previous_pin: Option<String>,
        plan: Box<Plan<PlatformUnfreezePayload>>,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformUnfreezeExecuted {
    Applied { component: String },
    Refused { kind: KubeErrorKind },
    Unknown,
    WrongTarget { expected: String, carried: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformUpgradePayload {
    pub target: TargetRef,
    pub to: Option<String>,
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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
        plan: Box<Plan<PlatformUpgradePayload>>,
    },
    InvalidInput {
        detail: String,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformRecheckExecuted {
    Completed,
    TimedOut,
    PlatformStackMissing,
    Refused { kind: KubeErrorKind },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PlatformUpgradeExecuted {
    Applied {
        to: Option<String>,
        recheck: RecheckOutcome,
    },
    Refused {
        kind: KubeErrorKind,
    },
    Unknown,
    WrongTarget {
        expected: String,
        carried: String,
    },
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn validate_non_empty(raw: &str, what: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{what} cannot be empty."));
    }
    Ok(trimmed.to_string())
}

fn merge_patch(
    kube: &dyn Kube,
    patch: &Value,
    cancel: &CancellationToken,
) -> CoreResult<KubeDataApplied> {
    let writer = kube.networking_writes().ok_or_else(|| CoreError::Kube {
        kind: crate::kube::KubeErrorKind::Other,
        detail: "cluster transport does not support PlatformStack patch writes".to_string(),
    })?;
    writer.merge_patch_platformstack(patch, cancel)
}

pub fn recheck_completed(last_checked: &str, requested_at: DateTime<Utc>) -> bool {
    let Ok(parsed) = DateTime::parse_from_rfc3339(last_checked.trim()) else {
        return false;
    };
    parsed.with_timezone(&Utc) > requested_at
}

pub fn autoscale_set_prepare(
    access: &ClusterAccess,
    mode: AutoscaleMode,
    cancel: &CancellationToken,
) -> CoreResult<PlatformAutoscalePrepared> {
    autoscale_set_prepare_with(access.kube(), access.target(), mode, cancel)
}

pub fn autoscale_set_prepare_with(
    kube: &dyn Kube,
    target: &TargetRef,
    mode: AutoscaleMode,
    cancel: &CancellationToken,
) -> CoreResult<PlatformAutoscalePrepared> {
    cancel.check()?;
    let Some(stack) = kube.get(&STACK, cancel)? else {
        return Ok(PlatformAutoscalePrepared::PlatformStackMissing);
    };
    let current_mode = non_empty_str(stack.pointer("/spec/resources/autoscale/mode"));
    let from = current_mode.as_deref().unwrap_or("<default>");
    let warning = if mode == AutoscaleMode::Off {
        " — autoscale is disabled; recreated pods without explicit resources revert to the 32Mi platform seed"
    } else {
        ""
    };
    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Set platform autoscale mode to {}", mode.as_str()),
        changes: vec![PlannedChange {
            kind: "PlatformStack".into(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Update,
            detail: Some(format!(
                "spec.resources.autoscale.mode: {from} -> {}{warning}",
                mode.as_str()
            )),
        }],
        payload: PlatformAutoscalePayload {
            target: target.clone(),
            mode,
        },
    };
    Ok(PlatformAutoscalePrepared::Ready {
        mode,
        current_mode,
        plan: Box::new(plan),
    })
}

pub fn autoscale_set_execute(
    access: &ClusterAccess,
    plan: Plan<PlatformAutoscalePayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformAutoscaleExecuted> {
    autoscale_set_execute_with(access.kube(), access.target(), plan, cancel)
}

pub fn autoscale_set_execute_with(
    kube: &dyn Kube,
    target: &TargetRef,
    plan: Plan<PlatformAutoscalePayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformAutoscaleExecuted> {
    if &plan.payload.target != target {
        return Ok(PlatformAutoscaleExecuted::WrongTarget {
            expected: target.name().to_string(),
            carried: plan.payload.target.name().to_string(),
        });
    }
    let patch = json!({
        "spec": {
            "resources": {
                "autoscale": {
                    "mode": plan.payload.mode.as_str()
                }
            }
        }
    });
    match merge_patch(kube, &patch, cancel)? {
        KubeDataApplied::Applied => Ok(PlatformAutoscaleExecuted::Applied {
            mode: plan.payload.mode,
        }),
        KubeDataApplied::Refused { kind } => Ok(PlatformAutoscaleExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(PlatformAutoscaleExecuted::Unknown),
    }
}

pub fn env_set_prepare(
    access: &ClusterAccess,
    env: &str,
    cancel: &CancellationToken,
) -> CoreResult<PlatformEnvPrepared> {
    env_set_prepare_with(access.kube(), access.target(), env, cancel)
}

pub fn env_set_prepare_with(
    kube: &dyn Kube,
    target: &TargetRef,
    env: &str,
    cancel: &CancellationToken,
) -> CoreResult<PlatformEnvPrepared> {
    cancel.check()?;
    let env = match validate_non_empty(env, "default environment") {
        Ok(v) => v,
        Err(detail) => return Ok(PlatformEnvPrepared::InvalidInput { detail }),
    };
    let Some(stack) = kube.get(&STACK, cancel)? else {
        return Ok(PlatformEnvPrepared::PlatformStackMissing);
    };
    let current_env = non_empty_str(stack.pointer("/spec/defaultEnvironment"));
    let from = current_env.as_deref().unwrap_or("<default>");
    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Set default environment to {env}"),
        changes: vec![PlannedChange {
            kind: "PlatformStack".into(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Update,
            detail: Some(format!(
                "spec.defaultEnvironment: {from} -> {env} ({SOFT_ENV_NOTE})"
            )),
        }],
        payload: PlatformEnvPayload {
            target: target.clone(),
            env: env.clone(),
        },
    };
    Ok(PlatformEnvPrepared::Ready {
        env,
        current_env,
        plan: Box::new(plan),
    })
}

pub fn env_set_execute(
    access: &ClusterAccess,
    plan: Plan<PlatformEnvPayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformEnvExecuted> {
    env_set_execute_with(access.kube(), access.target(), plan, cancel)
}

pub fn env_set_execute_with(
    kube: &dyn Kube,
    target: &TargetRef,
    plan: Plan<PlatformEnvPayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformEnvExecuted> {
    if &plan.payload.target != target {
        return Ok(PlatformEnvExecuted::WrongTarget {
            expected: target.name().to_string(),
            carried: plan.payload.target.name().to_string(),
        });
    }
    let patch = json!({
        "spec": {
            "defaultEnvironment": plan.payload.env
        }
    });
    match merge_patch(kube, &patch, cancel)? {
        KubeDataApplied::Applied => Ok(PlatformEnvExecuted::Applied {
            env: plan.payload.env,
        }),
        KubeDataApplied::Refused { kind } => Ok(PlatformEnvExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(PlatformEnvExecuted::Unknown),
    }
}

pub fn freeze_prepare(
    access: &ClusterAccess,
    component: &str,
    version: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformFreezePrepared> {
    freeze_prepare_with(access.kube(), access.target(), component, version, cancel)
}

pub fn freeze_prepare_with(
    kube: &dyn Kube,
    target: &TargetRef,
    component: &str,
    version: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformFreezePrepared> {
    cancel.check()?;
    let component = match validate_non_empty(component, "component name") {
        Ok(v) => v,
        Err(detail) => return Ok(PlatformFreezePrepared::InvalidInput { detail }),
    };
    let explicit_version = match version {
        Some(raw) => match validate_non_empty(raw, "component version") {
            Ok(v) => Some(v),
            Err(detail) => return Ok(PlatformFreezePrepared::InvalidInput { detail }),
        },
        None => None,
    };

    let Some(stack) = kube.get(&STACK, cancel)? else {
        return Ok(PlatformFreezePrepared::PlatformStackMissing);
    };

    let (resolved_version, resolved_from_cluster) = if let Some(v) = explicit_version {
        (v, false)
    } else if let Some(v) = super::status_component_version(&stack, &component) {
        (v, true)
    } else {
        let app = kube.get(
            &KubeGet {
                resource: ARGOCD_APPLICATION_RESOURCE,
                name: Some(&component),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            cancel,
        )?;
        let app_rev = app.and_then(|v| {
            non_empty_str(v.pointer("/spec/source/targetRevision"))
                .or_else(|| non_empty_str(v.pointer("/spec/sources/0/targetRevision")))
        });
        match app_rev {
            Some(v) => (v, true),
            None => return Ok(PlatformFreezePrepared::VersionUnknown { component }),
        }
    };

    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Freeze platform component {component} at {resolved_version}"),
        changes: vec![PlannedChange {
            kind: "PlatformStack".into(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Update,
            detail: Some(format!(
                "spec.overrides.{component}.pin = {resolved_version}"
            )),
        }],
        payload: PlatformFreezePayload {
            target: target.clone(),
            component: component.clone(),
            version: resolved_version.clone(),
        },
    };
    Ok(PlatformFreezePrepared::Ready {
        component,
        version: resolved_version,
        resolved_from_cluster,
        plan: Box::new(plan),
    })
}

pub fn freeze_execute(
    access: &ClusterAccess,
    plan: Plan<PlatformFreezePayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformFreezeExecuted> {
    freeze_execute_with(access.kube(), access.target(), plan, cancel)
}

pub fn freeze_execute_with(
    kube: &dyn Kube,
    target: &TargetRef,
    plan: Plan<PlatformFreezePayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformFreezeExecuted> {
    if &plan.payload.target != target {
        return Ok(PlatformFreezeExecuted::WrongTarget {
            expected: target.name().to_string(),
            carried: plan.payload.target.name().to_string(),
        });
    }
    let patch = json!({
        "spec": {
            "overrides": {
                plan.payload.component.clone(): {
                    "pin": plan.payload.version.clone()
                }
            }
        }
    });
    match merge_patch(kube, &patch, cancel)? {
        KubeDataApplied::Applied => Ok(PlatformFreezeExecuted::Applied {
            component: plan.payload.component,
            version: plan.payload.version,
        }),
        KubeDataApplied::Refused { kind } => Ok(PlatformFreezeExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(PlatformFreezeExecuted::Unknown),
    }
}

/// Build the RFC 7396 merge-patch for unfreezing `component`.
///
/// Returns `(patch, preserves_other_overrides)`:
/// - If `spec.overrides.<component>` holds sibling keys besides `"pin"` (e.g. `"enabled"` or
///   `"values"`), clear only `"pin": null` so those overrides stay intact.
/// - Otherwise (pin-only, empty, or absent), clear the whole `<component>: null` entry cleanly.
pub fn unfreeze_merge_patch(stack: &Value, component: &str) -> (Value, bool) {
    let preserves_other = stack
        .get("spec")
        .and_then(|s| s.get("overrides"))
        .and_then(|o| o.get(component))
        .and_then(Value::as_object)
        .is_some_and(|map| map.keys().any(|k| k != "pin"));
    let patch = if preserves_other {
        json!({
            "spec": {
                "overrides": {
                    component: {
                        "pin": Value::Null
                    }
                }
            }
        })
    } else {
        json!({
            "spec": {
                "overrides": {
                    component: Value::Null
                }
            }
        })
    };
    (patch, preserves_other)
}

pub fn unfreeze_prepare(
    access: &ClusterAccess,
    component: &str,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUnfreezePrepared> {
    unfreeze_prepare_with(access.kube(), access.target(), component, cancel)
}

pub fn unfreeze_prepare_with(
    kube: &dyn Kube,
    target: &TargetRef,
    component: &str,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUnfreezePrepared> {
    cancel.check()?;
    let component = match validate_non_empty(component, "component name") {
        Ok(v) => v,
        Err(detail) => return Ok(PlatformUnfreezePrepared::InvalidInput { detail }),
    };
    let Some(stack) = kube.get(&STACK, cancel)? else {
        return Ok(PlatformUnfreezePrepared::PlatformStackMissing);
    };
    let previous_pin = non_empty_str(
        stack
            .get("spec")
            .and_then(|s| s.get("overrides"))
            .and_then(|o| o.get(&component))
            .and_then(|c| c.get("pin")),
    );
    let (_, preserve_other_overrides) = unfreeze_merge_patch(&stack, &component);
    let from = previous_pin.as_deref().unwrap_or("<not pinned>");
    let detail = if preserve_other_overrides {
        format!("spec.overrides.{component}.pin: {from} -> null (preserving other overrides)")
    } else {
        format!("spec.overrides.{component}: {from} -> channel-managed")
    };
    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Unfreeze platform component {component}"),
        changes: vec![PlannedChange {
            kind: "PlatformStack".into(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Update,
            detail: Some(detail),
        }],
        payload: PlatformUnfreezePayload {
            target: target.clone(),
            component: component.clone(),
            preserve_other_overrides,
        },
    };
    Ok(PlatformUnfreezePrepared::Ready {
        component,
        previous_pin,
        plan: Box::new(plan),
    })
}

pub fn unfreeze_execute(
    access: &ClusterAccess,
    plan: Plan<PlatformUnfreezePayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUnfreezeExecuted> {
    unfreeze_execute_with(access.kube(), access.target(), plan, cancel)
}

pub fn unfreeze_execute_with(
    kube: &dyn Kube,
    target: &TargetRef,
    plan: Plan<PlatformUnfreezePayload>,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUnfreezeExecuted> {
    if &plan.payload.target != target {
        return Ok(PlatformUnfreezeExecuted::WrongTarget {
            expected: target.name().to_string(),
            carried: plan.payload.target.name().to_string(),
        });
    }
    let patch = if plan.payload.preserve_other_overrides {
        json!({
            "spec": {
                "overrides": {
                    plan.payload.component.clone(): {
                        "pin": Value::Null
                    }
                }
            }
        })
    } else {
        json!({
            "spec": {
                "overrides": {
                    plan.payload.component.clone(): Value::Null
                }
            }
        })
    };
    match merge_patch(kube, &patch, cancel)? {
        KubeDataApplied::Applied => Ok(PlatformUnfreezeExecuted::Applied {
            component: plan.payload.component,
        }),
        KubeDataApplied::Refused { kind } => Ok(PlatformUnfreezeExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(PlatformUnfreezeExecuted::Unknown),
    }
}

pub fn upgrade_prepare(
    access: &ClusterAccess,
    to: Option<&str>,
    cached: bool,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUpgradePrepared> {
    upgrade_prepare_with(access.kube(), access.target(), to, cached, cancel)
}

pub fn upgrade_prepare_with(
    kube: &dyn Kube,
    target: &TargetRef,
    to: Option<&str>,
    cached: bool,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUpgradePrepared> {
    cancel.check()?;
    let to = match to {
        Some(raw) => match validate_non_empty(raw, "target version") {
            Ok(v) => Some(v),
            Err(detail) => return Ok(PlatformUpgradePrepared::InvalidInput { detail }),
        },
        None => None,
    };
    let Some(stack) = kube.get(&STACK, cancel)? else {
        return Ok(PlatformUpgradePrepared::PlatformStackMissing);
    };
    let current_version = non_empty_str(stack.pointer("/status/currentVersion"));
    let current_pin = non_empty_str(stack.pointer("/spec/pin"));
    let title = match &to {
        Some(v) => format!("Pin platform stack to {v}"),
        None => "Upgrade platform stack to channel latest".to_string(),
    };
    let detail = match &to {
        Some(v) => format!(
            "spec.pin -> {v} ({})",
            if cached {
                "cached index"
            } else {
                "upstream recheck first"
            }
        ),
        None => format!(
            "spec.pin = null, spec.autoUpgrade = true ({})",
            if cached {
                "cached index"
            } else {
                "upstream recheck first"
            }
        ),
    };
    let plan = Plan {
        class: PlanClass::Bounded,
        title,
        changes: vec![PlannedChange {
            kind: "PlatformStack".into(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Update,
            detail: Some(detail),
        }],
        payload: PlatformUpgradePayload {
            target: target.clone(),
            to: to.clone(),
            cached,
        },
    };
    Ok(PlatformUpgradePrepared::Ready {
        to,
        cached,
        current_version,
        current_pin,
        plan: Box::new(plan),
    })
}

pub fn upgrade_execute(
    access: &ClusterAccess,
    plan: Plan<PlatformUpgradePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUpgradeExecuted> {
    upgrade_execute_with(
        access.kube(),
        access.target(),
        plan,
        reporter,
        Utc::now,
        RECHECK_TIMEOUT,
        RECHECK_POLL_INTERVAL,
        cancel,
    )
}

pub fn recheck_upstream(
    access: &ClusterAccess,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<PlatformRecheckExecuted> {
    recheck_upstream_with(
        access.kube(),
        reporter,
        Utc::now,
        RECHECK_TIMEOUT,
        RECHECK_POLL_INTERVAL,
        cancel,
    )
}

pub fn recheck_upstream_with(
    kube: &dyn Kube,
    reporter: &dyn Reporter,
    now_fn: fn() -> DateTime<Utc>,
    recheck_timeout: Duration,
    poll_interval: Duration,
    cancel: &CancellationToken,
) -> CoreResult<PlatformRecheckExecuted> {
    cancel.check()?;
    if kube.get(&STACK, cancel)?.is_none() {
        return Ok(PlatformRecheckExecuted::PlatformStackMissing);
    }
    match run_recheck_poll(
        kube,
        reporter,
        now_fn,
        recheck_timeout,
        poll_interval,
        cancel,
    )? {
        RecheckPollResult::Completed => Ok(PlatformRecheckExecuted::Completed),
        RecheckPollResult::TimedOut => Ok(PlatformRecheckExecuted::TimedOut),
        RecheckPollResult::Refused { kind } => Ok(PlatformRecheckExecuted::Refused { kind }),
        RecheckPollResult::Unknown => Ok(PlatformRecheckExecuted::Unknown),
    }
}

enum RecheckPollResult {
    Completed,
    TimedOut,
    Refused { kind: KubeErrorKind },
    Unknown,
}

fn run_recheck_poll(
    kube: &dyn Kube,
    reporter: &dyn Reporter,
    now_fn: fn() -> DateTime<Utc>,
    recheck_timeout: Duration,
    poll_interval: Duration,
    cancel: &CancellationToken,
) -> CoreResult<RecheckPollResult> {
    reporter.report(Event::Notice {
        message: "Requesting upstream chart recheck from PlatformController…".into(),
    });
    let requested_at = now_fn();
    let recheck_patch = json!({
        "metadata": {
            "annotations": {
                RECHECK_REQUESTED_ANNOTATION: requested_at.to_rfc3339()
            }
        }
    });
    match merge_patch(kube, &recheck_patch, cancel)? {
        KubeDataApplied::Applied => {}
        KubeDataApplied::Refused { kind } => return Ok(RecheckPollResult::Refused { kind }),
        KubeDataApplied::Unknown => return Ok(RecheckPollResult::Unknown),
    }

    let deadline = Instant::now() + recheck_timeout;
    let mut completed = false;
    loop {
        cancel.check()?;
        if let Some(stack) = kube.get(&STACK, cancel)? {
            if let Some(last_checked) = non_empty_str(stack.pointer("/status/lastUpstreamCheck"))
                .or_else(|| non_empty_str(stack.pointer("/status/lastChecked")))
            {
                if recheck_completed(&last_checked, requested_at) {
                    completed = true;
                    break;
                }
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        sleep_cancellable(poll_interval, cancel)?;
    }
    if completed {
        Ok(RecheckPollResult::Completed)
    } else {
        reporter.report(Event::Warning {
            message: "Timed out waiting for PlatformController upstream recheck; continuing with upgrade patch.".into(),
        });
        Ok(RecheckPollResult::TimedOut)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn upgrade_execute_with(
    kube: &dyn Kube,
    target: &TargetRef,
    plan: Plan<PlatformUpgradePayload>,
    reporter: &dyn Reporter,
    now_fn: fn() -> DateTime<Utc>,
    recheck_timeout: Duration,
    poll_interval: Duration,
    cancel: &CancellationToken,
) -> CoreResult<PlatformUpgradeExecuted> {
    if &plan.payload.target != target {
        return Ok(PlatformUpgradeExecuted::WrongTarget {
            expected: target.name().to_string(),
            carried: plan.payload.target.name().to_string(),
        });
    }

    let recheck = if plan.payload.cached {
        RecheckOutcome::SkippedCached
    } else {
        match run_recheck_poll(
            kube,
            reporter,
            now_fn,
            recheck_timeout,
            poll_interval,
            cancel,
        )? {
            RecheckPollResult::Completed => RecheckOutcome::Completed,
            RecheckPollResult::TimedOut => RecheckOutcome::TimedOut,
            RecheckPollResult::Refused { kind } => {
                return Ok(PlatformUpgradeExecuted::Refused { kind });
            }
            RecheckPollResult::Unknown => return Ok(PlatformUpgradeExecuted::Unknown),
        }
    };

    let patch = match &plan.payload.to {
        Some(v) => json!({ "spec": { "pin": v } }),
        None => json!({ "spec": { "pin": Value::Null, "autoUpgrade": true } }),
    };
    match merge_patch(kube, &patch, cancel)? {
        KubeDataApplied::Applied => Ok(PlatformUpgradeExecuted::Applied {
            to: plan.payload.to,
            recheck,
        }),
        KubeDataApplied::Refused { kind } => Ok(PlatformUpgradeExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(PlatformUpgradeExecuted::Unknown),
    }
}

fn sleep_cancellable(duration: Duration, cancel: &CancellationToken) -> CoreResult<()> {
    let end = Instant::now() + duration;
    let slice = Duration::from_millis(50);
    while Instant::now() < end {
        cancel.check()?;
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(slice));
    }
    cancel.check()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;
    use crate::kube::{KubeList, KubeNetworkingWrite, KubeVersion};
    use crate::report::CollectReporter;
    use crate::target::testkit;

    struct MockPlatformKube {
        gets: Mutex<VecDeque<(String, Option<Value>)>>,
        fallback_get: Mutex<Option<(String, Option<Value>)>>,
        patches: Mutex<Vec<Value>>,
        patch_replies: Mutex<VecDeque<KubeDataApplied>>,
    }

    impl MockPlatformKube {
        fn new() -> Self {
            Self {
                gets: Mutex::new(VecDeque::new()),
                fallback_get: Mutex::new(None),
                patches: Mutex::new(Vec::new()),
                patch_replies: Mutex::new(VecDeque::new()),
            }
        }

        fn push_get(&self, resource: &str, reply: Option<Value>) {
            self.gets
                .lock()
                .unwrap()
                .push_back((resource.to_string(), reply));
        }

        fn set_fallback_get(&self, resource: &str, reply: Option<Value>) {
            *self.fallback_get.lock().unwrap() = Some((resource.to_string(), reply));
        }

        fn clear_fallback_get(&self) {
            *self.fallback_get.lock().unwrap() = None;
        }

        fn push_patch_reply(&self, reply: KubeDataApplied) {
            self.patch_replies.lock().unwrap().push_back(reply);
        }

        fn patches(&self) -> Vec<Value> {
            self.patches.lock().unwrap().clone()
        }
    }

    impl Kube for MockPlatformKube {
        fn server_version(&self, _cancel: &CancellationToken) -> CoreResult<KubeVersion> {
            Ok(KubeVersion {
                git_version: "v1.31.0".into(),
                elapsed_ms: 1,
            })
        }

        fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
            cancel.check()?;
            let mut queue = self.gets.lock().unwrap();
            if let Some(pos) = queue.iter().position(|(res, _)| res == q.resource) {
                return Ok(queue.remove(pos).unwrap().1);
            }
            if let Some((res, reply)) = &*self.fallback_get.lock().unwrap() {
                if res == q.resource {
                    return Ok(reply.clone());
                }
            }
            panic!("unexpected get for {}", q.resource);
        }

        fn list(&self, _q: &KubeList<'_>, _cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
            Ok(vec![])
        }

        fn raw(
            &self,
            _path: &str,
            _cancel: &CancellationToken,
        ) -> CoreResult<Result<Value, String>> {
            Ok(Ok(Value::Null))
        }

        fn networking_writes(&self) -> Option<&dyn KubeNetworkingWrite> {
            Some(self)
        }
    }

    impl KubeNetworkingWrite for MockPlatformKube {
        fn merge_patch_platformstack(
            &self,
            patch: &Value,
            cancel: &CancellationToken,
        ) -> CoreResult<KubeDataApplied> {
            cancel.check()?;
            self.patches.lock().unwrap().push(patch.clone());
            Ok(self
                .patch_replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(KubeDataApplied::Applied))
        }

        fn apply_server_side(
            &self,
            _manifest: &Value,
            _field_manager: &str,
            _cancel: &CancellationToken,
        ) -> CoreResult<KubeDataApplied> {
            Ok(KubeDataApplied::Applied)
        }
    }

    #[test]
    fn autoscale_prepare_and_execute_patches_spec_and_guards_wrong_target() {
        let (_dir, ctx) = testkit::store(&["prod", "staging"], Some("prod"));
        let prod = TargetRef::named(&ctx, "prod").unwrap();
        let staging = TargetRef::named(&ctx, "staging").unwrap();
        let cancel = CancellationToken::new();

        let kube = MockPlatformKube::new();
        kube.push_get("platformstack", None);
        assert!(matches!(
            autoscale_set_prepare_with(&kube, &prod, AutoscaleMode::Off, &cancel).unwrap(),
            PlatformAutoscalePrepared::PlatformStackMissing
        ));

        kube.push_get(
            "platformstack",
            Some(json!({ "spec": { "resources": { "autoscale": { "mode": "full" } } } })),
        );
        let prepared =
            autoscale_set_prepare_with(&kube, &prod, AutoscaleMode::Off, &cancel).unwrap();
        let plan = match prepared {
            PlatformAutoscalePrepared::Ready {
                mode,
                current_mode,
                plan,
            } => {
                assert_eq!(mode, AutoscaleMode::Off);
                assert_eq!(current_mode.as_deref(), Some("full"));
                assert_eq!(plan.class, PlanClass::Bounded);
                assert!(plan.changes[0]
                    .detail
                    .as_deref()
                    .unwrap()
                    .contains("autoscale is disabled"));
                *plan
            }
            other => panic!("expected Ready, got {other:?}"),
        };

        assert!(matches!(
            autoscale_set_execute_with(&kube, &staging, plan.clone(), &cancel).unwrap(),
            PlatformAutoscaleExecuted::WrongTarget { .. }
        ));
        assert!(matches!(
            autoscale_set_execute_with(&kube, &prod, plan, &cancel).unwrap(),
            PlatformAutoscaleExecuted::Applied {
                mode: AutoscaleMode::Off
            }
        ));
        assert_eq!(
            kube.patches(),
            vec![json!({ "spec": { "resources": { "autoscale": { "mode": "off" } } } })]
        );
    }

    #[test]
    fn env_set_trims_validates_empty_and_patches_spec() {
        let (_dir, ctx) = testkit::store(&["prod"], Some("prod"));
        let prod = TargetRef::named(&ctx, "prod").unwrap();
        let cancel = CancellationToken::new();
        let kube = MockPlatformKube::new();

        assert!(matches!(
            env_set_prepare_with(&kube, &prod, "   ", &cancel).unwrap(),
            PlatformEnvPrepared::InvalidInput { .. }
        ));

        kube.push_get(
            "platformstack",
            Some(json!({ "spec": { "defaultEnvironment": "dev" } })),
        );
        let plan = match env_set_prepare_with(&kube, &prod, "  staging  ", &cancel).unwrap() {
            PlatformEnvPrepared::Ready {
                env,
                current_env,
                plan,
            } => {
                assert_eq!(env, "staging");
                assert_eq!(current_env.as_deref(), Some("dev"));
                *plan
            }
            other => panic!("expected Ready, got {other:?}"),
        };
        assert!(matches!(
            env_set_execute_with(&kube, &prod, plan, &cancel).unwrap(),
            PlatformEnvExecuted::Applied { ref env } if env == "staging"
        ));
        assert_eq!(
            kube.patches(),
            vec![json!({ "spec": { "defaultEnvironment": "staging" } })]
        );
    }

    #[test]
    fn freeze_resolves_status_then_argocd_and_reports_unknown() {
        let (_dir, ctx) = testkit::store(&["prod"], Some("prod"));
        let prod = TargetRef::named(&ctx, "prod").unwrap();
        let cancel = CancellationToken::new();
        let kube = MockPlatformKube::new();

        // 1) Explicit version wins without consulting argocd app
        kube.push_get("platformstack", Some(json!({ "status": {} })));
        let plan =
            match freeze_prepare_with(&kube, &prod, "cilium", Some("1.17.1"), &cancel).unwrap() {
                PlatformFreezePrepared::Ready {
                    version,
                    resolved_from_cluster,
                    plan,
                    ..
                } => {
                    assert_eq!(version, "1.17.1");
                    assert!(!resolved_from_cluster);
                    *plan
                }
                other => panic!("expected Ready, got {other:?}"),
            };
        assert!(matches!(
            freeze_execute_with(&kube, &prod, plan, &cancel).unwrap(),
            PlatformFreezeExecuted::Applied { ref component, ref version }
            if component == "cilium" && version == "1.17.1"
        ));

        // 2) Status fallback (canonical status.components array first, legacy map second)
        kube.push_get(
            "platformstack",
            Some(json!({
                "status": {
                    "components": [{ "name": "cilium", "version": "1.17.2", "ready": true }],
                    "componentVersions": { "argocd": "7.7.7", "cilium": "1.16.0" }
                }
            })),
        );
        match freeze_prepare_with(&kube, &prod, "cilium", None, &cancel).unwrap() {
            PlatformFreezePrepared::Ready {
                version,
                resolved_from_cluster,
                ..
            } => {
                assert_eq!(version, "1.17.2");
                assert!(resolved_from_cluster);
            }
            other => panic!("expected Ready, got {other:?}"),
        }

        kube.push_get(
            "platformstack",
            Some(json!({ "status": { "componentVersions": { "argocd": "7.7.7" } } })),
        );
        match freeze_prepare_with(&kube, &prod, "argocd", None, &cancel).unwrap() {
            PlatformFreezePrepared::Ready {
                version,
                resolved_from_cluster,
                ..
            } => {
                assert_eq!(version, "7.7.7");
                assert!(resolved_from_cluster);
            }
            other => panic!("expected Ready, got {other:?}"),
        }

        // 3) Argo CD Application fallback
        kube.push_get("platformstack", Some(json!({ "status": {} })));
        kube.push_get(
            ARGOCD_APPLICATION_RESOURCE,
            Some(json!({ "spec": { "source": { "targetRevision": "v1.16.2" } } })),
        );
        match freeze_prepare_with(&kube, &prod, "cert-manager", None, &cancel).unwrap() {
            PlatformFreezePrepared::Ready {
                version,
                resolved_from_cluster,
                ..
            } => {
                assert_eq!(version, "v1.16.2");
                assert!(resolved_from_cluster);
            }
            other => panic!("expected Ready, got {other:?}"),
        }

        // 4) VersionUnknown when neither reports a version
        kube.push_get("platformstack", Some(json!({ "status": {} })));
        kube.push_get(ARGOCD_APPLICATION_RESOURCE, None);
        assert!(matches!(
            freeze_prepare_with(&kube, &prod, "missing", None, &cancel).unwrap(),
            PlatformFreezePrepared::VersionUnknown { ref component } if component == "missing"
        ));

        assert_eq!(
            kube.patches(),
            vec![json!({ "spec": { "overrides": { "cilium": { "pin": "1.17.1" } } } })]
        );
    }

    #[test]
    fn unfreeze_patches_component_null() {
        let (_dir, ctx) = testkit::store(&["prod"], Some("prod"));
        let prod = TargetRef::named(&ctx, "prod").unwrap();
        let cancel = CancellationToken::new();
        let kube = MockPlatformKube::new();

        kube.push_get(
            "platformstack",
            Some(json!({ "spec": { "overrides": { "cilium": { "pin": "1.17.1" } } } })),
        );
        let plan = match unfreeze_prepare_with(&kube, &prod, "cilium", &cancel).unwrap() {
            PlatformUnfreezePrepared::Ready {
                previous_pin, plan, ..
            } => {
                assert_eq!(previous_pin.as_deref(), Some("1.17.1"));
                *plan
            }
            other => panic!("expected Ready, got {other:?}"),
        };
        assert!(matches!(
            unfreeze_execute_with(&kube, &prod, plan, &cancel).unwrap(),
            PlatformUnfreezeExecuted::Applied { ref component } if component == "cilium"
        ));
        assert_eq!(
            kube.patches(),
            vec![json!({ "spec": { "overrides": { "cilium": null } } })]
        );
    }

    #[test]
    fn unfreeze_preserves_sibling_overrides() {
        let (_dir, ctx) = testkit::store(&["prod"], Some("prod"));
        let prod = TargetRef::named(&ctx, "prod").unwrap();
        let cancel = CancellationToken::new();
        let kube = MockPlatformKube::new();

        kube.push_get(
            "platformstack",
            Some(json!({
                "spec": {
                    "overrides": {
                        "nats": {
                            "enabled": true,
                            "pin": "1.2.0"
                        }
                    }
                }
            })),
        );
        let plan = match unfreeze_prepare_with(&kube, &prod, "nats", &cancel).unwrap() {
            PlatformUnfreezePrepared::Ready {
                previous_pin, plan, ..
            } => {
                assert_eq!(previous_pin.as_deref(), Some("1.2.0"));
                assert!(plan.changes[0]
                    .detail
                    .as_deref()
                    .is_some_and(|d| d.contains("preserving other overrides")));
                *plan
            }
            other => panic!("expected Ready, got {other:?}"),
        };
        assert!(matches!(
            unfreeze_execute_with(&kube, &prod, plan, &cancel).unwrap(),
            PlatformUnfreezeExecuted::Applied { ref component } if component == "nats"
        ));
        assert_eq!(
            kube.patches(),
            vec![json!({ "spec": { "overrides": { "nats": { "pin": null } } } })]
        );
    }

    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-08T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn upgrade_rechecks_waits_for_last_checked_and_handles_cached_or_timeout() {
        let (_dir, ctx) = testkit::store(&["prod"], Some("prod"));
        let prod = TargetRef::named(&ctx, "prod").unwrap();
        let cancel = CancellationToken::new();
        let kube = MockPlatformKube::new();

        // Full recheck -> advances lastUpstreamCheck on second poll, then pins to 0.3.0
        kube.push_get(
            "platformstack",
            Some(json!({ "status": { "currentVersion": "0.2.9" } })),
        );
        let plan = match upgrade_prepare_with(&kube, &prod, Some("0.3.0"), false, &cancel).unwrap()
        {
            PlatformUpgradePrepared::Ready {
                current_version,
                plan,
                ..
            } => {
                assert_eq!(current_version.as_deref(), Some("0.2.9"));
                *plan
            }
            other => panic!("expected Ready, got {other:?}"),
        };

        kube.push_patch_reply(KubeDataApplied::Applied);
        kube.push_get(
            "platformstack",
            Some(json!({ "status": { "lastUpstreamCheck": "2026-12-08T11:59:59Z" } })),
        );
        kube.push_get(
            "platformstack",
            Some(json!({ "status": { "lastUpstreamCheck": "2026-12-08T12:00:01Z" } })),
        );
        kube.push_patch_reply(KubeDataApplied::Applied);
        let reporter = CollectReporter::default();
        let executed = upgrade_execute_with(
            &kube,
            &prod,
            plan,
            &reporter,
            fixed_now,
            Duration::from_millis(200),
            Duration::from_millis(5),
            &cancel,
        )
        .unwrap();
        assert_eq!(
            executed,
            PlatformUpgradeExecuted::Applied {
                to: Some("0.3.0".into()),
                recheck: RecheckOutcome::Completed,
            }
        );

        // Cached skips recheck and clears pin when to=None
        kube.push_get("platformstack", Some(json!({ "status": {} })));
        let cached_plan = match upgrade_prepare_with(&kube, &prod, None, true, &cancel).unwrap() {
            PlatformUpgradePrepared::Ready { plan, .. } => *plan,
            other => panic!("expected Ready, got {other:?}"),
        };
        let cached_exec = upgrade_execute_with(
            &kube,
            &prod,
            cached_plan,
            &reporter,
            fixed_now,
            Duration::from_millis(50),
            Duration::from_millis(5),
            &cancel,
        )
        .unwrap();
        assert_eq!(
            cached_exec,
            PlatformUpgradeExecuted::Applied {
                to: None,
                recheck: RecheckOutcome::SkippedCached,
            }
        );

        // Timeout reports RecheckOutcome::TimedOut and warns, still applies patch
        kube.push_get("platformstack", Some(json!({ "status": {} })));
        let timeout_plan =
            match upgrade_prepare_with(&kube, &prod, Some("0.3.1"), false, &cancel).unwrap() {
                PlatformUpgradePrepared::Ready { plan, .. } => *plan,
                other => panic!("expected Ready, got {other:?}"),
            };
        kube.push_patch_reply(KubeDataApplied::Applied);
        kube.set_fallback_get("platformstack", Some(json!({ "status": {} })));
        kube.push_patch_reply(KubeDataApplied::Applied);
        let timed_out_exec = upgrade_execute_with(
            &kube,
            &prod,
            timeout_plan,
            &reporter,
            fixed_now,
            Duration::from_millis(25),
            Duration::from_millis(10),
            &cancel,
        )
        .unwrap();
        kube.clear_fallback_get();
        assert_eq!(
            timed_out_exec,
            PlatformUpgradeExecuted::Applied {
                to: Some("0.3.1".into()),
                recheck: RecheckOutcome::TimedOut,
            }
        );
        assert!(reporter
            .take()
            .iter()
            .any(|e| matches!(e, Event::Warning { .. })));

        assert_eq!(
            kube.patches(),
            vec![
                json!({ "metadata": { "annotations": { RECHECK_REQUESTED_ANNOTATION: "2026-12-08T12:00:00+00:00" } } }),
                json!({ "spec": { "pin": "0.3.0" } }),
                json!({ "spec": { "pin": null, "autoUpgrade": true } }),
                json!({ "metadata": { "annotations": { RECHECK_REQUESTED_ANNOTATION: "2026-12-08T12:00:00+00:00" } } }),
                json!({ "spec": { "pin": "0.3.1" } }),
            ]
        );
    }

    #[test]
    fn recheck_upstream_handles_missing_stack_completed_and_timed_out() {
        let cancel = CancellationToken::new();
        let reporter = CollectReporter::default();
        let kube = MockPlatformKube::new();

        kube.push_get("platformstack", None);
        assert_eq!(
            recheck_upstream_with(
                &kube,
                &reporter,
                fixed_now,
                Duration::from_millis(20),
                Duration::from_millis(5),
                &cancel,
            )
            .unwrap(),
            PlatformRecheckExecuted::PlatformStackMissing
        );

        kube.push_get("platformstack", Some(json!({ "status": {} })));
        kube.push_patch_reply(KubeDataApplied::Applied);
        kube.push_get(
            "platformstack",
            Some(json!({ "status": { "lastUpstreamCheck": "2026-12-08T12:00:02Z" } })),
        );
        assert_eq!(
            recheck_upstream_with(
                &kube,
                &reporter,
                fixed_now,
                Duration::from_millis(50),
                Duration::from_millis(5),
                &cancel,
            )
            .unwrap(),
            PlatformRecheckExecuted::Completed
        );

        kube.push_get("platformstack", Some(json!({ "status": {} })));
        kube.push_patch_reply(KubeDataApplied::Applied);
        kube.set_fallback_get("platformstack", Some(json!({ "status": {} })));
        assert_eq!(
            recheck_upstream_with(
                &kube,
                &reporter,
                fixed_now,
                Duration::from_millis(25),
                Duration::from_millis(10),
                &cancel,
            )
            .unwrap(),
            PlatformRecheckExecuted::TimedOut
        );
        kube.clear_fallback_get();
    }
}
