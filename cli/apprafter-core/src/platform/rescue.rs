// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `platform rescue` runner in `apprafter-core` (D.10):
//!
//! Destructive re-bootstrap of Cilium, Argo CD, root `Application/platform`, and
//! `PlatformStack/default` through the context's `ToolResolver` (`ToolId::Helm`,
//! `ToolId::Kubectl` + ADR 0072 no-cache marker + `child_umask`) and `run_bounded`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Utc};
use cli_core::kubectl_cache::prepare_marker;
use cli_core::target::load_active_target_config;
use cli_core::Tier;
use cli_providers::k8s::{
    loader_fingerprint, resolve_latest_platform_stack_version_with_token, HelmUpgradeArgs,
    APPRAFTER_CLI_FIELD_MANAGER, APPRAFTER_PLATFORM_STACK_CHART_NAME,
    APPRAFTER_PLATFORM_STACK_DEFAULT_REPO, ARGOCD_CHART_VERSION, ARGOCD_LOADER_VALUES_YAML,
    CILIUM_CHART_VERSION, CILIUM_VALUES_YAML, RELEASED_PLATFORM_STACK_VERSION,
};
use serde::Serialize;
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::kube::KubeErrorKind;
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::platform::{NAME as PLATFORMSTACK_NAME, NAMESPACE as PLATFORMSTACK_NAMESPACE, STACK};
use crate::process::run_bounded;
use crate::report::{Event, Reporter, Stream};
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

const CILIUM_REPO_NAME: &str = "cilium";
const CILIUM_REPO_URL: &str = "https://helm.cilium.io/";
const ARGO_REPO_NAME: &str = "argo";
const ARGO_REPO_URL: &str = "https://argoproj.github.io/argo-helm";

const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 180;
const DEFAULT_RECONCILE_TIMEOUT_SECS: u64 = 600;
const CRD_ESTABLISHED_TIMEOUT_SECS: u64 = 60;
const GATEWAY_PROGRAMMED_TIMEOUT_SECS: u64 = 120;
const DEFAULT_PLATFORMSTACK_APPLY_ATTEMPTS: u32 = 6;
const DEFAULT_PLATFORMSTACK_APPLY_BACKOFF: Duration = Duration::from_secs(5);
const DEFAULT_POD_AGE_RETRY_ATTEMPTS: u32 = 12;
const DEFAULT_POD_AGE_RETRY_BACKOFF: Duration = Duration::from_secs(5);

const PLATFORM_GATEWAY_RAW_PATH: &str =
    "/apis/gateway.networking.k8s.io/v1/namespaces/apprafter-system/gateways/platform";
const GATEWAYCLASS_CRD_RAW_PATH: &str =
    "/apis/apiextensions.k8s.io/v1/customresourcedefinitions/gatewayclasses.gateway.networking.k8s.io";

const INGRESS_DATAPATH_REMEDY: &str = "Cilium's Gateway API controller never saw the Gateway CRDs \
    or failed to program the platform Gateway. Verify `kubectl -n kube-system get pods -l \
    k8s-app=cilium` and `kubectl -n argocd get application cilium gateway-api-crds`.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RescueOptions {
    pub skip_cilium: bool,
    pub cilium_ipv4_only: bool,
    pub platform_version: Option<String>,
    pub origin_firewall_manifest: Option<bool>,
    pub node_ready_timeout_secs: u64,
    pub argocd_timeout_secs: u64,
    pub reconcile_timeout_secs: u64,
    pub pod_age_retry_attempts: u32,
    pub pod_age_retry_backoff: Duration,
    pub platformstack_apply_attempts: u32,
    pub platformstack_apply_backoff: Duration,
}

impl Default for RescueOptions {
    fn default() -> Self {
        Self {
            skip_cilium: false,
            cilium_ipv4_only: false,
            platform_version: None,
            origin_firewall_manifest: None,
            node_ready_timeout_secs: DEFAULT_WAIT_TIMEOUT_SECS,
            argocd_timeout_secs: DEFAULT_WAIT_TIMEOUT_SECS,
            reconcile_timeout_secs: DEFAULT_RECONCILE_TIMEOUT_SECS,
            pod_age_retry_attempts: DEFAULT_POD_AGE_RETRY_ATTEMPTS,
            pod_age_retry_backoff: DEFAULT_POD_AGE_RETRY_BACKOFF,
            platformstack_apply_attempts: DEFAULT_PLATFORMSTACK_APPLY_ATTEMPTS,
            platformstack_apply_backoff: DEFAULT_PLATFORMSTACK_APPLY_BACKOFF,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RescuePayload {
    pub target: TargetRef,
    pub tier: u8,
    pub options: RescueOptions,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RescuePrepared {
    Ready {
        target: String,
        tier: u8,
        plan: Box<Plan<RescuePayload>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RescueExecuted {
    Completed {
        platform_version: String,
        tier: u8,
        steps_completed: u32,
    },
    Failed {
        step: String,
        detail: String,
    },
    WrongTarget {
        expected: String,
        carried: String,
    },
}

pub trait RescueTools {
    fn helm_repo_add(
        &self,
        name: &str,
        url: &str,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()>;

    fn helm_release_is_current(
        &self,
        release: &str,
        namespace: &str,
        fingerprint: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<bool>;

    fn helm_upgrade_install(
        &self,
        args: &HelmUpgradeArgs,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()>;

    fn kubectl_apply_server_side(
        &self,
        manifest_path: &Path,
        field_manager: &str,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()>;

    fn kubectl_wait(
        &self,
        resource_ref: &str,
        namespace: Option<&str>,
        condition_expr: &str,
        timeout_seconds: u64,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()>;

    fn kubectl_get_raw_optional(
        &self,
        raw_path: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<String>>;

    fn kubectl_get_pods_json(
        &self,
        namespace: &str,
        selector: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Value>;
}

pub(crate) struct CoreRescueTools<'a> {
    ctx: &'a Context,
    kubeconfig: PathBuf,
}

impl<'a> CoreRescueTools<'a> {
    pub(crate) fn new(ctx: &'a Context, kubeconfig: PathBuf) -> Self {
        Self { ctx, kubeconfig }
    }

    fn kube_other(detail: impl Into<String>) -> CoreError {
        CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: detail.into(),
        }
    }

    fn kubectl_cmd(&self, args: &[String], request_timeout_secs: u64) -> CoreResult<Command> {
        let mut cmd = self.ctx.tools().command(ToolId::Kubectl)?;
        let secs = request_timeout_secs.max(1);
        cmd.arg(OsString::from("--kubeconfig"))
            .arg(self.kubeconfig.clone().into_os_string())
            .arg(OsString::from(format!("--request-timeout={secs}s")))
            .args(args)
            .env("KUBECONFIG", &self.kubeconfig)
            .stdin(Stdio::null());
        let marker = self
            .ctx
            .marker_location()
            .map_err(|e| Self::kube_other(format!("kubectl no-cache marker location: {e}")))?;
        let prepared = prepare_marker(marker)
            .map_err(|e| Self::kube_other(format!("prepare kubectl (no-cache marker): {e}")))?;
        prepared
            .decorate(&mut cmd)
            .map_err(|e| Self::kube_other(format!("decorate kubectl (no-cache marker): {e}")))?;
        child_umask(&mut cmd);
        Ok(cmd)
    }

    fn run_tool(
        &self,
        tool: ToolId,
        mut cmd: Command,
        deadline: Duration,
        reporter: Option<&dyn Reporter>,
        cancel: &CancellationToken,
    ) -> CoreResult<(bool, Vec<u8>, String)> {
        cancel.check()?;
        cmd.stdin(Stdio::null());
        let out = match run_bounded(cmd, deadline, cancel) {
            Ok(out) => out,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(tool)?;
                }
                return Err(Self::kube_other(format!("run {}: {e}", tool.name())));
            }
        };
        cancel.check()?;
        if let Some(r) = reporter {
            if !out.stdout.is_empty() {
                r.report(Event::Output {
                    stream: Stream::Stdout,
                    bytes: out.stdout.clone(),
                });
            }
            if !out.stderr.is_empty() {
                r.report(Event::Output {
                    stream: Stream::Stderr,
                    bytes: out.stderr.clone(),
                });
            }
        }
        if out.timed_out {
            return Err(Self::kube_other(format!(
                "{} timed out after {}s",
                tool.name(),
                deadline.as_secs()
            )));
        }
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        Ok((out.status.is_some_and(|s| s.success()), out.stdout, stderr))
    }
}

impl RescueTools for CoreRescueTools<'_> {
    fn helm_repo_add(
        &self,
        name: &str,
        url: &str,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        let mut cmd = self.ctx.tools().command(ToolId::Helm)?;
        cmd.args(["repo", "add", name, url, "--force-update"]);
        let deadline = self.ctx.request_timeout().max(Duration::from_secs(30));
        let (ok, _, stderr) = self.run_tool(ToolId::Helm, cmd, deadline, Some(reporter), cancel)?;
        if !ok {
            return Err(Self::kube_other(format!(
                "helm repo add {name} {url} failed: {}",
                stderr.trim()
            )));
        }
        Ok(())
    }

    fn helm_release_is_current(
        &self,
        release: &str,
        namespace: &str,
        fingerprint: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<bool> {
        let mut list_cmd = self.ctx.tools().command(ToolId::Helm)?;
        list_cmd
            .args([
                "list",
                "--namespace",
                namespace,
                "--filter",
                &format!("^{release}$"),
                "--output",
                "json",
            ])
            .env("KUBECONFIG", &self.kubeconfig);
        let deadline = self.ctx.request_timeout().max(Duration::from_secs(15));
        let (ok, stdout, _) = self.run_tool(ToolId::Helm, list_cmd, deadline, None, cancel)?;
        if !ok {
            return Ok(false);
        }
        let status_deployed = serde_json::from_slice::<Value>(&stdout)
            .ok()
            .and_then(|v| {
                v.as_array()?
                    .first()?
                    .get("status")?
                    .as_str()
                    .map(str::to_string)
            })
            .is_some_and(|s| s == "deployed");
        if !status_deployed {
            return Ok(false);
        }

        let mut values_cmd = self.ctx.tools().command(ToolId::Helm)?;
        values_cmd
            .args([
                "get",
                "values",
                release,
                "--namespace",
                namespace,
                "--output",
                "json",
            ])
            .env("KUBECONFIG", &self.kubeconfig);
        let (v_ok, v_stdout, _) =
            self.run_tool(ToolId::Helm, values_cmd, deadline, None, cancel)?;
        if !v_ok {
            return Ok(false);
        }
        Ok(serde_json::from_slice::<Value>(&v_stdout)
            .ok()
            .and_then(|v| v.get("apprafterLoaderHash")?.as_str().map(str::to_string))
            .is_some_and(|hash| hash == fingerprint))
    }

    fn helm_upgrade_install(
        &self,
        args: &HelmUpgradeArgs,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        let mut cmd = self.ctx.tools().command(ToolId::Helm)?;
        cmd.args(["upgrade", "--install", &args.release, &args.chart]);
        if let Some(v) = &args.version {
            cmd.args(["--version", v]);
        }
        cmd.arg("--namespace")
            .arg(&args.namespace)
            .arg("--create-namespace")
            .arg("--values")
            .arg(&args.values_path)
            .arg("--wait")
            .env("KUBECONFIG", &args.kubeconfig_path);
        for kv in &args.set_values {
            cmd.arg("--set").arg(kv);
        }
        if let Some(fp) = &args.fingerprint {
            cmd.arg("--set").arg(format!("apprafterLoaderHash={fp}"));
        }
        let deadline = Duration::from_secs(DEFAULT_RECONCILE_TIMEOUT_SECS);
        let (ok, _, stderr) = self.run_tool(ToolId::Helm, cmd, deadline, Some(reporter), cancel)?;
        if !ok {
            return Err(Self::kube_other(format!(
                "helm upgrade --install {} failed: {}",
                args.release,
                stderr.trim()
            )));
        }
        Ok(())
    }

    fn kubectl_apply_server_side(
        &self,
        manifest_path: &Path,
        field_manager: &str,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        let args = vec![
            "apply".to_string(),
            "--server-side".to_string(),
            format!("--field-manager={field_manager}"),
            "--force-conflicts".to_string(),
            "-f".to_string(),
            manifest_path.display().to_string(),
        ];
        let timeout = self.ctx.request_timeout().as_secs().max(1);
        let cmd = self.kubectl_cmd(&args, timeout)?;
        let deadline = self.ctx.request_timeout() + Duration::from_secs(10);
        let (ok, _, stderr) =
            self.run_tool(ToolId::Kubectl, cmd, deadline, Some(reporter), cancel)?;
        if !ok {
            return Err(Self::kube_other(format!(
                "kubectl apply --server-side --field-manager={field_manager} failed: {}",
                stderr.trim()
            )));
        }
        Ok(())
    }

    fn kubectl_wait(
        &self,
        resource_ref: &str,
        namespace: Option<&str>,
        condition_expr: &str,
        timeout_seconds: u64,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        let mut args = vec!["wait".to_string()];
        args.extend(resource_ref.split_whitespace().map(str::to_string));
        if let Some(ns) = namespace {
            args.push("-n".to_string());
            args.push(ns.to_string());
        }
        args.push(format!("--for={condition_expr}"));
        args.push(format!("--timeout={timeout_seconds}s"));
        let cmd = self.kubectl_cmd(&args, timeout_seconds.max(10))?;
        let deadline = Duration::from_secs(timeout_seconds.max(10)) + Duration::from_secs(5);
        let (ok, _, stderr) =
            self.run_tool(ToolId::Kubectl, cmd, deadline, Some(reporter), cancel)?;
        if !ok {
            let ns_disp = namespace.map(|n| format!("-n {n} ")).unwrap_or_default();
            return Err(Self::kube_other(format!(
                "kubectl wait {resource_ref} {ns_disp}--for={condition_expr} --timeout={timeout_seconds}s failed: {}",
                stderr.trim()
            )));
        }
        Ok(())
    }

    fn kubectl_get_raw_optional(
        &self,
        raw_path: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<String>> {
        let args = vec!["get".to_string(), "--raw".to_string(), raw_path.to_string()];
        let timeout = self.ctx.request_timeout().as_secs().max(1);
        let cmd = self.kubectl_cmd(&args, timeout)?;
        let deadline = self.ctx.request_timeout() + Duration::from_secs(5);
        let (ok, stdout, stderr) = self.run_tool(ToolId::Kubectl, cmd, deadline, None, cancel)?;
        if !ok {
            if stderr.contains("NotFound")
                || stderr.contains("404")
                || stderr.contains("the server doesn't have a resource type")
            {
                return Ok(None);
            }
            return Err(Self::kube_other(format!(
                "kubectl get --raw {raw_path} failed: {}",
                stderr.trim()
            )));
        }
        let body = String::from_utf8(stdout)
            .map_err(|e| Self::kube_other(format!("kubectl get --raw utf8: {e}")))?;
        Ok(Some(body))
    }

    fn kubectl_get_pods_json(
        &self,
        namespace: &str,
        selector: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Value> {
        let args = vec![
            "get".to_string(),
            "pods".to_string(),
            "-n".to_string(),
            namespace.to_string(),
            "-l".to_string(),
            selector.to_string(),
            "-o".to_string(),
            "json".to_string(),
        ];
        let timeout = self.ctx.request_timeout().as_secs().max(1);
        let cmd = self.kubectl_cmd(&args, timeout)?;
        let deadline = self.ctx.request_timeout() + Duration::from_secs(5);
        let (ok, stdout, stderr) = self.run_tool(ToolId::Kubectl, cmd, deadline, None, cancel)?;
        if !ok {
            return Err(Self::kube_other(format!(
                "kubectl get pods -n {namespace} -l {selector} failed: {}",
                stderr.trim()
            )));
        }
        serde_json::from_slice(&stdout)
            .map_err(|e| Self::kube_other(format!("parse pods json: {e}")))
    }
}

#[cfg(unix)]
fn child_umask(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        cmd.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn child_umask(_cmd: &mut Command) {}

pub fn rescue_prepare(
    ctx: &Context,
    access: &ClusterAccess,
    options: RescueOptions,
    cancel: &CancellationToken,
) -> CoreResult<RescuePrepared> {
    cancel.check()?;
    ctx.tools().resolve(ToolId::Kubectl)?;
    ctx.tools().resolve(ToolId::Helm)?;

    let target_config = load_active_target_config(&ctx.store(), Some(access.target().name()));
    let tier: u8 = target_config
        .as_ref()
        .and_then(|c| c.default_tier.as_deref())
        .and_then(|s| s.parse::<Tier>().ok())
        .map(|t| t.level())
        .unwrap_or(1);

    let target_name = access.target().name().to_string();
    let cilium_summary = if options.skip_cilium {
        "Skip Cilium loader (preserve cluster CNI); wait nodes Ready"
    } else {
        "Re-install Cilium CNI via Helm loader and wait nodes Ready"
    };
    let plan = Plan {
        class: PlanClass::Destructive,
        title: format!("Rescue platform control plane on {target_name}"),
        changes: vec![
            PlannedChange {
                kind: "HelmRelease".into(),
                object: "kube-system/cilium".into(),
                action: ChangeAction::Update,
                detail: Some(cilium_summary.into()),
            },
            PlannedChange {
                kind: "HelmRelease".into(),
                object: "argocd/argocd".into(),
                action: ChangeAction::Update,
                detail: Some("Re-install Argo CD loader and await argocd-server Available".into()),
            },
            PlannedChange {
                kind: "Application".into(),
                object: "argocd/platform".into(),
                action: ChangeAction::Replace,
                detail: Some(
                    "All AppRafter-managed Applications will temporarily lose Sync/Healthy state for a few reconcile cycles"
                        .into(),
                ),
            },
            PlannedChange {
                kind: "PlatformStack".into(),
                object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
                action: ChangeAction::Update,
                detail: Some(format!("Server-side apply PlatformStack/default (tier={tier})")),
            },
        ],
        payload: RescuePayload {
            target: access.target().clone(),
            tier,
            options,
        },
    };

    Ok(RescuePrepared::Ready {
        target: target_name,
        tier,
        plan: Box::new(plan),
    })
}

pub fn rescue_execute(
    ctx: &Context,
    access: &ClusterAccess,
    plan: Plan<RescuePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<RescueExecuted> {
    if &plan.payload.target != access.target() {
        return Ok(RescueExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: plan.payload.target.name().to_string(),
        });
    }
    ctx.tools().resolve(ToolId::Kubectl)?;
    ctx.tools().resolve(ToolId::Helm)?;

    let tools = CoreRescueTools::new(ctx, access.kubeconfig_path().to_path_buf());
    rescue_execute_with(ctx, access, &tools, plan, reporter, cancel)
}

pub fn rescue_execute_with(
    ctx: &Context,
    access: &ClusterAccess,
    tools: &dyn RescueTools,
    plan: Plan<RescuePayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<RescueExecuted> {
    if &plan.payload.target != access.target() {
        return Ok(RescueExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: plan.payload.target.name().to_string(),
        });
    }

    let RescuePayload {
        target,
        tier,
        options,
    } = plan.payload;

    let total_steps = 6;
    let platform_repo = APPRAFTER_PLATFORM_STACK_DEFAULT_REPO.to_string();
    let platform_version = match options.platform_version.clone() {
        Some(v) => v,
        None if ctx.no_ping() => RELEASED_PLATFORM_STACK_VERSION.to_string(),
        None => resolve_latest_platform_stack_version_with_token(ctx.github_token()),
    };

    // Step 1: Cilium loader + Node Ready wait
    reporter.report(Event::Stage {
        index: 1,
        total: total_steps,
        title: if options.skip_cilium {
            "Verifying nodes Ready (Cilium skipped)".into()
        } else {
            "Bootstrapping Cilium CNI".into()
        },
    });
    if !options.skip_cilium {
        if let Err(e) = tools.helm_repo_add(CILIUM_REPO_NAME, CILIUM_REPO_URL, reporter, cancel) {
            return step_error("cilium_repo_add", e);
        }
        let cilium_values = match cli_core::owner_only::write_temp_file(
            "apprafter-cilium-loader-",
            ".yaml",
            CILIUM_VALUES_YAML.as_bytes(),
        )
        .map_err(|e| CoreRescueTools::kube_other(format!("write tempfile cilium-values: {e}")))
        {
            Ok(f) => f,
            Err(e) => return step_error("cilium_values", e),
        };
        let mut set_values = Vec::new();
        if options.cilium_ipv4_only {
            set_values.push("ipv6.enabled=false".to_string());
        }
        let mut args = HelmUpgradeArgs {
            release: "cilium".into(),
            chart: "cilium/cilium".into(),
            version: Some(CILIUM_CHART_VERSION.into()),
            namespace: "kube-system".into(),
            values_path: cilium_values.path().to_path_buf(),
            kubeconfig_path: access.kubeconfig_path().to_path_buf(),
            set_values,
            fingerprint: None,
        };
        if let Err(e) = upgrade_unless_current(tools, &mut args, reporter, cancel) {
            return step_error("cilium_upgrade", e);
        }
    }
    if let Err(e) = tools.kubectl_wait(
        "node --all",
        None,
        "condition=Ready",
        options.node_ready_timeout_secs,
        reporter,
        cancel,
    ) {
        return step_error("node_ready_wait", e);
    }

    // Step 2: Argo CD loader + Deployment Available wait
    reporter.report(Event::Stage {
        index: 2,
        total: total_steps,
        title: "Bootstrapping Argo CD loader".into(),
    });
    if let Err(e) = tools.helm_repo_add(ARGO_REPO_NAME, ARGO_REPO_URL, reporter, cancel) {
        return step_error("argo_repo_add", e);
    }
    let argocd_values = match cli_core::owner_only::write_temp_file(
        "apprafter-argocd-loader-",
        ".yaml",
        ARGOCD_LOADER_VALUES_YAML.as_bytes(),
    )
    .map_err(|e| CoreRescueTools::kube_other(format!("write tempfile argocd-values: {e}")))
    {
        Ok(f) => f,
        Err(e) => return step_error("argocd_values", e),
    };
    let mut argo_args = HelmUpgradeArgs {
        release: "argocd".into(),
        chart: "argo/argo-cd".into(),
        version: Some(ARGOCD_CHART_VERSION.into()),
        namespace: "argocd".into(),
        values_path: argocd_values.path().to_path_buf(),
        kubeconfig_path: access.kubeconfig_path().to_path_buf(),
        set_values: Vec::new(),
        fingerprint: None,
    };
    if let Err(e) = upgrade_unless_current(tools, &mut argo_args, reporter, cancel) {
        return step_error("argocd_upgrade", e);
    }
    if let Err(e) = tools.kubectl_wait(
        "deployment/argocd-server",
        Some("argocd"),
        "condition=Available",
        options.argocd_timeout_secs,
        reporter,
        cancel,
    ) {
        return step_error("argocd_available_wait", e);
    }

    // Step 3: AppProjects + root Application/platform
    reporter.report(Event::Stage {
        index: 3,
        total: total_steps,
        title: "Applying AppProjects and root platform Application".into(),
    });
    let app_projects_yaml = render_app_projects();
    let projects_file = match cli_core::owner_only::write_temp_file(
        "apprafter-app-projects-",
        ".yaml",
        app_projects_yaml.as_bytes(),
    )
    .map_err(|e| CoreRescueTools::kube_other(format!("write tempfile app-projects: {e}")))
    {
        Ok(f) => f,
        Err(e) => return step_error("render_app_projects", e),
    };
    if let Err(e) = tools.kubectl_apply_server_side(
        projects_file.path(),
        APPRAFTER_CLI_FIELD_MANAGER,
        reporter,
        cancel,
    ) {
        return step_error("apply_app_projects", e);
    }

    let root_app_yaml = render_root_application(
        &platform_repo,
        &platform_version,
        options.skip_cilium,
        options.cilium_ipv4_only,
    );
    let root_app_file = match cli_core::owner_only::write_temp_file(
        "apprafter-root-application-",
        ".yaml",
        root_app_yaml.as_bytes(),
    )
    .map_err(|e| CoreRescueTools::kube_other(format!("write tempfile root-application: {e}")))
    {
        Ok(f) => f,
        Err(e) => return step_error("render_root_application", e),
    };
    if let Err(e) = tools.kubectl_apply_server_side(
        root_app_file.path(),
        APPRAFTER_CLI_FIELD_MANAGER,
        reporter,
        cancel,
    ) {
        return step_error("apply_root_application", e);
    }

    // Step 4: Wait for Synced, Healthy, and AppRafter CRDs
    reporter.report(Event::Stage {
        index: 4,
        total: total_steps,
        title: "Waiting for platform reconciliation and CRDs".into(),
    });
    for cond in [
        "jsonpath={.status.sync.status}=Synced",
        "jsonpath={.status.health.status}=Healthy",
    ] {
        if let Err(e) = tools.kubectl_wait(
            "applications.argoproj.io/platform",
            Some("argocd"),
            cond,
            options.reconcile_timeout_secs,
            reporter,
            cancel,
        ) {
            return step_error("platform_reconcile_wait", e);
        }
    }
    for crd in [
        "applications.apprafter.io",
        "platformstacks.apprafter.io",
        "sourcecredentials.apprafter.io",
    ] {
        let crd_ref = format!("crd/{crd}");
        if let Err(e) = tools.kubectl_wait(
            &crd_ref,
            None,
            "create",
            options.reconcile_timeout_secs,
            reporter,
            cancel,
        ) {
            return step_error("crd_create_wait", e);
        }
        if let Err(e) = tools.kubectl_wait(
            &crd_ref,
            None,
            "condition=Established",
            CRD_ESTABLISHED_TIMEOUT_SECS,
            reporter,
            cancel,
        ) {
            return step_error("crd_established_wait", e);
        }
    }

    // Step 5: Resolve origin firewall intent + SSA PlatformStack/default
    reporter.report(Event::Stage {
        index: 5,
        total: total_steps,
        title: "Applying PlatformStack/default".into(),
    });
    let target_cfg = load_active_target_config(&ctx.store(), Some(target.name()));
    let local_cf = target_cfg
        .as_ref()
        .and_then(|c| c.firewall.as_ref())
        .map(|f| f.cloudflare_origin);
    let live_cf = match access.kube().get(&STACK, cancel) {
        Ok(Some(stack)) => stack
            .pointer("/spec/firewall/cloudflareOrigin")
            .and_then(|v| v.as_bool()),
        Ok(None) | Err(_) => None,
    };
    let origin_fw = options.origin_firewall_manifest.or(local_cf).or(live_cf);
    let stack_yaml = render_platformstack_default(tier, None, origin_fw);
    let stack_file = match cli_core::owner_only::write_temp_file(
        "apprafter-platformstack-default-",
        ".yaml",
        stack_yaml.as_bytes(),
    )
    .map_err(|e| CoreRescueTools::kube_other(format!("write tempfile platformstack-default: {e}")))
    {
        Ok(f) => f,
        Err(e) => return step_error("render_platformstack", e),
    };
    let attempts = options.platformstack_apply_attempts.max(1);
    for attempt in 1..=attempts {
        match tools.kubectl_apply_server_side(
            stack_file.path(),
            APPRAFTER_CLI_FIELD_MANAGER,
            reporter,
            cancel,
        ) {
            Ok(()) => break,
            Err(_) if attempt < attempts => {
                reporter.report(Event::Notice {
                    message: format!(
                        "PlatformStack apply attempt {attempt}/{attempts} awaiting webhook readiness; retrying…"
                    ),
                });
                sleep_cancellable(options.platformstack_apply_backoff, cancel)?;
            }
            Err(e) => return step_error("apply_platformstack", e),
        }
    }

    // Step 6: Ingress datapath readiness gate
    reporter.report(Event::Stage {
        index: 6,
        total: total_steps,
        title: if options.skip_cilium {
            "Rescue complete (Cilium ingress gate skipped)".into()
        } else {
            "Verifying ingress datapath".into()
        },
    });
    if !options.skip_cilium {
        if let Err(e) = wait_for_ingress_datapath(tools, &options, reporter, cancel) {
            return step_error("ingress_datapath_wait", e);
        }
    }

    Ok(RescueExecuted::Completed {
        platform_version,
        tier,
        steps_completed: total_steps,
    })
}

fn step_error(step: &str, err: CoreError) -> CoreResult<RescueExecuted> {
    if matches!(err, CoreError::Cancelled) {
        return Err(err);
    }
    Ok(RescueExecuted::Failed {
        step: step.to_string(),
        detail: err.to_string(),
    })
}

fn upgrade_unless_current(
    tools: &dyn RescueTools,
    args: &mut HelmUpgradeArgs,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let fp = loader_fingerprint(args)
        .map_err(|e| CoreRescueTools::kube_other(format!("loader fingerprint: {e}")))?;
    if tools.helm_release_is_current(&args.release, &args.namespace, &fp, cancel)? {
        reporter.report(Event::Notice {
            message: format!(
                "Helm release {}/{} already current.",
                args.namespace, args.release
            ),
        });
        return Ok(());
    }
    args.fingerprint = Some(fp);
    tools.helm_upgrade_install(args, reporter, cancel)
}

fn wait_for_ingress_datapath(
    tools: &dyn RescueTools,
    options: &RescueOptions,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let gw_crd = "crd/gatewayclasses.gateway.networking.k8s.io";
    tools.kubectl_wait(
        gw_crd,
        None,
        "create",
        options.reconcile_timeout_secs,
        reporter,
        cancel,
    )?;
    tools.kubectl_wait(
        gw_crd,
        None,
        "condition=Established",
        CRD_ESTABLISHED_TIMEOUT_SECS,
        reporter,
        cancel,
    )?;
    tools
        .kubectl_wait(
            "gatewayclasses.gateway.networking.k8s.io/cilium",
            None,
            "create",
            DEFAULT_WAIT_TIMEOUT_SECS,
            reporter,
            cancel,
        )
        .map_err(|e| CoreRescueTools::kube_other(format!("{e}\n{INGRESS_DATAPATH_REMEDY}")))?;

    let attempts = options.pod_age_retry_attempts.max(1);
    for attempt in 1..=attempts {
        match cilium_pods_older_than_gateway_crds(tools, cancel)? {
            None => break,
            Some(stale) if stale.is_empty() => break,
            Some(stale) if attempt < attempts => {
                reporter.report(Event::Notice {
                    message: format!(
                        "Cilium pods predate Gateway API CRDs ({}) — awaiting wave -20 rollout ({attempt}/{attempts})…",
                        stale.join(", ")
                    ),
                });
                sleep_cancellable(options.pod_age_retry_backoff, cancel)?;
            }
            Some(stale) => {
                return Err(CoreRescueTools::kube_other(format!(
                    "Cilium pods started before Gateway API CRDs existed: {}\n{INGRESS_DATAPATH_REMEDY}",
                    stale.join(", ")
                )));
            }
        }
    }

    tools
        .kubectl_wait(
            "gatewayclasses.gateway.networking.k8s.io/cilium",
            None,
            "condition=Accepted",
            DEFAULT_WAIT_TIMEOUT_SECS,
            reporter,
            cancel,
        )
        .map_err(|e| CoreRescueTools::kube_other(format!("{e}\n{INGRESS_DATAPATH_REMEDY}")))?;

    if tools
        .kubectl_get_raw_optional(PLATFORM_GATEWAY_RAW_PATH, cancel)?
        .is_some()
    {
        tools.kubectl_wait(
            "gateways.gateway.networking.k8s.io/platform",
            Some(PLATFORMSTACK_NAMESPACE),
            "condition=Programmed=True",
            GATEWAY_PROGRAMMED_TIMEOUT_SECS,
            reporter,
            cancel,
        )?;
    }
    Ok(())
}

fn cilium_pods_older_than_gateway_crds(
    tools: &dyn RescueTools,
    cancel: &CancellationToken,
) -> CoreResult<Option<Vec<String>>> {
    let Some(crd_raw) = tools.kubectl_get_raw_optional(GATEWAYCLASS_CRD_RAW_PATH, cancel)? else {
        return Ok(None);
    };
    let Ok(crd_val) = serde_json::from_str::<Value>(&crd_raw) else {
        return Ok(None);
    };
    let Some(crd_ts) = crd_val
        .pointer("/metadata/creationTimestamp")
        .and_then(|v| v.as_str())
        .and_then(parse_k8s_timestamp)
    else {
        return Ok(None);
    };

    let mut stale = Vec::new();
    for selector in ["k8s-app=cilium", "io.cilium/app=operator"] {
        let pods = tools.kubectl_get_pods_json("kube-system", selector, cancel)?;
        let Some(items) = pods.get("items").and_then(|v| v.as_array()) else {
            return Ok(None);
        };
        if items.is_empty() {
            return Ok(Some(vec![format!("<no pods matching {selector}>")]));
        }
        for pod in items {
            if pod.pointer("/metadata/deletionTimestamp").is_some() {
                continue;
            }
            let name = pod
                .pointer("/metadata/name")
                .and_then(|v| v.as_str())
                .unwrap_or("<unknown>");
            let pod_ts = pod
                .pointer("/metadata/creationTimestamp")
                .and_then(|v| v.as_str())
                .and_then(parse_k8s_timestamp);
            match pod_ts {
                Some(ts) if ts >= crd_ts => {}
                Some(_) | None => stale.push(name.to_string()),
            }
        }
    }
    Ok(Some(stale))
}

fn parse_k8s_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

pub(crate) fn render_app_projects() -> String {
    let project = |name: &str, description: &str, server: &str| {
        format!(
            r#"---
apiVersion: argoproj.io/v1alpha1
kind: AppProject
metadata:
  name: {name}
  namespace: argocd
  annotations:
    argocd.argoproj.io/sync-wave: "-30"
  labels:
    apprafter.io/managed-by: apprafter
    apprafter.io/source: platform-stack
spec:
  description: {description}
  sourceRepos:
    - '*'
  destinations:
    - namespace: '*'
      server: {server}
  clusterResourceWhitelist:
    - group: '*'
      kind: '*'
  namespaceResourceWhitelist:
    - group: '*'
      kind: '*'
"#
        )
    };
    format!(
        "# SPDX-License-Identifier: FSL-1.1-Apache-2.0\n{}{}{}",
        project(
            "default",
            "Default project — unrestricted; hosts the root platform Application + ad-hoc Applications.",
            "'*'",
        ),
        project(
            "platform",
            "Platform components — umbrella chart payload.",
            "https://kubernetes.default.svc",
        ),
        project(
            "platform-providers",
            "Platform service providers (CNPG, Dragonfly, NATS, Kamaji, …).",
            "https://kubernetes.default.svc",
        ),
    )
}

pub(crate) fn render_root_application(
    repo_url: &str,
    chart_version: &str,
    skip_cilium: bool,
    cilium_ipv4_only: bool,
) -> String {
    let helm_block = if skip_cilium {
        "\n    helm:\n      valuesObject:\n        components:\n          cilium:\n            enabled: false"
    } else if cilium_ipv4_only {
        "\n    helm:\n      valuesObject:\n        components:\n          cilium:\n            values:\n              ipv6:\n                enabled: false"
    } else {
        ""
    };
    format!(
        r#"# SPDX-License-Identifier: FSL-1.1-Apache-2.0
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: platform
  namespace: argocd
spec:
  project: default
  source:
    repoURL: "{repo_url}"
    chart: {chart_name}
    targetRevision: "{chart_version}"{helm_block}
  destination:
    server: https://kubernetes.default.svc
    namespace: argocd
  syncPolicy:
    automated:
      prune: true
      selfHeal: true
    syncOptions:
      - CreateNamespace=true
      - ServerSideApply=true
  ignoreDifferences:
    - group: gateway.networking.k8s.io
      kind: Gateway
      name: platform
      namespace: apprafter-system
      jqPathExpressions:
        - .spec.listeners[] | select(.tls) | .tls.certificateRefs[].group
    - group: gateway.networking.k8s.io
      kind: HTTPRoute
      name: platform-http-redirect
      namespace: apprafter-system
      jqPathExpressions:
        - .spec.parentRefs[].group
        - .spec.parentRefs[].kind
        - .spec.rules[].matches
"#,
        chart_name = APPRAFTER_PLATFORM_STACK_CHART_NAME,
    )
}

pub(crate) fn render_platformstack_default(
    tier: u8,
    domain: Option<&str>,
    origin_firewall: Option<bool>,
) -> String {
    let domain_line = match domain {
        Some(d) => format!("    domain: \"{d}\"\n"),
        None => String::new(),
    };
    let firewall_block = match origin_firewall {
        Some(on) => format!("  firewall:\n    cloudflareOrigin: {on}\n"),
        None => String::new(),
    };
    let auto_upgrade = matches!(tier, 1);
    format!(
        r#"# SPDX-License-Identifier: FSL-1.1-Apache-2.0
apiVersion: apprafter.io/v1alpha1
kind: PlatformStack
metadata:
  name: default
  namespace: apprafter-system
spec:
  channel: stable
  autoUpgrade: {auto_upgrade}
{firewall_block}  source:
    upstream: "oci://{repo}/{chart}"
    repoURL: "oci://{repo}/{chart}"
    checkInterval: 6h
  values:
    tier: {tier}
{domain_line}"#,
        repo = APPRAFTER_PLATFORM_STACK_DEFAULT_REPO,
        chart = APPRAFTER_PLATFORM_STACK_CHART_NAME,
    )
}

fn sleep_cancellable(duration: Duration, cancel: &CancellationToken) -> CoreResult<()> {
    let end = std::time::Instant::now() + duration;
    let slice = Duration::from_millis(50);
    while std::time::Instant::now() < end {
        cancel.check()?;
        let remaining = end.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(slice));
    }
    cancel.check()?;
    Ok(())
}

#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::context::PathSource;
    use crate::report::CollectReporter;
    use crate::target::testkit;
    use cli_state::{State, StatePaths};

    struct FakeRescueTools {
        calls: Mutex<Vec<String>>,
        cilium_current: bool,
        pods: Value,
        gateway_present: bool,
    }

    impl FakeRescueTools {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                cilium_current: false,
                pods: json!({
                    "items": [{
                        "metadata": {
                            "name": "cilium-abc",
                            "creationTimestamp": "2026-12-08T12:05:00Z"
                        }
                    }]
                }),
                gateway_present: true,
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl RescueTools for FakeRescueTools {
        fn helm_repo_add(
            &self,
            name: &str,
            url: &str,
            _reporter: &dyn Reporter,
            cancel: &CancellationToken,
        ) -> CoreResult<()> {
            cancel.check()?;
            self.calls
                .lock()
                .unwrap()
                .push(format!("helm repo add {name} {url}"));
            Ok(())
        }

        fn helm_release_is_current(
            &self,
            release: &str,
            _namespace: &str,
            _fingerprint: &str,
            cancel: &CancellationToken,
        ) -> CoreResult<bool> {
            cancel.check()?;
            self.calls
                .lock()
                .unwrap()
                .push(format!("helm current {release}"));
            Ok(release == "cilium" && self.cilium_current)
        }

        fn helm_upgrade_install(
            &self,
            args: &HelmUpgradeArgs,
            _reporter: &dyn Reporter,
            cancel: &CancellationToken,
        ) -> CoreResult<()> {
            cancel.check()?;
            self.calls
                .lock()
                .unwrap()
                .push(format!("helm upgrade {} {}", args.release, args.chart));
            Ok(())
        }

        fn kubectl_apply_server_side(
            &self,
            manifest_path: &Path,
            field_manager: &str,
            _reporter: &dyn Reporter,
            cancel: &CancellationToken,
        ) -> CoreResult<()> {
            cancel.check()?;
            let body = std::fs::read_to_string(manifest_path).unwrap_or_default();
            let kind = body
                .lines()
                .find(|l| l.starts_with("kind:"))
                .unwrap_or("kind:?");
            self.calls
                .lock()
                .unwrap()
                .push(format!("kubectl ssa {field_manager} {kind}"));
            Ok(())
        }

        fn kubectl_wait(
            &self,
            resource_ref: &str,
            namespace: Option<&str>,
            condition_expr: &str,
            _timeout_seconds: u64,
            _reporter: &dyn Reporter,
            cancel: &CancellationToken,
        ) -> CoreResult<()> {
            cancel.check()?;
            self.calls.lock().unwrap().push(format!(
                "kubectl wait {} {:?} {}",
                resource_ref, namespace, condition_expr
            ));
            Ok(())
        }

        fn kubectl_get_raw_optional(
            &self,
            raw_path: &str,
            cancel: &CancellationToken,
        ) -> CoreResult<Option<String>> {
            cancel.check()?;
            if raw_path == GATEWAYCLASS_CRD_RAW_PATH {
                return Ok(Some(
                    json!({ "metadata": { "creationTimestamp": "2026-12-08T12:00:00Z" } })
                        .to_string(),
                ));
            }
            if raw_path == PLATFORM_GATEWAY_RAW_PATH && self.gateway_present {
                return Ok(Some("{}".into()));
            }
            Ok(None)
        }

        fn kubectl_get_pods_json(
            &self,
            _namespace: &str,
            _selector: &str,
            cancel: &CancellationToken,
        ) -> CoreResult<Value> {
            cancel.check()?;
            Ok(self.pods.clone())
        }
    }

    #[cfg(unix)]
    fn setup_access_with_tools(
        bin_dir: &Path,
        ctx: &Context,
        target_name: &str,
    ) -> (Context, ClusterAccess, TargetRef) {
        crate::kube::tests::fake_kubectl(bin_dir, "printf '%s' '{\"spec\":{}}'\n");
        let helm_path = bin_dir.join("helm");
        std::fs::write(&helm_path, "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&helm_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ctx = ctx
            .clone()
            .with_tool_search_path(bin_dir.into(), PathSource::Explicit);
        let server = json!({
            "server_id": 7,
            "server_name": "n",
            "kubeconfig_yaml": "apiVersion: v1\nkind: Config\n"
        });
        State {
            hetzner_cloud: Some(serde_json::from_value(server).unwrap()),
            ..Default::default()
        }
        .save(&StatePaths::for_active_target(&ctx.store(), target_name))
        .unwrap();
        let target = TargetRef::named(&ctx, target_name).unwrap();
        let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
        (ctx, access, target)
    }

    #[cfg(unix)]
    #[test]
    fn rescue_execute_full_flow_and_fingerprint_skip_and_skip_cilium() {
        let (dir, ctx) = testkit::store(&["prod", "staging"], Some("prod"));
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let (ctx, access, _) = setup_access_with_tools(&bin, &ctx, "prod");
        let cancel = CancellationToken::new();

        let opts = RescueOptions {
            platform_version: Some("0.2.99".into()),
            pod_age_retry_attempts: 1,
            pod_age_retry_backoff: Duration::from_millis(1),
            platformstack_apply_attempts: 1,
            platformstack_apply_backoff: Duration::from_millis(1),
            ..Default::default()
        };
        let plan = match rescue_prepare(&ctx, &access, opts, &cancel).unwrap() {
            RescuePrepared::Ready { plan, .. } => {
                assert_eq!(plan.class, PlanClass::Destructive);
                *plan
            }
        };

        let mut tools = FakeRescueTools::new();
        tools.cilium_current = true;
        let reporter = CollectReporter::default();
        let outcome = rescue_execute_with(&ctx, &access, &tools, plan, &reporter, &cancel).unwrap();
        assert_eq!(
            outcome,
            RescueExecuted::Completed {
                platform_version: "0.2.99".into(),
                tier: 1,
                steps_completed: 6,
            }
        );
        let calls = tools.calls();
        assert!(calls.iter().any(|c| c == "helm current cilium"));
        assert!(!calls.iter().any(|c| c.starts_with("helm upgrade cilium")));
        assert!(calls.iter().any(|c| c.starts_with("helm upgrade argocd")));
        assert!(calls.iter().any(|c| c.contains("Programmed=True")));

        // skip_cilium skips cilium loader and ingress datapath wait
        let skip_opts = RescueOptions {
            skip_cilium: true,
            platform_version: Some("0.2.99".into()),
            ..Default::default()
        };
        let skip_plan = match rescue_prepare(&ctx, &access, skip_opts, &cancel).unwrap() {
            RescuePrepared::Ready { plan, .. } => *plan,
        };
        let tools_skip = FakeRescueTools::new();
        let skip_out =
            rescue_execute_with(&ctx, &access, &tools_skip, skip_plan, &reporter, &cancel).unwrap();
        assert!(matches!(skip_out, RescueExecuted::Completed { .. }));
        assert!(!tools_skip.calls().iter().any(|c| c.contains("cilium")));

        // Stale pod fails ingress gate with Failed outcome
        let mut stale_tools = FakeRescueTools::new();
        stale_tools.pods = json!({
            "items": [{
                "metadata": {
                    "name": "cilium-stale",
                    "creationTimestamp": "2026-12-08T11:50:00Z"
                }
            }]
        });
        let stale_opts = RescueOptions {
            platform_version: Some("0.2.99".into()),
            pod_age_retry_attempts: 1,
            pod_age_retry_backoff: Duration::from_millis(1),
            ..Default::default()
        };
        let stale_plan = match rescue_prepare(&ctx, &access, stale_opts, &cancel).unwrap() {
            RescuePrepared::Ready { plan, .. } => *plan,
        };
        let stale_out =
            rescue_execute_with(&ctx, &access, &stale_tools, stale_plan, &reporter, &cancel)
                .unwrap();
        assert!(matches!(
            stale_out,
            RescueExecuted::Failed { ref step, .. } if step == "ingress_datapath_wait"
        ));
    }
}
