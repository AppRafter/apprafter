// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The port-forward child (WI-1069 round 2): the argv the open resolution forwards with,
//! the loopback port it may bind, and the readiness rule for kubectl's banner — one small
//! module so both clients' forwards are shaped exactly once. NOTHING here decides what to
//! forward (that is `crate::apps`' [`crate::apps::open_with`] resolution) or words a
//! refusal (that is the caller's, B5); this is the spawn-side mechanics: the pinned
//! `port-forward svc/<service> -n <namespace> <local>:<remote>` argv, the probe for a
//! free loopback port, and what a `Forwarding from …` line must say before it counts as
//! THIS listener's readiness.
//!
//! Loopback only, structurally: the argv carries no `--address`, so kubectl binds
//! loopback alone — and [`forwarding_port`] refuses to ready any banner that names
//! something else, so a forward can never be reported ready on an interface it must not
//! be on. The banner's REMOTE side is parsed as a port and never compared to anything:
//! for a Service forward, kubectl's banner names the pod's resolved `targetPort`, which
//! may differ from the Service port in the argv (`80 -> 8080`) — rejecting on it would
//! refuse valid forwards — while a remote that is not a nonzero numeric port refuses the
//! banner, and a general URL or the child's diagnostics are never trusted here.

use std::ffi::OsString;
use std::io;
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::{child_umask, io_error, KubectlKube};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::process::{run_watched, WatchedOutput};
use crate::report::Reporter;
use crate::tools::ToolId;

// The pure rules' table tests (banner readiness, the argv, the probe) are in the inline
// `tests` module at the bottom — no cluster, no child. The spawn plumbing's REAL child
// tests live beside `crate::cluster::ClusterAccess::app_open`'s entry-point tests, where
// the fixture `kubectl` and the scratch store are already built.

/// The pinned loopback port a caller starts from when it names none — the CLI's own
/// default (`app open`'s `--port`), shared so the clients cannot drift.
pub const DEFAULT_LOCAL_PORT: u16 = 8080;

/// How many consecutive candidates the probe tries from its start — the CLI's own probe
/// window (`8080` through `8089` with the default start).
pub const LOCAL_PORT_PROBES: u16 = 10;

/// Pure — the exact `kubectl port-forward` argv after the client's flags: the verb, the
/// pinned Service (`svc/<name>` — the resolved Service object, never a pod and never a
/// name guessed from the registration), the namespace, and the `local:remote` pair (the
/// pinned loopback port, the resolved remote port). No `--address`: loopback only.
pub fn port_forward_args(
    service: &str,
    namespace: &str,
    local_port: u16,
    remote_port: u16,
) -> Vec<String> {
    vec![
        "port-forward".to_string(),
        format!("svc/{service}"),
        "-n".to_string(),
        namespace.to_string(),
        format!("{local_port}:{remote_port}"),
    ]
}

/// Pure — is this banner address a loopback one: a NUMERIC IP that is itself loopback
/// (`127.0.0.0/8`, `::1` — `IpAddr::is_loopback`), or kubectl's own literal
/// `localhost`. Anything else is not: a LAN address, `0.0.0.0` (every interface, not
/// loopback-only), and non-address text that merely begins like a loopback (`127.foo`,
/// `127.256.0.1`) — a banner address is read as an address or it does not ready.
pub fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Pure — the readiness rule for one stdout line (WI-1069 round 2): a `Forwarding from
/// <address> -> <remote>` banner counts ONLY when the address is loopback
/// ([`is_loopback_host`]), the LOCAL port is the pinned one and not `0`, and the REMOTE
/// side parses as a nonzero numeric port — which it is compared against NOTHING: it is
/// the pod's resolved `targetPort`, free to differ from the Service port in the argv
/// (`80 -> 8080`). `Some` is the numeric loopback port actually bound; `None` is any
/// other line — garbage, another listener's banner, a non-loopback address, an
/// unparsable or zero port on either side, a remote that is not a port at all
/// (`localhost:0` included, whatever the child meant by it).
pub fn forwarding_port(line: &str, pinned: u16) -> Option<u16> {
    let rest = line.strip_prefix("Forwarding from ")?;
    let (address, remote) = rest.split_once(" -> ")?;
    // The remote side is a port the pod answered on: numeric, nonzero — and deliberately
    // never compared to the Service port the argv pinned.
    let remote: u16 = remote.parse().ok()?;
    if remote == 0 {
        return None;
    }
    // `[::1]:port` brackets the IPv6 host; everything else splits on the last colon
    // (a bare `::1` has no port and fails the split).
    let (host, port) = if let Some(bracketed) = address.strip_prefix('[') {
        bracketed.split_once("]:")?
    } else {
        address.rsplit_once(':')?
    };
    if !is_loopback_host(host) {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    if port == 0 || port != pinned {
        return None;
    }
    Some(port)
}

/// The loopback port the forward binds: the first candidate of the probe window from
/// `start` upward that a probe listener on `127.0.0.1` alone can bind, dropped
/// immediately (the CLI's own rule). `start` of `0` is refused by the caller before this
/// is asked — a forward pinned to `0` has no honest address to report, and this probe
/// does not guess one. `None` is the whole window busy.
pub fn free_loopback_port(start: u16) -> Option<u16> {
    for offset in 0..LOCAL_PORT_PROBES {
        let candidate = start.saturating_add(offset);
        if candidate == 0 {
            continue;
        }
        if TcpListener::bind(("127.0.0.1", candidate)).is_ok() {
            return Some(candidate);
        }
    }
    None
}

impl KubectlKube {
    /// The completely configured `kubectl port-forward` command [`Self::port_forward`]
    /// watches: the Tools-resolved kubectl, `--kubeconfig <the materialised copy>` (never
    /// the ambient one), this call's own argv, `KUBECONFIG`, stdin null — and the
    /// mandatory no-cache marker appended as the LAST argv mutation (ADR 0072) and the
    /// child-only umask, exactly as [`super::KubectlKube::stream`]'s. NO
    /// `--request-timeout`: a forward is one long request only the caller's cancel (or
    /// its own end) closes. A refused marker location, preparation or decoration is a
    /// contextual error BEFORE spawn: there is no fallback command.
    pub fn port_forward_command(&self, args: &[String]) -> CoreResult<Command> {
        let mut cmd = self.ctx.tools().command(ToolId::Kubectl)?;
        cmd.arg(OsString::from("--kubeconfig"))
            .arg(self.kubeconfig.clone().into_os_string())
            .args(args)
            .env("KUBECONFIG", &self.kubeconfig)
            .stdin(Stdio::null());
        self.no_cache_marker(&mut cmd)?;
        child_umask(&mut cmd);
        Ok(cmd)
    }

    /// The watched port-forward child (WI-1069 round 2): [`Self::port_forward_command`],
    /// then [`run_watched`] over it — piped output relayed to `reporter` as it arrives
    /// (never buffered whole), `detect` answering at most once per run, `on_ready` fired
    /// once on its answer, readiness bounded by `ready_timeout` (a silent child is killed
    /// and reaped at it), the whole tree killed and the child reaped on `cancel`. The
    /// `Err`s are typed, as every read's: a cancel that landed before the spawn is
    /// `Cancelled`, a missing kubectl the resolver's `tool_not_found`, a refused marker
    /// the contextual error, any other failure to start or watch the child an I/O error.
    #[allow(clippy::type_complexity)]
    pub fn port_forward<T, D, F>(
        &self,
        args: &[String],
        reporter: &dyn Reporter,
        detect: D,
        on_ready: F,
        ready_timeout: Duration,
        cancel: &CancellationToken,
    ) -> CoreResult<WatchedOutput>
    where
        T: Send + 'static,
        D: FnMut(&str) -> Option<T> + Send + 'static,
        F: FnOnce(T),
    {
        let cmd = self.port_forward_command(args)?;
        let out = match run_watched(cmd, reporter, detect, on_ready, ready_timeout, cancel) {
            Ok(out) => out,
            Err(e) => {
                // Spawn ENOENT is tool_not_found for every tool (spec §3.1): ask the
                // resolver again so the error is the typed one it gives. Any other
                // failure to start or watch the child is this read's own I/O error.
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Kubectl)?;
                }
                return Err(io_error(e));
            }
        };
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pinned argv, verbatim: the verb, the resolved Service, the namespace, the
    /// `local:remote` pair — and no `--address`, which is what makes the forward
    /// loopback-only structurally.
    #[test]
    fn the_port_forward_args_are_pinned_and_loopback_only() {
        assert_eq!(
            port_forward_args("landing-web", "shop-ns", 18080, 18081),
            [
                "port-forward",
                "svc/landing-web",
                "-n",
                "shop-ns",
                "18080:18081",
            ]
        );
        let argv = port_forward_args("landing-web", "shop-ns", 18080, 18081);
        assert!(
            !argv.iter().any(|a| a.contains("address")),
            "no --address flag: kubectl binds loopback alone; got {argv:?}"
        );
    }

    /// The readiness rule: the loopback address and the LOCAL (pinned) port decide; the
    /// remote side never does (the pod's resolved targetPort may differ from the Service
    /// port), and nothing else readies — other listeners, other interfaces, `:0`,
    /// garbage, other lines.
    #[test]
    fn only_a_loopback_banner_naming_the_pinned_port_readies() {
        // The banner forms kubectl writes for the default loopback bind: v4 and v6. Both
        // readied would double-fire the caller's callback; each line is judged on its own
        // and the caller fires once (the detector answers once per run).
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080 -> 80", 18080),
            Some(18080)
        );
        assert_eq!(
            forwarding_port("Forwarding from [::1]:18080 -> 80", 18080),
            Some(18080)
        );
        // The remote side is ignored: the pod's resolved targetPort differs from the
        // Service port in the argv, and the banner still readies THIS listener.
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080 -> 8080", 18080),
            Some(18080)
        );
        assert_eq!(
            forwarding_port("Forwarding from [::1]:18080 -> 8443", 18080),
            Some(18080)
        );
        // Loopback spellings beyond the literals: the 127/8 range is loopback.
        assert_eq!(
            forwarding_port("Forwarding from 127.9.9.9:18080 -> 80", 18080),
            Some(18080)
        );
        assert_eq!(
            forwarding_port("Forwarding from localhost:18080 -> 80", 18080),
            Some(18080)
        );
        // Not this listener: another local port (kubectl bound what it could when the
        // pinned one was taken — a ready fact for it would put the forward somewhere
        // else than the caller pinned).
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:9999 -> 80", 18080),
            None
        );
        // Not loopback: a LAN address (or all-interfaces) never readies a loopback-only
        // forward.
        assert_eq!(
            forwarding_port("Forwarding from 10.0.0.7:18080 -> 80", 18080),
            None
        );
        assert_eq!(
            forwarding_port("Forwarding from 0.0.0.0:18080 -> 80", 18080),
            None
        );
        assert_eq!(
            forwarding_port("Forwarding from [fe80::1]:18080 -> 80", 18080),
            None
        );
        // The unspecific port: localhost:0 never readies — there is no honest address
        // behind it.
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:0 -> 80", 18080),
            None
        );
        // Non-address text that merely begins like a loopback: a banner address is read
        // as an ADDRESS or it does not ready.
        assert_eq!(
            forwarding_port("Forwarding from 127.foo:18080 -> 80", 18080),
            None
        );
        assert_eq!(
            forwarding_port("Forwarding from 127.256.0.1:18080 -> 80", 18080),
            None
        );
        // The remote side must be a REAL nonzero numeric port — the pod's resolved
        // targetPort, never compared to the Service port, but a port it must be.
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080 -> eighty", 18080),
            None
        );
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080 -> 0", 18080),
            None
        );
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080 -> 70000", 18080),
            None
        );
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080 -> -1", 18080),
            None
        );
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080 -> ", 18080),
            None
        );
        // Not banners at all: the per-connection chatter and anything else.
        assert_eq!(
            forwarding_port("Handling connection for 18080", 18080),
            None
        );
        assert_eq!(forwarding_port("", 18080), None);
        assert_eq!(
            forwarding_port("I/O error: whatever the child says", 18080),
            None
        );
        // A `Forwarding from` shape without an ` -> ` side is not answerable.
        assert_eq!(
            forwarding_port("Forwarding from 127.0.0.1:18080", 18080),
            None
        );
    }

    /// The probe: the start when free, the next when taken, `None` at a full window, and
    /// never `0`.
    #[test]
    fn the_probe_walks_the_window_and_never_picks_zero() {
        // A busy start is skipped upward: the listener is HELD while probing (a dropped
        // one frees its port at once, and the probe would honestly pick it again).
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let busy = listener.local_addr().unwrap().port();
        let picked = free_loopback_port(busy).expect("a free port above the busy one");
        assert_ne!(picked, busy);
        assert!(picked > busy, "{picked} must walk upward from {busy}");
        // A full window is `None`: bind LOCAL_PORT_PROBES consecutive ports. (A start of
        // `0` never reaches the probe — `app_open` refuses it first; the probe itself
        // still skips a `0` candidate, belt and braces.)
        // A full window is `None`: bind LOCAL_PORT_PROBES consecutive ports.
        let mut held = Vec::new();
        let mut first = free_loopback_port(30_000).unwrap();
        held.push(TcpListener::bind(("127.0.0.1", first)).unwrap());
        for _ in 1..LOCAL_PORT_PROBES {
            first += 1;
            held.push(TcpListener::bind(("127.0.0.1", first)).unwrap());
        }
        assert_eq!(
            free_loopback_port(first - (LOCAL_PORT_PROBES - 1)),
            None,
            "a full window is None, not a guess"
        );
    }
}
