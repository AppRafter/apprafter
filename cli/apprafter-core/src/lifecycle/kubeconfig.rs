// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Kubeconfig fetch & age-cache read/refresh (`kubeconfig`, GOTCHA-120 / GOTCHA-121).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use cli_core::secrets::CachedSecret;
use cli_core::target::load_target_config;
use cli_core::CliError;
use cli_providers::extract_public_ips;
use cli_providers::hetzner_cloud::{known_hosts_option, rewrite_server_url};
use cli_state::State;
use cli_state::StatePaths;
use zeroize::Zeroizing;

use crate::cancel::CancellationToken;
use crate::context::{Context, HostKeyPolicy, SshAgentPolicy};
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::report::{Event, Reporter};
use crate::target::{hetzner_token, lock_store};
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

use super::{resolve_ssh_private_identity, SecretFetchSource};

const SSH_GRACE: Duration = Duration::from_secs(5);
const K3S_YAML_CMD: &str = "cat /etc/rancher/k3s/k3s.yaml";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KubeconfigRequest {
    pub refresh: bool,
    pub replace_lost_key: bool,
}

/// Never serialized / never derived with `TS`: raw kubeconfig stays inside Rust.
#[derive(Debug)]
pub enum KubeconfigFetchResult {
    Ready {
        yaml: Zeroizing<String>,
        source: SecretFetchSource,
        server_host: String,
        created_new_key: bool,
    },
    LostAgeKey {
        key_path: String,
        affected_targets: Vec<String>,
    },
}

pub fn kubeconfig_fetch(
    ctx: &Context,
    target: &TargetRef,
    req: KubeconfigRequest,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<KubeconfigFetchResult> {
    kubeconfig_fetch_with(
        ctx,
        target,
        req,
        reporter,
        cancel,
        &|host, known_hosts, configured_pub_key| {
            ssh_fetch_k3s_kubeconfig(ctx, host, known_hosts, configured_pub_key, cancel)
        },
    )
}

#[allow(clippy::type_complexity)]
pub fn kubeconfig_fetch_with(
    ctx: &Context,
    target: &TargetRef,
    req: KubeconfigRequest,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
    fetcher: &dyn Fn(&str, &Path, Option<&Path>) -> CoreResult<String>,
) -> CoreResult<KubeconfigFetchResult> {
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;

    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let state = State::load_or_default(&paths)?;
    let Some(hetzner) = state.hetzner_cloud else {
        return Err(CoreError::NotProvisioned {
            name: target.name().to_string(),
        });
    };

    let secrets = ctx.secrets();
    let has_cached = hetzner.kubeconfig_age.is_some() || hetzner.kubeconfig_yaml.is_some();
    if has_cached && !req.refresh {
        let yaml = secrets
            .cached_kubeconfig(&hetzner, target.name())?
            .ok_or_else(|| CoreError::NotProvisioned {
                name: target.name().to_string(),
            })?;
        return Ok(KubeconfigFetchResult::Ready {
            yaml,
            source: SecretFetchSource::Cached,
            server_host: hetzner.server_name,
            created_new_key: false,
        });
    }

    let mut replacing_lost_key = false;
    match secrets.cache_key(target.name()) {
        Ok(_) => {}
        Err(CliError::AgeKeyMissing { .. }) => {
            let held = secrets.held()?;
            if !held.is_empty() {
                if !req.replace_lost_key {
                    return Ok(KubeconfigFetchResult::LostAgeKey {
                        key_path: ctx.age_key_path().display().to_string(),
                        affected_targets: held.into_iter().map(|h| h.target).collect(),
                    });
                }
                replacing_lost_key = true;
            }
        }
        Err(e) => return Err(e.into()),
    }

    let token = hetzner_token(ctx, target)?;
    cancel.check()?;
    let client = ctx.hetzner_client(&token);
    let endpoint = format!("GET /v1/servers/{}", hetzner.server_id);
    let server = match client.get_server(hetzner.server_id) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return Err(CoreError::ServerMissing {
                name: target.name().to_string(),
                server_id: hetzner.server_id,
            })
        }
        Err(e) => return Err(crate::provider::read_error(e, &endpoint)),
    };
    let (ipv4, ipv6) = extract_public_ips(std::slice::from_ref(&server), server.id);
    let public_ip = ipv4.or(ipv6).ok_or_else(|| {
        CoreError::Cli(CliError::Other(format!(
            "server `{}` (id {}) has no public IP address yet",
            server.name, server.id
        )))
    })?;

    let cfg = load_target_config(&ctx.store(), target.name())?;
    let configured_pub = cfg.ssh_key_path.as_deref().map(Path::new);
    reporter.report(Event::Notice {
        message: format!("Fetching kubeconfig over SSH from {public_ip}…"),
    });
    let raw = fetcher(&public_ip, &paths.known_hosts_file(), configured_pub)?;
    let yaml = rewrite_server_url(&raw, &public_ip);

    let new_cache = secrets.new_cache(target.name(), CachedSecret::Kubeconfig, true)?;
    let held = lock_store(ctx, reporter)?;
    let written = secrets.write_cache(&held, &paths, new_cache, &yaml, replacing_lost_key)?;

    Ok(KubeconfigFetchResult::Ready {
        yaml: Zeroizing::new(yaml),
        source: SecretFetchSource::Fetched,
        server_host: public_ip,
        created_new_key: written.created_key,
    })
}

fn ssh_fetch_k3s_kubeconfig(
    ctx: &Context,
    host: &str,
    known_hosts: &Path,
    configured_pub_key: Option<&Path>,
    cancel: &CancellationToken,
) -> CoreResult<String> {
    let identity = resolve_ssh_private_identity(ctx, configured_pub_key)?;
    if let Some(parent) = known_hosts.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut cmd: Command = ctx.tools().command(ToolId::Ssh)?;
    if ctx.ssh_agent() == SshAgentPolicy::Withhold {
        cmd.args(["-F", "none", "-o", "IdentityAgent=none"]);
        cmd.env_remove("SSH_AUTH_SOCK");
    }
    let strict = match ctx.host_keys() {
        HostKeyPolicy::AcceptNew | HostKeyPolicy::KnownOnly => "StrictHostKeyChecking=accept-new",
    };
    cmd.arg("-o")
        .arg(strict)
        .arg("-o")
        .arg(known_hosts_option(known_hosts))
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "ConnectTimeout=5",
        ])
        .arg("-i")
        .arg(&identity)
        .arg(format!("root@{host}"))
        .arg(K3S_YAML_CMD);
    let deadline = ctx.request_timeout() + SSH_GRACE;
    let out = run_bounded(cmd, deadline, cancel).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            if let Err(tool_err) = ctx.tools().resolve(ToolId::Ssh) {
                return tool_err;
            }
        }
        CoreError::Cli(CliError::Other(format!("failed to start ssh: {e}")))
    })?;
    cancel.check()?;
    if out.timed_out {
        return Err(CoreError::Cli(CliError::Other(format!(
            "ssh timed out after {}s waiting for {host}",
            deadline.as_secs()
        ))));
    }
    if !out.status.is_some_and(|s| s.success()) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(CoreError::Cli(CliError::Other(format!(
            "ssh failed reading kubeconfig from {host}: {}",
            stderr.trim()
        ))));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::NullReporter;
    use crate::target::testkit;
    use mockito::Server as MockServer;

    #[test]
    fn kubeconfig_fetches_rewrites_and_reads_from_cache_without_extra_ssh() {
        let mut s = MockServer::new();
        let _srv = s
            .mock("GET", "/v1/servers/42")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"server":{"id":42,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"203.0.113.10"},"ipv6":null},"labels":{"apprafter":"true"}}}"#)
            .create();
        let (_d, ctx) = testkit::store_at(&["prod"], Some("prod"), &s.url());
        testkit::seed_server(&ctx, "prod", 42, "platform-1", Some("cx22"));
        let target = TargetRef::named(&ctx, "prod").unwrap();

        let ssh_calls = std::sync::atomic::AtomicUsize::new(0);
        let fetched = kubeconfig_fetch_with(
            &ctx,
            &target,
            KubeconfigRequest::default(),
            &NullReporter,
            &CancellationToken::new(),
            &|_, _, _| {
                ssh_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(
                    "apiVersion: v1\nclusters:\n- cluster:\n    server: https://127.0.0.1:6443\n"
                        .into(),
                )
            },
        )
        .unwrap();
        let KubeconfigFetchResult::Ready { yaml, source, .. } = fetched else {
            panic!("expected ready kubeconfig");
        };
        assert_eq!(source, SecretFetchSource::Fetched);
        assert!(yaml.contains("https://203.0.113.10:6443"));
        assert_eq!(ssh_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        let cached = kubeconfig_fetch_with(
            &ctx,
            &target,
            KubeconfigRequest::default(),
            &NullReporter,
            &CancellationToken::new(),
            &|_, _, _| panic!("cache hit must not invoke SSH"),
        )
        .unwrap();
        let KubeconfigFetchResult::Ready { yaml, source, .. } = cached else {
            panic!("expected cached kubeconfig");
        };
        assert_eq!(source, SecretFetchSource::Cached);
        assert!(yaml.contains("https://203.0.113.10:6443"));
    }

    #[test]
    fn kubeconfig_reports_lost_age_key_when_other_target_holds_cache() {
        let s = MockServer::new();
        let (_d, ctx) = testkit::store_at(&["prod", "staging"], Some("prod"), &s.url());
        testkit::seed_server(&ctx, "prod", 42, "platform-1", Some("cx22"));
        testkit::seed_state_raw(
            &ctx,
            "staging",
            r#"{"hetzner_cloud":{"server_id":43,"server_name":"platform-2","kubeconfig_age":"-----BEGIN AGE ENCRYPTED FILE-----\nabc\n-----END AGE ENCRYPTED FILE-----\n"}}"#,
        );
        let target = TargetRef::named(&ctx, "prod").unwrap();
        let res = kubeconfig_fetch_with(
            &ctx,
            &target,
            KubeconfigRequest::default(),
            &NullReporter,
            &CancellationToken::new(),
            &|_, _, _| panic!("lost key must prompt before SSH"),
        )
        .unwrap();
        assert!(matches!(
            res,
            KubeconfigFetchResult::LostAgeKey { affected_targets, .. } if affected_targets == vec!["staging".to_string()]
        ));
    }
}
