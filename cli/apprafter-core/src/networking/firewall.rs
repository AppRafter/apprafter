// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `target ip` read wrapper + `target firewall cloudflare-origin enable|disable` (D.9):
//! saves the toggle under the target store lock first, best-effort merge-patches
//! `PlatformStack/default` (`spec.firewall.cloudflareOrigin`), resolves `{cluster}-fw`
//! owned by `apprafter=true`, fetches Cloudflare CIDRs ONLY when enabling, and pushes
//! the complete Hetzner Cloud firewall rule set restricting tcp/80+443.

use cli_core::target::{load_target_config, save_target_config, FirewallConfig};
use cli_core::{CliError, Result as CliResult};
use cli_providers::hetzner_cloud::{
    rule_spec_to_wire, Firewall, FirewallRule, FirewallRuleSpec, APPRAFTER_LABEL,
    APPRAFTER_LABEL_VALUE,
};
use cli_providers::{fetch_cloudflare_ips, CloudflareIpSource};
use cli_state::{State, StatePaths};
use serde::Serialize;
use serde_json::json;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::KubeDataApplied;
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::redact::redact_diagnostic;
use crate::target::{hetzner_token, lock_store_if_present, public_address};
use crate::target_ref::TargetRef;

const DEFAULT_CLUSTER_NAME: &str = "platform-1";
const DEFAULT_INGRESS_PORTS_TCP: &[&str] = &["22", "6443", "80", "443"];
const DEFAULT_INGRESS_PORTS_UDP: &[&str] = &["51820"];
const DEFAULT_INGRESS_SOURCES: &[&str] = &["0.0.0.0/0", "::/0"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TargetPublicIpState {
    Ready {
        server_id: u64,
        ipv4: Option<String>,
        ipv6: Option<String>,
    },
    NotProvisioned,
    ServerMissing {
        server_id: u64,
    },
    MissingCredentials,
    ProviderError {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TargetPublicIpReport {
    pub local_cloudflare_origin: bool,
    pub state: TargetPublicIpState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoFirewallToggle {
    MissingCredentials { target: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirewallTogglePayload {
    pub target: TargetRef,
    pub enable: bool,
    pub cluster_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum FirewallTogglePrepared {
    Ready {
        enable: bool,
        cluster_name: String,
        plan: Box<Plan<FirewallTogglePayload>>,
    },
    Refused {
        why: NoFirewallToggle,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum FirewallToggleOutcome {
    Reconciled {
        enable: bool,
        cluster_name: String,
        firewall_name: String,
        cluster_recorded: bool,
        cluster_warning: Option<String>,
    },
    SavedPendingFirewall {
        enable: bool,
        cluster_name: String,
        firewall_name: String,
        cluster_recorded: bool,
        cluster_warning: Option<String>,
    },
    ProviderFailed {
        message: String,
        local_saved: bool,
        cluster_warning: Option<String>,
    },
    WrongTarget {
        expected: String,
        carried: String,
    },
}

/// Alias kept for public re-export clarity.
pub type FirewallToggleExecuted = FirewallToggleOutcome;
pub type FirewallApplied = FirewallToggleOutcome;

pub fn local_cloudflare_origin_setting(ctx: &Context, target: &TargetRef) -> CoreResult<bool> {
    let config = load_target_config(&ctx.store(), target.name())?;
    Ok(config.firewall.is_some_and(|f| f.cloudflare_origin))
}

/// Read public IPv4/IPv6 for the Networking header without failing the entire tab on unprovisioned/offline targets.
pub fn public_ip_read(
    ctx: &Context,
    target: &TargetRef,
    cancel: &CancellationToken,
) -> CoreResult<TargetPublicIpReport> {
    let local_cloudflare_origin = local_cloudflare_origin_setting(ctx, target)?;
    let state = match public_address(ctx, target, cancel) {
        Ok(addr) => TargetPublicIpState::Ready {
            server_id: addr.server_id,
            ipv4: addr.ipv4,
            ipv6: addr.ipv6,
        },
        Err(CoreError::NotProvisioned { .. }) => TargetPublicIpState::NotProvisioned,
        Err(CoreError::ServerMissing { server_id, .. }) => {
            TargetPublicIpState::ServerMissing { server_id }
        }
        Err(CoreError::TokenNotStored { .. }) => TargetPublicIpState::MissingCredentials,
        Err(e @ CoreError::Cli(cli_core::CliError::StoreLocked { .. })) => return Err(e),
        Err(e @ CoreError::Cli(cli_core::CliError::StoreNotPrivate { .. })) => return Err(e),
        Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
        Err(other) => TargetPublicIpState::ProviderError {
            message: redact_diagnostic(&other.to_string()),
        },
    };
    Ok(TargetPublicIpReport {
        local_cloudflare_origin,
        state,
    })
}

fn firewall_name(cluster: &str) -> String {
    format!("{cluster}-fw")
}

fn find_owned_firewall_id(firewalls: &[Firewall], fw_name: &str) -> Option<u64> {
    firewalls
        .iter()
        .find(|f| {
            f.name == fw_name
                && f.labels.get(APPRAFTER_LABEL).map(String::as_str) == Some(APPRAFTER_LABEL_VALUE)
        })
        .map(|f| f.id)
}

fn default_ingress_rules() -> Vec<FirewallRuleSpec> {
    let sources: Vec<String> = DEFAULT_INGRESS_SOURCES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let mut rules: Vec<FirewallRuleSpec> = DEFAULT_INGRESS_PORTS_TCP
        .iter()
        .map(|p| FirewallRuleSpec {
            direction: "in".into(),
            port: Some((*p).to_string()),
            protocol: "tcp".into(),
            source_ips: sources.clone(),
            destination_ips: vec![],
        })
        .collect();
    rules.extend(DEFAULT_INGRESS_PORTS_UDP.iter().map(|p| FirewallRuleSpec {
        direction: "in".into(),
        port: Some((*p).to_string()),
        protocol: "udp".into(),
        source_ips: sources.clone(),
        destination_ips: vec![],
    }));
    rules.push(FirewallRuleSpec {
        direction: "in".into(),
        port: None,
        protocol: "icmp".into(),
        source_ips: sources,
        destination_ips: vec![],
    });
    rules
}

pub(crate) fn build_origin_firewall_rules(cf_ips: Option<&[String]>) -> Vec<FirewallRule> {
    let mut rules = default_ingress_rules();
    if let Some(cf) = cf_ips {
        for r in rules.iter_mut() {
            let is_http =
                r.protocol == "tcp" && matches!(r.port.as_deref(), Some("80") | Some("443"));
            if is_http {
                r.source_ips = cf.to_vec();
            }
        }
    }
    rules.iter().map(rule_spec_to_wire).collect()
}

pub fn prepare_cloudflare_origin(
    ctx: &Context,
    target: &TargetRef,
    enable: bool,
    cancel: &CancellationToken,
) -> CoreResult<FirewallTogglePrepared> {
    cancel.check()?;
    let config = load_target_config(&ctx.store(), target.name())?;
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let state = State::load_or_default(&paths)?;

    match hetzner_token(ctx, target) {
        Ok(_) => {}
        Err(CoreError::TokenNotStored { .. }) => {
            return Ok(FirewallTogglePrepared::Refused {
                why: NoFirewallToggle::MissingCredentials {
                    target: target.name().to_string(),
                },
            });
        }
        Err(e) => return Err(e),
    }

    let cluster_name = state
        .hetzner_cloud
        .as_ref()
        .and_then(|_| None::<String>)
        .or(state.cluster_name.clone())
        .or(config.cluster_name)
        .unwrap_or_else(|| DEFAULT_CLUSTER_NAME.to_string());
    let fw_name = firewall_name(&cluster_name);
    let title = if enable {
        format!("Restrict 80 / 443 to Cloudflare · {fw_name}")
    } else {
        format!("Open 80 / 443 to internet · {fw_name}")
    };
    let detail = if enable {
        "Saves preference in target store, records spec.firewall.cloudflareOrigin=true on PlatformStack, fetches Cloudflare IP ranges, and restricts tcp/80 + tcp/443 (22 & 6443 remain open)."
    } else {
        "Saves preference in target store, records spec.firewall.cloudflareOrigin=false on PlatformStack, and restores 0.0.0.0/0 & ::/0 on tcp/80 + tcp/443."
    };

    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title,
        changes: vec![PlannedChange {
            kind: "Hetzner Firewall + PlatformStack".to_string(),
            object: fw_name,
            action: ChangeAction::Update,
            detail: Some(detail.to_string()),
        }],
        payload: FirewallTogglePayload {
            target: target.clone(),
            enable,
            cluster_name: cluster_name.clone(),
        },
    });
    Ok(FirewallTogglePrepared::Ready {
        enable,
        cluster_name,
        plan,
    })
}

struct ContextCloudflareSource<'a>(&'a Context);

impl CloudflareIpSource for ContextCloudflareSource<'_> {
    fn get(&self, url: &str) -> CliResult<String> {
        let base = self.0.hcloud_base_url();
        let is_loopback = base.starts_with("http://127.0.0.1:")
            || base.starts_with("http://[::1]:")
            || base.starts_with("http://localhost:");
        let target_url = if is_loopback {
            if let Some(rest) = url.strip_prefix("https://www.cloudflare.com") {
                format!("{}/cloudflare{rest}", base.trim_end_matches('/'))
            } else {
                url.to_string()
            }
        } else {
            url.to_string()
        };
        match self
            .0
            .http_agent()
            .get(&target_url)
            .set("Accept", "text/plain")
            .call()
        {
            Ok(resp) => resp
                .into_string()
                .map_err(|e| CliError::Other(format!("read Cloudflare body from {url}: {e}"))),
            Err(ureq::Error::Status(status, _)) => Err(CliError::Other(format!(
                "Cloudflare {url} returned HTTP {status}"
            ))),
            Err(ureq::Error::Transport(t)) => Err(CliError::Other(format!(
                "transport error fetching {url}: {t}"
            ))),
        }
    }
}

pub fn execute_cloudflare_origin(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<FirewallTogglePayload>,
    cancel: &CancellationToken,
) -> CoreResult<FirewallToggleOutcome> {
    let cf_source = ContextCloudflareSource(ctx);
    execute_cloudflare_origin_with(ctx, target, plan, &cf_source, cancel)
}

pub fn execute_cloudflare_origin_with(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<FirewallTogglePayload>,
    cf_source: &impl CloudflareIpSource,
    cancel: &CancellationToken,
) -> CoreResult<FirewallToggleOutcome> {
    cancel.check()?;
    let payload = plan.payload;
    if target.name() != payload.target.name() {
        return Ok(FirewallToggleOutcome::WrongTarget {
            expected: target.name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }

    // 1. Persist locally first under store lock.
    let store = ctx.store();
    let config = {
        let _lock = lock_store_if_present(ctx, &crate::report::NullReporter)?;
        let mut config = load_target_config(&store, target.name())?;
        config.firewall = Some(FirewallConfig {
            cloudflare_origin: payload.enable,
        });
        save_target_config(&store, target.name(), &config)?;
        config
    };

    // 2. Best-effort PlatformStack merge patch so backup snapshots carry intent.
    let (cluster_recorded, cluster_warning) = match ClusterAccess::open(ctx, target, cancel) {
        Ok(access) => {
            let patch = json!({ "spec": { "firewall": { "cloudflareOrigin": payload.enable } } });
            let writes = access
                .kube()
                .networking_writes()
                .expect("ClusterAccess implements KubeNetworkingWrite");
            match writes.merge_patch_platformstack(&patch, cancel) {
                Ok(KubeDataApplied::Applied) => (true, None),
                Ok(KubeDataApplied::Refused { kind }) => (
                    false,
                    Some(format!(
                        "Saved locally, but PlatformStack could not record firewall posture ({kind:?}). Re-run once cluster RBAC permits patching PlatformStack."
                    )),
                ),
                Ok(KubeDataApplied::Unknown) => (
                    false,
                    Some(
                        "Saved locally, but cluster confirmation for PlatformStack patch did not arrive."
                            .to_string(),
                    ),
                ),
                Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
                Err(e) => (
                    false,
                    Some(format!(
                        "Saved locally, but cluster PlatformStack was unreachable ({}). Future backups may not capture origin-firewall intent until re-run.",
                        redact_diagnostic(&e.to_string())
                    )),
                ),
            }
        }
        Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
        Err(e @ CoreError::Cli(cli_core::CliError::StoreLocked { .. })) => return Err(e),
        Err(e) => (
            false,
            Some(format!(
                "Saved locally, but cluster was not updated ({}). Re-run when reachable so backups carry this posture.",
                redact_diagnostic(&e.to_string())
            )),
        ),
    };

    // 3. Resolve Hetzner firewall id & apply rules.
    let paths = StatePaths::for_active_target(&store, target.name());
    let state = State::load_or_default(&paths)?;
    let cluster_name = state
        .cluster_name
        .clone()
        .or(config.cluster_name)
        .unwrap_or(payload.cluster_name);
    let fw_name = firewall_name(&cluster_name);
    let token = hetzner_token(ctx, target)?;
    let client = ctx.hetzner_client(&token);

    let cached_id = state.hetzner_cloud.as_ref().and_then(|h| h.firewall_id);
    let firewall_id = match cached_id {
        Some(id) => Some(id),
        None => match client.list_firewalls() {
            Ok(resp) => find_owned_firewall_id(&resp.firewalls, &fw_name),
            Err(e) => {
                return Ok(FirewallToggleOutcome::ProviderFailed {
                    message: redact_diagnostic(&e.to_string()),
                    local_saved: true,
                    cluster_warning,
                });
            }
        },
    };

    let Some(firewall_id) = firewall_id else {
        return Ok(FirewallToggleOutcome::SavedPendingFirewall {
            enable: payload.enable,
            cluster_name,
            firewall_name: fw_name,
            cluster_recorded,
            cluster_warning,
        });
    };

    let cf_ips = if payload.enable {
        match fetch_cloudflare_ips(cf_source) {
            Ok(ips) => Some(ips),
            Err(e) => {
                return Ok(FirewallToggleOutcome::ProviderFailed {
                    message: redact_diagnostic(&e.to_string()),
                    local_saved: true,
                    cluster_warning,
                });
            }
        }
    } else {
        None
    };
    let rules = build_origin_firewall_rules(cf_ips.as_deref());
    if let Err(e) = client.set_firewall_rules(firewall_id, &rules) {
        return Ok(FirewallToggleOutcome::ProviderFailed {
            message: redact_diagnostic(&e.to_string()),
            local_saved: true,
            cluster_warning,
        });
    }

    Ok(FirewallToggleOutcome::Reconciled {
        enable: payload.enable,
        cluster_name,
        firewall_name: fw_name,
        cluster_recorded,
        cluster_warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockCf {
        calls: AtomicUsize,
    }
    impl CloudflareIpSource for MockCf {
        fn get(&self, url: &str) -> CliResult<String> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if url.ends_with("ips-v4") {
                Ok("173.245.48.0/20\n".into())
            } else {
                Ok("2400:cb00::/32\n".into())
            }
        }
    }

    #[test]
    fn public_ip_read_maps_states_and_keeps_local_firewall_flag() {
        let mut s = mockito::Server::new();
        let _srv = s
            .mock("GET", "/v1/servers/7")
            .with_status(200)
            .with_body(r#"{"server":{"id":7,"name":"n","status":"running","labels":{},"public_net":{"ipv4":{"ip":"203.0.113.10"},"ipv6":{"ip":"2a01:4f8:1::/64"}}}}"#)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        cli_core::owner_only::create_dir_all_from(&store, &store).unwrap();
        let ctx = Context::for_desktop(store.clone(), &s.url());
        cli_core::save_target(
            &ctx.store(),
            &cli_core::Target {
                name: "prod".into(),
                config: cli_core::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    firewall: Some(FirewallConfig {
                        cloudflare_origin: true,
                    }),
                    ..Default::default()
                },
                credentials: cli_core::TargetCredentials {
                    hetzner_token: Some("tok".into()),
                },
            },
        )
        .unwrap();
        let state_dir = store.join("state/prod/.apprafter");
        cli_core::owner_only::create_dir_all_from(&store, &state_dir).unwrap();
        std::fs::write(
            state_dir.join("state.json"),
            r#"{"hetzner_cloud":{"server_id":7,"server_name":"n","firewall_id":99},"cluster_name":"prod-eu"}"#,
        )
        .unwrap();

        let target = TargetRef::named(&ctx, "prod").unwrap();
        let ip = public_ip_read(&ctx, &target, &CancellationToken::new()).unwrap();
        assert!(ip.local_cloudflare_origin);
        assert!(matches!(
            ip.state,
            TargetPublicIpState::Ready {
                server_id: 7,
                ipv4: Some(ref v4),
                ..
            } if v4 == "203.0.113.10"
        ));
    }

    #[test]
    fn firewall_enable_fetches_cf_and_restricts_80_443_while_disable_skips_cf_and_opens() {
        let mut s = mockito::Server::new();
        let set_mock = s
            .mock("POST", "/v1/firewalls/99/actions/set_rules")
            .expect(2)
            .with_status(201)
            .with_body(r#"{"actions":[{"id":1,"status":"success"}]}"#)
            .create();
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        cli_core::owner_only::create_dir_all_from(&store, &store).unwrap();
        let ctx = Context::for_desktop(store.clone(), &s.url());
        cli_core::save_target(
            &ctx.store(),
            &cli_core::Target {
                name: "prod".into(),
                config: cli_core::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    cluster_name: Some("prod-eu".into()),
                    ..Default::default()
                },
                credentials: cli_core::TargetCredentials {
                    hetzner_token: Some("tok".into()),
                },
            },
        )
        .unwrap();
        let state_dir = store.join("state/prod/.apprafter");
        cli_core::owner_only::create_dir_all_from(&store, &state_dir).unwrap();
        std::fs::write(
            state_dir.join("state.json"),
            r#"{"hetzner_cloud":{"server_id":7,"server_name":"n","firewall_id":99},"cluster_name":"prod-eu"}"#,
        )
        .unwrap();

        let target = TargetRef::named(&ctx, "prod").unwrap();
        let cf = MockCf {
            calls: AtomicUsize::new(0),
        };
        let FirewallTogglePrepared::Ready {
            plan: enable_plan, ..
        } = prepare_cloudflare_origin(&ctx, &target, true, &CancellationToken::new()).unwrap()
        else {
            panic!("expected ready enable plan");
        };
        let enabled = execute_cloudflare_origin_with(
            &ctx,
            &target,
            *enable_plan,
            &cf,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            enabled,
            FirewallToggleOutcome::Reconciled {
                enable: true,
                cluster_recorded: false,
                cluster_warning: Some(_),
                ..
            }
        ));
        assert_eq!(cf.calls.load(Ordering::Relaxed), 2);
        assert!(local_cloudflare_origin_setting(&ctx, &target).unwrap());

        let FirewallTogglePrepared::Ready {
            plan: disable_plan, ..
        } = prepare_cloudflare_origin(&ctx, &target, false, &CancellationToken::new()).unwrap()
        else {
            panic!("expected ready disable plan");
        };
        let disabled = execute_cloudflare_origin_with(
            &ctx,
            &target,
            *disable_plan,
            &cf,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            disabled,
            FirewallToggleOutcome::Reconciled { enable: false, .. }
        ));
        assert_eq!(cf.calls.load(Ordering::Relaxed), 2);
        assert!(!local_cloudflare_origin_setting(&ctx, &target).unwrap());
        set_mock.assert();
    }
}
