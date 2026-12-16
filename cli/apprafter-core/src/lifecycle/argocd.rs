// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Argo CD initial admin credential fetch + managed loopback `kubectl port-forward` (`argocd-password`, `open argocd`).

use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use cli_core::secrets::CachedSecret;
use cli_core::CliError;
use cli_state::{State, StatePaths};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::apps::OpenReady;
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::kube::forward::{
    forwarding_port, free_loopback_port, port_forward_args, DEFAULT_LOCAL_PORT, LOCAL_PORT_PROBES,
};
use crate::kube::{KubeGet, KubeScope};
use crate::report::Reporter;
use crate::target::lock_store;
use crate::target_ref::TargetRef;

use super::SecretFetchSource;

const ARGOCD_NAMESPACE: &str = "argocd";
const ARGOCD_ADMIN_SECRET: &str = "argocd-initial-admin-secret";
const ARGOCD_SERVICE: &str = "argocd-server";
const ARGOCD_REMOTE_PORT: u16 = 443;

/// Never serialized / never derived with `TS`: raw password stays inside Rust.
#[derive(Debug)]
pub struct ArgocdPasswordFetchResult {
    pub value: Zeroizing<String>,
    pub source: SecretFetchSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ArgocdOpenOutcome {
    Stopped { local_port: u16 },
    NoFreeLocalPort { start: u16, tried: u16 },
    InvalidPort,
    NotReady { waited_secs: u64 },
    Exited { local_port: u16, code: Option<i32> },
}

/// Pure URL builder matching `apprafter open argocd` (`--all-projects` omits `?proj=apps,default`,
/// while `--project <name>` overrides the default `apps,default` filter).
pub fn build_argocd_url_with_project(
    local_port: u16,
    all_projects: bool,
    project: Option<&str>,
) -> String {
    let base = format!("https://localhost:{local_port}");
    if all_projects {
        base
    } else if let Some(proj) = project.map(str::trim).filter(|s| !s.is_empty()) {
        format!("{base}/applications?proj={proj}")
    } else {
        format!("{base}/applications?proj=apps,default")
    }
}

/// Pure URL builder matching `apprafter open argocd` (`--all-projects` omits `?proj=apps,default`).
pub fn build_argocd_url(local_port: u16, all_projects: bool) -> String {
    build_argocd_url_with_project(local_port, all_projects, None)
}

/// Fetch or read cached Argo CD `admin` password, sealing into `state.json` under `StoreLock`.
pub fn argocd_password_fetch(
    ctx: &Context,
    target: &TargetRef,
    refresh: bool,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<ArgocdPasswordFetchResult> {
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
    if !refresh {
        if let Some(cached) = secrets.cached_argocd_password(&hetzner, target.name())? {
            return Ok(ArgocdPasswordFetchResult {
                value: cached,
                source: SecretFetchSource::Cached,
            });
        }
    }

    let first_use = matches!(
        secrets.cache_key_for_new_secret(target.name())?,
        crate::secrets::NewCacheKey::FirstUse { .. }
    );
    let access = ClusterAccess::open(ctx, target, cancel)?;
    let value = fetch_argocd_secret(access.kube(), cancel)?;

    let new_cache = secrets.new_cache(target.name(), CachedSecret::ArgocdPassword, first_use)?;
    let held = lock_store(ctx, reporter)?;
    secrets.write_cache(&held, &paths, new_cache, value.as_str(), false)?;

    Ok(ArgocdPasswordFetchResult {
        value,
        source: SecretFetchSource::Fetched,
    })
}

pub(crate) fn fetch_argocd_secret(
    kube: &dyn crate::kube::Kube,
    cancel: &CancellationToken,
) -> CoreResult<Zeroizing<String>> {
    let secret = kube
        .get(
            &KubeGet {
                resource: "secret",
                name: Some(ARGOCD_ADMIN_SECRET),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            cancel,
        )?
        .ok_or_else(|| {
            CoreError::Cli(CliError::Other(format!(
                "secret {ARGOCD_NAMESPACE}/{ARGOCD_ADMIN_SECRET} not found"
            )))
        })?;
    let b64 = secret
        .pointer("/data/password")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            CoreError::Cli(CliError::Other(format!(
                "secret {ARGOCD_NAMESPACE}/{ARGOCD_ADMIN_SECRET} is missing `.data.password`"
            )))
        })?;
    let raw = BASE64.decode(b64.trim()).map_err(|e| {
        CoreError::Cli(CliError::Other(format!(
            "invalid base64 in {ARGOCD_NAMESPACE}/{ARGOCD_ADMIN_SECRET}: {e}"
        )))
    })?;
    let text = String::from_utf8(raw).map_err(|e| {
        CoreError::Cli(CliError::Other(format!(
            "non-UTF8 Argo CD password in secret: {e}"
        )))
    })?;
    Ok(Zeroizing::new(text))
}

/// Start a managed loopback `kubectl port-forward svc/argocd-server -n argocd <port>:443` session.
pub fn open_argocd(
    access: &ClusterAccess,
    local_port: Option<u16>,
    ready_timeout: Duration,
    reporter: &dyn Reporter,
    on_ready: &dyn Fn(OpenReady),
    cancel: &CancellationToken,
) -> CoreResult<ArgocdOpenOutcome> {
    cancel.check()?;
    let start = local_port.unwrap_or(DEFAULT_LOCAL_PORT);
    if start == 0 {
        return Ok(ArgocdOpenOutcome::InvalidPort);
    }
    let Some(bound) = free_loopback_port(start) else {
        return Ok(ArgocdOpenOutcome::NoFreeLocalPort {
            start,
            tried: LOCAL_PORT_PROBES,
        });
    };
    let args = port_forward_args(ARGOCD_SERVICE, ARGOCD_NAMESPACE, bound, ARGOCD_REMOTE_PORT);
    let watched = access.kubectl_kube().port_forward(
        &args,
        reporter,
        move |line| {
            forwarding_port(line, bound).map(|port| OpenReady {
                local_port: port,
                namespace: ARGOCD_NAMESPACE.to_string(),
                service: ARGOCD_SERVICE.to_string(),
                workload: ARGOCD_SERVICE.to_string(),
                container_port: ARGOCD_REMOTE_PORT,
            })
        },
        on_ready,
        ready_timeout,
        cancel,
    )?;

    if watched.cancelled {
        return Err(CoreError::Cancelled);
    }
    if watched.timed_out && !watched.readied {
        return Ok(ArgocdOpenOutcome::NotReady {
            waited_secs: ready_timeout.as_secs(),
        });
    }
    if !watched.readied {
        return Ok(ArgocdOpenOutcome::Exited {
            local_port: bound,
            code: watched.status.and_then(|s| s.code()),
        });
    }
    Ok(ArgocdOpenOutcome::Exited {
        local_port: bound,
        code: watched.status.and_then(|s| s.code()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{FakeKube, FakeReply};
    use serde_json::json;

    #[test]
    fn build_argocd_url_handles_project_filter() {
        assert_eq!(
            build_argocd_url(8080, false),
            "https://localhost:8080/applications?proj=apps,default"
        );
        assert_eq!(build_argocd_url(8443, true), "https://localhost:8443");
        assert_eq!(
            build_argocd_url_with_project(8080, false, Some("platform")),
            "https://localhost:8080/applications?proj=platform"
        );
        assert_eq!(
            build_argocd_url_with_project(8080, true, Some("platform")),
            "https://localhost:8080"
        );
        assert_eq!(
            build_argocd_url_with_project(8080, false, Some("  ")),
            "https://localhost:8080/applications?proj=apps,default"
        );
    }

    #[test]
    fn fetch_argocd_secret_decodes_base64_password() {
        let query = KubeGet {
            resource: "secret",
            name: Some(ARGOCD_ADMIN_SECRET),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        };
        let fake = FakeKube::new().on_get(
            &query,
            FakeReply::Out(
                json!({
                    "apiVersion": "v1",
                    "kind": "Secret",
                    "data": { "password": BASE64.encode("initial-pass-value") }
                })
                .to_string(),
            ),
        );
        let pass = fetch_argocd_secret(&fake, &CancellationToken::new()).unwrap();
        assert_eq!(pass.as_str(), "initial-pass-value");
    }
}
