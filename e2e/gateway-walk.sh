#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# AppRafter gateway-walk e2e — the 1.83a host-network platform Gateway PLUS the
# 1.83b operator-rendered per-Application public ingress, on a local kind+Cilium
# cluster (plan items 1.83a / 1.83b; 1.83a release 0.2.27 / commit 2bf0e25).
#
# WHY THIS WALK EXISTS
# --------------------
# 1.83a shipped a BLOCKER (F1) that NO kind/sandbox test caught: the
# `gateway-api-crds` component installed the Gateway API STANDARD channel, but
# Cilium's gateway controller (1.16.5+, now 1.20.6) runs a required-resources
# check at startup (`RequiredGVKs`). On 1.16.5–1.17.x `tlsroutes` was v1alpha2
# and lived only in `experimental`; at Gateway API v1.6.3, `TLSRoute` graduated
# to v1 and ships in BOTH channels, and Cilium 1.20.6 requires all seven v1
# CRDs (`GatewayClass`, `Gateway`, `HTTPRoute`, `GRPCRoute`, `TLSRoute`,
# `ReferenceGrant`, `BackendTLSPolicy`).
#
# This walk runs REAL Cilium 1.20.6 + its gateway controller under sandbox-run
# (a rootful microVM — unlimited memlock, so cilium-agent starts) with the
# host-network gateway values the chart ships, installs the EXPERIMENTAL Gateway
# API CRDs (`v1.6.3`, kept for upgrade continuity + kustomization), applies the
# chart's rendered Gateway + HTTPRoute, and asserts:
#
#   * `tlsroutes.gateway.networking.k8s.io` CRD is Established (v1 required CRD).
#   * Gateway `platform` reaches Programmed=True — THE LOAD-BEARING F1 GATE: the
#     cilium gateway controller only programs the Gateway (sets Accepted +
#     Programmed + all listeners Programmed) once it passes its startup
#     required-resources check, which needs tlsroutes. With tlsroutes deleted
#     the controller never starts and the Gateway never reaches Programmed.
#   * GatewayClass `cilium` reaches Accepted=True — Cilium 1.17.18+ (now 1.20.6) vendors
#     gateway-api v1.6.3, resolving the `status.supportedFeatures` schema skew
#     that left `Accepted=Unknown` on 1.16.5 (and stalled Argo CD v3.6.7 at
#     sync-wave -20).
#
# Run with APPRAFTER_GW_WALK_NEGATIVE=1 to delete the required `tlsroutes` v1
# CRD after installing v1.6.3 and assert the Gateway does NOT reach Programmed
# (re-mechanised F1 guard: at v1.6.3 the standard channel carries TLSRoute too,
# so omitting the channel no longer reproduces a missing required CRD).
#
# 1.83b — OPERATOR-RENDERED PUBLIC INGRESS (positive path only)
# -------------------------------------------------------------
# After the Gateway is Programmed (Phase 5), Phases 6-9 validate that the
# operator turns `expose.network: public` into a working public route:
#
#   Phase 6  — deploy the WORKING-TREE operator + Application/PlatformStack CRDs
#              (1.83b is UNRELEASED, so build the operator image from the working
#              tree + kind-load it, mirroring needs-networkpolicy-walk.sh's Phase
#              1b). This walk does NOT run `apprafter cluster-bootstrap`, so the
#              chart's CRDs/RBAC/Deployment are applied straight from the chart.
#              The admission-webhook is NOT deployed (its 1.83b rules are pure +
#              unit-tested; its failurePolicy:Fail VWC would only block the valid
#              applies below — see the Phase 6 NOTE). Seeds a PlatformStack/default
#              whose gateway.allowedDomains carries the $SAMPLE_DOMAIN zone so the
#              operator's PublicRouteReady zone-coverage check passes.
#   Phase 7  — apply a public Application `web` (traefik/whoami, hostname
#              app.$SAMPLE_DOMAIN). Assert: operator renders httproute/web with
#              parentRefs[0].port=443; the route is Accepted + ResolvedRefs;
#              Application web PublicRouteReady=True + endpointURL
#              https://app.$SAMPLE_DOMAIN/; a curl through the node IP returns
#              HTTP 200 with a whoami body; http://:80 still 301-redirects (the
#              1.83a catch-all is untouched — the app route attaches to :443).
#   Phase 8  — apply an internal Application `internal-web`. Assert NO HTTPRoute
#              is created + its endpointURL is the cluster-DNS form.
#   Phase 9  — patch `web` public->internal. That edit is DESTRUCTIVE (2.16b),
#              so assert the gate: the app pauses at AwaitingMigrationApproval,
#              one plan gates BOTH candidates (domain-change +
#              network-visibility-change), the route keeps SERVING while held,
#              and only after approval is the plan consumed and the route
#              pruned.
#
# In NEGATIVE mode (Gateway never programs) Phases 6-9 are SKIPPED — there is no
# working platform Gateway for an HTTPRoute to attach to.
#
# Required: kind (+ a container runtime — also used to `podman/docker build` the
# working-tree operator + webhook images in Phase 6), kubectl, helm, cue. yq-go,
# openssl and curl fall back to `nix run nixpkgs#…` when absent. Reuses
# e2e/lib.sh's kind+Cilium setup (the same memlock + bpffs + apiserver-pin
# config the 2.10 needs-networkpolicy-walk uses). Run it under sandbox-run:
#
#   sandbox-run -- nix shell nixpkgs#kind nixpkgs#kubernetes-helm \
#       nixpkgs#kubectl nixpkgs#yq-go nixpkgs#curl -c bash e2e/gateway-walk.sh
#
# Env:
#   APPRAFTER_GW_WALK_NEGATIVE=1  install the STANDARD channel instead +
#                                 assert the GatewayClass does NOT Accept (F1
#                                 symptom — proves the guard). SKIPS Phases 6-9.
#   APPRAFTER_E2E_SKIP_DESTROY=1  keep the cluster up after the run.
#
# Exit codes:
#   0 — gateway green (Accepted + Programmed; or, in negative mode, NOT Accepted)
#   1 — assertion failure
#   2 — precondition missing

set -euo pipefail

# ---------------------------------------------------------------
# Source shared helpers (kind_up_cilium, require_cilium_memlock,
# cluster_kubeconfig_write, k3d_down, dump_diagnostics, _kind, …).
# ---------------------------------------------------------------
# shellcheck source=e2e/lib.sh
source "$(dirname "$0")/lib.sh"

# This walk is Cilium-only: force the kind runtime (kind_up_cilium rejects k3d;
# Cilium's eBPF datapath is pathologically slow on k3d).
export APPRAFTER_E2E_RUNTIME=kind

# ---------------------------------------------------------------
# Constants
# ---------------------------------------------------------------

CLUSTER_NAME="apprafter-gateway-walk"

OPERATOR_NS="apprafter-system"      # where the platform Gateway + cert Secret live
SAMPLE_DOMAIN="demo.example.com"    # apex zone admitted to the Gateway
TLS_SECRET="platform-tls"           # kubernetes.io/tls Secret the listeners ref

CILIUM_VERSION="1.20.6"             # pinned: _loaderValues.cilium.chartVersion
CILIUM_REPO="https://helm.cilium.io/"
GATEWAY_API_VERSION="v1.6.3"        # gateway-api-crds component targetRevision

# 1.83b: operator-rendered public-ingress phases (6-9). A tenant app namespace,
# a public `web` app + an `internal-web` app, the whoami echo image (listens on
# :80, echoes `Hostname:` so the curl body assertion has a stable marker), and
# the public hostname (single-label subdomain under the registered zone so the
# operator's zone-coverage check passes → PublicRouteReady=True).
APP_NS="gw-walk-app"                # tenant namespace for the 1.83b apps
APP_PUBLIC="web"                    # network: public + hostname → an HTTPRoute
APP_INTERNAL="internal-web"         # network: internal → NO HTTPRoute
WHOAMI_IMAGE="traefik/whoami:latest"  # tiny HTTP echo on :80 (body has `Hostname:`)
APP_HOSTNAME="app.${SAMPLE_DOMAIN}" # the public host (single-label subdomain)

# The operator chart (1.83b Phase 6 deploys the WORKING-TREE build, mirroring
# needs-networkpolicy-walk.sh's Phase 1b). The admission-webhook is NOT deployed
# here — see the Phase 6 NOTE below.
OPERATOR_CHART="${REPO_ROOT}/operator/charts/apprafter-operator"

# The F1 marker CRD — present ONLY in the experimental channel; Cilium's
# gateway controller requires it at its startup required-resources check.
TLSROUTE_CRD="tlsroutes.gateway.networking.k8s.io"

GW_API_EXPERIMENTAL_URL="https://github.com/kubernetes-sigs/gateway-api/releases/download/${GATEWAY_API_VERSION}/experimental-install.yaml"
GW_API_STANDARD_URL="https://github.com/kubernetes-sigs/gateway-api/releases/download/${GATEWAY_API_VERSION}/standard-install.yaml"

# Negative mode installs the STANDARD channel + asserts the F1 SYMPTOM
# (GatewayClass does NOT Accept) instead of the positive Accepted/Programmed.
NEGATIVE="${APPRAFTER_GW_WALK_NEGATIVE:-0}"

REPO_STACK_DIR="${REPO_ROOT}/platform-stack"

# ---------------------------------------------------------------
# Tool checks (fail loudly, never silently skip)
# ---------------------------------------------------------------

for tool in kubectl helm; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        printf 'ERROR: required tool "%s" not found on PATH\n' "$tool" >&2
        exit 2
    fi
done

# kind needs a container runtime: docker or podman.
if ! command -v docker >/dev/null 2>&1 && ! command -v podman >/dev/null 2>&1; then
    printf 'ERROR: neither "docker" nor "podman" found on PATH\n' >&2
    exit 2
fi

# cue is needed to read currentVersion (→ which dist chart to render). Prefer a
# bare `cue`, then the project's ~/bin/cue wrapper, else the nixpkgs fallback.
# `${HOME:-}` guards the case where HOME is empty at this point (sandbox-run —
# the temp-workspace block below re-points it) so `set -u` does not trip.
_cue() {
    if command -v cue >/dev/null 2>&1; then cue "$@";
    elif [ -n "${HOME:-}" ] && [ -x "${HOME}/bin/cue" ]; then "${HOME}/bin/cue" "$@";
    else nix run nixpkgs#cue -- "$@"; fi
}
if ! command -v cue >/dev/null 2>&1 && [ ! -x "${HOME:-}/bin/cue" ] && ! command -v nix >/dev/null 2>&1; then
    # shellcheck disable=SC2016  # literal backticks in the user-facing message
    printf 'ERROR: no `cue` binary, no ~/bin/cue, and no `nix` for the fallback\n' >&2
    exit 2
fi

# ---------------------------------------------------------------
# Temp workspace
# ---------------------------------------------------------------

TMPDIR_WORK="$(mktemp -d)"
KUBECONFIG_FILE="${TMPDIR_WORK}/kubeconfig"

# A writable HOME is required by `cue` (its cache dir: "cannot determine system
# cache directory: neither $XDG_CACHE_HOME nor $HOME are defined") and by `helm`
# (`$HOME/.config/helm` for `helm repo add`). Under `sandbox-run` the microVM
# starts with HOME EMPTY (the help text's "writable /root" is not exported as
# HOME), so point both at the ephemeral temp workspace when HOME is unset/empty.
if [ -z "${HOME:-}" ]; then
    export HOME="${TMPDIR_WORK}/home"
    mkdir -p "$HOME"
    printf '  HOME was empty (sandbox-run) — set HOME=%s for cue/helm caches\n' "$HOME"
fi
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-${TMPDIR_WORK}/cache}"
mkdir -p "$XDG_CACHE_HOME"

# Set to 1 only after the cluster is up AND $KUBECONFIG points at it. Until
# then, dump_diagnostics / k3d_down must NOT run — on a cluster-up failure
# $KUBECONFIG still points at the ambient cluster, and an e2e must never touch
# a non-test cluster.
K3D_CREATED=0

# ---------------------------------------------------------------
# Gateway-specific failure diagnostics (per the task spec).
# ---------------------------------------------------------------
dump_gateway_diagnostics() {
    [ -n "${KUBECONFIG:-}" ] || return 0
    printf '\n----- gateway diagnostics (failure) -----\n' >&2
    printf '\n--- gatewayclass cilium (-o yaml) ---\n' >&2
    kubectl get gatewayclass cilium -o yaml >&2 2>&1 || true
    printf '\n--- gateway platform -n %s (-o yaml) ---\n' "$OPERATOR_NS" >&2
    kubectl -n "$OPERATOR_NS" get gateway platform -o yaml >&2 2>&1 || true
    printf '\n--- gateway-api CRDs ---\n' >&2
    kubectl get crd -o name 2>/dev/null | grep -i 'gateway.networking.k8s.io' >&2 || true
    printf '\n--- cilium-operator log (gateway|tlsroute) ---\n' >&2
    kubectl -n kube-system logs deploy/cilium-operator --all-containers --tail=400 2>/dev/null \
        | grep -iE 'gateway|tlsroute|gatewayclass' | tail -40 >&2 || true
    printf '%s\n' '----- end gateway diagnostics -----' >&2
}

cleanup() {
    local exit_code=$?

    if [ "$exit_code" -ne 0 ]; then
        printf '\n!!! gateway-walk FAILED at %s (exit %d) !!!\n' \
            "$(elapsed)" "$exit_code" >&2
        if [ "$K3D_CREATED" -eq 1 ]; then
            dump_diagnostics
            dump_gateway_diagnostics
            printf 'Tearing down cluster (set APPRAFTER_E2E_SKIP_DESTROY=1 to keep).\n' >&2
        else
            printf 'cluster %s was never created (kind/podman unavailable in this shell?) — skipping diagnostics + teardown; your ambient KUBECONFIG was NOT touched.\n' \
                "$CLUSTER_NAME" >&2
        fi
    fi

    if [ "$K3D_CREATED" -eq 1 ]; then
        if [ -z "${APPRAFTER_E2E_SKIP_DESTROY:-}" ]; then
            k3d_down "$CLUSTER_NAME" || true
        else
            printf '\nAPPRAFTER_E2E_SKIP_DESTROY set — leaving cluster %s up.\n' \
                "$CLUSTER_NAME"
            printf 'Run: kind delete cluster --name %s\n' "$CLUSTER_NAME"
        fi
    fi

    rm -rf "$TMPDIR_WORK"
    exit "$exit_code"
}
trap cleanup EXIT

# ---------------------------------------------------------------
# Local helper: assert_eq <description> <got> <want>
# ---------------------------------------------------------------
assert_eq() {
    local desc="$1" got="$2" want="$3"
    if [ "$got" = "$want" ]; then
        printf '  ok: %s = %q\n' "$desc" "$got"
        return 0
    fi
    printf 'ERROR: %s — got %q, want %q\n' "$desc" "$got" "$want" >&2
    return 1
}

# ---------------------------------------------------------------
# Local helper: wait_jsonpath <kind> <ns|-> <name> <jsonpath> <want> [timeout]
#   ns="-" → cluster-scoped (no -n). Polls until the jsonpath equals <want>.
# ---------------------------------------------------------------
wait_jsonpath() {
    local kind="$1" ns="$2" name="$3" jsonpath="$4" want="$5"
    local timeout="${6:-180}"
    local deadline got nsargs=()
    [ "$ns" != "-" ] && nsargs=(-n "$ns")
    deadline=$(( $(date +%s) + timeout ))

    printf '  wait %s/%s [%s] == %q (timeout %ss) ...\n' \
        "$kind" "$name" "$jsonpath" "$want" "$timeout"
    while [ "$(date +%s)" -lt "$deadline" ]; do
        got=$(kubectl "${nsargs[@]}" get "$kind" "$name" \
            -o jsonpath="$jsonpath" 2>/dev/null || true)
        if [ "$got" = "$want" ]; then
            printf '  ok: %s/%s [%s] = %q\n' "$kind" "$name" "$jsonpath" "$got"
            return 0
        fi
        printf '    %s: got=%q want=%q\n' "$(date +%H:%M:%S)" "$got" "$want"
        sleep 5
    done
    printf 'ERROR: %s/%s [%s] never became %q (last=%q)\n' \
        "$kind" "$name" "$jsonpath" "$want" "${got:-}" >&2
    return 1
}

# ---------------------------------------------------------------
# Local helper: _yq <args...> — yq-go with a nixpkgs fallback (mirrors
# needs-networkpolicy-walk.sh). Used to select Kinds out of `helm template`.
# ---------------------------------------------------------------
_yq() { if command -v yq >/dev/null 2>&1; then yq "$@"; else nix run nixpkgs#yq-go -- "$@"; fi; }

# ---------------------------------------------------------------
# Local helper: assert_not_found <kind> <ns|-> <name> [settle_secs]
#   Negative assertion for Phases 8/9 — assert a resource STAYS absent.
#   wait_jsonpath waits for a value to APPEAR, which is the wrong shape here,
#   so this polls: every 5s for <settle_secs> the resource must be NotFound;
#   the moment it is ever observed present the assertion FAILS. Use for "no
#   route was created" (a fixed settle window proves the operator had its
#   reconcile chance and emitted nothing).
# ---------------------------------------------------------------
assert_not_found() {
    local kind="$1" ns="$2" name="$3" settle="${4:-45}"
    local deadline nsargs=()
    [ "$ns" != "-" ] && nsargs=(-n "$ns")
    deadline=$(( $(date +%s) + settle ))
    printf '  assert %s/%s STAYS NotFound for %ss ...\n' "$kind" "$name" "$settle"
    while [ "$(date +%s)" -lt "$deadline" ]; do
        if kubectl "${nsargs[@]}" get "$kind" "$name" >/dev/null 2>&1; then
            printf 'ERROR: %s/%s exists but should be NotFound\n' "$kind" "$name" >&2
            kubectl "${nsargs[@]}" get "$kind" "$name" -o yaml >&2 2>&1 || true
            return 1
        fi
        sleep 5
    done
    printf '  ok: %s/%s NotFound throughout the %ss settle window\n' "$kind" "$name" "$settle"
    return 0
}

# ---------------------------------------------------------------
# Local helper: assert_still_present <kind> <ns|-> <name> [settle_secs]
#   The mirror of assert_not_found, for Phase 9's hold window: the resource
#   must be there for the WHOLE window, and the moment a GET 404s the
#   assertion fails. A one-shot GET would pass straight through a
#   prune-then-recreate race, which is exactly the shape being ruled out —
#   "the operator had its reconcile chances and chose not to prune".
# ---------------------------------------------------------------
assert_still_present() {
    local kind="$1" ns="$2" name="$3" settle="${4:-30}"
    local deadline nsargs=()
    [ "$ns" != "-" ] && nsargs=(-n "$ns")
    deadline=$(( $(date +%s) + settle ))
    printf '  assert %s/%s STAYS present for %ss ...\n' "$kind" "$name" "$settle"
    while [ "$(date +%s)" -lt "$deadline" ]; do
        if ! kubectl "${nsargs[@]}" get "$kind" "$name" >/dev/null 2>&1; then
            printf 'ERROR: %s/%s disappeared during the hold window\n' "$kind" "$name" >&2
            return 1
        fi
        sleep 5
    done
    printf '  ok: %s/%s present throughout the %ss hold window\n' "$kind" "$name" "$settle"
    return 0
}

# ---------------------------------------------------------------
# Local helpers: app-scope MigrationPlan discovery (ported from
# e2e/app-migration-walk.sh, which learned these the hard way).
#
#   A plan's name is `<app>-migration-<unix-secs>` — unpredictable at
#   authoring time — so it is found by the labels `create_plan_for`
#   stamps, never reconstructed.
#
#   wait_plan_appears writes ALL progress to STDERR: its STDOUT is
#   captured as the plan name, and chatter there would be patched as if
#   it were one.
# ---------------------------------------------------------------
app_scope_plan_name() {
    kubectl -n "$APP_NS" get migrationplan \
        -l "apprafter.io/application=$1,apprafter.io/scope=application" \
        -o jsonpath='{.items[0].metadata.name}' 2>/dev/null || true
}

plan_count_for() {
    kubectl -n "$APP_NS" get migrationplan \
        -l "apprafter.io/application=$1,apprafter.io/scope=application" \
        --no-headers 2>/dev/null | grep -c . || true
}

wait_plan_appears() {
    local app="$1" timeout="${2:-120}" deadline nm
    deadline=$(( $(date +%s) + timeout ))
    printf '  wait an app-scope MigrationPlan for %s to appear (timeout %ss) ...\n' \
        "$app" "$timeout" >&2
    while [ "$(date +%s)" -lt "$deadline" ]; do
        nm="$(app_scope_plan_name "$app")"
        if [ -n "$nm" ]; then
            printf '  ok: MigrationPlan %s/%s exists for %s\n' "$APP_NS" "$nm" "$app" >&2
            printf '%s' "$nm"
            return 0
        fi
        sleep 5
    done
    printf 'ERROR: no app-scope MigrationPlan for %s appeared within %ss\n' "$app" "$timeout" >&2
    kubectl -n "$APP_NS" get migrationplan -o wide >&2 2>&1 || true
    return 1
}

# ---------------------------------------------------------------
# Local helper: wait_not_found <kind> <ns|-> <name> [timeout]
#   Negative assertion for Phase 9 — assert a resource that exists now
#   DISAPPEARS within <timeout> (the prune path). Polls until the GET 404s.
# ---------------------------------------------------------------
wait_not_found() {
    local kind="$1" ns="$2" name="$3" timeout="${4:-90}"
    local deadline nsargs=()
    [ "$ns" != "-" ] && nsargs=(-n "$ns")
    deadline=$(( $(date +%s) + timeout ))
    printf '  wait %s/%s to become NotFound (timeout %ss) ...\n' "$kind" "$name" "$timeout"
    while [ "$(date +%s)" -lt "$deadline" ]; do
        if ! kubectl "${nsargs[@]}" get "$kind" "$name" >/dev/null 2>&1; then
            printf '  ok: %s/%s is NotFound (pruned)\n' "$kind" "$name"
            return 0
        fi
        printf '    %s: %s/%s still present, waiting ...\n' "$(date +%H:%M:%S)" "$kind" "$name"
        sleep 5
    done
    printf 'ERROR: %s/%s never became NotFound within %ss\n' "$kind" "$name" "$timeout" >&2
    kubectl "${nsargs[@]}" get "$kind" "$name" -o yaml >&2 2>&1 || true
    return 1
}

# ---------------------------------------------------------------
# Local helper: gateway_node_ip
#   The host-network Gateway binds 80/443 on the kind NODE's IP (the cilium-envoy
#   DaemonSet runs with hostNetwork, so the listeners live on the node, not on a
#   ClusterIP/LB). The curl probes `--resolve app.<domain>:443:<this-ip>`. We read
#   the kind node's InternalIP (the node container's address on the cluster's
#   docker/podman network), which is reachable from the host that runs the walk
#   (the kind node container is attached to a host-visible bridge). Echoes the IP.
#   NOTE (controller): this is a GUESS at the right reachable address — verify
#   live. detect_host_gateway_ip() is the HOST's address as seen FROM a pod (the
#   wrong direction here: we curl FROM the host INTO the node), so it is not
#   reused. If the node InternalIP is not host-reachable under this runtime,
#   fall back to `127.0.0.1` with a kind extraPortMapping (not configured here).
# ---------------------------------------------------------------
gateway_node_ip() {
    kubectl get node -o jsonpath='{.items[0].status.addresses[?(@.type=="InternalIP")].address}' 2>/dev/null \
        | awk '{print $1; exit}'
}

# ===============================================================
# Phase 0: bring up the kind+Cilium cluster (default CNI + kube-proxy off)
# ===============================================================

phase "Phase 0: kind_up_cilium ${CLUSTER_NAME} (default CNI + kube-proxy disabled)"

kind_up_cilium "$CLUSTER_NAME"

cluster_kubeconfig_write "$CLUSTER_NAME" "$KUBECONFIG_FILE"
export KUBECONFIG="$KUBECONFIG_FILE"
# The cluster exists and $KUBECONFIG points at it — cleanup may now safely
# diagnose/tear it down (and only it).
K3D_CREATED=1
printf '  KUBECONFIG=%s\n' "$KUBECONFIG_FILE"

# ===============================================================
# Phase 1: install Cilium 1.20.6 with the LOADER values (gatewayAPI OFF)
# ===============================================================
#
# ORDER (2026-09-14 — F5). Phases 1/2/2b reproduce the PRODUCTION install
# sequence, which is two-phase and CANNOT be collapsed into one helm install:
#
#   1.  `cluster-bootstrap` helm-installs Cilium from the LOADER values
#       (`_loaderValues.cilium.values`, lifted into the CLI by build.rs).
#       Those carry NO gatewayAPI key — deliberately: the Gateway API CRDs do
#       not exist yet on a fresh cluster, and Cilium's chart only creates its
#       `cilium` GatewayClass when `gateway.networking.k8s.io/v1` is already
#       discoverable (`gatewayClass.create: "auto"`).
#   2.  Argo CD syncs `gateway-api-crds` at wave -25 — the CRDs land.
#   2b. Argo CD syncs `cilium` at wave -20, now WITH `gatewayAPI.enabled: true`
#       (`_components.cilium.values`) — at the SAME chart version, so the image
#       and most of the pod template are unchanged.
#
# Until 2026-09-14 this walk did 2 → 1+2b as a SINGLE `helm install` that
# already had gatewayAPI on, so it could not observe anything about step 2b at
# all. That is the harness encoding a different assumption than the product:
# Cilium runs its Gateway API required-resources check at PROCESS STARTUP, so
# everything about this failure mode lives in whether step 2b restarts the
# cilium pods. A one-shot install starts them once, after the CRDs, and is
# green by construction.
#
# The live symptom when step 2b does NOT roll the pods: the `cilium`
# GatewayClass never Accepts, no Gateway ever reaches Programmed, nothing
# listens on the node's 80/443 — while every Argo Application reports
# Synced/Healthy, because the ConfigMap really was updated. `kubectl -n
# kube-system rollout restart ds/cilium` clears it instantly.
# ===============================================================

phase "Phase 1: install Cilium ${CILIUM_VERSION} with the LOADER values (gatewayAPI OFF)"

CILIUM_LOADER_VALUES="${TMPDIR_WORK}/cilium-loader-values.yaml"
( cd "$REPO_STACK_DIR" && _cue export ./cue -e '_loaderValues.cilium.values' --out yaml ) >"$CILIUM_LOADER_VALUES"
printf '  loader cilium values -> %s\n' "$CILIUM_LOADER_VALUES"
sed 's/^/    /' "$CILIUM_LOADER_VALUES"

# The loader subset MUST NOT mention gatewayAPI — that absence is the whole
# premise of this phase. If someone ever folds the gateway keys into the loader
# export, this walk would silently stop testing the two-phase sequence.
if grep -qi 'gatewayapi' "$CILIUM_LOADER_VALUES"; then
    printf 'ERROR: _loaderValues.cilium.values mentions gatewayAPI — the loader is supposed to install Cilium WITHOUT it (see component_gateway-api-crds.cue)\n' >&2
    exit 1
fi
printf '  ok: loader values carry NO gatewayAPI key (the pre-CRD install)\n'

helm repo add cilium "$CILIUM_REPO" >/dev/null 2>&1 || true
helm repo update cilium >/dev/null 2>&1 || helm repo update >/dev/null 2>&1 || true

# Install Cilium with the loader values. kind_up_cilium already pinned the
# apiserver to 127.0.0.1:6443 inside the node, matching the loader's
# k8sServiceHost/k8sServicePort, so kube-proxy replacement converges.
helm install cilium cilium/cilium \
    --version "$CILIUM_VERSION" \
    --namespace kube-system \
    -f "$CILIUM_LOADER_VALUES" \
    --wait --timeout 8m

printf '  waiting for cilium-operator + cilium-agent Ready ...\n'
kubectl -n kube-system rollout status deploy/cilium-operator --timeout=300s
kubectl -n kube-system rollout status ds/cilium --timeout=300s

# Node must flip Ready now that Cilium owns the CNI.
kubectl wait --for=condition=Ready node --all --timeout=180s
printf '  node Ready (Cilium CNI converged, gateway-api OFF)\n'

# The GatewayClass must NOT exist yet: no CRDs, so the chart's
# `gatewayClass.create: "auto"` guard rendered nothing. Recording it here makes
# the Phase 2b transition unambiguous in the log.
if kubectl get gatewayclass cilium >/dev/null 2>&1; then
    printf '  WARN: gatewayclass cilium already exists before the CRDs — unexpected\n' >&2
else
    printf '  ok: no `cilium` GatewayClass yet (Gateway API CRDs absent)\n'
fi

# ===============================================================
# Phase 2: install Gateway API CRDs (EXPERIMENTAL channel) + assert TLSRoute
# ===============================================================
#
# Wave -25 — AFTER Cilium is already running (Phase 1), strictly BEFORE the
# cilium upgrade that turns gatewayAPI on (Phase 2b). In NEGATIVE mode install
# the STANDARD channel instead (which LACKS TLSRoute) to reproduce the F1
# symptom.
# ===============================================================

if [ "$NEGATIVE" = 1 ]; then
    phase "Phase 2: install Gateway API ${GATEWAY_API_VERSION} then delete required ${TLSROUTE_CRD} (NEGATIVE — F1 repro)"
    # At Gateway API v1.6.3, TLSRoute graduated to v1 and ships in BOTH
    # standard and experimental channels, so the pre-v1.6 standard-channel
    # negative check no longer lacks tlsroutes. Re-mechanise the F1 guard by
    # applying v1.6.3 experimental and then deleting the required v1 tlsroutes
    # CRD (permitted by vap_safeupgrades.yaml, which intercepts CREATE/UPDATE
    # only). Cilium 1.20.6's RequiredGVKs check must catch the missing CRD and
    # leave Gateway/platform unprogrammed.
    printf '  applying %s ...\n' "$GW_API_EXPERIMENTAL_URL"
    retry 5 5 -- kubectl apply --server-side -f "$GW_API_EXPERIMENTAL_URL"
    wait_jsonpath crd - "$TLSROUTE_CRD" \
        '{.status.conditions[?(@.type=="Established")].status}' True 120
    printf '  deleting required CRD %s to reproduce the missing-CRD F1 condition ...\n' "$TLSROUTE_CRD"
    kubectl delete crd "$TLSROUTE_CRD" --wait=true
    if kubectl get crd "$TLSROUTE_CRD" >/dev/null 2>&1; then
        printf 'ERROR: NEGATIVE mode but %s still exists after deletion\n' "$TLSROUTE_CRD" >&2
        exit 1
    fi
    printf '  ok: %s deleted (missing required v1 CRD — the re-mechanised F1 condition)\n' "$TLSROUTE_CRD"
else
    phase "Phase 2: install Gateway API EXPERIMENTAL CRDs ${GATEWAY_API_VERSION} + assert TLSRoute"
    printf '  applying %s ...\n' "$GW_API_EXPERIMENTAL_URL"
    # The experimental install manifest is large; --server-side avoids the
    # last-applied-annotation size limit some CRDs blow.
    retry 5 5 -- kubectl apply --server-side -f "$GW_API_EXPERIMENTAL_URL"
    # F1 MARKER: tlsroutes must be served + Established. With the standard
    # channel this CRD is absent and Cilium's controller never Accepts.
    wait_jsonpath crd - "$TLSROUTE_CRD" \
        '{.status.conditions[?(@.type=="Established")].status}' True 120
    printf '  ok: %s is Established (the F1 marker — present only in experimental)\n' "$TLSROUTE_CRD"
fi

# ===============================================================
# Phase 2b: upgrade Cilium to the chart's host-network gateway values
# ===============================================================
#
# The Argo wave -20 step. Values come straight from the chart source so the
# walk validates the SAME config the platform ships: `_components.cilium.values`
# carries gatewayAPI.{enabled,hostNetwork.enabled}, the envoy NET_BIND_SERVICE
# capabilities, the rollOut* knobs, kube-proxy replacement + k8sServiceHost/Port
# (matching the kind_up_cilium apiserver pin), IPAM, etc.
#
# THE GATE (F5): the cilium AGENT and OPERATOR pods must be REPLACED by this
# upgrade. Cilium reads `enable-gateway-api` from cilium-config at process
# start, so a pod that survives the upgrade keeps the pre-CRD view forever: the
# operator's Gateway API controller never registers and the agent never serves
# the CiliumEnvoyConfig. Same chart version in and out, so nothing about the
# image forces a rollout — only a deliberate pod-template difference does.
# Asserting the replacement here (rather than only the downstream Gateway
# status in Phase 5) localises a regression to its cause in one line.
# ===============================================================

phase "Phase 2b: upgrade Cilium to the chart values (gatewayAPI ON) — must roll the pods"

CILIUM_VALUES="${TMPDIR_WORK}/cilium-values.yaml"
( cd "$REPO_STACK_DIR" && _cue export ./cue -e '_components.cilium.values' --out yaml ) >"$CILIUM_VALUES"
printf '  rendered chart cilium values -> %s\n' "$CILIUM_VALUES"
printf '  --- cilium values (gateway-relevant) ---\n'
grep -iE 'gatewayAPI|hostNetwork|enabled|NET_BIND_SERVICE|keepCapNetBindService|kubeProxyReplacement|k8sService' "$CILIUM_VALUES" | sed 's/^/    /'

# Pod identities BEFORE the upgrade. UIDs, not names: a DaemonSet pod is
# recreated under a fresh name, but a Deployment pod could in principle reuse
# one, and a UID never repeats.
cilium_pod_uids() {
    kubectl -n kube-system get pods -l "$1" \
        -o jsonpath='{range .items[*]}{.metadata.uid}{"\n"}{end}' 2>/dev/null | sort || true
}
AGENT_UIDS_BEFORE="$(cilium_pod_uids 'k8s-app=cilium')"
OPERATOR_UIDS_BEFORE="$(cilium_pod_uids 'io.cilium/app=operator')"
printf '  agent pod UIDs before:    %s\n' "$(printf '%s' "$AGENT_UIDS_BEFORE" | tr '\n' ' ')"
printf '  operator pod UIDs before: %s\n' "$(printf '%s' "$OPERATOR_UIDS_BEFORE" | tr '\n' ' ')"

helm upgrade cilium cilium/cilium \
    --version "$CILIUM_VERSION" \
    --namespace kube-system \
    -f "$CILIUM_VALUES" \
    --wait --timeout 8m

printf '  waiting for cilium-operator + cilium-agent + cilium-envoy Ready ...\n'
# cilium-operator runs the gateway controller; the agent owns the datapath and
# serves the CiliumEnvoyConfig to Envoy over xDS; the STANDALONE cilium-envoy
# DaemonSet binds the host 80/443 listeners.
kubectl -n kube-system rollout status deploy/cilium-operator --timeout=300s
kubectl -n kube-system rollout status ds/cilium --timeout=300s
# The standalone envoy DaemonSet (envoy.enabled: true). Name is `cilium-envoy`.
if kubectl -n kube-system get ds cilium-envoy >/dev/null 2>&1; then
    kubectl -n kube-system rollout status ds/cilium-envoy --timeout=300s
    printf '  ok: cilium-envoy DaemonSet Ready (standalone host-network proxy)\n'
else
    printf '  WARN: no cilium-envoy DaemonSet found (embedded-envoy mode?)\n' >&2
fi

kubectl wait --for=condition=Ready node --all --timeout=180s
printf '  node Ready (Cilium CNI reconverged after the upgrade)\n'

AGENT_UIDS_AFTER="$(cilium_pod_uids 'k8s-app=cilium')"
OPERATOR_UIDS_AFTER="$(cilium_pod_uids 'io.cilium/app=operator')"
printf '  agent pod UIDs after:     %s\n' "$(printf '%s' "$AGENT_UIDS_AFTER" | tr '\n' ' ')"
printf '  operator pod UIDs after:  %s\n' "$(printf '%s' "$OPERATOR_UIDS_AFTER" | tr '\n' ' ')"

# `comm -12` on two sorted lists yields the survivors. Any survivor is a pod
# still running the pre-CRD config — the F5 defect.
agent_survivors="$(comm -12 <(printf '%s\n' "$AGENT_UIDS_BEFORE") <(printf '%s\n' "$AGENT_UIDS_AFTER") | grep -c . || true)"
operator_survivors="$(comm -12 <(printf '%s\n' "$OPERATOR_UIDS_BEFORE") <(printf '%s\n' "$OPERATOR_UIDS_AFTER") | grep -c . || true)"
if [ "${agent_survivors:-0}" -ne 0 ] || [ "${operator_survivors:-0}" -ne 0 ]; then
    printf 'ERROR: the gatewayAPI upgrade did NOT roll the cilium pods (%s agent + %s operator pod(s) survived).\n' \
        "$agent_survivors" "$operator_survivors" >&2
    printf '       Cilium reads enable-gateway-api at process START, so a surviving pod keeps the\n' >&2
    printf '       pre-CRD view: the Gateway API controller never registers and no Gateway is ever\n' >&2
    printf '       Programmed, while every Argo Application still reports Synced/Healthy.\n' >&2
    printf '       Cause: the wave -20 values no longer differ from the loader values in the POD\n' >&2
    printf '       TEMPLATE (only in the ConfigMap). component_cilium.cue sets rollOutCiliumPods /\n' >&2
    printf '       operator.rollOutPods / envoy.rollOutPods precisely to force this rollout — they\n' >&2
    printf '       stamp the cilium-config checksum onto each pod template. If one was dropped, or\n' >&2
    printf '       the loader and chart values were merged into one set, this is the consequence.\n' >&2
    kubectl -n kube-system get pods -l k8s-app=cilium -o wide >&2 2>&1 || true
    kubectl -n kube-system get pods -l 'io.cilium/app=operator' -o wide >&2 2>&1 || true
    exit 1
fi
printf '  ok: every cilium agent + operator pod was replaced by the gatewayAPI upgrade\n'
printf '      (they now start with the Gateway API CRDs already present)\n'

# ===============================================================
# Phase 3: the platform Gateway prerequisites — namespace + self-signed TLS Secret
# ===============================================================

phase "Phase 3: apprafter-system ns + self-signed kubernetes.io/tls Secret (SAN apex+wildcard)"

kubectl create namespace "$OPERATOR_NS" 2>/dev/null || true

# Self-signed cert covering the apex + wildcard (the two HTTPS listeners). The
# Gateway's certificateRefs point at this Secret in apprafter-system.
TLS_KEY="${TMPDIR_WORK}/tls.key"
TLS_CRT="${TMPDIR_WORK}/tls.crt"
_openssl() { if command -v openssl >/dev/null 2>&1; then openssl "$@"; else nix run nixpkgs#openssl -- "$@"; fi; }
_openssl req -x509 -newkey rsa:2048 -nodes \
    -keyout "$TLS_KEY" -out "$TLS_CRT" -days 3 \
    -subj "/CN=${SAMPLE_DOMAIN}" \
    -addext "subjectAltName=DNS:${SAMPLE_DOMAIN},DNS:*.${SAMPLE_DOMAIN}" >/dev/null 2>&1
kubectl -n "$OPERATOR_NS" create secret tls "$TLS_SECRET" \
    --cert="$TLS_CRT" --key="$TLS_KEY" \
    --dry-run=client -o yaml | kubectl apply -f -
printf '  ok: Secret %s/%s created (SAN %s + *.%s)\n' \
    "$OPERATOR_NS" "$TLS_SECRET" "$SAMPLE_DOMAIN" "$SAMPLE_DOMAIN"

# ===============================================================
# Phase 4: render the chart's Gateway + HTTPRoute and apply them
# ===============================================================
#
# Render the SAME gateway.yaml the platform ships (templates/gateway.yaml in
# the dist chart at currentVersion) with a sample allowedDomains entry. The
# guard `{{- if .Values.gateway.allowedDomains }}` emits the Gateway +
# HTTPRoute only when non-empty, so we pass one entry referencing our TLS
# Secret. `--show-only` extracts exactly those two documents.
# ===============================================================

phase "Phase 4: render + apply the chart Gateway 'platform' + HTTPRoute (allowedDomains=[${SAMPLE_DOMAIN}])"

CHART_VER="$( cd "$REPO_STACK_DIR" && _cue export ./cue -e 'currentVersion' --out text )"
DIST_CHART="${REPO_STACK_DIR}/dist/platform-stack-${CHART_VER}"
printf '  chart currentVersion=%s -> %s\n' "$CHART_VER" "$DIST_CHART"
if [ ! -d "$DIST_CHART" ]; then
    # shellcheck disable=SC2016  # literal backticks in the user-facing message
    printf '  dist chart absent; running `make -C %s render-only` ...\n' "$REPO_STACK_DIR"
    make -C "$REPO_STACK_DIR" render-only
fi
[ -d "$DIST_CHART" ] || { printf 'ERROR: dist chart %s not found even after render\n' "$DIST_CHART" >&2; exit 1; }

GATEWAY_MANIFEST="${TMPDIR_WORK}/gateway.yaml"
helm template platform "$DIST_CHART" \
    --namespace "$OPERATOR_NS" \
    --set-json "gateway.allowedDomains=[{\"domain\":\"${SAMPLE_DOMAIN}\",\"certMode\":\"imported\",\"importedCertRef\":\"${TLS_SECRET}\",\"addedAt\":\"2026-06-12\",\"addedBy\":\"gateway-walk\"}]" \
    --show-only templates/gateway.yaml >"$GATEWAY_MANIFEST"

printf '  --- rendered Gateway + HTTPRoute ---\n'
sed 's/^/    /' "$GATEWAY_MANIFEST"

# Sanity: the render must carry a Gateway named `platform` on gatewayClassName
# cilium (else the chart guard / values shape changed under us).
grep -q 'kind: Gateway' "$GATEWAY_MANIFEST" || { printf 'ERROR: rendered manifest has no Gateway (allowedDomains guard?)\n' >&2; exit 1; }
grep -q 'gatewayClassName: cilium' "$GATEWAY_MANIFEST" || { printf 'ERROR: rendered Gateway is not gatewayClassName cilium\n' >&2; exit 1; }

kubectl apply -f "$GATEWAY_MANIFEST"
printf '  Gateway + HTTPRoute applied\n'

phase "Phase 5: the core gate — Gateway platform Programmed (F1 acceptance)"

# ===============================================================
# Phase 5: THE CORE GATE — Gateway platform reaches Programmed (or NOT, negative)
# ===============================================================
#
# The LOAD-BEARING signal is the GATEWAY's Programmed condition, and since
# Cilium 1.20.6 (gateway-api v1.6.3) the GatewayClass `Accepted=True` condition
# is also gated in positive mode: Argo CD v3.6.7's built-in GatewayClass health
# check holds `Application/cilium` Progressing at sync-wave -20 until
# `Accepted=True` lands. On Cilium 1.16.5 `Accepted` stayed `Unknown` because
# of the `supportedFeatures` schema skew against v1.2.1 CRDs.
# ===============================================================

if [ "$NEGATIVE" = 1 ]; then
    gc_accepted=$(kubectl get gatewayclass cilium \
        -o jsonpath='{.status.conditions[?(@.type=="Accepted")].status}' 2>/dev/null || true)
    printf '  (info) GatewayClass cilium Accepted=%q (negative mode — not gated)\n' \
        "${gc_accepted:-<empty>}"
    # NEGATIVE: with the STANDARD channel (no tlsroutes) Cilium's gateway
    # controller fails its required-resources check and never reconciles the
    # Gateway, so `platform` must NOT reach Programmed=True within a generous
    # window. Poll for it to STAY not-Programmed; if it ever flips True the
    # guard would be meaningless (the standard channel would suffice → no F1).
    phase "Phase 5 (NEGATIVE): Gateway platform must NOT reach Programmed (F1 symptom)"
    deadline=$(( $(date +%s) + 180 ))
    programmed=""
    while [ "$(date +%s)" -lt "$deadline" ]; do
        programmed=$(kubectl -n "$OPERATOR_NS" get gateway platform \
            -o jsonpath='{.status.conditions[?(@.type=="Programmed")].status}' 2>/dev/null || true)
        if [ "$programmed" = "True" ]; then
            printf 'ERROR: NEGATIVE mode but Gateway platform Programmed=True with the standard channel — the F1 guard does NOT hold!\n' >&2
            kubectl -n "$OPERATOR_NS" get gateway platform -o yaml >&2 2>&1 || true
            exit 1
        fi
        printf '    %s: Gateway Programmed=%q (want NOT True)\n' "$(date +%H:%M:%S)" "${programmed:-<empty>}"
        sleep 10
    done
    printf '  ok: Gateway platform did NOT reach Programmed with the standard channel (Programmed=%q) — F1 symptom reproduced, guard holds\n' "${programmed:-<empty>}"
    printf '\n--- cilium-operator log (the F1 cause: missing tlsroutes) ---\n'
    kubectl -n kube-system logs deploy/cilium-operator --all-containers --tail=400 2>/dev/null \
        | grep -iE 'tlsroute|gateway|required|crd' | tail -20 | sed 's/^/    /' || true
else
    # POSITIVE: THE F1 ACCEPTANCE — the Gateway reaches Programmed=True, and
    # GatewayClass cilium reaches Accepted=True (required by Argo CD v3.6.7's
    # built-in GatewayClass health check at sync-wave -20).
    phase "Phase 5: assert GatewayClass Accepted=True and Gateway platform Programmed=True"
    printf '  waiting for GatewayClass cilium to reach Accepted=True ...\n'
    wait_jsonpath gatewayclass - cilium \
        '{.status.conditions[?(@.type=="Accepted")].status}' True 120
    gc_accepted=$(kubectl get gatewayclass cilium \
        -o jsonpath='{.status.conditions[?(@.type=="Accepted")].status}' 2>/dev/null || true)
    assert_eq "GatewayClass cilium Accepted" "$gc_accepted" "True"
    printf '  ok: GatewayClass cilium Accepted=True\n'
    printf '  waiting for Gateway platform to reach Programmed=True ...\n'
    if ! kubectl -n "$OPERATOR_NS" wait --for=condition=Programmed \
        gateway/platform --timeout=240s; then
        printf '  kubectl wait timed out; final jsonpath check ...\n' >&2
        wait_jsonpath gateway "$OPERATOR_NS" platform \
            '{.status.conditions[?(@.type=="Programmed")].status}' True 60
    fi
    programmed=$(kubectl -n "$OPERATOR_NS" get gateway platform \
        -o jsonpath='{.status.conditions[?(@.type=="Programmed")].status}' 2>/dev/null || true)
    assert_eq "Gateway platform Programmed" "$programmed" "True"

    # The Gateway also reports Accepted=True (the controller scheduled it).
    gw_accepted=$(kubectl -n "$OPERATOR_NS" get gateway platform \
        -o jsonpath='{.status.conditions[?(@.type=="Accepted")].status}' 2>/dev/null || true)
    assert_eq "Gateway platform Accepted" "$gw_accepted" "True"

    # Every listener (the two 443 HTTPS + the 80 HTTP) must be Programmed — this
    # is what proves the Envoy host-network 80/443 bind config was materialised.
    printf '  --- Gateway listener statuses ---\n'
    kubectl -n "$OPERATOR_NS" get gateway platform \
        -o jsonpath='{range .status.listeners[*]}listener={.name} programmed={.conditions[?(@.type=="Programmed")].status}{"\n"}{end}' \
        2>/dev/null | sed 's/^/    /' || true
    n_listeners=$(kubectl -n "$OPERATOR_NS" get gateway platform \
        -o jsonpath='{range .status.listeners[*]}{.name}{"\n"}{end}' 2>/dev/null | grep -c . || true)
    not_programmed=$(kubectl -n "$OPERATOR_NS" get gateway platform \
        -o jsonpath='{range .status.listeners[*]}{.conditions[?(@.type=="Programmed")].status}{"\n"}{end}' 2>/dev/null \
        | grep -cvi '^True$' || true)
    if [ "${n_listeners:-0}" -lt 3 ]; then
        printf 'ERROR: expected 3 Gateway listeners (apex+wildcard 443, http 80), saw %s\n' "${n_listeners:-0}" >&2
        exit 1
    fi
    if [ "${not_programmed:-0}" -gt 0 ]; then
        printf 'ERROR: %s of %s listener(s) NOT Programmed\n' "$not_programmed" "$n_listeners" >&2
        exit 1
    fi
    printf '  ok: all %s listeners Programmed (Envoy host-network 80/443 config materialised)\n' "$n_listeners"

    # The standalone cilium-envoy pods own the host 80/443 bind — assert at
    # least one is Running (the Gateway being Programmed already implies Cilium
    # materialised the listener config into Envoy; this is corroboration).
    envoy_running=$(kubectl -n kube-system get pods -l k8s-app=cilium-envoy \
        --no-headers 2>/dev/null | grep -c 'Running' || true)
    assert_eq "at least one cilium-envoy pod Running" "$([ "${envoy_running:-0}" -ge 1 ] && echo yes || echo no)" "yes"
    printf '  ok: %s cilium-envoy pod(s) Running (host-network 80/443 proxy)\n' "${envoy_running:-0}"
fi

# ===============================================================
# Phases 6-9: operator-rendered public ingress (1.83b)
# ===============================================================
#
# POSITIVE PATH ONLY. The negative path proved the Gateway never reaches
# Programmed (the F1 symptom), so there is no working platform Gateway for an
# HTTPRoute to attach to — these phases would be meaningless there. Skip them.
#
# Phase 6 deploys the WORKING-TREE operator (1.83b is UNRELEASED, so it cannot
# use the published image — mirrors needs-networkpolicy-walk.sh's Phase 1b:
# build the image from the working tree + kind-load it via cluster_load_image).
# Unlike the needs/* walks this walk does NOT run `apprafter cluster-bootstrap`
# (it installs Cilium directly), so the operator chart's CRDs/RBAC/Deployment
# are applied straight from the chart here. The admission-webhook is NOT
# deployed (see the NOTE after the operator rollout).
if [ "$NEGATIVE" != 1 ]; then

# ===============================================================
# Phase 6: deploy the working-tree operator + Application/PlatformStack CRDs
# ===============================================================

phase "Phase 6: deploy working-tree operator + CRDs (1.83b unreleased)"

builder=podman; command -v podman >/dev/null 2>&1 || builder=docker
printf '  container builder: %s\n' "$builder"

# (a) CRDs first — the operator needs application + platformstack served before
# it reconciles, and the webhook's ValidatingWebhookConfiguration references the
# Application resource. Render the operator chart's CRDs + RBAC + ServiceAccount
# + Deployment with `--namespace "$OPERATOR_NS"` (LOAD-BEARING: the
# ClusterRoleBinding subject is templated as `namespace: {{ .Release.Namespace
# }}`; without -n Helm defaults Release.Namespace to `default`, so the binding
# points at the wrong SA and the operator 403s on every reconcile —
# needs-networkpolicy-walk.sh learned this the hard way, 2026-06-09).
kubectl create namespace "$OPERATOR_NS" 2>/dev/null || true
# The operator chart's rbac.yaml also binds a narrow `nats-reclaim` Role/
# RoleBinding in `nats-system` (workaround for upstream nats-server#5459).
# Full platform-stack installs create `nats-system` at sync-wave -30 via
# `platform-stack/cue/namespaces.cue`; this walk skips cluster-bootstrap and
# applies the chart standalone, so create it before applying RBAC.
kubectl create namespace nats-system 2>/dev/null || true

printf '  applying operator CRDs (server-side) ...\n'
helm template apprafter-operator "$OPERATOR_CHART" \
    --namespace "$OPERATOR_NS" \
    | _yq 'select(.kind == "CustomResourceDefinition")' \
    | kubectl apply --server-side --force-conflicts -f -
for _crd in applications platformstacks migrationplans; do
    retry 12 5 -- kubectl wait --for=condition=Established \
        "crd/${_crd}.apprafter.io" --timeout=30s
done
printf '  ok: applications + platformstacks CRDs Established\n'

# (b) operator RBAC + ServiceAccount + Deployment from the chart.
printf '  applying operator ServiceAccount + RBAC + Deployment ...\n'
helm template apprafter-operator "$OPERATOR_CHART" \
    --namespace "$OPERATOR_NS" \
    | _yq 'select(.kind == "ServiceAccount" or .kind == "ClusterRole" or .kind == "ClusterRoleBinding" or .kind == "Role" or .kind == "RoleBinding" or .kind == "Service" or .kind == "Deployment")' \
    | kubectl apply --server-side --force-conflicts -f -

# (c) build + side-load the working-tree operator image, tagged as the image
# ref the just-applied Deployment references (so IfNotPresent serves it).
OP_IMG=$(kubectl -n "$OPERATOR_NS" get deploy apprafter-operator \
    -o jsonpath='{.spec.template.spec.containers[0].image}')
printf '  building operator image %s from the working tree ...\n' "$OP_IMG"
"$builder" build -f "${REPO_ROOT}/operator/apprafter-operator/Dockerfile" \
    -t "$OP_IMG" "${REPO_ROOT}/operator"
cluster_load_image "$CLUSTER_NAME" "$OP_IMG"
kubectl -n "$OPERATOR_NS" rollout restart deploy/apprafter-operator
kubectl -n "$OPERATOR_NS" rollout status deploy/apprafter-operator --timeout=240s
printf '  ok: apprafter-operator Available (working-tree build)\n'

# NOTE (1.83b): the admission-webhook + cert-manager are INTENTIONALLY NOT
# deployed in this walk. The webhook's 1.83b expose rules (public⇒hostname,
# DNS-1123 subdomain, vpn/tls:false rejects) are a PURE validator fully covered
# by the Task-4 unit tests — a live cluster adds nothing for them. Here the
# webhook's ValidatingWebhookConfiguration (failurePolicy: Fail, no
# namespaceSelector) would only BLOCK the valid Application applies below, and
# its cert-manager CA-injection adds ~5min + flakiness on this bootstrap-less
# cluster (no `apprafter cluster-bootstrap`). A real cluster bootstraps the
# webhook via the platform-stack chart; this walk validates the load-bearing,
# NOT-unit-testable facts — the operator-rendered HTTPRoute + its Gateway-API
# attachment (parentRef :443 → HTTPS listeners, cross-ns hostname match) +
# PublicRouteReady + prune — none of which need the webhook.

# (f) seed the singleton PlatformStack/default in apprafter-system so the
# operator's PublicRouteReady zone-coverage check finds the $SAMPLE_DOMAIN zone
# (read_allowed_domains reads spec.values.gateway.allowedDomains[].domain).
# spec requires channel + autoUpgrade + source + values{tier}; gateway lives
# under values (x-kubernetes-preserve-unknown-fields).
phase "Phase 6d: seed PlatformStack/default (gateway.allowedDomains=[${SAMPLE_DOMAIN}])"
kubectl apply -f - <<YAML
apiVersion: apprafter.io/v1alpha1
kind: PlatformStack
metadata:
  name: default
  namespace: ${OPERATOR_NS}
spec:
  channel: stable
  autoUpgrade: false
  source:
    upstream: oci://ghcr.io/apprafter/platform-stack
    repoURL: oci://ghcr.io/apprafter/platform-stack
    checkInterval: 1h
  values:
    tier: 1
    gateway:
      allowedDomains:
        - domain: ${SAMPLE_DOMAIN}
          certMode: imported
          importedCertRef: ${TLS_SECRET}
          addedAt: "2026-06-12"
          addedBy: gateway-walk
YAML
wait_jsonpath platformstack "$OPERATOR_NS" default \
    '{.spec.values.gateway.allowedDomains[0].domain}' "$SAMPLE_DOMAIN" 60
printf '  ok: PlatformStack/default seeded with the %s zone\n' "$SAMPLE_DOMAIN"

# ===============================================================
# Phase 7: public app acceptance — operator renders an HTTPRoute on :443
# ===============================================================

phase "Phase 7: public Application '${APP_PUBLIC}' -> HTTPRoute on :443 + curl 200"

kubectl create namespace "$APP_NS" 2>/dev/null || true

kubectl apply -f - <<YAML
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: ${APP_PUBLIC}
  namespace: ${APP_NS}
  labels:
    apprafter.io/managed-by: apprafter
spec:
  base:
    image: ${WHOAMI_IMAGE}
    replicas: 1
    expose:
      port: 80
      network: public
      hostname: ${APP_HOSTNAME}
YAML

# The operator renders httproute/web within ~90s.
wait_jsonpath httproute "$APP_NS" "$APP_PUBLIC" \
    '{.metadata.name}' "$APP_PUBLIC" 120
printf '  ok: operator rendered httproute/%s\n' "$APP_PUBLIC"

# parentRefs[0].port == 443 (attaches to the HTTPS listeners ONLY).
route_port=$(kubectl -n "$APP_NS" get httproute "$APP_PUBLIC" \
    -o jsonpath='{.spec.parentRefs[0].port}' 2>/dev/null || true)
assert_eq "httproute/${APP_PUBLIC} parentRefs[0].port" "$route_port" "443"

# The route reaches Accepted=True AND ResolvedRefs=True (status.parents[*]).
# Modelled on Phase 5's Gateway condition jsonpath, over the HTTPRoute's
# per-parent conditions (the operator's route_accepted_resolved reads exactly
# these).
wait_jsonpath httproute "$APP_NS" "$APP_PUBLIC" \
    '{.status.parents[0].conditions[?(@.type=="Accepted")].status}' True 120
wait_jsonpath httproute "$APP_NS" "$APP_PUBLIC" \
    '{.status.parents[0].conditions[?(@.type=="ResolvedRefs")].status}' True 60
printf '  ok: httproute/%s Accepted=True + ResolvedRefs=True\n' "$APP_PUBLIC"

# Application/web PublicRouteReady=True + endpointURL https://app.<domain>/.
wait_jsonpath application.apprafter.io "$APP_NS" "$APP_PUBLIC" \
    '{.status.conditions[?(@.type=="PublicRouteReady")].status}' True 120
ep_url=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_PUBLIC" \
    -o jsonpath='{.status.endpointURL}' 2>/dev/null || true)
assert_eq "Application/${APP_PUBLIC} endpointURL" "$ep_url" "https://${APP_HOSTNAME}/"

# The whoami Deployment is Available, then curl the public endpoint via the
# host-network Gateway on the node IP.
kubectl -n "$APP_NS" wait --for=condition=Available \
    "deployment/${APP_PUBLIC}" --timeout=240s
printf '  ok: %s Deployment Available\n' "$APP_PUBLIC"

NODE_IP="$(gateway_node_ip)"
[ -n "$NODE_IP" ] || { printf 'ERROR: could not resolve the kind node InternalIP for the curl probe\n' >&2; exit 1; }
printf '  node IP for curl --resolve: %s\n' "$NODE_IP"

_curl() { if command -v curl >/dev/null 2>&1; then curl "$@"; else nix run nixpkgs#curl -- "$@"; fi; }

# HTTPS :443 — expect 200 with a whoami body (contains `Hostname:`). Retry a
# window: the Envoy listener + route programming lags the status flip.
printf '  curl https://%s/ (via %s:443) ...\n' "$APP_HOSTNAME" "$NODE_IP"
curl_ok=0
for _i in $(seq 1 18); do
    body=$(_curl -sk --max-time 10 \
        --resolve "${APP_HOSTNAME}:443:${NODE_IP}" \
        "https://${APP_HOSTNAME}/" 2>/dev/null || true)
    code=$(_curl -sk -o /dev/null -w '%{http_code}' --max-time 10 \
        --resolve "${APP_HOSTNAME}:443:${NODE_IP}" \
        "https://${APP_HOSTNAME}/" 2>/dev/null || true)
    # `case`, not `printf | grep -q`: the reader exits on the first match and
    # SIGPIPEs the writer, which under `pipefail` turns a successful match into
    # a failed pipeline. A small body hides it; the shape is still wrong.
    if [ "$code" = "200" ] && case "$body" in *Hostname:*) true ;; *) false ;; esac; then
        curl_ok=1
        printf '  ok: HTTPS 200 with a whoami body (try %d)\n' "$_i"
        break
    fi
    printf '    %s: code=%q hostname-marker=%s (try %d), retrying ...\n' \
        "$(date +%H:%M:%S)" "$code" "$(printf '%s' "$body" | grep -qc 'Hostname:' 2>/dev/null && echo yes || echo no)" "$_i"
    sleep 5
done
if [ "$curl_ok" -ne 1 ]; then
    # shellcheck disable=SC2016  # literal backticks in the user-facing message
    printf 'ERROR: curl https://%s/ never returned 200 with a whoami `Hostname:` body\n' "$APP_HOSTNAME" >&2
    exit 1
fi

# HTTP :80 — 1.83a's catch-all redirect is untouched (the app route attaches to
# :443 only), so a plain http request to the same host still 301s.
printf '  curl -I http://%s/ (via %s:80) — expect 301 ...\n' "$APP_HOSTNAME" "$NODE_IP"
redirect_ok=0
for _i in $(seq 1 12); do
    rcode=$(_curl -sI -o /dev/null -w '%{http_code}' --max-time 10 \
        --resolve "${APP_HOSTNAME}:80:${NODE_IP}" \
        "http://${APP_HOSTNAME}/" 2>/dev/null || true)
    if [ "$rcode" = "301" ]; then
        redirect_ok=1
        printf '  ok: http://%s/ -> 301 (1.83a catch-all redirect intact)\n' "$APP_HOSTNAME"
        break
    fi
    printf '    %s: http code=%q (want 301, try %d), retrying ...\n' "$(date +%H:%M:%S)" "$rcode" "$_i"
    sleep 5
done
[ "$redirect_ok" -eq 1 ] || { printf 'ERROR: http://%s/ did not return 301 (the :80 catch-all redirect regressed)\n' "$APP_HOSTNAME" >&2; exit 1; }

# ===============================================================
# Phase 8: internal app emits NO route
# ===============================================================

phase "Phase 8: internal Application '${APP_INTERNAL}' emits NO HTTPRoute"

kubectl apply -f - <<YAML
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: ${APP_INTERNAL}
  namespace: ${APP_NS}
  labels:
    apprafter.io/managed-by: apprafter
spec:
  base:
    image: ${WHOAMI_IMAGE}
    replicas: 1
    expose:
      port: 80
      network: internal
YAML

# Let the operator reconcile to Ready, then assert NO httproute exists for it
# (a public app got a route in ~30s, so a 60s settle is a generous proof the
# internal app emitted nothing).
wait_jsonpath application.apprafter.io "$APP_NS" "$APP_INTERNAL" \
    '{.status.phase}' Ready 180
assert_not_found httproute "$APP_NS" "$APP_INTERNAL" 60

# Its endpointURL is the internal cluster-DNS form (http://...svc.cluster.local),
# NOT an https:// public URL.
int_ep=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_INTERNAL" \
    -o jsonpath='{.status.endpointURL}' 2>/dev/null || true)
printf '  internal endpointURL=%q\n' "$int_ep"
case "$int_ep" in
    http://*.svc.cluster.local:*) printf '  ok: internal endpointURL is the cluster-DNS form\n' ;;
    https://*) printf 'ERROR: internal app has a public https:// endpointURL: %q\n' "$int_ep" >&2; exit 1 ;;
    *) printf 'ERROR: internal endpointURL is not the cluster-DNS form: %q\n' "$int_ep" >&2; exit 1 ;;
esac
# It must also carry NO PublicRouteReady condition (internal app).
int_prr=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_INTERNAL" \
    -o jsonpath='{.status.conditions[?(@.type=="PublicRouteReady")].status}' 2>/dev/null || true)
assert_eq "internal app has NO PublicRouteReady condition" "${int_prr:-<absent>}" "<absent>"

# ===============================================================
# Phase 9: flip public -> internal prunes the route
# ===============================================================

phase "Phase 9: flip ${APP_PUBLIC} public->internal — HELD, then pruned on approval"

# 2.16b changed what this phase proves, and this walk did not follow: on
# 2026-07-17 the operator learned to gate a destructive Application edit behind
# a MigrationPlan, and from the next night this phase failed for 55 consecutive
# runs waiting for a prune that correctly never came. The product was right and
# the walk was stale — so the phase now asserts the gate as well as the prune,
# which is more coverage than it had before.
#
# NOTE: this walk deploys no admission webhook (see the Phase 6 note), so the
# approval below is unguarded. Approval AUTHORITY — who may set the phase, and
# the F-1b transition guard — is exercised in app-migration-walk.sh, not here.

pre_ep=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_PUBLIC" \
    -o jsonpath='{.status.endpointURL}' 2>/dev/null || true)
# Pinned to its expected value, not just captured: comparing it to the held
# value later would otherwise pass on two empty strings if the read failed on
# both sides — an assertion that asserts nothing.
assert_eq "endpointURL before the flip" "$pre_ep" "https://${APP_HOSTNAME}/"

# ONE merge patch, deliberately: it sets expose.network=internal AND drops the
# hostname (a merge patch cannot delete a scalar key, hence the explicit null).
# That fires TWO destructive candidates — `network-visibility-change` and
# `domain-change` — which the operator rolls into ONE plan carrying both in
# `spec.changes[]`. `domain-change` wins the headline on an alphabetical
# tie-break between two severity-1 `requires-restart` candidates, NOT because
# the network flip was ignored. Splitting the patch would produce two plans and
# two approve cycles for no extra coverage.
kubectl -n "$APP_NS" patch application.apprafter.io "$APP_PUBLIC" --type=merge \
    -p '{"spec":{"base":{"expose":{"network":"internal","hostname":null}}}}'

# --- (1) the gate fires -----------------------------------------------------
# 180s: the pause can wait out one full 60s steady-state requeue if the patch
# lands just after a reconcile.
wait_jsonpath application.apprafter.io "$APP_NS" "$APP_PUBLIC" \
    '{.status.phase}' AwaitingMigrationApproval 180

mp_status=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_PUBLIC" \
    -o jsonpath='{.status.conditions[?(@.type=="MigrationPending")].status}' 2>/dev/null || true)
assert_eq "MigrationPending condition while held" "${mp_status:-<absent>}" "True"

# Found by label — a plan's name embeds a unix timestamp and cannot be
# predicted. NOT by `.status.phase`: a freshly created plan has no status
# subobject at all (the phase is defaulted on read and never stamped), so
# waiting for `pending-approval` would hang for the whole timeout and read as
# "no plan was created".
PLAN="$(wait_plan_appears "$APP_PUBLIC" 120)"

# The plan carries BOTH candidates, not just the headline. Asserting the set is
# what would catch a de-dup or set-algebra regression that gated only one op.
plan_changes_raw=$(kubectl -n "$APP_NS" get migrationplan "$PLAN" \
    -o jsonpath='{range .spec.changes[*]}{.type}{"\n"}{end}' 2>/dev/null || true)
plan_triggers=$(printf '%s' "$plan_changes_raw" | sort -u | tr '\n' ',')
assert_eq "plan gates both candidates" "$plan_triggers" "domain-change,network-visibility-change,"
assert_eq "plan headline trigger" \
    "$(kubectl -n "$APP_NS" get migrationplan "$PLAN" -o jsonpath='{.spec.trigger.type}')" \
    "domain-change"

# --- (2) the previous version keeps serving while held ----------------------
# The point of the gate: nothing is withdrawn until a human agrees. A settle
# window rather than one GET, so the operator demonstrably had reconcile
# chances and chose not to prune.
assert_still_present httproute "$APP_NS" "$APP_PUBLIC" 45

held_ep=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_PUBLIC" \
    -o jsonpath='{.status.endpointURL}' 2>/dev/null || true)
assert_eq "endpointURL is carried through the pause" "$held_ep" "$pre_ep"

# RETRIED, like the structurally identical probe in Phase 7 — a single shot
# here would turn any transient into "stopped serving while merely HELD", a
# false failure reading exactly like a product regression, in the one nightly
# that already spent 55 runs being misread as one.
#
# Code AND body, also like Phase 7: an error page that happened to contain the
# marker would otherwise pass.
#
# Matched with `case`, not `printf | grep -q`: a pipeline whose reader exits on
# the first match SIGPIPEs the writer, and under `pipefail` that turns a
# successful match into a failed pipeline. A small body hides it; the shape is
# still wrong.
held_ok=0
for _i in $(seq 1 6); do
    held_body=$(_curl -sk --max-time 10 --resolve "${APP_HOSTNAME}:443:${NODE_IP}" \
        "https://${APP_HOSTNAME}/" 2>/dev/null || true)
    held_code=$(_curl -sk -o /dev/null -w '%{http_code}' --max-time 10 \
        --resolve "${APP_HOSTNAME}:443:${NODE_IP}" \
        "https://${APP_HOSTNAME}/" 2>/dev/null || true)
    case "$held_code:$held_body" in
        200:*Hostname:*)
            held_ok=1
            printf '  ok: %s still SERVING over the held route (try %d)\n' "$APP_HOSTNAME" "$_i"
            break ;;
    esac
    printf '    %s: code=%q hostname-marker=no (try %d), retrying ...\n' \
        "$(date +%H:%M:%S)" "$held_code" "$_i"
    sleep 5
done
[ "$held_ok" -eq 1 ] || {
    printf 'ERROR: %s stopped serving while the change was merely HELD (last code=%q)\n' \
        "$APP_HOSTNAME" "${held_code:-}" >&2
    exit 1
}

# PublicRouteReady is deliberately NOT asserted here. The paused status write
# emits exactly two conditions and replaces the whole atomic array, so the
# condition is gone the instant the gate fires — while the route is still live
# and serving. Its absence is therefore not evidence about the route, which is
# why the post-prune check below is annotated the same way.

# --- (3) approve, and only then does the route go --------------------------
# Raw kubectl, not `apprafter migration approve`: the CLI resolves its
# kubeconfig through `.apprafter/state.json`, which this bootstrap-less kind
# walk never creates. `--subresource=status` is mandatory — the CRD declares
# the status subresource, and without the flag the apiserver drops the stanza,
# kubectl exits 0, and the plan never moves.
printf '  approving MigrationPlan %s/%s ...\n' "$APP_NS" "$PLAN"
kubectl -n "$APP_NS" patch migrationplan "$PLAN" --subresource=status \
    --type=merge -p '{"status":{"phase":"approved"}}'

# An app-scope plan is a consumed ticket: the Application controller DELETES it
# after applying the approved spec. Waiting for `completed` would race — the
# plan sits in it for about one reconcile.
wait_not_found migrationplan "$APP_NS" "$PLAN" 90

# 120s: a 30s paused-arm backstop plus reconcile slack. The happy path is
# watch-driven and lands in a second or two.
wait_not_found httproute "$APP_NS" "$APP_PUBLIC" 120

wait_jsonpath application.apprafter.io "$APP_NS" "$APP_PUBLIC" '{.status.phase}' Ready 120

# THE load-bearing proof that the approved spec actually rendered: endpointURL
# flips only when the render path ran with the new spec. Exact, and a hard
# failure — the loose glob and the WARN it used to carry could not tell a flip
# from a stale value.
flipped_ep=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_PUBLIC" \
    -o jsonpath='{.status.endpointURL}' 2>/dev/null || true)
assert_eq "endpointURL flipped to the internal cluster-DNS form" \
    "$flipped_ep" "http://${APP_PUBLIC}.${APP_NS}.svc.cluster.local:80"

# Trailing sanity only. It went at PAUSE time, not at prune time, so it is not
# itself proof that the route was withdrawn — the NotFound above and the
# endpointURL flip carry that.
post_prr=$(kubectl -n "$APP_NS" get application.apprafter.io "$APP_PUBLIC" \
    -o jsonpath='{.status.conditions[?(@.type=="PublicRouteReady")].status}' 2>/dev/null || true)
assert_eq "PublicRouteReady absent after the flip" "${post_prr:-<absent>}" "<absent>"

# Anti-loop: a hash or baseline-stamping regression shows up as the gate
# immediately re-firing after consumption, which would otherwise look like a
# clean pass.
sleep 30
assert_eq "no plan re-created after consumption" "$(plan_count_for "$APP_PUBLIC")" "0"

fi  # end NEGATIVE != 1 (Phases 6-9)

# ===============================================================
# Done — tear down on success path
# ===============================================================

trap - EXIT

if [ -z "${APPRAFTER_E2E_SKIP_DESTROY:-}" ]; then
    k3d_down "$CLUSTER_NAME" || true
else
    printf '\nAPPRAFTER_E2E_SKIP_DESTROY set — leaving cluster %s up.\n' \
        "$CLUSTER_NAME"
fi

rm -rf "$TMPDIR_WORK"

if [ "$NEGATIVE" = 1 ]; then
    printf '\ngateway-walk (NEGATIVE) GREEN in %s\n' "$(elapsed)"
    printf 'Proven: with required v1 CRD %s deleted from Gateway API %s, the Cilium %s gateway controller fails its RequiredGVKs check and the platform Gateway does NOT reach Programmed (re-mechanised F1 guard).\n' "$TLSROUTE_CRD" "$GATEWAY_API_VERSION" "$CILIUM_VERSION"
else
    printf '\ngateway-walk GREEN in %s\n' "$(elapsed)"
    printf 'Proven (1.83a): EXPERIMENTAL Gateway API CRDs (tlsroutes Established) -> Cilium %s gateway controller passes its required-resources check + reconciles -> the chart host-network Gateway platform reaches Programmed=True with all 3 listeners (apex+wildcard 443, http 80) Programmed. The 1.83a F1 fix (0.2.27) validated under real Cilium.\n' "$CILIUM_VERSION"
    printf 'Proven (1.83b + 2.16b): the working-tree operator renders a per-Application HTTPRoute on :443 for a public app (Accepted + ResolvedRefs; PublicRouteReady=True; endpointURL https://%s/), the app serves HTTP 200 through the Gateway while http://:80 still 301-redirects; an internal app emits NO route (cluster-DNS endpointURL); and flipping public->internal is HELD behind a MigrationPlan gating both domain-change and network-visibility-change — the route keeps serving while held, and only approval consumes the plan and prunes it.\n' "$APP_HOSTNAME"
fi
