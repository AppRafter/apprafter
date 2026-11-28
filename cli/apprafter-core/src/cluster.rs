// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! One access to a target's cluster (D.5 overview §3.2; B3 as ordered by B63, B70, B83, B84):
//! the one door every D.5 read goes through, in the CLI and the desktop alike.
//!
//! [`ClusterAccess::open`] checks, in doctor's order, that the store is this account's alone
//! (WI-475, GOTCHA-302: before any of it is read), that the target has a server, and that
//! `kubectl` resolves (before anything is decrypted or asked); then it opens the cached
//! kubeconfig through the secret store (on a locked store the client's `VaultAccess` decides),
//! writes it owner-only into the runtime dir, and checks its cancel last: a cancel that landed
//! while the store opened gets no copy (B84). Clones share that one copy (the desktop's
//! overlapping reads of one target, B83); the last one dropped removes it.
//!
//! [`ClusterReach`] is the one classification of a failure to open or read a cluster.

use std::path::Path;
use std::sync::Arc;

use cli_state::{State, StatePaths};
use miette::Diagnostic;
use serde::Serialize;

use crate::apps::{
    logs_launch_plan, named_managed_registration, AppLogs, LogsCounts, LogsEnd, NoLogsRead,
};
use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::UiError;
use crate::error::{CoreError, CoreResult};
use crate::kube::{kube_error_kind, KubeErrorKind};
use crate::kube::{Kube, KubectlKube};
use crate::report::Reporter;
use crate::runtime::{materialise, MaterialisedKubeconfig};
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

/// WI-1064 round 2's entry-point tests through [`ClusterAccess::app_logs`] live in the
/// inline `logs_tests` below: they need a real fake `kubectl`, a fifo and pids (the plan's
/// Gate for the Windows check), and `tests.rs` — whose scratch-store helpers they would
/// otherwise borrow — is outside this round's allowed paths.
#[cfg(test)]
mod tests;

/// Why a target has no cluster to read (B3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NoClusterWhy {
    /// Its state records no server: never provisioned, or destroyed.
    NotProvisioned,
    /// A server, and no kubeconfig cached for it.
    NotCached,
}

impl NoClusterWhy {
    /// The snake_case name the desktop's error fields carry.
    pub fn as_str(self) -> &'static str {
        match self {
            NoClusterWhy::NotProvisioned => "not_provisioned",
            NoClusterWhy::NotCached => "not_cached",
        }
    }

    /// The reason in the core's message; the CLI keeps its own two texts (B5, B71).
    pub(crate) fn reason(self) -> &'static str {
        match self {
            NoClusterWhy::NotProvisioned => "no server is provisioned for it",
            NoClusterWhy::NotCached => "no kubeconfig is cached for its server",
        }
    }
}

/// A target's cluster, opened ([`ClusterAccess::open`]): `kubectl` over a copy of the target's
/// kubeconfig that only this account can read, in the runtime dir. Clones share the copy (B83:
/// the desktop's overlapping reads of one target); the last one dropped removes it.
#[derive(Debug, Clone)]
pub struct ClusterAccess {
    kube: KubectlKube,
    file: Arc<MaterialisedKubeconfig>,
}

impl ClusterAccess {
    /// B63's order, each step before anything the next one reads or asks:
    /// 1. the store is this account's alone (`store_not_private`, WI-475);
    /// 2. the target's state records a server (`NoCluster { NotProvisioned }`: a target with no
    ///    cluster is told so before anything about tools);
    /// 3. `kubectl` resolves (`tool_not_found` / `tool_unsupported`), before any decryption or
    ///    prompt; a cancel that already landed refuses here, before the store is asked;
    /// 4. the secret store opens the cached kubeconfig — on a locked store the client's
    ///    `VaultAccess` decides: a held key, a terminal's window, a prompt or `store_locked` —
    ///    or there is none (`NoCluster { NotCached }`);
    /// 5. the copy is written owner-only in `ctx.runtime_dir()`;
    /// 6. `cancel` is checked: a cancel that landed meanwhile removes the copy and returns
    ///    `Cancelled` (B84).
    pub fn open(
        ctx: &Context,
        target: &TargetRef,
        cancel: &CancellationToken,
    ) -> CoreResult<ClusterAccess> {
        // (1) WI-475, GOTCHA-302: before any of the store is read — a state.json under a folder
        // another account owns could name its own cluster, and one it keeps closed reads as
        // absent (F1).
        cli_core::store_privacy::ensure_private(&ctx.store())?;
        // (2) The state. `State::load_or_default` reads a state file it cannot reach as absent
        // (`exists()` is false on EACCES, GOTCHA-173): one this account cannot reach is an
        // error naming it here, never a target with no cluster.
        let paths = StatePaths::for_active_target(&ctx.store(), target.name());
        let state_file = paths.state_file();
        if let Err(source) = state_file.try_exists() {
            return Err(cli_core::CliError::StorePathIo {
                path: state_file,
                source,
            }
            .into());
        }
        let Some(server) = State::load_or_default(&paths)?.hetzner_cloud else {
            return Err(no_cluster(target, NoClusterWhy::NotProvisioned));
        };
        // (3) Doctor's order: kubectl before anything is decrypted or asked.
        ctx.tools().resolve(ToolId::Kubectl)?;
        // B84, ADR 0068 §8: a cancel that landed before the store is asked (the app's lock
        // between a read's check and its open) asks nothing and decrypts nothing.
        cancel.check()?;
        // (4) The cache, through the secret store: its privacy check, its lock, its key.
        let Some(body) = ctx.secrets().cached_kubeconfig(&server, target.name())? else {
            return Err(no_cluster(target, NoClusterWhy::NotCached));
        };
        // (5) Owner-only, in the runtime dir; the clear text in memory goes with `body`.
        let file = materialise(ctx, &body)?;
        drop(body);
        // (6) B84: a cancel that landed while the store opened (the app's lock) gets no copy.
        if let Err(cancelled) = cancel.check() {
            drop(file);
            return Err(cancelled.into());
        }
        let kube = KubectlKube::new(ctx, &file)?;
        Ok(ClusterAccess {
            kube,
            file: Arc::new(file),
        })
    }

    /// The cluster API over this access's copy.
    pub fn kube(&self) -> &dyn Kube {
        &self.kube
    }

    /// The copy's path: the CLI's `platform status` re-check borrows it until D.10 (B14, B60).
    pub fn kubeconfig_path(&self) -> &Path {
        self.file.path()
    }

    /// The application-logs read (WI-1064 round 2): the EXACT named managed registration
    /// in the requested AppProject visibility — the selected list row's `metadata.name`,
    /// addressed as returned, never a suffix split off a hyphenated name, and never a
    /// lookalike (the primary half of `apps::registration_with`) — then the shared
    /// resolution and argv ([`crate::apps::logs_launch_plan`]), then the Tools-resolved
    /// `kubectl logs` streamed through [`KubectlKube::stream`] over THIS access's owned
    /// kubeconfig copy, which stays alive through the stream's exit and is removed when
    /// the last clone of the access drops. Clones share the copy (B83), so overlapping
    /// streams of one target stream over one file.
    ///
    /// Startup refuses before any child: a missing, unmanaged or out-of-project
    /// registration (all one [`NoLogsRead::Missing`], as the drill-in's `Missing` is), a
    /// resolution the shared rules refuse, or an identity that fails the object-name
    /// checks is the typed [`AppLogs::Refused`] — no argv is built past the checks and no
    /// child runs. `Ok(Ran)` covers finite and follow alike: [`LogsEnd::Exited`] is the
    /// child's own end (its nonzero exit is that value, never an error),
    /// [`LogsEnd::Stopped`] is the cancel's. The `Err`s are the read's own, typed: a
    /// cancellation (`Cancelled` — including one that lands between the GET and the
    /// launch, which no child answers), a missing kubectl (`tool_not_found`), a refused
    /// no-cache marker (nothing launched), a failure to start or watch the child. No
    /// secret, stderr or raw cluster object rides along in either arm.
    ///
    /// `name` is canonicalised and validated before the cluster is asked; `project`
    /// scopes the visibility exactly as the list does (unless `all_projects`); `workload`
    /// and `pod` are the shared resolution's overrides; `follow` makes `-f`, `tail` feeds
    /// `--tail=` (`< 0` omits it) and `container` feeds `-c`.
    #[allow(clippy::too_many_arguments)]
    pub fn app_logs(
        &self,
        name: &str,
        project: &str,
        all_projects: bool,
        workload: Option<&str>,
        pod: Option<&str>,
        follow: bool,
        tail: i64,
        container: Option<&str>,
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<AppLogs> {
        // The exact registration first: GET, then the same three checks the list rows and
        // the drill-in are held to. Nothing else is read, and nothing is launched until
        // the plan says so.
        let Some(app) =
            named_managed_registration(self.kube(), name, project, all_projects, cancel)?
        else {
            return Ok(AppLogs::Refused {
                why: NoLogsRead::Missing,
            });
        };
        let launch = match logs_launch_plan(&app, workload, pod, follow, tail, container) {
            Ok(launch) => launch,
            Err(why) => return Ok(AppLogs::Refused { why }),
        };
        // The launch: the shared stream over THIS access's owned copy — through the
        // stream's exit; the copy is removed only when the access itself drops.
        let run = self.kube.stream(&launch.args, reporter, cancel)?;
        let counts = LogsCounts {
            stdout_events: run.stdout_events,
            stderr_events: run.stderr_events,
            stdout_bytes: run.stdout_bytes,
            stderr_bytes: run.stderr_bytes,
        };
        let end = if run.cancelled {
            LogsEnd::Stopped { counts }
        } else {
            LogsEnd::Exited {
                exit: run.exit,
                counts,
            }
        };
        Ok(AppLogs::Ran {
            namespace: launch.namespace,
            workloads: launch.workloads,
            end,
        })
    }
}

fn no_cluster(target: &TargetRef, why: NoClusterWhy) -> CoreError {
    CoreError::NoCluster {
        target: target.name().to_string(),
        why,
    }
}

/// How a read reached — or did not reach — a target's cluster (§3.2; B25 as changed by B70):
/// what the desktop's screens key their access state on. Decided by the access and the first
/// request only: a 403 on one kind is that section's "could not read" (B70), never a reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ClusterReach {
    /// The cluster answered.
    Reached,
    /// Nothing to read: no server, or no kubeconfig cached for it.
    NoCluster { why: NoClusterWhy },
    /// The target store refused its secrets — locked with no key here, not private, a lock
    /// unfinished, a key missing, a cache that does not open, … (every
    /// `apprafter::secrets::` code): the store's own sentence, never "can't reach".
    StoreRefused { error: UiError },
    /// `kubectl` is not installed, or only as a shim that cannot be run.
    ToolMissing { error: UiError },
    /// The cluster's API did not answer: a refused connection, our own deadline.
    Unreachable { error: UiError },
    /// A 401: the cached credentials no longer open the cluster (B70).
    Unauthorized { error: UiError },
    /// The cluster answered and has no PlatformStack yet (the report's caller says so, B78).
    NotBootstrapped,
    /// Anything else — a 403 among them, and a cancel the caller did not drop first.
    Failed { error: UiError },
}

/// The codes of the target store's refusals — cli-core's lock refusals and the core's
/// `AgeKeyMissing`: one family, one reach.
const STORE_CODES: &str = "apprafter::secrets::";
impl ClusterReach {
    /// The one classification of a failure to open or read a cluster (doctor's Cluster rows
    /// are the template): what the desktop shows for a read that did not answer (§4.12), and
    /// what `status` records as its own reach (d5-d2a). A 401 is `Unauthorized`, no answer
    /// `Unreachable`; a 403 is `Failed` — on the first request the caller makes it that
    /// section's `NotRead` instead (B70). A cancel is the caller's to drop before it
    /// classifies (B20); here it is `Failed` too.
    pub fn from_error(e: &CoreError) -> ClusterReach {
        let error = || UiError::from(e);
        if let CoreError::NoCluster { why, .. } = e {
            return ClusterReach::NoCluster { why: *why };
        }
        if matches!(
            e,
            CoreError::Cli(cli_core::CliError::ExternalToolNotFound { .. })
                | CoreError::ToolUnsupported { .. }
        ) {
            return ClusterReach::ToolMissing { error: error() };
        }
        if e.code()
            .is_some_and(|code| code.to_string().starts_with(STORE_CODES))
        {
            return ClusterReach::StoreRefused { error: error() };
        }
        match kube_error_kind(e) {
            Some(KubeErrorKind::Unreachable) => ClusterReach::Unreachable { error: error() },
            Some(KubeErrorKind::Unauthorized) => ClusterReach::Unauthorized { error: error() },
            _ => ClusterReach::Failed { error: error() },
        }
    }
}

/// WI-1064 round 2's entry-point tests: the whole logs operation through
/// [`ClusterAccess::app_logs`] over a real fake `kubectl` — an early line from the
/// requested workload while the child still runs, a Stop that ends and reaps it, the
/// owned kubeconfig copy that dies with the access, a finite child's own nonzero exit,
/// and every startup refusal launching nothing. They need `sh`, a fifo and pids (the
/// plan's Gate for the Windows check).
#[cfg(all(test, unix))]
mod logs_tests {
    use std::path::Path;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use super::*;
    use crate::kube::tests::{fake_kubectl, fifo};
    use crate::process::alive;
    use crate::report::{Event, NullReporter, Stream};

    /// A hang guard only (GOTCHA-332): every wait is for an EVENT — a file, a chunk on the
    /// reporter, a return on the channel — and the bounds exist to turn a hang into a
    /// failure, never to pass on time.
    const HANG_GUARD: Duration = Duration::from_secs(30);

    /// The kubeconfig body `open` materialises: no credential of any kind.
    const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

    /// The fake `kubectl`'s answers. The GET argv arrives as `--kubeconfig <file> get
    /// application.argoproj.io <name> -n argocd -o json --cache-dir <marker>` (the client
    /// flags are shifted off first) and the five names answer the five registrations the
    /// cases need; a `logs` argv is dumped whole — argv, `KUBECONFIG`, the child's pid —
    /// and then, only in the follow shape, prints one line to each stream and blocks on
    /// the fifo nobody writes. Two `"$0" __probe` forks stand between the builtins and the
    /// blocking read: a shell flushes its builtin output before it forks an external
    /// command, so the pid file and the pipes hold what they hold no matter which `/bin/sh`
    /// is (dash buffers builtin output where bash flushes; GOTCHA of WI-1064 round 1).
    const SCRIPT: &str = concat!(
        r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi"#,
        "\n",
        r#"case "$1" in --request-timeout=*) shift;; esac"#,
        "\n",
        r#"if [ "$1" = "logs" ]; then"#,
        "\n",
        r#"  for a in "$@"; do printf '%s\n' "$a"; done > "${0%/*}/logs-argv""#,
        "\n",
        r#"  printf '%s' "$KUBECONFIG" > "${0%/*}/logs-kubeconfig""#,
        "\n",
        r#"  printf '%s' "$$" > "${0%/*}/logs-pid""#,
        "\n",
        r#"  "$0" __probe"#,
        "\n",
        r#"  printf 'stdout-line-one\n'"#,
        "\n",
        r#"  printf 'stderr-line-one\n' >&2"#,
        "\n",
        r#"  "$0" __probe"#,
        "\n",
        r#"  read line < "${0%/*}/fifo""#,
        "\n",
        r#"  exit 0"#,
        "\n",
        r#"fi"#,
        "\n",
        r#"if [ "$1" = "get" ]; then"#,
        "\n",
        r#"  case "$3" in"#,
        "\n",
        r#"  demo-prod)"#,
        "\n",
        r#"    printf '%s' '{"metadata":{"name":"demo-prod","labels":{"apprafter.io/managed-by":"apprafter","apprafter.io/application":"demo"}},"spec":{"project":"acme","destination":{"namespace":"demo-prod-ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"demo-prod-ns"}]}}'"#,
        "\n",
        r#"    ;;"#,
        "\n",
        r#"  raw-app)"#,
        "\n",
        r#"    printf '%s' '{"metadata":{"name":"raw-app"},"spec":{"project":"acme","destination":{"namespace":"raw-ns"}},"status":{"resources":[]}}'"#,
        "\n",
        r#"    ;;"#,
        "\n",
        r#"  unplaced)"#,
        "\n",
        r#"    printf '%s' '{"metadata":{"name":"unplaced","labels":{"apprafter.io/managed-by":"apprafter"}},"spec":{"project":"acme","destination":{"namespace":"unplaced-ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"Web","namespace":"unplaced-ns"}]}}'"#,
        "\n",
        r#"    ;;"#,
        "\n",
        r#"  badns)"#,
        "\n",
        r#"    printf '%s' '{"metadata":{"name":"badns","labels":{"apprafter.io/managed-by":"apprafter"}},"spec":{"project":"acme","destination":{"namespace":"Bad_Ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"Bad_Ns"}]}}'"#,
        "\n",
        r#"    ;;"#,
        "\n",
        r#"  absent)"#,
        "\n",
        r#"    printf '%s\n' 'Error from server (NotFound): applications.argoproj.io \"absent\" not found' >&2"#,
        "\n",
        r#"    exit 1"#,
        "\n",
        r#"  esac"#,
        "\n",
        r#"fi"#,
        "\n",
    );

    /// The finite variant: the same dump and lines, then the child's own nonzero exit —
    /// no fifo, no follow.
    const FINITE_SCRIPT: &str = concat!(
        r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi"#,
        "\n",
        r#"case "$1" in --request-timeout=*) shift;; esac"#,
        "\n",
        r#"if [ "$1" = "logs" ]; then"#,
        "\n",
        r#"  for a in "$@"; do printf '%s\n' "$a"; done > "${0%/*}/logs-argv""#,
        "\n",
        r#"  printf '%s' "$KUBECONFIG" > "${0%/*}/logs-kubeconfig""#,
        "\n",
        r#"  printf 'stdout-line-one\n'"#,
        "\n",
        r#"  printf 'stderr-line-one\n' >&2"#,
        "\n",
        r#"  exit 7"#,
        "\n",
        r#"fi"#,
        "\n",
        r#"if [ "$1" = "get" ]; then"#,
        "\n",
        r#"  case "$3" in"#,
        "\n",
        r#"  demo-prod)"#,
        "\n",
        r#"    printf '%s' '{"metadata":{"name":"demo-prod","labels":{"apprafter.io/managed-by":"apprafter"}},"spec":{"project":"acme","destination":{"namespace":"demo-prod-ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"demo-prod-ns"}]}}'"#,
        "\n",
        r#"    ;;"#,
        "\n",
        r#"  esac"#,
        "\n",
        r#"fi"#,
        "\n",
    );

    /// Target `prod` of a scratch store in files mode, with the fake `kubectl` in its only
    /// tool directory — the setup `tests` uses, duplicated here because `tests.rs` is
    /// outside this round's allowed paths. Returns the context, the target, the bin dir
    /// and the access once open.
    fn opened(
        script: &str,
    ) -> (
        tempfile::TempDir,
        Context,
        TargetRef,
        std::path::PathBuf,
        ClusterAccess,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let kubectl = bin.join(format!("kubectl{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&kubectl, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&kubectl, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let ctx = Context::for_desktop(dir.path().join("config"), "http://127.0.0.1:1")
            .with_tool_search_path(
                bin.clone().into_os_string(),
                crate::context::PathSource::Explicit,
            );
        let t = cli_core::target::Target {
            name: "prod".into(),
            config: cli_core::target::TargetConfig {
                provider: "hetzner-cloud".into(),
                ..Default::default()
            },
            credentials: cli_core::target::TargetCredentials::default(),
        };
        cli_core::save_target(&ctx.store(), &t).unwrap();
        cli_state::State {
            hetzner_cloud: Some(
                serde_json::from_value(serde_json::json!({
                    "server_id": 7, "server_name": "n", "kubeconfig_yaml": YAML
                }))
                .unwrap(),
            ),
            ..Default::default()
        }
        .save(&cli_state::StatePaths::for_active_target(
            &ctx.store(),
            "prod",
        ))
        .unwrap();
        let target = TargetRef::named(&ctx, "prod").unwrap();
        fake_kubectl(&bin, script);
        let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
        (dir, ctx, target, bin, access)
    }

    /// Wait until `path` holds a pid and return it: the event a test waits for (GOTCHA-332).
    /// The redirection that creates the file precedes the writer, so existence alone is not
    /// the fact — the pid written into it is.
    fn wait_pid(path: &Path) -> u32 {
        for _ in 0..60_000 {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    return pid;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("{} never held a pid", path.display());
    }

    /// The child was reaped: its pid is gone, within a bound (the reaper may need a moment).
    fn assert_reaped(pid: u32) {
        for _ in 0..200 {
            if alive(pid) == Some(false) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("pid {pid} outlived the stop");
    }

    /// What the reporter heard: per-stream events and the bytes they carried — the test's
    /// own copy, so a line split across chunks is still found — with a one-shot signal for
    /// "both streams have reported something".
    #[derive(Debug)]
    struct Heard {
        stats: Mutex<Stats>,
        both_seen: mpsc::Sender<()>,
    }

    #[derive(Debug, Clone, Default)]
    struct Stats {
        stdout_events: u64,
        stderr_events: u64,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        announced: bool,
    }

    impl Heard {
        fn shared() -> (Arc<Self>, mpsc::Receiver<()>) {
            let (tx, rx) = mpsc::channel();
            (
                Arc::new(Self {
                    stats: Mutex::new(Stats::default()),
                    both_seen: tx,
                }),
                rx,
            )
        }

        fn stats(&self) -> Stats {
            self.stats
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    impl Reporter for Heard {
        fn report(&self, event: Event) {
            let Event::Output { stream, bytes } = event else {
                return;
            };
            let first_both = {
                let mut s = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
                match stream {
                    Stream::Stdout => {
                        s.stdout_events += 1;
                        s.stdout.extend_from_slice(&bytes);
                    }
                    Stream::Stderr => {
                        s.stderr_events += 1;
                        s.stderr.extend_from_slice(&bytes);
                    }
                }
                let both = s.stdout_events > 0 && s.stderr_events > 0;
                let first = both && !s.announced;
                s.announced |= both;
                first
            };
            if first_both {
                let _ = self.both_seen.send(());
            }
        }
    }

    /// `core::` name so nothing in the fake's own output can collide with the child's
    /// `logs` argv dump.
    fn dump(bin: &Path, name: &str) -> Vec<String> {
        std::fs::read_to_string(bin.join(name))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// The follow read through the app-specific entry point: the requested workload's
    /// early lines arrive on both streams WHILE the child still runs and the call has not
    /// returned; the argv is the shared one — the requested workload's selector, the
    /// destination namespace, `-f`, the tail, the mandatory no-cache marker pair LAST, and
    /// no `--request-timeout` a follow could be cut short by; the child sees exactly the
    /// access's owned copy as `KUBECONFIG`. The Stop ends it (`Stopped`, not an error, not
    /// the child's exit), the child is reaped, and the owned copy dies with the access.
    #[test]
    fn a_requested_workload_streams_before_the_stop_and_the_copy_is_removed_after() {
        let (_dir, ctx, _target, bin, access) = opened(SCRIPT);
        fifo(&bin);
        let (heard, both_seen) = Heard::shared();
        let cancel = CancellationToken::new();
        let (tx, rx) = mpsc::channel();
        let heard_t = Arc::clone(&heard);
        let cancel_t = cancel.clone();
        // A clone shares the owned copy (B83): the clone runs the stream, the test keeps
        // the original — so the copy's lifetime is observable from here.
        let access_t = access.clone();
        let runner = std::thread::spawn(move || {
            let _ = tx.send(access_t.app_logs(
                "demo-prod",
                "acme",
                false,
                Some("web"),
                None,
                true,
                100,
                None,
                heard_t.as_ref(),
                &cancel_t,
            ));
        });
        // The event: both streams reported something.
        both_seen
            .recv_timeout(HANG_GUARD)
            .expect("no early line arrived from both streams");
        let pid = wait_pid(&bin.join("logs-pid"));
        // Mid-run, on all three counts: the child is alive, the call has not returned, and
        // the owned copy is alive under the child's `KUBECONFIG`.
        assert_eq!(
            alive(pid),
            Some(true),
            "the child was gone before its lines were relayed"
        );
        assert!(
            rx.try_recv().is_err(),
            "the read returned before the child was stopped"
        );
        let copy = access.kubeconfig_path().to_path_buf();
        assert!(copy.exists(), "the owned copy died mid-stream");
        assert_eq!(
            std::fs::read_to_string(bin.join("logs-kubeconfig")).unwrap(),
            copy.display().to_string(),
            "the child saw another kubeconfig than the access's own copy"
        );
        // The argv: the shared logs argv, the mandatory pair appended LAST, and no
        // request timeout a follow could be cut short by.
        let marker = ctx.marker_location().unwrap().path().display().to_string();
        assert_eq!(
            dump(&bin, "logs-argv"),
            [
                "logs",
                "-l",
                "app.kubernetes.io/name=web",
                "-n",
                "demo-prod-ns",
                "-f",
                "--tail=100",
                "--prefix=true",
                "--max-log-requests=10",
                "--cache-dir",
                marker.as_str(),
            ]
        );
        // The early lines themselves, per stream.
        let stats = heard.stats();
        assert!(
            stats.stdout.windows(15).any(|w| w == b"stdout-line-one"),
            "{stats:?}"
        );
        assert!(
            stats.stderr.windows(15).any(|w| w == b"stderr-line-one"),
            "{stats:?}"
        );
        // Stop: the read's outcome is the cancel's, with the relayed counts.
        cancel.cancel();
        let out = rx
            .recv_timeout(HANG_GUARD)
            .expect("the stop never returned")
            .expect("the follow run failed");
        match out {
            AppLogs::Ran {
                namespace,
                workloads,
                end,
            } => {
                assert_eq!(namespace, "demo-prod-ns");
                assert_eq!(workloads, ["web"]);
                match end {
                    LogsEnd::Stopped { counts } => {
                        assert!(counts.stdout_events >= 1 && counts.stderr_events >= 1);
                    }
                    other => panic!("a stop came back as the child's own end: {other:?}"),
                }
            }
            other => panic!("a valid follow was refused: {other:?}"),
        }
        runner.join().unwrap();
        assert_reaped(pid);
        // The owned copy dies with the access: this test's last holder is the original.
        drop(access);
        assert!(!copy.exists(), "the copy outlived its access");
    }

    /// A finite read ends with the child's OWN end: its nonzero exit is the typed value it
    /// is — never a refusal, never a stop — and both streams were relayed before the
    /// outcome. No fifo, no `-f`: the argv omits both, and the tail below zero omits
    /// `--tail` (the shared argv builder's rule).
    #[test]
    fn a_finite_read_reports_its_own_nonzero_exit_and_both_streams() {
        let (_dir, _ctx, _target, bin, access) = opened(FINITE_SCRIPT);
        let heard = Heard::shared().0;
        let out = access
            .app_logs(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                false,
                -1,
                None,
                heard.as_ref(),
                &CancellationToken::new(),
            )
            .expect("the finite run failed");
        match out {
            AppLogs::Ran {
                namespace,
                workloads,
                end,
            } => {
                assert_eq!(namespace, "demo-prod-ns");
                // No `--workload`: the single-workload bundle resolves to its one inner
                // name (the shared resolution's rule).
                assert_eq!(workloads, ["web"]);
                match end {
                    LogsEnd::Exited { exit, counts } => {
                        assert_eq!(exit, Some(7));
                        assert!(counts.stdout_events >= 1 && counts.stderr_events >= 1);
                        assert!(counts.stdout_bytes >= 16 && counts.stderr_bytes >= 16);
                    }
                    other => panic!("a finite child ended in a stop: {other:?}"),
                }
            }
            other => panic!("a valid finite read was refused: {other:?}"),
        }
        let stats = heard.stats();
        assert!(
            stats.stdout.windows(15).any(|w| w == b"stdout-line-one"),
            "{stats:?}"
        );
        assert!(
            stats.stderr.windows(15).any(|w| w == b"stderr-line-one"),
            "{stats:?}"
        );
        let argv = dump(&bin, "logs-argv");
        assert!(!argv.iter().any(|a| a == "-f"), "{argv:?}");
        assert!(!argv.iter().any(|a| a.starts_with("--tail")), "{argv:?}");
    }

    /// Startup refuses before any child: a name that answers NotFound, an unmanaged
    /// registration, one outside the requested AppProject visibility — all one
    /// [`crate::apps::NoLogsRead::Missing`], as the drill-in's `Missing` is — and an
    /// unknown `--workload`. No `logs` child is ever spawned (the fake only writes its
    /// argv dump when one is).
    #[test]
    fn a_missing_unmanaged_out_of_project_or_unknown_workload_launches_nothing() {
        let (_dir, _ctx, _target, bin, access) = opened(SCRIPT);
        let cases: [(&str, &str, Option<&str>, crate::apps::NoLogsRead); 4] = [
            ("absent", "acme", None, crate::apps::NoLogsRead::Missing),
            ("raw-app", "acme", None, crate::apps::NoLogsRead::Missing),
            ("demo-prod", "other", None, crate::apps::NoLogsRead::Missing),
            (
                "demo-prod",
                "acme",
                Some("api"),
                crate::apps::NoLogsRead::UnknownWorkload {
                    asked: "api".into(),
                    available: vec!["web".into()],
                },
            ),
        ];
        for (name, project, workload, want) in cases {
            let got = access
                .app_logs(
                    name,
                    project,
                    false,
                    workload,
                    None,
                    true,
                    -1,
                    None,
                    &NullReporter,
                    &CancellationToken::new(),
                )
                .expect("a refusal is never an error");
            match got {
                AppLogs::Refused { why } => assert_eq!(why, want, "{name} {project} {workload:?}"),
                other => panic!("{name}: expected a refusal, got {other:?}"),
            }
            assert!(
                !bin.join("logs-argv").exists(),
                "{name}: a logs child ran anyway"
            );
        }
    }

    /// An identity that fails the object-name checks launches nothing: an uppercase
    /// workload name cannot be a selector value, a destination namespace that cannot be a
    /// DNS label cannot be `-n` — the argv is never built past the check.
    #[test]
    fn an_invalid_identity_launches_nothing() {
        let (_dir, _ctx, _target, bin, access) = opened(SCRIPT);
        let got = access
            .app_logs(
                "unplaced",
                "acme",
                false,
                Some("Web"),
                None,
                true,
                -1,
                None,
                &NullReporter,
                &CancellationToken::new(),
            )
            .expect("a refusal is never an error");
        match got {
            AppLogs::Refused {
                why:
                    crate::apps::NoLogsRead::InvalidIdentity {
                        name: Some(name),
                        namespace: None,
                    },
            } => assert_eq!(name, "Web"),
            other => panic!("expected an invalid-workload refusal, got {other:?}"),
        }
        let got = access
            .app_logs(
                "badns",
                "acme",
                false,
                None,
                None,
                true,
                -1,
                None,
                &NullReporter,
                &CancellationToken::new(),
            )
            .expect("a refusal is never an error");
        match got {
            AppLogs::Refused {
                why:
                    crate::apps::NoLogsRead::InvalidIdentity {
                        name: None,
                        namespace: Some(namespace),
                    },
            } => assert_eq!(namespace, "Bad_Ns"),
            other => panic!("expected an invalid-namespace refusal, got {other:?}"),
        }
        assert!(!bin.join("logs-argv").exists(), "a logs child ran anyway");
    }

    /// A cancel that landed before the launch is the operation's typed `Err` — never a
    /// refusal, never a run — and launches nothing (B84's shape, at this read's door).
    #[test]
    fn a_cancel_before_the_launch_is_the_typed_error_and_launches_nothing() {
        let (_dir, _ctx, _target, bin, access) = opened(SCRIPT);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let got = access.app_logs(
            "demo-prod",
            "acme",
            false,
            None,
            None,
            true,
            -1,
            None,
            &NullReporter,
            &cancel,
        );
        assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
        assert!(
            !bin.join("logs-argv").exists(),
            "a cancelled read launched a logs child"
        );
    }
}
