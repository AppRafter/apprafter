// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The cluster API (D.3 overview §3.9; D.5 overview §3.1): one trait, `Kube`, whose one
//! implementation, [`KubectlKube`], runs `kubectl` (decision 2). D.5-b gives it the reads the
//! reports make, each with the CLI's own rule (B1): a `get` whose stderr says `NotFound` is
//! `Ok(None)`, a selector `list` is never empty on `not found`, and a `raw` failure is
//! kubectl's first line, whole (`top`'s words, B72). A failed `get` or `list` is the CLI's
//! own `CliError::Kubectl`, passed through (B2), so every line that quotes it stays byte for
//! byte; our own deadline is `unreachable`. `FakeKube` (tests, every OS) answers through
//! the same rules.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use cli_core::diagnose::{classify_kubectl, interpret_get_json_output, interpret_list_json_output};
use cli_core::kubectl_cache::prepare_marker;
use serde::Serialize;
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::process::{run_bounded, run_streaming};
use crate::report::Reporter;
use crate::runtime::MaterialisedKubeconfig;
use crate::tools::ToolId;

#[cfg(any(test, feature = "test-support"))]
mod fake;

#[cfg(any(test, feature = "test-support"))]
pub use fake::{FakeKube, FakeReply};

/// The port-forward child (WI-1069 round 2): the pinned argv, the loopback port probe and
/// the readiness rule, beside the spawn that watches them.
pub mod forward;

pub use forward::{
    forwarding_port, free_loopback_port, port_forward_args, DEFAULT_LOCAL_PORT, LOCAL_PORT_PROBES,
};

/// The identity-conditional Remove transport (WI-1095), beside [`KubeCreate`]: the ONE
/// conditional DELETE and the ONE conditional keep-data finalizer patch a confirmed
/// Remove may send for one reviewed registration Application — typed verdicts, the
/// server-side identity check, no retry, no general editor.
pub mod remove;

pub use remove::{KubeDeleted, KubeFinalizersPatched};

/// The Restart transport (WI-1105), beside [`KubeRemove`]: the ONE server-side apply
/// roll and the ONE record apply a confirmed restart may send for one reviewed
/// workload — the CLI's own measured SSA wire under the one dedicated field manager,
/// typed verdicts, no retry, no general editor, no generic manifest submitter.
pub mod restart;

pub use restart::{KubeRestart, KubeRestartRecorded, KubeRestartRolled};

/// The Rollback read transport (WI-1112), beside [`Kube`]'s plain reads — and
/// deliberately NOT a wider `get`: the ONE read-only GET the rollback pin
/// needs that a plain get cannot serve — ONE named workload's AppRafter CR
/// WITH its actual `metadata.managedFields` (`--show-managed-fields`, which
/// plain kubectl output silently strips) — the B1 404 rule, a pinned
/// resource, no caller-supplied kind, and no write anywhere on the path.
pub mod rollback;

pub use rollback::{
    workload_cr_managed_fields_args, KubePinApplied, KubePinReleased, KubeRevisionPatched,
    KubeRollback, KubeRollbackWrite, KubeUnpinWrite,
};

/// The MigrationPlan approval transport (WI-1185), beside [`Kube`]'s plain
/// reads: the ONE guarded status-subresource patch a confirmed approve
/// execute may send — only `status.phase`, bound to the reviewed identity
/// with the apiserver's own uid/resourceVersion preconditions, typed
/// verdicts, no retry, no general editor, no status writer.
pub mod migration;

pub use migration::{
    KubeApprovalPatched, KubeMigrationWrite, KubeRejectionPatched, MIGRATION_PLAN_RESOURCE,
};

/// Narrow Data-slice write and controller-cert read seam (D.8).
pub mod data;

pub use data::{KubeDataApplied, KubeDataDeleteOutcome, KubeDataWrite};

/// Narrow Networking-slice PlatformStack read/patch and SSA write seam (D.9).
pub mod networking;

pub use networking::{platformstack_managed_fields_args, KubeNetworkingRead, KubeNetworkingWrite};

/// Narrow Backup/Export/Restore helper-pod, stream, and merge-patch seam (D.11).
pub mod backup;

pub use backup::{KubeBackup, RESTORE_FIELD_MANAGER};

/// How long past the request timeout kubectl may take to start, fail and exit.
const KUBECTL_GRACE: Duration = Duration::from_secs(2);
/// kubectl can print a whole HTML page through a misbehaving proxy; a detail is one short line.
const DETAIL_MAX_CHARS: usize = 300;

#[cfg(test)]
mod reads_tests;

/// Why a cluster API request failed, as the CLI classifies `kubectl`'s errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum KubeErrorKind {
    Unreachable,
    /// The credential itself refused (a 401): the cached kubeconfig no longer opens the
    /// cluster (B70). A 403 stays `Forbidden`.
    Unauthorized,
    Forbidden,
    KindNotServed,
    ObjectNotFound,
    Other,
}

/// One to one; a timeout is mapped to `Unreachable` by [`KubectlKube`].
impl From<cli_core::diagnose::KubectlFailure> for KubeErrorKind {
    fn from(f: cli_core::diagnose::KubectlFailure) -> Self {
        use cli_core::diagnose::KubectlFailure as F;
        match f {
            F::Unreachable => Self::Unreachable,
            F::Unauthorized => Self::Unauthorized,
            F::Forbidden => Self::Forbidden,
            F::KindNotServed => Self::KindNotServed,
            F::ObjectNotFound => Self::ObjectNotFound,
            F::Other => Self::Other,
        }
    }
}

impl KubeErrorKind {
    /// The snake_case name the desktop's error fields carry.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::KindNotServed => "kind_not_served",
            Self::ObjectNotFound => "object_not_found",
            Self::Other => "other",
        }
    }
}

/// The apiserver's version, and how long asking took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct KubeVersion {
    pub git_version: String,
    pub elapsed_ms: u64,
}

/// Which namespaces a read covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KubeScope<'a> {
    /// No `-n` and no `-A`: cluster-scoped kinds, or the kubeconfig's namespace (today's
    /// `get`).
    Default,
    /// `-n <namespace>`.
    Namespace(&'a str),
    /// `-A`.
    AllNamespaces,
}

impl KubeScope<'_> {
    fn push_args(self, argv: &mut Vec<String>) {
        match self {
            KubeScope::Default => {}
            KubeScope::Namespace(namespace) => {
                argv.push("-n".to_string());
                argv.push(namespace.to_string());
            }
            KubeScope::AllNamespaces => argv.push("-A".to_string()),
        }
    }
}

/// One `get`: `get <resource> [<name>] [-n <ns> | -A] -o json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KubeGet<'a> {
    pub resource: &'a str,
    pub name: Option<&'a str>,
    pub scope: KubeScope<'a>,
}

impl KubeGet<'_> {
    /// Its argv after the client's flags — the CLI's own: `k8s_helpers`' getters build theirs
    /// here (one rule for both clients).
    pub fn args(&self) -> Vec<String> {
        let mut argv = vec!["get".to_string(), self.resource.to_string()];
        if let Some(name) = self.name {
            argv.push(name.to_string());
        }
        self.scope.push_args(&mut argv);
        argv.extend(["-o".to_string(), "json".to_string()]);
        argv
    }
}

/// One selector list: `get <resource> -l <selector> [-n <ns> | -A] -o json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KubeList<'a> {
    pub resource: &'a str,
    pub selector: &'a str,
    pub scope: KubeScope<'a>,
}

impl KubeList<'_> {
    /// Its argv after the client's flags — the CLI's own. An empty selector stays an argument
    /// of its own (`-l ""`), as the roll-up lists today.
    pub fn args(&self) -> Vec<String> {
        let mut argv = vec![
            "get".to_string(),
            self.resource.to_string(),
            "-l".to_string(),
            self.selector.to_string(),
        ];
        self.scope.push_args(&mut argv);
        argv.extend(["-o".to_string(), "json".to_string()]);
        argv
    }
}

/// `get --raw <path>`: a raw read's argv after the client's flags.
pub fn raw_args(path: &str) -> Vec<String> {
    vec!["get".to_string(), "--raw".to_string(), path.to_string()]
}

/// What one create-only write answered (WI-1078). The one question a write may answer
/// is whether the apiserver committed — and only the server's own verdict decides:
/// `Created` is its acceptance (kubectl's exit 0), `AlreadyExists` and `Refused` are
/// refusals it returned BEFORE any commit (a 409, a 401, a 403 — the create was
/// rejected, nothing was written). Everything else — a nonzero end with empty or
/// unrecognised stderr, a reset or EOF after the request was dispatched, a timeout, a
/// signal, a 5xx — is [`KubeCreated::Unknown`]: a commit may already have happened, so
/// neither "created" nor "not created" may be claimed and nothing may retry. No raw
/// child stderr, response body or manifest value ever rides on any arm — the refusals
/// carry the classified kind alone. `Err` (never a variant here) covers only what
/// PROVABLY happened before dispatch: a cancel that already landed, a missing kubectl,
/// a refused marker or manifest tempfile, a spawn that failed before exec (ENOENT).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum KubeCreated {
    /// kubectl exited 0: the apiserver accepted this exact object.
    Created,
    /// The apiserver's definitive 409 — an object of this name already existed, the
    /// create was rejected pre-commit: nothing was created and nothing was replaced.
    AlreadyExists,
    /// The apiserver refused the request BEFORE any commit (a 401 or a 403): the
    /// classified kind alone — no server text, no manifest value, no stderr.
    Refused { kind: KubeErrorKind },
    /// No definitive server verdict: the child ended or was stopped after (or before a
    /// provable) dispatch with anything else — an unrecognised stderr, a dead
    /// connection, a 5xx, our deadline, the cancel. Whether the object was created is
    /// NOT known. Truthfully ambiguous, never retried.
    Unknown,
}

/// The cluster API's one create-only write (WI-1078), beside [`Kube`]'s reads: the
/// confirmed-execution seam, implemented by [`KubectlKube`] (the pinned child) and
/// [`FakeKube`] (tests). One call creates one object — no patch, no apply, no replace,
/// no retry: a name that is already taken is the apiserver's own 409, reported, never
/// overwritten.
pub trait KubeCreate: Kube {
    /// Create `manifest` EXACTLY ONCE through this seam's pinned client:
    /// `create --save-config -f <owner-only tempfile>` — the manifest travels by file
    /// path to the child (never on the argv, never through IPC), the object is created
    /// with the same last-applied annotation `kubectl apply` would stamp, and a second
    /// object by that name is [`KubeCreated::AlreadyExists`], not an overwrite.
    /// `Ok` is the apiserver's verdict or the honest [`KubeCreated::Unknown`]; `Err` is
    /// typed only for what PROVABLY happened before dispatch — a cancel, a missing
    /// kubectl, a refused marker or tempfile, a spawn ENOENT — so `Err` never means
    /// "the write may have landed".
    fn create(&self, manifest: &Value, cancel: &CancellationToken) -> CoreResult<KubeCreated>;
}

/// The cluster API, as the core uses it.
pub trait Kube: Send + Sync {
    /// `GET /version` within the context's request timeout.
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion>;
    /// [`KubeGet::args`]. `Ok(None)` when kubectl's stderr says `NotFound` / `not found`:
    /// each caller decides whether absence is an error (B1).
    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>>;
    /// [`KubeList::args`] → `.items[]` (a payload without `items` is empty). A `not found` is
    /// an error here — the kind is not served — never an empty list (B1).
    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>>;
    /// [`raw_args`]. `Ok(Err(reason))` when kubectl failed, in `top`'s words (B72): its first
    /// non-empty stderr line, whole; "kubectl failed without a message"; `<path>: response
    /// was not JSON: …`; "could not run kubectl: …". `Err` only for a cancel, our own
    /// deadline (`unreachable`) or a missing kubectl.
    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>>;
    /// The Restart write transport behind this seam (WI-1105), when the seam's
    /// implementation carries one: `KubectlKube` answers `Some(self)`, every reads-only
    /// seam keeps the default `None`. The confirmed restart execute doors itself through
    /// this hook — the door lives beside its prepare (`crate::apps::restart::execute`),
    /// outside the access's own module, where the concrete kubectl field is not in scope
    /// and the one read accessor every access already exposes is the only way in; one
    /// hook here keeps `cluster.rs` untouched and the writes behind the ONE narrow
    /// [`KubeRestart`] seam rather than a generic submitter.
    fn restart_transport(&self) -> Option<&dyn KubeRestart> {
        None
    }

    /// The rollback prepare's read transport behind this seam (WI-1112), when the
    /// implementation carries one: `KubectlKube` answers `Some(self)`, every
    /// reads-only seam keeps the default `None`. The only read this hook opens is
    /// [`KubeRollback`]'s one managed-fields GET — the pin's ownership answer the
    /// plain `get` cannot serve (kubectl strips `metadata.managedFields` without
    /// `--show-managed-fields`). One hook here keeps `cluster.rs` untouched and
    /// the pin read behind the ONE narrow [`KubeRollback`] seam rather than a
    /// widened `get`.
    fn rollback_reads(&self) -> Option<&dyn KubeRollback> {
        None
    }

    /// The confirmed rollback's write transport behind this seam (WI-1114),
    /// when the implementation carries one: `KubectlKube` answers
    /// `Some(self)`, every reads-only seam keeps the default `None`. The only
    /// writes this hook opens are [`KubeRollbackWrite`]'s two — the ONE
    /// conditional `targetRevision` patch and the ONE pin server-side apply
    /// a confirmed execute may send, each bound to the identity the execute
    /// just re-verified. One hook here keeps `cluster.rs` untouched and the
    /// writes behind the ONE narrow [`KubeRollbackWrite`] seam rather than a
    /// general editor.
    fn rollback_writes(&self) -> Option<&dyn KubeRollbackWrite> {
        None
    }

    /// The confirmed unpin's write transport behind this seam (WI-1121),
    /// when the implementation carries one: `KubectlKube` answers
    /// `Some(self)`, every reads-only seam keeps the default `None`. The
    /// only write this hook opens is [`KubeUnpinWrite`]'s ONE — the release
    /// server-side apply a confirmed unpin execute may send, bound to the
    /// identity the execute just re-verified. One hook here keeps
    /// `cluster.rs` untouched and the write behind the ONE narrow
    /// [`KubeUnpinWrite`] seam rather than a general editor.
    fn unpin_writes(&self) -> Option<&dyn KubeUnpinWrite> {
        None
    }

    /// The MigrationPlan approval's write transport behind this seam
    /// (WI-1185), when the implementation carries one: `KubectlKube` answers
    /// `Some(self)`, every reads-only seam keeps the default `None`. The
    /// only write this hook opens is [`KubeMigrationWrite`]'s ONE — the
    /// guarded status-subresource patch a confirmed migration-approval
    /// execute may send, bound to the identity the execute just
    /// re-verified. One hook here keeps `cluster.rs` untouched and the
    /// write behind the ONE narrow [`KubeMigrationWrite`] seam rather than
    /// a status writer.
    fn migration_writes(&self) -> Option<&dyn KubeMigrationWrite> {
        None
    }

    fn data_writes(&self) -> Option<&dyn KubeDataWrite> {
        None
    }

    fn networking_reads(&self) -> Option<&dyn KubeNetworkingRead> {
        None
    }

    fn networking_writes(&self) -> Option<&dyn KubeNetworkingWrite> {
        None
    }

    fn backup_transport(&self) -> Option<&dyn KubeBackup> {
        None
    }
}

/// [`Kube`] over `kubectl` (spec §3.1: the one implementation). Every call is a managed
/// cluster contact: the resolved command is configured completely (client flags, the call's
/// own argv, the materialised kubeconfig named by `--kubeconfig` and `KUBECONFIG` — never
/// the ambient one — the context's request timeout and stdin), and the shared no-cache
/// marker's decoration is then the LAST argv mutation (ADR 0072): it validates the
/// complete argv and appends exactly one explicit, nonempty `--cache-dir <marker path>`
/// pair, which naturally trails Core's argv. The run uses the resolver's `PATH`, bounded
/// by that timeout plus a grace. A refused marker location, preparation or decoration is
/// a contextual error before spawn: there is no fallback command. The caller keeps the
/// [`MaterialisedKubeconfig`] alive while it uses this value (`ClusterAccess` does).
#[derive(Debug, Clone)]
pub struct KubectlKube {
    ctx: Context,
    kubeconfig: PathBuf,
}

/// What a finished kubectl run left, as the reads read it (`FakeKube` makes the same).
#[derive(Debug)]
struct Finished {
    success: bool,
    exit: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

impl KubectlKube {
    /// Refuses (tool_not_found / tool_unsupported) when `kubectl` does not resolve.
    pub fn new(ctx: &Context, kubeconfig: &MaterialisedKubeconfig) -> CoreResult<Self> {
        ctx.tools().resolve(ToolId::Kubectl)?;
        Ok(Self {
            ctx: ctx.clone(),
            kubeconfig: kubeconfig.path().to_path_buf(),
        })
    }

    /// `--kubeconfig <file> --request-timeout=<n>s` — in front of every call's own argv
    /// (B1). The cache pair is not a client argument (ADR 0072): the mandatory marker
    /// decoration appends `--cache-dir <marker path>` as the LAST argv mutation, after the
    /// fully configured command has been validated.
    fn client_args(&self) -> Vec<OsString> {
        let secs = self.ctx.request_timeout().as_secs().max(1);
        vec![
            OsString::from("--kubeconfig"),
            self.kubeconfig.clone().into_os_string(),
            OsString::from(format!("--request-timeout={secs}s")),
        ]
    }

    /// A refused marker snapshot, preparation or decoration as this read's own contextual
    /// error: it fired before any child, so nothing ran and nothing is classified as
    /// kubectl's own failure (ADR 0072 — no fallback command).
    fn marker_error(detail: String) -> CoreError {
        CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail,
        }
    }

    /// One kubectl run under our own deadline (the request timeout plus a grace): `Err` for a
    /// cancel, the deadline (`unreachable`) or a missing kubectl (the resolver's typed
    /// `tool_not_found`); `Ok(Err)` for any other failure to start it, which each read words
    /// its own way.
    fn run(
        &self,
        args: &[String],
        cancel: &CancellationToken,
    ) -> CoreResult<Result<Finished, io::Error>> {
        cancel.check()?;
        let mut cmd = self.configured_command(args)?;
        self.no_cache_marker(&mut cmd)?;
        child_umask(&mut cmd);
        let deadline = self.ctx.request_timeout() + KUBECTL_GRACE;
        let out = match run_bounded(cmd, deadline, cancel) {
            Ok(out) => out,
            // Spawn ENOENT is tool_not_found for every tool (spec §3.1): ask the resolver
            // again so the error is the typed one it gives. A kubectl still there that did
            // not start (its interpreter gone, say) failed to run, as any other spawn
            // failure: each read words that its own way (`raw`: B72's "could not run").
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Kubectl)?;
                }
                return Ok(Err(e));
            }
        };
        // `run_bounded` returns a cancelled child as killed, not as an error: this is the check
        // that turns it into `Cancelled`.
        cancel.check()?;
        if out.timed_out {
            return Err(no_answer(deadline));
        }
        Ok(Ok(Finished {
            success: out.status.is_some_and(|s| s.success()),
            exit: out.status.and_then(|s| s.code()),
            stdout: out.stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }))
    }

    /// The SAME Tools-resolved command `run` configures completely FIRST — the client's flags,
    /// this call's own argv, `KUBECONFIG` (never the ambient kubeconfig), stdin — with the
    /// resolver's environment and every field preserved; the no-cache marker and the child
    /// umask are then added, before spawn.
    fn configured_command(&self, args: &[String]) -> CoreResult<Command> {
        let mut cmd = self.ctx.tools().command(ToolId::Kubectl)?;
        cmd.args(self.client_args())
            .args(args)
            .env("KUBECONFIG", &self.kubeconfig)
            .stdin(Stdio::null());
        Ok(cmd)
    }

    /// ADR 0072's mandatory no-cache marker, judged and stamped on the COMPLETELY configured
    /// command: the context's immutable snapshot, the shared preparation, then the decoration
    /// as the LAST argv mutation — it validates the complete argv, refusing a duplicate
    /// `--cache-dir` in either spelling or a standalone `--` that the call's own fields may
    /// have introduced, and appends exactly one explicit, nonempty, absolute `--cache-dir
    /// <marker path>` pair, which naturally trails Core's argv. A refused location, a failed
    /// preparation or decoration is a contextual error BEFORE spawn: there is no fallback
    /// command, and nothing is classified as kubectl's own failure.
    fn no_cache_marker(&self, cmd: &mut Command) -> CoreResult<()> {
        let marker = self
            .ctx
            .marker_location()
            .map_err(|e| Self::marker_error(format!("kubectl no-cache marker location: {e}")))?;
        let prepared = prepare_marker(marker)
            .map_err(|e| Self::marker_error(format!("prepare kubectl (no-cache marker): {e}")))?;
        prepared
            .decorate(cmd)
            .map_err(|e| Self::marker_error(format!("decorate kubectl (no-cache marker): {e}")))?;
        Ok(())
    }

    /// One kubectl run whose output is STREAMED as it arrives (WI-1064 round 2): the SAME
    /// completely configured command as [`KubectlKube::run`] — the Tools-resolved kubectl,
    /// `--kubeconfig <the materialised copy>` (never the ambient one), this call's own argv,
    /// `KUBECONFIG`, stdin, the mandatory no-cache marker as the LAST argv mutation (ADR
    /// 0072), the child-only umask — with the two differences a log follow demands: NO
    /// `--request-timeout` (the CLI's own logs passes none: a follow is one long request,
    /// and the caller's cancel alone ends it), and [`run_streaming`] instead of
    /// `run_bounded` — no deadline, every chunk forwarded to `reporter` as it arrives,
    /// both pipes reported before the outcome is returned.
    ///
    /// The outcome's three ends stay distinct: `Ok` with `cancelled` set is the cancel's end
    /// (the tree killed, the child reaped); `Ok` with an exit is the child's OWN end, its
    /// nonzero code carried as the value it is; `Err` is typed — a cancel that landed before
    /// the spawn is `Cancelled`, a missing kubectl the resolver's `tool_not_found`, a refused
    /// marker the contextual error above, and any other failure to start or watch the child
    /// an I/O error.
    pub fn stream(
        &self,
        args: &[String],
        reporter: &dyn Reporter,
        cancel: &CancellationToken,
    ) -> CoreResult<StreamedRun> {
        cancel.check()?;
        // The client's flags MINUS the request timeout (see above): the materialised copy by
        // `--kubeconfig`, and the same argv, `KUBECONFIG` and stdin as `run`.
        let mut cmd = self.ctx.tools().command(ToolId::Kubectl)?;
        cmd.arg(OsString::from("--kubeconfig"))
            .arg(self.kubeconfig.clone().into_os_string())
            .args(args)
            .env("KUBECONFIG", &self.kubeconfig)
            .stdin(Stdio::null());
        self.no_cache_marker(&mut cmd)?;
        child_umask(&mut cmd);
        let out = match run_streaming(cmd, reporter, cancel) {
            Ok(out) => out,
            // Spawn ENOENT is tool_not_found for every tool (spec §3.1): ask the resolver
            // again so the error is the typed one it gives — as `run` does. Any other
            // failure to start the child (or to watch it, `try_wait`'s rare I/O error) is
            // this read's own I/O error: nothing streamed, nothing classified as kubectl's
            // own failure.
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Kubectl)?;
                }
                return Err(io_error(e));
            }
        };
        Ok(StreamedRun {
            exit: out.status.and_then(|s| s.code()),
            cancelled: out.cancelled,
            stdout_events: out.stdout_events,
            stderr_events: out.stderr_events,
            stdout_bytes: out.stdout_bytes,
            stderr_bytes: out.stderr_bytes,
        })
    }
}

/// What a streamed kubectl run left (WI-1064 round 2), as the caller's outcome: the child's
/// own exit code (`None` when a signal ended it — and again, with `cancelled`, when the
/// cancel killed the tree), and what the reporter relayed per stream before the value was
/// returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StreamedRun {
    /// The child's exit code; `None` when a signal ended it, and `None` with `cancelled`
    /// when the cancel did.
    pub exit: Option<i32>,
    /// Killed because the cancel tripped, not the child's own end.
    pub cancelled: bool,
    /// The relay's counts, per stream: the evidence everything the pipes delivered was
    /// reported before this value was returned.
    pub stdout_events: u64,
    pub stderr_events: u64,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}

/// The kubectl CHILD runs with umask 077 (WI-846's child-only correction): a `pre_exec`
/// closure registered after the command is fully built and before the runner (which adds its
/// own `setsid` hook; both run in the child at exec, in registration order). It restricts the
/// child's umask-respecting DEFAULT creation to owner-private results, and nothing more — no
/// guarantee for arbitrary writes or for creations that hardcode their own modes (kubectl's
/// native chmod 0660 cache files), and no claim about any persistent cache. The parent's
/// umask is never read or changed; the seeded archive history of this correction is retained
/// externally, unchanged.
#[cfg(unix)]
pub(crate) fn child_umask(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `umask(2)` is async-signal-safe and cannot fail; the closure touches nothing
    // else of this process — no allocation, no locks, no environment.
    unsafe {
        cmd.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
}

/// Not Unix: nothing to restrict — the tree's lifetime is the Job Object's there.
#[cfg(not(unix))]
pub(crate) fn child_umask(_cmd: &mut Command) {}

impl Kube for KubectlKube {
    /// The overrides of the transport hooks: the shipping seam carries the
    /// restart writes (WI-1105), the rollback pin read (WI-1112), the
    /// confirmed rollback writes (WI-1114) and the confirmed unpin write
    /// (WI-1121), so every access opened over it answers `Some(self)` for
    /// all four. A reads-only [`Kube`] keeps the traits' default `None`.
    fn restart_transport(&self) -> Option<&dyn KubeRestart> {
        Some(self)
    }

    fn rollback_reads(&self) -> Option<&dyn KubeRollback> {
        Some(self)
    }

    fn rollback_writes(&self) -> Option<&dyn KubeRollbackWrite> {
        Some(self)
    }

    fn unpin_writes(&self) -> Option<&dyn KubeUnpinWrite> {
        Some(self)
    }

    fn migration_writes(&self) -> Option<&dyn KubeMigrationWrite> {
        Some(self)
    }

    fn data_writes(&self) -> Option<&dyn KubeDataWrite> {
        Some(self)
    }

    fn networking_reads(&self) -> Option<&dyn KubeNetworkingRead> {
        Some(self)
    }

    fn networking_writes(&self) -> Option<&dyn KubeNetworkingWrite> {
        Some(self)
    }

    fn backup_transport(&self) -> Option<&dyn KubeBackup> {
        Some(self)
    }

    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        let started = Instant::now();
        let out = self.run(&raw_args("/version"), cancel)?.map_err(io_error)?;
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        version_of(&out, elapsed_ms)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        let out = self.run(&q.args(), cancel)?.map_err(io_error)?;
        get_of(q.resource, &out)
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        let out = self.run(&q.args(), cancel)?.map_err(io_error)?;
        list_of(q.resource, q.selector, &out)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        Ok(match self.run(&raw_args(path), cancel)? {
            Ok(out) => raw_of(path, &out),
            Err(e) => Err(format!("could not run kubectl: {e}")),
        })
    }
}

/// The create-only write over the pinned client (WI-1078). The same complete
/// configuration every read gets — the Tools-resolved kubectl, `--kubeconfig <the
/// materialised copy>` (never the ambient one), `KUBECONFIG`, stdin null, the mandatory
/// no-cache marker as the LAST argv mutation (ADR 0072), the child-only umask — bounded
/// by the request timeout plus a grace. What sets a write apart is the truth about the
/// END: only the apiserver's own verdict decides ([`create_of`] — exit 0, a 409, a 401,
/// a 403), and every other end is [`KubeCreated::Unknown`] — a nonzero exit does not
/// prove no write, because the connection may have died after a commit. Nothing here
/// ever retries. Every `Err` fires at a point that PROVES no dispatch (the entry
/// cancel, the marker or tempfile refusal, tool resolution, a spawn ENOENT).
impl KubeCreate for KubectlKube {
    fn create(&self, manifest: &Value, cancel: &CancellationToken) -> CoreResult<KubeCreated> {
        // A cancel that already landed is the typed error before anything is built,
        // written or spawned: no request was dispatched (B84's shape at the write's
        // door).
        cancel.check()?;
        // The manifest's bytes first: the exact object the executor rendered,
        // pretty-serialised as the CLI's apply tempfile body is.
        let body = serde_json::to_vec_pretty(manifest).map_err(|e| CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: format!("serialise the application manifest: {e}"),
        })?;
        // Owner-only from its first byte (WI-473), removed when dropped: the manifest is
        // handed to the pinned child by file path — private transfer, never on the
        // argv, never through IPC.
        let file = cli_core::owner_only::write_temp_file("apprafter-app-", ".json", &body)
            .map_err(io_error)?;
        let mut cmd = match self.configured_command(&create_args(file.path())) {
            Ok(cmd) => cmd,
            Err(e) => {
                drop(file);
                return Err(e);
            }
        };
        if let Err(e) = self.no_cache_marker(&mut cmd) {
            drop(file);
            return Err(e);
        }
        child_umask(&mut cmd);
        let deadline = self.ctx.request_timeout() + KUBECTL_GRACE;
        let out = match run_bounded(cmd, deadline, cancel) {
            Ok(out) => out,
            // Only ENOENT proves the exec itself failed — no child ever ran, no request
            // was dispatched (spawn ENOENT is tool_not_found for every tool, spec §3.1:
            // ask the resolver again so the error is the typed one it gives). ANY other
            // I/O error may have surfaced while the child ran (a watch error after
            // dispatch among them): conservatively ambiguous — `Unknown`, never a
            // claimed non-write.
            Err(e) => {
                drop(file);
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Kubectl)?;
                    return Err(io_error(e));
                }
                return Ok(KubeCreated::Unknown);
            }
        };
        drop(file);
        // No status at all is a child killed mid-flight — the deadline's tree kill or
        // the cancel's. The child RAN, so the request may have been delivered:
        // `Unknown`, never a bare `Cancelled` (that would claim no write happened) and
        // never a retry.
        if out.status.is_none() {
            return Ok(KubeCreated::Unknown);
        }
        Ok(create_of(&Finished {
            success: out.status.is_some_and(|s| s.success()),
            exit: out.status.and_then(|s| s.code()),
            stdout: out.stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }))
    }
}

/// Our own deadline passed with no answer: `unreachable` (spec §3.1), in doctor's words.
fn no_answer(deadline: Duration) -> CoreError {
    CoreError::Kube {
        kind: KubeErrorKind::Unreachable,
        detail: format!("no answer within {} s", deadline.as_secs()),
    }
}

/// `/version`'s answer, or why there is none.
fn version_of(out: &Finished, elapsed_ms: u64) -> CoreResult<KubeVersion> {
    if out.success {
        let stdout = String::from_utf8_lossy(&out.stdout);
        return git_version(&stdout)
            .map(|git_version| KubeVersion {
                git_version,
                elapsed_ms,
            })
            .ok_or_else(|| CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: format!(
                    "unexpected answer to /version: {}",
                    first_line(&stdout).unwrap_or_default()
                ),
            });
    }
    // D.3a's `From<KubectlFailure> for KubeErrorKind`; our own deadline never reaches here.
    Err(CoreError::Kube {
        kind: classify_kubectl(&out.stderr).into(),
        detail: kubectl_detail(&out.stderr, out.exit),
    })
}

/// B1: the CLI's 404 rule, one copy for both clients (`cli_core::diagnose`).
fn get_of(resource: &str, out: &Finished) -> CoreResult<Option<Value>> {
    interpret_get_json_output(resource, out.success, out.exit, &out.stdout, &out.stderr)
        .map_err(CoreError::from)
}

/// B1: the CLI's selector rule, one copy for both clients.
fn list_of(resource: &str, selector: &str, out: &Finished) -> CoreResult<Vec<Value>> {
    interpret_list_json_output(
        resource,
        selector,
        out.success,
        out.exit,
        &out.stdout,
        &out.stderr,
    )
    .map_err(CoreError::from)
}

/// B72: `top`'s words for a raw read, byte for byte — no 300-character cut here.
fn raw_of(path: &str, out: &Finished) -> Result<Value, String> {
    if !out.success {
        return Err(raw_reason(&out.stderr));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("{path}: response was not JSON: {e}"))
}

/// A create-only write's argv after the client's flags (WI-1078):
/// `create --save-config -f <file>`. `create` can never patch or replace — a taken name
/// is the apiserver's own 409, reported, never overwritten — and `--save-config` stamps
/// the same last-applied annotation a `kubectl apply` first-create would have, so the
/// CLI's historical apply and any later apply diff this object as first-create parity
/// demands. The namespace rides in the manifest's own `metadata.namespace` (the CLI's
/// apply passes none either); the no-cache pair is appended later, LAST, by the marker
/// decoration.
fn create_args(file: &std::path::Path) -> Vec<String> {
    vec![
        "create".to_string(),
        "--save-config".to_string(),
        "-f".to_string(),
        file.display().to_string(),
    ]
}

/// What a finished create-only run answered (WI-1078), one classification for both
/// implementations. The rule is the server's verdict, not kubectl's exit code: exit 0
/// is the acceptance; an `(AlreadyExists)` stderr is the definitive 409 (the CLI's own
/// detection string, `backup.rs`'s `is_already_exists`); a 401 or 403 is the definitive
/// pre-commit refusal. EVERY OTHER nonzero end — an unrecognised stderr, an empty one,
/// a reset or EOF after the request was dispatched, a 5xx, a signal — is
/// [`KubeCreated::Unknown`]: kubectl exiting nonzero does NOT prove no write, because
/// the connection may have died after the apiserver committed. No raw stderr text ever
/// leaves this function.
fn create_of(out: &Finished) -> KubeCreated {
    use cli_core::diagnose::KubectlFailure as F;
    if out.success {
        return KubeCreated::Created;
    }
    if out.stderr.contains("(AlreadyExists)") {
        return KubeCreated::AlreadyExists;
    }
    match classify_kubectl(&out.stderr) {
        F::Unauthorized => KubeCreated::Refused {
            kind: KubeErrorKind::Unauthorized,
        },
        F::Forbidden => KubeCreated::Refused {
            kind: KubeErrorKind::Forbidden,
        },
        // Anything else is not a verdict: a commit may already have happened.
        _ => KubeCreated::Unknown,
    }
}

/// The first non-empty line of kubectl's stderr, whole — the sentence that names the
/// problem; the rest is usage text.
fn raw_reason(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("kubectl failed without a message")
        .to_string()
}

/// How a failed read was classified, whichever shape it came in (B2, B70): our own
/// [`CoreError::Kube`], or kubectl's own `CliError::Kubectl`, classified from its stderr — a
/// 401 (`Unauthorized`) and a 403 (`Forbidden`) apart. `None` for anything else.
pub fn kube_error_kind(e: &CoreError) -> Option<KubeErrorKind> {
    match e {
        CoreError::Kube { kind, .. } => Some(*kind),
        CoreError::Cli(cli_core::CliError::Kubectl { stderr, .. }) => {
            Some(classify_kubectl(stderr).into())
        }
        _ => None,
    }
}

/// kubectl's own line for a failure (B71): its first non-empty stderr line, at most
/// [`DETAIL_MAX_CHARS`] characters, else how it ended — what the desktop quotes, never the
/// whole stderr.
pub fn kubectl_detail(stderr: &str, exit: Option<i32>) -> String {
    first_line(stderr).unwrap_or_else(|| match exit {
        Some(code) => format!("kubectl exited {code} without a message"),
        None => "kubectl was stopped by a signal".to_string(),
    })
}

fn git_version(stdout: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).ok()?;
    v.get("gitVersion")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The first non-empty line, trimmed and cut to [`DETAIL_MAX_CHARS`] characters.
fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().take(DETAIL_MAX_CHARS).collect())
}

fn io_error(e: io::Error) -> CoreError {
    CoreError::from(cli_core::CliError::Io(e))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::context::PathSource;
    use crate::runtime::materialise_kubeconfig;
    use crate::target_ref::TargetRef;
    use cli_core::target::{Target, TargetConfig, TargetCredentials};
    use cli_state::{HetznerCloudState, State, StatePaths};

    pub(crate) struct Setup {
        _dir: tempfile::TempDir,
        pub(crate) bin: PathBuf,
        pub(crate) ctx: Context,
        pub(crate) target: TargetRef,
    }

    impl Setup {
        /// The context's snapshotted marker path: `<config root>/run/kubectl-no-cache`.
        #[cfg(unix)]
        fn marker(&self) -> PathBuf {
            self._dir
                .path()
                .join("config")
                .join("run")
                .join("kubectl-no-cache")
        }
    }

    /// Target `prod` caching a plaintext kubeconfig (no key needed), and a context whose only
    /// tool directory is `bin`.
    pub(crate) fn setup(timeout: Duration) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let ctx = Context::for_desktop(dir.path().join("config"), "http://127.0.0.1:1")
            .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
            .with_request_timeout(timeout);
        let t = Target {
            name: "prod".into(),
            config: TargetConfig {
                provider: "hetzner-cloud".into(),
                ..Default::default()
            },
            credentials: TargetCredentials::default(),
        };
        cli_core::save_target(&ctx.store(), &t).unwrap();
        let hetzner: HetznerCloudState = serde_json::from_value(serde_json::json!({
            "server_id": 7, "server_name": "n", "kubeconfig_yaml": "apiVersion: v1\nkind: Config\n"
        }))
        .unwrap();
        State {
            hetzner_cloud: Some(hetzner),
            ..Default::default()
        }
        .save(&StatePaths::for_active_target(&ctx.store(), "prod"))
        .unwrap();
        let target = TargetRef::named(&ctx, "prod").unwrap();
        Setup {
            _dir: dir,
            bin,
            ctx,
            target,
        }
    }

    /// A `/bin/sh` kubectl in `dir`. The `__probe` prologue and retry loop drain the ETXTBSY
    /// window (as `platform-cli`'s `backup.rs` `stub_kubectl` does): a sibling test thread that
    /// forks while the file is open for writing makes `execve` refuse until that child execs.
    /// Only shell builtins: the child's PATH is `dir` alone (GOTCHA-104).
    #[cfg(unix)]
    pub(crate) fn fake_kubectl(dir: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("kubectl");
        std::fs::write(
            &path,
            format!("#!/bin/sh\ncase \"$1\" in __probe) exit 0;; esac\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..200 {
            match std::process::Command::new(&path).arg("__probe").status() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => break,
            }
        }
    }

    /// A FIFO named `fifo` in `dir`: a fake that reads it blocks without spinning until it is
    /// killed (nobody writes it).
    #[cfg(unix)]
    pub(crate) fn fifo(dir: &std::path::Path) {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.join("fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: a NUL-terminated path in the test's own temp dir.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }

    /// Wait until `path` exists: the event a test waits for, never a time (GOTCHA-332). The
    /// bound only turns a hang into a failure.
    #[cfg(unix)]
    pub(crate) fn wait_for(path: &std::path::Path) {
        for _ in 0..60_000 {
            if path.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("{} never appeared", path.display());
    }

    #[cfg(unix)]
    #[test]
    fn server_version_appends_the_no_cache_pair_after_the_complete_argv() {
        let s = setup(Duration::from_secs(1));
        fake_kubectl(
            &s.bin,
            concat!(
                "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
                "printf '%s' \"$KUBECONFIG\" > \"${0%/*}/kubeconfig-env\"\n",
                "printf '%s' \"$PATH\" > \"${0%/*}/path-env\"\n",
                "printf '%s' '{\"major\":\"1\",\"minor\":\"31\",\"gitVersion\":\"v1.31.0+k3s1\"}'",
            ),
        );
        let file = materialise_kubeconfig(&s.ctx, &s.target).unwrap().unwrap();
        let v = KubectlKube::new(&s.ctx, &file)
            .unwrap()
            .server_version(&CancellationToken::new())
            .unwrap();
        assert_eq!(v.git_version, "v1.31.0+k3s1");
        let argv = std::fs::read_to_string(s.bin.join("argv")).unwrap();
        let path = file.path().display().to_string();
        let marker = s.marker().display().to_string();
        // ADR 0072: the fully configured argv — client flags, then the call's own — with
        // the mandatory pair appended LAST, naming the context's snapshotted marker.
        assert_eq!(
            argv.lines().collect::<Vec<_>>(),
            [
                "--kubeconfig",
                path.as_str(),
                "--request-timeout=1s",
                "get",
                "--raw",
                "/version",
                "--cache-dir",
                marker.as_str()
            ]
        );
        // The prepared marker is a real, empty, ordinary file at the stamped path, and it
        // is retained after the run (never unlinked).
        let metadata = std::fs::metadata(s.marker()).unwrap();
        assert!(metadata.is_file(), "{:?}", s.marker());
        assert_eq!(metadata.len(), 0, "{:?}", s.marker());
        cli_core::kubectl_cache::validate_existing_marker(&s.marker()).unwrap();
        // Never the ambient KUBECONFIG: the child sees exactly the materialised file.
        assert_eq!(
            std::fs::read_to_string(s.bin.join("kubeconfig-env")).unwrap(),
            path
        );
        assert_eq!(
            std::fs::read_to_string(s.bin.join("path-env")).unwrap(),
            s.bin.display().to_string()
        );
    }

    #[cfg(unix)]
    #[test]
    fn stderr_is_classified_into_a_kind() {
        for (stderr, want) in [
            (
                "Unable to connect to the server: dial tcp 127.0.0.1:6443: connect: connection refused",
                KubeErrorKind::Unreachable,
            ),
            (
                "error: You must be logged in to the server (Unauthorized)",
                KubeErrorKind::Unauthorized,
            ),
            (
                "Error from server (Forbidden): platformstacks.apprafter.io \"apprafter\" is \
                 forbidden",
                KubeErrorKind::Forbidden,
            ),
            (
                "Error from server (NotFound): the server could not find the requested resource",
                KubeErrorKind::KindNotServed,
            ),
            ("something nobody has seen before", KubeErrorKind::Other),
        ] {
            let s = setup(Duration::from_secs(1));
            fake_kubectl(&s.bin, &format!("echo '{stderr}' >&2\nexit 1"));
            let file = materialise_kubeconfig(&s.ctx, &s.target)
                .unwrap()
                .unwrap();
            match KubectlKube::new(&s.ctx, &file)
                .unwrap()
                .server_version(&CancellationToken::new())
            {
                Err(CoreError::Kube { kind, detail }) => {
                    assert_eq!(kind, want, "{stderr}");
                    assert_eq!(detail, stderr);
                }
                other => panic!("{stderr}: expected Kube, got {other:?}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_kubectl_is_killed_at_the_deadline_and_reads_unreachable() {
        let s = setup(Duration::from_secs(1));
        // Blocked opening a FIFO nobody writes: hung without spinning (no load, owner rule);
        // the outcome is asserted, never the time it took (GOTCHA-332).
        fifo(&s.bin);
        fake_kubectl(&s.bin, "read line < \"${0%/*}/fifo\"");
        let file = materialise_kubeconfig(&s.ctx, &s.target).unwrap().unwrap();
        match KubectlKube::new(&s.ctx, &file)
            .unwrap()
            .server_version(&CancellationToken::new())
        {
            Err(CoreError::Kube {
                kind: KubeErrorKind::Unreachable,
                detail,
            }) => assert_eq!(detail, "no answer within 3 s"),
            other => panic!("expected an unreachable timeout, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_probe_returns_cancelled_promptly() {
        // "Promptly" is the outcome, never a measured time (GOTCHA-332): the request timeout is
        // a minute, so a cancel that did not stop kubectl would read `unreachable` instead.
        let s = setup(Duration::from_secs(60));
        fifo(&s.bin);
        fake_kubectl(
            &s.bin,
            ": > \"${0%/*}/started\"\nread line < \"${0%/*}/fifo\"",
        );
        let file = materialise_kubeconfig(&s.ctx, &s.target).unwrap().unwrap();
        let cancel = CancellationToken::new();
        let trip = cancel.clone();
        let started = s.bin.join("started");
        let t = std::thread::spawn(move || {
            wait_for(&started);
            trip.cancel();
        });
        let result = KubectlKube::new(&s.ctx, &file)
            .unwrap()
            .server_version(&cancel);
        t.join().unwrap();
        assert!(matches!(result, Err(CoreError::Cancelled)), "{result:?}");
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_that_is_not_a_version_is_other() {
        let s = setup(Duration::from_secs(1));
        fake_kubectl(&s.bin, "echo hello");
        let file = materialise_kubeconfig(&s.ctx, &s.target).unwrap().unwrap();
        match KubectlKube::new(&s.ctx, &file)
            .unwrap()
            .server_version(&CancellationToken::new())
        {
            Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail,
            }) => {
                assert_eq!(detail, "unexpected answer to /version: hello")
            }
            other => panic!("expected Other, got {other:?}"),
        }
    }

    #[test]
    fn new_refuses_without_kubectl() {
        let s = setup(Duration::from_secs(1));
        // The premise, and the one read of `bin` on Windows, where the fake-kubectl tests are
        // compiled out.
        assert_eq!(
            std::fs::read_dir(&s.bin).unwrap().count(),
            0,
            "`bin` is empty"
        );
        let file = materialise_kubeconfig(&s.ctx, &s.target).unwrap().unwrap();
        match KubectlKube::new(&s.ctx, &file) {
            Err(CoreError::Cli(cli_core::CliError::ExternalToolNotFound { tool, .. })) => {
                assert_eq!(tool, "kubectl")
            }
            Err(other) => panic!("expected tool_not_found, got {other:?}"),
            Ok(_) => panic!("expected tool_not_found, got a KubectlKube"),
        }
    }

    #[test]
    fn kube_error_kinds_mirror_the_kubectl_classification() {
        use cli_core::diagnose::KubectlFailure as F;
        assert_eq!(
            [
                F::Unreachable,
                F::Unauthorized,
                F::Forbidden,
                F::KindNotServed,
                F::ObjectNotFound,
                F::Other
            ]
            .map(KubeErrorKind::from)
            .map(KubeErrorKind::as_str),
            [
                "unreachable",
                "unauthorized",
                "forbidden",
                "kind_not_served",
                "object_not_found",
                "other"
            ]
        );
    }
}
