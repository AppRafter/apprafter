// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! 6-stage GitOps cluster bootstrap (`cluster-bootstrap`) and 3-phase full orchestrator (`up`).

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use cli_core::resolve::resolve_precedence;
use cli_core::target::load_target_config;
use cli_core::{CliError, Tier};
use cli_providers::hetzner_cloud::HetznerCloudClient;
use cli_providers::UreqCloudflareIpSource;
use cli_state::{State, StatePaths};
use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::platform::rescue::{
    rescue_execute_with, CoreRescueTools, RescueExecuted, RescueOptions, RescuePayload,
};
use crate::report::{Event, Reporter};
use crate::secrets::NewCacheKey;
use crate::target::hetzner_token;
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

use super::apply::{apply_execute_with, ApplyPayload};
use super::kubeconfig::{kubeconfig_fetch_with, KubeconfigFetchResult, KubeconfigRequest};
use super::{resolve_ssh_key_spec, validate_provider_id, DEFAULT_CLUSTER_NAME, DEFAULT_REGION};

const DEFAULT_KUBECONFIG_POLL_TIMEOUT: Duration = Duration::from_secs(300);
const DEFAULT_KUBECONFIG_POLL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterBootstrapOptions {
    pub skip_cilium: bool,
    pub cilium_ipv4_only: bool,
    pub platform_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterBootstrapPayload {
    pub target: TargetRef,
    pub tier: u8,
    pub options: ClusterBootstrapOptions,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ClusterBootstrapPrepared {
    Ready {
        target: String,
        tier: u8,
        plan: Box<Plan<ClusterBootstrapPayload>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ClusterBootstrapExecuted {
    pub platform_version: String,
    pub tier: u8,
    pub steps_completed: u32,
}

pub fn cluster_bootstrap_prepare(
    ctx: &Context,
    target: &TargetRef,
    options: ClusterBootstrapOptions,
    cancel: &CancellationToken,
) -> CoreResult<ClusterBootstrapPrepared> {
    cancel.check()?;
    ctx.tools().resolve(ToolId::Kubectl)?;
    ctx.tools().resolve(ToolId::Helm)?;
    let _access = ClusterAccess::open(ctx, target, cancel)?;
    let cfg = load_target_config(&ctx.store(), target.name())?;
    let tier = cfg
        .default_tier
        .as_deref()
        .and_then(|s| s.parse::<Tier>().ok())
        .map_or(1, |t| t.level());

    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Bootstrap platform control plane on {}", target.name()),
        changes: vec![
            PlannedChange {
                kind: "HelmRelease".into(),
                object: "kube-system/cilium".into(),
                action: ChangeAction::Create,
                detail: Some("Install Cilium CNI loader and wait for Ready node".into()),
            },
            PlannedChange {
                kind: "HelmRelease".into(),
                object: "argocd/argocd".into(),
                action: ChangeAction::Create,
                detail: Some("Install Argo CD loader and wait for argocd-server".into()),
            },
            PlannedChange {
                kind: "Application".into(),
                object: "argocd/platform".into(),
                action: ChangeAction::Create,
                detail: Some("Apply AppProjects and root platform Application".into()),
            },
            PlannedChange {
                kind: "PlatformStack".into(),
                object: "apprafter-system/default".into(),
                action: ChangeAction::Create,
                detail: Some(format!(
                    "Server-side apply PlatformStack/default (tier={tier})"
                )),
            },
        ],
        payload: ClusterBootstrapPayload {
            target: target.clone(),
            tier,
            options,
        },
    };
    Ok(ClusterBootstrapPrepared::Ready {
        target: target.name().to_string(),
        tier,
        plan: Box::new(plan),
    })
}

pub fn cluster_bootstrap_execute(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<ClusterBootstrapPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<ClusterBootstrapExecuted> {
    if &plan.payload.target != target {
        return Err(CoreError::Cli(CliError::Other(format!(
            "bootstrap plan belongs to target `{}`, not `{}`",
            plan.payload.target.name(),
            target.name()
        ))));
    }
    ctx.tools().resolve(ToolId::Kubectl)?;
    ctx.tools().resolve(ToolId::Helm)?;
    let access = ClusterAccess::open(ctx, target, cancel)?;
    let tools = CoreRescueTools::new(ctx, access.kubeconfig_path().to_path_buf());
    let rescue_plan = Plan {
        class: PlanClass::Bounded,
        title: plan.title,
        changes: plan.changes,
        payload: RescuePayload {
            target: plan.payload.target,
            tier: plan.payload.tier,
            options: RescueOptions {
                skip_cilium: plan.payload.options.skip_cilium,
                cilium_ipv4_only: plan.payload.options.cilium_ipv4_only,
                platform_version: plan.payload.options.platform_version,
                ..RescueOptions::default()
            },
        },
    };
    match rescue_execute_with(ctx, &access, &tools, rescue_plan, reporter, cancel)? {
        RescueExecuted::Completed {
            platform_version,
            tier,
            steps_completed,
        } => Ok(ClusterBootstrapExecuted {
            platform_version,
            tier,
            steps_completed,
        }),
        RescueExecuted::Failed { step, detail } => Err(CoreError::Cli(CliError::Other(format!(
            "cluster-bootstrap failed at `{step}`: {detail}"
        )))),
        RescueExecuted::WrongTarget { expected, carried } => Err(CoreError::Cli(CliError::Other(
            format!("cluster-bootstrap target mismatch: expected `{expected}`, got `{carried}`"),
        ))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpOptions {
    pub server_type: Option<String>,
    pub poll_timeout: Duration,
    pub poll_interval: Duration,
}

impl Default for UpOptions {
    fn default() -> Self {
        Self {
            server_type: None,
            poll_timeout: DEFAULT_KUBECONFIG_POLL_TIMEOUT,
            poll_interval: DEFAULT_KUBECONFIG_POLL_INTERVAL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoUp {
    UnsupportedProvider {
        provider: String,
    },
    MissingCredentials {
        target: String,
    },
    MissingServerType {
        target: String,
    },
    InvalidSshKey {
        message: String,
    },
    LostAgeKey {
        key_path: String,
        affected_targets: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpPayload {
    pub target: TargetRef,
    pub cluster_name: String,
    pub region: String,
    pub server_type: Option<String>,
    pub tier: u8,
    pub cloudflare_origin: bool,
    pub poll_timeout: Duration,
    pub poll_interval: Duration,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum UpPrepared {
    Ready {
        target: String,
        cluster_name: String,
        region: String,
        server_type: Option<String>,
        tier: u8,
        already_provisioned: bool,
        plan: Box<Plan<UpPayload>>,
    },
    Refused {
        why: NoUp,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpExecuted {
    pub cluster_name: String,
    pub region: String,
    pub server_id: Option<u64>,
    pub server_type: Option<String>,
    pub platform_version: String,
    pub tier: u8,
    pub apply_actions: usize,
    pub kubeconfig_attempts: u32,
}

pub fn up_prepare(
    ctx: &Context,
    target: &TargetRef,
    options: UpOptions,
    cancel: &CancellationToken,
) -> CoreResult<UpPrepared> {
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;
    ctx.tools().resolve(ToolId::Kubectl)?;
    ctx.tools().resolve(ToolId::Helm)?;
    ctx.tools().resolve(ToolId::Ssh)?;

    let cfg = load_target_config(&ctx.store(), target.name())?;
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let state = State::load_or_default(&paths)?;

    let provider_id = state
        .provider
        .clone()
        .unwrap_or_else(|| cfg.provider.clone());
    if validate_provider_id(&provider_id).is_err() {
        return Ok(UpPrepared::Refused {
            why: NoUp::UnsupportedProvider {
                provider: provider_id,
            },
        });
    }
    if hetzner_token(ctx, target).is_err() {
        return Ok(UpPrepared::Refused {
            why: NoUp::MissingCredentials {
                target: target.name().to_string(),
            },
        });
    }

    let cluster_name = state
        .cluster_name
        .clone()
        .or_else(|| cfg.cluster_name.clone())
        .unwrap_or_else(|| DEFAULT_CLUSTER_NAME.to_string());
    if let Err(err) = resolve_ssh_key_spec(ctx, &cfg, &cluster_name) {
        return Ok(UpPrepared::Refused {
            why: NoUp::InvalidSshKey {
                message: err.to_string(),
            },
        });
    }

    let secrets = ctx.secrets();
    match secrets.cache_key_for_new_secret(target.name()) {
        Ok(NewCacheKey::FirstUse { .. }) | Ok(NewCacheKey::Ready(_)) => {}
        Err(CliError::AgeKeyMissing { .. }) => {
            let held = secrets.held()?;
            return Ok(UpPrepared::Refused {
                why: NoUp::LostAgeKey {
                    key_path: ctx.age_key_path().display().to_string(),
                    affected_targets: held.into_iter().map(|h| h.target).collect(),
                },
            });
        }
        Err(e) => return Err(e.into()),
    }

    let region = resolve_precedence(
        None,
        None,
        state.region.as_deref(),
        cfg.region.as_deref(),
        None,
    )
    .unwrap_or_else(|| DEFAULT_REGION.to_string());
    let state_server_type = state
        .hetzner_cloud
        .as_ref()
        .and_then(|h| h.server_type.clone());
    let flag_type = options
        .server_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let server_type = resolve_precedence(
        flag_type,
        None,
        state_server_type.as_deref(),
        cfg.server_type.as_deref(),
        None,
    );
    let already_provisioned = state.hetzner_cloud.is_some();
    if !already_provisioned && server_type.is_none() {
        return Ok(UpPrepared::Refused {
            why: NoUp::MissingServerType {
                target: target.name().to_string(),
            },
        });
    }

    let tier = cfg
        .default_tier
        .as_deref()
        .and_then(|s| s.parse::<Tier>().ok())
        .map_or(1, |t| t.level());
    let cloudflare_origin = cfg
        .firewall
        .as_ref()
        .map(|f| f.cloudflare_origin)
        .unwrap_or(false);

    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Provision & bootstrap cluster for {}", target.name()),
        changes: vec![
            PlannedChange {
                kind: "Infrastructure".into(),
                object: format!("{cluster_name} ({region})"),
                action: if already_provisioned {
                    ChangeAction::Update
                } else {
                    ChangeAction::Create
                },
                detail: Some(match &server_type {
                    Some(sku) => format!("Hetzner Cloud {sku} + network + firewall"),
                    None => "reconcile Hetzner Cloud resources".into(),
                }),
            },
            PlannedChange {
                kind: "Kubeconfig".into(),
                object: format!("state/{}/kubeconfig", target.name()),
                action: ChangeAction::Create,
                detail: Some("poll SSH for k3s kubeconfig and seal in encrypted cache".into()),
            },
            PlannedChange {
                kind: "Platform".into(),
                object: format!("PlatformStack/default (tier {tier})"),
                action: ChangeAction::Create,
                detail: Some("install Cilium CNI, Argo CD loader, CRDs, and PlatformStack".into()),
            },
        ],
        payload: UpPayload {
            target: target.clone(),
            cluster_name: cluster_name.clone(),
            region: region.clone(),
            server_type: server_type.clone(),
            tier,
            cloudflare_origin,
            poll_timeout: options.poll_timeout,
            poll_interval: options.poll_interval,
        },
    };

    Ok(UpPrepared::Ready {
        target: target.name().to_string(),
        cluster_name,
        region,
        server_type,
        tier,
        already_provisioned,
        plan: Box::new(plan),
    })
}

pub fn up_execute(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<UpPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<UpExecuted> {
    up_execute_with(
        ctx,
        target,
        plan,
        reporter,
        cancel,
        &|host, known_hosts, configured_pub_key| {
            let req = KubeconfigRequest {
                refresh: true,
                replace_lost_key: false,
            };
            let _ = (host, known_hosts, configured_pub_key, req);
            unreachable!("up_execute delegates directly to kubeconfig_fetch")
        },
        None,
    )
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn up_execute_with(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<UpPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
    ssh_fetcher: &dyn Fn(&str, &Path, Option<&Path>) -> CoreResult<String>,
    bootstrap_override: Option<
        &dyn Fn(
            &Context,
            &TargetRef,
            &dyn Reporter,
            &CancellationToken,
        ) -> CoreResult<ClusterBootstrapExecuted>,
    >,
) -> CoreResult<UpExecuted> {
    if &plan.payload.target != target {
        return Err(CoreError::Cli(CliError::Other(format!(
            "up plan belongs to target `{}`, not `{}`",
            plan.payload.target.name(),
            target.name()
        ))));
    }
    cancel.check()?;
    if bootstrap_override.is_none() {
        ctx.tools().resolve(ToolId::Kubectl)?;
        ctx.tools().resolve(ToolId::Helm)?;
    }

    let UpPayload {
        target: _,
        cluster_name,
        region,
        server_type,
        tier,
        cloudflare_origin,
        poll_timeout,
        poll_interval,
    } = plan.payload;

    // Phase 1/3: apply infrastructure
    reporter.report(Event::Stage {
        index: 1,
        total: 3,
        title: "[1/3] Provisioning Hetzner Cloud infrastructure".into(),
    });
    let apply_plan = Plan {
        class: PlanClass::Bounded,
        title: plan.title,
        changes: Vec::new(),
        payload: ApplyPayload {
            target: target.clone(),
            cluster_name: cluster_name.clone(),
            region: region.clone(),
            server_type: server_type.clone(),
            cloudflare_origin,
        },
    };
    let applied = apply_execute_with(
        ctx,
        target,
        apply_plan,
        &UreqCloudflareIpSource,
        reporter,
        cancel,
    )?;

    // Phase 2/3: poll kubeconfig over SSH until k3s is ready
    reporter.report(Event::Stage {
        index: 2,
        total: 3,
        title: "[2/3] Waiting for cloud-init + k3s kubeconfig over SSH".into(),
    });
    let deadline = Instant::now() + poll_timeout;
    let mut attempts: u32 = 0;
    loop {
        cancel.check()?;
        attempts += 1;
        let fetched = if bootstrap_override.is_some() {
            kubeconfig_fetch_with(
                ctx,
                target,
                KubeconfigRequest {
                    refresh: true,
                    replace_lost_key: false,
                },
                reporter,
                cancel,
                ssh_fetcher,
            )
        } else {
            super::kubeconfig::kubeconfig_fetch(
                ctx,
                target,
                KubeconfigRequest {
                    refresh: true,
                    replace_lost_key: false,
                },
                reporter,
                cancel,
            )
        };
        match fetched {
            Ok(KubeconfigFetchResult::Ready { .. }) => break,
            Ok(KubeconfigFetchResult::LostAgeKey { key_path, .. }) => {
                return Err(CoreError::AgeKeyMissing { path: key_path });
            }
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(err @ CoreError::AgeKeyMissing { .. }) => return Err(err),
            Err(last_err) => {
                if Instant::now() >= deadline {
                    return Err(CoreError::Cli(CliError::Other(format!(
                        "k3s did not become ready on `{}` within {}s after {attempts} attempt(s): {last_err}",
                        target.name(),
                        poll_timeout.as_secs()
                    ))));
                }
                reporter.report(Event::Notice {
                    message: format!("Waiting for k3s on attempt {attempts}: {last_err}"),
                });
                sleep_cancellable(poll_interval, cancel)?;
            }
        }
    }

    // Phase 3/3: cluster-bootstrap
    reporter.report(Event::Stage {
        index: 3,
        total: 3,
        title: "[3/3] Bootstrapping Cilium, Argo CD & PlatformStack".into(),
    });
    let bootstrapped = match bootstrap_override {
        Some(f) => f(ctx, target, reporter, cancel)?,
        None => {
            let bs_plan = Plan {
                class: PlanClass::Bounded,
                title: format!("Bootstrap {}", target.name()),
                changes: Vec::new(),
                payload: ClusterBootstrapPayload {
                    target: target.clone(),
                    tier,
                    options: ClusterBootstrapOptions::default(),
                },
            };
            cluster_bootstrap_execute(ctx, target, bs_plan, reporter, cancel)?
        }
    };

    let _unused: Option<HetznerCloudClient> = None;

    Ok(UpExecuted {
        cluster_name,
        region,
        server_id: applied.server_id,
        server_type: applied.server_type,
        platform_version: bootstrapped.platform_version,
        tier: bootstrapped.tier,
        apply_actions: applied.actions_applied,
        kubeconfig_attempts: attempts,
    })
}

fn sleep_cancellable(duration: Duration, cancel: &CancellationToken) -> CoreResult<()> {
    let end = Instant::now() + duration;
    let slice = Duration::from_millis(50);
    while Instant::now() < end {
        cancel.check()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        thread::sleep(left.min(slice));
    }
    cancel.check()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::CollectReporter;
    use crate::target::testkit;
    use mockito::Server as MockServer;

    #[test]
    fn up_execute_runs_three_phases_with_kubeconfig_retry() {
        let mut s = MockServer::new();
        let _mocks = [
            testkit::route(&mut s, "/v1/server_types", 200, testkit::SERVER_TYPES, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/ssh_keys", 200, r#"{"ssh_keys":[]}"#, testkit::TOKEN_A).create(),
            s.mock("GET", "/v1/servers")
                .with_status(200)
                .with_header("content-type", "application/json")
                .with_body(r#"{"servers":[]}"#)
                .expect(1)
                .create(),
            testkit::route(&mut s, "/v1/networks", 200, r#"{"networks":[]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/firewalls", 200, r#"{"firewalls":[]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/floating_ips", 200, r#"{"floating_ips":[]}"#, testkit::TOKEN_A).create(),
            s.mock("POST", "/v1/networks").with_status(201).with_header("content-type", "application/json")
                .with_body(r#"{"network":{"id":10,"name":"platform-1-net","ip_range":"10.0.0.0/16","subnets":[],"servers":[],"labels":{"apprafter":"true"}}}"#).create(),
            s.mock("POST", "/v1/firewalls").with_status(201).with_header("content-type", "application/json")
                .with_body(r#"{"firewall":{"id":20,"name":"platform-1-fw","rules":[],"applied_to":[],"labels":{"apprafter":"true"}}}"#).create(),
            s.mock("POST", "/v1/servers").with_status(201).with_header("content-type", "application/json")
                .with_body(r#"{"server":{"id":42,"name":"platform-1","status":"initializing","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"server_type":{"id":104,"name":"cx22"},"datacenter":{"name":"nbg1-dc3","location":{"name":"nbg1"}},"labels":{"apprafter":"true"}},"action":null}"#).create(),
            s.mock("GET", "/v1/servers").with_status(200).with_header("content-type", "application/json")
                .with_body(r#"{"servers":[{"id":42,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"server_type":{"id":104,"name":"cx22"},"datacenter":{"name":"nbg1-dc3","location":{"name":"nbg1"}},"labels":{"apprafter":"true"}}]}"#).create(),
            testkit::route(&mut s, "/v1/servers/42", 200, r#"{"server":{"id":42,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"labels":{"apprafter":"true"}}}"#, testkit::TOKEN_A).create(),
        ];

        // Put empty fake kubectl/helm/ssh bins in PATH so up_prepare preflights pass cleanly.
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        for tool in ["kubectl", "helm", "ssh"] {
            let p = if cfg!(windows) {
                bin_dir.join(format!("{tool}.exe"))
            } else {
                bin_dir.join(tool)
            };
            std::fs::write(&p, "#!/bin/sh\necho ok\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let (_sd, ctx_base) = testkit::store_at(&["prod"], Some("prod"), &s.url());
        let ctx =
            ctx_base.with_tool_search_path(bin_dir.into_os_string(), crate::PathSource::Explicit);
        let target = TargetRef::named(&ctx, "prod").unwrap();

        let prep = up_prepare(
            &ctx,
            &target,
            UpOptions {
                server_type: Some("cx22".into()),
                poll_timeout: Duration::from_secs(2),
                poll_interval: Duration::from_millis(10),
            },
            &CancellationToken::new(),
        )
        .unwrap();
        let UpPrepared::Ready { plan, .. } = prep else {
            panic!("expected ready up plan: {prep:?}");
        };

        let tries = std::sync::atomic::AtomicU32::new(0);
        let out = up_execute_with(
            &ctx,
            &target,
            *plan,
            &CollectReporter::new(),
            &CancellationToken::new(),
            &|_, _, _| {
                if tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    return Err(CoreError::Cli(CliError::Other(
                        "cloud-init still running".into(),
                    )));
                }
                Ok(
                    "apiVersion: v1\nclusters:\n- cluster:\n    server: https://127.0.0.1:6443\n"
                        .into(),
                )
            },
            Some(&|_ctx, _target, _rep, _cancel| {
                Ok(ClusterBootstrapExecuted {
                    platform_version: "0.2.99".into(),
                    tier: 1,
                    steps_completed: 6,
                })
            }),
        )
        .unwrap();

        assert_eq!(out.server_id, Some(42));
        assert_eq!(out.kubeconfig_attempts, 2);
        assert_eq!(out.platform_version, "0.2.99");
        assert!(
            super::super::cluster_access_status(&ctx, &target)
                .unwrap()
                .kubeconfig_cached
        );
    }
}
