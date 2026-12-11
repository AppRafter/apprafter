// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Cluster & node lifecycle domain (D.12 / WI-440):
//!
//! - [`apply`]: Hetzner Cloud infrastructure reconciliation + state persistence (`apply`)
//! - [`import`]: Rebuilding local `state.json` from live `apprafter=true` Hetzner resources (`import`)
//! - [`destroy`]: Full project-wide teardown of all `apprafter=true` Hetzner resources (`destroy`)
//! - [`kubeconfig`]: Cached/SSH kubeconfig fetch + age-cache sealing (`kubeconfig`)
//! - [`argocd`]: Cached/cluster Argo CD admin credential fetch + `kubectl port-forward` session (`argocd-password`, `open argocd`)
//! - [`bootstrap`]: 6-stage GitOps cluster bootstrap loader + 3-phase `up` orchestrator (`cluster-bootstrap`, `up`)
//! - [`node_prep`]: Reservations + conditional NoSwap host-swap retrofit with atomic rollback (`node prep`)

pub mod apply;
pub mod argocd;
pub mod bootstrap;
pub mod destroy;
pub mod import;
pub mod kubeconfig;
pub mod node_prep;

pub use apply::{
    apply_execute, apply_execute_with, apply_prepare, ApplyExecuted, ApplyPayload, ApplyPrepared,
    ApplyRequest, NoApply,
};
pub use argocd::{
    argocd_password_fetch, build_argocd_url, build_argocd_url_with_project, open_argocd,
    ArgocdOpenOutcome, ArgocdPasswordFetchResult,
};
pub use bootstrap::{
    cluster_bootstrap_execute, cluster_bootstrap_prepare, up_execute, up_execute_with, up_prepare,
    ClusterBootstrapExecuted, ClusterBootstrapOptions, ClusterBootstrapPayload,
    ClusterBootstrapPrepared, NoUp, UpExecuted, UpOptions, UpPayload, UpPrepared,
};
pub use destroy::{
    destroy_execute, destroy_prepare, DestroyExecuted, DestroyPayload, DestroyPrepared,
    DestroyResourceSummary, NoDestroy,
};
pub use import::{
    import_execute, import_prepare, ImportExecuted, ImportPayload, ImportPrepared, ImportRequest,
    NoImport,
};
pub use kubeconfig::{
    kubeconfig_fetch, kubeconfig_fetch_with, KubeconfigFetchResult, KubeconfigRequest,
};
pub use node_prep::{
    node_prep_execute, node_prep_execute_with, node_prep_prepare, rollback, swap_eligibility,
    NoNodePrep, NodePrepExecuted, NodePrepOps, NodePrepPayload, NodePrepPrepared, RollbackOutcome,
    SwapGate, SWAPOFF_FAILED_RUNBOOK,
};

use std::path::Path;

use cli_core::ssh_key::{parse_public_key, KeySource};
use cli_core::target::{load_target_config, TargetConfig};
use cli_core::CliError;
use cli_providers::hetzner_cloud::{
    FirewallRuleSpec, FirewallSpec, ServerSpec, SshKeySpec, APPRAFTER_LABEL, APPRAFTER_LABEL_VALUE,
};
use cli_state::{State, StatePaths};
use serde::Serialize;

use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::ssh::expand_tilde;
use crate::target_ref::TargetRef;

pub(crate) const DEFAULT_CLUSTER_NAME: &str = "platform-1";
pub(crate) const DEFAULT_REGION: &str = "nbg1";
pub(crate) const DEFAULT_OS_IMAGE: &str = "ubuntu-24.04";
pub(crate) const DEFAULT_NETWORK_IP_RANGE: &str = "10.0.0.0/16";
pub(crate) const DEFAULT_SUBNET_IP_RANGE: &str = "10.0.0.0/24";
pub(crate) const DEFAULT_NETWORK_ZONE: &str = "eu-central";
const DEFAULT_INGRESS_PORTS_TCP: &[&str] = &["22", "6443", "80", "443"];
const DEFAULT_INGRESS_PORTS_UDP: &[&str] = &["51820"];
const DEFAULT_INGRESS_SOURCES: &[&str] = &["0.0.0.0/0", "::/0"];

/// Whether a secret or kubeconfig came from local state cache or was fetched live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SecretFetchSource {
    Cached,
    Fetched,
}

/// Read-only summary of a target's local provisioning and cached-access state (no decryption, no network).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ClusterAccessStatus {
    pub target: String,
    pub provider: String,
    pub cluster_name: String,
    pub region: Option<String>,
    pub server_type: Option<String>,
    pub default_tier: Option<String>,
    pub provisioned: bool,
    pub server_id: Option<u64>,
    pub server_name: Option<String>,
    pub network_id: Option<u64>,
    pub firewall_id: Option<u64>,
    pub ssh_key_count: usize,
    pub floating_ip_count: usize,
    pub kubeconfig_cached: bool,
    pub kubeconfig_encrypted: bool,
    pub argocd_creds_cached: bool,
}

/// Read local config + `state.json` access metadata for `target` without touching any key or network.
pub fn cluster_access_status(ctx: &Context, target: &TargetRef) -> CoreResult<ClusterAccessStatus> {
    cli_core::store_privacy::ensure_private(&ctx.store())?;
    let cfg = load_target_config(&ctx.store(), target.name())?;
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let state = State::load_or_default(&paths)?;
    let cluster_name = state
        .cluster_name
        .clone()
        .or_else(|| cfg.cluster_name.clone())
        .unwrap_or_else(|| DEFAULT_CLUSTER_NAME.to_string());
    let hetzner = state.hetzner_cloud.as_ref();
    let kubeconfig_encrypted = hetzner.is_some_and(|h| h.kubeconfig_age.is_some());
    let kubeconfig_cached =
        kubeconfig_encrypted || hetzner.is_some_and(|h| h.kubeconfig_yaml.is_some());
    let argocd_creds_cached = hetzner.is_some_and(|h| h.argocd_admin_password_age.is_some());
    Ok(ClusterAccessStatus {
        target: target.name().to_string(),
        provider: cfg.provider,
        cluster_name,
        region: state.region.or(cfg.region),
        server_type: hetzner
            .and_then(|h| h.server_type.clone())
            .or(cfg.server_type),
        default_tier: cfg.default_tier,
        provisioned: hetzner.is_some(),
        server_id: hetzner.map(|h| h.server_id),
        server_name: hetzner.map(|h| h.server_name.clone()),
        network_id: hetzner.and_then(|h| h.network_id),
        firewall_id: hetzner.and_then(|h| h.firewall_id),
        ssh_key_count: hetzner.map_or(0, |h| h.ssh_key_ids.len()),
        floating_ip_count: hetzner.map_or(0, |h| h.floating_ip_ids.len()),
        kubeconfig_cached,
        kubeconfig_encrypted,
        argocd_creds_cached,
    })
}

/// Build the default Hetzner Cloud firewall spec for `cluster` (tcp 22/6443/80/443, udp 51820,
/// icmp), optionally restricting tcp 80 & 443 to Cloudflare CIDR ranges (`cf_ips`).
pub fn build_default_firewall_spec(cluster: &str, cf_ips: Option<&[String]>) -> FirewallSpec {
    let sources: Vec<String> = DEFAULT_INGRESS_SOURCES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let mut rules: Vec<FirewallRuleSpec> = DEFAULT_INGRESS_PORTS_TCP
        .iter()
        .map(|port| FirewallRuleSpec {
            direction: "in".to_string(),
            port: Some((*port).to_string()),
            protocol: "tcp".to_string(),
            source_ips: sources.clone(),
            destination_ips: Vec::new(),
        })
        .collect();
    rules.extend(
        DEFAULT_INGRESS_PORTS_UDP
            .iter()
            .map(|port| FirewallRuleSpec {
                direction: "in".to_string(),
                port: Some((*port).to_string()),
                protocol: "udp".to_string(),
                source_ips: sources.clone(),
                destination_ips: Vec::new(),
            }),
    );
    rules.push(FirewallRuleSpec {
        direction: "in".to_string(),
        port: None,
        protocol: "icmp".to_string(),
        source_ips: sources,
        destination_ips: Vec::new(),
    });
    if let Some(cf) = cf_ips {
        for r in rules.iter_mut() {
            if r.protocol == "tcp" && matches!(r.port.as_deref(), Some("80") | Some("443")) {
                r.source_ips = cf.to_vec();
            }
        }
    }
    FirewallSpec {
        name: format!("{cluster}-fw"),
        rules,
    }
}

/// Read and validate the target's configured SSH public key for cloud provisioning (GOTCHA-149).
pub fn resolve_ssh_key_spec(
    ctx: &Context,
    config: &TargetConfig,
    cluster: &str,
) -> CoreResult<Vec<SshKeySpec>> {
    let Some(raw_path) = config.ssh_key_path.as_ref() else {
        return Ok(Vec::new());
    };
    let expanded = expand_tilde(&raw_path.to_string_lossy(), ctx.home_dir());
    let body = std::fs::read_to_string(&expanded).map_err(|e| {
        CoreError::Cli(CliError::Other(format!(
            "cannot read SSH public key `{}`: {e}",
            expanded.display()
        )))
    })?;
    parse_public_key(&body)
        .map_err(|e| e.refusal(expanded.display().to_string(), KeySource::TargetFile))?;
    Ok(vec![SshKeySpec {
        name: format!("{cluster}-key"),
        public_key: body.trim().to_string(),
    }])
}

pub(crate) fn is_apprafter_labelled(labels: &std::collections::BTreeMap<String, String>) -> bool {
    labels.get(APPRAFTER_LABEL).map(String::as_str) == Some(APPRAFTER_LABEL_VALUE)
}

pub(crate) fn default_server_spec_stub(cluster: String, region: String) -> ServerSpec {
    ServerSpec {
        name: cluster,
        server_type: None,
        image: DEFAULT_OS_IMAGE.to_string(),
        location: region,
        labels: std::collections::BTreeMap::new(),
        user_data: None,
    }
}

pub(crate) fn validate_provider_id(provider_id: &str) -> CoreResult<()> {
    crate::provider::require_supported(provider_id)
}

pub(crate) fn resolve_ssh_private_identity(
    ctx: &Context,
    configured_pub_key: Option<&Path>,
) -> CoreResult<std::path::PathBuf> {
    if let Some(pub_path) = configured_pub_key {
        let expanded = expand_tilde(&pub_path.to_string_lossy(), ctx.home_dir());
        return crate::ssh::private_identity_for_configured(&expanded)
            .map_err(|why| CoreError::Cli(CliError::Other(why.message())));
    }
    Ok(ctx.ssh_identity())
}
