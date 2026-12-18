// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Project-wide Hetzner Cloud infrastructure destruction (`destroy`).

use cli_core::target::load_target_config;
use cli_core::CliError;
use cli_providers::hetzner_cloud::HetznerCloudProvider;
use cli_providers::Provider;
use cli_state::{State, StatePaths, Write};
use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target::{hetzner_token, lock_store};
use crate::target_ref::TargetRef;

use super::{
    default_server_spec_stub, is_apprafter_labelled, validate_provider_id, DEFAULT_CLUSTER_NAME,
    DEFAULT_REGION,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DestroyResourceSummary {
    pub kind: String,
    pub name: String,
    pub id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoDestroy {
    UnsupportedProvider { provider: String },
    MissingCredentials { target: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestroyPayload {
    pub target: TargetRef,
    pub cluster_name: String,
    pub region: String,
    pub expected_resources: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DestroyPrepared {
    Ready {
        target: String,
        cluster_name: String,
        resources: Vec<DestroyResourceSummary>,
        clears_local_state: bool,
        plan: Box<Plan<DestroyPayload>>,
    },
    NothingToDestroy {
        target: String,
    },
    Refused {
        why: NoDestroy,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DestroyExecuted {
    pub target: String,
    pub destroyed_count: usize,
    pub local_state_cleared: bool,
}

/// Inspect live `apprafter=true` Hetzner Cloud resources across the whole provider project and
/// build a `PlanClass::Destructive` plan before any cloud deletion occurs.
pub fn destroy_prepare(
    ctx: &Context,
    target: &TargetRef,
    cancel: &CancellationToken,
) -> CoreResult<DestroyPrepared> {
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
        return Ok(DestroyPrepared::Refused {
            why: NoDestroy::UnsupportedProvider {
                provider: provider_id,
            },
        });
    }

    let Ok(token) = hetzner_token(ctx, target) else {
        return Ok(DestroyPrepared::Refused {
            why: NoDestroy::MissingCredentials {
                target: target.name().to_string(),
            },
        });
    };

    let cluster_name = state
        .cluster_name
        .clone()
        .or_else(|| config.cluster_name.clone())
        .unwrap_or_else(|| DEFAULT_CLUSTER_NAME.to_string());
    let region = state
        .region
        .clone()
        .or(config.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string());

    let client = ctx.hetzner_client(&token);
    let mut resources = Vec::new();
    for s in client.list_servers()?.servers {
        if is_apprafter_labelled(&s.labels) {
            resources.push(DestroyResourceSummary {
                kind: "Server".into(),
                name: s.name,
                id: s.id,
            });
        }
    }
    for fip in client.list_floating_ips()?.floating_ips {
        if is_apprafter_labelled(&fip.labels) {
            resources.push(DestroyResourceSummary {
                kind: "FloatingIP".into(),
                name: fip
                    .name
                    .unwrap_or_else(|| format!("floating-ip-{}", fip.id)),
                id: fip.id,
            });
        }
    }
    for fw in client.list_firewalls()?.firewalls {
        if is_apprafter_labelled(&fw.labels) {
            resources.push(DestroyResourceSummary {
                kind: "Firewall".into(),
                name: fw.name,
                id: fw.id,
            });
        }
    }
    for net in client.list_networks()?.networks {
        if is_apprafter_labelled(&net.labels) {
            resources.push(DestroyResourceSummary {
                kind: "Network".into(),
                name: net.name,
                id: net.id,
            });
        }
    }
    for key in client.list_ssh_keys()?.ssh_keys {
        if is_apprafter_labelled(&key.labels) {
            resources.push(DestroyResourceSummary {
                kind: "SshKey".into(),
                name: key.name,
                id: key.id,
            });
        }
    }
    cancel.check()?;

    let clears_local_state = state.hetzner_cloud.is_some();
    if resources.is_empty() && !clears_local_state {
        return Ok(DestroyPrepared::NothingToDestroy {
            target: target.name().to_string(),
        });
    }

    let mut changes: Vec<PlannedChange> = resources
        .iter()
        .map(|r| PlannedChange {
            kind: r.kind.clone(),
            object: format!("{} (id {})", r.name, r.id),
            action: ChangeAction::Delete,
            detail: Some("labelled apprafter=true in Hetzner Cloud project".into()),
        })
        .collect();
    if clears_local_state {
        changes.push(PlannedChange {
            kind: "LocalState".into(),
            object: format!("state/{}/state.json", target.name()),
            action: ChangeAction::Delete,
            detail: Some("clear hetzner_cloud record and cached cluster credentials".into()),
        });
    }

    let plan = Plan {
        class: PlanClass::Destructive,
        title: format!(
            "Destroy all apprafter=true Hetzner Cloud resources ({})",
            target.name()
        ),
        changes,
        payload: DestroyPayload {
            target: target.clone(),
            cluster_name: cluster_name.clone(),
            region,
            expected_resources: resources.len(),
        },
    };

    Ok(DestroyPrepared::Ready {
        target: target.name().to_string(),
        cluster_name,
        resources,
        clears_local_state,
        plan: Box::new(plan),
    })
}

pub fn destroy_execute(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<DestroyPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<DestroyExecuted> {
    if &plan.payload.target != target {
        return Err(CoreError::Cli(CliError::Other(format!(
            "destroy plan belongs to target `{}`, not `{}`",
            plan.payload.target.name(),
            target.name()
        ))));
    }
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;

    let DestroyPayload {
        target: _,
        cluster_name,
        region,
        expected_resources: _,
    } = plan.payload;

    let token = hetzner_token(ctx, target)?;
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());

    reporter.report(Event::Stage {
        index: 1,
        total: 2,
        title: "Deleting all apprafter=true Hetzner Cloud resources".into(),
    });
    let provider = HetznerCloudProvider {
        client: ctx.hetzner_client(&token),
        spec: default_server_spec_stub(cluster_name, region),
        ssh_keys: Vec::new(),
        networks: Vec::new(),
        firewalls: Vec::new(),
        floating_ips: Vec::new(),
    };
    let outcome = provider.destroy()?;
    cancel.check()?;

    reporter.report(Event::Stage {
        index: 2,
        total: 2,
        title: "Clearing local cluster record and known_hosts".into(),
    });
    let held = lock_store(ctx, reporter)?;
    let mut cleared = false;
    State::update(&paths, &held, |state| {
        if state.hetzner_cloud.is_some() {
            cleared = true;
        }
        state.hetzner_cloud = None;
        Ok::<_, CliError>(Write::Save)
    })?;
    let kh = paths.known_hosts_file();
    if kh.exists() {
        let _ = std::fs::remove_file(&kh);
    }

    Ok(DestroyExecuted {
        target: target.name().to_string(),
        destroyed_count: outcome.destroyed,
        local_state_cleared: cleared,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::CollectReporter;
    use crate::target::testkit;
    use mockito::Server as MockServer;

    #[test]
    fn destroy_lists_live_resources_and_clears_state_under_lock() {
        let mut s = MockServer::new();
        let _prepare_mocks = [
            s.mock("GET", "/v1/servers")
                .with_status(200)
                .with_header("content-type", "application/json")
                .with_body(r#"{"servers":[{"id":42,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"labels":{"apprafter":"true"}}]}"#)
                .expect(1)
                .create(),
            testkit::route(&mut s, "/v1/floating_ips", 200, r#"{"floating_ips":[]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/firewalls", 200, r#"{"firewalls":[]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/networks", 200, r#"{"networks":[]}"#, testkit::TOKEN_A).create(),
            testkit::route(&mut s, "/v1/ssh_keys", 200, r#"{"ssh_keys":[]}"#, testkit::TOKEN_A).create(),
        ];

        let (_d, ctx) = testkit::store_at(&["prod"], Some("prod"), &s.url());
        testkit::seed_server(&ctx, "prod", 42, "platform-1", Some("cx22"));
        let lock_check = testkit::LockAtRereads::arm(&ctx.store());
        let target = TargetRef::named(&ctx, "prod").unwrap();

        let prep = destroy_prepare(&ctx, &target, &CancellationToken::new()).unwrap();
        let DestroyPrepared::Ready {
            resources,
            clears_local_state,
            plan,
            ..
        } = prep
        else {
            panic!("expected ready destroy plan: {prep:?}");
        };
        assert_eq!(plan.class, PlanClass::Destructive);
        assert!(clears_local_state);
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].id, 42);

        let _exec_mocks = [
            s.mock("GET", "/v1/servers")
                .with_status(200)
                .with_header("content-type", "application/json")
                .with_body(r#"{"servers":[{"id":42,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"labels":{"apprafter":"true"}}]}"#)
                .expect(1)
                .create(),
            s.mock("DELETE", "/v1/servers/42")
                .with_status(204)
                .expect(1)
                .create(),
            s.mock("GET", "/v1/servers")
                .with_status(200)
                .with_header("content-type", "application/json")
                .with_body(r#"{"servers":[]}"#)
                .create(),
        ];

        let res = destroy_execute(
            &ctx,
            &target,
            *plan,
            &CollectReporter::new(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(res.destroyed_count, 1);
        assert!(res.local_state_cleared);
        assert_eq!(lock_check.held(), vec![true]);
        assert!(
            !super::super::cluster_access_status(&ctx, &target)
                .unwrap()
                .provisioned
        );
    }
}
