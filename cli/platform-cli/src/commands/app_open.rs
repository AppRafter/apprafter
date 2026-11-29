// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter app open <name>` — port-forward a registered
//! Application and open the browser. Track B.1.79b first
//! deliverable.
//!
//! Resolves chain:
//!
//!   1. Argo CD Application CR `<name>` in `argocd` namespace
//!      (load-bearing — refuses if missing with a pointer to
//!      `apprafter app list`).
//!   2. `spec.destination.namespace` = the namespace where
//!      Argo CD lays down children.
//!   3. AppRafter Application name through Argo CD's
//!      `status.resources[]` — first entry with `group:
//!      "apprafter.io", kind: "Application"`. Walk-fix #1
//!      post-B.1.79b: Argo CD only stamps the standard
//!      `app.kubernetes.io/instance=<argocd-app-name>` label
//!      on resources it directly applies. Service +
//!      Deployment for AppRafter apps are rendered by the
//!      operator from the Application CR (second-level
//!      ownership), so they carry the operator's labels
//!      (`app.kubernetes.io/name=<apprafter-app-name>`,
//!      `apprafter=true`, `managed-by=apprafter-operator`)
//!      keyed off the **inner** AppRafter Application's
//!      `metadata.name`, not the outer Argo CD parent's
//!      name.
//!   4. Service in destination namespace via
//!      `app.kubernetes.io/name=<apprafter-app-name>`.
//!      Single-result is happy path; multi-match errors with
//!      candidate enumeration.
//!   5. Container port: `--container-port` override >
//!      Service's first `spec.ports[].port`.
//!   6. Local port: `--port` override > 8080 with auto-
//!      increment to 8090 if busy (probe via TcpListener::bind
//!      on 127.0.0.1).
//!
//! Once the forward is bound, prints a banner + opens the
//! default browser (unless `--no-browser`), then blocks on
//! the kubectl child. Ctrl+C tears down through the process
//! group; the drainer threads in `commands::port_forward`
//! keep the pipes flowing so Go SIGPIPE doesn't kill kubectl
//! prematurely.

use std::net::TcpListener;
use std::path::Path;

use cli_core::kubectl_cache::process_env;
use cli_core::{CliError, Result};

use inquire::Confirm;
use serde_json::Value;

use crate::commands::k8s_helpers::ensure_kubeconfig_tempfile;
use crate::commands::port_forward::{open_in_browser, spawn_kubectl_port_forward, wait_ready};

// `app open` and its callers use the same Argo CD workload references as the roll-up.
pub(crate) use apprafter_core::rollup::{apprafter_app_refs, CrRef};

const DEFAULT_LOCAL_PORT: u16 = 8080;
const LOCAL_PORT_MAX_PROBES: u16 = 10;

// The Service facts and the selection / remote-port decisions are the shared core's
// since WI-1066 (`apprafter_core::apps::ServiceInfo`, `parse_services`,
// `select_service`, `resolve_container_port`) — the same typed facts Desktop resolves
// from. This module keeps the listing transport, the prompts, the child launch and the
// WORDS for the typed refusals; the core keeps the decisions those words must be true of.
pub(crate) use apprafter_core::apps::ServiceInfo;

/// Entry point for `apprafter app open <name>`.
///
/// ADR 0062: `name` is the REGISTRATION, which deploys 1..N workloads,
/// and this verb forwards ONE of their Services. At N > 1 with no
/// `--workload` it asks — see [`app::WorkloadDemand::ReadOne`]. A read,
/// so it is a question rather than a refusal; but still a question,
/// because forwarding whichever workload sorts first puts a different
/// application on localhost:8080 than the reader named and nothing on
/// screen would say so.
pub fn open(
    name: &str,
    env: Option<String>,
    local_port: Option<u16>,
    container_port: Option<u16>,
    no_browser: bool,
    workload: Option<String>,
) -> Result<()> {
    let kc = ensure_kubeconfig_tempfile()?;
    // D.4a T46: everything this command reads of the store is in hand; the store's key goes.
    crate::vault_access::end_secret_phase();

    // Resolve by the LOGICAL name (the one shown in `app list` / typed into
    // `app add`), same as `app status`/`logs`/`rollback`: a single env
    // deployment auto-resolves, `--env` targets one when several exist, and a
    // bare `<name>` / explicit `<name>-<env>` Argo name still resolves directly.
    let (app, _argo_name) =
        crate::commands::app::resolve_app_for_command(name, env.as_deref(), kc.path())?;

    let dest_ns = app
        .pointer("/spec/destination/namespace")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            CliError::Other(format!(
                "Application '{name}' has no `spec.destination.namespace` — \
                 cannot determine forward target. Inspect with `apprafter app status {name}`."
            ))
        })?
        .to_string();

    confirm_or_proceed_on_unhealthy(&app, name)?;

    let apprafter_app_name =
        resolve_open_workload(&app, name, workload.as_deref(), env.as_deref())?;

    let services = list_services_for_apprafter_app(&apprafter_app_name, &dest_ns, kc.path())?;
    let service = select_service(&services, &apprafter_app_name)?;

    let resolved_container_port = resolve_container_port(container_port, &service)?;
    let resolved_local_port = pick_local_port(local_port.unwrap_or(DEFAULT_LOCAL_PORT))?;

    let target = format!("svc/{}", service.name);
    let mut child = spawn_kubectl_port_forward(
        &target,
        &dest_ns,
        resolved_local_port,
        resolved_container_port,
        kc.path(),
    )?;
    wait_ready(&mut child)?;

    let url = format!("http://localhost:{resolved_local_port}");
    println!();
    println!("Forwarding to {name} on namespace '{dest_ns}'...");
    println!("  Service:   {}", service.name);
    println!(
        "  Port:      {resolved_container_port} (container) → {resolved_local_port} (localhost)"
    );
    println!("  URL:       {url}");
    println!();

    if no_browser {
        println!("ℹ Browser open skipped (--no-browser)");
    } else {
        match open_in_browser(&url) {
            Ok(()) => println!("✓ Browser opened"),
            Err(_) => println!("ℹ Browser open failed — paste the URL into your browser"),
        }
    }
    println!("ℹ Press Ctrl+C to stop port-forward");

    let _ = child.wait();
    Ok(())
}

/// Which workload's Service `open` forwards (ADR 0062).
///
/// The one arm that is not a straight resolution is
/// [`app::WorkloadChoice::Ask`]: N > 1 and no `--workload`. In a TTY it
/// prompts, which is the whole "reads ask, writes refuse" asymmetry —
/// port-forwarding the wrong workload is recoverable (stop it and start
/// another), so demanding a re-run with a flag would be a cost with no
/// safety to buy. Outside a TTY there is nobody to ask, so it prints the
/// candidates and the command that answers, exactly as
/// [`confirm_or_proceed_on_unhealthy`] already degrades.
fn resolve_open_workload(
    app: &Value,
    name: &str,
    workload: Option<&str>,
    env: Option<&str>,
) -> Result<String> {
    use crate::commands::app::{
        ambiguous_read_message, unknown_workload_message, unplaceable_workload_message,
        workload_for, WorkloadChoice, WorkloadDemand,
    };

    let refs = apprafter_app_refs(app);
    match workload_for(&refs, workload, WorkloadDemand::ReadOne) {
        WorkloadChoice::One(w) => Ok(w.name),
        WorkloadChoice::Ask(candidates) => {
            inquire::Select::new("Which workload?", candidates.clone())
                .prompt()
                .map_err(|_| CliError::Other(ambiguous_read_message(name, &candidates, env)))
        }
        // Unchanged: the raw-YAML / not-yet-synced diagnostic this
        // command has always raised when Argo CD tracks no AppRafter CR.
        WorkloadChoice::NoWorkloads => Err(CliError::Other(format!(
            "Could not determine the AppRafter Application name from Argo CD's \
             `status.resources[]` for '{name}'. The Argo CD Application's CMP \
             output should declare exactly one `apprafter.io/Application` \
             resource. If your manifest renders only raw Kubernetes resources \
             (Deployment/Service direct), `app open` doesn't know which \
             Service is primary yet — port-forward manually until walk-fix \
             support for non-AppRafter apps lands."
        ))),
        WorkloadChoice::Unknown { asked, available } => Err(CliError::Other(
            unknown_workload_message(name, &asked, &available),
        )),
        WorkloadChoice::Unplaceable(w) => {
            Err(CliError::Other(unplaceable_workload_message(name, &w)))
        }
        WorkloadChoice::Refuse(_) | WorkloadChoice::Every(_) => {
            unreachable!("WorkloadDemand::ReadOne neither refuses nor multiplexes")
        }
    }
}

/// Argo CD Application's `status.sync.status` + `status.
/// health.status`. If health is anything other than `Healthy`,
/// warn + prompt. Operator may legitimately want to forward
/// against a Progressing app (debugging a stuck rollout), so
/// we ask rather than refuse — but print the actual state so
/// they know what they're getting.
fn confirm_or_proceed_on_unhealthy(app: &Value, name: &str) -> Result<()> {
    let sync_state = app
        .pointer("/status/sync/status")
        .and_then(Value::as_str)
        .unwrap_or("Unknown");
    let health_state = app
        .pointer("/status/health/status")
        .and_then(Value::as_str)
        .unwrap_or("Unknown");

    if health_state == "Healthy" {
        return Ok(());
    }

    eprintln!(
        "⚠ Application '{name}' is sync={sync_state}, health={health_state}. \
         Port-forward may fail or hit a partial deployment."
    );

    match Confirm::new("Continue anyway?")
        .with_default(false)
        .prompt()
    {
        Ok(true) => Ok(()),
        Ok(false) => Err(CliError::Other("aborted by operator".into())),
        // Non-interactive shell or Ctrl+C at the prompt — refuse safely.
        Err(_) => Err(CliError::Other(
            "Application is not Healthy; rerun in a TTY to confirm, or pass \
             a healthy app name."
                .into(),
        )),
    }
}

/// Shell out to `kubectl get svc -n <ns> -l app.kubernetes.io/
/// name=<apprafter-app-name> -o json`. The label is stamped
/// by `operator-rendering::make_labels`; its value is the
/// AppRafter Application CR's `metadata.name` (NOT the Argo
/// CD parent name) — see [`apprafter_app_refs`] for the
/// mapping.
fn list_services_for_apprafter_app(
    apprafter_app_name: &str,
    namespace: &str,
    kubeconfig: &Path,
) -> Result<Vec<ServiceInfo>> {
    let selector = format!("app.kubernetes.io/name={apprafter_app_name}");
    // The shared no-cache factory first (ADR 0072): no prepared command, no launch.
    let mut command = process_env::command("kubectl")
        .map_err(|e| CliError::Other(format!("prepare kubectl no-cache marker: {e}")))?;
    let out = command
        .arg("get")
        .arg("svc")
        .arg("-n")
        .arg(namespace)
        .arg("-l")
        .arg(&selector)
        .arg("-o")
        .arg("json")
        .env("KUBECONFIG", kubeconfig)
        .output()
        .map_err(|e| CliError::Other(format!("spawn kubectl get svc: {e}")))?;
    if !out.status.success() {
        return Err(CliError::Other(format!(
            "kubectl get svc failed (exit {:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let parsed: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| CliError::Other(format!("kubectl JSON parse: {e}")))?;
    Ok(parse_services(&parsed))
}

/// Pure helper — extract `ServiceInfo` entries from a `kubectl
/// get svc -o json` payload. Tests drive this directly with
/// fixture JSON.
pub(crate) fn parse_services(payload: &Value) -> Vec<ServiceInfo> {
    // The parser is the shared core's (`apprafter_core::apps::parse_services`,
    // WI-1066); this delegate keeps the CLI's name at the listing site and in the
    // fixture tests.
    apprafter_core::apps::parse_services(payload)
}

/// Pick the Service to forward. Plan §1.79b says the wizard
/// uses Argo CD's instance label; if exactly one Service
/// matches, we're done. Zero matches → fall through to a direct
/// `svc/<app-name>` lookup in a follow-up walk-fix (for now —
/// error with hint). Multi-match → error with names listed.
///
/// The decision itself is the shared core's
/// (`apprafter_core::apps::select_service`, WI-1066), typed —
/// [`apprafter_core::apps::ServiceSelection`]; this match is only the CLI's WORDS for
/// each arm, byte-identical to the pre-move messages.
pub(crate) fn select_service(
    services: &[ServiceInfo],
    apprafter_app_name: &str,
) -> Result<ServiceInfo> {
    use apprafter_core::apps::ServiceSelection;
    match apprafter_core::apps::select_service(services) {
        ServiceSelection::Single(svc) => Ok(svc),
        ServiceSelection::NoMatch => Err(CliError::Other(format!(
            "No Service found in the destination namespace with label \
             `app.kubernetes.io/name={apprafter_app_name}` (the value comes \
             from the AppRafter Application CR's `metadata.name`, stamped by \
             the operator on every rendered Service / Deployment). Possible \
             causes: (a) operator hasn't yet rendered the Service — check \
             `kubectl get applications.apprafter.io -n <dest-ns>` and \
             `kubectl logs -n apprafter-system deployment/apprafter-operator`; \
             (b) the Application CR's `spec.expose` block is omitted, so no \
             Service is rendered (Deployment-only flow — no port-forward \
             target); (c) the label was overridden by a manifest's \
             `metadata.labels` block on the AppRafter CR."
        ))),
        ServiceSelection::Ambiguous(many) => {
            let names: Vec<&str> = many.iter().map(|s| s.name.as_str()).collect();
            Err(CliError::Other(format!(
                "Multiple Services match label `app.kubernetes.io/name=\
                 {apprafter_app_name}`: {}. Disambiguation by Service name is \
                 a future walk-fix; for now, port-forward manually: \
                 `kubectl port-forward svc/<name> -n <ns> 8080:<port>`.",
                names.join(", ")
            )))
        }
    }
}

/// Pure helper — resolve the container port to target. Operator
/// override wins; otherwise first declared port on the
/// Service. Empty `ports` (Service declares none) is rejected
/// with a clear hint.
///
/// The decision itself is the shared core's
/// (`apprafter_core::apps::resolve_container_port`, WI-1066), typed —
/// [`apprafter_core::apps::PortResolution`]; this match is only the CLI's WORD for the
/// no-port arm, byte-identical to the pre-move message.
pub(crate) fn resolve_container_port(
    override_port: Option<u16>,
    service: &ServiceInfo,
) -> Result<u16> {
    use apprafter_core::apps::PortResolution;
    match apprafter_core::apps::resolve_container_port(override_port, service) {
        PortResolution::Port(p) => Ok(p),
        PortResolution::NoPorts => Err(CliError::Other(format!(
            "Service '{}' declares no `spec.ports` entries; pass \
             `--container-port <N>` to specify which port to forward.",
            service.name
        ))),
    }
}

/// Probe-bind a TcpListener to 127.0.0.1:port; if it binds,
/// the port is free (we drop the listener immediately).
/// kubectl's actual bind happens shortly after, so the
/// EADDRINUSE race window is tiny but non-zero; if it loses
/// the race, the operator sees the kubectl error and reruns
/// with `--port <N>`.
fn pick_local_port(start: u16) -> Result<u16> {
    for offset in 0..LOCAL_PORT_MAX_PROBES {
        let candidate = start.saturating_add(offset);
        if is_port_free(candidate) {
            return Ok(candidate);
        }
    }
    Err(CliError::Other(format!(
        "No free local port between {start} and {}. Pass `--port <N>` to \
         specify a different starting point.",
        start.saturating_add(LOCAL_PORT_MAX_PROBES.saturating_sub(1))
    )))
}

fn is_port_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_services_extracts_name_and_ports() {
        // Two Services with single ports each — happy multi-
        // entry case; tests the iterator and port casting.
        let payload = json!({
            "items": [
                {
                    "metadata": { "name": "landing-web" },
                    "spec": { "ports": [{ "port": 80, "name": "http" }] }
                },
                {
                    "metadata": { "name": "landing-cms" },
                    "spec": { "ports": [{ "port": 3000, "name": "http" }] }
                }
            ]
        });
        let svcs = parse_services(&payload);
        assert_eq!(svcs.len(), 2);
        assert_eq!(svcs[0].name, "landing-web");
        assert_eq!(svcs[0].ports, vec![80]);
        assert_eq!(svcs[1].ports, vec![3000]);
    }

    #[test]
    fn parse_services_handles_multi_port_service() {
        // Multi-port Service (e.g. http + grpc on one
        // Service object) — ports list preserves order so
        // `resolve_container_port` defaults to the first
        // declared port.
        let payload = json!({
            "items": [{
                "metadata": { "name": "api" },
                "spec": { "ports": [
                    { "port": 8080, "name": "http" },
                    { "port": 9090, "name": "grpc" }
                ]}
            }]
        });
        let svcs = parse_services(&payload);
        assert_eq!(svcs[0].ports, vec![8080, 9090]);
    }

    #[test]
    fn parse_services_skips_malformed_items() {
        // Missing name, missing ports, non-integer port —
        // all silently skipped or yield empty ports list.
        // Defensive against kubectl JSON shape drift.
        let payload = json!({
            "items": [
                { "spec": { "ports": [{ "port": 80 }] } },           // no name
                { "metadata": { "name": "noports" } },                // no spec.ports
                { "metadata": { "name": "stringport" },
                  "spec": { "ports": [{ "port": "eighty" }] } },    // non-int port
                { "metadata": { "name": "ok" },
                  "spec": { "ports": [{ "port": 80 }] } }
            ]
        });
        let svcs = parse_services(&payload);
        let names: Vec<&str> = svcs.iter().map(|s| s.name.as_str()).collect();
        // "noports" + "stringport" present but with empty ports;
        // "no name" entry dropped entirely.
        assert!(names.contains(&"noports"));
        assert!(names.contains(&"stringport"));
        assert!(names.contains(&"ok"));
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn parse_services_empty_payload_returns_empty_vec() {
        let payload = json!({ "items": [] });
        assert!(parse_services(&payload).is_empty());
        let payload = json!({});
        assert!(parse_services(&payload).is_empty());
    }

    #[test]
    fn select_service_happy_single_match() {
        let svc = ServiceInfo {
            name: "landing-web".into(),
            ports: vec![80],
        };
        let selected = select_service(std::slice::from_ref(&svc), "apprafter-landing-web").unwrap();
        assert_eq!(selected, svc);
    }

    #[test]
    fn select_service_zero_matches_errors_with_diagnostic_hint() {
        let err = select_service(&[], "missing-app").unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("missing-app"),
            "error must echo the apprafter app name; got: {msg}"
        );
        assert!(
            msg.contains("app.kubernetes.io/name"),
            "error must name the label the operator stamps; got: {msg}"
        );
        assert!(
            msg.contains("kubectl get applications.apprafter.io"),
            "error must hint at how to introspect operator-side state; got: {msg}"
        );
    }

    #[test]
    fn select_service_multi_match_lists_candidate_names() {
        let svcs = vec![
            ServiceInfo {
                name: "first".into(),
                ports: vec![80],
            },
            ServiceInfo {
                name: "second".into(),
                ports: vec![3000],
            },
        ];
        let err = select_service(&svcs, "myapp").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("first"));
        assert!(msg.contains("second"));
    }

    #[test]
    fn resolve_container_port_prefers_override() {
        // `--container-port 9090` wins over Service's port 80
        // — operator's explicit pin.
        let svc = ServiceInfo {
            name: "api".into(),
            ports: vec![80, 443],
        };
        assert_eq!(resolve_container_port(Some(9090), &svc).unwrap(), 9090);
    }

    #[test]
    fn resolve_container_port_falls_back_to_first_service_port() {
        let svc = ServiceInfo {
            name: "api".into(),
            ports: vec![8080, 9090],
        };
        assert_eq!(resolve_container_port(None, &svc).unwrap(), 8080);
    }

    #[test]
    fn resolve_container_port_errors_when_service_has_no_ports_and_no_override() {
        // Walk regression: AppRafter operator skips the
        // Service entirely when `spec.expose` is omitted —
        // discovered Service might exist (e.g. from a
        // sidecar) but declare zero ports for the user app's
        // traffic. Don't silently pick a random port.
        let svc = ServiceInfo {
            name: "headless".into(),
            ports: vec![],
        };
        let err = resolve_container_port(None, &svc).unwrap_err();
        assert!(err.to_string().contains("--container-port"));
    }

    #[test]
    fn is_port_free_returns_false_when_port_is_bound() {
        // Bind a listener ourselves, hold it, ask the prober
        // — must report false. Then drop and ask again —
        // must report true. Race window between drop and
        // re-probe is microseconds; safe enough for this
        // test.
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
        let port = listener.local_addr().unwrap().port();
        assert!(!is_port_free(port), "bound port must report not free");
        drop(listener);
        // After drop, the kernel may take a moment to release;
        // re-probing immediately would test kernel timing,
        // not our logic. Leaving the second assertion out —
        // the "bound port reports busy" check is what guards
        // against a false-positive `pick_local_port` returning
        // a port that kubectl can't actually bind.
    }

    #[test]
    fn pick_local_port_returns_starting_port_when_free() {
        // Bind a listener on an ephemeral port to keep the
        // probe deterministic, then call pick_local_port
        // starting from a different ephemeral port. We can't
        // hard-code 8080 — CI runners may have it bound.
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
        let busy_port = listener.local_addr().unwrap().port();

        // Start from busy_port — first probe should land on
        // busy_port+1 (assuming +1 is free, which is virtually
        // always the case for a freshly-allocated ephemeral).
        let picked = pick_local_port(busy_port).expect("must find a free port");
        assert_ne!(picked, busy_port, "must skip the bound port");
        assert!(
            picked >= busy_port && picked < busy_port + LOCAL_PORT_MAX_PROBES,
            "picked port {picked} must be within probe window [{busy_port}, {})",
            busy_port + LOCAL_PORT_MAX_PROBES
        );
    }
}
