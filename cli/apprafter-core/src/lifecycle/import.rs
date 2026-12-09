// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Rebuild local `state.json` from live `apprafter=true` Hetzner Cloud resources (`import`).

use cli_core::target::load_target_config;
use cli_core::{CliError, SecretsModeKind};
use cli_providers::hetzner_cloud::HetznerCloudClient;
use cli_state::{HetznerCloudState, State, StatePaths, Write};
use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target::{hetzner_token, lock_store};
use crate::target_ref::TargetRef;

use super::{is_apprafter_labelled, validate_provider_id, DEFAULT_CLUSTER_NAME};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportRequest {
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoImport {
    AlreadyImported { server_id: u64, server_name: String },
    UnsupportedProvider { provider: String },
    MissingCredentials { target: String },
}

#[derive(Debug, Clone)]
pub struct ImportPayload {
    pub target: TargetRef,
    pub provider: String,
    pub cluster_name: String,
    pub region: Option<String>,
    pub snapshot: HetznerCloudState,
    pub force: bool,
}

impl PartialEq for ImportPayload {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target
            && self.provider == other.provider
            && self.cluster_name == other.cluster_name
            && self.region == other.region
            && self.snapshot.server_id == other.snapshot.server_id
            && self.force == other.force
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ImportPrepared {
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
        plan: Box<Plan<ImportPayload>>,
    },
    NothingFound {
        cluster_name: String,
    },
    Refused {
        why: NoImport,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ImportExecuted {
    pub cluster_name: String,
    pub server_id: u64,
    pub server_name: String,
    pub server_type: Option<String>,
    pub network_id: Option<u64>,
    pub firewall_id: Option<u64>,
    pub ssh_key_count: usize,
    pub floating_ip_count: usize,
    pub moved_corrupt_state: Option<String>,
}

pub fn import_prepare(
    ctx: &Context,
    target: &TargetRef,
    req: ImportRequest,
    cancel: &CancellationToken,
) -> CoreResult<ImportPrepared> {
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;

    let config = load_target_config(&ctx.store(), target.name())?;
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let (state, unreadable_state) = match State::load_or_default(&paths) {
        Ok(s) => (s, false),
        Err(_) if req.force => (State::default(), true),
        Err(e) => return Err(e.into()),
    };

    let provider_id = state
        .provider
        .clone()
        .unwrap_or_else(|| config.provider.clone());
    if validate_provider_id(&provider_id).is_err() {
        return Ok(ImportPrepared::Refused {
            why: NoImport::UnsupportedProvider {
                provider: provider_id,
            },
        });
    }
    if let Some(existing) = state.hetzner_cloud.as_ref().filter(|_| !req.force) {
        return Ok(ImportPrepared::Refused {
            why: NoImport::AlreadyImported {
                server_id: existing.server_id,
                server_name: existing.server_name.clone(),
            },
        });
    }
    let Ok(token) = hetzner_token(ctx, target) else {
        return Ok(ImportPrepared::Refused {
            why: NoImport::MissingCredentials {
                target: target.name().to_string(),
            },
        });
    };

    let cluster_name = state
        .cluster_name
        .clone()
        .or_else(|| config.cluster_name.clone())
        .unwrap_or_else(|| DEFAULT_CLUSTER_NAME.to_string());
    let region = state.region.clone().or(config.region);

    let client = ctx.hetzner_client(&token);
    let Some(snapshot) = build_snapshot(&client, &cluster_name)? else {
        return Ok(ImportPrepared::NothingFound { cluster_name });
    };
    cancel.check()?;

    let server_id = snapshot.server_id;
    let server_name = snapshot.server_name.clone();
    let server_type = snapshot.server_type.clone();
    let network_id = snapshot.network_id;
    let firewall_id = snapshot.firewall_id;
    let ssh_key_count = snapshot.ssh_key_ids.len();
    let floating_ip_count = snapshot.floating_ip_ids.len();
    let replacing_existing = state.hetzner_cloud.is_some();

    let action = if replacing_existing || unreadable_state {
        ChangeAction::Replace
    } else {
        ChangeAction::Create
    };
    let mut changes = vec![PlannedChange {
        kind: "LocalState".into(),
        object: format!("state/{}/state.json", target.name()),
        action,
        detail: Some(format!(
            "record live server `{server_name}` (id {server_id})"
        )),
    }];
    if let Some(nid) = network_id {
        changes.push(PlannedChange {
            kind: "Network".into(),
            object: format!("network/{nid}"),
            action: ChangeAction::Keep,
            detail: None,
        });
    }
    if let Some(fid) = firewall_id {
        changes.push(PlannedChange {
            kind: "Firewall".into(),
            object: format!("firewall/{fid}"),
            action: ChangeAction::Keep,
            detail: None,
        });
    }

    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Import live cluster state for {}", target.name()),
        changes,
        payload: ImportPayload {
            target: target.clone(),
            provider: provider_id,
            cluster_name: cluster_name.clone(),
            region,
            snapshot,
            force: req.force,
        },
    };

    Ok(ImportPrepared::Ready {
        target: target.name().to_string(),
        cluster_name,
        server_id,
        server_name,
        server_type,
        network_id,
        firewall_id,
        ssh_key_count,
        floating_ip_count,
        replacing_existing,
        unreadable_state,
        plan: Box::new(plan),
    })
}

pub fn import_execute(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<ImportPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<ImportExecuted> {
    if &plan.payload.target != target {
        return Err(CoreError::Cli(CliError::Other(format!(
            "import plan belongs to target `{}`, not `{}`",
            plan.payload.target.name(),
            target.name()
        ))));
    }
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;

    let ImportPayload {
        target: _,
        provider,
        cluster_name,
        region,
        snapshot,
        force,
    } = plan.payload;

    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    reporter.report(Event::Stage {
        index: 1,
        total: 1,
        title: format!("Writing imported state for {}", target.name()),
    });
    let held = lock_store(ctx, reporter)?;
    let _mode_unused = SecretsModeKind::Files;

    let server_id = snapshot.server_id;
    let server_name = snapshot.server_name.clone();
    let server_type = snapshot.server_type.clone();
    let network_id = snapshot.network_id;
    let firewall_id = snapshot.firewall_id;
    let ssh_key_count = snapshot.ssh_key_ids.len();
    let floating_ip_count = snapshot.floating_ip_ids.len();

    let cluster_for_state = cluster_name.clone();
    let change = move |state: &mut State| {
        if let Some(existing) = state.hetzner_cloud.as_ref() {
            if !force {
                return Err(CliError::Other(format!(
                    "state already contains hetzner_cloud (`{}`, id {}); pass force to overwrite",
                    existing.server_name, existing.server_id
                )));
            }
        }
        if state.provider.is_none() {
            state.provider = Some(provider);
        }
        if state.cluster_name.is_none() {
            state.cluster_name = Some(cluster_for_state);
        }
        if state.region.is_none() {
            state.region = region;
        }
        let mut rebuilt = snapshot;
        rebuilt.carry_caches_from(
            state
                .hetzner_cloud
                .as_ref()
                .filter(|recorded| recorded.server_id == server_id),
        );
        state.hetzner_cloud = Some(rebuilt);
        Ok(Write::Save)
    };

    let moved_corrupt_state = if force {
        let (_, moved) = State::update_recovering(&paths, &held, change)?;
        moved.map(|p| p.display().to_string())
    } else {
        State::update(&paths, &held, change)?;
        None
    };

    Ok(ImportExecuted {
        cluster_name,
        server_id,
        server_name,
        server_type,
        network_id,
        firewall_id,
        ssh_key_count,
        floating_ip_count,
        moved_corrupt_state,
    })
}

fn build_snapshot(
    client: &HetznerCloudClient,
    cluster: &str,
) -> CoreResult<Option<HetznerCloudState>> {
    let servers = client.list_servers()?;
    let Some(server) = servers
        .servers
        .into_iter()
        .find(|s| s.name == cluster && is_apprafter_labelled(&s.labels))
    else {
        return Ok(None);
    };

    let ssh_key_ids: Vec<u64> = client
        .list_ssh_keys()?
        .ssh_keys
        .into_iter()
        .filter(|k| is_apprafter_labelled(&k.labels))
        .map(|k| k.id)
        .collect();
    let network_id: Option<u64> = client
        .list_networks()?
        .networks
        .into_iter()
        .find(|n| is_apprafter_labelled(&n.labels))
        .map(|n| n.id);
    let firewall_id: Option<u64> = client
        .list_firewalls()?
        .firewalls
        .into_iter()
        .find(|f| is_apprafter_labelled(&f.labels))
        .map(|f| f.id);
    let floating_ip_ids: Vec<u64> = client
        .list_floating_ips()?
        .floating_ips
        .into_iter()
        .filter(|f| is_apprafter_labelled(&f.labels))
        .map(|f| f.id)
        .collect();

    Ok(Some(HetznerCloudState {
        server_id: server.id,
        server_name: server.name,
        server_type: server.server_type.as_ref().map(|st| st.name.clone()),
        ssh_key_ids,
        network_id,
        firewall_id,
        floating_ip_ids,
        kubeconfig_yaml: None,
        kubeconfig_age: None,
        argocd_admin_password_age: None,
        kubeconfig_sealed_to: None,
        argocd_admin_password_sealed_to: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::CollectReporter;
    use crate::target::testkit;
    use mockito::Server as MockServer;

    #[test]
    fn import_prepare_and_execute_rebuilds_state_and_handles_missing() {
        let mut s = MockServer::new();
        let _m = [
            testkit::route(
                &mut s,
                "/v1/servers",
                200,
                r#"{"servers":[{"id":99,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"server_type":{"id":104,"name":"cx22"},"labels":{"apprafter":"true"}}]}"#,
                testkit::TOKEN_A,
            )
            .create(),
            testkit::route(&mut s, "/v1/ssh_keys", 200, r#"{"ssh_keys":[{"id":7,"name":"platform-1-key","fingerprint":"00:11:22:33","public_key":"ssh-ed25519 AAAA","labels":{"apprafter":"true"}}]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/networks", 200, r#"{"networks":[{"id":12,"name":"platform-1-net","ip_range":"10.0.0.0/16","subnets":[],"servers":[],"labels":{"apprafter":"true"}}]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/firewalls", 200, r#"{"firewalls":[{"id":13,"name":"platform-1-fw","rules":[],"applied_to":[],"labels":{"apprafter":"true"}}]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/floating_ips", 200, r#"{"floating_ips":[]}"#, testkit::TOKEN_A).create(),
        ];

        let (_d, ctx) = testkit::store_at(&["prod"], Some("prod"), &s.url());
        let lock_check = testkit::LockAtRereads::arm(&ctx.store());
        let target = TargetRef::named(&ctx, "prod").unwrap();
        let prep = import_prepare(
            &ctx,
            &target,
            ImportRequest { force: false },
            &CancellationToken::new(),
        )
        .unwrap();
        let ImportPrepared::Ready {
            plan, server_id, ..
        } = prep
        else {
            panic!("expected ready import plan: {prep:?}");
        };
        assert_eq!(server_id, 99);
        let res = import_execute(
            &ctx,
            &target,
            *plan,
            &CollectReporter::new(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(res.server_id, 99);
        assert_eq!(res.network_id, Some(12));
        assert_eq!(res.firewall_id, Some(13));
        assert_eq!(res.ssh_key_count, 1);
        assert_eq!(lock_check.held(), vec![true]);
    }
}
