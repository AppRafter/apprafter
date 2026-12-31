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
use cli_core::kubectl_cache::process_env;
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

/// The mandatory no-cache acquisition of a wrapper site's literal `kubectl` (ADR 0072):
/// the shared `process_env` factory snapshots the ambient inputs, prepares the retained
/// marker and stamps exactly one `--cache-dir <marker path>` pair onto the caller's
/// command, keeping the program exactly as given — no tool resolution, no `PATH` lookup,
/// no environment beyond the caller's own. `site` names the caller in the refusal. A
/// snapshot or preparation failure returns the helper family's existing error with the
/// typed cause's display text preserved — `CliError::Other` carries no typed source, so
/// the flattened message is what the CLI shows — and builds no command at all: nothing is
/// launched, there is no fallback.
fn prepared_kubectl(site: &str) -> Result<Command> {
    process_env::command("kubectl")
        .map_err(|e| CliError::Other(format!("prepare kubectl {site} (no-cache marker): {e}")))
}

/// The arg-list sites' command: the mandatory prepared factory ([`prepared_kubectl`]),
/// then the site's own argv and `KUBECONFIG` appended — the one composition every
/// `Vec<String>` argv builder feeds. Extracted as the single place that composition
/// lives, so the argv-and-cache-pair proof runs against production code, not a test
/// copy. No command exists when the marker cannot be prepared (ADR 0072).
fn prepared_kubectl_with_args(
    site: &str,
    args: &[String],
    kubeconfig_path: &Path,
) -> Result<Command> {
    let mut c = prepared_kubectl(site)?;
    c.args(args.iter().map(String::as_str));
    c.env("KUBECONFIG", kubeconfig_path);
    Ok(c)
}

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
    let out = prepared_kubectl_with_args(
        "get -o json",
        &kubectl_get_args(resource, name, namespace, show_managed_fields),
        kubeconfig_path,
    )?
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
    let out = prepared_kubectl_with_args(
        "get -l -o json",
        &kubectl_list_args(resource, selector, namespace),
        kubeconfig_path,
    )?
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
    let out = prepared_kubectl_with_args(
        "get -o json cluster-wide",
        &kubectl_get_cluster_wide_args(resource, namespace),
        kubeconfig_path,
    )?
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

/// Build the args for `kubectl get <resource> [--show-managed-fields] [-n <ns> | -A] -o json`.
pub(crate) fn kubectl_get_cluster_wide_args_with_managed_fields(
    resource: &str,
    namespace: Option<&str>,
    show_managed_fields: bool,
) -> Vec<String> {
    let mut args = kubectl_get_cluster_wide_args(resource, namespace);
    if show_managed_fields {
        args.insert(2, "--show-managed-fields".to_string());
    }
    args
}

/// Like [`kubectl_get_json_cluster_wide`], but keeps `metadata.managedFields`.
pub(crate) fn kubectl_get_json_cluster_wide_showing_managed_fields(
    resource: &str,
    namespace: Option<&str>,
    kubeconfig_path: &Path,
) -> Result<Option<serde_json::Value>> {
    refuse_if_interrupted()?;
    let out = prepared_kubectl_with_args(
        "get -o json cluster-wide",
        &kubectl_get_cluster_wide_args_with_managed_fields(resource, namespace, true),
        kubeconfig_path,
    )?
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

    let out = prepared_kubectl("apply -f")?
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
    let out = prepared_kubectl_with_args(
        "delete",
        &kubectl_delete_args(resource, name, namespace),
        kubeconfig_path,
    )?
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
    let out = prepared_kubectl_with_args(
        "patch",
        &kubectl_merge_patch_args(resource, name, namespace, subresource, body_json),
        kubeconfig_path,
    )?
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
    let mut child = prepared_kubectl_with_args(
        "apply --server-side",
        &kubectl_server_side_apply_args(field_manager),
        kubeconfig_path,
    )?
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

/// Request an ephemeral ServiceAccount token via `kubectl create --raw`.
/// Returns `Ok(None)` when the API server answers 404 NotFound (for example,
/// when the cluster predates the `apprafter-admin` ServiceAccount).
pub fn kubectl_create_token_request(
    namespace: &str,
    service_account: &str,
    expiration_seconds: i64,
    kubeconfig_path: &Path,
) -> Result<Option<String>> {
    refuse_if_interrupted()?;
    let raw_path =
        format!("/api/v1/namespaces/{namespace}/serviceaccounts/{service_account}/token");
    let body = serde_json::json!({
        "apiVersion": "authentication.k8s.io/v1",
        "kind": "TokenRequest",
        "spec": {
            "expirationSeconds": expiration_seconds,
        }
    });
    let payload = serde_json::to_vec(&body)
        .map_err(|e| CliError::Other(format!("encode TokenRequest JSON: {e}")))?;
    let args = vec![
        "create".to_string(),
        "--raw".to_string(),
        raw_path.clone(),
        "-f".to_string(),
        "-".to_string(),
    ];
    let mut cmd = prepared_kubectl_with_args("token-request", &args, kubeconfig_path)?;
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| CliError::Other(format!("spawn kubectl create --raw: {e}")))?;
    let write_result = {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| CliError::Other("kubectl stdin unavailable".to_string()))?;
        stdin.write_all(&payload)
    };
    let out = child
        .wait_with_output()
        .noted()
        .map_err(|e| CliError::Other(format!("wait for kubectl create --raw: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("(NotFound)")
            || stderr.contains("NotFound")
            || stderr.to_ascii_lowercase().contains("not found")
        {
            return Ok(None);
        }
        return Err(kubectl_error(
            "create --raw",
            &raw_path,
            out.status.code(),
            &stderr,
        ));
    }
    write_result
        .map_err(|e| CliError::Other(format!("write TokenRequest to kubectl stdin: {e}")))?;
    let stdout = String::from_utf8(out.stdout)
        .map_err(|e| CliError::Other(format!("TokenRequest response is not UTF-8: {e}")))?;
    Ok(Some(stdout))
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

    #[test]
    fn cluster_wide_get_args_keep_managed_fields_only_when_requested() {
        let plain = kubectl_get_cluster_wide_args_with_managed_fields("migrationplan", None, false);
        assert_eq!(plain, vec!["get", "migrationplan", "-A", "-o", "json"]);
        let owned = kubectl_get_cluster_wide_args_with_managed_fields("migrationplan", None, true);
        assert_eq!(
            owned,
            vec![
                "get",
                "migrationplan",
                "--show-managed-fields",
                "-A",
                "-o",
                "json"
            ]
        );
        let namespaced =
            kubectl_get_cluster_wide_args_with_managed_fields("migrationplan", Some("apps"), true);
        assert_eq!(
            namespaced,
            vec![
                "get",
                "migrationplan",
                "--show-managed-fields",
                "-n",
                "apps",
                "-o",
                "json"
            ]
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

    // ---- WI-861 child harness: the production builder under an owned ambient root ----
    //
    // The real factory reads `APPRAFTER_CONFIG_DIR` and prepares the retained marker, so
    // the proof runs in a child process whose `APPRAFTER_CONFIG_DIR` the parent controls
    // through `Command::env` — child-side only, always an owned fixture root; the parent's
    // environment is never written and no default or real store is touched (the WI-866
    // pattern, in-source because the builder is `pub(crate)`). The child never spawns
    // anything: a built command is inspected literally, and a refusal means no command
    // existed at all.

    const HARNESS_KEY: &str = "APPRAFTER_WI861_HELPERS_HARNESS";
    const HARNESS_OUT: &str = "APPRAFTER_WI861_HELPERS_HARNESS_OUT";
    const HARNESS_KUBECONFIG: &str = "APPRAFTER_WI861_HELPERS_HARNESS_KUBECONFIG";
    const HARNESS_TEST_NAME: &str = "commands::k8s_helpers::tests::wi861_helpers_no_cache_harness";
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
    /// once; re-invoked with the key, it runs the PRODUCTION builder under the ambient
    /// override the parent gave it and writes the outcome — the built command's program,
    /// argv and environment, or the typed refusal after pre-checking the unsafe entry —
    /// to the result file.
    #[test]
    fn wi861_helpers_no_cache_harness() {
        let Ok(directive) = std::env::var(HARNESS_KEY) else {
            return;
        };
        let kc = PathBuf::from(std::env::var(HARNESS_KUBECONFIG).expect("harness kubeconfig"));
        let marker = PathBuf::from(std::env::var("APPRAFTER_CONFIG_DIR").expect("child override"))
            .join("run")
            .join(cli_core::kubectl_cache::MARKER_FILE_NAME);
        let payload = match directive.as_str() {
            "delete_args" => match prepared_kubectl_with_args(
                "delete",
                &kubectl_delete_args("pod", "web-0", "demo"),
                &kc,
            ) {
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
            },
            "refuse" => {
                // Checked first: the entry the parent squatted is really there and
                // really unsafe, before the production builder is asked for a command.
                let prechecked = match std::fs::symlink_metadata(&marker) {
                    Ok(md) if md.file_type().is_symlink() => "symlink",
                    Ok(md) if md.is_file() && md.len() > 0 => "occupied",
                    Ok(_) => "unexpected-entry",
                    Err(_) => "absent",
                };
                let refusal = prepared_kubectl_with_args(
                    "delete",
                    &kubectl_delete_args("pod", "web-0", "demo"),
                    &kc,
                )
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

    /// The helper-side success proof: the actual production builder, run in a child whose
    /// `APPRAFTER_CONFIG_DIR` names an owned fixture, returns a command whose program is
    /// the caller's literal, whose argv is exactly the site's own plus the mandatory
    /// `--cache-dir <marker>` pair into that same fixture, and whose only environment is
    /// the caller's `KUBECONFIG` — the marker an empty ordinary file there. The command
    /// is inspected, never spawned: no real kubectl runs.
    #[test]
    fn the_delete_builder_carries_the_site_argv_and_the_no_cache_pair() {
        let fixture = tempfile::tempdir().unwrap();
        let kc = fixture.path().join("kubeconfig");
        let lines = run_harness(fixture.path(), "delete_args", &kc);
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
                "delete".to_string(),
                "pod".to_string(),
                "web-0".to_string(),
                "-n".to_string(),
                "demo".to_string(),
                "--ignore-not-found".to_string(),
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
    /// fixture (checked first, by the child, before the builder is called), the
    /// production builder returns the helper family's refusal naming the marker — no
    /// command exists, so nothing can be launched — and the unsafe entry is left exactly
    /// as it was.
    #[test]
    fn the_helpers_refuse_an_unsafe_marker_before_any_launch() {
        let fixture = tempfile::tempdir().unwrap();
        let run = fixture.path().join("run");
        std::fs::create_dir(&run).unwrap();
        let marker = run.join(cli_core::kubectl_cache::MARKER_FILE_NAME);
        let expected = squat_unsafe_marker(&marker);
        let kc = fixture.path().join("kubeconfig");
        let lines = run_harness(fixture.path(), "refuse", &kc);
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
            refusal.contains("no-cache marker") && refusal.contains("prepare kubectl delete"),
            "the site's refusal with the typed cause: {refusal}"
        );
        let md = std::fs::symlink_metadata(&marker).expect("the unsafe entry is left as it was");
        #[cfg(unix)]
        assert!(md.file_type().is_symlink(), "{md:?}");
        #[cfg(windows)]
        assert_eq!(md.len(), 8, "{md:?}");
    }

    // ---- WI-870 driver: the REAL Core and legacy reads against the owned HTTPS fixture ----
    //
    // Never run by the normal suite (`#[ignore]`, Linux-only): the orchestrator invokes
    // this one test with `--ignored --exact`, handing it ONE descriptor through the
    // child-only `APPRAFTER_WI870_INPUT`; without it the test fails HERE, before any
    // filesystem or product call. Everything that runs is the product path
    // (`Context::for_desktop` + pinned resolver, `KubectlKube::list` with the product
    // prepare/decorate, the real `kubectl_get_json_by_selector`); the case root derives
    // from the closed route/mode and is cross-checked against the child's
    // `APPRAFTER_CONFIG_DIR`; the marker is only ever OBSERVED, no-follow.

    /// The child-only descriptor variable; never an ambient parent-level contract.
    #[cfg(target_os = "linux")]
    const WI870_INPUT_ENV: &str = "APPRAFTER_WI870_INPUT";
    /// The pinned kubectl: the resolver must yield exactly this canonical store path.
    #[cfg(target_os = "linux")]
    const WI870_PINNED_KUBECTL: &str =
        "/nix/store/f0qglbl215mx82aai5c7rs2w93ki7g58-kubectl-1.36.3/bin/kubectl";
    /// The one clearly synthetic, nonsecret bearer token the owned fixture accepts.
    #[cfg(target_os = "linux")]
    const WI870_SYNTHETIC_TOKEN: &str = "wi870-synthetic-nonsecret-token";

    /// The closed acceptance route; there is no third route and no stringly-typed one.
    #[cfg(target_os = "linux")]
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Wi870Route {
        Core,
        Legacy,
    }
    /// A product read's outcome WITH its kind: only the typed no-cache marker refusal
    /// (Core `CoreError::Kube{Other}` / legacy flattened `CliError::Other`, both naming
    /// the marker) classifies as "refused"; every other product error is unexpected.
    #[cfg(target_os = "linux")]
    enum Wi870Read {
        Items(Vec<serde_json::Value>),
        MarkerRefusal(&'static str, String),
        Unexpected(&'static str, String),
    }

    /// The actual acceptance read (or refusal) for one route, through the one product path.
    #[cfg(target_os = "linux")]
    fn wi870_read(
        route: Wi870Route,
        ctx: &apprafter_core::Context,
        kubeconfig: &apprafter_core::runtime::MaterialisedKubeconfig,
    ) -> Wi870Read {
        match route {
            Wi870Route::Core => {
                use apprafter_core::kube::{Kube as _, KubeErrorKind};
                let read = (|| {
                    let kube = apprafter_core::kube::KubectlKube::new(ctx, kubeconfig)?;
                    kube.list(
                        &apprafter_core::kube::KubeList {
                            resource: "application.apprafter.io",
                            selector: "",
                            scope: apprafter_core::kube::KubeScope::AllNamespaces,
                        },
                        &apprafter_core::CancellationToken::new(),
                    )
                })();
                match read {
                    Ok(items) => Wi870Read::Items(items),
                    Err(apprafter_core::CoreError::Kube {
                        kind: KubeErrorKind::Other,
                        detail,
                    }) if detail.contains("no-cache marker") => {
                        Wi870Read::MarkerRefusal("CoreKubeOther", detail)
                    }
                    Err(e) => Wi870Read::Unexpected("CoreUnexpected", e.to_string()),
                }
            }
            Wi870Route::Legacy => match kubectl_get_json_by_selector(
                "application.apprafter.io",
                "",
                None,
                kubeconfig.path(),
            ) {
                Ok(items) => Wi870Read::Items(items),
                Err(cli_core::CliError::Other(text)) if text.contains("no-cache marker") => {
                    Wi870Read::MarkerRefusal("CliOther", text)
                }
                Err(e) => Wi870Read::Unexpected("CliUnexpected", e.to_string()),
            },
        }
    }

    /// Observe the marker WITHOUT following links: only a true ENOENT is absence (any
    /// other stat error fails), filetype and permissions (`mode() & 0o777`) stay apart,
    /// and a symlink records its target STRING only — an arbitrary target is never
    /// stat'd or read here; the probe compares its own known sentinel bytes.
    #[cfg(target_os = "linux")]
    fn wi870_marker_record(path: &Path) -> serde_json::Value {
        use std::os::unix::fs::MetadataExt as _;
        let md = match std::fs::symlink_metadata(path) {
            Ok(md) => md,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return serde_json::Value::Null,
            Err(e) => panic!("wi870 driver gate: stat marker {path:?}: {e}"),
        };
        let read_target = if md.file_type().is_symlink() {
            // read_link errors FAIL here — never silently discarded as ".ok()".
            Some(
                std::fs::read_link(path)
                    .unwrap_or_else(|e| panic!("wi870 driver gate: read_link {path:?}: {e}"))
                    .to_string_lossy()
                    .into_owned(),
            )
        } else {
            None
        };
        serde_json::json!({
            "isSymlink": md.file_type().is_symlink(),
            "isFile": md.is_file(),
            "size": md.len(),
            "uid": md.uid(),
            "mode": format!("0o{:o}", md.mode() & 0o777),
            "nlink": md.nlink(),
            "dev": md.dev(),
            "ino": md.ino(),
            "readTarget": read_target,
        })
    }

    /// Fence the descriptor: normalized absolute exact shape — DIRECTLY under a
    /// `fixture-wi870-*` child of this worktree's native `.artifacts`, no traversal or
    /// non-normalized segments — then verify the TRUSTED chain itself (every component
    /// lstat'd no-link/dir, worktree anchor canonically identical) and stat-fence the
    /// result: no-link ordinary single-link 0600 file owned by THIS effective UID, under
    /// a real owned 0700 root. Returns the descriptor path and that fixture root.
    #[cfg(target_os = "linux")]
    fn wi870_fenced_descriptor(raw: &str, own_uid: u32) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::MetadataExt as _;
        use std::os::unix::fs::PermissionsExt as _;
        let path = PathBuf::from(raw);
        assert!(
            path.is_absolute(),
            "wi870 driver gate: absolute path required: {raw:?}"
        );
        // Path::components silently normalizes '.' segments away — reject the raw
        // string's non-normalized shapes explicitly, then the traversal components.
        assert!(
            !raw.contains("/./")
                && !raw.contains("/../")
                && !raw.ends_with("/.")
                && !raw.ends_with("/.."),
            "wi870 driver gate: the raw path must be normalized: {raw:?}"
        );
        assert!(
            !raw.contains("//"),
            "wi870 driver gate: no doubled separators allowed: {raw:?}"
        );
        let components: Vec<_> = path.components().collect();
        assert!(
            components.iter().all(|c| !matches!(
                c,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )),
            "wi870 driver gate: no traversal components allowed: {path:?}"
        );
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let worktree = manifest
            .ancestors()
            .nth(2)
            .expect("wi870 driver gate: the worktree root above cli/platform-cli");
        let artifacts = worktree.join("desktop/e2e/native/.artifacts");
        // Only this FIXED trusted chain is looked up — never a descriptor-selected path.
        let mut trusted = vec![worktree.to_path_buf(), worktree.join("cli/platform-cli")];
        let mut chain = worktree.to_path_buf();
        for part in ["desktop", "e2e", "native", ".artifacts"] {
            chain = chain.join(part);
            trusted.push(chain.clone());
        }
        for entry in &trusted {
            let md = std::fs::symlink_metadata(entry)
                .unwrap_or_else(|e| panic!("wi870 driver gate: stat trusted chain {entry:?}: {e}"));
            assert!(
                !md.is_symlink() && md.is_dir(),
                "wi870 driver gate: trusted chain entries must be real no-link directories: {entry:?}"
            );
        }
        assert_eq!(
            std::fs::canonicalize(manifest).expect("wi870 driver gate: canonicalize the anchor"),
            worktree.join("cli/platform-cli"),
            "wi870 driver gate: the worktree anchor must be canonically identical, not a symlinked lookalike"
        );
        assert_eq!(
            std::fs::canonicalize(&artifacts).expect("wi870 driver gate: canonicalize artifacts"),
            artifacts,
            "wi870 driver gate: the artifacts chain must be canonically identical"
        );
        let artifact_components: Vec<_> = artifacts.components().collect();
        assert!(
            components.len() == artifact_components.len() + 2
                && components[..artifact_components.len()] == artifact_components[..],
            "wi870 driver gate: the descriptor must be <.artifacts>/fixture-wi870-*/<case>.json exactly: {path:?}"
        );
        let utf8 = |c: &std::path::Component| c.as_os_str().to_str().map(str::to_owned);
        let fixture_name = utf8(&components[artifact_components.len()])
            .unwrap_or_else(|| panic!("wi870 driver gate: UTF-8 fixture dir required: {path:?}"));
        assert!(
            fixture_name.starts_with("fixture-wi870-"),
            "wi870 driver gate: the fixture dir must be named fixture-wi870-*: {fixture_name}"
        );
        let fixture_root = artifacts.join(&fixture_name);
        let descriptor_name = utf8(components.last().expect("at least one component"))
            .unwrap_or_else(|| {
                panic!("wi870 driver gate: UTF-8 descriptor name required: {path:?}")
            });
        assert!(
            descriptor_name.ends_with(".json"),
            "wi870 driver gate: the descriptor must be a .json file: {descriptor_name}"
        );
        let root_md = std::fs::symlink_metadata(&fixture_root).unwrap_or_else(|e| {
            panic!("wi870 driver gate: stat fixture root {fixture_root:?}: {e}")
        });
        assert!(
            !root_md.is_symlink() && root_md.is_dir(),
            "real dir required: {root_md:?}"
        );
        assert_eq!(
            root_md.uid(),
            own_uid,
            "wi870 driver gate: the fixture root must be owned by this effective UID"
        );
        assert_eq!(
            root_md.permissions().mode() & 0o777,
            0o700,
            "wi870 driver gate: the fixture root must be private 0700"
        );
        let md = std::fs::symlink_metadata(&path)
            .unwrap_or_else(|e| panic!("wi870 driver gate: stat descriptor {path:?}: {e}"));
        assert!(
            !md.is_symlink() && md.is_file(),
            "ordinary no-link file required: {md:?}"
        );
        assert_eq!(
            md.uid(),
            own_uid,
            "wi870 driver gate: the descriptor must be owned by this effective UID"
        );
        assert_eq!(
            md.permissions().mode() & 0o777,
            0o600,
            "wi870 driver gate: the descriptor must be private 0600"
        );
        assert_eq!(
            md.nlink(),
            1,
            "wi870 driver gate: a single-link descriptor: {md:?}"
        );
        (path, fixture_root)
    }

    /// The acceptance driver: one descriptor, one product read or refusal, the marker
    /// observed before and after, the result written `create_new` 0600 beside it.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires owned WI-870 HTTPS fixture"]
    fn wi870_product_no_cache_driver() {
        use std::os::unix::fs::OpenOptionsExt as _;

        // The effective UID is acquired FIRST so every fence asserts ownership against it
        // before any descriptor content is read or anything is materialised.
        // SAFETY: `geteuid(2)` cannot fail and touches nothing but its return value.
        let own_uid = unsafe { libc::geteuid() };
        let raw = std::env::var(WI870_INPUT_ENV).unwrap_or_else(|_| {
            panic!("wi870 driver gate: {WI870_INPUT_ENV} is missing — invoke only via --ignored --exact")
        });
        let (descriptor, fixture_root) = wi870_fenced_descriptor(&raw, own_uid);
        let descriptor_json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&descriptor)
                .unwrap_or_else(|e| panic!("wi870 driver gate: read {descriptor:?}: {e}")),
        )
        .unwrap_or_else(|e| panic!("wi870 driver gate: parse {descriptor:?}: {e}"));
        let route = match descriptor_json["route"].as_str() {
            Some("core") => Wi870Route::Core,
            Some("legacy") => Wi870Route::Legacy,
            other => panic!("wi870 driver gate: closed route enum violated: {other:?}"),
        };
        let refusal = descriptor_json["refusal"]
            .as_bool()
            .unwrap_or_else(|| panic!("wi870 driver gate: the refusal flag must be a bool"));
        let port = descriptor_json["port"]
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or_else(|| panic!("wi870 driver gate: the loopback port must be a u16"));
        assert!(
            port != 0,
            "wi870 driver gate: the loopback port must be nonzero"
        );
        let ca_data = descriptor_json["caBase64"]
            .as_str()
            .filter(|ca| !ca.is_empty())
            .expect(
                "wi870 driver gate: the descriptor must carry a nonempty inline test CA (base64)",
            )
            .to_owned();

        // The case root derives from THIS process's inputs, never the descriptor's say-so,
        // and is validated — with an existing run/ beneath it — BEFORE any materialise.
        let case_root = fixture_root.join(match (route, refusal) {
            (Wi870Route::Core, false) => "core",
            (Wi870Route::Legacy, false) => "legacy",
            (Wi870Route::Core, true) => "core-refusal",
            (Wi870Route::Legacy, true) => "legacy-refusal",
        });
        {
            use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
            let case_md = std::fs::symlink_metadata(&case_root)
                .unwrap_or_else(|e| panic!("wi870 driver gate: stat case root {case_root:?}: {e}"));
            assert!(
                !case_md.is_symlink() && case_md.is_dir(),
                "real dir required: {case_md:?}"
            );
            assert_eq!(
                case_md.uid(),
                own_uid,
                "wi870 driver gate: the case root must be owned by this effective UID"
            );
            assert_eq!(
                case_md.permissions().mode() & 0o777,
                0o700,
                "wi870 driver gate: the case root must be private 0700"
            );
            match std::fs::symlink_metadata(case_root.join("run")) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => panic!("wi870 driver gate: stat run/: {e}"),
                Ok(run_md) => {
                    assert!(
                        !run_md.is_symlink() && run_md.is_dir(),
                        "real dir required: {run_md:?}"
                    );
                    assert_eq!(
                        run_md.uid(),
                        own_uid,
                        "wi870 driver gate: an existing run/ must be owned by this effective UID"
                    );
                    assert_eq!(
                        run_md.permissions().mode() & 0o777,
                        0o700,
                        "wi870 driver gate: an existing run/ must be private 0700"
                    );
                }
            }
        }
        let config_dir = PathBuf::from(
            std::env::var("APPRAFTER_CONFIG_DIR")
                .expect("wi870 driver gate: the child APPRAFTER_CONFIG_DIR must be set"),
        );
        assert_eq!(
            config_dir, case_root,
            "wi870 driver gate: the child APPRAFTER_CONFIG_DIR must equal the derived case root"
        );

        // Product context: explicit owned root, five-second deadline, the UNCHANGED
        // inherited devshell PATH — never a manual PATH/HOME override.
        let ctx = apprafter_core::Context::for_desktop(case_root.clone(), "https://127.0.0.1:1")
            .with_request_timeout(std::time::Duration::from_secs(5))
            .with_tool_search_path(
                std::env::var_os("PATH").unwrap_or_default(),
                apprafter_core::PathSource::Explicit,
            );
        let expected_marker = case_root
            .join("run")
            .join(cli_core::kubectl_cache::MARKER_FILE_NAME);
        let marker = ctx
            .marker_location()
            .expect("wi870 driver gate: the marker snapshot must resolve")
            .path()
            .to_path_buf();
        assert_eq!(
            marker, expected_marker,
            "wi870 driver gate: the product Context itself must select the expected marker root"
        );

        // The pinned binary, via the product resolver: mismatch is a refusal, no fallback.
        let resolved = ctx
            .tools()
            .resolve(apprafter_core::tools::ToolId::Kubectl)
            .expect("wi870 driver gate: kubectl must resolve");
        let canonical = std::fs::canonicalize(&resolved)
            .unwrap_or_else(|e| panic!("wi870 driver gate: canonicalize {resolved:?}: {e}"));
        assert_eq!(
            canonical,
            Path::new(WI870_PINNED_KUBECTL),
            "wi870 driver gate: the resolver must yield the pinned kubectl: {canonical:?}"
        );
        // The synthetic kubeconfig: a FIXED serde_json schema serialized to JSON (valid
        // kubeconfig YAML, so descriptor values cannot inject YAML fields) — one
        // cluster/context/user, inline CA, fixed token, loopback HTTPS server only.
        let body = serde_json::json!({
            "apiVersion": "v1",
            "kind": "Config",
            "clusters": [{"name": "wi870-fixture", "cluster": {
                "server": format!("https://127.0.0.1:{port}"),
                "certificate-authority-data": ca_data,
            }}],
            "contexts": [{"name": "wi870",
                "context": {"cluster": "wi870-fixture", "user": "wi870-token"}}],
            "current-context": "wi870",
            "users": [{"name": "wi870-token", "user": {"token": WI870_SYNTHETIC_TOKEN}}],
        })
        .to_string();
        let kubeconfig = apprafter_core::runtime::materialise(&ctx, &body)
            .unwrap_or_else(|e| panic!("wi870 driver gate: materialise the kubeconfig: {e}"));
        let kubeconfig_path = kubeconfig.path().to_path_buf();
        assert!(
            kubeconfig_path.starts_with(&case_root),
            "wi870 driver gate: kubeconfig stays in the owned case root: {kubeconfig_path:?}"
        );

        // The ACTUAL product read (or refusal) through `wi870_read`, the marker observed
        // around it, then the dropped kubeconfig's true ENOENT established — never
        // exists(), which would swallow stat errors.
        let marker_before = wi870_marker_record(&marker);
        let read = wi870_read(route, &ctx, &kubeconfig);
        let marker_after = wi870_marker_record(&marker);
        drop(kubeconfig);
        match std::fs::symlink_metadata(&kubeconfig_path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("wi870 driver gate: stat dropped kubeconfig {kubeconfig_path:?}: {e}"),
            Ok(md) => panic!("wi870 driver gate: kubeconfig survived its drop: {md:?}"),
        }
        let (outcome, error_kind, error_text, items) = match read {
            Wi870Read::Items(items) => {
                assert!(
                    !items.is_empty(),
                    "wi870 driver gate: a read must decode a nonempty list"
                );
                ("ok", None, None, Some(items))
            }
            Wi870Read::MarkerRefusal(kind, text) => ("refused", Some(kind), Some(text), None),
            Wi870Read::Unexpected(kind, text) => {
                ("unexpected-product-error", Some(kind), Some(text), None)
            }
        };
        let result = serde_json::json!({
            "route": match route { Wi870Route::Core => "core", Wi870Route::Legacy => "legacy" },
            "mode": if refusal { "refusal" } else { "read" },
            "descriptor": descriptor,
            "caseRoot": case_root,
            "expectedMarker": expected_marker,
            "ownUid": own_uid,
            "kubectl": canonical,
            "kubeconfigPath": kubeconfig_path,
            "kubeconfigDeleted": true, // established by the ENOENT match above, not exists()
            "markerBefore": marker_before,
            "markerAfter": marker_after,
            "outcome": outcome,
            "errorKind": error_kind,
            "error": error_text,
            "items": items,
        });
        let output = descriptor.with_extension("result.json");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&output)
            .unwrap_or_else(|e| panic!("wi870 driver gate: create_new {output:?}: {e}"));
        file.write_all(result.to_string().as_bytes())
            .unwrap_or_else(|e| panic!("wi870 driver gate: write {output:?}: {e}"));
        if outcome == "unexpected-product-error" {
            panic!("wi870 driver gate: unexpected product error, result saved to {output:?}: {error_text:?}");
        }
    }
}
