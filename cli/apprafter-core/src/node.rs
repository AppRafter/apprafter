// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `node status` (D.5 overview B15, B16, B66–B69): a node's swap posture, read over the
//! cluster's API and over SSH. The shell seam: what one remote command gives back, and why
//! there was no session (B69); [`RemoteShellFactory`], which builds the shell for the node
//! `status` found (B67); and [`SshShells`], the production factory — the resolver's `ssh`
//! under the client's policy from [`crate::context::Context`] (B68, `shell.rs`).

use std::path::Path;

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::error::UiError;
use cli_providers::hetzner_cloud::{SKIP_NODE_SWAP_ENV, SWAP_PROVISION_STATUS_PATH};
use cli_state::StatePaths;
use serde_json::Value;

use crate::cluster::{ClusterAccess, ClusterReach};
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::kube::{kube_error_kind, Kube, KubeErrorKind, KubeGet, KubeScope};
use crate::target::public_address;
use crate::target_ref::TargetRef;

mod shell;

pub use shell::SshShells;

/// Why `ssh` gave no session, from facts (B69): the `[ssh]` group's reason, never one generic
/// "unknown". The CLI prints `unknown` as before; the desktop words each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SshUnread {
    /// No `ssh` on the tool path, or only a shim that cannot be run.
    ToolMissing { error: UiError },
    /// No key file at the identity path.
    KeyMissing { path: String },
    /// The node refused the connection and the key file is encrypted: it needs its passphrase,
    /// which AppRafter Desktop does not ask for and no agent of its own holds (owner answer
    /// O-d3, until D.12).
    KeyNeedsPassphrase { path: String },
    /// The node refused the key.
    KeyRefused,
    /// The target's known_hosts records no host key for the node (the desktop accepts only a
    /// recorded one).
    HostUnknown,
    /// The node's host key is not the one recorded: a rebuilt server, or someone in between.
    HostKeyChanged,
    /// No connection: ssh's own line ("ssh: connect to host … port 22: Connection refused").
    Unreachable { line: String },
    /// Connected, and no answer within `secs` (the request timeout and a grace).
    NoAnswer { secs: u64 },
    /// Anything else: how ssh ended, and its first line when it said one.
    Failed {
        exit: Option<i32>,
        line: Option<String>,
    },
}

/// Why one remote command gave no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteFailure {
    /// It ran on the node and exited non-zero (ssh passes the remote status through): its
    /// code and the first line of its stderr.
    Exit {
        code: Option<i32>,
        line: Option<String>,
    },
    /// ssh opened no session — its own exit 255, no `ssh`, our bound: why.
    NoSession(SshUnread),
    /// The read was cancelled while the command ran.
    Cancelled,
}

/// "Run this on the node": one method, so the read is tested against a script (B67).
pub trait RemoteShell {
    /// `command` on the node; its stdout when it exits 0.
    fn run_remote(&self, command: &str) -> Result<String, RemoteFailure>;
}

/// Where a shell connects: the node's address, the target's known_hosts file — whose keys
/// the desktop's policy accepts, and into which the CLI's records a first one — and the
/// target's configured public key (`config.ssh_key_path`, the one `target show` shows),
/// when it names one: what the desktop's inspection resolves its own private identity
/// from (WI-974). The CLI's own ssh ignores it, as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellTarget<'a> {
    pub host: &'a str,
    pub known_hosts: &'a Path,
    pub configured_key: Option<&'a Path>,
}

/// Builds the shell for the node `status` found (B67): its address is known only once the
/// provider answered. Production: [`SshShells`]; tests: a recorder.
pub trait RemoteShellFactory {
    fn shell<'a>(
        &'a self,
        to: ShellTarget<'a>,
        cancel: &'a CancellationToken,
    ) -> Box<dyn RemoteShell + 'a>;
}

// ---------------------------------------------------------------------------
// The swap posture: moved from platform-cli's `node_prep.rs` (2.16g decision 6) with their
// tests (B61); `node prep` imports the predicates and probe commands it shares.
// ---------------------------------------------------------------------------

/// Path of the canonical swapfile provisioned by 2.16g.
pub const SWAPFILE_PATH: &str = "/swapfile";

/// The exact fstab line 2.16g persists (design decision 2 / Q11). The
/// idempotency predicate matches the WHOLE line incl. `sw,nofail` so an
/// old bare `/swapfile` entry with different options is NOT mistaken for
/// ours.
const SWAP_FSTAB_LINE: &str = "/swapfile none swap sw,nofail 0 0";
// ===========================================================================
// Version gate — SEMVER minor, numeric NOT lexical.
// ===========================================================================

/// Parses a kubelet/k3s version string (`v1.35.5+k3s1`, `1.34.0`, …) into
/// its `(major, minor)` pair, comparing numerically. Returns the parsed
/// pair, or `None` if the string does not carry a `major.minor` prefix.
///
/// The leading `v` is stripped; anything after the minor (`.5+k3s1`) is
/// ignored. Both components must parse as integers — a numeric compare,
/// so `1.9 < 1.34` (lexically `"9" > "34"` is the trap this avoids).
pub fn parse_k8s_major_minor(version: &str) -> Option<(u64, u64)> {
    let v = version.trim().trim_start_matches('v');
    let mut parts = v.split('.');
    let major: u64 = parts.next()?.trim().parse().ok()?;
    // The minor may be followed by `+k3s1` / `-rc1` / etc. — take only the
    // leading run of digits.
    let minor_field = parts.next()?;
    let minor_digits: String = minor_field
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let minor: u64 = minor_digits.parse().ok()?;
    Some((major, minor))
}

/// `true` when the parsed version is ≥1.34 (the `NoSwap` GA gate),
/// comparing the minor NUMERICALLY (so `1.35 ≥ 1.34` and, critically,
/// `1.9 < 1.34`). Returns `false` on an unparseable version — the caller
/// turns that into the same REFUSE-with-hint as a genuine `<1.34`.
pub fn k8s_ge_134(version: &str) -> bool {
    match parse_k8s_major_minor(version) {
        Some((major, minor)) => major > 1 || (major == 1 && minor >= 34),
        None => false,
    }
}
// ===========================================================================
// Idempotency predicates — pure functions of remote-command output.
// ===========================================================================

/// `true` when `swapon --show` output reports `/swapfile` already active
/// (design decision D2 / P11). `swapon --show` prints a header + one line
/// per active swap area; we match the NAME column being our swapfile.
pub fn swap_already_active(swapon_show_output: &str) -> bool {
    swapon_show_output
        .lines()
        .any(|line| line.split_whitespace().next() == Some(SWAPFILE_PATH))
}

/// `true` when `/etc/fstab` already carries OUR full swap entry — matched
/// on the WHOLE normalised line incl. `sw,nofail` (design decision Q11).
/// A bare `^/swapfile` prefix match would skip an OLD entry with different
/// options; we require the exact tuple so a re-run is a genuine no-op only
/// when the persisted line is truly ours.
pub fn fstab_has_swap_entry(fstab_contents: &str) -> bool {
    fstab_contents.lines().any(|line| {
        // Normalise runs of whitespace to a single space so an entry with
        // tab-separated columns still matches the canonical spaced form.
        let normalised = line.split_whitespace().collect::<Vec<_>>().join(" ");
        normalised == SWAP_FSTAB_LINE
    })
}

/// `true` when `/swapfile` is an ORPHAN: the file exists on disk but is
/// NOT currently active (`swapon --show`) AND is NOT persisted in fstab
/// (design decision Q11). An orphan is a half-provisioned or
/// partially-rolled-back remnant — the caller surfaces it and either
/// reuses (skip the `dd`) or removes it, rather than silently `dd`-ing
/// over a live-but-unlisted file.
pub fn orphan_swapfile(
    swapfile_exists: bool,
    swapon_show_output: &str,
    fstab_contents: &str,
) -> bool {
    swapfile_exists
        && !swap_already_active(swapon_show_output)
        && !fstab_has_swap_entry(fstab_contents)
}
/// A single reported field: `Known(value)` when the source answered,
/// `Unknown` when it was unreachable (SSH down, jsonpath empty, …). The
/// renderer prints `Unknown` as `unknown` so a degraded result is loud.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum Field {
    /// The source answered with this value.
    Known(String),
    /// The source was unreachable / gave no answer.
    Unknown,
}

/// The classified provision state, derived from the breadcrumb + the live
/// probes (design decision 6). Drives the leading one-line verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SwapProvisionState {
    /// Swap is live (`swapon --show` reports `/swapfile`); carries the size
    /// column when known.
    Active { size: Option<String> },
    /// The undocumented `APPRAFTER_SKIP_NODE_SWAP` hook was set at provision
    /// — the node was installed one-shot, no swap, deliberately.
    SkippedByEnv,
    /// The node's k8s is `<1.34` — the NoSwap GA gate is not met; the fix is
    /// a k3s upgrade.
    Ineligible { detail: String },
    /// The node is eligible (≥1.34 + cgroup2) but no swap is applied yet —
    /// the actionable state: run `apprafter node prep`.
    EligibleNotApplied,
    /// The bootstrap swap step ran and FAILED (the FAIL-SOFT breadcrumb) —
    /// the node started cushionless.
    ProvisionFailed { detail: String },
    /// `/swapfile` exists on disk but is neither active nor in fstab — an
    /// orphan remnant of a half-provision / partial rollback.
    OrphanSwapfile,
    /// Neither the breadcrumb nor the live probes could be read (SSH down and
    /// no other signal) — the state is genuinely unknown.
    Unknown,
}

/// The whole reported node-swap posture — the pure renderer's sole input.
/// Every field carries its own `Known`/`Unknown` so a partial (SSH-down)
/// result is representable without failing wholesale (design decision 6 /
/// Q10). The `state` is the classified verdict; `ssh_available` records
/// whether the SSH probe connected at all (drives the degradation banner).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NodeSwapState {
    /// The node's name: the kube API's, else the SSH hostname's; `None` when neither
    /// answered (the CLI prints `<unknown>`, B5).
    pub node_name: Option<String>,
    /// Whether the SSH probe reached the node (false ⇒ SSH fields degrade).
    pub ssh_available: bool,
    /// The classified verdict.
    pub state: SwapProvisionState,

    // --- kube-API sourced (`[api]`) — available without SSH. ---
    /// `failSwapOn` from `configz` (expected `false` when applied).
    pub fail_swap_on: Field,
    /// `swapBehavior` from `configz` (expected `NoSwap` when applied ≥1.34).
    pub swap_behavior: Field,
    /// `status.nodeInfo.swap.capacity` off the Node object.
    pub swap_capacity: Field,
    /// `status.nodeInfo.kubeletVersion` off the Node object.
    pub kubelet_version: Field,

    // --- SSH sourced (`[ssh]`) — `Unknown` when SSH is down. ---
    /// Live `swapon --show` summary line for `/swapfile` (name/size/used).
    pub swapon: Field,
    /// `vm.swappiness` sysctl.
    pub swappiness: Field,
    /// `GOMEMLIMIT` from the k3s.service environment.
    pub gomemlimit: Field,
    /// The raw `/var/lib/apprafter/swap-provision.status` breadcrumb line.
    pub provision_breadcrumb: Field,
}

/// Classifies the [`SwapProvisionState`] from the probed facts (pure). The
/// ORDER matters: a live `/swapfile` in `swapon` is `Active` regardless of
/// what the breadcrumb says; then the breadcrumb's `skipped`/`ineligible`/
/// `failed` verdicts; then an orphan on-disk `/swapfile`; then eligible-vs-
/// unknown when SSH itself was down.
fn classify_state(
    ssh_available: bool,
    swap_active: bool,
    swap_size: Option<String>,
    orphan: bool,
    breadcrumb: &Field,
    api_eligible: Option<bool>,
) -> SwapProvisionState {
    if swap_active {
        return SwapProvisionState::Active { size: swap_size };
    }
    // The breadcrumb is authoritative for the non-active provision verdicts.
    if let Field::Known(line) = breadcrumb {
        let l = line.trim();
        if l.starts_with("skipped") || l.contains(SKIP_NODE_SWAP_ENV) {
            return SwapProvisionState::SkippedByEnv;
        }
        if let Some(rest) = l.strip_prefix("ineligible:") {
            return SwapProvisionState::Ineligible {
                detail: rest.trim().to_string(),
            };
        }
        if let Some(rest) = l.strip_prefix("failed:") {
            return SwapProvisionState::ProvisionFailed {
                detail: rest.trim().to_string(),
            };
        }
        // `applied: …` but not currently active ⇒ the swapfile silently did
        // not reactivate (the `sw,nofail` P9 trap) — treat it as not-applied
        // if there is no orphan, else fall through to the orphan branch.
    }
    if orphan {
        return SwapProvisionState::OrphanSwapfile;
    }
    match api_eligible {
        Some(true) => SwapProvisionState::EligibleNotApplied,
        Some(false) => SwapProvisionState::Ineligible {
            detail: "k8s <1.34".to_string(),
        },
        None => {
            if ssh_available {
                // SSH is up and there is no swap / breadcrumb / orphan, but the
                // kube-API eligibility could not be read — still actionable.
                SwapProvisionState::EligibleNotApplied
            } else {
                SwapProvisionState::Unknown
            }
        }
    }
}

/// `hostname` — doubles as the SSH-reachability probe and the node-name
/// fallback for the report header.
const HOSTNAME_PROBE_COMMAND: &str = "hostname";
/// The live swap listing every idempotency predicate reads.
pub const SWAPON_SHOW_COMMAND: &str = "swapon --show";
/// The fstab read that decides whether swap is PERSISTED.
pub const READ_FSTAB_COMMAND: &str = "cat /etc/fstab";
/// The swappiness sysctl read.
const SWAPPINESS_PROBE_COMMAND: &str = "sysctl -n vm.swappiness";
/// The k3s unit environment read that carries `GOMEMLIMIT`.
const GOMEMLIMIT_PROBE_COMMAND: &str = "systemctl show -p Environment k3s 2>/dev/null";

/// `test -e /swapfile` — the on-disk existence probe. Shared by the apply path
/// and the status path so the two can never drift onto different files.
pub fn swapfile_exists_command() -> String {
    format!("test -e {SWAPFILE_PATH}")
}

/// The read of the provision breadcrumb `node status` classifies from.
fn read_breadcrumb_command() -> String {
    format!("cat {SWAP_PROVISION_STATUS_PATH}")
}

/// The raw facts [`read_with`] gathers from its two sources, before
/// any interpretation. Splitting them out is what makes
/// [`assemble_node_swap_state`] — where every degradation decision lives —
/// testable with no node and no cluster.
struct ProbedFacts {
    /// Node name per the kube-API (`None` when the API could not answer).
    api_node_name: Option<String>,
    /// `failSwapOn` from `configz`.
    fail_swap_on: Field,
    /// `swapBehavior` from `configz`.
    swap_behavior: Field,
    /// `status.nodeInfo.swap.capacity` off the Node object.
    swap_capacity: Field,
    /// `status.nodeInfo.kubeletVersion` off the Node object.
    kubelet_version: Field,
    /// `hostname` over SSH — `None` is the SSH-down signal.
    ssh_node_name: Option<String>,
    /// Raw `swapon --show` (`None` when SSH is down).
    swapon_raw: Option<String>,
    /// Raw `/etc/fstab` (empty when SSH is down).
    fstab_raw: String,
    /// Whether `/swapfile` exists on disk.
    swapfile_exists: bool,
    /// Raw `sysctl -n vm.swappiness`.
    swappiness_raw: Option<String>,
    /// Already-parsed `GOMEMLIMIT`.
    gomemlimit: Field,
    /// Raw provision breadcrumb line.
    breadcrumb_raw: Option<String>,
    /// Whether `APPRAFTER_SKIP_NODE_SWAP` is set in THIS process.
    env_skipped: bool,
}

/// `true` when the kube-API's swap capacity is a positive byte count: the known
/// string, trimmed, parses fully as a `u64` > 0. Unknown, zero, negative,
/// malformed (`4GiB`) and overflowing values do not qualify — the fallback must
/// never fabricate an Active verdict from an unreadable capacity. Pure: no IO,
/// env or clock (WI-528 acceptance 5).
fn api_swap_capacity_positive(field: &Field) -> bool {
    match field {
        Field::Known(v) => v.trim().parse::<u64>().is_ok_and(|n| n > 0),
        Field::Unknown => false,
    }
}

/// Assemble the report value from the probed facts — the pure half of
/// [`read_with`] (design decision 6 / Q10). Extracted so the
/// graceful-degradation rules are testable with no node and no cluster:
///
/// - `ssh_available` is derived SOLELY from the `hostname` probe, so the
///   `[ssh]` fields degrade together and the `[api]` fields do not degrade
///   with them.
/// - The node's name is the kube API's, else the SSH hostname's, else `None` (the CLI's
///   header prints `<unknown>` rather than an empty name).
/// - `APPRAFTER_SKIP_NODE_SWAP` forces the skipped verdict ONLY when swap is
///   not actually active — a node with live swap must never be reported as
///   "skipped" just because the operator happens to have the hook exported.
fn assemble_node_swap_state(f: ProbedFacts) -> NodeSwapState {
    let ssh_available = f.ssh_node_name.is_some();
    let node_name = f.api_node_name.or(f.ssh_node_name);

    let swapon = swapon_summary(f.swapon_raw.as_deref());
    let swappiness = field_or_unknown(f.swappiness_raw);
    let provision_breadcrumb = field_or_unknown(f.breadcrumb_raw);

    // WI-528 acceptance 5: when the SSH read gave NO `swapon` measurement at all
    // (`swapon_raw` is `None` — SSH down, or the probe lost its session; NOT a known
    // output that merely lists no `/swapfile` row, whose `Field::Unknown` display must
    // not gate this), a positive kube-API swap capacity is active-swap evidence: the
    // node has a cushion, so "run node prep" would be wrong advice. A known SSH
    // measurement — active or not — always wins over the possibly stale API capacity.
    // Computed before the env-skip so Active outranks the env hook, a stale breadcrumb
    // and orphan hints exactly as an SSH-Active fact does.
    let api_swap_active = f.swapon_raw.is_none() && api_swap_capacity_positive(&f.swap_capacity);
    let swap_active = f
        .swapon_raw
        .as_deref()
        .map(swap_already_active)
        .unwrap_or(false)
        || api_swap_active;
    let swap_size = f.swapon_raw.as_deref().and_then(swapfile_size_column);
    let orphan = orphan_swapfile(
        f.swapfile_exists,
        f.swapon_raw.as_deref().unwrap_or(""),
        &f.fstab_raw,
    );
    let api_eligible = match &f.kubelet_version {
        Field::Known(v) => Some(k8s_ge_134(v)),
        Field::Unknown => None,
    };
    let state = if f.env_skipped && !swap_active {
        SwapProvisionState::SkippedByEnv
    } else {
        classify_state(
            ssh_available,
            swap_active,
            swap_size,
            orphan,
            &provision_breadcrumb,
            api_eligible,
        )
    };

    NodeSwapState {
        node_name,
        ssh_available,
        state,
        fail_swap_on: f.fail_swap_on,
        swap_behavior: f.swap_behavior,
        swap_capacity: f.swap_capacity,
        kubelet_version: f.kubelet_version,
        swapon,
        swappiness,
        gomemlimit: f.gomemlimit,
        provision_breadcrumb,
    }
}

/// Turns the node-name jsonpath output into `Some(name)`. Extracted from
/// [`read_api`] because the EMPTY case is the one that matters: on a
/// cluster with no nodes `jsonpath={.items[0]…}` exits ZERO with empty stdout,
/// and an empty node name would be interpolated into the `configz` URL as
/// `/api/v1/nodes//proxy/configz` — a request that fails confusingly instead
/// of the field simply degrading to `unknown`.
fn parse_kube_node_name(out: &str) -> Option<String> {
    let name = out.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Pull the two kubelet-config scalars `node status` reports out of one
/// `configz` blob. Extracted from [`read_api`] so the pairing is testable:
/// the two fields must degrade INDEPENDENTLY — a `<1.34` kubelet legitimately
/// has `failSwapOn` and no `swapBehavior`, and reporting both `unknown` there
/// would hide the one fact that IS known.
fn configz_fields(configz_json: &str) -> (Field, Field) {
    (
        configz_scalar(configz_json, "failSwapOn"),
        configz_scalar(configz_json, "swapBehavior"),
    )
}

/// The apiserver node-proxy path that serves a node's live kubelet config.
/// Extracted from [`read_api`] so the shape is pinned — it must go
/// through the `nodes/<n>/proxy` node-proxy (the kubelet's own `configz` is
/// not otherwise reachable from outside the node).
fn configz_raw_path(node: &str) -> String {
    format!("/api/v1/nodes/{node}/proxy/configz")
}

/// Extracts a scalar kubelet-config value from the `configz` JSON blob by
/// key. Pure over the raw text — a tolerant substring scan (the blob is a
/// single-line JSON object; a full serde parse is overkill for two scalars).
fn configz_scalar(configz_json: &str, key: &str) -> Field {
    // Find `"<key>":` then take the following JSON token (bool / string).
    let needle = format!("\"{key}\":");
    let Some(idx) = configz_json.find(&needle) else {
        return Field::Unknown;
    };
    let rest = configz_json[idx + needle.len()..].trim_start();
    let token: String = rest
        .chars()
        .take_while(|c| *c != ',' && *c != '}' && !c.is_whitespace())
        .collect();
    let cleaned = token.trim_matches('"');
    if cleaned.is_empty() {
        Field::Unknown
    } else {
        Field::Known(cleaned.to_string())
    }
}

/// Maps a Node-object jsonpath result to a [`Field`]. Extracted from
/// [`read_api`] because the three "kubectl answered, but with nothing"
/// shapes are the interesting ones: an empty result (the field is absent —
/// `swap.capacity` is simply missing on a node without swap), and kubectl's
/// own `<unknown>` / `<none>` placeholders. All three must render as `unknown`
/// rather than being reported as a literal value like `<none>`.
fn node_field_from_output(out: &str) -> Field {
    let v = out.trim();
    if v.is_empty() || v == "<unknown>" || v == "<none>" {
        Field::Unknown
    } else {
        Field::Known(v.to_string())
    }
}

/// Maps the `systemctl show` probe result to a [`Field`]. Extracted from
/// [`read_with`] so the SSH-failure arm is pinned: a failed probe must
/// degrade to `Unknown`, never be fed to [`parse_gomemlimit`] (whose input
/// would then be a stray error string).
fn gomemlimit_from_probe(probe: Result<String, RemoteFailure>) -> Field {
    match probe {
        Ok(o) => parse_gomemlimit(&o),
        Err(_) => Field::Unknown,
    }
}

/// Extracts `GOMEMLIMIT` from the raw `systemctl show -p Environment k3s`
/// output. systemd renders the WHOLE space-separated `key=val` list behind a
/// SINGLE `Environment=` key prefix — so the real shape is
/// `Environment=GOMEMLIMIT=2GiB` (or `Environment=GOMEMLIMIT=2GiB FOO=bar`,
/// order-independent), NOT a per-token `GOMEMLIMIT=…`. This also tolerates the
/// bare `GOMEMLIMIT=2GiB` shape (`systemctl show … --value`) for robustness.
///
/// Pure over the raw text so the real shapes are unit-testable without a node.
fn parse_gomemlimit(systemctl_output: &str) -> Field {
    for tok in systemctl_output.split_whitespace() {
        // Strip the OPTIONAL `Environment=` key prefix first — the first token
        // of the non-`--value` output is `Environment=GOMEMLIMIT=…`, so a raw
        // `strip_prefix("GOMEMLIMIT=")` on it would miss the real value.
        let tok = tok.strip_prefix("Environment=").unwrap_or(tok);
        if let Some(v) = tok.strip_prefix("GOMEMLIMIT=") {
            if !v.is_empty() {
                return Field::Known(v.to_string());
            }
        }
    }
    Field::Unknown
}

/// Wraps an optional command output as a `Field`, trimming; empty → `Unknown`.
fn field_or_unknown(out: Option<String>) -> Field {
    match out {
        Some(s) if !s.trim().is_empty() => Field::Known(s.trim().to_string()),
        _ => Field::Unknown,
    }
}

/// Renders the `swapon --show` output down to a one-line summary of OUR
/// `/swapfile` row (`/swapfile file 4G 0B -2`), or `Unknown` when SSH gave
/// no output / the file is not listed.
fn swapon_summary(swapon_show: Option<&str>) -> Field {
    let Some(text) = swapon_show else {
        return Field::Unknown;
    };
    for line in text.lines() {
        if line.split_whitespace().next() == Some(SWAPFILE_PATH) {
            let normalised = line.split_whitespace().collect::<Vec<_>>().join(" ");
            return Field::Known(normalised);
        }
    }
    Field::Unknown
}

/// Pulls the SIZE column (3rd) of OUR `/swapfile` row out of `swapon --show`.
/// `swapon --show` columns are `NAME TYPE SIZE USED PRIO`.
fn swapfile_size_column(swapon_show: &str) -> Option<String> {
    swapon_show.lines().find_map(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.first() == Some(&SWAPFILE_PATH) {
            cols.get(2).map(|s| s.to_string())
        } else {
            None
        }
    })
}

// ---------------------------------------------------------------------------
// The report and the read (d5-f)
// ---------------------------------------------------------------------------

/// What `node status` read (B15, B66, B69): the swap posture — every field `Known` or
/// `Unknown`, as the CLI prints it — and why a part could not be read: the `[api]` group
/// (`api_unread`), the configz read alone (`config_unread`), the `[ssh]` group or a later probe
/// that lost its session (`ssh_unread`, also when `swap.ssh_available`). A field `Unknown`
/// with no reason is one the source answered without.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NodeStatusReport {
    pub swap: NodeSwapState,
    /// Why no `[api]` field could be read; `None` when the cluster answered the node list.
    pub api_unread: Option<ApiUnread>,
    /// The kubelet's configz read's failure (`failSwapOn`, `swapBehavior`) in kubectl's words
    /// (`Kube::raw`'s, B72); `None` when it answered or was not asked.
    pub config_unread: Option<String>,
    /// Why the `[ssh]` group, or part of it, could not be read (B69): the first probe's reason,
    /// else the first later probe that opened no session; `None` when every probe opened one.
    pub ssh_unread: Option<SshUnread>,
}

/// Why the kube API's fields could not be read at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ApiUnread {
    /// The cluster could not be read: the access or the node list failed, as `reach` says
    /// (`ClusterReach::from_error`).
    NotReached { reach: ClusterReach },
    /// The cluster refused the node list with a 403 (these credentials may not list nodes):
    /// the read's own refusal, never a reach (B70; critic round, finding 7).
    Forbidden { error: UiError },
    /// The cluster answered and lists no node.
    NoNode,
}

/// `node status`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NodeStatus {
    /// The provider gives the server no public IPv4 address yet (cloud-init): nothing was read
    /// (Deviation 5 of the d5-f plan).
    NoAddress { server_id: u64 },
    /// The node was read. Boxed: beside `NoAddress`'s eight bytes the report's several hundred
    /// are clippy's `large_enum_variant` (critic round, finding 4); serde and ts-rs see through.
    Read { report: Box<NodeStatusReport> },
}

/// `kubectl get nodes -o json`: T1 is one node, so the list's first item is the node — today's
/// `{.items[0]…}` reads, as JSON (B66).
const NODES: KubeGet<'static> = KubeGet {
    resource: "nodes",
    name: None,
    scope: KubeScope::Default,
};

/// `apprafter node status` (B15, B16, B66, B67): the provider's address for the server
/// `state.json` records, by id (`target::public_address`: no server is `not_provisioned`, a
/// deleted one `server_missing`); then the kube API's fields over one [`ClusterAccess`] — whose
/// failure leaves the `[api]` group unknown with its reach, never the command — and the seven
/// probes over the shell `shells` builds for the node (the `[ssh]` group, likewise). The CLI's
/// ssh records a first host key in the target's known_hosts, as before; the desktop's writes
/// none (B68). `NoAddress` when the server has no public IPv4 yet. `Err` for what the
/// command's refusals were (no server, a deleted one, no token, the provider) and a cancel.
pub fn status(
    ctx: &Context,
    target: &TargetRef,
    shells: &dyn RemoteShellFactory,
    cancel: &CancellationToken,
) -> CoreResult<NodeStatus> {
    let address = public_address(ctx, target, cancel)?;
    let Some(host) = address.ipv4 else {
        return Ok(NodeStatus::NoAddress {
            server_id: address.server_id,
        });
    };
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let known_hosts = paths.known_hosts_file();
    // The target's configured public key (`target show`'s SSH key): the desktop's
    // inspection resolves its private half — the named target's own pair, not the
    // CLI's default (WI-974). A config that cannot be read keeps today's default
    // identity, as a target that names no key does.
    let configured_key = cli_core::target::load_target_config(&ctx.store(), target.name())
        .ok()
        .and_then(|config| config.ssh_key_path);
    let access = ClusterAccess::open(ctx, target, cancel);
    let kube = match &access {
        Ok(access) => Ok(access.kube()),
        Err(e) => Err(ClusterReach::from_error(e)),
    };
    let to = ShellTarget {
        host: &host,
        known_hosts: &known_hosts,
        configured_key: configured_key.as_deref(),
    };
    let shell = shells.shell(to, cancel);
    let skip = ctx.overrides().skip_node_swap;
    let report = read_with(kube, shell.as_ref(), skip, cancel)?;
    Ok(NodeStatus::Read {
        report: Box::new(report),
    })
}

/// The read over a cluster (`kube`, or why there is none) and a shell on the node, every OS:
/// tests give it a `FakeKube` and a scripted shell. The kube API's fields first — the node
/// list, then the kubelet's configz — then the seven probes, each degrading on its own as
/// before (2.16g decision 6). `skip_env` is the CLI's `APPRAFTER_SKIP_NODE_SWAP` (B15). `Err`
/// only for a cancel: a read whose token tripped asks nothing more (B84).
pub fn read_with(
    kube: Result<&dyn Kube, ClusterReach>,
    shell: &dyn RemoteShell,
    skip_env: bool,
    cancel: &CancellationToken,
) -> CoreResult<NodeStatusReport> {
    cancel.check()?;
    let api = read_api(kube, cancel)?;
    let probe = |command: &str| -> CoreResult<Result<String, RemoteFailure>> {
        let answer = shell.run_remote(command);
        cancel.check()?;
        Ok(answer)
    };
    // A single cheap probe decides SSH reachability (`hostname` also names the node when the
    // kube API could not); the rest run whatever it said, as before.
    let hostname = probe(HOSTNAME_PROBE_COMMAND)?;
    let swapon = probe(SWAPON_SHOW_COMMAND)?;
    let fstab = probe(READ_FSTAB_COMMAND)?;
    let swapfile = probe(swapfile_exists_command().as_str())?;
    let swappiness = probe(SWAPPINESS_PROBE_COMMAND)?;
    let gomemlimit = probe(GOMEMLIMIT_PROBE_COMMAND)?;
    let breadcrumb = probe(read_breadcrumb_command().as_str())?;
    // B69: the group's reason is the first probe's, from the facts ssh gave; else the first
    // later probe that opened no session (a connection lost, no answer within the bound), so
    // its field never reads `unknown` as an answer. A later probe that ran and exited non-zero
    // (`test -e` of an absent file) is the node's answer (critic round, finding 5).
    let later = [
        &swapon,
        &fstab,
        &swapfile,
        &swappiness,
        &gomemlimit,
        &breadcrumb,
    ];
    let ssh_unread = match &hostname {
        Ok(_) => lost_session(&later),
        Err(RemoteFailure::NoSession(why)) => Some(why.clone()),
        Err(RemoteFailure::Exit { code, line }) => Some(SshUnread::Failed {
            exit: *code,
            line: line.clone(),
        }),
        Err(RemoteFailure::Cancelled) => return Err(CoreError::Cancelled),
    };
    let swap = assemble_node_swap_state(ProbedFacts {
        api_node_name: api.node_name,
        fail_swap_on: api.fail_swap_on,
        swap_behavior: api.swap_behavior,
        swap_capacity: api.swap_capacity,
        kubelet_version: api.kubelet_version,
        ssh_node_name: hostname.ok().map(|s| s.trim().to_string()),
        swapon_raw: swapon.ok(),
        fstab_raw: fstab.unwrap_or_default(),
        swapfile_exists: swapfile.is_ok(),
        swappiness_raw: swappiness.ok(),
        gomemlimit: gomemlimit_from_probe(gomemlimit),
        breadcrumb_raw: breadcrumb.ok(),
        // `APPRAFTER_SKIP_NODE_SWAP` at status time forces the skipped verdict (the operator
        // asks "what did I get" with the same hook set), only when no swap is live.
        env_skipped: skip_env,
    });
    Ok(NodeStatusReport {
        swap,
        api_unread: api.unread,
        config_unread: api.config_unread,
        ssh_unread,
    })
}

/// The reason of the first probe in `probes` that opened no session (B69; critic round).
fn lost_session(probes: &[&Result<String, RemoteFailure>]) -> Option<SshUnread> {
    probes.iter().find_map(|probe| match probe {
        Err(RemoteFailure::NoSession(lost)) => Some(lost.clone()),
        _ => None,
    })
}

/// The kube API's half of the read.
struct ApiRead {
    node_name: Option<String>,
    fail_swap_on: Field,
    swap_behavior: Field,
    swap_capacity: Field,
    kubelet_version: Field,
    unread: Option<ApiUnread>,
    config_unread: Option<String>,
}

impl ApiRead {
    /// Nothing read: every field unknown, for `why`.
    fn unread(why: ApiUnread) -> ApiRead {
        ApiRead {
            node_name: None,
            fail_swap_on: Field::Unknown,
            swap_behavior: Field::Unknown,
            swap_capacity: Field::Unknown,
            kubelet_version: Field::Unknown,
            unread: Some(why),
            config_unread: None,
        }
    }
}

/// The node list's first node — its name, `kubeletVersion` and swap capacity, with today's
/// handling of an empty result, `<none>` and `<unknown>` (B66) — then its configz through the
/// API server's node proxy. A failed list leaves every field unknown with its reach (a 403
/// with its own reason, B70); a failed configz leaves its two fields unknown with kubectl's
/// line. `Err` only for a cancel.
fn read_api(
    kube: Result<&dyn Kube, ClusterReach>,
    cancel: &CancellationToken,
) -> CoreResult<ApiRead> {
    let kube = match kube {
        Ok(kube) => kube,
        Err(reach) => return Ok(ApiRead::unread(ApiUnread::NotReached { reach })),
    };
    let nodes = match kube.get(&NODES, cancel) {
        Ok(Some(nodes)) => nodes,
        Ok(None) => return Ok(ApiRead::unread(ApiUnread::NoNode)),
        Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
        // B70 (d5-b's hand-off): a 403 is this read's own refusal, never a reach.
        Err(e) if matches!(kube_error_kind(&e), Some(KubeErrorKind::Forbidden)) => {
            let error = UiError::from(&e);
            return Ok(ApiRead::unread(ApiUnread::Forbidden { error }));
        }
        Err(e) => {
            let reach = ClusterReach::from_error(&e);
            return Ok(ApiRead::unread(ApiUnread::NotReached { reach }));
        }
    };
    let node = &nodes["items"][0];
    let Some(name) = parse_kube_node_name(&json_text(&node["metadata"]["name"])) else {
        return Ok(ApiRead::unread(ApiUnread::NoNode));
    };
    let info = &node["status"]["nodeInfo"];
    let (fail_swap_on, swap_behavior, config_unread) =
        match kube.raw(&configz_raw_path(&name), cancel) {
            Ok(Ok(configz)) => {
                let (fail_swap_on, swap_behavior) = configz_fields(&configz.to_string());
                (fail_swap_on, swap_behavior, None)
            }
            Ok(Err(reason)) => (Field::Unknown, Field::Unknown, Some(reason)),
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(e) => (Field::Unknown, Field::Unknown, Some(e.to_string())),
        };
    Ok(ApiRead {
        node_name: Some(name),
        fail_swap_on,
        swap_behavior,
        swap_capacity: node_field_from_output(&json_text(&info["swap"]["capacity"])),
        kubelet_version: node_field_from_output(&json_text(&info["kubeletVersion"])),
        unread: None,
        config_unread,
    })
}

/// A JSON scalar as kubectl's jsonpath printed it: a string as it is, a number or a boolean in
/// JSON's spelling (`status.nodeInfo.swap.capacity` is a number); anything else — absent,
/// `null`, an object — as nothing.
fn json_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `swapon --show` with our swapfile active, and an fstab that persists it: copies of
    /// `node prep`'s pre-apply fixtures, which the moved assembly tests share.
    const ACTIVE_SWAPON: &str = "NAME      TYPE SIZE USED PRIO\n/swapfile file 4G   0B   -2\n";
    const OUR_FSTAB: &str = "UUID=x / ext4 defaults 0 1\n/swapfile none swap sw,nofail 0 0\n";

    // ---- GOMEMLIMIT parse (Fix 1: systemd `Environment=` key prefix) -----

    #[test]
    fn parse_gomemlimit_strips_environment_key_prefix() {
        // The REAL non-`--value` shape: systemd puts the whole key=val list
        // behind ONE `Environment=` key prefix.
        assert_eq!(
            parse_gomemlimit("Environment=GOMEMLIMIT=2GiB"),
            Field::Known("2GiB".into())
        );
    }

    #[test]
    fn parse_gomemlimit_first_of_multiple_vars() {
        assert_eq!(
            parse_gomemlimit("Environment=GOMEMLIMIT=2GiB FOO=bar"),
            Field::Known("2GiB".into())
        );
    }

    #[test]
    fn parse_gomemlimit_not_first_of_multiple_vars() {
        // Order-independent: only the FIRST token carries the `Environment=`
        // prefix, later tokens are bare `key=val`.
        assert_eq!(
            parse_gomemlimit("Environment=FOO=bar GOMEMLIMIT=2GiB"),
            Field::Known("2GiB".into())
        );
    }

    #[test]
    fn parse_gomemlimit_bare_value_shape() {
        // The `systemctl show … --value` shape (key prefix already stripped).
        assert_eq!(
            parse_gomemlimit("GOMEMLIMIT=2GiB"),
            Field::Known("2GiB".into())
        );
    }

    #[test]
    fn parse_gomemlimit_absent_is_unknown() {
        // Empty environment (`Environment=`), an unrelated var, and empty
        // output all → Unknown.
        assert_eq!(parse_gomemlimit("Environment="), Field::Unknown);
        assert_eq!(parse_gomemlimit("Environment=FOO=bar"), Field::Unknown);
        assert_eq!(parse_gomemlimit(""), Field::Unknown);
    }

    #[test]
    fn parse_gomemlimit_empty_value_is_unknown() {
        // `GOMEMLIMIT=` with no value must NOT report a bogus empty Known.
        assert_eq!(parse_gomemlimit("Environment=GOMEMLIMIT="), Field::Unknown);
    }

    #[test]
    fn parse_gomemlimit_real_world_edge_shapes() {
        // The REAL `systemctl show` output always carries a trailing newline —
        // `split_whitespace` absorbs it (the dogfood-facing shape).
        assert_eq!(
            parse_gomemlimit("Environment=GOMEMLIMIT=2GiB\n"),
            Field::Known("2GiB".into())
        );
        // A value with an embedded `=` is returned verbatim (strip_prefix stops
        // at the FIRST `GOMEMLIMIT=`), not truncated.
        assert_eq!(
            parse_gomemlimit("Environment=GOMEMLIMIT=KEY=VALUE"),
            Field::Known("KEY=VALUE".into())
        );
        // Case-sensitive: systemd's env key is uppercase `GOMEMLIMIT` — a
        // lowercased key must NOT match.
        assert_eq!(
            parse_gomemlimit("Environment=gomemlimit=2GiB"),
            Field::Unknown
        );
    }

    #[test]
    fn parse_major_minor_handles_suffixes_and_missing_parts() {
        assert_eq!(parse_k8s_major_minor("v1.35.5+k3s1"), Some((1, 35)));
        assert_eq!(parse_k8s_major_minor("1.34"), Some((1, 34)));
        assert_eq!(parse_k8s_major_minor("v2.0.0"), Some((2, 0)));
        assert_eq!(parse_k8s_major_minor("garbage"), None);
        assert_eq!(parse_k8s_major_minor(""), None);
    }

    // ---- (c) idempotency predicates incl. orphan ------------------------

    #[test]
    fn swap_active_predicate_matches_swapfile_name_column() {
        let show = "NAME      TYPE      SIZE USED PRIO\n/swapfile file      4G   0B   -2\n";
        assert!(swap_already_active(show));
        // A DIFFERENT swap area (a partition) must NOT count as our file.
        let other = "NAME      TYPE      SIZE USED PRIO\n/dev/sda2 partition 2G   0B   -2\n";
        assert!(!swap_already_active(other));
        assert!(!swap_already_active(""));
    }

    #[test]
    fn fstab_predicate_requires_full_line_incl_nofail() {
        // Our exact line matches (incl. tab-normalisation).
        assert!(fstab_has_swap_entry(
            "UUID=... / ext4 defaults 0 1\n/swapfile none swap sw,nofail 0 0\n"
        ));
        assert!(fstab_has_swap_entry(
            "/swapfile\tnone\tswap\tsw,nofail\t0\t0\n"
        ));
        // An OLD bare entry with DIFFERENT options must NOT match — a
        // `^/swapfile` prefix would wrongly skip re-persisting ours (Q11).
        assert!(
            !fstab_has_swap_entry("/swapfile none swap defaults 0 0\n"),
            "a different-options /swapfile entry must NOT satisfy the full-line predicate"
        );
        assert!(!fstab_has_swap_entry(""));
    }

    #[test]
    fn orphan_predicate_true_only_when_present_inactive_and_not_in_fstab() {
        // Present on disk, not active, not in fstab → ORPHAN.
        assert!(orphan_swapfile(true, "NAME TYPE\n", ""));
        // Present + ACTIVE → not an orphan (it's live).
        assert!(!orphan_swapfile(
            true,
            "NAME TYPE SIZE\n/swapfile file 4G\n",
            ""
        ));
        // Present + in fstab → not an orphan (fully provisioned).
        assert!(!orphan_swapfile(
            true,
            "NAME TYPE\n",
            "/swapfile none swap sw,nofail 0 0\n"
        ));
        // Absent on disk → never an orphan.
        assert!(!orphan_swapfile(false, "NAME TYPE\n", ""));
    }

    // ---- (e) status classifier + probe helpers --------------------------

    #[test]
    fn classify_active_beats_breadcrumb() {
        // A live /swapfile is Active even if the breadcrumb said ineligible.
        let st = classify_state(
            true,
            true,
            Some("4G".into()),
            false,
            &Field::Known("ineligible: k3s v1.33 < 1.34".into()),
            Some(true),
        );
        assert_eq!(
            st,
            SwapProvisionState::Active {
                size: Some("4G".into())
            }
        );
    }

    #[test]
    fn classify_breadcrumb_ineligible_and_failed_and_skipped() {
        assert_eq!(
            classify_state(
                true,
                false,
                None,
                false,
                &Field::Known("ineligible: cgroup tmpfs != cgroup2fs".into()),
                None,
            ),
            SwapProvisionState::Ineligible {
                detail: "cgroup tmpfs != cgroup2fs".into()
            }
        );
        assert_eq!(
            classify_state(
                true,
                false,
                None,
                false,
                &Field::Known("failed: swap step errored at provision".into()),
                Some(true),
            ),
            SwapProvisionState::ProvisionFailed {
                detail: "swap step errored at provision".into()
            }
        );
        assert_eq!(
            classify_state(
                true,
                false,
                None,
                false,
                &Field::Known(format!("skipped: {SKIP_NODE_SWAP_ENV} set")),
                Some(true),
            ),
            SwapProvisionState::SkippedByEnv
        );
    }

    #[test]
    fn classify_eligible_not_applied_and_orphan_and_unknown() {
        // No breadcrumb, eligible per api, not active, no orphan → actionable.
        assert_eq!(
            classify_state(true, false, None, false, &Field::Unknown, Some(true)),
            SwapProvisionState::EligibleNotApplied
        );
        // Orphan on disk → orphan verdict.
        assert_eq!(
            classify_state(true, false, None, true, &Field::Unknown, None),
            SwapProvisionState::OrphanSwapfile
        );
        // SSH down and no signal at all → Unknown.
        assert_eq!(
            classify_state(false, false, None, false, &Field::Unknown, None),
            SwapProvisionState::Unknown
        );
    }

    #[test]
    fn configz_scalar_extracts_bool_and_string() {
        let json = r#"{"kubeletconfig":{"failSwapOn":false,"swapBehavior":"NoSwap","x":1}}"#;
        assert_eq!(
            configz_scalar(json, "failSwapOn"),
            Field::Known("false".into())
        );
        assert_eq!(
            configz_scalar(json, "swapBehavior"),
            Field::Known("NoSwap".into())
        );
        assert_eq!(configz_scalar(json, "missing"), Field::Unknown);
    }

    #[test]
    fn swapon_summary_and_size_pick_our_row() {
        let show = "NAME      TYPE SIZE USED PRIO\n/swapfile file 4G   0B   -2\n";
        assert_eq!(
            swapon_summary(Some(show)),
            Field::Known("/swapfile file 4G 0B -2".into())
        );
        assert_eq!(swapfile_size_column(show), Some("4G".into()));
        // No SSH output → Unknown.
        assert_eq!(swapon_summary(None), Field::Unknown);
        // A different swap area is not our row.
        let other = "NAME TYPE SIZE\n/dev/sda2 partition 2G\n";
        assert_eq!(swapon_summary(Some(other)), Field::Unknown);
        assert_eq!(swapfile_size_column(other), None);
    }

    #[test]
    fn field_or_unknown_trims_and_maps_empty() {
        assert_eq!(
            field_or_unknown(Some("  10 \n".into())),
            Field::Known("10".into())
        );
        assert_eq!(field_or_unknown(Some("   ".into())), Field::Unknown);
        assert_eq!(field_or_unknown(None), Field::Unknown);
    }

    // ---- (n) status assembly from raw probes ------------------------------

    /// A `ProbedFacts` for a healthy, fully-probed node; tests override the
    /// one field they are about.
    fn healthy_facts() -> ProbedFacts {
        ProbedFacts {
            api_node_name: Some("api-node".into()),
            fail_swap_on: Field::Known("false".into()),
            swap_behavior: Field::Known("NoSwap".into()),
            swap_capacity: Field::Known("4294967296".into()),
            kubelet_version: Field::Known("v1.35.5+k3s1".into()),
            ssh_node_name: Some("ssh-node".into()),
            swapon_raw: Some(ACTIVE_SWAPON.to_string()),
            fstab_raw: OUR_FSTAB.to_string(),
            swapfile_exists: true,
            swappiness_raw: Some("10\n".into()),
            gomemlimit: Field::Known("2GiB".into()),
            breadcrumb_raw: Some("applied: swap 4096 MiB\n".into()),
            env_skipped: false,
        }
    }

    #[test]
    fn assemble_prefers_the_api_node_name_and_falls_back_in_order() {
        // The kube-API name is the authoritative one; the SSH hostname is only
        // a fallback for the header, and `<unknown>` is the last resort — an
        // empty header would read as a rendering bug.
        assert_eq!(
            assemble_node_swap_state(healthy_facts())
                .node_name
                .as_deref(),
            Some("api-node")
        );

        let ssh_only = ProbedFacts {
            api_node_name: None,
            ..healthy_facts()
        };
        assert_eq!(
            assemble_node_swap_state(ssh_only).node_name.as_deref(),
            Some("ssh-node")
        );

        let neither = ProbedFacts {
            api_node_name: None,
            ssh_node_name: None,
            ..healthy_facts()
        };
        assert_eq!(assemble_node_swap_state(neither).node_name, None);
    }

    #[test]
    fn assemble_derives_ssh_availability_solely_from_the_hostname_probe() {
        // INVARIANT (Q10): SSH being down must degrade ONLY the [ssh] fields.
        // The [api] fields come from the cached out-of-cluster kubeconfig and
        // must keep their values.
        let down = ProbedFacts {
            ssh_node_name: None,
            swapon_raw: None,
            fstab_raw: String::new(),
            swapfile_exists: false,
            swappiness_raw: None,
            gomemlimit: Field::Unknown,
            breadcrumb_raw: None,
            ..healthy_facts()
        };
        let s = assemble_node_swap_state(down);
        assert!(!s.ssh_available);
        assert_eq!(s.swapon, Field::Unknown);
        assert_eq!(s.swappiness, Field::Unknown);
        assert_eq!(s.provision_breadcrumb, Field::Unknown);
        // …while the kube-API fields survive.
        assert_eq!(s.kubelet_version, Field::Known("v1.35.5+k3s1".into()));
        assert_eq!(s.fail_swap_on, Field::Known("false".into()));

        // And a reachable node reports available.
        assert!(assemble_node_swap_state(healthy_facts()).ssh_available);
    }

    #[test]
    fn assemble_reads_size_and_swappiness_out_of_the_raw_probe_output() {
        let s = assemble_node_swap_state(healthy_facts());
        assert_eq!(
            s.state,
            SwapProvisionState::Active {
                size: Some("4G".into())
            },
            "the size column must come from the swapon row"
        );
        assert_eq!(s.swapon, Field::Known("/swapfile file 4G 0B -2".into()));
        assert_eq!(s.swappiness, Field::Known("10".into()));
    }

    #[test]
    fn assemble_env_skip_never_masks_live_swap() {
        // INVARIANT: `APPRAFTER_SKIP_NODE_SWAP` exported in the OPERATOR's
        // shell says nothing about what the node actually has. Reporting
        // `skipped` for a node with live swap would be a flat lie.
        let skipped_but_live = ProbedFacts {
            env_skipped: true,
            ..healthy_facts()
        };
        assert_eq!(
            assemble_node_swap_state(skipped_but_live).state,
            SwapProvisionState::Active {
                size: Some("4G".into())
            }
        );

        // With no swap on the node, the hook DOES pick the skipped verdict.
        let skipped_and_absent = ProbedFacts {
            env_skipped: true,
            swapon_raw: Some("NAME TYPE SIZE USED PRIO\n".into()),
            fstab_raw: String::new(),
            swapfile_exists: false,
            breadcrumb_raw: None,
            ..healthy_facts()
        };
        assert_eq!(
            assemble_node_swap_state(skipped_and_absent).state,
            SwapProvisionState::SkippedByEnv
        );
    }

    #[test]
    fn assemble_flags_an_orphan_swapfile_from_the_raw_probes() {
        let orphan = ProbedFacts {
            swapon_raw: Some("NAME TYPE SIZE USED PRIO\n".into()),
            fstab_raw: "UUID=x / ext4 defaults 0 1\n".into(),
            swapfile_exists: true,
            breadcrumb_raw: None,
            ..healthy_facts()
        };
        assert_eq!(
            assemble_node_swap_state(orphan).state,
            SwapProvisionState::OrphanSwapfile
        );
    }

    // ---- (o) classifier branches the earlier tests left open --------------

    #[test]
    fn classify_reports_ineligible_when_the_api_says_the_kubelet_is_old() {
        // The kube-API eligibility (not the breadcrumb) is what makes a node
        // with no breadcrumb at all ineligible.
        assert_eq!(
            classify_state(true, false, None, false, &Field::Unknown, Some(false)),
            SwapProvisionState::Ineligible {
                detail: "k8s <1.34".to_string()
            }
        );
    }

    #[test]
    fn classify_stays_actionable_when_ssh_is_up_but_the_api_is_silent() {
        // SSH answered, nothing is provisioned, and the kube-API could not be
        // read: still tell the operator to run `node prep` rather than
        // reporting the state as unknowable.
        assert_eq!(
            classify_state(true, false, None, false, &Field::Unknown, None),
            SwapProvisionState::EligibleNotApplied
        );
    }

    #[test]
    fn classify_does_not_trust_an_applied_breadcrumb_over_a_dead_swapfile() {
        // INVARIANT (the P9 `sw,nofail` trap): the breadcrumb says the swap was
        // applied, but `swapon` says it is not live — e.g. it silently failed
        // to reactivate after a reboot. That node must read as NOT applied, or
        // the operator believes it has a cushion it does not have.
        assert_eq!(
            classify_state(
                true,
                false,
                None,
                false,
                &Field::Known("applied (retrofit): swap 4096 MiB".into()),
                Some(true),
            ),
            SwapProvisionState::EligibleNotApplied
        );
    }

    // ---- (p) kube-API output parsers -------------------------------------

    #[test]
    fn kube_node_name_parse_rejects_an_empty_result() {
        // INVARIANT: on a cluster with no nodes the jsonpath exits ZERO with
        // empty stdout. An empty name would be interpolated into the configz
        // URL as `/api/v1/nodes//proxy/configz`, which fails confusingly
        // instead of the field simply degrading to `unknown`.
        assert_eq!(
            parse_kube_node_name(" node-1 \n"),
            Some("node-1".to_string())
        );
        assert_eq!(parse_kube_node_name("  \n"), None);
        assert_eq!(parse_kube_node_name(""), None);
    }

    #[test]
    fn node_field_maps_kubectls_placeholders_to_unknown() {
        // kubectl prints its own `<none>` / `<unknown>` placeholders for absent
        // jsonpath targets; reporting those verbatim would render
        // `swap.capacity : <none>` as if it were a value.
        assert_eq!(node_field_from_output(""), Field::Unknown);
        assert_eq!(node_field_from_output("  \n"), Field::Unknown);
        assert_eq!(node_field_from_output("<none>"), Field::Unknown);
        assert_eq!(node_field_from_output("<unknown>"), Field::Unknown);
        assert_eq!(
            node_field_from_output(" 4294967296 \n"),
            Field::Known("4294967296".into())
        );
    }

    #[test]
    fn configz_path_goes_through_the_apiserver_node_proxy() {
        // The kubelet's `configz` is not reachable from outside the node; it
        // has to be proxied through the apiserver's `nodes/<n>/proxy`.
        assert_eq!(
            configz_raw_path("node-1"),
            "/api/v1/nodes/node-1/proxy/configz"
        );
    }

    #[test]
    fn configz_fields_degrade_independently() {
        // INVARIANT: a <1.34 kubelet legitimately reports `failSwapOn` and no
        // `swapBehavior`. Reporting both `unknown` there would hide the one
        // fact that IS known — and it is the fact that says whether the
        // drop-in landed at all.
        assert_eq!(
            configz_fields(r#"{"failSwapOn":false,"swapBehavior":"NoSwap"}"#),
            (Field::Known("false".into()), Field::Known("NoSwap".into()))
        );
        assert_eq!(
            configz_fields(r#"{"failSwapOn":false}"#),
            (Field::Known("false".into()), Field::Unknown)
        );
        assert_eq!(configz_fields("{}"), (Field::Unknown, Field::Unknown));
    }

    #[test]
    fn gomemlimit_probe_failure_degrades_instead_of_parsing_an_error() {
        // A failed SSH must never be handed to the parser — its error text
        // could contain anything.
        assert_eq!(
            gomemlimit_from_probe(Ok("Environment=GOMEMLIMIT=2GiB".into())),
            Field::Known("2GiB".into())
        );
        assert_eq!(
            gomemlimit_from_probe(Err(RemoteFailure::Exit {
                code: Some(1),
                line: Some("ssh root@host command failed: GOMEMLIMIT=bogus".into()),
            })),
            Field::Unknown,
            "a failed probe must degrade, not be parsed"
        );
    }

    // ---- (q) the full status probe pass over a scripted remote shell ------

    /// A [`RemoteShell`] that answers from a fixed script and records every
    /// command it was asked to run. An unscripted command is an `Err`, which
    /// is exactly what a real node does for a command it cannot satisfy — so a
    /// typo'd probe string shows up as a degraded field rather than passing.
    struct MockShell {
        answers: Vec<(&'static str, &'static str)>,
        asked: std::cell::RefCell<Vec<String>>,
    }

    impl MockShell {
        fn new(answers: Vec<(&'static str, &'static str)>) -> Self {
            Self {
                answers,
                asked: std::cell::RefCell::new(Vec::new()),
            }
        }
        fn unreachable() -> Self {
            Self::new(Vec::new())
        }
    }

    impl RemoteShell for MockShell {
        fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
            self.asked.borrow_mut().push(command.to_string());
            match self.answers.iter().find(|(c, _)| *c == command) {
                Some((_, out)) => Ok((*out).to_string()),
                None => Err(RemoteFailure::NoSession(SshUnread::Unreachable {
                    line: format!("no route to host: {command}"),
                })),
            }
        }
    }

    #[test]
    fn status_probe_reads_every_ssh_field_off_the_node() {
        // INVARIANT: each `[ssh]` field has its OWN probe command, and every
        // one of them is issued. The probes are all best-effort
        // (`.ok()`/`unwrap_or_default()`), so a mistyped command does NOT
        // error — it silently yields `unknown`, which is why the command set
        // is pinned here rather than left to the live walk.
        let shell = MockShell::new(vec![
            ("hostname", "node-1\n"),
            (
                "swapon --show",
                "NAME      TYPE SIZE USED PRIO\n/swapfile file 4G   0B   -2\n",
            ),
            (
                "cat /etc/fstab",
                "UUID=x / ext4 defaults 0 1\n/swapfile none swap sw,nofail 0 0\n",
            ),
            ("test -e /swapfile", ""),
            ("sysctl -n vm.swappiness", "10\n"),
            (
                "systemctl show -p Environment k3s 2>/dev/null",
                "Environment=GOMEMLIMIT=2GiB\n",
            ),
            (
                "cat /var/lib/apprafter/swap-provision.status",
                "applied: swap 4096 MiB\n",
            ),
        ]);

        // No cached kubeconfig ⇒ the [api] fields short-circuit to Unknown
        // without spawning kubectl; the [ssh] half is what is under test.
        let s = read(&shell);

        assert!(s.ssh_available);
        assert_eq!(s.node_name.as_deref(), Some("node-1"));
        assert_eq!(
            s.state,
            SwapProvisionState::Active {
                size: Some("4G".into())
            }
        );
        assert_eq!(s.swapon, Field::Known("/swapfile file 4G 0B -2".into()));
        assert_eq!(s.swappiness, Field::Known("10".into()));
        assert_eq!(s.gomemlimit, Field::Known("2GiB".into()));
        assert_eq!(
            s.provision_breadcrumb,
            Field::Known("applied: swap 4096 MiB".into())
        );
        // The kube-API half stays Unknown — it has no kubeconfig to read.
        assert_eq!(s.kubelet_version, Field::Unknown);
        assert_eq!(s.swap_behavior, Field::Unknown);

        // Every scripted probe was actually issued (none was dropped).
        let asked = shell.asked.borrow().clone();
        for (cmd, _) in &shell.answers {
            assert!(
                asked.iter().any(|a| a == cmd),
                "probe `{cmd}` was never run; ran {asked:?}"
            );
        }
    }

    #[test]
    fn status_probe_degrades_every_ssh_field_when_the_node_is_unreachable() {
        // INVARIANT (Q10 / decision 6): an unreachable node must still produce
        // a report — `ssh_available: false`, every [ssh] field `unknown`, a
        // `<unknown>` header, and the `Unknown` verdict — rather than failing
        // the command outright.
        let shell = MockShell::unreachable();
        let s = read(&shell);

        assert!(!s.ssh_available);
        assert_eq!(s.node_name, None);
        assert_eq!(s.state, SwapProvisionState::Unknown);
        assert_eq!(s.swapon, Field::Unknown);
        assert_eq!(s.swappiness, Field::Unknown);
        assert_eq!(s.gomemlimit, Field::Unknown);
        assert_eq!(s.provision_breadcrumb, Field::Unknown);
        // A failed `test -e` must not be read as "the swapfile is there" —
        // that would report a phantom orphan on an unreachable node.
        assert_ne!(s.state, SwapProvisionState::OrphanSwapfile);
    }

    #[test]
    fn status_probe_reports_a_node_whose_swap_never_came_back() {
        // The P9 `sw,nofail` trap end-to-end: the breadcrumb says applied, the
        // fstab entry is there, but `swapon` lists nothing and the file is
        // gone. That node has no cushion and must read as actionable.
        let shell = MockShell::new(vec![
            ("hostname", "node-1\n"),
            ("swapon --show", "NAME TYPE SIZE USED PRIO\n"),
            (
                "cat /etc/fstab",
                "UUID=x / ext4 defaults 0 1\n/swapfile none swap sw,nofail 0 0\n",
            ),
            ("sysctl -n vm.swappiness", "10\n"),
            (
                "cat /var/lib/apprafter/swap-provision.status",
                "applied (retrofit): swap 4096 MiB\n",
            ),
        ]);
        let s = read(&shell);
        assert!(s.ssh_available);
        assert_eq!(s.swapon, Field::Unknown);
        assert_eq!(s.state, SwapProvisionState::EligibleNotApplied);
    }

    #[test]
    fn configz_scalar_treats_an_empty_token_as_unknown() {
        // A present-but-empty value must not be reported as a blank Known —
        // `swapBehavior : ` reads as "configured to nothing".
        assert_eq!(
            configz_scalar(r#"{"swapBehavior":"","failSwapOn":false}"#, "swapBehavior"),
            Field::Unknown
        );
        assert_eq!(
            configz_scalar(r#"{"swapBehavior":,"x":1}"#, "swapBehavior"),
            Field::Unknown
        );
    }

    // ---- d5-f: the read over FakeKube and a scripted shell; `status` over a mocked provider -

    use crate::cluster::NoClusterWhy;
    use crate::fixtures::node::{configz, nodes, KUBELET_VERSION, SWAP_CAPACITY};
    use crate::kube::{raw_args, FakeKube, FakeReply};

    /// The access a read gets when there is no cluster to read (no kubeconfig cached).
    fn no_cluster() -> ClusterReach {
        ClusterReach::NoCluster {
            why: NoClusterWhy::NotCached,
        }
    }

    /// `kube` as the read takes it.
    fn over(kube: &FakeKube) -> Result<&dyn Kube, ClusterReach> {
        Ok(kube)
    }

    /// The read over a scripted shell and no cluster: the swap posture the probes give (the
    /// moved probe tests' call, in place of the IO wrapper they called).
    fn read(shell: &MockShell) -> NodeSwapState {
        read_with(Err(no_cluster()), shell, false, &CancellationToken::new())
            .expect("a read that is not cancelled answers")
            .swap
    }

    const CONFIGZ_PATH: &str = "/api/v1/nodes/solo-1/proxy/configz";

    /// A one-node cluster answering both kube reads: a 1.35 kubelet with 4 GiB of swap, NoSwap.
    fn cluster() -> FakeKube {
        FakeKube::new()
            .on_get(
                &NODES,
                FakeReply::Out(nodes(KUBELET_VERSION, Some(SWAP_CAPACITY)).to_string()),
            )
            .on_raw(CONFIGZ_PATH, FakeReply::Out(configz(false, Some("NoSwap"))))
    }

    /// The seven probes of a node whose swap is active.
    fn swap_active_script() -> Vec<(&'static str, &'static str)> {
        vec![
            ("hostname", "solo-1\n"),
            ("swapon --show", ACTIVE_SWAPON),
            ("cat /etc/fstab", OUR_FSTAB),
            ("test -e /swapfile", ""),
            ("sysctl -n vm.swappiness", "10\n"),
            (
                "systemctl show -p Environment k3s 2>/dev/null",
                "Environment=GOMEMLIMIT=2GiB\n",
            ),
            (
                "cat /var/lib/apprafter/swap-provision.status",
                "applied: swap 4096 MiB\n",
            ),
        ]
    }

    fn swap_active() -> MockShell {
        MockShell::new(swap_active_script())
    }

    /// A shell every command of which fails with `failure`; it records what it was asked.
    struct Failing {
        failure: RemoteFailure,
        asked: std::cell::RefCell<Vec<String>>,
    }

    impl Failing {
        fn new(failure: RemoteFailure) -> Self {
            Failing {
                failure,
                asked: std::cell::RefCell::new(Vec::new()),
            }
        }
    }

    impl RemoteShell for Failing {
        fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
            self.asked.borrow_mut().push(command.to_string());
            Err(self.failure.clone())
        }
    }

    /// A scripted shell that trips `cancel` as each command runs (a lock landing mid-read).
    struct Tripping<'a> {
        inner: MockShell,
        cancel: &'a CancellationToken,
    }

    impl RemoteShell for Tripping<'_> {
        fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
            self.cancel.cancel();
            self.inner.run_remote(command)
        }
    }

    /// B66: the kube API's four fields from two reads — the node list (name, kubelet version,
    /// swap capacity, a number) and the kubelet's configz — and nothing else asked.
    #[test]
    fn the_api_fields_come_from_the_node_list_and_configz() {
        let kube = cluster();
        let r = read_with(
            over(&kube),
            &swap_active(),
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(r.swap.node_name.as_deref(), Some("solo-1"));
        assert_eq!(r.swap.kubelet_version, Field::Known(KUBELET_VERSION.into()));
        assert_eq!(r.swap.swap_capacity, Field::Known("4294967296".into()));
        assert_eq!(r.swap.fail_swap_on, Field::Known("false".into()));
        assert_eq!(r.swap.swap_behavior, Field::Known("NoSwap".into()));
        assert_eq!(
            (r.api_unread, r.config_unread, r.ssh_unread),
            (None, None, None)
        );
        assert_eq!(kube.calls(), vec![NODES.args(), raw_args(CONFIGZ_PATH)]);
        kube.assert_all_answered();
    }

    /// B66: today's handling of what kubectl's jsonpath printed — empty, `<none>`, `<unknown>`
    /// — holds for the JSON read: such a field, or an absent one, is unknown, never a value.
    #[test]
    fn kubectls_placeholders_and_absent_fields_read_unknown() {
        for kubelet in ["", "<none>", "<unknown>"] {
            let kube = cluster().on_get(&NODES, FakeReply::Out(nodes(kubelet, None).to_string()));
            let r = read_with(
                over(&kube),
                &swap_active(),
                false,
                &CancellationToken::new(),
            )
            .unwrap();
            assert_eq!(r.swap.kubelet_version, Field::Unknown, "{kubelet:?}");
            assert_eq!(r.swap.swap_capacity, Field::Unknown, "{kubelet:?}");
            assert_eq!(r.api_unread, None, "{kubelet:?}");
        }
    }

    /// A cluster that lists no node: the `[api]` group unknown as `no_node`, no configz asked;
    /// SSH names the node.
    #[test]
    fn a_cluster_with_no_node_says_so_and_asks_no_configz() {
        let empty = r#"{"apiVersion":"v1","kind":"List","items":[]}"#;
        let kube = FakeKube::new().on_get(&NODES, FakeReply::Out(empty.into()));
        let r = read_with(
            over(&kube),
            &swap_active(),
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(r.api_unread, Some(ApiUnread::NoNode));
        assert_eq!(r.swap.kubelet_version, Field::Unknown);
        assert_eq!(
            r.swap.node_name.as_deref(),
            Some("solo-1"),
            "named by SSH's hostname"
        );
        assert_eq!(kube.calls(), vec![NODES.args()]);
    }

    /// A configz read the cluster refuses leaves its two fields unknown with kubectl's line
    /// (`Kube::raw`'s words, B72); the node list's fields stand.
    #[test]
    fn a_refused_configz_names_its_reason_and_keeps_the_node_lists_fields() {
        let refused =
            "Error from server (Forbidden): nodes \"solo-1\" is forbidden: cannot get nodes/proxy";
        let kube = cluster().on_raw(
            CONFIGZ_PATH,
            FakeReply::Fail {
                exit: 1,
                stderr: format!("{refused}\n"),
            },
        );
        let r = read_with(
            over(&kube),
            &swap_active(),
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(r.swap.fail_swap_on, Field::Unknown);
        assert_eq!(r.swap.swap_behavior, Field::Unknown);
        assert_eq!(r.config_unread.as_deref(), Some(refused));
        assert_eq!(r.swap.kubelet_version, Field::Known(KUBELET_VERSION.into()));
        assert_eq!(r.api_unread, None);
    }

    /// B16, B70: a node list refused with a 401 leaves the `[api]` group unknown as
    /// `unauthorized`; the `[ssh]` group is read all the same.
    #[test]
    fn a_401_on_the_node_list_is_unauthorized_and_ssh_still_reads() {
        let kube = FakeKube::new().otherwise(FakeReply::Fail {
            exit: 1,
            stderr: "error: You must be logged in to the server (Unauthorized)\n".into(),
        });
        let r = read_with(
            over(&kube),
            &swap_active(),
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(
            matches!(
                r.api_unread,
                Some(ApiUnread::NotReached {
                    reach: ClusterReach::Unauthorized { .. }
                })
            ),
            "{:?}",
            r.api_unread
        );
        assert!(r.swap.ssh_available);
        assert_eq!(
            r.swap.swapon,
            Field::Known("/swapfile file 4G 0B -2".into())
        );
        assert_eq!(kube.calls(), vec![NODES.args()]);
    }

    /// A cluster that never answers the node list is `unreachable` (our own deadline, d5-b).
    #[test]
    fn a_silent_cluster_is_unreachable() {
        let kube = FakeKube::new().on_get(&NODES, FakeReply::Silent);
        let r = read_with(
            over(&kube),
            &swap_active(),
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(
            matches!(
                r.api_unread,
                Some(ApiUnread::NotReached {
                    reach: ClusterReach::Unreachable { .. }
                })
            ),
            "{:?}",
            r.api_unread
        );
    }

    /// No cluster to read: every `[api]` field unknown, the reach said, nothing asked of a
    /// cluster — what `api_fields_unknown_without_kubeconfig_never_spawn` pinned of the
    /// dropped jsonpath reads (Deviation 6).
    #[test]
    fn api_fields_are_unknown_without_a_cluster() {
        let r = read_with(
            Err(no_cluster()),
            &swap_active(),
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        for field in [
            &r.swap.kubelet_version,
            &r.swap.fail_swap_on,
            &r.swap.swap_behavior,
            &r.swap.swap_capacity,
        ] {
            assert_eq!(field, &Field::Unknown);
        }
        assert_eq!(
            r.api_unread,
            Some(ApiUnread::NotReached {
                reach: no_cluster()
            })
        );
        assert_eq!(r.config_unread, None);
    }

    /// B69: the `[ssh]` group's reason is the first probe's — the facts ssh gave — and each of
    /// the seven probes is still issued, each degrading on its own as before.
    #[test]
    fn the_ssh_group_says_why_from_the_first_probe() {
        let shell = Failing::new(RemoteFailure::NoSession(SshUnread::HostUnknown));
        let r = read_with(Err(no_cluster()), &shell, false, &CancellationToken::new()).unwrap();
        assert_eq!(r.ssh_unread, Some(SshUnread::HostUnknown));
        assert!(!r.swap.ssh_available);
        assert_eq!(shell.asked.borrow().len(), 7);
    }

    /// A first probe that ran and exited non-zero: no SSH fields, its exit and line the reason.
    #[test]
    fn a_first_probe_that_exits_non_zero_is_failed_with_its_line() {
        let shell = Failing::new(RemoteFailure::Exit {
            code: Some(127),
            line: Some("sh: hostname: not found".into()),
        });
        let r = read_with(Err(no_cluster()), &shell, false, &CancellationToken::new()).unwrap();
        assert_eq!(
            r.ssh_unread,
            Some(SshUnread::Failed {
                exit: Some(127),
                line: Some("sh: hostname: not found".into())
            })
        );
    }

    /// A node that answers `hostname` and fails every later probe with the failure it holds.
    struct AfterHostname(RemoteFailure);

    impl RemoteShell for AfterHostname {
        fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
            if command == "hostname" {
                Ok("solo-1\n".to_string())
            } else {
                Err(self.0.clone())
            }
        }
    }

    /// B69 (critic round, finding 5): a probe after `hostname` that opened no session — a
    /// dropped connection, no answer within the bound — gives the `[ssh]` group its reason, so
    /// its field never reads `unknown` as if the node had answered without it; a later probe
    /// that ran and exited non-zero (`test -e` of an absent file) is the node's answer.
    #[test]
    fn a_later_probe_that_opens_no_session_names_why() {
        let lost = AfterHostname(RemoteFailure::NoSession(SshUnread::NoAnswer { secs: 12 }));
        let r = read_with(Err(no_cluster()), &lost, false, &CancellationToken::new()).unwrap();
        assert!(r.swap.ssh_available);
        assert_eq!(r.swap.swapon, Field::Unknown);
        assert_eq!(r.ssh_unread, Some(SshUnread::NoAnswer { secs: 12 }));
        let ran = AfterHostname(RemoteFailure::Exit {
            code: Some(1),
            line: None,
        });
        let r = read_with(Err(no_cluster()), &ran, false, &CancellationToken::new()).unwrap();
        assert_eq!(r.ssh_unread, None);
    }

    /// B70 (d5-b's hand-off; critic round, finding 7): a node list the cluster refuses with a
    /// 403 is the `[api]` group's own refusal, never a reach; the `[ssh]` group is read all the
    /// same.
    #[test]
    fn a_403_on_the_node_list_is_forbidden_not_a_reach() {
        let refused =
            "Error from server (Forbidden): nodes is forbidden: User \"x\" cannot list nodes";
        let kube = FakeKube::new().on_get(
            &NODES,
            FakeReply::Fail {
                exit: 1,
                stderr: format!("{refused}\n"),
            },
        );
        let r = read_with(
            over(&kube),
            &swap_active(),
            false,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(
            matches!(r.api_unread, Some(ApiUnread::Forbidden { .. })),
            "{:?}",
            r.api_unread
        );
        assert!(r.swap.ssh_available);
        assert_eq!(kube.calls(), vec![NODES.args()]);
    }

    /// A read whose token tripped before it began asks nothing (B84): no probe runs.
    #[test]
    fn a_cancelled_read_asks_nothing() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let shell = swap_active();
        assert!(matches!(
            read_with(Err(no_cluster()), &shell, false, &cancel),
            Err(CoreError::Cancelled)
        ));
        assert!(shell.asked.borrow().is_empty());
    }

    /// A cancel that lands while a probe runs ends the read there: no further probe.
    #[test]
    fn a_cancel_between_probes_stops_the_read() {
        let cancel = CancellationToken::new();
        let shell = Tripping {
            inner: swap_active(),
            cancel: &cancel,
        };
        assert!(matches!(
            read_with(Err(no_cluster()), &shell, false, &cancel),
            Err(CoreError::Cancelled)
        ));
        assert_eq!(*shell.inner.asked.borrow(), ["hostname"]);
    }

    /// B15: the CLI's `APPRAFTER_SKIP_NODE_SWAP` (the read's `skip_env`) gives the skipped
    /// verdict to a node without live swap; without it the same node is eligible.
    #[test]
    fn the_skip_gives_the_skipped_verdict_to_a_node_without_swap() {
        let bare = || {
            MockShell::new(vec![
                ("hostname", "solo-1\n"),
                ("swapon --show", "NAME TYPE SIZE USED PRIO\n"),
                ("cat /etc/fstab", "UUID=x / ext4 defaults 0 1\n"),
            ])
        };
        let cancel = CancellationToken::new();
        let skipped = read_with(Err(no_cluster()), &bare(), true, &cancel).unwrap();
        assert_eq!(skipped.swap.state, SwapProvisionState::SkippedByEnv);
        let plain = read_with(Err(no_cluster()), &bare(), false, &cancel).unwrap();
        assert_eq!(plain.swap.state, SwapProvisionState::EligibleNotApplied);
    }

    // ---- WI-528 acceptance 5: the API swap fallback when SSH gave no measurement ----

    /// Facts for the API-fallback cases: the SSH probes gave nothing (`swapon_raw` is
    /// `None` — the ABSENT measurement the fallback gates on, not a known output whose
    /// `/swapfile` row is merely missing), no orphan hints, while the kube API answered
    /// with 4 GiB of swap on an eligible kubelet.
    fn api_swap_facts() -> ProbedFacts {
        ProbedFacts {
            ssh_node_name: None,
            swapon_raw: None,
            fstab_raw: String::new(),
            swapfile_exists: false,
            swappiness_raw: None,
            gomemlimit: Field::Unknown,
            breadcrumb_raw: None,
            ..healthy_facts()
        }
    }

    /// SSH is down and the `swapon` measurement is absent, but the kube API reports a
    /// positive swap capacity: the node has a cushion, so the verdict is Active — never
    /// the old "run node prep" advice — with no fabricated SSH size, a truthful
    /// `ssh_available: false`, `swapon: unknown`, and the raw API capacity kept.
    #[test]
    fn api_swap_when_ssh_is_unavailable_is_active() {
        let s = assemble_node_swap_state(api_swap_facts());
        assert_eq!(s.state, SwapProvisionState::Active { size: None });
        assert!(!s.ssh_available);
        assert_eq!(s.swapon, Field::Unknown);
        assert_eq!(
            s.swap_capacity,
            Field::Known("4294967296".into()),
            "the raw API capacity must survive"
        );
    }

    /// The hostname answered but the `swapon` probe still gave nothing: the measurement
    /// is absent (`swapon_raw` is `None`), so the API evidence makes the node Active
    /// while SSH itself reports available and its `swapon` field stays unknown.
    #[test]
    fn api_swap_when_swapon_is_unavailable_after_hostname_is_active() {
        let facts = ProbedFacts {
            ssh_node_name: Some("ssh-node".into()),
            ..api_swap_facts()
        };
        let s = assemble_node_swap_state(facts);
        assert_eq!(s.state, SwapProvisionState::Active { size: None });
        assert!(s.ssh_available);
        assert_eq!(s.swapon, Field::Unknown);
    }

    /// A KNOWN SSH measurement of no active swap — a header only, empty output, or
    /// another device's row, each displayed `unknown` because none of them is OUR
    /// `/swapfile` row — is not an absent one: it keeps its EligibleNotApplied verdict
    /// and is never overridden by the possibly stale API capacity, for a reachable node
    /// and a dead one alike. One table, six rows, no orphan hints.
    #[test]
    fn api_swap_known_inactive_ssh_wins_over_api_capacity() {
        let tables = [
            "NAME TYPE SIZE USED PRIO\n",
            "",
            "NAME TYPE SIZE USED PRIO\n/dev/sda2 partition 2G 0B -2\n",
        ];
        for hostname in [None, Some("ssh-node")] {
            for table in tables {
                let facts = ProbedFacts {
                    ssh_node_name: hostname.map(Into::into),
                    swapon_raw: Some(table.into()),
                    ..api_swap_facts()
                };
                let s = assemble_node_swap_state(facts);
                assert_eq!(
                    s.state,
                    SwapProvisionState::EligibleNotApplied,
                    "table {table:?}, hostname {hostname:?}"
                );
                assert_eq!(s.swapon, Field::Unknown, "table {table:?}");
            }
        }
    }

    /// A KNOWN active SSH fact keeps its precedence AND its reported size: the SSH row's
    /// `2G` wins over the API's 4 GiB — the size stays SSH-only, the API bytes stay in
    /// the capacity field, and nothing is fabricated.
    #[test]
    fn api_swap_known_active_ssh_keeps_its_reported_size() {
        let ssh_two_g = "NAME      TYPE SIZE USED PRIO\n/swapfile file 2G   0B   -2\n";
        let facts = ProbedFacts {
            swapon_raw: Some(ssh_two_g.into()),
            ..healthy_facts()
        };
        let s = assemble_node_swap_state(facts);
        assert_eq!(
            s.state,
            SwapProvisionState::Active {
                size: Some("2G".into())
            }
        );
        assert_eq!(s.swapon, Field::Known("/swapfile file 2G 0B -2".into()));
        assert_eq!(s.swap_capacity, Field::Known("4294967296".into()));
    }

    /// An absent, unknown, zero, negative, non-numeric or overflowing API capacity must
    /// never fabricate an Active verdict: with the SSH measurement absent the verdict
    /// stays the old actionable one, and the capacity field keeps its original value.
    #[test]
    fn api_swap_invalid_or_absent_capacity_does_not_activate() {
        let capacities = [
            Field::Unknown,
            Field::Known("0".into()),
            Field::Known("-1".into()),
            Field::Known("4GiB".into()),
            Field::Known("18446744073709551616".into()),
            Field::Known("".into()),
            Field::Known("not a number".into()),
        ];
        for capacity in capacities {
            let facts = ProbedFacts {
                swap_capacity: capacity.clone(),
                ..api_swap_facts()
            };
            let s = assemble_node_swap_state(facts);
            assert_eq!(
                s.state,
                SwapProvisionState::EligibleNotApplied,
                "capacity {capacity:?}"
            );
            assert_eq!(&s.swap_capacity, &capacity, "capacity must stay as read");
        }
    }

    /// INVARIANT: the operator's `APPRAFTER_SKIP_NODE_SWAP` hook says nothing about the
    /// node when SSH gave no measurement — API-evidenced active swap beats the env skip,
    /// with the SSH side still truthful (unknown, down). The skip applies only when no
    /// swap is live.
    #[test]
    fn api_swap_active_evidence_beats_env_skip() {
        let facts = ProbedFacts {
            env_skipped: true,
            ..api_swap_facts()
        };
        let s = assemble_node_swap_state(facts);
        assert_eq!(s.state, SwapProvisionState::Active { size: None });
        assert!(!s.ssh_available);
        assert_eq!(s.swapon, Field::Unknown);
    }

    /// API-evidenced active swap enters the same active precedence as a known SSH-active
    /// fact: it beats a skipped or failed breadcrumb and a partial orphan hint (the file
    /// exists, fstab has no entry), even when the kubelet version is unknown. Outside the
    /// fallback these hints keep their old precedence.
    #[test]
    fn api_swap_active_evidence_beats_breadcrumbs_and_orphan_hints() {
        let skipped = ProbedFacts {
            breadcrumb_raw: Some(format!("skipped: {SKIP_NODE_SWAP_ENV} set")),
            ..api_swap_facts()
        };
        assert_eq!(
            assemble_node_swap_state(skipped).state,
            SwapProvisionState::Active { size: None }
        );

        let failed = ProbedFacts {
            breadcrumb_raw: Some("failed: swap step errored at provision".into()),
            ..api_swap_facts()
        };
        assert_eq!(
            assemble_node_swap_state(failed).state,
            SwapProvisionState::Active { size: None }
        );

        let orphan = ProbedFacts {
            swapfile_exists: true,
            ..api_swap_facts()
        };
        assert_eq!(
            assemble_node_swap_state(orphan).state,
            SwapProvisionState::Active { size: None }
        );

        let unknown_kubelet_orphan = ProbedFacts {
            kubelet_version: Field::Unknown,
            swapfile_exists: true,
            ..api_swap_facts()
        };
        assert_eq!(
            assemble_node_swap_state(unknown_kubelet_orphan).state,
            SwapProvisionState::Active { size: None }
        );
    }

    /// The read end-to-end: a cluster that answers (the API capacity row stands) and a
    /// node whose every probe opens no session. The verdict is Active on the API
    /// evidence, the SSH group keeps its truthful unknown `swapon`, availability and the
    /// first probe's reason; all seven scripted probes were asked of the fake shell.
    #[test]
    fn api_swap_read_keeps_ssh_unknown_and_its_reason() {
        let kube = cluster();
        let why = SshUnread::Unreachable {
            line: "ssh: connect to host 203.0.113.10 port 22: Connection refused".into(),
        };
        let shell = Failing::new(RemoteFailure::NoSession(why.clone()));
        let r = read_with(over(&kube), &shell, false, &CancellationToken::new()).unwrap();
        assert_eq!(r.swap.state, SwapProvisionState::Active { size: None });
        assert_eq!(r.swap.swap_capacity, Field::Known("4294967296".into()));
        assert_eq!(r.swap.swapon, Field::Unknown);
        assert!(!r.swap.ssh_available);
        assert_eq!(r.ssh_unread, Some(why));
        assert_eq!(r.api_unread, None);
        assert_eq!(r.config_unread, None);
        assert_eq!(shell.asked.borrow().len(), 7);
        kube.assert_all_answered();
    }

    /// The report as the desktop reads it (d5-g exports the types): camelCase fields, tagged
    /// unions.
    #[test]
    fn the_report_serialises_as_the_desktop_reads_it() {
        let swap = NodeSwapState {
            node_name: Some("solo-1".into()),
            ssh_available: false,
            state: SwapProvisionState::Active {
                size: Some("4G".into()),
            },
            fail_swap_on: Field::Known("false".into()),
            swap_behavior: Field::Unknown,
            swap_capacity: Field::Unknown,
            kubelet_version: Field::Known("v1.35.5+k3s1".into()),
            swapon: Field::Unknown,
            swappiness: Field::Unknown,
            gomemlimit: Field::Unknown,
            provision_breadcrumb: Field::Unknown,
        };
        let report = NodeStatusReport {
            swap,
            api_unread: None,
            config_unread: Some("forbidden".into()),
            ssh_unread: Some(SshUnread::HostUnknown),
        };
        let json = serde_json::to_value(NodeStatus::Read {
            report: Box::new(report),
        })
        .unwrap();
        let r = &json["report"];
        assert_eq!(json["status"], "read");
        assert_eq!(r["swap"]["nodeName"], "solo-1");
        assert_eq!(
            r["swap"]["state"],
            serde_json::json!({"status": "active", "size": "4G"})
        );
        assert_eq!(
            r["swap"]["failSwapOn"],
            serde_json::json!({"status": "known", "value": "false"})
        );
        assert_eq!(
            r["swap"]["swapBehavior"],
            serde_json::json!({"status": "unknown"})
        );
        assert_eq!(r["configUnread"], "forbidden");
        assert_eq!(r["sshUnread"], serde_json::json!({"kind": "host_unknown"}));
        assert_eq!(
            serde_json::to_value(NodeStatus::NoAddress { server_id: 42 }).unwrap(),
            serde_json::json!({"status": "no_address", "serverId": 42})
        );
    }

    /// A store at a fresh root: target `prod` with token `tok`, the active one; provisioned
    /// (server 42) when `provisioned`. The context names `url` as the provider and no tool
    /// path, so `kubectl` resolves nowhere and the cluster's access fails before any secret is
    /// opened (d5-b's order).
    fn store(url: &str, provisioned: bool) -> (tempfile::TempDir, Context, TargetRef) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::for_desktop(dir.path().to_path_buf(), url);
        cli_core::save_target(
            &ctx.store(),
            &cli_core::Target {
                name: "prod".into(),
                config: cli_core::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    ..Default::default()
                },
                credentials: cli_core::TargetCredentials {
                    hetzner_token: Some("tok".into()),
                },
            },
        )
        .unwrap();
        if provisioned {
            let state = dir.path().join("state/prod/.apprafter");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(
                state.join("state.json"),
                r#"{"hetzner_cloud":{"server_id":42,"server_name":"prod-node"}}"#,
            )
            .unwrap();
        }
        let target = TargetRef::named(&ctx, "prod").unwrap();
        (dir, ctx, target)
    }

    fn server_body(ipv4: &str) -> String {
        format!(
            r#"{{"server":{{"id":42,"name":"prod-node","status":"running","labels":{{}},"public_net":{{"ipv4":{ipv4},"ipv6":{{"ip":"2001:db8:1::/64"}}}}}}}}"#
        )
    }

    /// A factory that records where each shell would connect and hands out a scripted one.
    struct Recorder {
        script: Vec<(&'static str, &'static str)>,
        seen: std::cell::RefCell<Vec<(String, std::path::PathBuf)>>,
    }

    impl Recorder {
        fn new(script: Vec<(&'static str, &'static str)>) -> Self {
            Recorder {
                script,
                seen: std::cell::RefCell::new(Vec::new()),
            }
        }
    }

    impl RemoteShellFactory for Recorder {
        fn shell<'a>(
            &'a self,
            to: ShellTarget<'a>,
            _cancel: &'a CancellationToken,
        ) -> Box<dyn RemoteShell + 'a> {
            self.seen
                .borrow_mut()
                .push((to.host.to_string(), to.known_hosts.to_path_buf()));
            Box::new(MockShell::new(self.script.clone()))
        }
    }

    /// B66, B67: the address is the provider's answer for server 42, by id; the shell is built
    /// for it and the target's known_hosts; a cluster that cannot be opened (no `kubectl` on
    /// this context's path) leaves the `[api]` group unknown with its reach while the `[ssh]`
    /// group is read.
    #[test]
    fn status_reads_the_node_the_provider_names() {
        let mut server = mockito::Server::new();
        let route = server
            .mock("GET", "/v1/servers/42")
            .match_header("authorization", "Bearer tok")
            .with_status(200)
            .with_body(server_body(r#"{"ip":"203.0.113.10"}"#))
            .expect(1)
            .create();
        let (dir, ctx, target) = store(&server.url(), true);
        let shells = Recorder::new(swap_active_script());
        let got = status(&ctx, &target, &shells, &CancellationToken::new()).unwrap();
        route.assert();
        let report = match got {
            NodeStatus::Read { report } => report,
            other => panic!("{other:?}"),
        };
        assert!(
            matches!(
                report.api_unread,
                Some(ApiUnread::NotReached {
                    reach: ClusterReach::ToolMissing { .. }
                })
            ),
            "{:?}",
            report.api_unread
        );
        assert_eq!(
            report.swap.swapon,
            Field::Known("/swapfile file 4G 0B -2".into())
        );
        assert_eq!(
            *shells.seen.borrow(),
            [(
                "203.0.113.10".to_string(),
                dir.path().join("state/prod/.apprafter/known_hosts")
            )]
        );
    }

    /// A server the provider gives no public IPv4 yet: `NoAddress`, and no shell is made.
    #[test]
    fn a_server_without_an_ipv4_is_no_address_and_no_shell_is_made() {
        let mut server = mockito::Server::new();
        let route = server
            .mock("GET", "/v1/servers/42")
            .with_status(200)
            .with_body(server_body("null"))
            .expect(1)
            .create();
        let (_dir, ctx, target) = store(&server.url(), true);
        let shells = Recorder::new(swap_active_script());
        assert_eq!(
            status(&ctx, &target, &shells, &CancellationToken::new()).unwrap(),
            NodeStatus::NoAddress { server_id: 42 }
        );
        route.assert();
        assert!(shells.seen.borrow().is_empty());
    }

    /// B8 (6): a server deleted at the provider (a 404) is `server_missing`.
    #[test]
    fn a_server_deleted_at_the_provider_is_server_missing() {
        let mut server = mockito::Server::new();
        let _route = server
            .mock("GET", "/v1/servers/42")
            .with_status(404)
            .with_body(r#"{"error":{"code":"not_found","message":"server not found"}}"#)
            .create();
        let (_dir, ctx, target) = store(&server.url(), true);
        let shells = Recorder::new(swap_active_script());
        let got = status(&ctx, &target, &shells, &CancellationToken::new());
        assert!(
            matches!(got, Err(CoreError::ServerMissing { server_id: 42, .. })),
            "{got:?}"
        );
        assert!(shells.seen.borrow().is_empty());
    }

    /// A target with no server is `not_provisioned`, and the provider is not asked.
    #[test]
    fn a_target_with_no_server_is_not_provisioned_and_the_provider_is_not_asked() {
        let mut server = mockito::Server::new();
        let route = server.mock("GET", "/v1/servers/42").expect(0).create();
        let (_dir, ctx, target) = store(&server.url(), false);
        let shells = Recorder::new(swap_active_script());
        let got = status(&ctx, &target, &shells, &CancellationToken::new());
        assert!(
            matches!(got, Err(CoreError::NotProvisioned { .. })),
            "{got:?}"
        );
        route.assert();
    }
}
