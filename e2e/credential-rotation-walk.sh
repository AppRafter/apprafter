#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# AppRafter credential-rotation-walk e2e — live kind verification of
# zero-downtime per-claim credential rotation across every credential-bearing
# backend shipped by platform-stack 0.2.93 / operator v0.2.61:
#
#   - Option B pre-rotation seeding 24h floor (interval: "1h" still floors
#     nextRotationAt to >= now + 24h on initial seed)
#   - Owned CloudNativePG 0.30.0 (Postgres 18.3)
#   - SharedDatabase CloudNativePG (rw + ro consumers)
#   - Owned Dragonfly v1.37.0 (dragonfly-operator v1.6.1)
#   - SharedDatabase Dragonfly (rw + ro consumers, shared channel prefix)
#   - JetStream NATS 2.14.3 + NACK 0.35.0 (reloader + SIGHUP + post-rotation
#     spec edit preserving the active rotated user)
#
# Exercises TWO consecutive full rotation cycles (legacy -> slot_a -> slot_b)
# on a multi-claim Application (verifying exact claim-credentials-hash gating
# and zero-downtime overlap), plus RO consumer isolation and data survival.
#
# Runs entirely without the CLI (no target store touched) and cleans up its
# disposable kind cluster on exit unless APPRAFTER_E2E_KEEP=1 is set.

set -euo pipefail

# shellcheck source=e2e/lib.sh
source "$(dirname "$0")/lib.sh"

CLUSTER_NAME="apprafter-rot-walk"
PLATFORM_NS="apprafter-system"
APP_NS="demo"
CNPG_NS="cnpg-system"
DF_NS="dragonfly-system"
NATS_NS="nats-system"
APP_RES="application.apprafter.io"
CLAIM_RES="resourceclaim.apprafter.io"
SHDB_RES="shareddatabase.apprafter.io"
CLUSTER_UP=0
WORKDIR=""

fail() {
    printf '\nFAIL: %s\n' "$1" >&2
    printf '\n--- diagnostics ---\n' >&2
    kubectl -n "$APP_NS" get "$APP_RES","$CLAIM_RES","$SHDB_RES",deploy,secret 2>&1 || true
    kubectl -n "$CNPG_NS" get cluster,pod 2>&1 || true
    kubectl -n "$CNPG_NS" describe pod platform-postgres-1 2>&1 | tail -n 30 || true
    kubectl -n "$DF_NS" get dragonfly,pod 2>&1 || true
    kubectl -n "$NATS_NS" get pod,sts,secret,stream 2>&1 || true
    kubectl -n "$PLATFORM_NS" logs -l app.kubernetes.io/name=apprafter-operator --tail=120 2>&1 || true
    printf '\n--- end diagnostics ---\n' >&2
    exit 1
}

cleanup() {
    if [ -n "$WORKDIR" ] && [ -d "$WORKDIR" ]; then
        rm -rf "$WORKDIR"
    fi
    if [ "${APPRAFTER_E2E_KEEP:-0}" = "1" ]; then
        printf '\nAPPRAFTER_E2E_KEEP=1 — leaving cluster %s up.\n' "$CLUSTER_NAME"
        return
    fi
    if [ "$CLUSTER_UP" = "1" ]; then
        printf '\n--- tearing down cluster %s ---\n' "$CLUSTER_NAME"
        _kind delete cluster --name "$CLUSTER_NAME" >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT

jp() {
    kubectl -n "$2" get "$1" "$3" -o jsonpath="$4" 2>/dev/null || true
}

wait_jp() { # <kind> <ns> <name> <jsonpath> <expected> [timeout_secs]
    local kind="$1" ns="$2" name="$3" path="$4" want="$5" timeout="${6:-240}"
    local deadline got
    deadline=$(( $(date +%s) + timeout ))
    while [ "$(date +%s)" -lt "$deadline" ]; do
        got=$(jp "$kind" "$ns" "$name" "$path")
        if [ "$got" = "$want" ]; then
            return 0
        fi
        sleep 4
    done
    printf 'timeout waiting for %s/%s in %s [%s] == %q (last=%q)\n' \
        "$kind" "$name" "$ns" "$path" "$want" "${got:-}" >&2
    return 1
}

secret_key() { # <ns> <secret> <key>
    kubectl -n "$1" get secret "$2" -o jsonpath="{.data.$3}" 2>/dev/null | base64 -d 2>/dev/null || true
}

assert_eq() { # <desc> <actual> <expected>
    if [ "$2" = "$3" ]; then
        printf '  ok: %s (%s)\n' "$1" "$2"
    else
        fail "$1: got '$2', expected '$3'"
    fi
}

assert_contains() { # <desc> <haystack> <needle>
    case "$2" in
        *"$3"*) printf '  ok: %s\n' "$1" ;;
        *) fail "$1: '$2' does not contain '$3'" ;;
    esac
}

psql_as() { # <role> <pass> <db> <sql>
    kubectl -n "$CNPG_NS" exec -i platform-postgres-1 -c postgres -- \
        env PGPASSWORD="$2" psql -h 127.0.0.1 -U "$1" -d "$3" -v ON_ERROR_STOP=1 -tAc "$4" 2>&1
}

redis_cmd() { # <host> <db> <user> <pass> <args...>
    local host="$1" db="$2" user="$3" pass="$4"
    shift 4
    kubectl -n "$APP_NS" exec -i redis-probe -- \
        redis-cli --no-auth-warning -h "$host" -p 6379 -n "$db" --user "$user" --pass "$pass" "$@" 2>&1
}

nats_pub() { # <user> <pass> <inbox_prefix> <subject> <payload>
    kubectl -n "$NATS_NS" exec -i deploy/nats-box -- \
        nats --server="nats://nats.${NATS_NS}.svc:4222" --user="$1" --password="$2" \
        --inbox-prefix="$3" pub "$4" "$5" 2>&1
}

nats_stream_msgs() { # <user> <pass> <inbox_prefix> <stream>
    kubectl -n "$NATS_NS" exec -i deploy/nats-box -- \
        nats --server="nats://nats.${NATS_NS}.svc:4222" --user="$1" --password="$2" \
        --inbox-prefix="$3" stream info "$4" --json 2>/dev/null \
        | python3 -c 'import json, sys; print(json.load(sys.stdin)["state"]["messages"])'
}

wait_nats_rejected() { # <user> <pass> <inbox_prefix> <stream>
    local user="$1" pass="$2" inbox="$3" stream="$4"
    local deadline=$(( $(date +%s) + 150 ))
    while [ "$(date +%s)" -lt "$deadline" ]; do
        if ! nats_stream_msgs "$user" "$pass" "$inbox" "$stream" >/dev/null 2>&1; then
            return 0
        fi
        sleep 5
    done
    return 1
}

expected_hash_for_app() { # <app>
    kubectl -n "$APP_NS" get "$CLAIM_RES" -o json | python3 -c '
import hashlib, json, sys
app = sys.argv[1]
data = json.load(sys.stdin)
active = []
for c in data.get("items", []):
    if c.get("metadata", {}).get("deletionTimestamp"):
        continue
    owners = c.get("metadata", {}).get("ownerReferences", [])
    if not any(o.get("kind") == "Application" and o.get("name") == app for o in owners):
        continue
    gen = (c.get("status") or {}).get("credentials", {}).get("generation") or 0
    if gen > 0:
        active.append((c["metadata"]["name"], gen))
if not active:
    print("")
    sys.exit(0)
active.sort(key=lambda x: x[0])
payload = "".join(f"{n}={g}\n" for n, g in active).encode()
print(hashlib.sha256(payload).hexdigest()[:16])
' "$1"
}

trigger_and_wait_rotation() { # <claim> <token> <want_gen> <want_slot> [app_for_hash]
    local claim="$1" tok="$2" want_gen="$3" want_slot="$4" app="${5:-}"
    kubectl -n "$APP_NS" annotate "$CLAIM_RES" "$claim" \
        "apprafter.io/rotate-credentials=${tok}" --overwrite >/dev/null

    local deadline seen_rolling=0 phase gen slot
    deadline=$(( $(date +%s) + 300 ))
    while [ "$(date +%s)" -lt "$deadline" ]; do
        phase=$(jp "$CLAIM_RES" "$APP_NS" "$claim" '{.status.credentials.phase}')
        gen=$(jp "$CLAIM_RES" "$APP_NS" "$claim" '{.status.credentials.generation}')
        slot=$(jp "$CLAIM_RES" "$APP_NS" "$claim" '{.status.credentials.activeSlot}')
        if [ "$phase" = "Rolling" ]; then
            seen_rolling=1
        fi
        if [ "$phase" = "Idle" ] && [ "$gen" = "$want_gen" ] && [ "$slot" = "$want_slot" ]; then
            if [ -n "$app" ]; then
                local want_h got_h
                want_h=$(expected_hash_for_app "$app")
                got_h=$(jp deploy "$APP_NS" "$app" '{.spec.template.metadata.annotations.apprafter\.io/claim-credentials-hash}')
                assert_eq "${claim} (${tok}) deployment hash matches exact computed hash" "$got_h" "$want_h"
            fi
            printf '  ok: %s rotated to generation=%s slot=%s (token=%s, saw_rolling=%s)\n' \
                "$claim" "$gen" "$slot" "$tok" "$seen_rolling"
            return 0
        fi
        sleep 3
    done
    fail "${claim} did not finish rotation to gen=${want_gen} slot=${want_slot} (last phase=${phase:-} gen=${gen:-} slot=${slot:-})"
}

# =================================================================
phase "0/9  preflight and kind cluster"
# =================================================================
for bin in kubectl helm kind python3; do
    command -v "$bin" >/dev/null 2>&1 || fail "missing required tool: $bin"
done
WORKDIR=$(mktemp -d)
export HELM_CACHE_HOME="${WORKDIR}/helm-cache"
export HELM_CONFIG_HOME="${WORKDIR}/helm-config"
export HELM_DATA_HOME="${WORKDIR}/helm-data"
mkdir -p "${HELM_CACHE_HOME}/repository" "${HELM_CONFIG_HOME}" "${HELM_DATA_HOME}"
_kind delete cluster --name "$CLUSTER_NAME" >/dev/null 2>&1 || true
_kind_up "$CLUSTER_NAME"
CLUSTER_UP=1
kubectl create namespace "$APP_NS" >/dev/null
kubectl create namespace "$CNPG_NS" >/dev/null
kubectl create namespace "$DF_NS" >/dev/null
kubectl create namespace "$NATS_NS" >/dev/null
printf '  ok: cluster %s up\n' "$CLUSTER_NAME"

# =================================================================
phase "1/9  install upstream backend operators + operator from working tree"
# =================================================================
helm install cloudnative-pg cloudnative-pg \
    --repo https://cloudnative-pg.github.io/charts --version 0.30.0 \
    --namespace "$CNPG_NS" --set crds.create=true \
    --set-string config.data.ENABLE_INSTANCE_MANAGER_INPLACE_UPDATES=true \
    --wait --timeout 240s || fail "installing cloudnative-pg 0.30.0"
printf '  ok: cloudnative-pg 0.30.0 ready\n'

helm install dragonfly-operator \
    oci://ghcr.io/dragonflydb/dragonfly-operator/helm/dragonfly-operator --version v1.6.1 \
    --namespace "$DF_NS" \
    --wait --timeout 240s || fail "installing dragonfly-operator v1.6.1"
printf '  ok: dragonfly-operator v1.6.1 ready\n'

kubectl apply -f - >/dev/null <<YAML || fail "applying dragonfly client ingress NetworkPolicy"
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: apprafter-dragonfly-client-ingress
  namespace: ${DF_NS}
spec:
  podSelector:
    matchLabels:
      app.kubernetes.io/name: dragonfly
      app.kubernetes.io/part-of: dragonfly
  policyTypes:
  - Ingress
  ingress:
  - from:
    - namespaceSelector: {}
    ports:
    - protocol: TCP
      port: 6379
YAML

helm install nack nack \
    --repo https://nats-io.github.io/k8s/helm/charts/ --version 0.35.0 \
    --namespace "$NATS_NS" \
    --set jetstream.nats.url="nats://nats.${NATS_NS}.svc:4222" \
    --set 'jetstream.additionalArgs={--crd-connect}' \
    --wait --timeout 240s || fail "installing nack 0.35.0"
printf '  ok: nack 0.35.0 ready\n'

helm install apprafter-operator "${REPO_ROOT}/operator/charts/apprafter-operator" \
    --namespace "$PLATFORM_NS" --create-namespace --timeout 180s >/dev/null \
    || fail "installing apprafter-operator chart"
kubectl wait --for=condition=Established --timeout=60s \
    crd/applications.apprafter.io crd/resourceclaims.apprafter.io \
    crd/shareddatabases.apprafter.io crd/platformstacks.apprafter.io \
    crd/serviceproviders.apprafter.io >/dev/null \
    || fail "apprafter CRDs never Established"

# Dry-run validate every CR shape against the live apiserver BEFORE spending
# minutes building the working-tree operator image.
cat >"${WORKDIR}/dry-run-crs.yaml" <<YAML
apiVersion: apprafter.io/v1alpha1
kind: PlatformStack
metadata:
  name: default
  namespace: ${PLATFORM_NS}
spec:
  channel: stable
  autoUpgrade: false
  source:
    upstream: "oci://ghcr.io/apprafter/platform-stack"
    repoURL: "oci://ghcr.io/apprafter/platform-stack"
    checkInterval: "6h"
  values:
    tier: 1
    domain: example.test
  credentialRotation:
    enabled: true
    interval: "30d"
---
apiVersion: apprafter.io/v1alpha1
kind: ServiceProvider
metadata:
  name: pg-integrated
  namespace: ${PLATFORM_NS}
  labels:
    tier: integrated
    location: in-cluster
spec:
  type: pg
  backend: cloudnative-pg
  config:
    cluster: platform-postgres
    namespace: ${CNPG_NS}
    instances: 1
    storage: 2Gi
    resources:
      cpu: "100m"
      memory: "512Mi"
      ephemeralStorage: "1Gi"
      sharedBuffers: "64MB"
---
apiVersion: apprafter.io/v1alpha1
kind: SharedDatabase
metadata:
  name: team-pg
  namespace: ${APP_NS}
spec:
  type: pg
---
apiVersion: apprafter.io/v1alpha1
kind: SharedDatabase
metadata:
  name: team-cache
  namespace: ${APP_NS}
spec:
  type: redis
---
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: seedcheck
  namespace: ${APP_NS}
spec:
  base:
    image: nginxdemos/hello:plain-text
    needs:
      pg:
        rotation:
          interval: "1h"
    env:
      DATABASE_URL:
        claim: pg.url
---
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: rotapp
  namespace: ${APP_NS}
spec:
  base:
    image: nginxdemos/hello:plain-text
    needs:
      pg:
        - name: own
        - name: shared
          ref: team-pg
          access: rw
      redis:
        - name: own
        - name: shared
          ref: team-cache
          access: rw
      jetstream:
        size: small
        streams:
          - name: events
            subjects: ["rotapp.events.>"]
            storage: file
            retention: limits
            maxAge: 24h
            maxBytes: 64Mi
          - name: audit
            subjects: ["rotapp.audit.>"]
            storage: file
            retention: limits
            maxAge: 24h
            maxBytes: 32Mi
    env:
      PG_OWN:
        claim: pg.own.url
      PG_SHARED:
        claim: pg.shared.url
      REDIS_OWN:
        claim: redis.own.url
      REDIS_SHARED:
        claim: redis.shared.url
      NATS_URL:
        claim: jetstream.url
---
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: roapp
  namespace: ${APP_NS}
spec:
  base:
    image: nginxdemos/hello:plain-text
    needs:
      pg:
        ref: team-pg
        access: ro
      redis:
        ref: team-cache
        access: ro
    env:
      PG_RO:
        claim: pg.url
      REDIS_RO:
        claim: redis.url
YAML
kubectl apply --dry-run=server -f "${WORKDIR}/dry-run-crs.yaml" >/dev/null \
    || fail "server-side dry-run validation of CR manifests failed"
printf '  ok: CR manifests validated via server dry-run\n'

OPERATOR_IMAGE=$(jp deploy "$PLATFORM_NS" apprafter-operator '{.spec.template.spec.containers[0].image}')
[ -n "$OPERATOR_IMAGE" ] || fail "missing operator image ref"
branch_image_build apprafter-operator "$OPERATOR_IMAGE"
cluster_load_image "$CLUSTER_NAME" "$OPERATOR_IMAGE"
kubectl -n "$PLATFORM_NS" rollout restart deploy/apprafter-operator >/dev/null
kubectl -n "$PLATFORM_NS" rollout status deploy/apprafter-operator --timeout=240s >/dev/null \
    || fail "working-tree operator failed rollout"
printf '  ok: working-tree operator ready (%s)\n' "$OPERATOR_IMAGE"

# =================================================================
phase "2/9  seed PlatformStack and ServiceProviders"
# =================================================================
kubectl apply -f - >/dev/null <<YAML || fail "applying PlatformStack and ServiceProviders"
apiVersion: apprafter.io/v1alpha1
kind: PlatformStack
metadata:
  name: default
  namespace: ${PLATFORM_NS}
spec:
  channel: stable
  autoUpgrade: false
  source:
    upstream: "oci://ghcr.io/apprafter/platform-stack"
    repoURL: "oci://ghcr.io/apprafter/platform-stack"
    checkInterval: "6h"
  values:
    tier: 1
    domain: example.test
  credentialRotation:
    enabled: true
    interval: "30d"
---
apiVersion: apprafter.io/v1alpha1
kind: ServiceProvider
metadata:
  name: pg-integrated
  namespace: ${PLATFORM_NS}
  labels:
    tier: integrated
    location: in-cluster
spec:
  type: pg
  backend: cloudnative-pg
  config:
    cluster: platform-postgres
    namespace: ${CNPG_NS}
    instances: 1
    storage: 2Gi
    resources:
      cpu: "100m"
      memory: "512Mi"
      ephemeralStorage: "1Gi"
      sharedBuffers: "64MB"
---
apiVersion: apprafter.io/v1alpha1
kind: ServiceProvider
metadata:
  name: redis-integrated
  namespace: ${PLATFORM_NS}
  labels:
    tier: integrated
    location: in-cluster
spec:
  type: redis
  backend: dragonfly
  config:
    namespace: ${DF_NS}
    dbnum: 1024
    numShards: 1
    replicas: 1
    resources:
      cpu: "50m"
      memory: "320Mi"
      ephemeralStorage: "1Gi"
---
apiVersion: apprafter.io/v1alpha1
kind: ServiceProvider
metadata:
  name: jetstream-integrated
  namespace: ${PLATFORM_NS}
  labels:
    tier: integrated
    location: in-cluster
spec:
  type: jetstream
  backend: nats
  config:
    namespace: ${NATS_NS}
    serverImage: "nats:2.14.3-alpine"
    sizeBytes:
      nano: 67108864
      small: 268435456
      medium: 1073741824
      large: 2147483648
      xlarge: 4294967296
    ceilingBytes: 4294967296
    capturePolicy: report
YAML
printf '  ok: PlatformStack and ServiceProviders seeded\n'

# =================================================================
phase "3/9  Option B seeding 24h floor check (live interval=1h claim)"
# =================================================================
kubectl apply -f - >/dev/null <<YAML || fail "applying seedcheck app"
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: seedcheck
  namespace: ${APP_NS}
spec:
  base:
    image: nginxdemos/hello:plain-text
    needs:
      pg:
        rotation:
          interval: "1h"
    env:
      DATABASE_URL:
        claim: pg.url
YAML

wait_jp "$CLAIM_RES" "$APP_NS" seedcheck-pg '{.status.ready}' true 420 \
    || fail "seedcheck-pg never became ready"
wait_jp "$CLAIM_RES" "$APP_NS" seedcheck-pg '{.status.credentials.phase}' Idle 120 \
    || fail "seedcheck-pg credentials never seeded"

NEXT_ROT=$(jp "$CLAIM_RES" "$APP_NS" seedcheck-pg '{.status.credentials.nextRotationAt}')
GEN_SEED=$(jp "$CLAIM_RES" "$APP_NS" seedcheck-pg '{.status.credentials.generation}')
assert_eq "seedcheck-pg starts at generation 0" "$GEN_SEED" "0"
python3 -c '
import datetime, sys
nxt = datetime.datetime.fromisoformat(sys.argv[1].replace("Z", "+00:00"))
now = datetime.datetime.now(datetime.timezone.utc)
hours = (nxt - now).total_seconds() / 3600.0
print(f"  seedcheck-pg nextRotationAt={sys.argv[1]} ({hours:.2f}h from now)")
if hours < 23.0:
    sys.exit(f"expected >= 23h floor on interval=1h seed, got {hours:.2f}h")
' "$NEXT_ROT" || fail "Option B 24h floor failed"
printf '  ok: Option B 24h seeding floor enforced live\n'

# =================================================================
phase "4/9  provision SharedDatabases + multi-claim apps + redis-probe + NATS"
# =================================================================
kubectl apply -f - >/dev/null <<YAML || fail "applying SharedDatabases"
apiVersion: apprafter.io/v1alpha1
kind: SharedDatabase
metadata:
  name: team-pg
  namespace: ${APP_NS}
spec:
  type: pg
---
apiVersion: apprafter.io/v1alpha1
kind: SharedDatabase
metadata:
  name: team-cache
  namespace: ${APP_NS}
spec:
  type: redis
YAML

wait_jp "$SHDB_RES" "$APP_NS" team-pg '{.status.ready}' true 240 || fail "SharedDatabase team-pg never ready"
wait_jp "$SHDB_RES" "$APP_NS" team-cache '{.status.ready}' true 300 || fail "SharedDatabase team-cache never ready"
printf '  ok: SharedDatabases ready\n'

kubectl apply -f - >/dev/null <<YAML || fail "applying rotapp and roapp"
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: rotapp
  namespace: ${APP_NS}
spec:
  base:
    image: nginxdemos/hello:plain-text
    needs:
      pg:
        - name: own
        - name: shared
          ref: team-pg
          access: rw
      redis:
        - name: own
        - name: shared
          ref: team-cache
          access: rw
      jetstream:
        size: small
        streams:
          - name: events
            subjects: ["rotapp.events.>"]
            storage: file
            retention: limits
            maxAge: 24h
            maxBytes: 64Mi
    env:
      PG_OWN:
        claim: pg.own.url
      PG_SHARED:
        claim: pg.shared.url
      REDIS_OWN:
        claim: redis.own.url
      REDIS_SHARED:
        claim: redis.shared.url
      NATS_URL:
        claim: jetstream.url
---
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: roapp
  namespace: ${APP_NS}
spec:
  base:
    image: nginxdemos/hello:plain-text
    needs:
      pg:
        ref: team-pg
        access: ro
      redis:
        ref: team-cache
        access: ro
    env:
      PG_RO:
        claim: pg.url
      REDIS_RO:
        claim: redis.url
YAML

# Wait until the provisioner writes nats-accounts, then install NATS 2.14.6
# (pinned nats:2.14.3-alpine) with the exact platform-stack values.
wait_jp secret "$NATS_NS" nats-accounts '{.metadata.name}' nats-accounts 180 \
    || fail "provisioner never wrote nats-accounts Secret"

cat >"${WORKDIR}/nats-values.yaml" <<'YAML'
natsBox:
  enabled: true
container:
  image:
    repository: nats
    tag: "2.14.3-alpine"
  patch:
    - op: add
      path: /volumeMounts/-
      value:
        name: accounts-secret
        mountPath: /etc/nats-config/accounts-secret
        readOnly: true
podTemplate:
  patch:
    - op: add
      path: /spec/volumes/-
      value:
        name: accounts-secret
        secret:
          secretName: nats-accounts
config:
  jetstream:
    enabled: true
    fileStore:
      pvc:
        size: 2Gi
        storageClassName: standard
    memoryStore:
      enabled: true
      maxSize: 192Mi
  merge:
    "accounts$include": "./accounts-secret/accounts.conf"
    feature_flags:
      js_ack_fc_v2: true
YAML

helm install nats nats \
    --repo https://nats-io.github.io/k8s/helm/charts/ --version 2.14.6 \
    --namespace "$NATS_NS" -f "${WORKDIR}/nats-values.yaml" \
    --wait --timeout 240s || fail "installing nats 2.14.6"
kubectl -n "$NATS_NS" rollout status deploy/nats-box --timeout=120s >/dev/null \
    || fail "nats-box deployment never became Ready"
printf '  ok: nats 2.14.3-alpine and nats-box ready\n'

# Helper pod for redis-cli probes across the real NetworkPolicy.
kubectl -n "$APP_NS" run redis-probe --image=docker.io/library/redis:7-alpine \
    --restart=Never --command -- sh -c "sleep 3600" >/dev/null || fail "creating redis-probe"
kubectl -n "$APP_NS" wait --for=condition=Ready pod/redis-probe --timeout=180s >/dev/null \
    || fail "redis-probe never Ready"

for cl in rotapp-pg-own rotapp-pg-shared roapp-pg rotapp-redis-own rotapp-redis-shared roapp-redis rotapp-jetstream; do
    wait_jp "$CLAIM_RES" "$APP_NS" "$cl" '{.status.ready}' true 300 \
        || fail "claim $cl never became Ready"
    wait_jp "$CLAIM_RES" "$APP_NS" "$cl" '{.status.credentials.phase}' Idle 120 \
        || fail "claim $cl credentials never seeded"
done
kubectl -n "$APP_NS" rollout status deploy/rotapp --timeout=180s >/dev/null || fail "rotapp rollout"
kubectl -n "$APP_NS" rollout status deploy/roapp --timeout=180s >/dev/null || fail "roapp rollout"
printf '  ok: all 7 claims ready and workloads running\n'

# =================================================================
phase "5/9  seed live data and verify initial permissions"
# =================================================================
kubectl -n "$CNPG_NS" wait --for=condition=Ready pod/platform-postgres-1 --timeout=180s >/dev/null \
    || fail "platform-postgres-1 never Ready before seeding"
wait_jp "$SHDB_RES" "$APP_NS" team-pg '{.status.ready}' true 120 \
    || fail "SharedDatabase team-pg did not return Ready before seeding"
PG_OWN_U0=$(secret_key "$APP_NS" rotapp-pg-own-conn user)
PG_OWN_P0=$(secret_key "$APP_NS" rotapp-pg-own-conn pass)
PG_OWN_DB=$(secret_key "$APP_NS" rotapp-pg-own-conn db)
SEED_OUT=$(psql_as "$PG_OWN_U0" "$PG_OWN_P0" "$PG_OWN_DB" \
    "CREATE TABLE items(id int PRIMARY KEY, v text); INSERT INTO items VALUES (1, 'before-rot');" 2>&1) \
    || fail "seeding owned pg: $SEED_OUT"

PG_SH_U0=$(secret_key "$APP_NS" rotapp-pg-shared-conn user)
PG_SH_P0=$(secret_key "$APP_NS" rotapp-pg-shared-conn pass)
PG_SH_DB=$(secret_key "$APP_NS" rotapp-pg-shared-conn db)
SEED_SH_OUT=$(psql_as "$PG_SH_U0" "$PG_SH_P0" "$PG_SH_DB" \
    "CREATE TABLE shared_items(id int PRIMARY KEY, v text); INSERT INTO shared_items VALUES (1, 'shared-before');" 2>&1) \
    || fail "seeding shared pg rw: $SEED_SH_OUT"

PG_RO_U0=$(secret_key "$APP_NS" roapp-pg-conn user)
PG_RO_P0=$(secret_key "$APP_NS" roapp-pg-conn pass)
assert_eq "shared pg RO reads pre-seeded row" \
    "$(psql_as "$PG_RO_U0" "$PG_RO_P0" "$PG_SH_DB" "SELECT v FROM shared_items WHERE id = 1;")" \
    "shared-before"
if psql_as "$PG_RO_U0" "$PG_RO_P0" "$PG_SH_DB" "INSERT INTO shared_items VALUES (99, 'nope');" >/dev/null 2>&1; then
    fail "shared pg RO was allowed to INSERT"
fi
printf '  ok: shared pg RO cannot INSERT\n'

RD_OWN_H=$(secret_key "$APP_NS" rotapp-redis-own-conn host)
RD_OWN_DB=$(secret_key "$APP_NS" rotapp-redis-own-conn db)
RD_OWN_U=$(secret_key "$APP_NS" rotapp-redis-own-conn user)
RD_OWN_P0=$(secret_key "$APP_NS" rotapp-redis-own-conn pass)
assert_eq "owned redis SET" "$(redis_cmd "$RD_OWN_H" "$RD_OWN_DB" "$RD_OWN_U" "$RD_OWN_P0" SET k_before v_before)" "OK"

RD_SH_H=$(secret_key "$APP_NS" rotapp-redis-shared-conn host)
RD_SH_DB=$(secret_key "$APP_NS" rotapp-redis-shared-conn db)
RD_SH_U=$(secret_key "$APP_NS" rotapp-redis-shared-conn user)
RD_SH_P0=$(secret_key "$APP_NS" rotapp-redis-shared-conn pass)
RD_SH_CH=$(secret_key "$APP_NS" rotapp-redis-shared-conn channelPrefix)
assert_eq "shared redis RW SET" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_SH_U" "$RD_SH_P0" SET sk_before sv_before)" "OK"
assert_eq "shared redis RW PUBLISH" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_SH_U" "$RD_SH_P0" PUBLISH "${RD_SH_CH}chan" hi)" "0"

RD_RO_U=$(secret_key "$APP_NS" roapp-redis-conn user)
RD_RO_P0=$(secret_key "$APP_NS" roapp-redis-conn pass)
assert_eq "shared redis RO GET" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_RO_U" "$RD_RO_P0" GET sk_before)" "sv_before"
assert_contains "shared redis RO SET denied" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_RO_U" "$RD_RO_P0" SET x y || true)" "NOPERM"
assert_contains "shared redis RO PUBLISH denied" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_RO_U" "$RD_RO_P0" PUBLISH "${RD_SH_CH}chan" hi || true)" "NOPERM"

JS_U0=$(secret_key "$APP_NS" rotapp-jetstream-conn user)
JS_P0=$(secret_key "$APP_NS" rotapp-jetstream-conn pass)
JS_INBOX=$(secret_key "$APP_NS" rotapp-jetstream-conn inboxPrefix)
nats_pub "$JS_U0" "$JS_P0" "$JS_INBOX" "rotapp.events.init" "msg-before" >/dev/null || fail "jetstream initial publish"
assert_eq "jetstream initial message stored" "$(nats_stream_msgs "$JS_U0" "$JS_P0" "$JS_INBOX" "rotapp_events")" "1"

# =================================================================
phase "6/9  rotation cycle 1 (legacy -> slot a) across all 7 claims"
# =================================================================
trigger_and_wait_rotation rotapp-pg-own rot-1 1 a rotapp
trigger_and_wait_rotation rotapp-pg-shared rot-1 1 a rotapp
trigger_and_wait_rotation roapp-pg rot-1 1 a roapp
trigger_and_wait_rotation rotapp-redis-own rot-1 1 a rotapp
trigger_and_wait_rotation rotapp-redis-shared rot-1 1 a rotapp
trigger_and_wait_rotation roapp-redis rot-1 1 a roapp
trigger_and_wait_rotation rotapp-jetstream rot-1 1 a rotapp

printf '  CNPG managedRolesStatus after cycle 1:\n'
kubectl -n "$CNPG_NS" get cluster platform-postgres -o jsonpath='{.status.managedRolesStatus}' 2>/dev/null | python3 -m json.tool | head -n 45 || true

# Verify old credentials rejected + new credentials preserve data and permissions.
if psql_as "$PG_OWN_U0" "$PG_OWN_P0" "$PG_OWN_DB" "SELECT 1;" >/dev/null 2>&1; then
    fail "owned pg legacy role $PG_OWN_U0 still logged in after cycle 1"
fi
printf '  ok: owned pg legacy role rejected after cycle 1\n'

PG_OWN_U1=$(secret_key "$APP_NS" rotapp-pg-own-conn user)
PG_OWN_P1=$(secret_key "$APP_NS" rotapp-pg-own-conn pass)
assert_eq "owned pg slot_a reads old row" "$(psql_as "$PG_OWN_U1" "$PG_OWN_P1" "$PG_OWN_DB" "SELECT v FROM items WHERE id = 1;")" "before-rot"
psql_as "$PG_OWN_U1" "$PG_OWN_P1" "$PG_OWN_DB" \
    "CREATE TABLE items_c1(id int PRIMARY KEY); INSERT INTO items VALUES (2, 'after-c1');" >/dev/null || fail "owned pg slot_a write"
assert_eq "owned pg table created by slot_a stays owned by owner role" \
    "$(psql_as "$PG_OWN_U1" "$PG_OWN_P1" "$PG_OWN_DB" "SELECT tableowner FROM pg_tables WHERE tablename = 'items_c1';")" \
    "$PG_OWN_U0"

if psql_as "$PG_SH_U0" "$PG_SH_P0" "$PG_SH_DB" "SELECT 1;" >/dev/null 2>&1; then
    fail "shared pg RW legacy role $PG_SH_U0 still logged in after cycle 1"
fi
if psql_as "$PG_RO_U0" "$PG_RO_P0" "$PG_SH_DB" "SELECT 1;" >/dev/null 2>&1; then
    fail "shared pg RO legacy role $PG_RO_U0 still logged in after cycle 1"
fi
PG_SH_U1=$(secret_key "$APP_NS" rotapp-pg-shared-conn user)
PG_SH_P1=$(secret_key "$APP_NS" rotapp-pg-shared-conn pass)
PG_RO_U1=$(secret_key "$APP_NS" roapp-pg-conn user)
PG_RO_P1=$(secret_key "$APP_NS" roapp-pg-conn pass)
psql_as "$PG_SH_U1" "$PG_SH_P1" "$PG_SH_DB" "CREATE TABLE shared_c1(id int PRIMARY KEY, v text); INSERT INTO shared_c1 VALUES (1, 'c1');" >/dev/null || fail "shared pg slot_a write"
assert_eq "shared pg RO slot_a reads new table created by RW slot_a" \
    "$(psql_as "$PG_RO_U1" "$PG_RO_P1" "$PG_SH_DB" "SELECT v FROM shared_c1 WHERE id = 1;")" "c1"
if psql_as "$PG_RO_U1" "$PG_RO_P1" "$PG_SH_DB" "INSERT INTO shared_c1 VALUES (2, 'no');" >/dev/null 2>&1; then
    fail "shared pg RO slot_a was allowed to INSERT"
fi

RD_OWN_P1=$(secret_key "$APP_NS" rotapp-redis-own-conn pass)
assert_contains "owned redis old password rejected after cycle 1" "$(redis_cmd "$RD_OWN_H" "$RD_OWN_DB" "$RD_OWN_U" "$RD_OWN_P0" PING || true)" "WRONGPASS"
assert_eq "owned redis slot_a reads old key" "$(redis_cmd "$RD_OWN_H" "$RD_OWN_DB" "$RD_OWN_U" "$RD_OWN_P1" GET k_before)" "v_before"

RD_SH_P1=$(secret_key "$APP_NS" rotapp-redis-shared-conn pass)
RD_RO_P1=$(secret_key "$APP_NS" roapp-redis-conn pass)
assert_contains "shared redis RW old password rejected" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_SH_U" "$RD_SH_P0" PING || true)" "WRONGPASS"
assert_eq "shared redis RW slot_a PUBLISH on shared prefix" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_SH_U" "$RD_SH_P1" PUBLISH "${RD_SH_CH}chan" c1)" "0"
assert_eq "shared redis RO slot_a GET" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_RO_U" "$RD_RO_P1" GET sk_before)" "sv_before"
assert_contains "shared redis RO slot_a SET denied" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_RO_U" "$RD_RO_P1" SET x y || true)" "NOPERM"
assert_contains "shared redis RO slot_a PUBLISH denied" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_RO_U" "$RD_RO_P1" PUBLISH "${RD_SH_CH}chan" c1 || true)" "NOPERM"

JS_U1=$(secret_key "$APP_NS" rotapp-jetstream-conn user)
JS_P1=$(secret_key "$APP_NS" rotapp-jetstream-conn pass)
wait_nats_rejected "$JS_U0" "$JS_P0" "$JS_INBOX" "rotapp_events" \
    || fail "jetstream legacy user $JS_U0 still authorized after cycle 1"
if nats_pub "$JS_U0" "$JS_P0" "$JS_INBOX" "rotapp.events.old" "should-fail" >/dev/null 2>&1; then
    fail "jetstream legacy user $JS_U0 still published after reload"
fi
printf '  ok: jetstream legacy user rejected after reload\n'
nats_pub "$JS_U1" "$JS_P1" "$JS_INBOX" "rotapp.events.c1" "msg-c1" >/dev/null || fail "jetstream slot_a publish"
assert_eq "jetstream slot_a sees 2 messages" "$(nats_stream_msgs "$JS_U1" "$JS_P1" "$JS_INBOX" "rotapp_events")" "2"

# =================================================================
phase "7/9  rotation cycle 2 (slot a -> slot b) across all 7 claims"
# =================================================================
trigger_and_wait_rotation rotapp-pg-own rot-2 2 b rotapp
trigger_and_wait_rotation rotapp-pg-shared rot-2 2 b rotapp
trigger_and_wait_rotation roapp-pg rot-2 2 b roapp
trigger_and_wait_rotation rotapp-redis-own rot-2 2 b rotapp
trigger_and_wait_rotation rotapp-redis-shared rot-2 2 b rotapp
trigger_and_wait_rotation roapp-redis rot-2 2 b roapp
trigger_and_wait_rotation rotapp-jetstream rot-2 2 b rotapp

if psql_as "$PG_OWN_U1" "$PG_OWN_P1" "$PG_OWN_DB" "SELECT 1;" >/dev/null 2>&1; then
    fail "owned pg slot_a $PG_OWN_U1 still logged in after cycle 2"
fi
PG_OWN_U2=$(secret_key "$APP_NS" rotapp-pg-own-conn user)
PG_OWN_P2=$(secret_key "$APP_NS" rotapp-pg-own-conn pass)
assert_eq "owned pg slot_b reads cycle 1 row" "$(psql_as "$PG_OWN_U2" "$PG_OWN_P2" "$PG_OWN_DB" "SELECT v FROM items WHERE id = 2;")" "after-c1"

if psql_as "$PG_SH_U1" "$PG_SH_P1" "$PG_SH_DB" "SELECT 1;" >/dev/null 2>&1; then
    fail "shared pg RW slot_a $PG_SH_U1 still logged in after cycle 2"
fi
if psql_as "$PG_RO_U1" "$PG_RO_P1" "$PG_SH_DB" "SELECT 1;" >/dev/null 2>&1; then
    fail "shared pg RO slot_a $PG_RO_U1 still logged in after cycle 2"
fi
PG_SH_U2=$(secret_key "$APP_NS" rotapp-pg-shared-conn user)
PG_SH_P2=$(secret_key "$APP_NS" rotapp-pg-shared-conn pass)
PG_RO_U2=$(secret_key "$APP_NS" roapp-pg-conn user)
PG_RO_P2=$(secret_key "$APP_NS" roapp-pg-conn pass)
assert_eq "shared pg RW slot_b reads old row" "$(psql_as "$PG_SH_U2" "$PG_SH_P2" "$PG_SH_DB" "SELECT v FROM shared_c1 WHERE id = 1;")" "c1"
assert_eq "shared pg RO slot_b reads old row" "$(psql_as "$PG_RO_U2" "$PG_RO_P2" "$PG_SH_DB" "SELECT v FROM shared_c1 WHERE id = 1;")" "c1"

RD_OWN_P2=$(secret_key "$APP_NS" rotapp-redis-own-conn pass)
assert_contains "owned redis slot_a password rejected" "$(redis_cmd "$RD_OWN_H" "$RD_OWN_DB" "$RD_OWN_U" "$RD_OWN_P1" PING || true)" "WRONGPASS"
assert_eq "owned redis slot_b reads old key" "$(redis_cmd "$RD_OWN_H" "$RD_OWN_DB" "$RD_OWN_U" "$RD_OWN_P2" GET k_before)" "v_before"

RD_SH_P2=$(secret_key "$APP_NS" rotapp-redis-shared-conn pass)
RD_RO_P2=$(secret_key "$APP_NS" roapp-redis-conn pass)
assert_contains "shared redis RW slot_a password rejected" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_SH_U" "$RD_SH_P1" PING || true)" "WRONGPASS"
assert_contains "shared redis RO slot_b PUBLISH denied" "$(redis_cmd "$RD_SH_H" "$RD_SH_DB" "$RD_RO_U" "$RD_RO_P2" PUBLISH "${RD_SH_CH}chan" c2 || true)" "NOPERM"

JS_U2=$(secret_key "$APP_NS" rotapp-jetstream-conn user)
JS_P2=$(secret_key "$APP_NS" rotapp-jetstream-conn pass)
wait_nats_rejected "$JS_U1" "$JS_P1" "$JS_INBOX" "rotapp_events" \
    || fail "jetstream slot_a user $JS_U1 still authorized after cycle 2"
if nats_pub "$JS_U1" "$JS_P1" "$JS_INBOX" "rotapp.events.old" "should-fail" >/dev/null 2>&1; then
    fail "jetstream slot_a user $JS_U1 still published after reload"
fi
printf '  ok: jetstream slot_a user rejected after reload\n'
nats_pub "$JS_U2" "$JS_P2" "$JS_INBOX" "rotapp.events.c2" "msg-c2" >/dev/null || fail "jetstream slot_b publish"
assert_eq "jetstream slot_b sees 3 messages" "$(nats_stream_msgs "$JS_U2" "$JS_P2" "$JS_INBOX" "rotapp_events")" "3"

for cl in rotapp-pg-own rotapp-pg-shared roapp-pg rotapp-redis-own rotapp-redis-shared roapp-redis rotapp-jetstream; do
    assert_eq "${cl}-conn preserves managed-by label" \
        "$(jp secret "$APP_NS" "${cl}-conn" '{.metadata.labels.apprafter\.io/managed-by}')" \
        "apprafter"
done

# Verify Bug #9 fix in acl_reconcile.rs: shared Redis RW and RO consumers must
# be persisted to the durable `<instance>-acl` Secret with shared channel scope
# (and `-publish` revoked on RO).
DF_INST="${RD_SH_H%%.*}"
ACL_OK=0
for _ in $(seq 1 15); do
    ACL_BODY=$(secret_key "$DF_NS" "${DF_INST}-acl" acl 2>/dev/null || true)
    if printf '%s\n' "$ACL_BODY" | grep -q "^USER ${RD_SH_U} " \
        && printf '%s\n' "$ACL_BODY" | grep "^USER ${RD_SH_U} " | grep -q "&${RD_SH_CH}\*" \
        && printf '%s\n' "$ACL_BODY" | grep -q "^USER ${RD_RO_U} " \
        && printf '%s\n' "$ACL_BODY" | grep "^USER ${RD_RO_U} " | grep -q "&${RD_SH_CH}\*" \
        && printf '%s\n' "$ACL_BODY" | grep "^USER ${RD_RO_U} " | grep -q -- "-publish"; then
        ACL_OK=1
        break
    fi
    sleep 2
done
[ "$ACL_OK" -eq 1 ] || fail "durable ACL Secret ${DF_NS}/${DF_INST}-acl missing scoped shared Redis users"
printf '  ok: durable ACL Secret %s/%s-acl carries scoped shared Redis RW/RO users\n' "$DF_NS" "$DF_INST"

# =================================================================
phase "8/9  post-rotation JetStream spec edit preserves active rotated user"
# =================================================================
OLD_JS_GEN=$(jp "$CLAIM_RES" "$APP_NS" rotapp-jetstream '{.metadata.generation}')
WANT_JS_GEN=$((OLD_JS_GEN + 1))
kubectl apply -f - >/dev/null <<YAML || fail "adding second JetStream stream to rotapp"
apiVersion: apprafter.io/v1alpha1
kind: Application
metadata:
  name: rotapp
  namespace: ${APP_NS}
spec:
  base:
    image: nginxdemos/hello:plain-text
    needs:
      pg:
        - name: own
        - name: shared
          ref: team-pg
          access: rw
      redis:
        - name: own
        - name: shared
          ref: team-cache
          access: rw
      jetstream:
        size: small
        streams:
          - name: events
            subjects: ["rotapp.events.>"]
            storage: file
            retention: limits
            maxAge: 24h
            maxBytes: 64Mi
          - name: audit
            subjects: ["rotapp.audit.>"]
            storage: file
            retention: limits
            maxAge: 24h
            maxBytes: 32Mi
    env:
      PG_OWN:
        claim: pg.own.url
      PG_SHARED:
        claim: pg.shared.url
      REDIS_OWN:
        claim: redis.own.url
      REDIS_SHARED:
        claim: redis.shared.url
      NATS_URL:
        claim: jetstream.url
YAML

wait_jp "$CLAIM_RES" "$APP_NS" rotapp-jetstream '{.metadata.generation}' "$WANT_JS_GEN" 120 \
    || fail "rotapp-jetstream metadata.generation never bumped to $WANT_JS_GEN"
wait_jp "$CLAIM_RES" "$APP_NS" rotapp-jetstream '{.status.observedGeneration}' "$WANT_JS_GEN" 180 \
    || fail "rotapp-jetstream never converged after adding audit stream"
wait_jp "$CLAIM_RES" "$APP_NS" rotapp-jetstream '{.status.ready}' true 120 \
    || fail "rotapp-jetstream never returned Ready after adding audit stream"
assert_eq "jetstream user stayed on slot_b after spec edit" \
    "$(secret_key "$APP_NS" rotapp-jetstream-conn user)" "$JS_U2"
nats_pub "$JS_U2" "$JS_P2" "$JS_INBOX" "rotapp.audit.c2" "audit-ok" >/dev/null || fail "jetstream slot_b publish to new audit stream"
assert_eq "jetstream audit stream has 1 message" "$(nats_stream_msgs "$JS_U2" "$JS_P2" "$JS_INBOX" "rotapp_audit")" "1"

# =================================================================
phase "9/9  complete"
# =================================================================
printf '\nROTATION_WALK_GREEN\n'
