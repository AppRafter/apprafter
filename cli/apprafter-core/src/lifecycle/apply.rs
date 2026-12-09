// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Hetzner Cloud infrastructure reconciliation + state persistence (`apply`).

use std::collections::BTreeMap;

use cli_core::resolve::resolve_precedence;
use cli_core::target::{load_target_config, save_target_config};
use cli_core::{CliError, Result as CliResult};
use cli_providers::backfill::{backfill_from, BackfillOutcome};
use cli_providers::hetzner_cloud::types::Server;
use cli_providers::hetzner_cloud::{
    build_k3s_user_data, HetznerCloudProvider, K3sBootstrapOptions, NetworkSpec, ServerSpec,
};
use cli_providers::{CloudflareIpSource, Provider, UreqCloudflareIpSource};
use cli_state::{HetznerCloudState, State, StatePaths, Write};
use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target::{hetzner_token, lock_store};
use crate::target_ref::TargetRef;

use super::{
    build_default_firewall_spec, default_server_spec_stub, is_apprafter_labelled,
    resolve_ssh_key_spec, validate_provider_id, DEFAULT_CLUSTER_NAME, DEFAULT_NETWORK_IP_RANGE,
    DEFAULT_NETWORK_ZONE, DEFAULT_OS_IMAGE, DEFAULT_REGION, DEFAULT_SUBNET_IP_RANGE,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyRequest {
    pub server_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoApply {
    UnsupportedProvider { provider: String },
    MissingCredentials { target: String },
    MissingServerType { target: String },
    InvalidSshKey { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyPayload {
    pub target: TargetRef,
    pub cluster_name: String,
    pub region: String,
    pub server_type: Option<String>,
    pub cloudflare_origin: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ApplyPrepared {
    Ready {
        target: String,
        cluster_name: String,
        region: String,
        server_type: Option<String>,
        cloudflare_origin: bool,
        already_provisioned: bool,
        plan: Box<Plan<ApplyPayload>>,
    },
    Refused {
        why: NoApply,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ApplyExecuted {
    pub cluster_name: String,
    pub region: String,
    pub server_id: Option<u64>,
    pub server_name: Option<String>,
    pub server_type: Option<String>,
    pub actions_applied: usize,
    pub network_id: Option<u64>,
    pub firewall_id: Option<u64>,
    pub ssh_key_count: usize,
}

pub fn apply_prepare(
    ctx: &Context,
    target: &TargetRef,
    req: ApplyRequest,
    cancel: &CancellationToken,
) -> CoreResult<ApplyPrepared> {
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;

    let config = load_target_config(&ctx.store(), target.name())?;
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let state = State::load_or_default(&paths)?;

    let provider_id = state
        .provider
        .clone()
        .unwrap_or_else(|| config.provider.clone());
    if validate_provider_id(&provider_id).is_err() {
        return Ok(ApplyPrepared::Refused {
            why: NoApply::UnsupportedProvider {
                provider: provider_id,
            },
        });
    }

    if hetzner_token(ctx, target).is_err() {
        return Ok(ApplyPrepared::Refused {
            why: NoApply::MissingCredentials {
                target: target.name().to_string(),
            },
        });
    }

    let cluster_name = state
        .cluster_name
        .clone()
        .or_else(|| config.cluster_name.clone())
        .unwrap_or_else(|| DEFAULT_CLUSTER_NAME.to_string());

    if let Err(err) = resolve_ssh_key_spec(ctx, &config, &cluster_name) {
        return Ok(ApplyPrepared::Refused {
            why: NoApply::InvalidSshKey {
                message: err.to_string(),
            },
        });
    }

    let region = resolve_precedence(
        None,
        None,
        state.region.as_deref(),
        config.region.as_deref(),
        None,
    )
    .unwrap_or_else(|| DEFAULT_REGION.to_string());

    let state_server_type = state
        .hetzner_cloud
        .as_ref()
        .and_then(|h| h.server_type.clone());
    let flag_type = req
        .server_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let server_type = resolve_precedence(
        flag_type,
        None,
        state_server_type.as_deref(),
        config.server_type.as_deref(),
        None,
    );
    let already_provisioned = state.hetzner_cloud.is_some();
    if !already_provisioned && server_type.is_none() {
        return Ok(ApplyPrepared::Refused {
            why: NoApply::MissingServerType {
                target: target.name().to_string(),
            },
        });
    }

    let cloudflare_origin = config
        .firewall
        .as_ref()
        .map(|f| f.cloudflare_origin)
        .unwrap_or(false);

    let action = if already_provisioned {
        ChangeAction::Update
    } else {
        ChangeAction::Create
    };
    let mut changes = vec![
        PlannedChange {
            kind: "Server".into(),
            object: cluster_name.clone(),
            action,
            detail: Some(match &server_type {
                Some(sku) => format!("type {sku} in {region}"),
                None => format!("reconcile existing server in {region}"),
            }),
        },
        PlannedChange {
            kind: "Network".into(),
            object: format!("{cluster_name}-net"),
            action,
            detail: Some(format!(
                "{DEFAULT_NETWORK_IP_RANGE} ({DEFAULT_NETWORK_ZONE})"
            )),
        },
        PlannedChange {
            kind: "Firewall".into(),
            object: format!("{cluster_name}-fw"),
            action,
            detail: Some(if cloudflare_origin {
                "ports 22/6443 open, 80/443 restricted to Cloudflare CIDRs".into()
            } else {
                "ports 22/6443/80/443 TCP, 51820 UDP, ICMP".into()
            }),
        },
    ];
    if let Some(ssh_path) = config.ssh_key_path.as_ref() {
        changes.push(PlannedChange {
            kind: "SshKey".into(),
            object: format!("{cluster_name}-key"),
            action,
            detail: Some(ssh_path.display().to_string()),
        });
    }

    let plan = Plan {
        class: PlanClass::Bounded,
        title: if already_provisioned {
            format!("Reconcile infrastructure on {}", target.name())
        } else {
            format!("Provision infrastructure for {}", target.name())
        },
        changes,
        payload: ApplyPayload {
            target: target.clone(),
            cluster_name: cluster_name.clone(),
            region: region.clone(),
            server_type: server_type.clone(),
            cloudflare_origin,
        },
    };

    Ok(ApplyPrepared::Ready {
        target: target.name().to_string(),
        cluster_name,
        region,
        server_type,
        cloudflare_origin,
        already_provisioned,
        plan: Box::new(plan),
    })
}

pub fn apply_execute(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<ApplyPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<ApplyExecuted> {
    apply_execute_with(ctx, target, plan, &UreqCloudflareIpSource, reporter, cancel)
}

pub fn apply_execute_with(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<ApplyPayload>,
    cf_source: &dyn CloudflareIpSource,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<ApplyExecuted> {
    if &plan.payload.target != target {
        return Err(CoreError::Cli(CliError::Other(format!(
            "apply plan belongs to target `{}`, not `{}`",
            plan.payload.target.name(),
            target.name()
        ))));
    }
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;

    let ApplyPayload {
        target: _,
        cluster_name,
        region,
        server_type,
        cloudflare_origin,
    } = plan.payload;

    let config = load_target_config(&ctx.store(), target.name())?;
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let early_state = State::load_or_default(&paths)?;
    let existing_server_id = early_state.hetzner_cloud.as_ref().map(|h| h.server_id);
    let token = hetzner_token(ctx, target)?;
    let ssh_keys = resolve_ssh_key_spec(ctx, &config, &cluster_name)?;

    reporter.report(Event::Stage {
        index: 1,
        total: 3,
        title: "Preparing Hetzner Cloud specifications".into(),
    });
    let cf_ips = if cloudflare_origin {
        Some(cli_providers::fetch_cloudflare_ips(&CfRef(cf_source))?)
    } else {
        None
    };
    cancel.check()?;

    let firewall = build_default_firewall_spec(&cluster_name, cf_ips.as_deref());
    let network = NetworkSpec {
        name: format!("{cluster_name}-net"),
        ip_range: DEFAULT_NETWORK_IP_RANGE.to_string(),
        subnet_ip_range: DEFAULT_SUBNET_IP_RANGE.to_string(),
        network_zone: DEFAULT_NETWORK_ZONE.to_string(),
    };
    let swap_eligible = !ctx.overrides().skip_node_swap;
    let user_data = build_k3s_user_data(&K3sBootstrapOptions {
        swap_eligible,
        ..Default::default()
    });
    let server_spec = ServerSpec {
        name: cluster_name.clone(),
        server_type: server_type.clone(),
        image: DEFAULT_OS_IMAGE.to_string(),
        location: region.clone(),
        labels: BTreeMap::new(),
        user_data: Some(user_data),
    };

    let provider = HetznerCloudProvider {
        client: ctx.hetzner_client(&token),
        spec: server_spec,
        ssh_keys,
        networks: vec![network],
        firewalls: vec![firewall],
        floating_ips: Vec::new(),
    };

    reporter.report(Event::Stage {
        index: 2,
        total: 3,
        title: format!("Applying Hetzner Cloud resources ({cluster_name})"),
    });
    let outcome = provider.apply()?;
    cancel.check()?;

    reporter.report(Event::Stage {
        index: 3,
        total: 3,
        title: "Recording cluster state".into(),
    });
    let live_servers = provider.client.list_servers()?.servers;
    let live_keys = provider.client.list_ssh_keys()?.ssh_keys;
    let live_nets = provider.client.list_networks()?.networks;
    let live_fws = provider.client.list_firewalls()?.firewalls;
    let live_fips = provider.client.list_floating_ips()?.floating_ips;

    let live_server = live_servers.iter().find(|s| s.name == cluster_name);
    let key_ids: Vec<u64> = live_keys
        .iter()
        .filter(|k| is_apprafter_labelled(&k.labels))
        .map(|k| k.id)
        .collect();
    let net_id = live_nets
        .iter()
        .find(|n| is_apprafter_labelled(&n.labels))
        .map(|n| n.id);
    let fw_id = live_fws
        .iter()
        .find(|f| is_apprafter_labelled(&f.labels))
        .map(|f| f.id);
    let fip_ids: Vec<u64> = live_fips
        .iter()
        .filter(|f| is_apprafter_labelled(&f.labels))
        .map(|f| f.id)
        .collect();

    let seeds_provider = config.provider.clone();
    let live_state = live_server.map(|s| HetznerCloudState {
        server_id: s.id,
        server_name: s.name.clone(),
        server_type: s.server_type.as_ref().map(|st| st.name.clone()),
        ssh_key_ids: key_ids.clone(),
        network_id: net_id,
        firewall_id: fw_id,
        floating_ip_ids: fip_ids,
        kubeconfig_yaml: None,
        kubeconfig_age: None,
        argocd_admin_password_age: None,
        kubeconfig_sealed_to: None,
        argocd_admin_password_sealed_to: None,
    });

    let held = lock_store(ctx, reporter)?;
    let mut recorded_server_type = server_type.clone();
    State::update(&paths, &held, |state| {
        if state.provider.is_none() {
            state.provider = Some(seeds_provider);
        }
        if state.cluster_name.is_none() {
            state.cluster_name = Some(cluster_name.clone());
        }
        if state.region.is_none() {
            state.region = Some(region.clone());
        }
        if let Some(mut fresh) = live_state {
            let existing = state.hetzner_cloud.as_ref();
            if let Some(fact) = existing.and_then(|h| h.server_type.clone()) {
                fresh.server_type = Some(fact);
            }
            if existing.is_none_or(|h| h.server_id == fresh.server_id) {
                fresh.carry_caches_from(existing);
            }
            recorded_server_type = fresh.server_type.clone();
            state.hetzner_cloud = Some(fresh);
        }
        Ok::<_, CliError>(Write::Save)
    })?;

    if existing_server_id.is_none() {
        if let Some(s) = live_server {
            adopt_backfill(ctx, target.name(), &live_servers, s.id, true);
        }
    } else if let Some(sid) = existing_server_id {
        adopt_backfill(ctx, target.name(), &live_servers, sid, false);
    }

    Ok(ApplyExecuted {
        cluster_name,
        region,
        server_id: live_server.map(|s| s.id),
        server_name: live_server.map(|s| s.name.clone()),
        server_type: recorded_server_type,
        actions_applied: outcome.applied,
        network_id: net_id,
        firewall_id: fw_id,
        ssh_key_count: key_ids.len(),
    })
}

fn adopt_backfill(
    ctx: &Context,
    target_name: &str,
    live_servers: &[Server],
    server_id: u64,
    overwrite: bool,
) {
    let BackfillOutcome::Adopt {
        server_type,
        region,
    } = backfill_from(live_servers, server_id)
    else {
        return;
    };
    if let Ok(mut cfg) = load_target_config(&ctx.store(), target_name) {
        let mut changed = false;
        if let Some(sku) = server_type {
            if overwrite || cfg.server_type.is_none() {
                cfg.server_type = Some(sku);
                changed = true;
            }
        }
        if let Some(reg) = region {
            if overwrite || cfg.region.is_none() {
                cfg.region = Some(reg);
                changed = true;
            }
        }
        if changed {
            let _ = save_target_config(&ctx.store(), target_name, &cfg);
        }
    }
}

struct CfRef<'a>(&'a dyn CloudflareIpSource);

impl CloudflareIpSource for CfRef<'_> {
    fn get(&self, url: &str) -> CliResult<String> {
        self.0.get(url)
    }
}

/// Silence dead-code warning on stub builder used by destroy/bootstrap helpers.
pub(crate) fn _use_stub() -> ServerSpec {
    default_server_spec_stub(DEFAULT_CLUSTER_NAME.into(), DEFAULT_REGION.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::CollectReporter;
    use crate::target::testkit;
    use mockito::Server as MockServer;

    fn mock_hcloud_apply(s: &mut MockServer, token: &str) -> Vec<mockito::Mock> {
        vec![
            testkit::route(s, "/v1/server_types", 200, testkit::SERVER_TYPES, token).create(),
            testkit::route(s, "/v1/ssh_keys", 200, r#"{"ssh_keys":[]}"#, token).create(),
            s.mock("GET", "/v1/servers")
                .with_status(200)
                .with_header("content-type", "application/json")
                .with_body(r#"{"servers":[]}"#)
                .expect(1)
                .create(),
            testkit::route(s, "/v1/networks", 200, r#"{"networks":[]}"#, token).create(),
            testkit::route(s, "/v1/firewalls", 200, r#"{"firewalls":[]}"#, token).create(),
            testkit::route(s, "/v1/floating_ips", 200, r#"{"floating_ips":[]}"#, token).create(),
            s.mock("POST", "/v1/networks")
                .with_status(201)
                .with_header("content-type", "application/json")
                .with_body(r#"{"network":{"id":10,"name":"platform-1-net","ip_range":"10.0.0.0/16","subnets":[],"servers":[],"labels":{"apprafter":"true"}}}"#)
                .create(),
            s.mock("POST", "/v1/firewalls")
                .with_status(201)
                .with_header("content-type", "application/json")
                .with_body(r#"{"firewall":{"id":20,"name":"platform-1-fw","rules":[],"applied_to":[],"labels":{"apprafter":"true"}}}"#)
                .create(),
            s.mock("POST", "/v1/servers")
                .with_status(201)
                .with_header("content-type", "application/json")
                .with_body(r#"{"server":{"id":42,"name":"platform-1","status":"initializing","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"server_type":{"id":104,"name":"cx22"},"datacenter":{"name":"nbg1-dc3","location":{"name":"nbg1"}},"labels":{"apprafter":"true"}},"action":null}"#)
                .create(),
            s.mock("GET", "/v1/servers")
                .with_status(200)
                .with_header("content-type", "application/json")
                .with_body(r#"{"servers":[{"id":42,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"server_type":{"id":104,"name":"cx22"},"datacenter":{"name":"nbg1-dc3","location":{"name":"nbg1"}},"labels":{"apprafter":"true"}}]}"#)
                .create(),
        ]
    }

    #[test]
    fn apply_prepare_requires_server_type_when_unprovisioned() {
        let (_d, ctx) = testkit::store(&["prod"], Some("prod"));
        let target = TargetRef::named(&ctx, "prod").unwrap();
        let prep = apply_prepare(
            &ctx,
            &target,
            ApplyRequest::default(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(
            prep,
            ApplyPrepared::Refused {
                why: NoApply::MissingServerType {
                    target: "prod".into()
                }
            }
        );
    }

    #[test]
    fn apply_execute_provisions_and_records_state_under_lock() {
        let mut s = MockServer::new();
        let _mocks = mock_hcloud_apply(&mut s, testkit::TOKEN_A);
        let (_d, ctx) = testkit::store_at(&["prod"], Some("prod"), &s.url());
        let lock_check = testkit::LockAtRereads::arm(&ctx.store());
        let target = TargetRef::named(&ctx, "prod").unwrap();
        let prep = apply_prepare(
            &ctx,
            &target,
            ApplyRequest {
                server_type: Some("cx22".into()),
            },
            &CancellationToken::new(),
        )
        .unwrap();
        let ApplyPrepared::Ready { plan, .. } = prep else {
            panic!("expected ready plan: {prep:?}");
        };
        let rep = CollectReporter::new();
        let res = apply_execute(&ctx, &target, *plan, &rep, &CancellationToken::new()).unwrap();
        assert_eq!(res.server_id, Some(42));
        assert_eq!(res.server_type.as_deref(), Some("cx22"));
        assert_eq!(res.actions_applied, 3);
        assert_eq!(lock_check.held(), vec![true]);

        let status = super::super::cluster_access_status(&ctx, &target).unwrap();
        assert!(status.provisioned);
        assert_eq!(status.server_id, Some(42));
    }
}
