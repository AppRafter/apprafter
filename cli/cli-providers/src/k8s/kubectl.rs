// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Wrapper around the `kubectl` binary. Real impl shells out;
//! tests inject fakes via the `KubectlRunner` trait.

use std::path::{Path, PathBuf};
use std::process::Command;

use cli_core::kubectl_cache::process_env;
use cli_core::{CliError, Result};

/// Pinned Gateway API release. Bumped in lockstep with the v1.4
/// CRD admission work that lives in plan.md sub-phase 1.7.
pub const GATEWAY_API_VERSION: &str = "v1.2.1";

/// Field manager identity used by `apprafter`-driven
/// server-side `kubectl apply` calls. Mirrors the operator's
/// `apprafter-operator` field manager so cluster-side ownership
/// is clear from `metadata.managedFields`.
pub const APPRAFTER_CLI_FIELD_MANAGER: &str = "apprafter-cli";

/// Dedicated field manager for `apprafter platform egress set`. Distinct
/// from [`APPRAFTER_CLI_FIELD_MANAGER`] ON PURPOSE: `cluster-bootstrap`
/// seeds the singleton PlatformStack (with the REQUIRED `spec.source` and
/// `spec.values`) under `apprafter-cli`. If `egress set` re-applied its
/// partial `spec.network.egress.profile` object under that SAME manager,
/// server-side apply would PRUNE the source/values fields `apprafter-cli`
/// previously owned but no longer lists, and the apiserver then rejects the
/// PlatformStack as invalid (`spec.source` / `spec.values` Required value).
/// A separate manager owns ONLY the egress subtree, so SSA merges it onto
/// the bootstrap-owned fields instead of pruning them. The name is also
/// deliberately NOT Argo-CD-shaped, so `egress_field_appears_git_managed`
/// never mistakes it for a git owner. (Walk-found, 2.10 / ADR 0045.)
pub const APPRAFTER_CLI_EGRESS_FIELD_MANAGER: &str = "apprafter-cli-egress";

/// Dedicated field manager for the image pin written by `apprafter app
/// rollback` and removed by `apprafter app unpin` (ADR 0059).
///
/// **This manager must own exactly the two pin annotations and nothing
/// else, ever.** Un-pinning works by re-applying the SAME body with the keys
/// omitted, and server-side apply then prunes whatever this manager owned
/// and no longer lists. Give it a second field to own and the un-pin would
/// silently delete that too — which is
/// [`APPRAFTER_CLI_EGRESS_FIELD_MANAGER`]'s defect reappearing at a new
/// address.
///
/// Deliberately not Argo-CD-shaped, so the pre-write ownership check never
/// mistakes our own previous write for a git owner.
pub const APPRAFTER_CLI_PIN_FIELD_MANAGER: &str = "apprafter-cli-pin";

/// Dedicated field manager for `apprafter app restart` (ADR 0064).
///
/// It owns two things, on two different objects: the pod-template
/// annotation on the rendered `Deployment`, whose change is what makes
/// Kubernetes roll the pods, and the restart record on the AppRafter
/// `Application` CR.
///
/// Separate from [`APPRAFTER_CLI_PIN_FIELD_MANAGER`] because that one
/// "must own exactly the two pin annotations and nothing else, ever" —
/// `unpin` re-applies its body with the keys omitted and server-side
/// apply prunes whatever it owned. Writing a restart record under it
/// would make the next `app unpin` silently delete the record too.
///
/// **It must never carry a field it does not intend to own.** The apply
/// body is a partial `Deployment` naming one annotation key, measured to
/// register as `f:annotations` → that key alone, leaving `replicas` and
/// the operator's image untouched. A body naming `spec.replicas` would
/// make this manager an owner of the replica count and put it in
/// conflict with the operator on every reconcile.
///
/// Deliberately not Argo-CD-shaped, for the same reason as its
/// neighbours: an ownership guard must never mistake our own previous
/// write for a git owner.
pub const APPRAFTER_CLI_RESTART_FIELD_MANAGER: &str = "apprafter-cli-restart";

/// URL of the upstream "standard install" YAML — Gateway, HTTPRoute,
/// GRPCRoute, ReferenceGrant CRDs (the conformance baseline).
pub fn gateway_api_crds_url() -> String {
    format!(
        "https://github.com/kubernetes-sigs/gateway-api/releases/download/{GATEWAY_API_VERSION}/standard-install.yaml"
    )
}

#[derive(Debug, Clone)]
pub enum ManifestSource {
    Url(String),
    Path(PathBuf),
}

pub trait KubectlRunner {
    fn apply_manifest(&self, source: &ManifestSource, kubeconfig_path: &Path) -> Result<()>;

    /// Apply a manifest using **server-side apply** with the
    /// supplied field manager. MUST be used for manifests carrying
    /// sensitive data (e.g. Secrets emitted via `stringData:`).
    /// Server-side apply tracks ownership in
    /// `metadata.managedFields` instead of the
    /// `kubectl.kubernetes.io/last-applied-configuration`
    /// annotation, which otherwise stores the entire applied
    /// manifest as plaintext JSON (= raw-token leak for Secrets
    /// with `stringData`). `--force-conflicts` is passed so
    /// resources that pre-exist with client-side ownership migrate
    /// cleanly to the new field manager on first SSA apply.
    fn apply_manifest_server_side(
        &self,
        source: &ManifestSource,
        kubeconfig_path: &Path,
        field_manager: &str,
    ) -> Result<()>;

    /// Read a single key from a Kubernetes Secret and return its
    /// base64-decoded contents as a UTF-8 string. Used by
    /// `apprafter argocd-password` to retrieve the
    /// `argocd-initial-admin-secret` value.
    fn get_secret_value(
        &self,
        secret_name: &str,
        namespace: &str,
        key: &str,
        kubeconfig_path: &Path,
    ) -> Result<String>;

    /// Block until a resource matches a `--for=<condition>`
    /// predicate. Wraps `kubectl wait`. Used by the post-1.70
    /// `cluster-bootstrap` to:
    ///
    ///   1. Wait for the Argo CD server Deployment to become
    ///      Available after the loader Helm install
    ///      (`--for=condition=Available deployment/argocd-server`).
    ///   2. Wait for the root `Application platform` to report
    ///      `status.health.status: Healthy` after the chart
    ///      pull begins (`--for=jsonpath='{.status.health.status}'=Healthy
    ///      application/platform`).
    ///
    /// `resource_ref` is a kubectl-style reference: either
    /// `<kind>/<name>` (e.g. `deployment/argocd-server`) or
    /// `<kind> -l <selector>` patterns — pass the whole string
    /// verbatim and the wrapper splits on whitespace for
    /// `Command::args`. `namespace` is `Some(ns)` for
    /// namespaced resources (Deployment, Application), `None`
    /// for cluster-scoped (Node, CustomResourceDefinition);
    /// the wrapper emits `-n <ns>` only when `Some`.
    /// `condition_expr` is the value passed to `--for=` (e.g.
    /// `condition=Available` or
    /// `jsonpath={.status.health.status}=Healthy`). Timeout is
    /// applied as `--timeout=<n>s`.
    fn wait_for_condition(
        &self,
        resource_ref: &str,
        namespace: Option<&str>,
        condition_expr: &str,
        timeout_seconds: u64,
        kubeconfig_path: &Path,
    ) -> Result<()>;

    /// Read a raw API path through the kube apiserver
    /// (`kubectl get --raw <path>`) and return the response body
    /// verbatim. Used by the sealing flow (1.79c) to fetch the
    /// sealed-secrets controller's public cert over the
    /// TLS-authenticated kube API service proxy — no direct pod
    /// network is needed (the default-deny NetworkPolicy does not
    /// block apiserver-proxied requests).
    fn get_raw(&self, path: &str, kubeconfig_path: &Path) -> Result<String>;
}

#[derive(Debug, Default)]
pub struct KubectlCli;

/// The mandatory no-cache acquisition of a managed site's literal `kubectl` (ADR 0072):
/// the shared `process_env` factory snapshots the ambient inputs, prepares the retained
/// marker and stamps exactly one `--cache-dir <marker path>` pair onto the caller's
/// command, keeping the program exactly as given — no tool resolution, no `PATH` lookup,
/// no environment beyond the caller's own. `site` names the caller in the refusal. A
/// snapshot or preparation failure returns the site's existing error family with the
/// typed cause's text preserved, and builds no command at all: nothing is launched,
/// there is no fallback.
fn prepared_kubectl(site: &str) -> Result<Command> {
    process_env::command("kubectl")
        .map_err(|e| CliError::Other(format!("prepare kubectl {site} (no-cache marker): {e}")))
}

/// Narrow extracted builders (WI-861): each site's own argv and `KUBECONFIG` decoration,
/// carried over unchanged from the construction that preceded the no-cache factory, so
/// the argv shape stays testable without reaching the ambient marker factory. Applied to
/// the already-prepared command only, after the factory succeeded; nothing here launches
/// anything.
fn decorate_apply(c: &mut Command, source: &ManifestSource, kubeconfig_path: &Path) {
    c.arg("apply").arg("-f");
    match source {
        ManifestSource::Url(u) => {
            c.arg(u);
        }
        ManifestSource::Path(p) => {
            c.arg(p);
        }
    }
    c.env("KUBECONFIG", kubeconfig_path);
}

fn decorate_apply_server_side(
    c: &mut Command,
    source: &ManifestSource,
    kubeconfig_path: &Path,
    field_manager: &str,
) {
    c.arg("apply")
        .arg("--server-side")
        .arg(format!("--field-manager={field_manager}"))
        .arg("--force-conflicts")
        .arg("-f");
    match source {
        ManifestSource::Url(u) => {
            c.arg(u);
        }
        ManifestSource::Path(p) => {
            c.arg(p);
        }
    }
    c.env("KUBECONFIG", kubeconfig_path);
}

fn decorate_wait(
    c: &mut Command,
    resource_ref: &str,
    namespace: Option<&str>,
    condition_expr: &str,
    timeout_seconds: u64,
    kubeconfig_path: &Path,
) {
    // `resource_ref` may contain spaces (e.g.
    // `pod -l app.kubernetes.io/name=argocd-server`); split
    // on whitespace and feed each token as a separate arg
    // so `Command` doesn't quote the whole thing as one
    // positional argument.
    c.arg("wait");
    for tok in resource_ref.split_whitespace() {
        c.arg(tok);
    }
    if let Some(ns) = namespace {
        c.arg("-n").arg(ns);
    }
    c.arg(format!("--for={condition_expr}"))
        .arg(format!("--timeout={timeout_seconds}s"))
        .env("KUBECONFIG", kubeconfig_path);
}

fn decorate_get_secret(
    c: &mut Command,
    secret_name: &str,
    namespace: &str,
    key: &str,
    kubeconfig_path: &Path,
) {
    c.arg("get")
        .arg("secret")
        .arg(secret_name)
        .arg("-n")
        .arg(namespace)
        .arg("-o")
        .arg(format!("jsonpath={{.data.{key}}}"))
        .env("KUBECONFIG", kubeconfig_path);
}

fn decorate_get_raw(c: &mut Command, path: &str, kubeconfig_path: &Path) {
    c.arg("get")
        .arg("--raw")
        .arg(path)
        .env("KUBECONFIG", kubeconfig_path);
}

impl KubectlCli {
    /// `kubectl apply -f <source>` with the site's kubeconfig, over the mandatory no-cache
    /// marker (ADR 0072). No command exists when the marker cannot be prepared.
    fn build_apply_command(source: &ManifestSource, kubeconfig_path: &Path) -> Result<Command> {
        let mut c = prepared_kubectl("apply -f")?;
        decorate_apply(&mut c, source, kubeconfig_path);
        Ok(c)
    }

    /// `kubectl apply --server-side` with the field manager, over the mandatory no-cache
    /// marker (ADR 0072). No command exists when the marker cannot be prepared.
    fn build_apply_server_side_command(
        source: &ManifestSource,
        kubeconfig_path: &Path,
        field_manager: &str,
    ) -> Result<Command> {
        let mut c = prepared_kubectl("apply --server-side")?;
        decorate_apply_server_side(&mut c, source, kubeconfig_path, field_manager);
        Ok(c)
    }

    /// `kubectl wait` with the resource reference, over the mandatory no-cache marker
    /// (ADR 0072). No command exists when the marker cannot be prepared.
    fn build_wait_command(
        resource_ref: &str,
        namespace: Option<&str>,
        condition_expr: &str,
        timeout_seconds: u64,
        kubeconfig_path: &Path,
    ) -> Result<Command> {
        let mut c = prepared_kubectl("wait")?;
        decorate_wait(
            &mut c,
            resource_ref,
            namespace,
            condition_expr,
            timeout_seconds,
            kubeconfig_path,
        );
        Ok(c)
    }

    /// `kubectl get secret … -o jsonpath`, over the mandatory no-cache marker (ADR 0072).
    /// No command exists when the marker cannot be prepared.
    fn build_get_secret_command(
        secret_name: &str,
        namespace: &str,
        key: &str,
        kubeconfig_path: &Path,
    ) -> Result<Command> {
        let mut c = prepared_kubectl("get secret")?;
        decorate_get_secret(&mut c, secret_name, namespace, key, kubeconfig_path);
        Ok(c)
    }

    /// `kubectl get --raw`, over the mandatory no-cache marker (ADR 0072). No command
    /// exists when the marker cannot be prepared.
    fn build_get_raw_command(path: &str, kubeconfig_path: &Path) -> Result<Command> {
        let mut c = prepared_kubectl("get --raw")?;
        decorate_get_raw(&mut c, path, kubeconfig_path);
        Ok(c)
    }
}

impl KubectlRunner for KubectlCli {
    fn apply_manifest(&self, source: &ManifestSource, kubeconfig_path: &Path) -> Result<()> {
        let status = Self::build_apply_command(source, kubeconfig_path)?
            .status()
            .map_err(|e| CliError::Other(format!("spawn kubectl: {e}")))?;
        if !status.success() {
            return Err(CliError::Other(format!(
                "kubectl apply -f failed (exit {:?})",
                status.code()
            )));
        }
        Ok(())
    }

    fn apply_manifest_server_side(
        &self,
        source: &ManifestSource,
        kubeconfig_path: &Path,
        field_manager: &str,
    ) -> Result<()> {
        let status = Self::build_apply_server_side_command(source, kubeconfig_path, field_manager)?
            .status()
            .map_err(|e| CliError::Other(format!("spawn kubectl: {e}")))?;
        if !status.success() {
            return Err(CliError::Other(format!(
                "kubectl apply --server-side --field-manager={field_manager} -f failed (exit {:?})",
                status.code()
            )));
        }
        Ok(())
    }

    fn get_secret_value(
        &self,
        secret_name: &str,
        namespace: &str,
        key: &str,
        kubeconfig_path: &Path,
    ) -> Result<String> {
        use base64::Engine;
        let output = Self::build_get_secret_command(secret_name, namespace, key, kubeconfig_path)?
            .output()
            .map_err(|e| CliError::Other(format!("spawn kubectl: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            return Err(CliError::Other(format!(
                "kubectl get secret {secret_name} -n {namespace} -o jsonpath failed (exit {:?}): {stderr}",
                output.status.code()
            )));
        }
        let b64 = String::from_utf8(output.stdout)
            .map_err(|e| CliError::Other(format!("kubectl stdout not utf-8: {e}")))?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| {
                CliError::Other(format!(
                    "decode secret {secret_name}/{key} (raw bytes were not valid base64): {e}"
                ))
            })?;
        String::from_utf8(decoded)
            .map_err(|e| CliError::Other(format!("secret {secret_name}/{key} is not utf-8: {e}")))
    }

    fn wait_for_condition(
        &self,
        resource_ref: &str,
        namespace: Option<&str>,
        condition_expr: &str,
        timeout_seconds: u64,
        kubeconfig_path: &Path,
    ) -> Result<()> {
        let output = Self::build_wait_command(
            resource_ref,
            namespace,
            condition_expr,
            timeout_seconds,
            kubeconfig_path,
        )?
        .output()
        .map_err(|e| CliError::Other(format!("spawn kubectl wait: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            let ns_disp = namespace.map(|n| format!("-n {n} ")).unwrap_or_default();
            return Err(CliError::Other(format!(
                "kubectl wait {resource_ref} {ns_disp}--for={condition_expr} \
                 --timeout={timeout_seconds}s failed (exit {:?}): {stderr}",
                output.status.code()
            )));
        }
        Ok(())
    }

    fn get_raw(&self, path: &str, kubeconfig_path: &Path) -> Result<String> {
        let output = Self::build_get_raw_command(path, kubeconfig_path)?
            .output()
            .map_err(|e| CliError::Other(format!("spawn kubectl get --raw: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            return Err(CliError::Other(format!(
                "kubectl get --raw {path} failed (exit {:?}): {stderr}",
                output.status.code()
            )));
        }
        String::from_utf8(output.stdout)
            .map_err(|e| CliError::Other(format!("kubectl get --raw {path} stdout not utf-8: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    /// The exact hand-over the prepared factory gives a site before decoration: the bare
    /// literal command with nothing else. Decoration tests only — the full prepared-command
    /// proofs (program, cache pair, `KUBECONFIG`, fail-closed refusal) run in the child
    /// harness at the bottom of this module, under an owned `APPRAFTER_CONFIG_DIR`.
    fn bare_kubectl() -> Command {
        Command::new("kubectl")
    }

    #[test]
    fn apply_url_command_passes_minus_f_with_the_url() {
        let mut cmd = bare_kubectl();
        decorate_apply(
            &mut cmd,
            &ManifestSource::Url("https://example.com/x.yaml".into()),
            Path::new("/tmp/kubeconfig"),
        );
        let args = argv(&cmd);
        assert_eq!(args, vec!["apply", "-f", "https://example.com/x.yaml"]);
    }

    #[test]
    fn apply_path_command_passes_minus_f_with_the_path() {
        let mut cmd = bare_kubectl();
        decorate_apply(
            &mut cmd,
            &ManifestSource::Path("/tmp/m.yaml".into()),
            Path::new("/tmp/kubeconfig"),
        );
        let args = argv(&cmd);
        assert_eq!(args, vec!["apply", "-f", "/tmp/m.yaml"]);
    }

    #[test]
    fn get_raw_command_passes_get_minus_minus_raw_with_the_path() {
        let mut cmd = bare_kubectl();
        decorate_get_raw(
            &mut cmd,
            "/api/v1/namespaces/apprafter-system/services/http:sealed-secrets-controller:http/proxy/v1/cert.pem",
            Path::new("/tmp/kubeconfig"),
        );
        let args = argv(&cmd);
        assert_eq!(
            args,
            vec![
                "get",
                "--raw",
                "/api/v1/namespaces/apprafter-system/services/http:sealed-secrets-controller:http/proxy/v1/cert.pem",
            ]
        );
    }

    #[test]
    fn gateway_api_crds_url_points_at_standard_install_for_pinned_version() {
        let url = gateway_api_crds_url();
        assert!(url.contains(GATEWAY_API_VERSION), "{url}");
        assert!(url.ends_with("/standard-install.yaml"), "{url}");
        assert!(url.starts_with("https://"), "{url}");
    }

    #[test]
    fn apply_server_side_command_passes_field_manager_and_force_conflicts() {
        // Regression guard for v0.1.68 fix: secret-bearing manifests
        // MUST use server-side apply so the raw stringData payload
        // does not leak into the
        // `kubectl.kubernetes.io/last-applied-configuration`
        // annotation. The command must include
        // `--server-side`, `--field-manager=apprafter-cli`, and
        // `--force-conflicts` (so an existing client-side-applied
        // resource can migrate ownership cleanly on first SSA run).
        let mut cmd = bare_kubectl();
        decorate_apply_server_side(
            &mut cmd,
            &ManifestSource::Path("/tmp/secret.yaml".into()),
            Path::new("/tmp/kubeconfig"),
            APPRAFTER_CLI_FIELD_MANAGER,
        );
        let args = argv(&cmd);
        for required in [
            "apply",
            "--server-side",
            "--field-manager=apprafter-cli",
            "--force-conflicts",
            "-f",
            "/tmp/secret.yaml",
        ] {
            assert!(
                args.iter().any(|a| a == required),
                "missing {required}: {args:?}"
            );
        }
        // Defensive: the legacy client-side path must NOT appear.
        assert!(!args.iter().any(|a| a == "--client-side"), "{args:?}");
    }

    #[test]
    fn apply_server_side_command_with_url_source_still_emits_ssa_flags() {
        let mut cmd = bare_kubectl();
        decorate_apply_server_side(
            &mut cmd,
            &ManifestSource::Url("https://example.com/secret.yaml".into()),
            Path::new("/tmp/kubeconfig"),
            "custom-fm",
        );
        let args = argv(&cmd);
        for required in [
            "apply",
            "--server-side",
            "--field-manager=custom-fm",
            "--force-conflicts",
            "-f",
            "https://example.com/secret.yaml",
        ] {
            assert!(
                args.iter().any(|a| a == required),
                "missing {required}: {args:?}"
            );
        }
    }

    #[test]
    fn wait_command_emits_namespace_flag_when_some() {
        // Regression guard for v0.1.99: `wait_for_condition`'s
        // `namespace: Option<&str>` API must still emit `-n
        // <ns>` for namespaced resources (Deployments,
        // Applications). Splits on whitespace so multi-token
        // refs (`pod -l label=value`) lay out as separate args.
        let mut cmd = bare_kubectl();
        decorate_wait(
            &mut cmd,
            "deployment/argocd-server",
            Some("argocd"),
            "condition=Available",
            180,
            Path::new("/tmp/kubeconfig"),
        );
        let args = argv(&cmd);
        assert_eq!(
            args,
            vec![
                "wait",
                "deployment/argocd-server",
                "-n",
                "argocd",
                "--for=condition=Available",
                "--timeout=180s",
            ]
        );
    }

    #[test]
    fn wait_command_omits_namespace_flag_when_none() {
        // Cluster-scoped resources (Node, CRD) must NOT carry
        // `-n` — kubectl tolerates it for Nodes but rejects it
        // for some other cluster-scoped kinds. `None` is the
        // contract for "this resource has no namespace".
        let mut cmd = bare_kubectl();
        decorate_wait(
            &mut cmd,
            "node --all",
            None,
            "condition=Ready",
            180,
            Path::new("/tmp/kubeconfig"),
        );
        let args = argv(&cmd);
        assert_eq!(
            args,
            vec![
                "wait",
                "node",
                "--all",
                "--for=condition=Ready",
                "--timeout=180s",
            ]
        );
    }

    #[test]
    fn get_secret_command_uses_jsonpath_for_the_data_key() {
        let mut cmd = bare_kubectl();
        decorate_get_secret(
            &mut cmd,
            "argocd-initial-admin-secret",
            "argocd",
            "password",
            Path::new("/tmp/kubeconfig"),
        );
        let args = argv(&cmd);
        assert_eq!(
            args,
            vec![
                "get",
                "secret",
                "argocd-initial-admin-secret",
                "-n",
                "argocd",
                "-o",
                "jsonpath={.data.password}",
            ]
        );
    }

    // ---- WI-861 child harness: the production constructors under an owned ambient root ----
    //
    // The real factory reads `APPRAFTER_CONFIG_DIR` and prepares the retained marker, so a
    // test that reaches it must never do so in this process: the parent's environment is
    // never written and no default or real store root is touched. The parent re-invokes
    // THIS test binary as a child whose `APPRAFTER_CONFIG_DIR` it controls through
    // `Command::env` — child-side only — always pointing at an owned fixture (the
    // WI-866 pattern). The child never spawns anything: the literal-kubectl success
    // fixture must not launch real kubectl, and a refusal means no command existed.

    const HARNESS_KEY: &str = "APPRAFTER_WI861_PROVIDERS_HARNESS";
    const HARNESS_OUT: &str = "APPRAFTER_WI861_PROVIDERS_HARNESS_OUT";
    const HARNESS_KUBECONFIG: &str = "APPRAFTER_WI861_PROVIDERS_HARNESS_KUBECONFIG";
    const HARNESS_TEST_NAME: &str = "k8s::kubectl::tests::wi861_provider_no_cache_harness";
    /// The harness child's deadline: it prepares one marker and inspects one command. A
    /// hang means the production path blocked; the parent fails with the child's log.
    const HARNESS_CHILD_LIMIT_SECS: u64 = 60;

    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// An owned child this harness spawned: waited bounded, killed and reaped at the
    /// deadline and on every unwind; kill or wait failures are reported, never silenced.
    struct OwnedChild(std::process::Child);

    impl OwnedChild {
        fn wait_bounded(
            mut self,
            limit: Duration,
            label: &'static str,
        ) -> std::process::ExitStatus {
            let deadline = Instant::now() + limit;
            loop {
                match self.0.try_wait() {
                    Ok(Some(status)) => return status,
                    Ok(None) if Instant::now() >= deadline => {
                        let cleanup = self.kill_and_wait();
                        panic!("{label} exceeded the {limit:?} deadline; cleanup: {cleanup}");
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                    Err(error) => {
                        let cleanup = self.kill_and_wait();
                        panic!("{label} status poll failed: {error}; cleanup: {cleanup}");
                    }
                }
            }
        }

        fn kill_and_wait(&mut self) -> String {
            let mut report = String::from("kill ");
            match self.0.kill() {
                Ok(()) => report.push_str("ok"),
                Err(error) => report.push_str(&format!("failed: {error}")),
            }
            match self.0.wait() {
                Ok(status) => report.push_str(&format!("; wait ok: {status}")),
                Err(error) => report.push_str(&format!("; wait failed: {error}")),
            }
            report
        }
    }

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None) | Err(_)) {
                eprintln!("owned child cleaned up on drop: {}", self.kill_and_wait());
            }
        }
    }

    /// Re-invokes this lib test binary as the harness child: `--exact` on the harness
    /// test, the parent-controlled `APPRAFTER_CONFIG_DIR` set on the child alone and
    /// always naming the owned fixture root, plus the directive, the kubeconfig fixture
    /// path and the result file. Stdout and stderr go to a log in the fixture, so a
    /// failed child leaves its story there instead of blocking on a full pipe.
    fn run_harness(fixture: &Path, directive: &str, kubeconfig: &Path) -> Vec<String> {
        let out = fixture.join("harness-out");
        let exe = std::env::current_exe().expect("this test binary's path");
        let log = std::fs::File::create(fixture.join("harness-child.log")).expect("harness log");
        let mut cmd = Command::new(exe);
        cmd.arg(HARNESS_TEST_NAME)
            .arg("--exact")
            .env(HARNESS_KEY, directive)
            .env(HARNESS_OUT, &out)
            .env(HARNESS_KUBECONFIG, kubeconfig)
            .env("APPRAFTER_CONFIG_DIR", fixture)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::from(
                log.try_clone().expect("harness log clone"),
            ))
            .stderr(std::process::Stdio::from(log));
        let status = OwnedChild(cmd.spawn().expect("harness child spawned")).wait_bounded(
            Duration::from_secs(HARNESS_CHILD_LIMIT_SECS),
            "harness child",
        );
        assert!(
            status.success(),
            "the harness child failed ({status}); its log is in the fixture"
        );
        std::fs::read_to_string(&out)
            .expect("the harness child wrote its result file")
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Squats an unsafe entry at the marker path and returns the kind label the child
    /// pre-checks it against: a dangling symlink on Unix; a non-empty file on Windows
    /// (that branch is compiled by no gate on this Linux host — eye-reviewed only).
    fn squat_unsafe_marker(marker: &Path) -> &'static str {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(marker.with_extension("squatted-target"), marker).unwrap();
            "symlink"
        }
        #[cfg(windows)]
        {
            std::fs::write(marker, b"occupied").unwrap();
            "occupied"
        }
    }

    /// The child harness. Run without the harness key (the normal suite) it returns at
    /// once; re-invoked with the key, it runs the PRODUCTION constructor under the
    /// ambient override the parent gave it and writes the outcome — the built command's
    /// program, argv and environment, or the typed refusal after pre-checking the unsafe
    /// entry — to the result file.
    #[test]
    fn wi861_provider_no_cache_harness() {
        let Ok(directive) = std::env::var(HARNESS_KEY) else {
            return;
        };
        let kc = PathBuf::from(std::env::var(HARNESS_KUBECONFIG).expect("harness kubeconfig"));
        let marker = PathBuf::from(std::env::var("APPRAFTER_CONFIG_DIR").expect("child override"))
            .join("run")
            .join(cli_core::kubectl_cache::MARKER_FILE_NAME);
        let payload = match directive.as_str() {
            "apply_path" => {
                match KubectlCli::build_apply_command(&ManifestSource::Path(kc.clone()), &kc) {
                    Ok(cmd) => {
                        let args: Vec<String> = cmd
                            .get_args()
                            .map(|a| a.to_string_lossy().into_owned())
                            .collect();
                        let mut envs: Vec<String> = cmd
                            .get_envs()
                            .map(|(k, v)| {
                                format!(
                                    "{}={}",
                                    k.to_string_lossy(),
                                    v.map(|v| v.to_string_lossy().into_owned())
                                        .unwrap_or_default()
                                )
                            })
                            .collect();
                        envs.sort();
                        format!(
                            "ok\n{}\n{}\n{}",
                            cmd.get_program().to_string_lossy(),
                            args.join("\t"),
                            envs.join("\t")
                        )
                    }
                    Err(e) => format!("error\n{e}"),
                }
            }
            "apply_refuse" => {
                // Checked first: the entry the parent squatted is really there and
                // really unsafe, before the production path is asked for a command.
                let prechecked = match std::fs::symlink_metadata(&marker) {
                    Ok(md) if md.file_type().is_symlink() => "symlink",
                    Ok(md) if md.is_file() && md.len() > 0 => "occupied",
                    Ok(_) => "unexpected-entry",
                    Err(_) => "absent",
                };
                let refusal =
                    KubectlCli::build_apply_command(&ManifestSource::Path(kc.clone()), &kc)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "NO ERROR — a command was built".to_string());
                format!("refused\n{prechecked}\n{refusal}")
            }
            other => format!("error\nunknown harness directive {other}"),
        };
        let out = PathBuf::from(std::env::var(HARNESS_OUT).expect("harness out path"));
        std::fs::write(out, payload).expect("harness result written");
    }

    /// The strongest provider success proof: the actual production constructor, run in a
    /// child whose `APPRAFTER_CONFIG_DIR` names an owned fixture, builds a command whose
    /// program is the caller's literal, whose argv is exactly the site's own plus one
    /// `--cache-dir <marker>` pair into that same fixture, and whose only environment is
    /// the caller's `KUBECONFIG` — and whose marker is an empty ordinary file there.
    /// The command is inspected, never spawned: no real kubectl runs.
    #[test]
    fn kubectl_apply_builds_the_no_cache_command_under_an_owned_child_root() {
        let fixture = tempfile::tempdir().unwrap();
        let kc = fixture.path().join("kubeconfig");
        let lines = run_harness(fixture.path(), "apply_path", &kc);
        assert_eq!(lines.first().map(String::as_str), Some("ok"), "{lines:?}");
        let marker = fixture
            .path()
            .join("run")
            .join(cli_core::kubectl_cache::MARKER_FILE_NAME);
        assert_eq!(
            lines.get(1).map(String::as_str),
            Some("kubectl"),
            "the program is the caller's literal: {lines:?}"
        );
        assert_eq!(
            lines
                .get(2)
                .map(|l| l.split('\t').map(str::to_owned).collect::<Vec<_>>()),
            Some(vec![
                // The factory stamps its mandatory pair before the site's argv is
                // appended (kubectl's global flags parse before the subcommand).
                "--cache-dir".to_string(),
                marker.display().to_string(),
                "apply".to_string(),
                "-f".to_string(),
                kc.display().to_string(),
            ]),
            "the site's argv plus exactly one cache pair: {lines:?}"
        );
        assert_eq!(
            lines
                .get(3)
                .map(|l| l.split('\t').map(str::to_owned).collect::<Vec<_>>()),
            Some(vec![format!("KUBECONFIG={}", kc.display())]),
            "the caller's KUBECONFIG and nothing else: {lines:?}"
        );
        let md =
            std::fs::symlink_metadata(&marker).expect("the marker was prepared in the fixture");
        assert!(md.is_file(), "an ordinary file: {md:?}");
        assert_eq!(md.len(), 0, "zero bytes: {md:?}");
    }

    /// Fail-closed: with an unsafe entry squatting at the marker path inside the owned
    /// fixture (checked first, by the child, before the constructor is called), the
    /// production constructor returns the site's typed refusal naming the marker — no
    /// command exists, so nothing can be launched — and the unsafe entry is left exactly
    /// as it was.
    #[test]
    fn kubectl_apply_refuses_an_unsafe_marker_before_any_launch() {
        let fixture = tempfile::tempdir().unwrap();
        let run = fixture.path().join("run");
        std::fs::create_dir(&run).unwrap();
        let marker = run.join(cli_core::kubectl_cache::MARKER_FILE_NAME);
        let expected = squat_unsafe_marker(&marker);
        let kc = fixture.path().join("kubeconfig");
        let lines = run_harness(fixture.path(), "apply_refuse", &kc);
        assert_eq!(
            lines.first().map(String::as_str),
            Some("refused"),
            "{lines:?}"
        );
        assert_eq!(
            lines.get(1).map(String::as_str),
            Some(expected),
            "the child verified the unsafe entry first: {lines:?}"
        );
        let refusal = lines.get(2).map(String::as_str).unwrap_or_default();
        assert!(
            refusal.contains("no-cache marker") && refusal.contains("prepare kubectl apply -f"),
            "the site's refusal with the typed cause: {refusal}"
        );
        let md = std::fs::symlink_metadata(&marker).expect("the unsafe entry is left as it was");
        #[cfg(unix)]
        assert!(md.file_type().is_symlink(), "{md:?}");
        #[cfg(windows)]
        assert_eq!(md.len(), 8, "{md:?}");
    }
}
