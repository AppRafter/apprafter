// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! D.5-b: `ClusterAccess::open` in B63's order on scratch stores (every OS; the shell fake and
//! the modes on Unix), and `ClusterReach`, the one classification of a failure to open or
//! read a cluster.

use std::path::PathBuf;

use cli_core::owner_only::pretend;
use serde_json::json;

use super::*;
use crate::context::PathSource;
use crate::secrets::testing::{locked_store, CountingAccess, LockedTestStore};
use crate::secrets::{KeySession, VaultAccess, VaultRequest, VaultSession};

/// The desktop reads `why` from the error's fields and from the reach: its serde name is
/// `as_str`.
#[test]
fn no_cluster_why_serialises_as_its_name() {
    for why in [NoClusterWhy::NotProvisioned, NoClusterWhy::NotCached] {
        assert_eq!(serde_json::to_value(why).unwrap(), json!(why.as_str()));
    }
    assert_eq!(NoClusterWhy::NotCached.as_str(), "not_cached");
}

const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

/// Target `prod` of a scratch store, and a context whose only tool directory holds a `kubectl`
/// (its path in `kubectl`) that resolves and is never run.
struct Store {
    dir: tempfile::TempDir,
    kubectl: PathBuf,
    ctx: Context,
    target: TargetRef,
}

/// The target testkit's store (`prod`, active, its token in files), `state` seeded when given.
fn store(state: Option<serde_json::Value>) -> Store {
    let (dir, ctx) = crate::target::testkit::store(&["prod"], Some("prod"));
    let (ctx, kubectl) = with_kubectl(ctx, dir.path());
    if let Some(state) = state {
        seed(&ctx, state);
    }
    let target = TargetRef::named(&ctx, "prod").unwrap();
    Store {
        dir,
        kubectl,
        ctx,
        target,
    }
}

/// Target `prod` of a locked store (`locked_store`: one recovery-key slot, no key derivation),
/// its kubeconfig sealed to the store's own key; the context holds no key (`NoVaultAccess`)
/// until a test gives it one.
fn locked() -> (Store, LockedTestStore) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let made = locked_store(&root, &[("prod", None)]);
    let ctx = Context::for_desktop(root, "http://127.0.0.1:1")
        .with_home_dir(Some(dir.path().join("home")));
    let (ctx, kubectl) = with_kubectl(ctx, dir.path());
    let armored = cli_core::secrets::encrypt_for_recipient(YAML, made.recipient()).unwrap();
    seed(
        &ctx,
        json!({"server_id": 7, "server_name": "n", "kubeconfig_age": armored}),
    );
    let target = TargetRef::named(&ctx, "prod").unwrap();
    (
        Store {
            dir,
            kubectl,
            ctx,
            target,
        },
        made,
    )
}

/// `<base>/bin` as the context's only tool directory, holding a `kubectl` file: `open` resolves
/// it and never runs it.
fn with_kubectl(ctx: Context, base: &Path) -> (Context, PathBuf) {
    let bin = base.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let kubectl = bin.join(format!("kubectl{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&kubectl, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&kubectl, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (
        ctx.with_tool_search_path(bin.into_os_string(), PathSource::Explicit),
        kubectl,
    )
}

fn seed(ctx: &Context, server: serde_json::Value) {
    State {
        hetzner_cloud: Some(serde_json::from_value(server).unwrap()),
        ..Default::default()
    }
    .save(&StatePaths::for_active_target(&ctx.store(), "prod"))
    .unwrap();
}

/// A server whose kubeconfig is cached in clear: a store in files opens it with no key.
fn plain() -> serde_json::Value {
    json!({"server_id": 7, "server_name": "n", "kubeconfig_yaml": YAML})
}

fn open(ctx: &Context, target: &TargetRef) -> CoreResult<ClusterAccess> {
    ClusterAccess::open(ctx, target, &CancellationToken::new())
}

/// The kubeconfig copies in the runtime dir.
fn copies(ctx: &Context) -> Vec<String> {
    match std::fs::read_dir(ctx.runtime_dir()) {
        Ok(entries) => entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("kubeconfig-"))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// B3, B83: an access is kubectl over one owner-only copy of the target's kubeconfig in the
/// runtime dir; clones share it, and the last one dropped removes it.
#[test]
fn an_access_shares_one_owner_only_copy_until_its_last_clone_drops() {
    let s = store(Some(plain()));
    let access = open(&s.ctx, &s.target).unwrap();
    let path = access.kubeconfig_path().to_path_buf();
    assert!(path.starts_with(s.ctx.runtime_dir()), "{path:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), YAML);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let shared = access.clone();
    drop(access);
    assert!(
        path.exists(),
        "a clone keeps the copy its reads share (B83)"
    );
    assert_eq!(copies(&s.ctx).len(), 1, "one copy, not one per clone");
    drop(shared);
    assert!(!path.exists(), "the last clone removes it");
}

/// An access reads through kubectl with its own copy (`--kubeconfig <that file>`).
#[cfg(unix)]
#[test]
fn an_access_reads_through_kubectl_with_its_own_copy() {
    let s = store(Some(plain()));
    let bin = s.kubectl.parent().unwrap().to_path_buf();
    crate::kube::tests::fake_kubectl(
        &bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            "printf '%s' '{\"kind\":\"PlatformStack\"}'",
        ),
    );
    let access = open(&s.ctx, &s.target).unwrap();
    let q = crate::kube::KubeGet {
        resource: "platformstack",
        name: Some("apprafter"),
        scope: crate::kube::KubeScope::Default,
    };
    let got = access.kube().get(&q, &CancellationToken::new()).unwrap();
    assert_eq!(got, Some(json!({"kind": "PlatformStack"})));
    let argv = std::fs::read_to_string(bin.join("argv")).unwrap();
    let path = access.kubeconfig_path().display().to_string();
    assert_eq!(
        argv.lines().take(2).collect::<Vec<_>>(),
        ["--kubeconfig", path.as_str()]
    );
}

/// B3: a target whose state records no server has no cluster — and nothing is written.
#[test]
fn a_target_with_no_server_has_no_cluster_and_nothing_is_written() {
    let s = store(None);
    match open(&s.ctx, &s.target) {
        Err(CoreError::NoCluster {
            target,
            why: NoClusterWhy::NotProvisioned,
        }) => assert_eq!(target, "prod"),
        other => panic!("{other:?}"),
    }
    assert!(!s.ctx.runtime_dir().exists(), "nothing written");
}

/// B3: a server with no kubeconfig cached has no cluster to read either.
#[test]
fn a_server_with_no_cached_kubeconfig_has_no_cluster() {
    let s = store(Some(json!({"server_id": 7, "server_name": "n"})));
    match open(&s.ctx, &s.target) {
        Err(CoreError::NoCluster {
            target,
            why: NoClusterWhy::NotCached,
        }) => assert_eq!(target, "prod"),
        other => panic!("{other:?}"),
    }
    assert!(copies(&s.ctx).is_empty());
}

/// B63 (2) before (3): a target with no cluster is told so before anything about tools.
#[test]
fn a_target_with_no_cluster_is_told_so_before_anything_about_tools() {
    let s = store(None);
    std::fs::remove_file(&s.kubectl).unwrap();
    let got = open(&s.ctx, &s.target);
    assert!(
        matches!(
            got,
            Err(CoreError::NoCluster {
                why: NoClusterWhy::NotProvisioned,
                ..
            })
        ),
        "{got:?}"
    );
}

/// B63 (3) before (4), B8 (3): a missing kubectl is said before the store is asked — no
/// prompt and no decryption for a read that cannot run.
#[test]
fn a_missing_kubectl_is_said_before_the_store_is_asked() {
    let (s, _made) = locked();
    std::fs::remove_file(&s.kubectl).unwrap();
    let asked = Arc::new(CountingAccess::default());
    let ctx = s.ctx.clone().with_vault_access(asked.clone());
    match open(&ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::ExternalToolNotFound { tool, .. })) => {
            assert_eq!(tool, "kubectl")
        }
        other => panic!("expected tool_not_found before the store is asked, got {other:?}"),
    }
    assert_eq!(
        asked.asked(),
        0,
        "the store was asked before kubectl was found"
    );
}

/// B3 (4): on a locked store the client's access decides; with no key here it is
/// `store_locked`, and nothing is written.
#[test]
fn a_locked_store_with_no_key_here_is_store_locked_and_nothing_is_written() {
    let (s, _made) = locked();
    match open(&s.ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::StoreLocked { .. })) => {}
        other => panic!("{other:?}"),
    }
    assert!(copies(&s.ctx).is_empty());
}

/// B3 (4): with the key the client holds, the locked store's cache opens.
#[test]
fn a_locked_store_opens_with_the_key_the_client_holds() {
    let (s, made) = locked();
    let ctx = s.ctx.clone().with_vault_access(made.access());
    let access = open(&ctx, &s.target).unwrap();
    assert_eq!(
        std::fs::read_to_string(access.kubeconfig_path()).unwrap(),
        YAML
    );
}

/// ADR 0069 §7: a store between lock states refuses every secret (`lock_incomplete`).
#[test]
fn a_store_between_lock_states_is_lock_incomplete() {
    let (s, made) = locked();
    let root = s.ctx.config_root().to_path_buf();
    let held = cli_core::StoreLock::exclusive(&s.ctx.store()).unwrap();
    let mut file = crate::secrets::read_store_file(&root).unwrap().unwrap();
    file.secrets = crate::secrets::SecretsMode::Locking;
    crate::secrets::write_store_file(&root, &file, &held).unwrap();
    drop(held);
    let ctx = s.ctx.clone().with_vault_access(made.access());
    match open(&ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::LockIncomplete {
            phase: cli_core::LockPhase::Locking,
            ..
        })) => {}
        other => panic!("{other:?}"),
    }
    assert!(copies(&ctx).is_empty());
}

/// GOTCHA-120: a missing age key is `age_key_missing`, and a read never makes one.
#[test]
fn a_missing_age_key_is_age_key_missing_and_no_key_is_made() {
    let s = store(Some(json!({
        "server_id": 7,
        "server_name": "n",
        "kubeconfig_age": "-----BEGIN AGE ENCRYPTED FILE-----\n-----END AGE ENCRYPTED FILE-----\n"
    })));
    match open(&s.ctx, &s.target) {
        Err(CoreError::AgeKeyMissing { path }) => {
            assert_eq!(path, s.ctx.age_key_path().display().to_string())
        }
        other => panic!("{other:?}"),
    }
    assert!(!s.ctx.age_key_path().exists(), "a read never makes a key");
    assert!(copies(&s.ctx).is_empty());
}

/// A cache sealed to another key is `cache_undecryptable` for this target, and nothing is
/// written.
#[test]
fn a_cache_under_another_key_is_undecryptable() {
    let s = store(None);
    cli_core::secrets::load_or_create_identity(s.ctx.age_key_path()).unwrap();
    let other =
        cli_core::secrets::load_or_create_identity(&s.dir.path().join("other.key")).unwrap();
    let armored = cli_core::secrets::encrypt_for_recipient(YAML, &other.to_public()).unwrap();
    seed(
        &s.ctx,
        json!({"server_id": 7, "server_name": "n", "kubeconfig_age": armored}),
    );
    match open(&s.ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::CacheUndecryptable { target, .. })) => {
            assert_eq!(target, "prod")
        }
        other => panic!("{other:?}"),
    }
    assert!(copies(&s.ctx).is_empty());
}

/// B63 (1), GOTCHA-302: the store is checked before any of it is read. A state folder another
/// account owns could hold a state.json naming its own cluster: refused by name, never read as
/// "no cluster" — on every OS (the owner is pretended).
#[test]
fn a_folder_another_account_owns_is_refused_before_the_state_is_read() {
    let s = store(None);
    let state = s.ctx.store().state_dir("prod");
    std::fs::create_dir_all(&state).unwrap();
    let _foreign = pretend::foreign_owner(&state);
    match open(&s.ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::StoreNotPrivate {
            path,
            problem: cli_core::StoreFolderProblem::ForeignOwner,
        })) => assert_eq!(path, state),
        other => panic!("expected store_not_private, never no_cluster: {other:?}"),
    }
}

/// B63 (1): a store its group can change, with no server, is `store_not_private` — never
/// `no_cluster`.
#[cfg(unix)]
#[test]
fn a_group_writable_store_with_no_server_is_not_private() {
    let s = store(None);
    let root = s.ctx.config_root().to_path_buf();
    let _open = cli_core::owner_only::testing::ModeGuard::set(&root, 0o770);
    let _shared = pretend::group_alone(false);
    match open(&s.ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::StoreNotPrivate {
            path,
            problem: cli_core::StoreFolderProblem::WritableByOthers,
        })) => assert_eq!(path, root),
        other => panic!("expected store_not_private, never no_cluster: {other:?}"),
    }
}

/// WI-475: with a server too, a store other accounts can write is refused, and nothing of it
/// is decrypted or written.
#[cfg(unix)]
#[test]
fn a_store_others_can_write_is_refused_with_a_server_too() {
    let s = store(Some(plain()));
    let root = s.ctx.config_root().to_path_buf();
    let _open = cli_core::owner_only::testing::ModeGuard::set(&root, 0o777);
    match open(&s.ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::StoreNotPrivate {
            path,
            problem: cli_core::StoreFolderProblem::WritableByOthers,
        })) => assert_eq!(path, root),
        other => panic!("{other:?}"),
    }
    assert!(copies(&s.ctx).is_empty());
}

/// B63 (1), GOTCHA-302, F1: a state folder another account owns and keeps closed (mode 000, as
/// such a folder made 0700 is to this account) is `store_not_private` by name — read first, its
/// state.json would read as absent, and the target as having no cluster.
#[cfg(unix)]
#[test]
fn a_foreign_closed_state_folder_is_not_private_never_no_cluster() {
    let s = store(Some(plain()));
    let state = s.ctx.store().state_dir("prod");
    let _foreign = pretend::foreign_owner(&state);
    let _closed = cli_core::owner_only::testing::ModeGuard::closed(&state);
    match open(&s.ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::StoreNotPrivate {
            path,
            problem: cli_core::StoreFolderProblem::ForeignOwner,
        })) => assert_eq!(path, state),
        other => panic!("expected store_not_private, never no_cluster: {other:?}"),
    }
}

/// GOTCHA-173, critic finding 3: a state this account cannot reach — its own `.apprafter`
/// closed, which the privacy check lists and never opens — is an I/O error naming the file,
/// never a target with no cluster (`State::load_or_default` alone reads it as absent).
#[cfg(unix)]
#[test]
fn an_unreachable_state_is_an_error_never_no_cluster() {
    let s = store(Some(plain()));
    let paths = StatePaths::for_active_target(&s.ctx.store(), "prod");
    let _closed = cli_core::owner_only::testing::ModeGuard::closed(&paths.state_dir());
    match open(&s.ctx, &s.target) {
        Err(CoreError::Cli(cli_core::CliError::StorePathIo { path, .. })) => {
            assert_eq!(path, paths.state_file())
        }
        other => panic!("expected an I/O error naming the state, never no_cluster: {other:?}"),
    }
    assert!(copies(&s.ctx).is_empty());
}

/// The client's access, tripping `cancel` as the store opens: a lock landing after kubectl
/// was found and before the copy is written (B84) — with no clock.
#[derive(Debug)]
struct TripsAsItOpens {
    inner: Arc<dyn VaultAccess>,
    cancel: CancellationToken,
}

impl VaultAccess for TripsAsItOpens {
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
        self.cancel.cancel();
        self.inner.session(req)
    }

    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
        self.inner.write_key(req)
    }
}

/// B63 (6), B84: a cancel that landed while the store opened gets no copy — the one written
/// before the check is removed — and the read is `Cancelled`.
#[test]
fn a_cancel_while_the_store_opens_leaves_no_copy() {
    let (s, made) = locked();
    let cancel = CancellationToken::new();
    let ctx = s.ctx.clone().with_vault_access(Arc::new(TripsAsItOpens {
        inner: made.access(),
        cancel: cancel.clone(),
    }));
    match ClusterAccess::open(&ctx, &s.target, &cancel) {
        Err(CoreError::Cancelled) => {}
        other => panic!("{other:?}"),
    }
    assert!(cancel.is_cancelled(), "the store was asked: the premise");
    assert!(
        copies(&ctx).is_empty(),
        "the copy written before the check is gone"
    );
    // The same store and key open when nothing trips: the cancel is what refused.
    let ok = open(&s.ctx.clone().with_vault_access(made.access()), &s.target);
    assert!(ok.is_ok(), "{ok:?}");
}

/// B84, ADR 0068 §8, critic finding 5: a read whose token the lock tripped before its open
/// asks the store nothing, decrypts nothing and writes nothing.
#[test]
fn a_cancelled_open_asks_the_store_nothing() {
    let (s, _made) = locked();
    let asked = Arc::new(CountingAccess::default());
    let ctx = s.ctx.clone().with_vault_access(asked.clone());
    let cancel = CancellationToken::new();
    cancel.cancel();
    match ClusterAccess::open(&ctx, &s.target, &cancel) {
        Err(CoreError::Cancelled) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(asked.asked(), 0, "a cancelled open asked the store");
    assert!(copies(&ctx).is_empty());
}

const UNAUTHORIZED: &str = "error: You must be logged in to the server (Unauthorized)\n";
const FORBIDDEN: &str =
    "Error from server (Forbidden): platformstacks.apprafter.io \"apprafter\" is forbidden\n";

fn kubectl_failure(stderr: &str) -> CoreError {
    CoreError::from(cli_core::diagnose::kubectl_error(
        "get",
        "platformstack",
        Some(1),
        stderr,
    ))
}

/// The status a reach serialises under: what the desktop keys its access state on.
fn status_of(e: CoreError) -> String {
    let shown = e.to_string();
    serde_json::to_value(ClusterReach::from_error(&e)).unwrap()["status"]
        .as_str()
        .unwrap_or_else(|| panic!("{shown}: no status"))
        .to_string()
}

/// §3.2, B70: every failure to open or read a cluster is one reach — no cluster; every refusal
/// of the target store (each lock refusal cli-core has, and a missing age key); kubectl missing
/// or only a shim; no answer; a 401 — and anything else is `failed`, a 403 among them (never a
/// reach) and a cancel the caller did not drop first.
#[test]
fn every_failure_to_open_or_read_is_one_reach() {
    use cli_core::CliError as C;
    let cases: Vec<(CoreError, &str)> = vec![
        (
            CoreError::NoCluster {
                target: "prod".into(),
                why: NoClusterWhy::NotProvisioned,
            },
            "no_cluster",
        ),
        (
            CoreError::AgeKeyMissing { path: "/k".into() },
            "store_refused",
        ),
        (
            C::ExternalToolNotFound {
                tool: "kubectl".into(),
                needed_by: "status".into(),
                purpose: "talks to the cluster".into(),
                install: "Install kubectl.".into(),
            }
            .into(),
            "tool_missing",
        ),
        (
            CoreError::ToolUnsupported {
                tool: "kubectl".into(),
                path: r"C:\tools\kubectl.cmd".into(),
            },
            "tool_missing",
        ),
        (
            CoreError::Kube {
                kind: KubeErrorKind::Unreachable,
                detail: "no answer within 12 s".into(),
            },
            "unreachable",
        ),
        (
            kubectl_failure(
                "The connection to the server 127.0.0.1:6443 was refused - did you specify the \
                 right host or port?\n",
            ),
            "unreachable",
        ),
        (
            CoreError::Kube {
                kind: KubeErrorKind::Unauthorized,
                detail: UNAUTHORIZED.trim().into(),
            },
            "unauthorized",
        ),
        (kubectl_failure(UNAUTHORIZED), "unauthorized"),
        (kubectl_failure(FORBIDDEN), "failed"),
        (
            kubectl_failure("error: the server doesn't have a resource type \"platformstacks\"\n"),
            "failed",
        ),
        (CoreError::Cancelled, "failed"),
        (C::Io(std::io::Error::other("disk full")).into(), "failed"),
    ];
    for (e, want) in cases {
        let shown = e.to_string();
        assert_eq!(status_of(e), want, "{shown}");
    }
    for e in crate::error::samples::lock_errors() {
        let shown = e.to_string();
        assert_eq!(status_of(e.into()), "store_refused", "{shown}");
    }
}

/// A reach serialises by its status with camelCase fields, an error as the desktop's
/// `UiError` — for a 401, its kind and kubectl's line (B71).
#[test]
fn a_reach_serialises_as_its_status_with_its_error() {
    assert_eq!(
        serde_json::to_value(ClusterReach::Reached).unwrap(),
        json!({"status": "reached"})
    );
    assert_eq!(
        serde_json::to_value(ClusterReach::NotBootstrapped).unwrap(),
        json!({"status": "not_bootstrapped"})
    );
    assert_eq!(
        serde_json::to_value(ClusterReach::NoCluster {
            why: NoClusterWhy::NotCached
        })
        .unwrap(),
        json!({"status": "no_cluster", "why": "not_cached"})
    );
    let reach = ClusterReach::from_error(&kubectl_failure(UNAUTHORIZED));
    match &reach {
        ClusterReach::Unauthorized { error } => assert_eq!(
            error.code.as_deref(),
            Some("apprafter::cluster::kubectl_failed")
        ),
        other => panic!("{other:?}"),
    }
    let v = serde_json::to_value(&reach).unwrap();
    assert_eq!(v["status"], "unauthorized");
    assert_eq!(
        v["error"]["fields"],
        json!({"kind": "unauthorized", "detail": UNAUTHORIZED.trim()})
    );
}
