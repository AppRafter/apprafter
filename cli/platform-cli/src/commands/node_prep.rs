// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter node prep` — the idempotent umbrella that retrofits the
//! 2.16d kubelet node reservations + k3s OOM-protection AND provisions
//! host swap onto the active target's node over one k3s restart, with an
//! ATOMIC apply and a whole-step ROLLBACK (2.16g, ADR 0055).
//!
//! `node prep` supersedes the 2.16d `reserve-headroom`: it still writes
//! the same reservation `config.yaml` + `k3s.service.d/oom.conf`
//! (via [`reservation_files_script`]), but layers the swap step on top —
//! gated on k8s ≥1.34 (`NoSwap` GA) + cgroup v2 (`memory.swap.max` is
//! v2-only). The swap step is applied ATOMICALLY: on a `/readyz` timeout
//! after the k3s restart the whole step is rolled back, `failSwapOn:false`
//! removed LAST (never while swap is on), so a bad kubelet drop-in can
//! never brick the (SSH-only recoverable) node.
//!
//! Design source: `docs/superpowers/specs/2026-08-11-2.16g-node-swap-design.md`
//! decisions 1, 2, 4, 5.
//!
//! ## Structure
//!
//! - The **gate** ([`swap_eligibility`]) is a pure decision: k8s version
//!   (parsed as a SEMVER minor, numeric NOT lexical) + cgroup2fs → either
//!   `Eligible` or `Refuse(hint)`. On `<1.34` / not-cgroup2 the swap step
//!   is refused with an "upgrade k3s to ≥1.34 first" hint; reservations
//!   still apply (design decision 1, D4 — gate the STEP, not the command).
//! - The **apply** builders are pure ([`swap_dropin_write_script`]): they
//!   emit the ordered shell (drop-in → shared swap steps) from the shared
//!   `cli-providers` builders, so the retrofit and bootstrap never drift.
//! - The **rollback** is a UNIT-TESTED pure state machine ([`rollback`])
//!   driven over a mockable [`NodeOps`] trait — no node needed to test
//!   the ordering + both `swapoff` branches + the `failSwapOn:false`-last
//!   invariant (design decision 5 / Q9).
//! - **Idempotency** predicates ([`swap_already_active`],
//!   [`fstab_has_swap_entry`], [`orphan_swapfile`]) are pure functions of
//!   remote-command output (design decision D2 / P11 / Q11).

use std::time::{Duration, Instant};

use apprafter_core::node::{
    self, fstab_has_swap_entry, k8s_ge_134, orphan_swapfile, swap_already_active,
    swapfile_exists_command, NodeStatus, SshShells, READ_FSTAB_COMMAND, SWAPFILE_PATH,
    SWAPON_SHOW_COMMAND,
};
use apprafter_core::{CancellationToken, CoreError, TargetRef};
use cli_core::{CliError, Result};
use cli_providers::hetzner_cloud::user_data::{
    k3s_reservation_config, swap_enable_script, swap_kubelet_dropin, K3S_CONFIG_PATH,
    K3S_OOM_DROPIN, K3S_OOM_DROPIN_PATH, SWAP_KUBELET_DROPIN_PATH, SWAP_PROVISION_STATUS_PATH,
};
use cli_providers::hetzner_cloud::{default_ssh_identity_path, SshCommandRunner};
use cli_providers::{node_public_ips, HetznerCloudClient};
use cli_state::State;
use tracing::info;

use crate::cli::NodeAction;
use crate::commands::hcloud::hcloud_base_url;
use crate::commands::state_paths::resolve_state_paths;

/// How long to wait for the k3s API to come back after the restart
/// before declaring the retrofit failed. A single-node k3s restart
/// is typically back in ~20-30s; 180s is generous headroom.
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(180);
/// Poll interval while waiting for the API to recover.
const RECOVERY_INTERVAL: Duration = Duration::from_secs(5);

/// Retrofit swap-size cap in MiB — mirrors the private `SWAP_MAX_MIB` in
/// `cli_providers::hetzner_cloud::user_data` that [`swap_enable_script`]
/// applies internally (`min(MemTotal_MiB, 8Gi)`). We recompute the same count
/// here only for the human-readable retrofit breadcrumb (Fix 2); the actual
/// swapfile size is still owned by `swap_enable_script`.
const SWAP_MAX_MIB: u64 = 8192;

pub fn run(action: NodeAction) -> miette::Result<()> {
    match action {
        NodeAction::Prep { yes } => Ok(node_prep(yes)?),
        NodeAction::Status => status(),
    }
}

/// The outcome of the swap gate (design decision 1 / D4). Either the node
/// is eligible for the swap step, or it is refused with an actionable hint
/// — but the umbrella still applies the reservations either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwapGate {
    /// Both gates pass — the swap step may proceed. Carries the resolved
    /// `k8s_ge_134` flag (always `true` here, but carried explicitly so
    /// the drop-in builder is fed the same value the gate decided on).
    Eligible { k8s_ge_134: bool },
    /// A gate failed. Carries the human-facing hint the caller surfaces
    /// (the swap step is skipped; reservations still apply).
    Refuse { hint: String },
}

/// Decides swap eligibility from the two probed facts (design decision 1):
/// the node's kubelet version string and its cgroup filesystem type
/// (`stat -fc %T /sys/fs/cgroup`, expected `cgroup2fs`).
///
/// On k8s `<1.34` → REFUSE with an "upgrade k3s to ≥1.34 first" hint.
/// On not-cgroup2 → REFUSE with a cgroup-v2 hint. Both are the same shape:
/// the swap step is skipped, reservations still apply (D4).
pub fn swap_eligibility(kubelet_version: &str, cgroup_fs_type: &str) -> SwapGate {
    let ge = k8s_ge_134(kubelet_version);
    if !ge {
        return SwapGate::Refuse {
            hint: format!(
                "node kubelet is {} (<1.34) — the NoSwap GA gate needs Kubernetes ≥1.34. \
                 Upgrade k3s to ≥1.34 first, then re-run `apprafter node prep`. \
                 (Node reservations were still applied.)",
                kubelet_version.trim()
            ),
        };
    }
    if cgroup_fs_type.trim() != "cgroup2fs" {
        return SwapGate::Refuse {
            hint: format!(
                "node /sys/fs/cgroup is {} (not cgroup2fs) — `memory.swap.max` is a cgroup v2 \
                 only knob, so the NoSwap swap step cannot be applied. Boot the node on cgroup v2 \
                 first. (Node reservations were still applied.)",
                cgroup_fs_type.trim()
            ),
        };
    }
    SwapGate::Eligible { k8s_ge_134: ge }
}

// ===========================================================================
// Reservation retrofit script (unchanged 2.16d logic, kept verbatim).
// ===========================================================================

/// Builds the remote shell script that lands the reservation
/// `config.yaml` + OOM drop-in atomically. Pure and side-effect-free.
///
/// This is the 2.16d reservation half of the umbrella, kept verbatim: it
/// does NOT restart k3s (the umbrella batches the reservation write + the
/// swap write into a SINGLE `daemon-reload && restart k3s`, design
/// decision 2), so this builder omits the restart the old
/// `reserve-headroom` did inline — the umbrella owns the single restart.
pub fn reservation_files_script() -> String {
    let config_body = k3s_reservation_config();
    let oom_dir = std::path::Path::new(K3S_OOM_DROPIN_PATH)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("/etc/systemd/system/k3s.service.d");
    let config_dir = std::path::Path::new(K3S_CONFIG_PATH)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("/etc/rancher/k3s");

    format!(
        "set -e\n\
         mkdir -p {config_dir} {oom_dir}\n\
         cat > {config_path} <<'APPRAFTER_K3S_CFG_EOF'\n\
         {config_body}\
         APPRAFTER_K3S_CFG_EOF\n\
         cat > {oom_path} <<'APPRAFTER_K3S_OOM_EOF'\n\
         {oom_body}\
         APPRAFTER_K3S_OOM_EOF\n",
        config_dir = config_dir,
        oom_dir = oom_dir,
        config_path = K3S_CONFIG_PATH,
        config_body = config_body,
        oom_path = K3S_OOM_DROPIN_PATH,
        oom_body = K3S_OOM_DROPIN,
    )
}

/// Builds the retrofit reservation script AND the single restart, for the
/// reservations-only path (swap gate refused). This is the closest analogue
/// of the old `reserve-headroom` behaviour: write the two files + one
/// `daemon-reload && restart k3s`.
pub fn reservations_only_script() -> String {
    let mut s = reservation_files_script();
    s.push_str("systemctl daemon-reload\n");
    s.push_str("systemctl restart k3s\n");
    s
}

/// Builds the shell that OVERWRITES the [`SWAP_PROVISION_STATUS_PATH`]
/// breadcrumb with `state` for the RETROFIT path (`apprafter node prep`).
/// The bootstrap/cloud-init path drops this breadcrumb itself
/// ([`build_bootstrap_swap_script`]), but the retrofit never did — so a
/// retrofitted node reported `provision: unknown` on `node status`.
///
/// Mirrors the bootstrap breadcrumb writes: ensure the dir, then a single
/// `echo … > path`, and BEST-EFFORT (`2>/dev/null || true`) so a breadcrumb
/// failure never fails the prep. Pure so the shape is unit-testable.
pub fn provision_breadcrumb_write_script(state: &str) -> String {
    format!(
        "mkdir -p /var/lib/apprafter 2>/dev/null || true; \
         echo \"{state}\" > {SWAP_PROVISION_STATUS_PATH} 2>/dev/null || true"
    )
}

// ===========================================================================
// Swap apply — the drop-in write (Option A) + shared swap steps.
// ===========================================================================

/// Undocumented fault-injection hook: `APPRAFTER_NODE_SWAP_FORCE_INVALID_DROPIN`
/// (set to ANY value, including empty). When present, the apply path writes a
/// syntactically-INVALID `KubeletConfiguration` drop-in instead of the valid
/// one, so the k3s restart FAILS → the `/readyz` poll times out → the existing
/// whole-step rollback fires. It exists ONLY to make the walk's STEP 6 (the
/// rollback safety net) executable on a live node (design decision 5 / Q1); it
/// is intentionally NOT surfaced in `--help`, exactly like
/// [`SKIP_NODE_SWAP_ENV`](cli_providers::hetzner_cloud::SKIP_NODE_SWAP_ENV).
pub const FORCE_INVALID_DROPIN_ENV: &str = "APPRAFTER_NODE_SWAP_FORCE_INVALID_DROPIN";

/// `true` when the [`FORCE_INVALID_DROPIN_ENV`] fault hook is set (any value).
fn force_invalid_dropin() -> bool {
    std::env::var_os(FORCE_INVALID_DROPIN_ENV).is_some()
}

/// A deliberately-BROKEN kubelet drop-in body used ONLY by the
/// [`FORCE_INVALID_DROPIN_ENV`] fault hook. The `apiVersion` is bogus so the
/// kubelet rejects the config and k3s fails to come back up — driving the
/// `/readyz` timeout that the whole-step rollback recovers from. It keeps the
/// `kind: KubeletConfiguration` so it lands in the same code path, but its
/// group/version is nonexistent and it carries an unparseable field.
fn invalid_swap_kubelet_dropin() -> String {
    // A nonexistent apiVersion group + a field that is not a valid kubelet
    // config key — the kubelet's strict decoder refuses both.
    "apiVersion: apprafter.invalid/v0\n\
     kind: KubeletConfiguration\n\
     thisFieldDoesNotExist: {{{not-yaml\n"
        .to_string()
}

/// The drop-in body the apply path writes — the valid
/// [`swap_kubelet_dropin`], UNLESS `force_invalid` forces the invalid body
/// (walk STEP 6, Q1). Pure over its `force_invalid` input so the fault path is
/// unit-testable without touching the environment.
fn swap_dropin_body(k8s_ge_134: bool, force_invalid: bool) -> String {
    if force_invalid {
        invalid_swap_kubelet_dropin()
    } else {
        swap_kubelet_dropin(k8s_ge_134)
    }
}

/// Wraps a drop-in `body` in the Option-A write script (mkdir + quoted-heredoc
/// `cat >` into [`SWAP_KUBELET_DROPIN_PATH`]).
fn dropin_write_script_for_body(body: &str) -> String {
    format!(
        "set -e\n\
         mkdir -p \"$(dirname {path})\"\n\
         cat > {path} <<'APPRAFTER_KUBELET_EOF'\n\
         {body}\
         APPRAFTER_KUBELET_EOF\n",
        path = SWAP_KUBELET_DROPIN_PATH,
        body = body,
    )
}

/// Builds the remote script that writes the VALID Option-A kubelet swap drop-in
/// (design decision 2). `failSwapOn:false` is UNCONDITIONAL; `swapBehavior:
/// NoSwap` only on `k8s_ge_134`. Written FIRST in the apply order so a
/// swap-active-in-fstab / kubelet-refuses-start brick window never opens.
///
/// This does NOT swapon anything itself — it only lands the drop-in file. It is
/// ALWAYS the valid body — the [`FORCE_INVALID_DROPIN_ENV`] fault hook only
/// perturbs the INITIAL apply write ([`swap_dropin_write_script_apply`]); the
/// rollback's rewrite MUST stay valid so recovery works, so it goes through
/// this builder.
pub fn swap_dropin_write_script(k8s_ge_134: bool) -> String {
    dropin_write_script_for_body(&swap_dropin_body(k8s_ge_134, false))
}

/// The INITIAL-apply drop-in write. Identical to [`swap_dropin_write_script`]
/// EXCEPT that it honours the undocumented [`FORCE_INVALID_DROPIN_ENV`] fault
/// hook: when set, it writes a deliberately-invalid body so the k3s restart
/// fails and the whole-step rollback fires (walk STEP 6 rollback e2e, Q1). Only
/// the first write of the apply path uses this — the rollback rewrite does not.
pub fn swap_dropin_write_script_apply(k8s_ge_134: bool) -> String {
    dropin_write_script_for_body(&swap_dropin_body(k8s_ge_134, force_invalid_dropin()))
}

// ===========================================================================
// NodeOps — the SSH side-effect seam. Mockable so the rollback state
// machine + both branches are UNIT-TESTED with no node (design decision 5).
// ===========================================================================

/// The mockable side-effect seam for `node prep`: every operation that
/// touches the remote node goes through this trait so the rollback state
/// machine (and its `swapoff`-ok / `swapoff`-fail branches) can be
/// exhaustively UNIT-TESTED against a mock, no node required (design
/// decision 5 / Q9).
///
/// Each method returns `Result<()>` — an `Err` is a remote failure the
/// state machine must react to (e.g. a failed `swapoff` short-circuits the
/// `rm /swapfile`). The real implementation ([`SshNodeOps`]) drives an
/// [`SshCommandRunner`]; tests drive an in-memory recorder.
pub trait NodeOps {
    /// Rewrite the kubelet swap drop-in to `swap_kubelet_dropin(k8s_ge_134)`
    /// — i.e. remove ONLY `swapBehavior` (pass `false`) while KEEPING
    /// `failSwapOn:false`, or the full drop-in (pass `true`).
    fn write_swap_dropin(&mut self, k8s_ge_134: bool) -> Result<()>;

    /// Delete the kubelet swap drop-in file entirely (removes the LAST
    /// `failSwapOn:false` — only ever called after `swapoff` succeeded).
    fn remove_swap_dropin(&mut self) -> Result<()>;

    /// `swapoff /swapfile`, WITH A TIMEOUT (design decision 5 / P8 —
    /// `swapoff` can hang or `ENOMEM` under the very pressure that
    /// triggered the rollback). An `Err` means it failed/timed out.
    fn swapoff_with_timeout(&mut self) -> Result<()>;

    /// Remove the fstab swap entry AND the swappiness sysctl drop-in.
    fn remove_fstab_and_sysctl(&mut self) -> Result<()>;

    /// `daemon-reload && restart k3s`, then poll `/readyz` until the API
    /// is back or the recovery timeout elapses. `Err` on timeout.
    fn restart_k3s_and_wait(&mut self) -> Result<()>;

    /// `rm -f /swapfile` — only reachable once `swapoff` succeeded.
    fn remove_swapfile(&mut self) -> Result<()>;

    /// Emit a loud operator-facing runbook line (the `swapoff`-failed
    /// escape hatch: swap + `failSwapOn:false` are LEFT in place, the
    /// swapfile is NOT removed).
    fn emit_runbook(&mut self, message: &str) -> Result<()>;
}

/// The loud runbook line emitted when `swapoff` fails during rollback and
/// swap must be LEFT active. It deliberately names operator-mediated
/// workload rolls and NEVER a raw `kubectl delete` of a stateful backend
/// pod (design decision 4 / P5 — deleting a CNPG primary = failover +
/// unclean shutdown).
pub const SWAPOFF_FAILED_RUNBOOK: &str = "\
apprafter: ROLLBACK PARTIAL — `swapoff /swapfile` failed (likely under memory pressure). \
Swap is LEFT ACTIVE and the kubelet drop-in KEEPS `failSwapOn:false` (removing it now while \
swap is on would brick the kubelet on restart). /swapfile was NOT removed. \
To finish by hand once the node has headroom: `swapoff /swapfile && rm -f /swapfile`, then \
remove the fstab entry. To roll workloads off swap WITHOUT deleting stateful pods: annotate \
CNPG clusters `cnpg.io/restart` (or `kubectl cnpg restart <cluster>`), use the Dragonfly \
operator's restart path, and `kubectl rollout restart deployment <name>` for app Deployments. \
NEVER `kubectl delete pod` a CNPG or Dragonfly pod.";

/// The concrete [`NodeOps`] backed by an [`SshCommandRunner`]. Every method
/// builds a small remote command and runs it over SSH (the `restart` one
/// also drives the `/readyz` poll loop).
pub struct SshNodeOps<'a> {
    runner: &'a SshCommandRunner,
    host: &'a str,
}

impl<'a> SshNodeOps<'a> {
    pub fn new(runner: &'a SshCommandRunner, host: &'a str) -> Self {
        Self { runner, host }
    }
}

/// The single `daemon-reload && restart k3s` the umbrella (and the rollback)
/// issue. One const so the retrofit and the rollback can never drift into
/// restarting k3s two different ways.
const RESTART_K3S_COMMAND: &str = "systemctl daemon-reload && systemctl restart k3s";

/// Remote command that deletes the kubelet swap drop-in ENTIRELY — this is
/// what removes the last `failSwapOn:false`, so it is only ever issued after
/// a successful `swapoff`. Extracted from [`SshNodeOps`] (whose methods are
/// pure SSH IO) so the command shape is testable without a node.
fn remove_dropin_command() -> String {
    format!("rm -f {SWAP_KUBELET_DROPIN_PATH}")
}

/// Remote `swapoff`, CAPPED BY `timeout` (design decision 5 / P8): `swapoff`
/// can hang or `ENOMEM` under the very memory pressure that triggered the
/// rollback, and an unbounded hang would strand the rollback mid-flight. The
/// cap makes the failure surface as a non-zero exit (124) instead.
/// Extracted from [`SshNodeOps`] so the cap is unit-testable.
fn swapoff_command() -> String {
    format!("timeout 60 swapoff {SWAPFILE_PATH}")
}

/// Remote command that un-persists swap: delete the exact fstab line + the
/// swappiness drop-in. Extracted from [`SshNodeOps`] so the two halves — the
/// fstab line MUST go (a surviving `sw,nofail` silently reactivates swap on
/// the next boot, undoing the rollback) and the sysctl removal must tolerate
/// an absent file — are pinned without a node.
fn remove_fstab_and_sysctl_command() -> String {
    // `sed -i` with an anchored pattern; `rm -f` tolerates an absent file.
    format!(
        "sed -i '\\#^{SWAPFILE_PATH} #d' /etc/fstab; \
         rm -f /etc/sysctl.d/99-apprafter-swap.conf"
    )
}

/// Remote command that deletes the swapfile itself.
fn remove_swapfile_command() -> String {
    format!("rm -f {SWAPFILE_PATH}")
}

/// Remote command that writes `message` into the NODE's journal. Extracted
/// from [`SshNodeOps::emit_runbook`] so the quoting is testable: the runbook
/// text carries backticks, quotes and slashes, and an unescaped `'` would
/// terminate the argument early and truncate (or worse, split) the line the
/// operator is meant to read.
fn logger_command(message: &str) -> String {
    format!(
        "logger -t apprafter-node-prep {}",
        shell_single_quote(message)
    )
}

impl NodeOps for SshNodeOps<'_> {
    fn write_swap_dropin(&mut self, k8s_ge_134: bool) -> Result<()> {
        self.runner
            .run(self.host, &swap_dropin_write_script(k8s_ge_134))
            .map(|_| ())
    }

    fn remove_swap_dropin(&mut self) -> Result<()> {
        self.runner
            .run(self.host, &remove_dropin_command())
            .map(|_| ())
    }

    fn swapoff_with_timeout(&mut self) -> Result<()> {
        self.runner.run(self.host, &swapoff_command()).map(|_| ())
    }

    fn remove_fstab_and_sysctl(&mut self) -> Result<()> {
        self.runner
            .run(self.host, &remove_fstab_and_sysctl_command())
            .map(|_| ())
    }

    fn restart_k3s_and_wait(&mut self) -> Result<()> {
        self.runner.run(self.host, RESTART_K3S_COMMAND)?;
        wait_for_recovery(self.runner, self.host)
    }

    fn remove_swapfile(&mut self) -> Result<()> {
        self.runner
            .run(self.host, &remove_swapfile_command())
            .map(|_| ())
    }

    fn emit_runbook(&mut self, message: &str) -> Result<()> {
        // Echo the runbook line locally AND onto the NODE's journal (so the
        // operator finds it) — the node write is best-effort.
        eprintln!("{message}");
        let _ = self.runner.run(self.host, &logger_command(message));
        Ok(())
    }
}

/// Minimal POSIX single-quote escaper for embedding a message in a remote
/// `logger '<msg>'` argv slot.
fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

// ===========================================================================
// Rollback — the UNIT-TESTED pure state machine (design decision 5 / Q9).
// ===========================================================================

/// The outcome of a whole-step rollback, distinguishing the two branches
/// so the caller (and the tests) can assert which path ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackOutcome {
    /// `swapoff` succeeded: swap is off, the drop-in (incl.
    /// `failSwapOn:false`) is fully removed, and `/swapfile` was deleted.
    Recovered,
    /// `swapoff` FAILED: swap + `failSwapOn:false` are LEFT in place, the
    /// runbook line was emitted, and `/swapfile` was NOT removed.
    SwapoffFailedSwapLeft,
}

/// The whole-step rollback state machine (design decision 5). Pure over a
/// [`NodeOps`]: no SSH, no node — the ordering + both `swapoff` branches +
/// the `failSwapOn:false`-LAST invariant are exhaustively unit-testable.
///
/// Sequence:
/// 1. Rewrite the drop-in to remove ONLY `swapBehavior`, KEEPING
///    `failSwapOn:false` (`write_swap_dropin(false)`). This is why a bad
///    `swapBehavior` is undone without ever, at any intermediate step,
///    running the node with swap on and `failSwapOn:true`.
/// 2. `swapoff` WITH a timeout.
/// 3. Remove the fstab entry + swappiness sysctl.
/// 4. Restart k3s + poll `/readyz` (get the API back).
/// 5. **Only if `swapoff` succeeded:** remove the REST of the drop-in
///    (deletes the LAST `failSwapOn:false`) + `rm /swapfile`.
///    **If `swapoff` failed:** LEAVE swap + `failSwapOn:false`, emit the
///    loud runbook line — `rm /swapfile` is UNREACHABLE.
///
/// The invariant — `failSwapOn:false` is removed LAST and NEVER while swap
/// is on — is structural: `remove_swap_dropin()` is called only on the
/// `swapoff`-ok branch, strictly after `swapoff_with_timeout()` returned
/// `Ok`.
pub fn rollback<N: NodeOps>(ops: &mut N) -> Result<RollbackOutcome> {
    // (1) Remove ONLY swapBehavior; KEEP failSwapOn:false.
    ops.write_swap_dropin(false)?;

    // (2) swapoff with timeout — remember whether it succeeded; a failure
    // is NOT propagated here (it drives the branch, it does not abort).
    let swapoff_ok = ops.swapoff_with_timeout().is_ok();

    // (3) Remove fstab + sysctl regardless (the fstab entry must not
    // survive a rollback — `sw,nofail` would silently reactivate on the
    // next boot).
    ops.remove_fstab_and_sysctl()?;

    // (4) Restart + poll to get the API back.
    ops.restart_k3s_and_wait()?;

    if swapoff_ok {
        // (5a) Swap is off → it is now SAFE to remove the last
        // `failSwapOn:false`, then delete the swapfile.
        ops.remove_swap_dropin()?;
        ops.remove_swapfile()?;
        Ok(RollbackOutcome::Recovered)
    } else {
        // (5b) Swap is STILL ON → leaving `failSwapOn:false` in place is
        // MANDATORY (removing it now bricks the kubelet on next restart).
        // `rm /swapfile` is unreachable. Emit the loud runbook.
        ops.emit_runbook(SWAPOFF_FAILED_RUNBOOK)?;
        Ok(RollbackOutcome::SwapoffFailedSwapLeft)
    }
}

// ===========================================================================
// Umbrella entry — SSH orchestration wrapping the pure pieces.
// ===========================================================================

/// The `apprafter node prep` umbrella. SSHes the active target's node,
/// applies the reservations + (when eligible) host swap over ONE k3s
/// restart, atomically, with a whole-step rollback on a `/readyz` timeout.
///
/// This is the SSH-orchestration wrapper; every decision it makes lives in
/// a pure, unit-tested helper above ([`swap_eligibility`], the idempotency
/// predicates, [`rollback`]). Not wired into `cli.rs` yet (Task 6); exposed
/// for [`run`] to dispatch.
/// The error both `node prep` and `node status` raise when the active target
/// has no provisioned server. Extracted (and shared by the two IO entries,
/// which carried byte-identical copies) so the remedy stays one string.
fn no_provisioned_server_error() -> CliError {
    CliError::Other("no provisioned server for the active target — run `apprafter up` first".into())
}

/// The error both `node prep` and `node status` raise when the node exists but
/// has not been given a public IPv4 yet. Shared for the same reason as
/// [`no_provisioned_server_error`].
fn no_public_ipv4_error() -> CliError {
    CliError::Other("the active target's node has no public IPv4 yet — wait for cloud-init".into())
}

/// The refusal `node prep` raises when it would have to prompt but stdin is
/// not a TTY. Extracted so the remedy — the flag that makes the command
/// scriptable — is pinned; a prompt written to a non-TTY would hang CI.
fn non_interactive_error() -> CliError {
    CliError::Other("non-interactive shell — pass `--yes` to skip the confirmation prompt".into())
}

/// The consent text shown before the (disruptive) k3s restart. Extracted so
/// the disclosure is testable: this is the operator's ONLY warning that the
/// API goes away for ~30s, and it must name the host it is about to touch —
/// with several targets configured, an unnamed prompt is a footgun.
fn prep_confirmation_message(host: &str) -> String {
    format!(
        "This restarts k3s on {host} (~30s, API briefly unavailable) to apply node \
         reservations (system-reserved=1500Mi, kube-reserved, eviction-hard) and — when the \
         node is eligible (k8s ≥1.34 + cgroup v2) — provision host swap (NoSwap for pods)."
    )
}

/// The error raised when the gate REFUSED the swap step. Design decision 1 /
/// N6: the reservations DID apply, but the skip is surfaced as a non-zero exit
/// carrying the gate's hint — never a silent success, which would let an
/// operator believe swap is on when it is not.
fn swap_step_skipped_error(hint: &str) -> CliError {
    CliError::Other(format!("swap step skipped: {hint}"))
}

pub fn node_prep(yes: bool) -> Result<()> {
    info!(yes, "node prep invoked");

    let resolved = resolve_state_paths(None)?;
    let paths = resolved.paths;
    let state = State::load_or_default(&paths)?;

    let Some(server_id) = state.hetzner_cloud.as_ref().map(|h| h.server_id) else {
        return Err(no_provisioned_server_error());
    };

    let token = crate::token::hetzner_token(None)?;
    let client = HetznerCloudClient::new(hcloud_base_url(), token);
    let (v4, _v6) = node_public_ips(&client, server_id)?;
    let host = v4.ok_or_else(no_public_ipv4_error)?;

    if !yes {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            return Err(non_interactive_error());
        }
        println!("{}", prep_confirmation_message(&host));
        let confirmed = inquire::Confirm::new("Continue?")
            .with_default(false)
            .prompt()
            .map_err(|e| CliError::Other(format!("confirmation prompt: {e}")))?;
        if !confirmed {
            println!("Cancelled.");
            return Ok(());
        }
    }

    let runner = SshCommandRunner::new(default_ssh_identity_path(), paths.known_hosts_file());

    // Probe the gate facts off the live node.
    let kubelet_version = probe_kubelet_version(&runner, &host)?;
    let cgroup_fs = runner
        .run(&host, "stat -fc %T /sys/fs/cgroup")
        .unwrap_or_default();

    match swap_eligibility(&kubelet_version, &cgroup_fs) {
        SwapGate::Refuse { hint } => {
            // Reservations still apply; the swap STEP is refused (D4).
            println!("Applying node reservations on {host} over SSH…");
            runner.run(&host, &reservations_only_script())?;
            println!("Config + OOM drop-in written; k3s restarting. Waiting for the API…");
            wait_for_recovery(&runner, &host)?;
            println!("✓ Node reservations applied and the k3s API is back.");
            // The swap step was refused — surface the hint as an Err so the
            // exit code is non-zero and the reason is loud (design decision
            // 1 / N6: never silently skip).
            Err(swap_step_skipped_error(&hint))
        }
        SwapGate::Eligible { k8s_ge_134 } => apply_eligible(&runner, &host, k8s_ge_134),
    }
}

/// What the apply path must do about whatever swap state is already on the
/// node (design decision D2 / Q11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreApplyPlan {
    /// Swap is active AND persisted in fstab — a re-run is a near no-op; the
    /// reservations + drop-in are still refreshed (cheap, idempotent).
    AlreadyProvisioned,
    /// `/swapfile` is an orphan remnant — remove it before re-provisioning so
    /// the fresh `dd` starts clean rather than writing over a live-but-
    /// unlisted file.
    RemoveOrphan,
    /// Nothing in the way — provision from scratch.
    FreshProvision,
}

/// Decides the [`PreApplyPlan`] from the three probed facts. Extracted from
/// [`apply_eligible`] (which is otherwise SSH IO) so the ORDER is pinned:
/// `AlreadyProvisioned` is checked FIRST, because an active-and-persisted
/// swapfile also satisfies "exists on disk", and misreading it as an orphan
/// would `swapoff` + `rm` a perfectly healthy node's live swap.
fn pre_apply_plan(swapon_show: &str, fstab: &str, swapfile_exists: bool) -> PreApplyPlan {
    if swap_already_active(swapon_show) && fstab_has_swap_entry(fstab) {
        PreApplyPlan::AlreadyProvisioned
    } else if orphan_swapfile(swapfile_exists, swapon_show, fstab) {
        PreApplyPlan::RemoveOrphan
    } else {
        PreApplyPlan::FreshProvision
    }
}

/// The remote command that clears an orphan swapfile. The `swapoff` is
/// BEST-EFFORT (`2>/dev/null`, no `&&`) because an orphan is by definition not
/// active — the `rm` must still run when `swapoff` errors, or the orphan
/// survives and the fresh `dd` writes over it.
fn orphan_cleanup_command() -> String {
    format!("swapoff {SWAPFILE_PATH} 2>/dev/null; rm -f {SWAPFILE_PATH}")
}

/// The line shown when a re-run finds the node already fully provisioned. It
/// must say the run is a REFRESH, not a fresh provision — an operator who sees
/// the generic "applying…" line on a healthy node has no way to tell that the
/// idempotency probes fired.
fn already_provisioned_notice(host: &str) -> String {
    format!("Swap already active and persisted; refreshing reservations + drop-in on {host}…")
}

/// The warning shown before an orphan is removed. Extracted so the notice is
/// testable: removing a file on the operator's node must never be silent, and
/// the line has to say WHICH file on WHICH host.
fn orphan_notice(host: &str) -> String {
    format!(
        "⚠ Found an orphan {SWAPFILE_PATH} on {host} (present but not active and not in \
         fstab) — removing it before a clean re-provision."
    )
}

/// The retrofit breadcrumb's swap size in MiB — mirrors the `min(MemTotal_MiB,
/// 8Gi)` cap [`swap_enable_script`] applies internally (Fix 2). Extracted from
/// [`apply_eligible`] so the cap is pinned: `node status` reads this number
/// back, and an uncapped one would claim a 32 GiB swapfile on a 32 GiB node
/// that actually only got 8 GiB.
fn retrofit_swap_count_mib(mem_total_kib: u64) -> u64 {
    (mem_total_kib / 1024).min(SWAP_MAX_MIB)
}

/// The eligible apply path: write reservations + the swap drop-in + the
/// swap steps, batched into ONE `daemon-reload && restart k3s`, then poll
/// `/readyz`; on timeout, run the whole-step [`rollback`].
fn apply_eligible(runner: &SshCommandRunner, host: &str, k8s_ge_134: bool) -> Result<()> {
    // --- Idempotency probes (design decision D2 / Q11). ---
    let swapon_show = runner.run(host, SWAPON_SHOW_COMMAND).unwrap_or_default();
    let fstab = runner.run(host, READ_FSTAB_COMMAND).unwrap_or_default();
    let swapfile_exists = runner.run(host, &swapfile_exists_command()).is_ok();

    match pre_apply_plan(&swapon_show, &fstab, swapfile_exists) {
        PreApplyPlan::AlreadyProvisioned => {
            println!("{}", already_provisioned_notice(host));
        }
        PreApplyPlan::RemoveOrphan => {
            println!("{}", orphan_notice(host));
            runner.run(host, &orphan_cleanup_command())?;
        }
        PreApplyPlan::FreshProvision => {}
    }

    println!("Applying node reservations + host swap on {host} over SSH…");

    // (1) Reservations (files only — the umbrella owns the single restart).
    runner.run(host, &reservation_files_script())?;
    // (2) Swap drop-in FIRST (failSwapOn:false unconditional; NoSwap ≥1.34).
    //     The `_apply` variant honours the undocumented FORCE_INVALID_DROPIN_ENV
    //     fault hook (walk STEP 6 rollback e2e); the rollback rewrite below
    //     stays valid so recovery works.
    runner.run(host, &swap_dropin_write_script_apply(k8s_ge_134))?;
    // (3) The shared swap steps (swappiness → dd → mkswap → swapon → inline
    //     cgroup swap.max=0 → fstab). Read MemTotal off the node first so
    //     the shared retrofit builder can pin the count.
    let mem_total_kib = probe_mem_total_kib(runner, host)?;
    // The retrofit breadcrumb size mirrors `swap_enable_script`'s internal
    // `min(MemTotal_MiB, 8Gi)` count (Fix 2) — recomputed here only for the
    // human-readable status line, not to drive the swapfile size.
    let swap_count_mib = retrofit_swap_count_mib(mem_total_kib);
    let swap_steps = swap_enable_script(
        mem_total_kib,
        k8s_ge_134,
        true, // cgroup2 already gated above
    )
    .ok_or_else(swap_builder_none_error)?;
    runner.run(host, &swap_steps)?;

    // (4) Single daemon-reload && restart k3s → /readyz poll.
    println!("k3s restarting to pick up the swap drop-in. Waiting for the API to recover…");
    runner.run(host, RESTART_K3S_COMMAND)?;

    match wait_for_recovery(runner, host) {
        Ok(()) => {
            println!("✓ Node reservations + host swap applied and the k3s API is back.");
            println!("  swap active (NoSwap for pods), swappiness=10, fstab sw,nofail.");
            // Drop the retrofit provision breadcrumb so `node status` shows
            // `applied (retrofit)` instead of `unknown` (Fix 2). Best-effort.
            let _ = runner.run(
                host,
                &provision_breadcrumb_write_script(&applied_breadcrumb_state(swap_count_mib)),
            );
            Ok(())
        }
        Err(recovery_err) => {
            // ATOMIC: the k3s API did not come back → the whole swap step is
            // rolled back (design decision 5), `failSwapOn:false` removed LAST.
            eprintln!("{}", recovery_failed_notice(&recovery_err.to_string()));
            let mut ops = SshNodeOps::new(runner, host);
            match rollback(&mut ops)? {
                RollbackOutcome::Recovered => {
                    // Overwrite the breadcrumb so a rolled-back node does not
                    // show a stale `applied` (Fix 2). Best-effort.
                    let _ = runner.run(
                        host,
                        &provision_breadcrumb_write_script(ROLLED_BACK_BREADCRUMB),
                    );
                    Err(rollback_recovered_error(&recovery_err.to_string()))
                }
                RollbackOutcome::SwapoffFailedSwapLeft => {
                    // Swap could NOT be turned off — the breadcrumb must say so
                    // (consistent with the runbook: swap left active) (Fix 2).
                    let _ = runner.run(
                        host,
                        &provision_breadcrumb_write_script(ROLLED_BACK_PARTIAL_BREADCRUMB),
                    );
                    Err(rollback_partial_error(&recovery_err.to_string()))
                }
            }
        }
    }
}

/// The error raised if the shared swap builder declines AFTER the eligibility
/// gate passed. That combination is a contradiction between two pieces of the
/// same decision, so it is labelled `internal:` — it is a bug report, not
/// something an operator can act on.
fn swap_builder_none_error() -> CliError {
    CliError::Other(
        "internal: swap builder returned None despite passing the eligibility gate".into(),
    )
}

/// The breadcrumb an APPLIED retrofit leaves. `node status` classifies off
/// this line, so the `applied` prefix is load-bearing.
fn applied_breadcrumb_state(swap_count_mib: u64) -> String {
    format!("applied (retrofit): swap {swap_count_mib} MiB")
}

/// The breadcrumb a CLEANLY rolled-back node is left with. It must NOT read as
/// an `applied…` state — `node status` would otherwise report swap as provisioned
/// on a node that has none.
const ROLLED_BACK_BREADCRUMB: &str = "rolled-back: swap removed";

/// The breadcrumb a PARTIALLY rolled-back node is left with (`swapoff` failed,
/// swap is still on). Distinct from [`ROLLED_BACK_BREADCRUMB`] because the two
/// need different operator follow-up.
const ROLLED_BACK_PARTIAL_BREADCRUMB: &str = "rolled-back-partial: swap left active";

/// The stderr notice printed the moment recovery fails, BEFORE the rollback
/// runs. Extracted so it is pinned that the operator is told the rollback is
/// starting — a silent multi-minute rollback looks like a hang on the exact
/// command that just took their API away.
fn recovery_failed_notice(recovery_err: &str) -> String {
    format!(
        "✗ k3s did not recover after the swap apply ({recovery_err}). \
         Rolling the whole swap step back…"
    )
}

/// The error returned after a CLEAN whole-step rollback. It reports what was
/// undone AND keeps the original recovery error — the rollback succeeding does
/// not make the apply a success, so this is still an `Err`.
fn rollback_recovered_error(recovery_err: &str) -> CliError {
    CliError::Other(format!(
        "swap apply failed and was rolled back cleanly (swap removed, kubelet \
         drop-in removed, /swapfile deleted, k3s recovered). Original error: \
         {recovery_err}"
    ))
}

/// The error returned when the rollback could NOT `swapoff`. It must say that
/// swap and `failSwapOn:false` were LEFT in place and point at the runbook
/// line — the node is in a deliberately-not-cleaned state and the operator has
/// manual work to do.
fn rollback_partial_error(recovery_err: &str) -> CliError {
    CliError::Other(format!(
        "swap apply failed; rollback could NOT swapoff (swap + failSwapOn:false \
         left in place, /swapfile kept — see the runbook line above). Original \
         error: {recovery_err}"
    ))
}

/// Reads the node's kubelet version via `kubectl get node … jsonpath`. The
/// node-local `k3s kubectl` needs no external creds. Design decision 1 (P3):
/// the kubeletVersion (not `configz`) answers "would swapBehavior be
/// accepted".
fn probe_kubelet_version(runner: &SshCommandRunner, host: &str) -> Result<String> {
    // `-o jsonpath` over the single node. `$(hostname)` resolves the node
    // name on the node itself; k3s uses the hostname as the node name.
    let out = runner.run(host, KUBELET_VERSION_PROBE_COMMAND)?;
    parse_kubelet_version_output(&out)
}

/// The node-local command that reads the kubelet version. `$(hostname)` is the
/// k3s node name, resolved ON the node, and `k3s kubectl` is cluster-admin
/// there — so this probe needs no external credentials.
const KUBELET_VERSION_PROBE_COMMAND: &str = "k3s kubectl get node \"$(hostname)\" \
     -o jsonpath='{.status.nodeInfo.kubeletVersion}'";

/// Turns the kubelet-version jsonpath output into the version string.
/// Extracted from [`probe_kubelet_version`] so the EMPTY case is testable: a
/// `jsonpath` miss exits ZERO with empty stdout, and an empty version would
/// flow into [`k8s_ge_134`] as `false` and silently REFUSE the swap step with
/// a nonsense "<1.34" hint instead of reporting that the probe failed.
fn parse_kubelet_version_output(out: &str) -> Result<String> {
    let v = out.trim().to_string();
    if v.is_empty() {
        return Err(CliError::Other(
            "could not read the node's kubeletVersion (empty jsonpath result)".into(),
        ));
    }
    Ok(v)
}

/// Reads `MemTotal` (KiB) from `/proc/meminfo` on the node — the retrofit
/// pins the swap count at build time from this (design decision 2 / P13).
fn probe_mem_total_kib(runner: &SshCommandRunner, host: &str) -> Result<u64> {
    let out = runner.run(host, "awk '/^MemTotal:/ {print $2}' /proc/meminfo")?;
    parse_mem_total_kib(&out)
}

/// Parses the `awk` MemTotal output into KiB. Extracted from
/// [`probe_mem_total_kib`] so the failure is testable and LOUD: a
/// silently-zero MemTotal would size the swapfile at 0 MiB, and the error must
/// quote what was actually read so an operator can see what the node said.
fn parse_mem_total_kib(out: &str) -> Result<u64> {
    out.trim().parse::<u64>().map_err(|e| {
        CliError::Other(format!(
            "could not parse MemTotal from /proc/meminfo ('{}'): {e}",
            out.trim()
        ))
    })
}

/// Polls the node until `k3s kubectl get --raw=/readyz` succeeds or the
/// timeout elapses.
fn wait_for_recovery(runner: &SshCommandRunner, host: &str) -> Result<()> {
    wait_for_recovery_with(
        || runner.run(host, recovery_probe_command()),
        RECOVERY_TIMEOUT,
        RECOVERY_INTERVAL,
    )
}

/// The recovery poll loop, over an injectable probe + clock budget. Extracted
/// from [`wait_for_recovery`] so the loop is unit-testable in milliseconds
/// instead of the 180s the real one budgets. Three things it pins:
///
/// - A probe that succeeds on the FIRST attempt returns immediately and never
///   sleeps — the happy path must not pay the poll interval.
/// - A probe that succeeds LATER still returns `Ok`; a transient failure while
///   k3s is coming back is expected, not fatal.
/// - The deadline is checked AFTER a failed probe, so the node is always
///   probed at least once, and the timeout error carries the attempt count and
///   the LAST probe error (the only diagnostic an operator gets for a node
///   that never came back).
fn wait_for_recovery_with<F>(mut probe: F, timeout: Duration, interval: Duration) -> Result<()>
where
    F: FnMut() -> Result<String>,
{
    let deadline = Instant::now() + timeout;
    let mut last_err;
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        match probe() {
            Ok(_) => return Ok(()),
            Err(e) => last_err = e.to_string(),
        }
        if Instant::now() >= deadline {
            return Err(recovery_timeout_error(timeout, attempt, &last_err));
        }
        std::thread::sleep(interval);
    }
}

/// The timeout error [`wait_for_recovery_with`] returns.
fn recovery_timeout_error(timeout: Duration, attempts: u32, last_err: &str) -> CliError {
    CliError::Other(format!(
        "k3s API did not recover within {}s after restart ({attempts} attempts). \
         Last probe error: {last_err}",
        timeout.as_secs()
    ))
}

/// Remote command that succeeds once BOTH the k3s apiserver AND the kubelet
/// are serving again. `/readyz` alone is only the APISERVER's readiness — in
/// k3s it stays green even when the kubelet rejected the swap drop-in (the
/// exact failure the whole-step rollback guards against: a bad drop-in bricks
/// the kubelet while the control plane keeps serving `/readyz`). So ALSO
/// require the kubelet to answer through the apiserver node-proxy: on a bad
/// drop-in the kubelet never serves `configz`, this fails for the whole
/// [`RECOVERY_TIMEOUT`], and [`wait_for_recovery`] returns `Err` → the whole-
/// step rollback fires. Walk STEP6 proved `/readyz`-only false-reported
/// "recovered" while the kubelet was down and NO rollback ran. `$(hostname)`
/// is the k3s node name (resolved on the node); the node-local `k3s kubectl`
/// is cluster-admin so `nodes/proxy` is permitted.
fn recovery_probe_command() -> &'static str {
    "k3s kubectl get --raw='/readyz' >/dev/null && \
     k3s kubectl get --raw=\"/api/v1/nodes/$(hostname)/proxy/configz\" >/dev/null"
}

// ===========================================================================
// `apprafter node status` (design decision 6; D.5 overview B15, B66): the core reads the node
// (`apprafter_core::node`), `render::node` prints it as before.
// ===========================================================================

/// The `apprafter node status` entry (design decision 6): the core reads the node — the
/// provider's address by id, the kube API's fields over the cached kubeconfig, the seven probes
/// over SSH under the CLI's policy, today's argv (B68) — and the CLI prints it as it always
/// did. SSH or the kube API being down leaves its own group `unknown`; the command still
/// succeeds.
pub fn status() -> miette::Result<()> {
    // The store's privacy, the active target and the legacy `<cwd>/.apprafter` move, first,
    // as every state command does (B6).
    resolve_state_paths(None)?;
    let ctx = crate::context::legacy_context()?;
    // B65: a pointer naming a removed target is that target's `target_not_found`.
    let target = TargetRef::active(&ctx).map_err(status_error)?;
    let cancel = CancellationToken::new();
    match node::status(&ctx, &target, &SshShells::new(&ctx), &cancel).map_err(status_error)? {
        NodeStatus::NoAddress { .. } => Err(no_public_ipv4_error().into()),
        NodeStatus::Read { report } => {
            print!("{}", crate::render::node::render_status(&report.swap));
            // Deviation 17: the probe bound d5-f added says so when it is hit.
            if let Some(warning) = crate::render::node::bound_warning(report.ssh_unread.as_ref()) {
                eprintln!("{warning}");
            }
            Ok(())
        }
    }
}

/// A core error of `node status` as the CLI shows it (B66): a target with no server in its
/// words of before the core; every other — `server_missing`, a provider failure, a missing
/// token, a removed target — with its code and the CLI's help (`render::core_error::report`,
/// which gives the errors the legacy arms knew their old `CliError` back).
fn status_error(e: CoreError) -> miette::Report {
    match e {
        CoreError::NotProvisioned { .. } => miette::Report::new(no_provisioned_server_error()),
        other => crate::render::core_error::report(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- reservation retrofit (2.16d logic, kept) -----------------------

    #[test]
    fn reservation_files_script_embeds_shared_reservation_config() {
        let script = reservation_files_script();
        assert!(
            script.contains(&k3s_reservation_config()),
            "retrofit script must embed the shared k3s_reservation_config() verbatim:\n{script}"
        );
        assert!(script.contains(K3S_OOM_DROPIN), "{script}");
    }

    #[test]
    fn reservation_files_script_uses_quoted_heredocs_and_no_restart() {
        let script = reservation_files_script();
        assert!(script.contains("<<'APPRAFTER_K3S_CFG_EOF'"), "{script}");
        assert!(script.contains("<<'APPRAFTER_K3S_OOM_EOF'"), "{script}");
        assert!(script.starts_with("set -e\n"), "{script}");
        // The umbrella owns the SINGLE restart — the files-only builder
        // must NOT restart k3s itself.
        assert!(
            !script.contains("systemctl restart k3s"),
            "files-only builder must not restart k3s (umbrella owns the single restart)\n{script}"
        );
    }

    #[test]
    fn reservations_only_script_restarts_once() {
        let s = reservations_only_script();
        assert!(s.contains("systemctl daemon-reload"), "{s}");
        assert!(s.contains("systemctl restart k3s"), "{s}");
    }

    // ---- retrofit provision breadcrumb (Fix 2) --------------------------

    #[test]
    fn provision_breadcrumb_write_script_writes_state_to_the_exported_path() {
        let s = provision_breadcrumb_write_script("applied (retrofit): swap 4096 MiB");
        // Writes to the canonical const path (not a hardcoded string), the
        // state verbatim, and ensures the dir first.
        assert!(s.contains(SWAP_PROVISION_STATUS_PATH), "{s}");
        assert!(
            s.contains("echo \"applied (retrofit): swap 4096 MiB\""),
            "{s}"
        );
        assert!(s.contains("mkdir -p /var/lib/apprafter"), "{s}");
    }

    #[test]
    fn provision_breadcrumb_write_script_is_best_effort() {
        // Must never fail the prep: both the mkdir and the echo swallow errors.
        let s = provision_breadcrumb_write_script("rolled-back: swap removed");
        assert!(s.contains("echo \"rolled-back: swap removed\""), "{s}");
        assert!(
            s.matches("2>/dev/null || true").count() >= 2,
            "both the mkdir and the echo must be best-effort:\n{s}"
        );
    }

    #[test]
    fn provision_breadcrumb_rollback_states_are_not_the_applied_prefix() {
        // The rollback breadcrumbs must NOT read as an `applied…` state.
        for state in [
            "rolled-back: swap removed",
            "rolled-back-partial: swap left active",
        ] {
            let s = provision_breadcrumb_write_script(state);
            assert!(s.contains(&format!("echo \"{state}\"")), "{s}");
            assert!(!state.starts_with("applied"), "{state}");
        }
    }

    #[test]
    fn recovery_probe_uses_node_local_k3s_kubectl() {
        // Node-local k3s kubectl needs no external creds.
        assert!(recovery_probe_command().contains("k3s kubectl get --raw"));
    }

    #[test]
    fn recovery_probe_verifies_the_kubelet_not_just_the_apiserver() {
        // Regression guard for the walk-STEP6 blind spot: `/readyz` alone is
        // the apiserver's readiness and stays green when the kubelet bricked on
        // a bad swap drop-in, so the whole-step rollback never fired. The probe
        // MUST also verify the kubelet is back via the apiserver node-proxy so a
        // kubelet-only failure is detected and the rollback fires.
        let cmd = recovery_probe_command();
        assert!(cmd.contains("/readyz"), "still checks the apiserver: {cmd}");
        assert!(
            cmd.contains("nodes/$(hostname)/proxy/configz"),
            "recovery probe must also verify the kubelet through the node-proxy: {cmd}"
        );
        // Both probes are joined by `&&` so EITHER being down = not recovered.
        assert!(cmd.contains("&&"), "both probes must be required: {cmd}");
    }

    // ---- (a) version gate — numeric NOT lexical -------------------------

    #[test]
    fn gate_proceeds_on_v1_35_5_k3s1() {
        // v1.35.5+k3s1 → ≥1.34 + cgroup2fs → Eligible.
        let gate = swap_eligibility("v1.35.5+k3s1", "cgroup2fs");
        assert_eq!(gate, SwapGate::Eligible { k8s_ge_134: true }, "{gate:?}");
    }

    #[test]
    fn gate_refuses_below_134_with_upgrade_hint() {
        // v1.33.x → refuse, hint must mention the ≥1.34 upgrade.
        let gate = swap_eligibility("v1.33.4+k3s1", "cgroup2fs");
        match gate {
            SwapGate::Refuse { hint } => {
                assert!(
                    hint.contains("1.34"),
                    "refuse hint must name the ≥1.34 requirement: {hint}"
                );
                assert!(
                    hint.to_lowercase().contains("upgrade"),
                    "refuse hint must tell the user to UPGRADE: {hint}"
                );
            }
            other => panic!("expected Refuse for <1.34, got {other:?}"),
        }
    }

    #[test]
    fn gate_compare_is_numeric_not_lexical_1_9_vs_1_34() {
        // The trap: lexically "1.9" > "1.34" (because '9' > '3'), but
        // NUMERICALLY 1.9 < 1.34. A lexical compare would wrongly PROCEED.
        assert!(!k8s_ge_134("v1.9.0+k3s1"), "1.9 must be < 1.34 numerically");
        assert!(k8s_ge_134("v1.34.0"), "1.34 must be ≥ 1.34");
        assert!(k8s_ge_134("v1.35.5+k3s1"), "1.35 must be ≥ 1.34");
        assert!(!k8s_ge_134("v1.33.9"), "1.33 must be < 1.34");
        // And the gate reflects it: 1.9 → Refuse even on cgroup2fs.
        assert!(matches!(
            swap_eligibility("v1.9.0+k3s1", "cgroup2fs"),
            SwapGate::Refuse { .. }
        ));
    }

    #[test]
    fn gate_refuses_when_not_cgroup2() {
        let gate = swap_eligibility("v1.35.5+k3s1", "tmpfs");
        match gate {
            SwapGate::Refuse { hint } => {
                assert!(
                    hint.to_lowercase().contains("cgroup"),
                    "not-cgroup2 refuse hint must mention cgroup: {hint}"
                );
            }
            other => panic!("expected Refuse for non-cgroup2, got {other:?}"),
        }
    }

    // ---- (b) rollback state machine over a mock NodeOps -----------------

    /// A recording mock NodeOps: appends a tag per call so tests assert on
    /// the ordering + which branch ran. `swapoff_result` controls the
    /// branch under test.
    #[derive(Default)]
    struct MockNode {
        calls: Vec<&'static str>,
        swapoff_result: SwapoffResult,
        last_runbook: Option<String>,
    }

    #[derive(Default, Clone, Copy, PartialEq)]
    enum SwapoffResult {
        #[default]
        Ok,
        Fail,
    }

    impl NodeOps for MockNode {
        fn write_swap_dropin(&mut self, k8s_ge_134: bool) -> Result<()> {
            // The rollback's step (1) passes false (keep failSwapOn only).
            self.calls.push(if k8s_ge_134 {
                "write_dropin_full"
            } else {
                "write_dropin_nobehavior"
            });
            Ok(())
        }
        fn remove_swap_dropin(&mut self) -> Result<()> {
            self.calls.push("remove_dropin");
            Ok(())
        }
        fn swapoff_with_timeout(&mut self) -> Result<()> {
            self.calls.push("swapoff");
            match self.swapoff_result {
                SwapoffResult::Ok => Ok(()),
                SwapoffResult::Fail => Err(CliError::Other("swapoff timed out".into())),
            }
        }
        fn remove_fstab_and_sysctl(&mut self) -> Result<()> {
            self.calls.push("remove_fstab_sysctl");
            Ok(())
        }
        fn restart_k3s_and_wait(&mut self) -> Result<()> {
            self.calls.push("restart_wait");
            Ok(())
        }
        fn remove_swapfile(&mut self) -> Result<()> {
            self.calls.push("rm_swapfile");
            Ok(())
        }
        fn emit_runbook(&mut self, message: &str) -> Result<()> {
            self.calls.push("runbook");
            self.last_runbook = Some(message.to_string());
            Ok(())
        }
    }

    #[test]
    fn rollback_swapoff_ok_reaches_rm_and_removes_dropin_last() {
        let mut node = MockNode {
            swapoff_result: SwapoffResult::Ok,
            ..Default::default()
        };
        let outcome = rollback(&mut node).expect("rollback runs");
        assert_eq!(outcome, RollbackOutcome::Recovered);
        assert_eq!(
            node.calls,
            vec![
                "write_dropin_nobehavior", // (1) remove swapBehavior, KEEP failSwapOn
                "swapoff",                 // (2)
                "remove_fstab_sysctl",     // (3)
                "restart_wait",            // (4)
                "remove_dropin",           // (5a) failSwapOn:false removed LAST
                "rm_swapfile",             // (5a) then the swapfile
            ],
            "swapoff-ok branch must reach rm /swapfile and remove the drop-in LAST"
        );
    }

    #[test]
    fn rollback_swapoff_fail_does_not_reach_rm_leaves_swap_and_emits_runbook() {
        let mut node = MockNode {
            swapoff_result: SwapoffResult::Fail,
            ..Default::default()
        };
        let outcome = rollback(&mut node).expect("rollback runs");
        assert_eq!(outcome, RollbackOutcome::SwapoffFailedSwapLeft);
        // rm /swapfile is UNREACHABLE; the drop-in (failSwapOn:false) is NOT
        // removed; the runbook line is emitted.
        assert!(
            !node.calls.contains(&"rm_swapfile"),
            "swapoff-fail branch must NOT reach rm /swapfile: {:?}",
            node.calls
        );
        assert!(
            !node.calls.contains(&"remove_dropin"),
            "swapoff-fail branch must LEAVE failSwapOn:false (drop-in NOT removed): {:?}",
            node.calls
        );
        assert!(
            node.calls.contains(&"runbook"),
            "swapoff-fail branch must emit the loud runbook line: {:?}",
            node.calls
        );
        assert_eq!(
            node.last_runbook.as_deref(),
            Some(SWAPOFF_FAILED_RUNBOOK),
            "the emitted runbook must be the canonical SWAPOFF_FAILED_RUNBOOK"
        );
    }

    #[test]
    fn rollback_fail_swap_on_false_removed_last_invariant() {
        // The invariant: `failSwapOn:false` is only ever removed AFTER a
        // successful swapoff, and it is the LAST-but-one op (before rm).
        // Structurally: on the ok branch remove_dropin appears exactly once,
        // strictly after swapoff, and swapoff must have succeeded.
        let mut node = MockNode {
            swapoff_result: SwapoffResult::Ok,
            ..Default::default()
        };
        rollback(&mut node).unwrap();
        let swapoff_pos = node.calls.iter().position(|c| *c == "swapoff").unwrap();
        let remove_dropin_pos = node
            .calls
            .iter()
            .position(|c| *c == "remove_dropin")
            .expect("drop-in removed on ok branch");
        assert!(
            remove_dropin_pos > swapoff_pos,
            "failSwapOn:false (remove_dropin) must be removed strictly AFTER swapoff succeeds"
        );
        // Step (1) must NOT have removed the drop-in — it only rewrote it to
        // drop swapBehavior while KEEPING failSwapOn:false.
        assert_eq!(
            node.calls[0], "write_dropin_nobehavior",
            "step 1 must rewrite the drop-in keeping failSwapOn:false, not delete it"
        );
    }

    #[test]
    fn swapoff_failed_runbook_never_names_a_pod_delete() {
        // Design decision 4 / P5: the fallback names operator-mediated
        // rolls, NEVER a raw pod delete of a stateful backend.
        assert!(SWAPOFF_FAILED_RUNBOOK.contains("cnpg.io/restart"));
        assert!(SWAPOFF_FAILED_RUNBOOK.contains("rollout restart deployment"));
        // The only mention of `kubectl delete pod` must be the prohibition.
        assert!(
            SWAPOFF_FAILED_RUNBOOK.contains("NEVER `kubectl delete pod`"),
            "the runbook must explicitly forbid deleting CNPG/Dragonfly pods"
        );
        assert_eq!(
            SWAPOFF_FAILED_RUNBOOK.matches("kubectl delete pod").count(),
            1,
            "the ONLY `kubectl delete pod` mention must be the NEVER prohibition"
        );
    }

    // ---- drop-in write builder ------------------------------------------

    #[test]
    fn swap_dropin_write_script_writes_option_a_path_and_body() {
        let s = swap_dropin_write_script(true);
        assert!(s.contains(SWAP_KUBELET_DROPIN_PATH), "{s}");
        assert!(s.contains("failSwapOn: false"), "{s}");
        assert!(
            s.contains("swapBehavior: NoSwap"),
            "≥1.34 → NoSwap block\n{s}"
        );
        // <1.34 variant keeps failSwapOn but drops swapBehavior.
        let s0 = swap_dropin_write_script(false);
        assert!(s0.contains("failSwapOn: false"), "{s0}");
        assert!(
            !s0.contains("swapBehavior"),
            "<1.34 must not emit swapBehavior\n{s0}"
        );
    }

    // ---- fault-injection hook (walk STEP 6 rollback e2e, Q1) ------------

    #[test]
    fn swap_dropin_body_force_invalid_emits_bogus_kubelet_config() {
        // With force_invalid set, the body is a syntactically-INVALID
        // KubeletConfiguration (bogus apiVersion + unparseable field) so the
        // kubelet rejects it and k3s fails to restart → rollback fires.
        let bad = swap_dropin_body(true, true);
        assert!(bad.contains("kind: KubeletConfiguration"), "{bad}");
        // The apiVersion is a nonexistent group (not kubelet.config.k8s.io).
        assert!(
            !bad.contains("kubelet.config.k8s.io"),
            "invalid body must NOT carry the real kubelet apiVersion group\n{bad}"
        );
        assert!(bad.contains("apprafter.invalid/v0"), "{bad}");
        // And it is NOT the valid body.
        assert_ne!(bad, swap_kubelet_dropin(true));
        assert_ne!(bad, swap_kubelet_dropin(false));

        // Without the hook, the body is the normal valid drop-in.
        assert_eq!(swap_dropin_body(true, false), swap_kubelet_dropin(true));
        assert_eq!(swap_dropin_body(false, false), swap_kubelet_dropin(false));
    }

    #[test]
    fn apply_write_honours_force_invalid_env_but_rollback_write_stays_valid() {
        // The undocumented APPRAFTER_NODE_SWAP_FORCE_INVALID_DROPIN hook makes
        // the INITIAL-apply write emit the invalid body; the rollback-rewrite
        // builder (swap_dropin_write_script) stays VALID regardless, so
        // recovery is never sabotaged by the fault hook still being set.
        let saved = std::env::var_os(FORCE_INVALID_DROPIN_ENV);
        std::env::set_var(FORCE_INVALID_DROPIN_ENV, "1");

        let apply = swap_dropin_write_script_apply(true);
        assert!(
            apply.contains("apprafter.invalid/v0"),
            "apply write must honour the fault hook and emit the invalid body\n{apply}"
        );
        assert!(
            !apply.contains("swapBehavior: NoSwap"),
            "the invalid apply body must NOT be the valid NoSwap drop-in\n{apply}"
        );

        // The rollback-rewrite builder is ALWAYS valid, even with the hook set.
        let rollback_write = swap_dropin_write_script(true);
        assert!(
            rollback_write.contains("failSwapOn: false"),
            "rollback write must stay a valid drop-in even under the fault hook\n{rollback_write}"
        );
        assert!(
            !rollback_write.contains("apprafter.invalid"),
            "rollback write must NEVER emit the invalid body\n{rollback_write}"
        );

        match saved {
            Some(v) => std::env::set_var(FORCE_INVALID_DROPIN_ENV, v),
            None => std::env::remove_var(FORCE_INVALID_DROPIN_ENV),
        }
    }

    // ---- (f) gate: an UNPARSEABLE version is a refusal, not a proceed -----

    #[test]
    fn gate_refuses_an_unparseable_kubelet_version() {
        // INVARIANT: `k8s_ge_134` returns false when the version does not
        // parse, so an unrecognised kubelet string REFUSES the swap step. The
        // dangerous alternative is defaulting to "probably new enough" and
        // writing `swapBehavior: NoSwap` onto a kubelet that rejects it —
        // which bricks the kubelet on restart.
        assert!(!k8s_ge_134("k3s-dev"));
        assert!(!k8s_ge_134("v1"));
        assert!(!k8s_ge_134(""));
        match swap_eligibility("k3s-dev", "cgroup2fs") {
            SwapGate::Refuse { hint } => assert!(hint.contains("1.34"), "{hint}"),
            other => panic!("an unparseable version must REFUSE, got {other:?}"),
        }
    }

    // ---- (g) SshNodeOps remote-command builders -------------------------

    #[test]
    fn swapoff_command_is_capped_by_a_timeout() {
        // INVARIANT (design decision 5 / P8): `swapoff` can hang or ENOMEM
        // under the very pressure that triggered the rollback. Without the
        // `timeout` cap an unbounded hang strands the rollback mid-flight with
        // swap on and the drop-in half-rewritten.
        let cmd = swapoff_command();
        assert!(cmd.starts_with("timeout "), "must be capped: {cmd}");
        assert!(cmd.contains(&format!("swapoff {SWAPFILE_PATH}")), "{cmd}");
    }

    #[test]
    fn dropin_and_swapfile_removals_target_different_files() {
        // The drop-in removal deletes the kubelet config; the swapfile removal
        // deletes the backing file. Confusing the two would either leave
        // `failSwapOn:false` behind or delete a live swapfile.
        assert_eq!(
            remove_dropin_command(),
            format!("rm -f {SWAP_KUBELET_DROPIN_PATH}")
        );
        assert_eq!(remove_swapfile_command(), format!("rm -f {SWAPFILE_PATH}"));
        assert_ne!(remove_dropin_command(), remove_swapfile_command());
    }

    #[test]
    fn fstab_removal_is_anchored_and_still_removes_the_sysctl_on_failure() {
        // INVARIANT: the fstab line MUST go — a surviving `sw,nofail` entry
        // silently reactivates swap on the next boot, undoing the rollback.
        // The two halves are joined by `;` not `&&` so an unmatched `sed`
        // still leaves the swappiness drop-in removed.
        let cmd = remove_fstab_and_sysctl_command();
        assert!(cmd.contains("/etc/fstab"), "{cmd}");
        assert!(
            cmd.contains(&format!("^{SWAPFILE_PATH} ")),
            "the sed pattern must be anchored at the NAME column: {cmd}"
        );
        assert!(
            cmd.contains("rm -f /etc/sysctl.d/99-apprafter-swap.conf"),
            "{cmd}"
        );
        assert!(
            !cmd.contains("&&"),
            "a failed sed must not skip the sysctl removal: {cmd}"
        );
    }

    #[test]
    fn restart_command_reloads_units_before_restarting_k3s() {
        // A drop-in written under k3s.service.d is invisible to systemd until
        // `daemon-reload`, so restarting first would start k3s with the OLD
        // unit and the apply would look like a silent no-op.
        let reload = RESTART_K3S_COMMAND
            .find("daemon-reload")
            .expect("must daemon-reload");
        let restart = RESTART_K3S_COMMAND
            .find("restart k3s")
            .expect("must restart k3s");
        assert!(
            reload < restart,
            "daemon-reload must precede the restart: {RESTART_K3S_COMMAND}"
        );
        assert!(RESTART_K3S_COMMAND.contains("&&"), "{RESTART_K3S_COMMAND}");
    }

    #[test]
    fn logger_command_escapes_embedded_single_quotes() {
        // INVARIANT: the runbook text carries backticks and apostrophes. An
        // unescaped `'` would terminate the shell argument early, so the node's
        // journal would get a TRUNCATED (or word-split) runbook — exactly when
        // the operator most needs the whole line.
        assert_eq!(shell_single_quote("plain"), "'plain'");
        assert_eq!(shell_single_quote("it's"), "'it'\\''s'");
        assert_eq!(
            logger_command("it's"),
            "logger -t apprafter-node-prep 'it'\\''s'"
        );
        // The real payload: the runbook survives the escaping intact — decode
        // the quoted word the way `sh` would and it must equal the input.
        let cmd = logger_command(SWAPOFF_FAILED_RUNBOOK);
        let quoted = cmd
            .strip_prefix("logger -t apprafter-node-prep '")
            .and_then(|s| s.strip_suffix('\''))
            .expect("the message must be a single-quoted shell word");
        assert_eq!(
            quoted.replace("'\\''", "'"),
            SWAPOFF_FAILED_RUNBOOK,
            "the runbook must survive the quoting byte-for-byte"
        );
    }

    // ---- (h) probe output parsers ---------------------------------------

    #[test]
    fn kubelet_version_probe_is_node_local_and_reads_the_node_info() {
        let cmd = KUBELET_VERSION_PROBE_COMMAND;
        assert!(cmd.contains("k3s kubectl"), "node-local kubectl: {cmd}");
        assert!(cmd.contains("$(hostname)"), "{cmd}");
        assert!(cmd.contains(".status.nodeInfo.kubeletVersion"), "{cmd}");
    }

    #[test]
    fn kubelet_version_parse_rejects_an_empty_jsonpath_result() {
        // INVARIANT: a jsonpath miss exits ZERO with empty stdout. Returning
        // "" here would flow into `k8s_ge_134` as false and REFUSE the swap
        // step with a nonsense "node kubelet is  (<1.34)" hint instead of
        // reporting that the probe itself failed.
        assert_eq!(
            parse_kubelet_version_output("  v1.35.5+k3s1\n").unwrap(),
            "v1.35.5+k3s1"
        );
        let err = parse_kubelet_version_output("   \n").unwrap_err();
        assert!(
            err.to_string().contains("kubeletVersion"),
            "the empty case must name what could not be read: {err}"
        );
        assert!(parse_kubelet_version_output("").is_err());
    }

    #[test]
    fn mem_total_parse_quotes_what_the_node_actually_said() {
        assert_eq!(parse_mem_total_kib(" 16384000 \n").unwrap(), 16_384_000);
        // A shape surprise must be LOUD and quote the raw text — a silent 0
        // would size the swapfile at 0 MiB.
        let err = parse_mem_total_kib("MemTotal:  16384000 kB").unwrap_err();
        assert!(
            err.to_string().contains("MemTotal:  16384000 kB"),
            "the error must quote the unparsed output: {err}"
        );
        assert!(parse_mem_total_kib("").is_err());
    }

    // ---- (i) recovery poll loop ------------------------------------------

    #[test]
    fn recovery_returns_on_the_first_success_without_sleeping() {
        // INVARIANT: the happy path must not pay the poll interval. The loop
        // probes BEFORE sleeping, so a node that is already back returns
        // immediately — with a 5s interval, sleeping first would add 5s to
        // every successful `node prep`.
        let mut calls = 0;
        let started = Instant::now();
        wait_for_recovery_with(
            || {
                calls += 1;
                Ok("ok".to_string())
            },
            Duration::from_secs(60),
            Duration::from_secs(5),
        )
        .expect("first probe succeeds");
        assert_eq!(calls, 1, "must not probe twice on success");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "must not sleep before returning: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn recovery_tolerates_transient_failures_then_succeeds() {
        // k3s refuses connections for the first seconds after a restart, so a
        // failing probe must NOT abort the wait.
        let mut calls = 0;
        wait_for_recovery_with(
            || {
                calls += 1;
                if calls < 3 {
                    Err(CliError::Other("connection refused".into()))
                } else {
                    Ok("ok".to_string())
                }
            },
            Duration::from_secs(30),
            Duration::from_millis(1),
        )
        .expect("recovers on the third attempt");
        assert_eq!(calls, 3);
    }

    #[test]
    fn recovery_timeout_reports_the_attempt_count_and_the_last_error() {
        // INVARIANT: the node is probed at least once even on a spent budget
        // (the deadline is checked AFTER the probe), and the error carries the
        // LAST probe error — the only diagnostic an operator gets for a node
        // that never came back. Reporting the FIRST error would show the
        // transient "connection refused" instead of the real cause.
        let mut calls = 0;
        let err = wait_for_recovery_with(
            || {
                calls += 1;
                Err(CliError::Other(format!("probe failure #{calls}")))
            },
            Duration::from_millis(30),
            Duration::from_millis(5),
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(calls > 1, "expected several attempts, got {calls}");
        assert!(
            msg.contains(&format!("({calls} attempts)")),
            "must report the attempt count: {msg}"
        );
        assert!(
            msg.contains(&format!("probe failure #{calls}")),
            "must carry the LAST probe error, not an earlier one: {msg}"
        );
        assert!(
            !msg.contains("probe failure #1)"),
            "must not report the first error as the last: {msg}"
        );

        // A spent budget still probes once.
        let mut once = 0;
        let _ = wait_for_recovery_with(
            || {
                once += 1;
                Err(CliError::Other("down".into()))
            },
            Duration::ZERO,
            Duration::from_millis(1),
        );
        assert_eq!(once, 1, "the node must be probed even with a zero budget");
    }

    #[test]
    fn recovery_timeout_error_names_the_budget_in_seconds() {
        let err = recovery_timeout_error(Duration::from_secs(180), 7, "connection refused");
        let msg = err.to_string();
        assert!(msg.contains("within 180s"), "{msg}");
        assert!(msg.contains("(7 attempts)"), "{msg}");
        assert!(msg.contains("connection refused"), "{msg}");
    }

    // ---- (j) pre-apply idempotency plan ----------------------------------

    const ACTIVE_SWAPON: &str = "NAME      TYPE SIZE USED PRIO\n/swapfile file 4G   0B   -2\n";
    const OUR_FSTAB: &str = "UUID=x / ext4 defaults 0 1\n/swapfile none swap sw,nofail 0 0\n";

    #[test]
    fn pre_apply_plan_never_treats_a_live_swapfile_as_an_orphan() {
        // INVARIANT: `AlreadyProvisioned` is checked FIRST. A fully provisioned
        // node also satisfies "the file exists on disk", so a reordered check
        // would `swapoff` + `rm` a healthy node's LIVE swap on every re-run.
        assert_eq!(
            pre_apply_plan(ACTIVE_SWAPON, OUR_FSTAB, true),
            PreApplyPlan::AlreadyProvisioned
        );
        // Active but NOT persisted: still not an orphan (it is in use), so the
        // apply must not delete it either.
        assert_eq!(
            pre_apply_plan(ACTIVE_SWAPON, "UUID=x / ext4 defaults 0 1\n", true),
            PreApplyPlan::FreshProvision
        );
    }

    #[test]
    fn pre_apply_plan_removes_a_true_orphan_and_leaves_a_clean_node_alone() {
        // Present on disk, not active, not persisted → the half-provisioned
        // remnant the fresh `dd` must not write over.
        assert_eq!(
            pre_apply_plan(
                "NAME TYPE SIZE USED PRIO\n",
                "UUID=x / ext4 defaults 0 1\n",
                true
            ),
            PreApplyPlan::RemoveOrphan
        );
        // Nothing on disk → nothing to clean up.
        assert_eq!(
            pre_apply_plan(
                "NAME TYPE SIZE USED PRIO\n",
                "UUID=x / ext4 defaults 0 1\n",
                false
            ),
            PreApplyPlan::FreshProvision
        );
    }

    #[test]
    fn orphan_cleanup_removes_the_file_even_when_swapoff_fails() {
        // INVARIANT: an orphan is by definition NOT active, so its `swapoff`
        // is expected to fail. Joining the two with `&&` would skip the `rm`,
        // the orphan would survive, and the fresh `dd` would write over it.
        let cmd = orphan_cleanup_command();
        assert!(cmd.contains(&format!("swapoff {SWAPFILE_PATH}")), "{cmd}");
        assert!(cmd.contains(&format!("rm -f {SWAPFILE_PATH}")), "{cmd}");
        assert!(
            !cmd.contains("&&"),
            "a failing swapoff must not skip the rm: {cmd}"
        );
        assert!(cmd.contains(';'), "{cmd}");
    }

    #[test]
    fn orphan_notice_names_the_file_and_the_host_it_is_deleted_from() {
        // Deleting a file on the operator's node must never be silent.
        let msg = orphan_notice("203.0.113.7");
        assert!(msg.contains(SWAPFILE_PATH), "{msg}");
        assert!(msg.contains("203.0.113.7"), "{msg}");
        assert!(msg.to_lowercase().contains("orphan"), "{msg}");
    }

    // ---- (k) retrofit swap size cap --------------------------------------

    #[test]
    fn retrofit_swap_count_is_capped_at_the_shared_max() {
        // INVARIANT (Fix 2): the breadcrumb size must mirror
        // `swap_enable_script`'s internal `min(MemTotal_MiB, 8Gi)`. Reporting
        // an uncapped size would claim 32 GiB of swap on a 32 GiB node that
        // actually received 8 GiB.
        assert_eq!(retrofit_swap_count_mib(4 * 1024 * 1024), 4096);
        assert_eq!(retrofit_swap_count_mib(32 * 1024 * 1024), SWAP_MAX_MIB);
        assert_eq!(retrofit_swap_count_mib(8 * 1024 * 1024), SWAP_MAX_MIB);
        assert_eq!(retrofit_swap_count_mib(0), 0);
    }

    // ---- (l) breadcrumbs + rollback errors -------------------------------

    #[test]
    fn breadcrumb_states_distinguish_applied_from_both_rollbacks() {
        // INVARIANT: `classify_state` reads these lines back. A rollback
        // breadcrumb that started with `applied` would make `node status`
        // report swap as provisioned on a node that has none.
        let applied = applied_breadcrumb_state(4096);
        assert!(applied.starts_with("applied"), "{applied}");
        assert!(applied.contains("4096 MiB"), "{applied}");
        assert_eq!(
            applied_breadcrumb_state(8192),
            "applied (retrofit): swap 8192 MiB"
        );

        assert!(!ROLLED_BACK_BREADCRUMB.starts_with("applied"));
        assert!(!ROLLED_BACK_PARTIAL_BREADCRUMB.starts_with("applied"));
        assert_ne!(ROLLED_BACK_BREADCRUMB, ROLLED_BACK_PARTIAL_BREADCRUMB);
        assert!(
            ROLLED_BACK_PARTIAL_BREADCRUMB.contains("left active"),
            "the partial breadcrumb must say swap is STILL ON: \
             {ROLLED_BACK_PARTIAL_BREADCRUMB}"
        );
    }

    #[test]
    fn rollback_errors_keep_the_original_failure_and_describe_different_states() {
        // INVARIANT: a successful rollback is still a FAILED apply, and the
        // original recovery error must survive into the message — it is the
        // only clue why the node did not come back. The two branches leave the
        // node in very different states, so their messages must differ.
        let original = "k3s API did not recover within 180s after restart (36 attempts)";
        let clean = rollback_recovered_error(original).to_string();
        let partial = rollback_partial_error(original).to_string();

        assert!(clean.contains(original), "{clean}");
        assert!(partial.contains(original), "{partial}");
        assert!(clean.contains("rolled back cleanly"), "{clean}");
        assert!(clean.contains("/swapfile deleted"), "{clean}");
        assert!(
            partial.contains("could NOT swapoff"),
            "the partial branch must say the swapoff failed: {partial}"
        );
        assert!(
            partial.contains("failSwapOn:false"),
            "the partial branch must say the drop-in was LEFT: {partial}"
        );
        assert_ne!(clean, partial);
    }

    #[test]
    fn recovery_failed_notice_announces_the_rollback_is_starting() {
        // A silent multi-minute rollback looks like a hang on the very command
        // that just took the operator's API away.
        let msg = recovery_failed_notice("timed out");
        assert!(msg.contains("timed out"), "{msg}");
        assert!(msg.to_lowercase().contains("rolling"), "{msg}");
    }

    // ---- (m) `node prep` / `node status` entry errors ---------------------

    #[test]
    fn entry_errors_each_name_their_own_remedy() {
        // These are the first thing an operator sees when the command cannot
        // even start; each must say what to run next.
        let no_server = no_provisioned_server_error().to_string();
        assert!(no_server.contains("apprafter up"), "{no_server}");
        let no_ip = no_public_ipv4_error().to_string();
        assert!(no_ip.contains("cloud-init"), "{no_ip}");
        let non_tty = non_interactive_error().to_string();
        assert!(
            non_tty.contains("--yes"),
            "the non-TTY refusal must name the flag that makes it scriptable: {non_tty}"
        );
    }

    #[test]
    fn prep_confirmation_discloses_the_restart_and_names_the_host() {
        // INVARIANT: this is the operator's ONLY warning that the API goes
        // away. With several targets configured, an unnamed prompt is a
        // footgun — the message must say WHICH node is about to restart.
        let msg = prep_confirmation_message("203.0.113.7");
        assert!(msg.contains("203.0.113.7"), "{msg}");
        assert!(msg.contains("restarts k3s"), "{msg}");
        assert!(msg.contains("API briefly unavailable"), "{msg}");
    }

    #[test]
    fn refused_gate_becomes_a_loud_error_carrying_the_hint() {
        // Design decision 1 / N6: never silently skip. The refusal hint the
        // gate produced must reach the operator through a non-zero exit.
        let SwapGate::Refuse { hint } = swap_eligibility("v1.33.4+k3s1", "cgroup2fs") else {
            panic!("v1.33 must refuse");
        };
        let err = swap_step_skipped_error(&hint).to_string();
        assert!(err.contains("swap step skipped"), "{err}");
        assert!(err.contains(&hint), "the gate's hint must survive: {err}");
    }

    #[test]
    fn swap_builder_none_is_labelled_internal() {
        // The gate passing while the builder declines is a contradiction
        // between two halves of one decision — a bug report, not operator
        // guidance.
        let msg = swap_builder_none_error().to_string();
        assert!(msg.starts_with("internal:"), "{msg}");
        assert!(msg.contains("eligibility gate"), "{msg}");
    }

    #[test]
    fn already_provisioned_notice_says_refresh_not_provision() {
        // On a healthy node the operator must be able to tell the idempotency
        // probes fired — a generic "applying…" line hides that.
        let msg = already_provisioned_notice("203.0.113.7");
        assert!(msg.contains("203.0.113.7"), "{msg}");
        assert!(msg.contains("already active"), "{msg}");
        assert!(msg.contains("refreshing"), "{msg}");
    }
}
