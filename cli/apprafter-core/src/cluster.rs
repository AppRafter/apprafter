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
use std::time::Duration;

use cli_state::{State, StatePaths};
use miette::Diagnostic;
use serde::Serialize;

use crate::apps::register::execute::execute_registration;
use crate::apps::register::prepare::prepare_registration;
use crate::apps::register::probe;
use crate::apps::register::RegistrationProposal;
use crate::apps::remove::execute::{execute_removal, RemoveApplied};
use crate::apps::remove::prepare::{
    prepare_removal, RemovePlanPayload, RemovePrepared, RemoveScopeChoice,
};
use crate::apps::restart::prepare::{prepare_restart, RestartPrepared, RestartWorkloadChoice};
use crate::apps::{
    logs_launch_plan, named_managed_registration, open_with, AppLogs, AppOpen, CoverageGate,
    ForwardEnd, LogsCounts, LogsEnd, NoLogsRead, NoOpenRead, OpenReady, RegistrationApplied,
    RegistrationPlanPayload, RegistrationPrepared, UnhealthyAck,
};
use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::UiError;
use crate::error::{CoreError, CoreResult};
use crate::kube::forward::{
    forwarding_port, free_loopback_port, port_forward_args, DEFAULT_LOCAL_PORT, LOCAL_PORT_PROBES,
};
use crate::kube::{kube_error_kind, KubeErrorKind};
use crate::kube::{Kube, KubectlKube};
use crate::op::Plan;
use crate::report::{Event, Reporter};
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
/// the desktop's overlapping reads of one target); the last one dropped removes it. The access
/// remembers WHICH target it was opened for: every read it doors — the registration prepare
/// included — takes its target from here, never from a second argument a caller could
/// point anywhere else.
#[derive(Debug, Clone)]
pub struct ClusterAccess {
    kube: KubectlKube,
    file: Arc<MaterialisedKubeconfig>,
    target: TargetRef,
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
            target: target.clone(),
        })
    }

    /// The target this access was opened for — the one identity every read of this
    /// access is bound to.
    pub fn target(&self) -> &TargetRef {
        &self.target
    }

    /// The registration prepare read (WI-1077): the desktop twin of `app add`'s
    /// pre-flight, over THIS access's kube seam and for THIS access's own target —
    /// the exact collision GET of the derived Argo CD Application name in `argocd`,
    /// then (confirmed gate, `https` repo only) the SourceCredential coverage list in
    /// `apprafter-system`, judged by the CLI's own shared predicates. NOTHING is
    /// written: no mutation, no child beyond the shared seam; the ready plan's payload
    /// binds this target, the caller's validated proposal and their gate, and never
    /// serialises. A cancellation, a denied or unreachable read is the read's own
    /// classified error; every other refusal ([`crate::apps::NoRegistration`]) is typed
    /// and yields
    /// no ready plan.
    pub fn app_register_prepare(
        &self,
        proposal: RegistrationProposal,
        gate: CoverageGate,
        cancel: &CancellationToken,
    ) -> CoreResult<RegistrationPrepared> {
        prepare_registration(self.kube(), &self.target, proposal, gate, cancel)
    }

    /// The registration's confirmed execute (WI-1078): consume the ready plan
    /// [`Self::app_register_prepare`] produced — after the caller confirmed it — and
    /// make the ONE create-only Application write on THIS access's own target. The
    /// plan's payload binds the target it was prepared on and the validated proposal;
    /// this door re-checks that the plan really is this access's (a plan carried from
    /// another connection is the typed [`crate::apps::NoRegistration::WrongTarget`]
    /// refusal before any read), re-runs the mutable gates (the collision GET, the
    /// confirmed-mode coverage), and then renders the manifest from the payload's
    /// proposal — never accepting another one — for a single `kubectl create
    /// --save-config -f <owner-only tempfile>` over the pinned seam. No patch, no
    /// apply, no replace, no retry: the outcomes ([`crate::apps::RegistrationApplied`])
    /// say exactly what is known — `Created`, `AlreadyExists` (a name that raced in
    /// after the recheck; nothing replaced), `Unknown` (dispatched, no definitive
    /// answer: the deadline or the cancel — never retried, never claimed either way),
    /// or `Refused`; a definitive denial of the write is the read's own classified
    /// error. A cancel before dispatch is `Err(Cancelled)` and provably wrote nothing.
    /// The present-mode coverage notice is a best-effort observation after `Created`:
    /// it can never turn the successful write into a failure. When it is eligible
    /// (present gate, `https` repo, no covering credential), the CLI's anonymous advert
    /// probe runs ONCE through this access's own transport
    /// ([`crate::apps::register::probe::anonymous_advert_status`], WI-1083): a 200 — an
    /// anonymously public repo — suppresses the notice; any other answer, or a failed
    /// or cancelled probe, is not proof of privacy and keeps it. No raw URL, no
    /// manifest body and no credential fact ever leaves an outcome.
    pub fn app_register_execute(
        &self,
        plan: Plan<RegistrationPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RegistrationApplied> {
        execute_registration(
            &self.kube,
            &self.target,
            plan,
            cancel,
            &probe::anonymous_advert_status,
        )
    }

    /// The remove prepare read (WI-1096): the destructive removal plan for
    /// THIS access's own target, prepared from the cluster's own answers and
    /// nothing else — the exact visible managed registration the selected
    /// row names at the apps visibility PINNED in Rust ([`APPS_PROJECT`];
    /// no caller argument can widen or move the reviewed collection), the
    /// caller's explicit scope (only that row, or the logical group derived
    /// from its ACTUAL, selector-valid `apprafter.io/application` label —
    /// never from a name, a hyphen split or a workload — listed by that
    /// exact label and validated member by member for the SAME exact label,
    /// the managed label and the pinned visibility: any mismatch refuses the
    /// whole group, with no out-of-scope identity disclosed), every reviewed
    /// member held whole (exact name, UID, resourceVersion, finalizers — the
    /// label list's member of the selected row must agree with the exact
    /// GET on all of them), keep-data's refusal to clear a nonstandard
    /// finalizer, the review's visible rows proven to name exactly the held
    /// set, and — cascade only — the CLI's data-consequence reads (the
    /// manifest-declared kinds, plus the owned-ResourceClaim enumeration for
    /// a measured multi-workload bundle, filtered to workloads of the
    /// queried namespace by full owner identity). NOTHING is written: the
    /// read seam has no write on this path, no child beyond the shared seam,
    /// no CLI or GUI here. Keep-data starts no data enumeration. The ready
    /// plan carries the shared WI-1094 review on its wire — the payload
    /// ([`RemovePlanPayload`]) is `#[serde(skip)]` and holds the exact
    /// target, scope and identities for the future executor's strict
    /// preconditions, and never serialises. A cancellation, a denied or
    /// unreachable read is the read's own classified error; every other
    /// refusal ([`NoRemovePlan`]) is typed and yields no ready plan.
    pub fn app_remove_prepare(
        &self,
        selected: &str,
        scope: RemoveScopeChoice,
        keep_data: bool,
        cancel: &CancellationToken,
    ) -> CoreResult<RemovePrepared> {
        prepare_removal(
            self.kube(),
            &self.target,
            selected,
            scope,
            keep_data,
            cancel,
        )
    }

    /// The remove execute (WI-1097): consume the ready plan
    /// [`Self::app_remove_prepare`] produced — after the caller confirmed it —
    /// and carry the reviewed removal out on THIS access's own target. The
    /// plan's private payload binds the target, the originally selected name,
    /// the scope, the keep-data choice and every member's held identity, and
    /// this door supplies its own target, so a plan can only ever execute on
    /// the access it was prepared for (a plan carried from another connection
    /// is the typed [`RemoveApplied::Refused`] before any read). Before the
    /// first write the reviewed set is freshly RE-VERIFIED by re-running the
    /// prepare over the payload's selected name: a refused, replaced, changed,
    /// added or missing member is the typed refusal — never a widened or
    /// substituted target; a reordered-but-identical set is still the reviewed
    /// set. The writes then run in the held (displayed) order over the
    /// identity-conditional transport only: keep-data clears the exact
    /// reviewed non-empty finalizers and chains the conditional delete onto
    /// the server's own receipt; a plain remove (or an empty reviewed array)
    /// sends the one conditional delete on the reviewed identity. A stop — a
    /// refused or uncertain request, an unreadable receipt, the cancel — ends
    /// the run: no retry, no name-only fallback. The typed
    /// [`RemoveApplied`] receipts tell an accepted request from a confirmed
    /// disappearance from a not-attempted member, and a finalizer change
    /// acknowledged from not-done from uncertain — a confirmed retention patch
    /// beside a denied delete stays visible as the partial change it is. No
    /// raw cluster object, URL or server stderr ever rides on an outcome. A
    /// cancellation before any write is `Err(Cancelled)` and provably wrote
    /// nothing.
    pub fn app_remove_execute(
        &self,
        plan: Plan<RemovePlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RemoveApplied> {
        execute_removal(&self.kube, &self.target, plan, cancel)
    }

    /// The restart prepare read (WI-1103): the explicit roll's bounded plan
    /// for THIS access's own target, prepared from the cluster's own answers
    /// and nothing else — the exact visible managed registration the
    /// selected row names at the apps visibility PINNED in the restart
    /// prepare (no caller argument can widen or move the reviewed
    /// collection, and nothing derives `<logical>-<env>` here: the caller
    /// names the exact registration it selected), the caller's explicit
    /// workload choice ([`RestartWorkloadChoice`] — every
    /// `apprafter.io/Application` the registration tracks, or the one named;
    /// a workload name answers ONLY against the registration's own refs, and
    /// it is never the registration, another registration's workload, or a
    /// way to an arbitrary Deployment or namespace), each selected
    /// workload's Deployment read as the CLI reads it — REQUIRED, with an
    /// absent one the typed
    /// [`NoRestartPlan::MissingDeployment`](crate::apps::restart::prepare::
    /// NoRestartPlan::MissingDeployment) — and its Application CR optional
    /// in exactly the CLI's sense (the apiserver's own absence plans without
    /// the pause and restore facts; a refused or failed read is the read's
    /// own classified error, never folded into a fact), and the ONE WI-1102
    /// review over the folds: a scaled-to-zero or restore-in-flight workload
    /// refuses the WHOLE request
    /// ([`NoRestartPlan::NothingToReplace`](crate::apps::restart::prepare::
    /// NoRestartPlan::NothingToReplace), the refused review verbatim — idle
    /// causes and live siblings), a paused migration stays a NOTICE on a
    /// proceeding review. The ready plan's wire carries names, namespaces
    /// and the REAL Deployment replica counts the reads answered, and no
    /// object JSON; the payload (`#[serde(skip)]`) holds this target, the
    /// caller's choice and every selected object's held uid and
    /// resourceVersion for the later executor's strict preconditions, and
    /// never serialises. NOTHING is written: the read seam has no write on
    /// this path, no clock, no child beyond the shared seam, no CLI or GUI
    /// here. A cancellation, a denied or unreachable read is the read's own
    /// classified error; every other refusal is typed
    /// ([`NoRestartPlan`](crate::apps::restart::prepare::NoRestartPlan)) and
    /// yields no ready plan.
    pub fn app_restart_prepare(
        &self,
        selected: &str,
        choice: RestartWorkloadChoice,
        cancel: &CancellationToken,
    ) -> CoreResult<RestartPrepared> {
        prepare_restart(self.kube(), &self.target, selected, choice, cancel)
    }

    /// The cluster API over this access's copy.
    pub fn kube(&self) -> &dyn Kube {
        &self.kube
    }

    pub(crate) fn kubectl_kube(&self) -> &KubectlKube {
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
    ///
    /// The bundled read announces its roster (WI-1166): with more than one resolved
    /// workload and no `--pod`, one [`Event::Notice`] carrying the ACTUAL resolved count
    /// and workload names is reported before the child is spawned — the stream's first
    /// lines are attributable to the read that produced them even before kubectl's own
    /// `--prefix` output starts. It is a notice on the existing reporter, never fabricated
    /// child output, and carries nothing but the already-resolved names: no secret, no
    /// credential, no raw object. One workload needs no roster (the selector is that
    /// workload alone), and a `--pod` read streams exactly the pod the ask named, so
    /// neither announces.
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
        // The bundled read's roster (WI-1166): the resolved facts, said once on the
        // existing notice path, BEFORE the child is spawned — never a made-up kubectl
        // line, never anything but the names the resolution itself answered.
        if pod.is_none() && launch.workloads.len() > 1 {
            reporter.report(Event::Notice {
                message: format!(
                    "Bundled log read: streaming {} workloads in {} ({})",
                    launch.workloads.len(),
                    launch.namespace,
                    launch.workloads.join(", ")
                ),
            });
        }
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

impl ClusterAccess {
    /// The application-open operation (WI-1069 round 2): the round-1 resolution
    /// ([`crate::apps::open_with`] — the exact managed registration, the CLI's refusal order,
    /// the same Service and remote port) run to a real forward. The launch is a pinned,
    /// Tools-resolved, marker-decorated `kubectl port-forward svc/<service> -n <namespace>
    /// <local>:<remote>` over THIS access's owned kubeconfig copy (alive through the child's
    /// exit; clones share it, B83), started with NO `--request-timeout` — only the caller's
    /// cancel or the child's own end closes it — and loopback-only by construction: no
    /// `--address` flag, and a readiness line counts only when it names a loopback listener
    /// on the pinned port ([`crate::kube::forwarding_port`]'s rule; the banner's remote side
    /// is the pod's resolved `targetPort` and is deliberately ignored). No shell, no
    /// arbitrary URL; the child's stderr is relayed to `reporter` like its stdout and never
    /// trusted as a fact.
    ///
    /// The pinned local port is `local_port` as the probe's START (the CLI's own rule: the
    /// start, then the next candidates of the window, each probe-bound on `127.0.0.1` alone
    /// and dropped) — or the CLI's default when none was named. `0` is refused before
    /// anything is probed ([`NoOpenRead::LocalPortZero`]: there is no honest `localhost:0`),
    /// and a full window is [`NoOpenRead::NoFreeLocalPort`].
    ///
    /// `on_ready` fires AT MOST ONCE per run, on the caller's thread, with the typed
    /// [`OpenReady`] — the numeric loopback port actually bound — only after the child's own
    /// stdout said so for THIS listener, only while the child is alive, and never again for a
    /// later banner (both the v4 and the v6 binding line, per-connection chatter, everything
    /// after readiness keeps flowing to `reporter` as output). `ready_timeout` bounds the
    /// wait for that fact: a silent child (or one that only ever answers banners the rule
    /// rejects) is killed with its tree and reaped at the bound, and no ready fact was ever
    /// emitted. The outcome is [`AppOpen::Forwarded`] with the forward's end: the child's own
    /// exit after a ready fact ([`ForwardEnd::Exited`]), the cancel's kill ([`ForwardEnd::
    /// Stopped`] — the port is closed and connections to it refused from then on), the
    /// child's own exit before any readiness ([`ForwardEnd::Failed`]), or the exhausted bound
    /// ([`ForwardEnd::NotReady`]). The `Err`s are the operation's own, typed: a cancellation,
    /// a missing kubectl, a refused no-cache marker (nothing launched), a failure to start or
    /// watch the child. No secret, stderr text or raw cluster object rides along in any arm.
    #[allow(clippy::too_many_arguments)]
    pub fn app_open(
        &self,
        name: &str,
        project: &str,
        all_projects: bool,
        workload: Option<&str>,
        container_port: Option<u16>,
        local_port: Option<u16>,
        ack: Option<&UnhealthyAck>,
        ready_timeout: Duration,
        reporter: &dyn Reporter,
        on_ready: &dyn Fn(OpenReady),
        cancel: &CancellationToken,
    ) -> CoreResult<AppOpen> {
        // The resolution: exactly open_with's read and refusals — the same exact GET, the
        // same namespace/gate/workload order, the same scoped Service list and port rules.
        // Nothing is spawned past a refusal.
        let resolution = match open_with(
            self.kube(),
            name,
            workload,
            container_port,
            ack,
            project,
            all_projects,
            cancel,
        )? {
            AppOpen::Resolved { resolution } => resolution,
            AppOpen::Refused { why } => return Ok(AppOpen::Refused { why }),
            AppOpen::Forwarded { .. } => unreachable!("open_with resolves only"),
        };
        // The pinned loopback port: the caller's start (never `0` — no honest address to
        // expose, refused before anything is probed), then the CLI's probe window.
        let start = local_port.unwrap_or(DEFAULT_LOCAL_PORT);
        if start == 0 {
            return Ok(AppOpen::Refused {
                why: NoOpenRead::LocalPortZero,
            });
        }
        let local_port = match free_loopback_port(start) {
            Some(port) => port,
            None => {
                return Ok(AppOpen::Refused {
                    why: NoOpenRead::NoFreeLocalPort {
                        start,
                        tried: LOCAL_PORT_PROBES,
                    },
                })
            }
        };
        // The pinned argv over the resolved Service, then the watch: piped output relayed as
        // it arrives (both pipes, never buffered whole), one typed ready fact at most, the
        // readiness bound only until it fires, the tree killed and reaped on the cancel.
        let args = port_forward_args(
            &resolution.service.name,
            &resolution.namespace,
            local_port,
            resolution.container_port,
        );
        let detector = {
            let namespace = resolution.namespace.clone();
            let service = resolution.service.name.clone();
            let workload = resolution.workload.clone();
            let container_port = resolution.container_port;
            move |line: &str| {
                forwarding_port(line, local_port).map(|_| OpenReady {
                    local_port,
                    namespace: namespace.clone(),
                    service: service.clone(),
                    workload: workload.clone(),
                    container_port,
                })
            }
        };
        let watched =
            self.kube
                .port_forward(&args, reporter, detector, on_ready, ready_timeout, cancel)?;
        let counts = LogsCounts {
            stdout_events: watched.stdout_events,
            stderr_events: watched.stderr_events,
            stdout_bytes: watched.stdout_bytes,
            stderr_bytes: watched.stderr_bytes,
        };
        // The four ends (the hand-off rule): the cancel's kill is a Stop with or without a
        // ready fact; the child's own end is split by whether readiness had fired — an exit
        // before it is the early failure, never a ready fact retroactively taken back; the
        // exhausted bound is its own arm because it proves the child was silenced, not
        // failed.
        let exit = watched.status.and_then(|s| s.code());
        let end = match (watched.readied, watched.cancelled, watched.timed_out) {
            (_, true, _) => ForwardEnd::Stopped { counts },
            (true, false, _) => ForwardEnd::Exited { exit, counts },
            (false, false, true) => ForwardEnd::NotReady { counts },
            (false, false, false) => ForwardEnd::Failed { exit, counts },
        };
        Ok(AppOpen::Forwarded {
            resolution,
            local_port,
            end,
        })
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

    /// The bundled variant: a TWO-workload registration (`web`, `api` in the same
    /// destination) whose logs child dumps its argv, prints one line per stream and
    /// exits 0 — the finite shape the roster tests need (no fifo, no follow).
    const BUNDLE_SCRIPT: &str = concat!(
        r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi"#,
        "\n",
        r#"case "$1" in --request-timeout=*) shift;; esac"#,
        "\n",
        r#"if [ "$1" = "logs" ]; then"#,
        "\n",
        r#"  for a in "$@"; do printf '%s\n' "$a"; done > "${0%/*}/logs-argv""#,
        "\n",
        r#"  printf 'bundle-stdout-line\n'"#,
        "\n",
        r#"  printf 'bundle-stderr-line\n' >&2"#,
        "\n",
        r#"  exit 0"#,
        "\n",
        r#"fi"#,
        "\n",
        r#"if [ "$1" = "get" ]; then"#,
        "\n",
        r#"  case "$3" in"#,
        "\n",
        r#"  bundle)"#,
        "\n",
        r#"    printf '%s' '{"metadata":{"name":"bundle","labels":{"apprafter.io/managed-by":"apprafter"}},"spec":{"project":"acme","destination":{"namespace":"demo-prod-ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"demo-prod-ns"},{"group":"apprafter.io","kind":"Application","name":"api","namespace":"demo-prod-ns"}]}}'"#,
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

    /// WI-1166: a bundled read (two resolved workloads, no `--pod`) names its ACTUAL
    /// roster before the child streams — one `Notice` first, with the resolved count and
    /// both workload names, then the child's own output. The outcome stays the typed run:
    /// both workloads, the child's own zero exit, the set-based selector over the bundle.
    #[test]
    fn a_bundled_read_names_its_roster_before_the_child_streams() {
        let (_dir, ctx, _target, bin, access) = opened(BUNDLE_SCRIPT);
        let heard = crate::report::CollectReporter::new();
        let out = access
            .app_logs(
                "bundle",
                "acme",
                false,
                None,
                None,
                false,
                -1,
                None,
                &heard,
                &CancellationToken::new(),
            )
            .expect("the bundled run failed");
        let events = heard.take();
        match events.first() {
            Some(Event::Notice { message }) => {
                assert!(
                    message.contains("2 workloads"),
                    "the roster did not carry the resolved count: {message:?}"
                );
                assert!(
                    message.contains("demo-prod-ns"),
                    "the roster did not carry the namespace: {message:?}"
                );
                assert!(
                    message.contains("web") && message.contains("api"),
                    "the roster did not carry the resolved names: {message:?}"
                );
            }
            other => panic!("the first event was not the roster notice: {other:?}"),
        }
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Output {
                    stream: Stream::Stdout,
                    ..
                }
            )),
            "no child output was relayed after the roster"
        );
        match out {
            AppLogs::Ran {
                namespace,
                workloads,
                end,
            } => {
                assert_eq!(namespace, "demo-prod-ns");
                assert_eq!(workloads, ["web", "api"]);
                match end {
                    LogsEnd::Exited { exit, counts } => {
                        assert_eq!(exit, Some(0));
                        assert!(counts.stdout_events >= 1 && counts.stderr_events >= 1);
                    }
                    other => panic!("a finite bundle ended in a stop: {other:?}"),
                }
            }
            other => panic!("a valid bundle was refused: {other:?}"),
        }
        let marker = ctx.marker_location().unwrap().path().display().to_string();
        assert_eq!(
            dump(&bin, "logs-argv"),
            [
                "logs",
                "-l",
                "app.kubernetes.io/name in (web,api)",
                "-n",
                "demo-prod-ns",
                "--prefix=true",
                "--max-log-requests=20",
                "--cache-dir",
                marker.as_str(),
            ]
        );
    }

    /// WI-1166: an explicit `--pod` read announces NO roster — it streams exactly the one
    /// pod the ask named — and the argv is the positional pod over the bundle's namespace.
    #[test]
    fn an_explicit_pod_read_announces_no_roster() {
        let (_dir, ctx, _target, bin, access) = opened(BUNDLE_SCRIPT);
        let heard = crate::report::CollectReporter::new();
        let out = access
            .app_logs(
                "bundle",
                "acme",
                false,
                None,
                Some("pod-xyz"),
                false,
                -1,
                None,
                &heard,
                &CancellationToken::new(),
            )
            .expect("the explicit-pod run failed");
        assert!(
            !heard
                .take()
                .iter()
                .any(|e| matches!(e, Event::Notice { .. })),
            "a single-pod read announced a bundle roster"
        );
        match out {
            AppLogs::Ran { workloads, .. } => assert_eq!(workloads, ["web", "api"]),
            other => panic!("a valid pod read was refused: {other:?}"),
        }
        let marker = ctx.marker_location().unwrap().path().display().to_string();
        assert_eq!(
            dump(&bin, "logs-argv"),
            [
                "logs",
                "pod-xyz",
                "-n",
                "demo-prod-ns",
                "--cache-dir",
                marker.as_str(),
            ]
        );
    }

    /// WI-1166: a one-workload read announces NO roster — the selector IS that workload,
    /// there is nothing to multiplex.
    #[test]
    fn a_single_workload_read_announces_no_roster() {
        let (_dir, _ctx, _target, _bin, access) = opened(FINITE_SCRIPT);
        let heard = crate::report::CollectReporter::new();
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
                &heard,
                &CancellationToken::new(),
            )
            .expect("the single-workload run failed");
        assert!(
            !heard
                .take()
                .iter()
                .any(|e| matches!(e, Event::Notice { .. })),
            "a one-workload read announced a bundle roster"
        );
        match out {
            AppLogs::Ran { workloads, .. } => assert_eq!(workloads, ["web"]),
            other => panic!("a valid single-workload read was refused: {other:?}"),
        }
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

/// WI-1069 round 2's entry-point tests: the whole open operation through
/// [`ClusterAccess::app_open`] over a REAL child — a `kubectl` shim that execs this test
/// binary again as the port-forward (`#[ignore]` helper, the windows_tests pattern), a
/// DISTINCT fixture backend on its own port, a real TCP request carried through the
/// forward to it, the once-only ready fact for the pinned port only, the Stop that closes
/// the listener and reaps the child, the silent / wrong-banner / early-exit children that
/// never ready, the exhausted probe window and the zero pin refusing before anything is
/// launched, and a stale port never being reused. Like the logs tests, they need `sh` and
/// pids (the plan's Gate for the Windows check) and live INLINE because `cluster/tests.rs`
/// is outside this round's allowed paths.
#[cfg(all(test, unix))]
mod open_tests {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::kube::tests::fake_kubectl;
    use crate::process::alive;
    use crate::report::NullReporter;

    /// A hang guard only (GOTCHA-332): every wait is for an EVENT — a ready callback, a
    /// byte on the reporter, a return on the channel — and the bounds exist to turn a
    /// hang into a failure, never to pass on time.
    const HANG_GUARD: Duration = Duration::from_secs(30);

    /// The bounded readiness the happy-path runs get: generous for a child that readies,
    /// never the thing a test waits on.
    const READY_BOUND: Duration = Duration::from_secs(10);

    /// The bounded readiness the never-ready runs get: short, because their point is the
    /// bound itself.
    const NOT_READY_BOUND: Duration = Duration::from_millis(700);

    /// The kubeconfig body `open` materialises: no credential of any kind.
    const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

    /// The managed registration the GET answers (the logs fixture's shape), healthy with
    /// one inner workload `web` in `demo-prod-ns`, and the one-Service listing the
    /// scoped services read answers — Service port `18080` on `landing-web`.
    const REGISTRATION: &str = concat!(
        r#"{"metadata":{"name":"demo-prod","labels":{"apprafter.io/managed-by":"apprafter","#,
        r#""apprafter.io/application":"demo"}},"spec":{"project":"acme","destination":{"namespace":"demo-prod-ns"}},"#,
        r#""status":{"sync":{"status":"Synced"},"health":{"status":"Healthy"},"resources":"#,
        r#"[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"demo-prod-ns"}]}}"#,
    );
    const SERVICES: &str = concat!(
        r#"{"items":[{"metadata":{"name":"landing-web"},"#,
        r#""spec":{"ports":[{"port":18080,"name":"http"}]}}]}"#,
    );

    /// The same registration, not Healthy: the gate's fixture for the ack round-trip.
    const SICK_REGISTRATION: &str = concat!(
        r#"{"metadata":{"name":"sick","labels":{"apprafter.io/managed-by":"apprafter"}},"#,
        r#""spec":{"project":"acme","destination":{"namespace":"demo-prod-ns"}},"#,
        r#""status":{"sync":{"status":"Synced"},"health":{"status":"Progressing"},"resources":"#,
        r#"[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"demo-prod-ns"}]}}"#,
    );

    /// The backend's word: distinct enough that only THIS fixture's answer passes.
    const BACKEND_WORD: &[u8] = b"backend-7f3a-says-hello\n";

    /// The `kubectl` shim: the GET answers (the resolution's two reads), and the
    /// port-forward branch — which ALONE dumps its full argv (client flags and the
    /// trailing marker pair included) and its pid, then execs this test binary again as
    /// the child. The mode and backend address are baked in by the test that wrote it.
    fn shim(mode: &str, backend: &str, bin: &Path) -> String {
        format!(
            concat!(
                "if [ \"$1\" = \"--kubeconfig\" ] && [ \"$3\" = \"port-forward\" ]; then\n",
                "  for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{argv}'\n",
                "  printf '%s' \"$$\" > '{pid}'\n",
                "fi\n",
                "if [ \"$1\" = \"--kubeconfig\" ]; then shift 2; fi\n",
                "case \"$1\" in --request-timeout=*) shift ;; esac\n",
                "if [ \"$1\" = \"get\" ]; then\n",
                "  if [ \"$2\" = \"application.argoproj.io\" ]; then\n",
                "    case \"$3\" in\n",
                "    demo-prod) printf '%s' '{registration}' ;;\n",
                "    sick) printf '%s' '{sick}' ;;\n",
                "    absent) printf '%s\\n' 'Error from server (NotFound): applications.argoproj.io \\\"absent\\\" not found' >&2\n",
                "      exit 1 ;;\n",
                "    esac\n",
                "    exit 0\n",
                "  fi\n",
                "  if [ \"$2\" = \"services\" ]; then\n",
                "    printf '%s' '{services}'\n",
                "    exit 0\n",
                "  fi\n",
                "  exit 1\n",
                "fi\n",
                "if [ \"$1\" = \"port-forward\" ]; then\n",
                "  export APPRAFTER_PF_MODE={mode}\n",
                "  export APPRAFTER_PF_BACKEND={backend}\n",
                "  export APPRAFTER_PF_ARGV='{argv}'\n",
                "  exec '{exe}' --exact cluster::open_tests::pf_helper --ignored --nocapture --test-threads=1\n",
                "fi\n",
                "exit 1\n",
            ),
            registration = REGISTRATION,
            sick = SICK_REGISTRATION,
            services = SERVICES,
            argv = bin.join("pf-argv").display(),
            pid = bin.join("pf-pid").display(),
            mode = mode,
            backend = backend,
            exe = std::env::current_exe().unwrap().display(),
        )
    }

    /// Target `prod` of a scratch store in files mode, with the shim as its only
    /// `kubectl`. Returns the context, the bin dir and the opened access; the kubeconfig
    /// copy and the marker come off the access and context as usual.
    fn opened(mode: &str, backend: &str) -> (tempfile::TempDir, Context, PathBuf, ClusterAccess) {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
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
        fake_kubectl(&bin, &shim(mode, backend, &bin));
        let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
        (dir, ctx, bin, access)
    }

    /// Wait until `path` holds a pid and return it: the event a test waits for (GOTCHA-332).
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

    /// Connect to the forward's port, retrying within a bound — a hang guard only, since
    /// readiness has already fired by the time a test calls this.
    fn connect_through(port: u16) -> TcpStream {
        for _ in 0..2_000 {
            if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) {
                return stream;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the forward's port {port} never accepted a connection");
    }

    /// After a stop the pinned port is closed: every connect is refused, within a bound
    /// (the kill and the socket close land a moment apart).
    fn assert_connect_refused(port: u16) {
        for _ in 0..2_000 {
            if let Err(e) = TcpStream::connect(("127.0.0.1", port)) {
                assert_eq!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionRefused,
                    "port {port}: {e}"
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the port {port} still accepted connections after the stop");
    }

    /// What the reporter heard, per stream (the logs tests' shape).
    #[derive(Debug, Clone, Default)]
    struct Stats {
        stdout_events: u64,
        stderr_events: u64,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    }

    #[derive(Debug, Default)]
    struct Heard {
        stats: Mutex<Stats>,
    }

    impl Heard {
        fn shared() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn stats(&self) -> Stats {
            self.stats
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    impl Reporter for Heard {
        fn report(&self, event: crate::report::Event) {
            let crate::report::Event::Output { stream, bytes } = event else {
                return;
            };
            let mut s = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
            match stream {
                crate::report::Stream::Stdout => {
                    s.stdout_events += 1;
                    s.stdout.extend_from_slice(&bytes);
                }
                crate::report::Stream::Stderr => {
                    s.stderr_events += 1;
                    s.stderr.extend_from_slice(&bytes);
                }
            }
        }
    }

    fn dump(bin: &Path, name: &str) -> Vec<String> {
        std::fs::read_to_string(bin.join(name))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// THE SUBPROCESS ENTRY ONLY — never a test in its own right. This `#[ignore]`d
    /// helper is the program the eight PARENT tests below actually execute: each test's
    /// shim `kubectl` (written by [`opened`]) execs this test binary again as
    /// `kubectl port-forward`, and libtest lands here via
    /// `--exact cluster::open_tests::pf_helper --ignored`. It parses the pinned port out
    /// of the production argv dump (never guessed), binds it, prints kubectl's banners
    /// and proxies TCP to the distinct fixture backend — or plays the failure mode the
    /// parent asked for (`APPRAFTER_PF_MODE`). Every assertion about readiness, serving,
    /// stopping and reaping lives in the parent tests; nothing here asserts anything but
    /// its own fixture behaviour.
    #[test]
    #[ignore = "subprocess entry only: exec'd by the parent app_open tests' kubectl shim, never run as a test"]
    fn pf_helper() {
        let mode = std::env::var("APPRAFTER_PF_MODE").unwrap_or_default();
        let backend = std::env::var("APPRAFTER_PF_BACKEND").unwrap_or_default();
        // The pinned local port comes from the argv the production code built — the
        // fixture never guesses it: the first `<u16>:<u16>` after `port-forward`.
        let local = (|| {
            let argv = std::fs::read_to_string(std::env::var("APPRAFTER_PF_ARGV").ok()?).ok()?;
            for arg in argv.lines().skip_while(|a| *a != "port-forward") {
                if let Some((l, r)) = arg.split_once(':') {
                    if l.parse::<u16>().is_ok() && r.parse::<u16>().is_ok() {
                        return l.parse::<u16>().ok();
                    }
                }
            }
            None
        })()
        .unwrap_or_default();
        // kubectl's banner remote side is the pod's resolved targetPort — the fixture
        // deliberately prints one that differs from the Service port in the argv, so a
        // rule that rejected on it would refuse this perfectly good forward.
        let remote_banner = "4321";
        match mode.as_str() {
            // The good forward: bind the pinned port, print the v4 AND v6 banners
            // (readiness must fire exactly once across both), then proxy every
            // connection to the distinct backend.
            "serve" => {
                let listener = TcpListener::bind(("127.0.0.1", local)).unwrap();
                println!("Forwarding from 127.0.0.1:{local} -> {remote_banner}");
                println!("Forwarding from [::1]:{local} -> {remote_banner}");
                loop {
                    let (mut sock, _) = match listener.accept() {
                        Ok(s) => s,
                        Err(_) => continue,
                    };
                    println!("Handling connection for {local}");
                    let backend = backend.clone();
                    std::thread::spawn(move || {
                        let mut back = match TcpStream::connect(&backend) {
                            Ok(s) => s,
                            Err(_) => return,
                        };
                        let mut local_in = sock.try_clone().unwrap();
                        let mut back_in = back.try_clone().unwrap();
                        let up = std::thread::spawn(move || {
                            let _ = std::io::copy(&mut local_in, &mut back);
                        });
                        let _ = std::io::copy(&mut back_in, &mut sock);
                        let _ = up.join();
                    });
                }
            }
            // The silent child: it holds the pinned port and says nothing, ever — the
            // bound must kill and reap it, and no ready fact may have fired.
            "silent" => {
                let listener = TcpListener::bind(("127.0.0.1", local)).unwrap();
                std::mem::forget(listener);
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
            // The banners that must NEVER ready this run: a non-loopback address, another
            // local port, and a line that is no banner at all.
            "wrong-port" => {
                println!("Forwarding from 10.9.9.9:{local} -> 80");
                println!("Forwarding from 127.0.0.1:9999 -> 80");
                println!("not-a-banner");
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
            // kubectl's own early failure: stderr, then a nonzero exit, before any
            // banner.
            "early-fail" => {
                eprintln!("error: unable to forward port because pod is not running");
                std::process::exit(1);
            }
            // Readied, then the child's own end: banners first, then its own nonzero
            // exit a moment later.
            "exit-after-ready" => {
                println!("Forwarding from 127.0.0.1:{local} -> {remote_banner}");
                println!("Forwarding from [::1]:{local} -> {remote_banner}");
                std::thread::sleep(Duration::from_millis(250));
                std::process::exit(7);
            }
            _ => loop {
                std::thread::sleep(Duration::from_secs(3600));
            },
        }
    }

    /// The backend thread's one accept-and-answer: it reads the request that travelled
    /// through the forward and answers with the fixture's own word.
    fn serve_one_request(backend: &TcpListener) -> mpsc::Receiver<()> {
        let backend = backend.try_clone().expect("clone the backend listener");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut sock, _) = backend.accept().expect("the backend was never asked");
            let mut request = [0u8; 64];
            let _ = sock.read(&mut request);
            sock.write_all(BACKEND_WORD).unwrap();
            let _ = tx.send(());
        });
        rx
    }

    /// The happy path and the stale-port rule in one run of events: the forward readies
    /// EXACTLY ONCE for its pinned port (both the v4 and the v6 banner on stdout, the
    /// remote side deliberately unlike the argv's Service port), a real TCP request
    /// carried through the pinned port is answered by the DISTINCT fixture backend, the
    /// Stop kills the tree, reaps the child and REFUSES the port — and a second forward
    /// through the same access readies only for ITS OWN pin, never the stale one. The
    /// argv is the pinned port-forward over the access's OWN kubeconfig copy, with the
    /// mandatory no-cache pair LAST and no request timeout to be cut short by.
    #[test]
    fn a_forward_readies_once_serves_the_backend_and_the_stop_refuses_the_port() {
        // The distinct fixture backend holds its own port before anything starts.
        let backend = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let backend_addr = backend.local_addr().unwrap().to_string();
        // Two distinct pinned ports from the production probe (the stale one must never
        // be reused by the second forward).
        let first = free_loopback_port(20_000).unwrap();
        let second = free_loopback_port(first + 1).unwrap();
        assert_ne!(second, first);
        let (_dir, ctx, bin, access) = opened("serve", &backend_addr);
        let answered = serve_one_request(&backend);
        let heard = Heard::shared();
        let ready_log: Arc<Mutex<Vec<OpenReady>>> = Arc::default();
        let (ready_happened, ready_rx) = mpsc::channel::<()>();
        let (outcome_tx, outcome_rx) = mpsc::channel();
        let cancel = CancellationToken::new();
        let access_t = access.clone();
        let heard_t = Arc::clone(&heard);
        let ready_log_t = Arc::clone(&ready_log);
        let cancel_t = cancel.clone();
        let runner = std::thread::spawn(move || {
            let _ = outcome_tx.send(access_t.app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(first),
                None,
                READY_BOUND,
                heard_t.as_ref(),
                &|ready: OpenReady| {
                    ready_log_t.lock().unwrap().push(ready);
                    let _ = ready_happened.send(());
                },
                &cancel_t,
            ));
        });
        // The EVENT: the ready fact fired.
        ready_rx
            .recv_timeout(HANG_GUARD)
            .expect("no ready fact arrived");
        let fired = ready_log.lock().unwrap().clone();
        assert_eq!(
            fired.len(),
            1,
            "readiness fired more than once across the v4/v6 banners: {fired:?}"
        );
        assert_eq!(fired[0].local_port, first);
        assert_eq!(fired[0].namespace, "demo-prod-ns");
        assert_eq!(fired[0].service, "landing-web");
        assert_eq!(fired[0].workload, "web");
        assert_eq!(fired[0].container_port, 18080);
        // The call has not returned: the forward runs while it is used.
        assert!(outcome_rx.try_recv().is_err(), "the run ended early");
        // A REAL request through the pinned port reaches the DISTINCT backend and its
        // answer comes back through the same listener.
        let mut stream = connect_through(first);
        stream.write_all(b"ping-through-forward\n").unwrap();
        let mut got = vec![0u8; BACKEND_WORD.len()];
        stream.read_exact(&mut got).unwrap();
        assert_eq!(
            got, BACKEND_WORD,
            "the answer was not the fixture backend's"
        );
        answered
            .recv_timeout(HANG_GUARD)
            .expect("the backend was never asked");
        // The stdout relay carried both banners — the v4 ready line and the v6 line
        // (drained, never a second ready) — plus libtest's own preamble.
        let stats = heard.stats();
        let stdout = String::from_utf8_lossy(&stats.stdout).into_owned();
        assert!(stdout.contains("Forwarding from "), "{stdout:?}");
        assert!(
            stdout.contains("[::1]"),
            "the v6 banner was not relayed: {stdout:?}"
        );
        // Stop: the cancel's end, the child reaped, the port refused.
        cancel.cancel();
        let out = outcome_rx
            .recv_timeout(HANG_GUARD)
            .expect("the stop never returned")
            .expect("the forward run failed");
        match out {
            AppOpen::Forwarded {
                resolution,
                local_port,
                end,
            } => {
                assert_eq!(resolution.service.name, "landing-web");
                assert_eq!(local_port, first);
                match end {
                    ForwardEnd::Stopped { counts } => {
                        assert!(counts.stdout_events >= 2, "{counts:?}");
                    }
                    other => panic!("a stop came back as the child's own end: {other:?}"),
                }
            }
            other => panic!("a valid forward was refused: {other:?}"),
        }
        runner.join().unwrap();
        let pid = wait_pid(&bin.join("pf-pid"));
        assert_reaped(pid);
        assert_connect_refused(first);
        // The argv was the pinned port-forward over THIS access's owned copy, with the
        // mandatory no-cache pair LAST — and no request timeout to cut it short.
        let marker = ctx.marker_location().unwrap().path().display().to_string();
        assert_eq!(
            dump(&bin, "pf-argv"),
            [
                "--kubeconfig",
                access.kubeconfig_path().display().to_string().as_str(),
                "port-forward",
                "svc/landing-web",
                "-n",
                "demo-prod-ns",
                &format!("{first}:18080"),
                "--cache-dir",
                marker.as_str(),
            ]
        );
        // A stale port is never reused: the second forward through the SAME access
        // readies only for its own pin, serves through it, and the FIRST port stays
        // refused the whole time.
        let answered_two = serve_one_request(&backend);
        let ready_log_two: Arc<Mutex<Vec<OpenReady>>> = Arc::default();
        let (ready_two, ready_two_rx) = mpsc::channel::<()>();
        let (outcome_two_tx, outcome_two_rx) = mpsc::channel();
        let cancel_two = CancellationToken::new();
        let access_t = access.clone();
        let heard_t = Arc::clone(&heard);
        let ready_log_t = Arc::clone(&ready_log_two);
        let cancel_t = cancel_two.clone();
        let runner_two = std::thread::spawn(move || {
            let _ = outcome_two_tx.send(access_t.app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(second),
                None,
                READY_BOUND,
                heard_t.as_ref(),
                &|ready: OpenReady| {
                    ready_log_t.lock().unwrap().push(ready);
                    let _ = ready_two.send(());
                },
                &cancel_t,
            ));
        });
        ready_two_rx
            .recv_timeout(HANG_GUARD)
            .expect("the second forward never readied");
        let fired_two = ready_log_two.lock().unwrap().clone();
        assert_eq!(fired_two.len(), 1, "{fired_two:?}");
        assert_eq!(fired_two[0].local_port, second, "the stale port was reused");
        let mut stream = connect_through(second);
        stream.write_all(b"second\n").unwrap();
        let mut got = vec![0u8; BACKEND_WORD.len()];
        stream.read_exact(&mut got).unwrap();
        assert_eq!(got, BACKEND_WORD);
        drop(stream);
        answered_two
            .recv_timeout(HANG_GUARD)
            .expect("the second backend was never asked");
        assert!(
            TcpStream::connect(("127.0.0.1", first)).is_err(),
            "the stale port {first} came back"
        );
        cancel_two.cancel();
        let out = outcome_two_rx
            .recv_timeout(HANG_GUARD)
            .expect("the second stop never returned")
            .expect("the second forward failed");
        assert!(
            matches!(
                out,
                AppOpen::Forwarded {
                    end: ForwardEnd::Stopped { .. },
                    ..
                }
            ),
            "{out:?}"
        );
        runner_two.join().unwrap();
        assert_connect_refused(second);
        // The owned copy dies with the access: this test's last holder is the original.
        let copy = access.kubeconfig_path().to_path_buf();
        drop(access);
        assert!(!copy.exists(), "the copy outlived its access");
    }

    /// The bound is real: a child that holds the port and says NOTHING is killed and
    /// reaped at it — no ready fact ever fired, and the outcome is the bound's own arm,
    /// distinct from the child's own failure.
    #[test]
    fn a_silent_child_is_killed_at_the_bound_and_never_readies() {
        let (_dir, _ctx, bin, access) = opened("silent", "127.0.0.1:1");
        let pinned = free_loopback_port(21_000).unwrap();
        let fired: Arc<Mutex<Vec<OpenReady>>> = Arc::default();
        let fired_t = Arc::clone(&fired);
        let started = Instant::now();
        let out = access
            .app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                None,
                NOT_READY_BOUND,
                &NullReporter,
                &|ready: OpenReady| fired_t.lock().unwrap().push(ready),
                &CancellationToken::new(),
            )
            .expect("the silent run failed");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        match out {
            AppOpen::Forwarded {
                local_port,
                end: ForwardEnd::NotReady { .. },
                ..
            } => assert_eq!(local_port, pinned),
            other => panic!("a silent child ended as {other:?}"),
        }
        assert!(
            fired.lock().unwrap().is_empty(),
            "a silent child readied anyway"
        );
        let pid = wait_pid(&bin.join("pf-pid"));
        assert_reaped(pid);
        assert_connect_refused(pinned);
    }

    /// Banners that never name THIS loopback listener — a LAN address, another local
    /// port, a line that is no banner — never ready the run: the bound kills the child,
    /// and nothing was ever emitted for the wrong ones.
    #[test]
    fn wrong_banners_never_ready_the_pinned_port() {
        let (_dir, _ctx, bin, access) = opened("wrong-port", "127.0.0.1:1");
        let pinned = free_loopback_port(22_000).unwrap();
        let fired: Arc<Mutex<Vec<OpenReady>>> = Arc::default();
        let fired_t = Arc::clone(&fired);
        let out = access
            .app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                None,
                NOT_READY_BOUND,
                &NullReporter,
                &|ready: OpenReady| fired_t.lock().unwrap().push(ready),
                &CancellationToken::new(),
            )
            .expect("the wrong-banner run failed");
        assert!(
            matches!(
                out,
                AppOpen::Forwarded {
                    end: ForwardEnd::NotReady { .. },
                    ..
                }
            ),
            "{out:?}"
        );
        assert!(
            fired.lock().unwrap().is_empty(),
            "a banner that was not this listener readied anyway"
        );
        let pid = wait_pid(&bin.join("pf-pid"));
        assert_reaped(pid);
        assert_connect_refused(pinned);
    }

    /// kubectl's own early failure — a nonzero exit before any banner — is the child's
    /// own end, never a ready fact, never a stop; its stderr was relayed like any output
    /// and trusted for nothing.
    #[test]
    fn an_early_exit_is_a_failure_never_a_ready_fact() {
        let (_dir, _ctx, _bin, access) = opened("early-fail", "127.0.0.1:1");
        let pinned = free_loopback_port(23_000).unwrap();
        let fired: Arc<Mutex<Vec<OpenReady>>> = Arc::default();
        let fired_t = Arc::clone(&fired);
        let out = access
            .app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                None,
                READY_BOUND,
                &NullReporter,
                &|ready: OpenReady| fired_t.lock().unwrap().push(ready),
                &CancellationToken::new(),
            )
            .expect("the early-fail run failed");
        match out {
            AppOpen::Forwarded {
                end: ForwardEnd::Failed { exit, .. },
                ..
            } => assert_eq!(exit, Some(1)),
            other => panic!("an early exit came back as {other:?}"),
        }
        assert!(fired.lock().unwrap().is_empty(), "an early exit readied");
    }

    /// The child's own end AFTER readiness is its own exit — the ready fact stands, the
    /// forward closed, and the port refuses from then on.
    #[test]
    fn a_post_ready_exit_is_the_childs_own_nonzero_end() {
        let (_dir, _ctx, bin, access) = opened("exit-after-ready", "127.0.0.1:1");
        let pinned = free_loopback_port(24_000).unwrap();
        let fired: Arc<Mutex<Vec<OpenReady>>> = Arc::default();
        let fired_t = Arc::clone(&fired);
        let out = access
            .app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                None,
                READY_BOUND,
                &NullReporter,
                &|ready: OpenReady| fired_t.lock().unwrap().push(ready),
                &CancellationToken::new(),
            )
            .expect("the post-ready run failed");
        match out {
            AppOpen::Forwarded {
                local_port,
                end: ForwardEnd::Exited { exit, .. },
                ..
            } => {
                assert_eq!(local_port, pinned);
                assert_eq!(exit, Some(7));
            }
            other => panic!("a post-ready exit came back as {other:?}"),
        }
        let fired = fired.lock().unwrap().clone();
        assert_eq!(fired.len(), 1, "{fired:?}");
        assert_eq!(fired[0].local_port, pinned);
        assert_reaped(wait_pid(&bin.join("pf-pid")));
        assert_connect_refused(pinned);
    }

    /// A pin of `0` is refused before anything is probed or launched, and a full probe
    /// window is the typed refusal — never a guess, never a made-up port.
    #[test]
    fn a_zero_pin_and_a_full_window_refuse_before_anything_is_launched() {
        let (_dir, _ctx, bin, access) = opened("serve", "127.0.0.1:1");
        let got = access
            .app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(0),
                None,
                READY_BOUND,
                &NullReporter,
                &|_: OpenReady| unreachable!("a refused run never readies"),
                &CancellationToken::new(),
            )
            .expect("a refusal is never an error");
        assert!(
            matches!(
                got,
                AppOpen::Refused {
                    why: NoOpenRead::LocalPortZero
                }
            ),
            "{got:?}"
        );
        // The whole window busy: hold LOCAL_PORT_PROBES consecutive ports and pin the
        // window's start. Step upward until an entire contiguous window binds so an
        // occupied neighbour port (e.g. a system daemon or ephemeral socket) cannot flake.
        let (start, held) = {
            let mut base = 25_000u16;
            loop {
                let mut listeners = Vec::with_capacity(LOCAL_PORT_PROBES as usize);
                let mut ok = true;
                for offset in 0..LOCAL_PORT_PROBES {
                    match TcpListener::bind(("127.0.0.1", base + offset)) {
                        Ok(l) => listeners.push(l),
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    break (base, listeners);
                }
                drop(listeners);
                base = base
                    .checked_add(LOCAL_PORT_PROBES)
                    .expect("a contiguous free loopback window");
            }
        };
        let got = access
            .app_open(
                "demo-prod",
                "acme",
                false,
                None,
                None,
                Some(start),
                None,
                READY_BOUND,
                &NullReporter,
                &|_: OpenReady| unreachable!("a refused run never readies"),
                &CancellationToken::new(),
            )
            .expect("a refusal is never an error");
        match got {
            AppOpen::Refused {
                why:
                    NoOpenRead::NoFreeLocalPort {
                        start: got_start,
                        tried,
                    },
            } => {
                assert_eq!(got_start, start);
                assert_eq!(tried, LOCAL_PORT_PROBES);
            }
            other => panic!("a full window came back as {other:?}"),
        }
        drop(held);
        // Nothing was launched by either refusal: the shim dumps its argv in the
        // port-forward branch ALONE, and the dump is absent.
        assert!(
            !bin.join("pf-argv").exists(),
            "a refused run launched a port-forward child"
        );
    }

    /// The health gate through the full operation: a not-Healthy registration refuses
    /// with the observed facts and launches NOTHING; the SAME registration with the
    /// acknowledgment of exactly the observed pair runs to a real forward — the CLI's
    /// "Continue anyway?" as a typed round-trip, ending in the cancel's Stop.
    #[test]
    fn an_unhealthy_registration_refuses_until_its_ack_matches_and_then_forwards() {
        let (_dir, _ctx, bin, access) = opened("serve", "127.0.0.1:1");
        let pinned = free_loopback_port(26_000).unwrap();
        // No acknowledgment: refused with exactly the observed pair, childless.
        let got = access
            .app_open(
                "sick",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                None,
                READY_BOUND,
                &NullReporter,
                &|_: OpenReady| unreachable!("a refused run never readies"),
                &CancellationToken::new(),
            )
            .expect("a refusal is never an error");
        assert_eq!(
            got,
            AppOpen::Refused {
                why: NoOpenRead::Unhealthy {
                    sync: Some("Synced".into()),
                    health: Some("Progressing".into()),
                }
            },
            "{got:?}"
        );
        assert!(
            !bin.join("pf-argv").exists(),
            "a refused run launched a port-forward child"
        );
        // An ack of something else (an out-of-date pair) is refused again — the ack is
        // rechecked against the fresh GET, childless again.
        let stale = crate::apps::UnhealthyAck {
            sync: Some("OutOfSync".into()),
            health: Some("Progressing".into()),
        };
        let got = access
            .app_open(
                "sick",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                Some(&stale),
                READY_BOUND,
                &NullReporter,
                &|_: OpenReady| unreachable!("a refused run never readies"),
                &CancellationToken::new(),
            )
            .expect("a refusal is never an error");
        assert!(
            matches!(
                got,
                AppOpen::Refused {
                    why: NoOpenRead::Unhealthy { .. }
                }
            ),
            "{got:?}"
        );
        assert!(
            !bin.join("pf-argv").exists(),
            "a stale ack launched a child"
        );
        // The matching acknowledgment: the SAME registration now runs to a real forward —
        // readied once, stopped by the cancel, the port refused after.
        let ack = crate::apps::UnhealthyAck {
            sync: Some("Synced".into()),
            health: Some("Progressing".into()),
        };
        let fired: Arc<Mutex<Vec<OpenReady>>> = Arc::default();
        let fired_t = Arc::clone(&fired);
        let (outcome_tx, outcome_rx) = mpsc::channel();
        let cancel = CancellationToken::new();
        let access_t = access.clone();
        let cancel_t = cancel.clone();
        let runner = std::thread::spawn(move || {
            let _ = outcome_tx.send(access_t.app_open(
                "sick",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                Some(&ack),
                READY_BOUND,
                &NullReporter,
                &|ready: OpenReady| fired_t.lock().unwrap().push(ready),
                &cancel_t,
            ));
        });
        for _ in 0..2_000 {
            if !fired.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let fired = fired.lock().unwrap().clone();
        assert_eq!(fired.len(), 1, "{fired:?}");
        assert_eq!(fired[0].local_port, pinned);
        cancel.cancel();
        let out = outcome_rx
            .recv_timeout(HANG_GUARD)
            .expect("the stop never returned")
            .expect("the acked forward failed");
        assert!(
            matches!(
                out,
                AppOpen::Forwarded {
                    end: ForwardEnd::Stopped { .. },
                    ..
                }
            ),
            "{out:?}"
        );
        runner.join().unwrap();
        let pid = wait_pid(&bin.join("pf-pid"));
        assert_reaped(pid);
        assert_connect_refused(pinned);
    }

    /// The resolution's missing-registration refusal launches nothing through the full
    /// operation: the GET answered NotFound, and the port-forward branch never ran.
    #[test]
    fn a_missing_registration_launches_no_child() {
        let (_dir, _ctx, bin, access) = opened("serve", "127.0.0.1:1");
        let pinned = free_loopback_port(27_000).unwrap();
        let got = access
            .app_open(
                "absent",
                "acme",
                false,
                None,
                None,
                Some(pinned),
                None,
                READY_BOUND,
                &NullReporter,
                &|_: OpenReady| unreachable!("a refused run never readies"),
                &CancellationToken::new(),
            )
            .expect("a refusal is never an error");
        assert!(
            matches!(
                got,
                AppOpen::Refused {
                    why: NoOpenRead::Missing
                }
            ),
            "{got:?}"
        );
        assert!(
            !bin.join("pf-argv").exists(),
            "a refused run launched a port-forward child"
        );
    }
}
