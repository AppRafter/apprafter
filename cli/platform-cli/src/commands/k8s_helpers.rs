// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Thin `kubectl` shellout helpers shared by the B.1.79 thin-
//! wrapper CLI subcommands (`apprafter platform …`, `apprafter
//! migration …`, `apprafter open …`, `apprafter app …`,
//! `apprafter repo creds …`). The CLI already depends on
//! `kubectl` being on PATH through other commands
//! (`argocd-password`, `cluster-bootstrap`), so spawning it
//! here keeps the wire format consistent and avoids pulling
//! in kube-rs's Tokio runtime for the synchronous CLI binary.
//!
//! ## State location — v0.1.154
//!
//! `ensure_kubeconfig_tempfile` reads the cached kubeconfig
//! from the per-target state directory
//! (`<config>/state/<active-target>/.apprafter/state.json`).
//! Up through v0.1.153 the lookup was anchored to cwd, which
//! broke the most common operator flow: `apprafter apply` from
//! the project root, then `apprafter app add` from
//! `landing/cms/` — the second invocation's cwd had its own
//! (empty) `.apprafter/` directory and the kubeconfig wasn't
//! found. Per-target state pins the cache to the deployment
//! target the operator selected with `apprafter target use`,
//! independent of cwd.
//!
//! These thin-wrappers don't expose a `--target <name>`
//! override of their own (yet — Track A.9 will add it
//! uniformly across the CLI). The helper therefore always
//! resolves the active target.
//!
//! ## After Ctrl-C
//!
//! Every wrapper that spawns `kubectl` refuses, before it spawns,
//! once an interruptible command (`backup create`, `export`,
//! `restore`) has had its SIGINT or SIGTERM
//! (`helper_interrupt::refuse_if_interrupted`): the command's own
//! thread starts nothing in the cluster after the signal. In every
//! other command no handler is installed, the flag is never set, and
//! the check is a load. Each wrapper also reads how its kubectl ended
//! before it returns (`helper_interrupt::note_child_exit`): on Windows
//! one that a console Ctrl-C ended sets the flag itself, since the
//! console may deliver that Ctrl-C to kubectl before this process.

use std::io::Write;
use std::path::Path;
use std::process::Command;

use apprafter_core::kube::{KubeGet, KubeList, KubeScope};
use cli_core::diagnose::{interpret_get_json_output, interpret_list_json_output, kubectl_error};
use cli_core::{CliError, Result};
use cli_state::State;
use tempfile::NamedTempFile;

use crate::commands::age_cache;
use crate::commands::helper_interrupt::{refuse_if_interrupted, Noted as _};
use crate::commands::state_paths::resolve_state_paths;

/// A decrypted kubeconfig in the store's runtime dir (D.4a T44): owner-only, removed when it
/// drops, swept by its owner if a crash leaves it. Callers keep it alive for as long as
/// `kubectl` / `helm` read it.
pub type KubeconfigFile = apprafter_core::runtime::MaterialisedKubeconfig;

/// The active target's cached kubeconfig, materialised for `kubectl` ([`KubeconfigFile`]).
pub fn ensure_kubeconfig_tempfile() -> Result<KubeconfigFile> {
    ensure_kubeconfig_tempfile_for_target(None)
}

/// Like [`ensure_kubeconfig_tempfile`] but resolves the state of a SPECIFIC
/// target (the `--target <name>` override) rather than always the active one.
/// Used by `apprafter restore`, which replays a backup into a target cluster
/// that may not be the active deployment target. `None` resolves the active
/// target, identical to [`ensure_kubeconfig_tempfile`].
pub fn ensure_kubeconfig_tempfile_for_target(
    target_override: Option<&str>,
) -> Result<KubeconfigFile> {
    let resolved = resolve_state_paths(target_override)?;
    let state = State::load_or_default(&resolved.paths)?;
    let hetzner = state.hetzner_cloud.clone().ok_or_else(|| {
        crate::render::core_error::no_cluster(apprafter_core::cluster::NoClusterWhy::NotProvisioned)
    })?;
    // A read through the core's secret store: the age key is never created here (GOTCHA-120).
    let ctx = crate::context::legacy_context()?;
    let kubeconfig = age_cache::cached_kubeconfig(&ctx.secrets(), &hetzner, &resolved.target_name)?;
    materialise(&ctx, &kubeconfig)
}

/// The active target of a cluster read on the core, and the context it is read through (D.5
/// B60, B65): the store's privacy first and then the pointer, as [`resolve_state_paths`] reads
/// them for every cluster command (WI-475), then the target itself, which must exist. A pointer
/// left naming a removed target is `target_not_found` — never "run `apprafter apply`" for a
/// target that is gone.
pub(crate) fn active_cluster_target() -> Result<(apprafter_core::Context, apprafter_core::TargetRef)>
{
    let resolved = resolve_state_paths(None)?;
    let ctx = crate::context::legacy_context()?;
    let target = apprafter_core::TargetRef::named(&ctx, &resolved.target_name)
        .map_err(crate::context::into_cli_error)?;
    Ok((ctx, target))
}

/// The active target's cluster, opened through the core (D.5 B60, B63): [`active_cluster_target`],
/// then `ClusterAccess::open` — the store's privacy, the server, `kubectl` before anything is
/// decrypted or asked, the cache, an owner-only copy — its refusals in the words the CLI
/// printed before ([`access_report`]).
pub(crate) fn open_active_cluster(
    cancel: &apprafter_core::CancellationToken,
) -> miette::Result<apprafter_core::cluster::ClusterAccess> {
    let (ctx, target) = active_cluster_target().map_err(miette::Report::new)?;
    apprafter_core::cluster::ClusterAccess::open(&ctx, &target, cancel)
        .map_err(|e| access_report(&ctx, &target, e))
}

/// A refusal of `ClusterAccess::open` as the CLI shows it (`render::core_error`, the two old
/// "no cluster" texts included, d5-b), except a missing age key. The core keeps one shape per
/// code, so its `AgeKeyMissing` carries no target, while the CLI's help names this target
/// (`--target <it>`) and, when its caches were sealed to a target store vault that is gone,
/// that vault: the error is rebuilt here with the target, the vault named by the store's own
/// rule — what `ensure_kubeconfig_tempfile` raised (D.5-c F2, two goldens pin it).
pub(crate) fn access_report(
    ctx: &apprafter_core::Context,
    target: &apprafter_core::TargetRef,
    e: apprafter_core::CoreError,
) -> miette::Report {
    match e {
        apprafter_core::CoreError::AgeKeyMissing { path } => {
            let missing = CliError::AgeKeyMissing {
                path,
                target: target.name().to_string(),
                stopped: None,
                lost_vault: None,
            };
            miette::Report::new(ctx.secrets().name_lost_vault(missing))
        }
        other => crate::render::core_error::report(other),
    }
}

/// `kubeconfig` in `ctx`'s runtime dir: the core's one materialiser (T44). Never the system
/// temp dir, which no sweep reaches.
pub(crate) fn materialise(
    ctx: &apprafter_core::Context,
    kubeconfig: &str,
) -> Result<KubeconfigFile> {
    apprafter_core::runtime::materialise(ctx, kubeconfig).map_err(crate::context::into_cli_error)
}

/// Run `kubectl get -o json ...` and return the parsed JSON
/// value. Returns `Ok(None)` when the resource is 404 — each
/// caller decides whether absence is an error.
pub fn kubectl_get_json(
    resource: &str,
    name: Option<&str>,
    namespace: Option<&str>,
    kubeconfig_path: &Path,
) -> Result<Option<serde_json::Value>> {
    kubectl_get_json_inner(resource, name, namespace, kubeconfig_path, false)
}

/// Same as [`kubectl_get_json`], but asks for `metadata.managedFields`.
///
/// **kubectl STRIPS `managedFields` from `get -o json` by default** (it has
/// since 1.21, to keep output readable). Any caller that inspects field
/// ownership therefore sees an empty list and concludes nobody owns anything
/// — so an ownership guard built on the plain getter cannot fire, ever. Two
/// shipped guards were dead for exactly this reason before it was found on a
/// live cluster; both now call this.
pub fn kubectl_get_json_showing_managed_fields(
    resource: &str,
    name: Option<&str>,
    namespace: Option<&str>,
    kubeconfig_path: &Path,
) -> Result<Option<serde_json::Value>> {
    kubectl_get_json_inner(resource, name, namespace, kubeconfig_path, true)
}

/// Build the args for `kubectl get <resource> [--show-managed-fields] [name]
/// [-n <ns>] -o json`. Extracted from [`kubectl_get_json_inner`] so the argv
/// shape — in particular that `--show-managed-fields` is present ONLY for the
/// ownership-inspecting getter — is unit-testable without spawning kubectl.
pub(crate) fn kubectl_get_args(
    resource: &str,
    name: Option<&str>,
    namespace: Option<&str>,
    show_managed_fields: bool,
) -> Vec<String> {
    // D.5-b: the core's argv rule (`KubeGet::args`), one for both clients; the
    // managed-fields flag is the CLI's own.
    let mut a = KubeGet {
        resource,
        name,
        scope: namespace.map_or(KubeScope::Default, KubeScope::Namespace),
    }
    .args();
    if show_managed_fields {
        // Before the object name (`get <resource>` are the first two), so kubectl parses it
        // as a flag rather than a second positional resource.
        a.insert(2, "--show-managed-fields".to_string());
    }
    a
}

fn kubectl_get_json_inner(
    resource: &str,
    name: Option<&str>,
    namespace: Option<&str>,
    kubeconfig_path: &Path,
    show_managed_fields: bool,
) -> Result<Option<serde_json::Value>> {
    refuse_if_interrupted()?;
    let mut c = Command::new("kubectl");
    c.args(kubectl_get_args(
        resource,
        name,
        namespace,
        show_managed_fields,
    ))
    .env("KUBECONFIG", kubeconfig_path);

    let out = c
        .output()
        .noted()
        .map_err(|e| CliError::Other(format!("spawn kubectl: {e}")))?;

    interpret_get_json_output(
        resource,
        out.status.success(),
        out.status.code(),
        &out.stdout,
        &String::from_utf8_lossy(&out.stderr),
    )
}

/// `true` only when the apiserver definitively reports that `namespace` is
/// not there.
///
/// **A LIST is not an existence check.** `kubectl get <anything> -n <ns>`
/// against a namespace that was never created exits 0 with an empty item
/// list, exactly like a namespace that exists and holds nothing: the
/// apiserver does not validate the namespace on a LIST. So every command
/// that lists within a `-n` the user typed reads a typo as "you have
/// nothing here" — a wrong answer that looks like a correct one. Only a GET
/// on the namespace itself tells the two apart, which is what this does.
///
/// **"Cannot tell" answers `false`, and that asymmetry is the point.** A
/// Namespace is cluster-scoped, so this GET needs a permission that reading
/// secrets inside one does not: a reader whose kubeconfig is namespace-bound
/// gets an RBAC refusal here while every command they are entitled to run
/// still works. The guards built on this REFUSE when it says `true`, so
/// propagating that refusal — or reading it as "missing" — would take a
/// working command away from exactly the restricted reader it is meant to
/// serve, on the strength of a probe that is a courtesy rather than the
/// operation. An unreachable apiserver reads the same way, and is about to
/// fail the real call with a better message than this one could give.
///
/// Distinct from a resource 404 on purpose: callers report the missing
/// namespace as its own finding, because it is almost always a typo and
/// naming it saves the reader from hunting for an object that was never
/// misplaced.
pub fn namespace_confirmed_missing(namespace: &str, kubeconfig_path: &Path) -> bool {
    matches!(
        kubectl_get_json("namespace", Some(namespace), None, kubeconfig_path),
        Ok(None)
    )
}

/// Build the args for `kubectl get <resource> -l <selector> -n <ns> -o json`.
/// Factored out so the arg shape is unit-testable without spawning kubectl.
/// When `namespace` is `None` the listing is cluster-wide (`-A`).
pub(crate) fn kubectl_list_args(
    resource: &str,
    selector: &str,
    namespace: Option<&str>,
) -> Vec<String> {
    // D.5-b: the core's argv rule (`KubeList::args`), one for both clients.
    KubeList {
        resource,
        selector,
        scope: namespace.map_or(KubeScope::AllNamespaces, KubeScope::Namespace),
    }
    .args()
}

/// `kubectl get <resource> -l <selector> [-n ns | -A] -o json` → the
/// `.items[]` array. Mirrors `kubectl_get_json`'s spawn/error handling;
/// returns an empty `Vec` when the listing matches nothing (a successful
/// list of zero items, NOT a 404 — selector lists never 404).
pub(crate) fn kubectl_get_json_by_selector(
    resource: &str,
    selector: &str,
    namespace: Option<&str>,
    kubeconfig_path: &Path,
) -> Result<Vec<serde_json::Value>> {
    refuse_if_interrupted()?;
    let mut c = Command::new("kubectl");
    c.args(kubectl_list_args(resource, selector, namespace))
        .env("KUBECONFIG", kubeconfig_path);

    let out = c
        .output()
        .noted()
        .map_err(|e| CliError::Other(format!("spawn kubectl: {e}")))?;

    interpret_list_json_output(
        resource,
        selector,
        out.status.success(),
        out.status.code(),
        &out.stdout,
        &String::from_utf8_lossy(&out.stderr),
    )
}

/// Build the args for `kubectl get <resource> [-n <ns> | -A] -o json`.
/// Factored out so the arg shape is unit-testable without spawning kubectl.
/// When `namespace` is `None` the listing is cluster-wide (`-A`).
pub(crate) fn kubectl_get_cluster_wide_args(
    resource: &str,
    namespace: Option<&str>,
) -> Vec<String> {
    // D.5-b: the core's argv rule (`KubeGet::args`), one for both clients.
    KubeGet {
        resource,
        name: None,
        scope: namespace.map_or(KubeScope::AllNamespaces, KubeScope::Namespace),
    }
    .args()
}

/// Like [`kubectl_get_json`] but accepts `namespace: Option<&str>` and passes
/// `-A` (all-namespaces) when it is `None`, instead of falling through to the
/// kubeconfig default namespace.  Use this for listing verbs where the user
/// omitting `--namespace` should mean cluster-wide, not current-context ns.
pub(crate) fn kubectl_get_json_cluster_wide(
    resource: &str,
    namespace: Option<&str>,
    kubeconfig_path: &Path,
) -> Result<Option<serde_json::Value>> {
    refuse_if_interrupted()?;
    let mut c = Command::new("kubectl");
    c.args(kubectl_get_cluster_wide_args(resource, namespace))
        .env("KUBECONFIG", kubeconfig_path);

    let out = c
        .output()
        .noted()
        .map_err(|e| CliError::Other(format!("spawn kubectl: {e}")))?;

    interpret_get_json_output(
        resource,
        out.status.success(),
        out.status.code(),
        &out.stdout,
        &String::from_utf8_lossy(&out.stderr),
    )
}

/// Apply a manifest from a `serde_json::Value` via `kubectl apply -f <tempfile>`.
/// Serialises the value to a temporary JSON file and passes the path; the temp
/// file is removed when this function returns.  Simple client-side apply —
/// equivalent to `kubectl apply -f manifest.json`.  Use
/// `kubectl_apply_server_side` when SSA field-manager ownership is required.
pub fn kubectl_apply_json(manifest: &serde_json::Value, kubeconfig_path: &Path) -> Result<()> {
    refuse_if_interrupted()?;
    let file = write_apply_tempfile(manifest)?;

    let out = Command::new("kubectl")
        .arg("apply")
        .arg("-f")
        .arg(file.path())
        .env("KUBECONFIG", kubeconfig_path)
        .output()
        .noted()
        .map_err(|e| CliError::Other(format!("spawn kubectl apply: {e}")))?;
    if !out.status.success() {
        return Err(kubectl_error(
            "apply",
            "manifest",
            out.status.code(),
            &String::from_utf8_lossy(&out.stderr),
        ));
    }
    Ok(())
}

/// Serialise `manifest` to a temporary `.json` file for `kubectl apply -f`.
/// Extracted from [`kubectl_apply_json`] so the bytes that actually reach the
/// apiserver are testable — the manifest must survive the round-trip intact,
/// which a silently-truncated or unflushed write would break. A manifest can
/// hold a Secret, so the file is owner-only from its first byte, whatever the
/// system temp dir lets others do (WI-473,
/// [`cli_core::owner_only::write_temp_file`]).
fn write_apply_tempfile(manifest: &serde_json::Value) -> Result<NamedTempFile> {
    let body = serde_json::to_vec_pretty(manifest)
        .map_err(|e| CliError::Other(format!("serialise manifest: {e}")))?;
    cli_core::owner_only::write_temp_file("apprafter-apply-", ".json", &body)
        .map_err(|e| CliError::Other(format!("write apply tempfile: {e}")))
}

/// Build the args for `kubectl delete <resource> <name> -n <ns>
/// --ignore-not-found`. Extracted so the `--ignore-not-found` flag — the whole
/// reason [`kubectl_delete`] is idempotent — is pinned without a cluster.
pub(crate) fn kubectl_delete_args(resource: &str, name: &str, namespace: &str) -> Vec<String> {
    vec![
        "delete".to_string(),
        resource.to_string(),
        name.to_string(),
        "-n".to_string(),
        namespace.to_string(),
        "--ignore-not-found".to_string(),
    ]
}

/// The line [`kubectl_delete`] echoes for a delete, or `None` when kubectl
/// said nothing. `--ignore-not-found` prints NOTHING for an absent object, so
/// "empty stdout" is the signal that the delete was a no-op and there is
/// nothing to report. Extracted so that mapping is testable without stdout
/// capture.
fn delete_progress_line(stdout: &str) -> Option<&str> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Run `kubectl delete <resource> <name> -n <namespace> --ignore-not-found`.
/// Idempotent — absent objects are a no-op, not an error.
pub fn kubectl_delete(
    resource: &str,
    name: &str,
    namespace: &str,
    kubeconfig_path: &Path,
) -> Result<()> {
    refuse_if_interrupted()?;
    let out = Command::new("kubectl")
        .args(kubectl_delete_args(resource, name, namespace))
        .env("KUBECONFIG", kubeconfig_path)
        .output()
        .noted()
        .map_err(|e| CliError::Other(format!("spawn kubectl delete: {e}")))?;
    if !out.status.success() {
        return Err(kubectl_error(
            "delete",
            &format!("{resource}/{name}"),
            out.status.code(),
            &String::from_utf8_lossy(&out.stderr),
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    if let Some(line) = delete_progress_line(&stdout) {
        println!("  {line}");
    }
    Ok(())
}

/// Build the args for `kubectl patch <resource> <name> [-n <ns>]
/// [--subresource=<sub>] --type=merge -p <body>`. Extracted from
/// [`kubectl_merge_patch`] so two things are pinned without a cluster: the
/// `--subresource=` routing (a `status.phase` write MUST go through the
/// subresource endpoint or a `spec`-only webhook rejects it), and that both
/// `-n` and `--subresource` are omitted entirely when not asked for — a
/// cluster-scoped patch must not grow a namespace flag.
pub(crate) fn kubectl_merge_patch_args(
    resource: &str,
    name: &str,
    namespace: Option<&str>,
    subresource: Option<&str>,
    body_json: &str,
) -> Vec<String> {
    let mut a = vec!["patch".to_string(), resource.to_string(), name.to_string()];
    if let Some(ns) = namespace {
        a.push("-n".to_string());
        a.push(ns.to_string());
    }
    if let Some(sub) = subresource {
        a.push(format!("--subresource={sub}"));
    }
    a.push("--type=merge".to_string());
    a.push("-p".to_string());
    a.push(body_json.to_string());
    a
}

/// Run `kubectl patch ... --type=merge -p <body>` against a
/// namespaced or cluster-scoped resource. When `subresource`
/// is `Some(name)` (`status`, `scale`), the patch routes
/// through the `<resource>/<subresource>` endpoint — required
/// for `status.phase` writes that bypass `spec`-only webhook
/// rules.
pub fn kubectl_merge_patch(
    resource: &str,
    name: &str,
    namespace: Option<&str>,
    subresource: Option<&str>,
    body_json: &str,
    kubeconfig_path: &Path,
) -> Result<()> {
    refuse_if_interrupted()?;
    let mut c = Command::new("kubectl");
    c.args(kubectl_merge_patch_args(
        resource,
        name,
        namespace,
        subresource,
        body_json,
    ))
    .env("KUBECONFIG", kubeconfig_path);

    let out = c
        .output()
        .noted()
        .map_err(|e| CliError::Other(format!("spawn kubectl: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(kubectl_error(
            "patch",
            &format!("{resource}/{name}"),
            out.status.code(),
            &stderr,
        ));
    }
    Ok(())
}

/// Build the args for `kubectl apply --server-side
/// --field-manager=<fm> --force-conflicts -f -`. Extracted from
/// [`kubectl_apply_server_side`] so the three flags that make SSA ownership
/// work are pinned: `--server-side` (without it kubectl does a client-side
/// apply and records NO field ownership, so Argo CD self-heal reverts the
/// write), the supplied `--field-manager` (the owner name the ADR 0045 egress
/// write depends on), and `-f -` so the manifest is read from the stdin pipe
/// this function writes to.
pub(crate) fn kubectl_server_side_apply_args(field_manager: &str) -> Vec<String> {
    vec![
        "apply".to_string(),
        "--server-side".to_string(),
        format!("--field-manager={field_manager}"),
        "--force-conflicts".to_string(),
        "-f".to_string(),
        "-".to_string(),
    ]
}

/// Apply a manifest via **server-side apply** with the supplied
/// field manager, piping the YAML on stdin
/// (`kubectl apply --server-side --field-manager=<fm>
/// --force-conflicts -f -`). Unlike `kubectl_merge_patch`, SSA
/// tracks ownership in `metadata.managedFields`: a field whose
/// path no co-owner declares (e.g.
/// `spec.network.egress.profile`, which the platform-stack chart
/// does not template) persists across Argo CD self-heal because
/// there is no conflicting owner to revert it. `--force-conflicts`
/// migrates a pre-existing client-side-owned object cleanly to
/// the new field manager. Used by `apprafter platform egress set`
/// (ADR 0045 §Decision #4).
pub fn kubectl_apply_server_side(
    manifest_yaml: &str,
    field_manager: &str,
    kubeconfig_path: &Path,
) -> Result<()> {
    use std::process::Stdio;

    refuse_if_interrupted()?;
    let mut child = Command::new("kubectl")
        .args(kubectl_server_side_apply_args(field_manager))
        .env("KUBECONFIG", kubeconfig_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| CliError::Other(format!("spawn kubectl apply --server-side: {e}")))?;

    // Held rather than propagated, for the reason spelled out on
    // `KubectlExec::apply_and_wait_pod_ready` in `backup.rs`: a kubectl that
    // dies before reading its stdin leaves this write with `EPIPE`, and
    // returning that jumps straight over the `kubectl_error` formatter below —
    // discarding the one message that explains the failure in favour of a
    // broken pipe in the wrong process. It also dropped `child` unreaped,
    // since `Child::drop` does not wait, leaving a zombie until the CLI exits.
    //
    // This path matters more than its sibling: `apply_cr` in `restore.rs`
    // sends it whole backed-up custom resources, which run to Kubernetes'
    // 1 MiB object limit. Anything over the 64 KiB pipe buffer makes the write
    // BLOCK for a reader that is not coming, so on the restore path a dead
    // kubectl produces the pipe error every time rather than only under load.
    let write_result = {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| CliError::Other("kubectl stdin unavailable".to_string()))?;
        stdin.write_all(manifest_yaml.as_bytes())
        // `stdin` drops here, closing the pipe: kubectl needs that EOF.
    };

    let out = child
        .wait_with_output()
        .noted()
        .map_err(|e| CliError::Other(format!("wait for kubectl apply: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(kubectl_error(
            "apply --server-side",
            "manifest",
            out.status.code(),
            &stderr,
        ));
    }
    // Reported even though kubectl exited 0: exit 0 is its claim about what it
    // did with its input, not evidence the manifest arrived, and a manifest
    // that was never delivered must not read as applied.
    write_result.map_err(|e| CliError::Other(format!("write manifest to kubectl stdin: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WI-383: once an interruptible command has had its signal, no wrapper
    /// starts a kubectl — each answers with the interrupt's refusal, which no
    /// kubectl run (or failure to spawn one) could have produced. A wrapper
    /// that spawned anyway would reach no cluster
    /// (`test_seam::unreachable_kubeconfig`).
    #[test]
    fn once_interrupted_no_wrapper_starts_a_kubectl() {
        let kc = crate::commands::helper_interrupt::test_seam::unreachable_kubeconfig();
        let kc = kc.path();
        let _interrupted = crate::commands::helper_interrupt::test_seam::interrupt_this_thread();
        let refused = |what: &str, r: std::result::Result<(), CliError>| {
            let e = r.expect_err(what).to_string();
            assert!(e.starts_with("interrupted"), "{what}: {e}");
        };
        refused(
            "get",
            kubectl_get_json("secret", Some("s"), Some("demo"), kc).map(drop),
        );
        refused(
            "get --show-managed-fields",
            kubectl_get_json_showing_managed_fields("pod", Some("p"), Some("demo"), kc).map(drop),
        );
        refused(
            "list by selector",
            kubectl_get_json_by_selector("pods", "a=b", Some("demo"), kc).map(drop),
        );
        refused(
            "list",
            kubectl_get_json_cluster_wide("applications.apprafter.io", None, kc).map(drop),
        );
        refused(
            "apply",
            kubectl_apply_json(&serde_json::json!({"kind": "ConfigMap"}), kc),
        );
        refused("delete", kubectl_delete("pod", "p", "demo", kc));
        refused(
            "merge patch",
            kubectl_merge_patch(
                "applications.apprafter.io",
                "web",
                Some("demo"),
                None,
                r#"{"spec":{"base":{"replicas":0}}}"#,
                kc,
            ),
        );
        refused(
            "server-side apply",
            kubectl_apply_server_side("kind: ConfigMap\n", "apprafter-restore", kc),
        );
    }

    #[test]
    fn list_by_selector_builds_label_args() {
        let args = kubectl_list_args(
            "application.argoproj.io",
            "apprafter.io/application=web",
            Some("argocd"),
        );
        assert!(args
            .windows(2)
            .any(|w| w == ["-l", "apprafter.io/application=web"]));
        assert!(args.windows(2).any(|w| w == ["-n", "argocd"]));
        let all = kubectl_list_args("x", "y=z", None);
        assert!(all.iter().any(|a| a == "-A"));
    }

    #[test]
    fn cluster_wide_args_all_namespaces_when_none() {
        // When no namespace is given, -A must appear (cluster-wide listing).
        let args = kubectl_get_cluster_wide_args("sharedvolume.apprafter.io", None);
        assert!(args.iter().any(|a| a == "-A"), "expected -A flag: {args:?}");
        assert!(
            !args.iter().any(|a| a == "-n"),
            "-n must be absent: {args:?}"
        );
        assert!(
            args.iter().any(|a| a == "json"),
            "expected -o json: {args:?}"
        );
    }

    #[test]
    fn cluster_wide_args_namespaced_when_some() {
        // When a namespace is given, -n <ns> must appear and -A must not.
        let args =
            kubectl_get_cluster_wide_args("sharedvolume.apprafter.io", Some("apprafter-system"));
        assert!(
            args.windows(2).any(|w| w == ["-n", "apprafter-system"]),
            "expected -n apprafter-system: {args:?}"
        );
        assert!(
            !args.iter().any(|a| a == "-A"),
            "-A must be absent: {args:?}"
        );
    }

    // ---- get argv --------------------------------------------------------

    #[test]
    fn get_args_ask_for_managed_fields_only_when_requested() {
        // INVARIANT: kubectl STRIPS metadata.managedFields from `get -o json`
        // unless `--show-managed-fields` is passed. Two shipped ownership
        // guards were dead because the flag was missing, so its presence on
        // the managed-fields getter (and ABSENCE on the plain one) is the
        // thing to pin.
        let plain = kubectl_get_args("secret", Some("creds"), Some("argocd"), false);
        assert!(
            !plain.iter().any(|a| a == "--show-managed-fields"),
            "the plain getter must not ask for managedFields: {plain:?}"
        );
        let owned = kubectl_get_args("secret", Some("creds"), Some("argocd"), true);
        assert!(
            owned.iter().any(|a| a == "--show-managed-fields"),
            "the ownership getter MUST ask for managedFields: {owned:?}"
        );
        // The flag goes before the object name, so kubectl parses it as a flag
        // rather than a second positional resource.
        let flag = owned
            .iter()
            .position(|a| a == "--show-managed-fields")
            .unwrap();
        let name = owned.iter().position(|a| a == "creds").unwrap();
        assert!(flag < name, "flag must precede the object name: {owned:?}");
    }

    #[test]
    fn get_args_omit_name_and_namespace_when_absent() {
        // A whole-kind get in the kubeconfig's default namespace: no stray
        // positional, no `-n`.
        let args = kubectl_get_args("nodes", None, None, false);
        assert_eq!(
            args,
            vec!["get", "nodes", "-o", "json"],
            "unqualified get must be exactly `get <kind> -o json`"
        );
    }

    // ---- cached-kubeconfig resolution ------------------------------------
    // The slot precedence and the age key's errors are `age_cache`'s tests.

    /// T44: the file kubectl reads is the core's, in the store's runtime dir, holding exactly
    /// the resolved body, and gone when its handle drops.
    #[test]
    fn the_kubeconfig_is_materialised_in_the_runtime_dir() {
        let dir = tempfile::tempdir().unwrap();
        let ctx =
            apprafter_core::Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:1");
        let body = "apiVersion: v1\nkind: Config\nclusters:\n- name: apprafter\n";
        let f = materialise(&ctx, body).expect("write");
        assert!(
            f.path().starts_with(dir.path().join("store").join("run")),
            "{:?}",
            f.path()
        );
        assert_eq!(std::fs::read_to_string(f.path()).unwrap(), body);
        let path = f.path().to_path_buf();
        drop(f);
        assert!(!path.exists());
    }

    /// T44: no command writes a decrypted kubeconfig to the system temp dir any more.
    #[test]
    fn no_command_writes_a_kubeconfig_to_the_system_temp_dir() {
        let prefix = concat!("apprafter-", "kubeconfig-");
        for (file, src) in [
            ("k8s_helpers.rs", include_str!("k8s_helpers.rs")),
            ("argocd_password.rs", include_str!("argocd_password.rs")),
            ("cluster_bootstrap.rs", include_str!("cluster_bootstrap.rs")),
        ] {
            assert!(!src.contains(prefix), "{file} still names {prefix}");
        }
    }

    // ---- apply / delete / patch argv --------------------------------------

    #[test]
    fn apply_tempfile_round_trips_the_manifest() {
        let manifest = serde_json::json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": {"name": "web", "namespace": "default"},
            "spec": {"base": {"image": "nginx:1", "replicas": 2}},
        });
        let f = write_apply_tempfile(&manifest).expect("write");
        assert!(
            f.path().extension().and_then(|e| e.to_str()) == Some("json"),
            "kubectl picks its parser off the extension: {:?}",
            f.path()
        );
        let read: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.path()).expect("read back")).expect("parse");
        assert_eq!(read, manifest, "the manifest must survive the round-trip");
    }

    /// WI-473: a manifest can hold a Secret or a repository's credentials, so the file kubectl
    /// reads is owner-only, whatever the system temp dir lets others do: mode 0600, or on
    /// Windows the protected one-ACE DACL (set before its first byte: cli-core's
    /// `write_temp_file` test).
    #[test]
    fn the_apply_file_is_owner_only() {
        let manifest = serde_json::json!({"apiVersion": "v1", "kind": "Secret"});
        let f = write_apply_tempfile(&manifest).expect("write");
        assert!(f.path().starts_with(std::env::temp_dir()), "{:?}", f.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(f.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        }
        #[cfg(windows)]
        {
            use cli_core::owner_only::testing;
            testing::of_path(f.path())
                .unwrap()
                .assert_owner_only_file("the apply manifest");
        }
    }

    #[test]
    fn delete_args_are_ignore_not_found() {
        // INVARIANT: `kubectl_delete` is documented idempotent, and the ONLY
        // thing that makes it so is this flag — without it a second delete
        // exits non-zero and the caller reports a failure for a no-op.
        let args = kubectl_delete_args("sealedsecret", "app-env", "web");
        assert_eq!(
            args,
            vec![
                "delete",
                "sealedsecret",
                "app-env",
                "-n",
                "web",
                "--ignore-not-found"
            ]
        );
    }

    #[test]
    fn delete_progress_line_is_silent_for_a_no_op_delete() {
        // `--ignore-not-found` prints nothing when the object was absent, so
        // empty stdout must not become a bare `  ` line in the output.
        assert_eq!(delete_progress_line(""), None);
        assert_eq!(delete_progress_line("   \n\n"), None);
        assert_eq!(
            delete_progress_line("secret \"app-env\" deleted\n"),
            Some("secret \"app-env\" deleted")
        );
    }

    #[test]
    fn merge_patch_args_route_through_the_subresource_endpoint() {
        // INVARIANT: a `status.phase` write MUST go through
        // `--subresource=status`; patched against the main endpoint a
        // spec-only admission webhook rejects it.
        let args = kubectl_merge_patch_args(
            "migrationplan",
            "upgrade-0-2-30",
            Some("apprafter-system"),
            Some("status"),
            r#"{"status":{"phase":"Approved"}}"#,
        );
        assert!(args.iter().any(|a| a == "--subresource=status"), "{args:?}");
        assert!(args.windows(2).any(|w| w == ["-n", "apprafter-system"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-p", r#"{"status":{"phase":"Approved"}}"#]));
        assert!(args.iter().any(|a| a == "--type=merge"), "{args:?}");
    }

    #[test]
    fn merge_patch_args_stay_bare_for_a_cluster_scoped_main_resource() {
        // No namespace and no subresource asked for ⇒ neither flag appears; a
        // stray `-n` on a cluster-scoped kind makes kubectl look in the wrong
        // scope and 404.
        let args =
            kubectl_merge_patch_args("platformstack", "apprafter", None, None, r#"{"spec":{}}"#);
        assert!(!args.iter().any(|a| a == "-n"), "{args:?}");
        assert!(
            !args.iter().any(|a| a.starts_with("--subresource")),
            "{args:?}"
        );
        assert_eq!(args[0], "patch");
        assert_eq!(args[1], "platformstack");
        assert_eq!(args[2], "apprafter");
    }

    #[test]
    fn server_side_apply_args_carry_ssa_ownership_and_read_stdin() {
        // INVARIANT (ADR 0045 §Decision #4): without `--server-side` kubectl
        // does a CLIENT-side apply that records no field ownership, and Argo
        // CD's next self-heal reverts the write. The field manager must be the
        // caller's, and `-f -` must read the piped manifest.
        let args = kubectl_server_side_apply_args("apprafter-cli-egress");
        assert!(args.iter().any(|a| a == "--server-side"), "{args:?}");
        assert!(
            args.iter()
                .any(|a| a == "--field-manager=apprafter-cli-egress"),
            "{args:?}"
        );
        assert!(args.iter().any(|a| a == "--force-conflicts"), "{args:?}");
        assert_eq!(
            &args[args.len() - 2..],
            ["-f", "-"],
            "the manifest must be read from stdin: {args:?}"
        );
    }
}
