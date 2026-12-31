// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Unit and stateful fake-apiserver tests for WI-822: idempotent update
//! reconciliation of already-Ready JetStream `ResourceClaim`s.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use kube::client::Body;
use kube::Client;
use serde_json::{json, Value};

use operator_core::{Metrics, ResourceClaim, ResourceClaimCondition};

use crate::nats_client::{FakeNats, StreamSummary};
use crate::reconcile::{
    nack_object_detail, nack_object_ready, needs_jetstream_reconcile, patch_status_if_changed,
    reconcile, should_provision, ClaimStatusFields,
};
use crate::{Context, JETSTREAM_FIELD_MANAGER, PROVISIONER_FINALIZER, SIZE_FIELD_MANAGER};

#[derive(Clone, Debug, Default)]
enum NackMode {
    #[default]
    AllReady,
    /// Object Kubernetes metadata.names that do not yet carry Ready=True.
    PendingNames(BTreeSet<String>),
}

#[derive(Default)]
struct JsState {
    claims: BTreeMap<(String, String), Value>,
    secrets: BTreeMap<(String, String), Value>,
    providers: Vec<Value>,
    platformstacks: BTreeMap<(String, String), Value>,
    nack_accounts: BTreeMap<(String, String), Value>,
    nack_streams: BTreeMap<(String, String), Value>,
    nack_consumers: BTreeMap<(String, String), Value>,
    nack_mode: NackMode,
    calls: Vec<(String, String, Option<String>)>,
    deleted_pods: Vec<(String, String)>,
}

#[derive(Clone, Default)]
struct JsFakeApiserver {
    state: Arc<Mutex<JsState>>,
}

impl JsFakeApiserver {
    fn new(claim: Value, existing_streams: usize, mode: NackMode) -> Self {
        let mut s = JsState {
            nack_mode: mode,
            ..Default::default()
        };
        let ns = claim["metadata"]["namespace"].as_str().unwrap().to_string();
        let cname = claim["metadata"]["name"].as_str().unwrap().to_string();
        s.claims.insert((ns.clone(), cname.clone()), claim);
        s.providers.push(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ServiceProvider",
            "metadata": { "name": "jetstream-integrated", "namespace": "apprafter-system" },
            "spec": {
                "type": "jetstream",
                "backend": "nats",
                "labels": { "tier": "integrated" },
                "config": {
                    "namespace": "nats-system",
                    "ceilingBytes": 4_294_967_296u64,
                    "sizeBytes": { "small": 268_435_456u64, "medium": 1_073_741_824u64 }
                }
            }
        }));
        s.platformstacks.insert(
            ("apprafter-system".into(), "default".into()),
            json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "PlatformStack",
                "metadata": {
                    "name": "default",
                    "namespace": "apprafter-system",
                    "annotations": { "apprafter.io/nats-auto-enabled": "true" }
                },
                "spec": {
                    "channel": "stable",
                    "source": {
                        "upstream": "oci://ghcr.io/apprafter/platform-stack",
                        "repoURL": "oci://ghcr.io/apprafter/platform-stack",
                        "checkInterval": "6h"
                    },
                    "values": { "tier": 1 },
                    "overrides": { "nats": { "enabled": true } }
                }
            }),
        );
        s.secrets.insert(
            (ns.clone(), format!("{cname}-conn")),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": format!("{cname}-conn"), "namespace": ns, "resourceVersion": "1" },
                "data": {
                    "pass": base64::engine::general_purpose::STANDARD.encode("stable-pass")
                }
            }),
        );
        s.secrets.insert(
            ("nats-system".into(), format!("nats-mgr-{ns}")),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": format!("nats-mgr-{ns}"), "namespace": "nats-system", "resourceVersion": "1" },
                "data": {
                    "password": base64::engine::general_purpose::STANDARD.encode("mgr-pass")
                }
            }),
        );
        let _ = existing_streams;
        Self {
            state: Arc::new(Mutex::new(s)),
        }
    }

    fn client(&self) -> Client {
        let st = self.state.clone();
        let svc = tower::service_fn(move |req: http::Request<Body>| {
            let st = st.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let fm = req.uri().query().and_then(|q| {
                    q.split('&')
                        .find_map(|kv| kv.strip_prefix("fieldManager=").map(str::to_string))
                });
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let mut s = st.lock().unwrap();
                s.calls.push((method.clone(), path.clone(), fm.clone()));
                let (code, resp) = s.handle(&method, &path, fm.as_deref(), body);
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(code)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&resp).unwrap()))
                        .unwrap(),
                )
            }
        });
        Client::new(svc, "default")
    }

    fn claim(&self, ns: &str, name: &str) -> ResourceClaim {
        let raw = self
            .state
            .lock()
            .unwrap()
            .claims
            .get(&(ns.into(), name.into()))
            .cloned()
            .expect("claim present");
        serde_json::from_value(raw).expect("valid ResourceClaim")
    }

    fn set_nack_mode(&self, mode: NackMode) {
        self.state.lock().unwrap().nack_mode = mode;
    }

    fn status_patch_count(&self) -> usize {
        self.state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(m, p, fm)| {
                m == "PATCH"
                    && p.ends_with("/status")
                    && fm.as_deref() == Some(crate::FIELD_MANAGER)
            })
            .count()
    }

    fn clear_calls(&self) {
        self.state.lock().unwrap().calls.clear();
    }
}

impl JsState {
    fn handle(&mut self, method: &str, path: &str, fm: Option<&str>, body: Value) -> (u16, Value) {
        let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (method, seg.as_slice()) {
            ("GET", ["apis", "apprafter.io", "v1alpha1", "serviceproviders"]) => (
                200,
                json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "ServiceProviderList", "metadata": {}, "items": self.providers }),
            ),
            ("GET", ["apis", "apprafter.io", "v1alpha1", "resourceclaims"]) => (
                200,
                json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "ResourceClaimList", "metadata": {}, "items": self.claims.values().cloned().collect::<Vec<_>>() }),
            ),
            ("GET", ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "resourceclaims"]) => {
                let items: Vec<Value> = self
                    .claims
                    .iter()
                    .filter(|((n, _), _)| n == ns)
                    .map(|(_, v)| v.clone())
                    .collect();
                (
                    200,
                    json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "ResourceClaimList", "metadata": {}, "items": items }),
                )
            }
            (
                "PATCH",
                ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "resourceclaims", name, "status"],
            ) => {
                let Some(c) = self.claims.get_mut(&(ns.to_string(), name.to_string())) else {
                    return (
                        404,
                        json!({ "kind": "Status", "status": "Failure", "code": 404 }),
                    );
                };
                if c["status"].is_null() {
                    c["status"] = json!({});
                }
                let st = c["status"].as_object_mut().unwrap();
                let incoming = body["status"].as_object().cloned().unwrap_or_default();
                match fm {
                    Some(SIZE_FIELD_MANAGER) => {
                        if let Some(sz) = incoming.get("size") {
                            st.insert("size".into(), sz.clone());
                        }
                    }
                    Some(JETSTREAM_FIELD_MANAGER) => {
                        if let Some(streams) = incoming.get("streams") {
                            st.insert("streams".into(), streams.clone());
                        }
                        if let Some(conds) = incoming.get("conditions").and_then(Value::as_array) {
                            let mut existing: Vec<Value> = st
                                .get("conditions")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            existing.retain(|e| {
                                !matches!(
                                    e.get("type").and_then(Value::as_str),
                                    Some(
                                        "ForeignSubjectCapture"
                                            | "NamespaceDrainRisk"
                                            | "ConsumeTargetMissing"
                                            | "WorkqueueSubjectOverlap"
                                            | "PrefixPreCaptured"
                                    )
                                )
                            });
                            existing.extend(conds.iter().cloned());
                            st.insert("conditions".into(), Value::Array(existing));
                        }
                    }
                    _ => {
                        for k in ["ready", "connectionSecretRef", "observedGeneration"] {
                            if let Some(v) = incoming.get(k) {
                                st.insert(k.into(), v.clone());
                            } else {
                                st.remove(k);
                            }
                        }
                        if let Some(conds) = incoming.get("conditions").and_then(Value::as_array) {
                            let mut existing: Vec<Value> = st
                                .get("conditions")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            existing
                                .retain(|e| e.get("type").and_then(Value::as_str) != Some("Ready"));
                            existing.extend(conds.iter().cloned());
                            st.insert("conditions".into(), Value::Array(existing));
                        }
                    }
                }
                (200, c.clone())
            }
            ("GET", ["api", "v1", "namespaces", ns, "secrets", name]) => {
                match self.secrets.get(&(ns.to_string(), name.to_string())) {
                    Some(sec) => (200, sec.clone()),
                    None => (
                        404,
                        json!({ "kind": "Status", "status": "Failure", "code": 404, "reason": "NotFound" }),
                    ),
                }
            }
            ("POST", ["api", "v1", "namespaces", ns, "secrets"]) => {
                let name = body["metadata"]["name"].as_str().unwrap().to_string();
                let mut stored = body;
                if let Some(string_data) =
                    stored.get("stringData").and_then(Value::as_object).cloned()
                {
                    let mut b64 = serde_json::Map::new();
                    for (k, v) in string_data {
                        if let Some(txt) = v.as_str() {
                            b64.insert(
                                k,
                                json!(base64::engine::general_purpose::STANDARD.encode(txt)),
                            );
                        }
                    }
                    stored["data"] = Value::Object(b64);
                }
                stored["metadata"]["resourceVersion"] = json!("1");
                self.secrets.insert((ns.to_string(), name), stored.clone());
                (200, stored)
            }
            ("PUT", ["api", "v1", "namespaces", ns, "secrets", name])
            | ("PATCH", ["api", "v1", "namespaces", ns, "secrets", name]) => {
                let mut stored = body;
                if let Some(string_data) =
                    stored.get("stringData").and_then(Value::as_object).cloned()
                {
                    let mut b64 = serde_json::Map::new();
                    for (k, v) in string_data {
                        if let Some(txt) = v.as_str() {
                            b64.insert(
                                k,
                                json!(base64::engine::general_purpose::STANDARD.encode(txt)),
                            );
                        }
                    }
                    stored["data"] = Value::Object(b64);
                }
                stored["metadata"]["resourceVersion"] = json!("2");
                self.secrets
                    .insert((ns.to_string(), name.to_string()), stored.clone());
                (200, stored)
            }
            (
                "GET",
                ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "platformstacks", name],
            ) => match self.platformstacks.get(&(ns.to_string(), name.to_string())) {
                Some(ps) => (200, ps.clone()),
                None => (
                    404,
                    json!({ "kind": "Status", "status": "Failure", "code": 404 }),
                ),
            },
            ("GET", ["apis", "apps", "v1", "namespaces", _ns, "statefulsets", name]) => (
                200,
                json!({
                    "apiVersion": "apps/v1", "kind": "StatefulSet",
                    "metadata": { "name": name },
                    "status": { "replicas": 1, "readyReplicas": 1 }
                }),
            ),
            ("GET", ["apis", "apiextensions.k8s.io", "v1", "customresourcedefinitions", name]) => (
                200,
                json!({
                    "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
                    "metadata": { "name": name },
                    "status": { "conditions": [{ "type": "Established", "status": "True", "reason": "InitialNamesAccepted", "message": "ok" }] }
                }),
            ),
            (
                "PATCH",
                ["apis", "jetstream.nats.io", "v1beta2", "namespaces", ns, "accounts", name],
            ) => {
                let mut stored = body;
                stored["metadata"]["generation"] = json!(1);
                self.nack_accounts
                    .insert((ns.to_string(), name.to_string()), stored.clone());
                (200, stored)
            }
            (
                "PATCH",
                ["apis", "jetstream.nats.io", "v1beta2", "namespaces", ns, "streams", name],
            ) => {
                let mut stored = body;
                stored["metadata"]["generation"] = json!(1);
                let pending =
                    matches!(&self.nack_mode, NackMode::PendingNames(set) if set.contains(*name));
                stored["status"] = if pending {
                    json!({ "conditions": [{ "type": "Ready", "status": "False", "reason": "Creating" }] })
                } else {
                    json!({ "observedGeneration": 1, "conditions": [{ "type": "Ready", "status": "True", "reason": "Created" }] })
                };
                self.nack_streams
                    .insert((ns.to_string(), name.to_string()), stored.clone());
                (200, stored)
            }
            (
                "GET",
                ["apis", "jetstream.nats.io", "v1beta2", "namespaces", ns, "consumers", name],
            ) => match self.nack_consumers.get(&(ns.to_string(), name.to_string())) {
                Some(obj) => (200, obj.clone()),
                None => (
                    404,
                    json!({ "kind": "Status", "status": "Failure", "code": 404, "reason": "NotFound" }),
                ),
            },
            (
                "PATCH",
                ["apis", "jetstream.nats.io", "v1beta2", "namespaces", ns, "consumers", name],
            ) => {
                let key = (ns.to_string(), name.to_string());
                let is_merge_prevent_delete = body.get("apiVersion").is_none()
                    && body.pointer("/spec/preventDelete").is_some();
                if is_merge_prevent_delete {
                    let Some(existing) = self.nack_consumers.get_mut(&key) else {
                        return (
                            404,
                            json!({ "kind": "Status", "status": "Failure", "code": 404, "reason": "NotFound" }),
                        );
                    };
                    let prev_gen = existing["metadata"]["generation"].as_i64().unwrap_or(1);
                    let next_gen = prev_gen + 1;
                    existing["metadata"]["generation"] = json!(next_gen);
                    existing["spec"]["preventDelete"] = body["spec"]["preventDelete"].clone();
                    return (200, existing.clone());
                }
                let mut stored = body;
                let next_gen = self
                    .nack_consumers
                    .get(&key)
                    .and_then(|e| e["metadata"]["generation"].as_i64())
                    .map_or(1, |g| g + 1);
                stored["metadata"]["generation"] = json!(next_gen);
                let pending =
                    matches!(&self.nack_mode, NackMode::PendingNames(set) if set.contains(*name));
                stored["status"] = if pending {
                    json!({ "conditions": [{ "type": "Ready", "status": "False", "reason": "Creating" }] })
                } else {
                    json!({ "observedGeneration": next_gen, "conditions": [{ "type": "Ready", "status": "True", "reason": "Created" }] })
                };
                self.nack_consumers.insert(key, stored.clone());
                (200, stored)
            }
            (
                "DELETE",
                ["apis", "jetstream.nats.io", "v1beta2", "namespaces", ns, "consumers", name],
            ) => match self
                .nack_consumers
                .remove(&(ns.to_string(), name.to_string()))
            {
                Some(_) => (
                    200,
                    json!({ "apiVersion": "v1", "kind": "Status", "status": "Success" }),
                ),
                None => (
                    404,
                    json!({ "kind": "Status", "status": "Failure", "code": 404, "reason": "NotFound" }),
                ),
            },
            ("DELETE", ["api", "v1", "namespaces", ns, "pods", name]) => {
                self.deleted_pods.push((ns.to_string(), name.to_string()));
                (
                    200,
                    json!({ "apiVersion": "v1", "kind": "Status", "status": "Success" }),
                )
            }
            ("POST", ["apis", "events.k8s.io", "v1", "namespaces", _ns, "events"]) => (201, body),
            (
                "GET",
                ["apis", "apprafter.io", "v1alpha1", "namespaces", "apprafter-system", "retainedclaims", _name],
            ) => (
                404,
                json!({
                    "kind": "Status", "apiVersion": "v1", "status": "Failure",
                    "reason": "NotFound", "code": 404, "message": "not found"
                }),
            ),
            _ => (
                500,
                json!({
                    "kind": "Status", "apiVersion": "v1", "status": "Failure",
                    "code": 500, "message": format!("unexpected {method} {path}")
                }),
            ),
        }
    }
}

fn stream_decl(name: &str, subj: &str, max_bytes: &str) -> Value {
    json!({
        "name": name,
        "subjects": [subj],
        "retention": "limits",
        "storage": "file",
        "maxBytes": max_bytes,
        "maxAge": "168h",
        "allowPurge": false
    })
}

fn consume_decl(stream: &str, durable: &str) -> Value {
    json!({ "stream": stream, "durable": durable })
}

fn make_atm_worker_claim(
    generation: i64,
    num_streams: usize,
    observed_gen: Option<i64>,
    ready: bool,
) -> Value {
    let pairs = [
        ("git-sync", "atm-worker.git.sync.>"),
        ("git-sync-dlq", "atm-worker.git.dlq.>"),
        ("feedback-dedup", "atm-worker.feedback.dedup.>"),
        ("feedback-dlq", "atm-worker.feedback.dlq.>"),
        ("rag-reindex", "atm-worker.rag.reindex.>"),
        ("rag-reembed", "atm-worker.rag.reembed.>"),
        ("rag-dlq", "atm-worker.rag.dlq.>"),
        ("release-poll", "atm-worker.release.poll.>"),
        ("project-export", "atm-worker.export.project.>"),
        ("project-export-dlq", "atm-worker.export.dlq.>"),
    ];
    let streams: Vec<Value> = pairs
        .iter()
        .take(num_streams)
        .map(|(n, subj)| stream_decl(n, subj, "16Mi"))
        .collect();
    let consume: Vec<Value> = pairs
        .iter()
        .take(num_streams)
        .map(|(n, _)| consume_decl(n, &format!("{n}-worker")))
        .collect();
    let mut status = json!({
        "provider": "jetstream-integrated",
        "connectionSecretRef": "atm-worker-jetstream-conn",
        "ready": ready,
        "conditions": [
            { "type": "Scheduled", "status": "True", "reason": "MatchFound", "lastTransitionTime": "2026-09-18T22:21:39Z" },
            {
                "type": "Ready",
                "status": if ready { "True" } else { "False" },
                "reason": if ready { "Provisioned" } else { "AwaitingStreamCreation" },
                "lastTransitionTime": "2026-09-19T00:14:05Z"
            }
        ],
        "streams": {
            "declared": [
                "atm-worker_feedback-dedup",
                "atm-worker_feedback-dlq",
                "atm-worker_git-sync",
                "atm-worker_git-sync-dlq",
                "atm-worker_rag-dlq",
                "atm-worker_rag-reembed",
                "atm-worker_rag-reindex",
                "atm-worker_release-poll"
            ],
            "dynamic": [],
            "unattributed": [],
            "observedAt": "2026-11-05T13:09:25Z"
        }
    });
    if let Some(og) = observed_gen {
        status["observedGeneration"] = json!(og);
    }
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": {
            "name": "atm-worker-jetstream",
            "namespace": "atm",
            "uid": "9939af34-8e2e-4818-b6f8-e1c593ca722b",
            "generation": generation,
            "finalizers": [PROVISIONER_FINALIZER],
            "ownerReferences": [{
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "Application",
                "name": "atm-worker",
                "uid": "cb921818-4f89-401f-a851-180725f71573",
                "controller": true
            }]
        },
        "spec": {
            "type": "jetstream",
            "selector": { "tier": "integrated" },
            "size": "small",
            "jetstream": {
                "streams": streams,
                "consume": consume
            }
        },
        "status": status
    })
}

fn nats_summaries(names: &[&str]) -> Vec<StreamSummary> {
    names
        .iter()
        .map(|n| StreamSummary {
            name: (*n).to_string(),
            subjects: vec![format!("atm-worker.{n}.>")],
            max_bytes: 16_777_216,
            bytes: 1024,
        })
        .collect()
}

fn test_context(client: Client, fake_nats: Arc<FakeNats>) -> Arc<Context> {
    let mut ctx = Context::new(client, Arc::new(Metrics::new()));
    ctx.nats = fake_nats;
    Arc::new(ctx)
}

#[tokio::test]
async fn ready_jetstream_claim_8_to_10_upgrade_converges_streams_consumers_and_acls() {
    let claim_json = make_atm_worker_claim(2, 10, None, true);
    let export_consumer_cr = crate::nats::consumer_k8s_name(
        "atm",
        "atm-worker",
        "atm-worker",
        "project-export",
        "project-export-worker",
    );
    let export_dlq_consumer_cr = crate::nats::consumer_k8s_name(
        "atm",
        "atm-worker",
        "atm-worker",
        "project-export-dlq",
        "project-export-dlq-worker",
    );
    let pending = BTreeSet::from([
        "atm-atm-worker-project-export".to_string(),
        "atm-atm-worker-project-export-dlq".to_string(),
        export_consumer_cr.clone(),
        export_dlq_consumer_cr,
    ]);
    let api = JsFakeApiserver::new(claim_json, 8, NackMode::PendingNames(pending));
    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.streams.lock().unwrap() = nats_summaries(&[
        "atm-worker_git-sync",
        "atm-worker_git-sync-dlq",
        "atm-worker_feedback-dedup",
        "atm-worker_feedback-dlq",
        "atm-worker_rag-reindex",
        "atm-worker_rag-reembed",
        "atm-worker_rag-dlq",
        "atm-worker_release-poll",
    ]);
    let ctx = test_context(api.client(), fake_nats.clone());

    // Pass 1: pre-WI-822 Ready claim with generation 2 and 10 streams -> triggers
    // reconcile, updates nats-accounts with all 10 streams/consumes, applies all
    // 10 Stream + 10 Consumer CRs, and marks claim unready while the 2 new ones sync.
    let c1 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c1, ctx.clone()).await.expect("pass 1 ok");

    {
        let st = api.state.lock().unwrap();
        assert_eq!(st.nack_streams.len(), 10);
        assert_eq!(st.nack_consumers.len(), 10);
        assert!(st
            .nack_streams
            .contains_key(&("nats-system".into(), "atm-atm-worker-project-export".into())));
        assert!(st.nack_streams.contains_key(&(
            "nats-system".into(),
            "atm-atm-worker-project-export-dlq".into()
        )));
        assert!(st
            .nack_consumers
            .contains_key(&("nats-system".into(), export_consumer_cr.clone())));
        let acct_b64 = st.secrets[&("nats-system".into(), "nats-accounts".into())]["data"]
            ["accounts.conf"]
            .as_str()
            .unwrap();
        let acct_conf = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(acct_b64)
                .unwrap(),
        )
        .unwrap();
        assert!(
            acct_conf.contains("atm-worker_project-export"),
            "ACLs must include new stream"
        );
        assert!(acct_conf.contains("atm-worker_project-export-dlq"));
    }

    let mid = api.claim("atm", "atm-worker-jetstream");
    let mid_st = mid.status.as_ref().unwrap();
    assert_eq!(mid_st.ready, Some(false));
    assert_eq!(
        mid_st.observed_generation, None,
        "must not stamp observedGeneration before NACK ready"
    );
    assert_eq!(
        mid_st.connection_secret_ref.as_deref(),
        Some("atm-worker-jetstream-conn"),
        "connectionSecretRef stays intact during update"
    );

    // Pass 2: NACK finishes creating the 2 new streams & consumers -> claim returns
    // to Ready=True, stamps observedGeneration=2, updates status.streams.declared to 10.
    api.set_nack_mode(NackMode::AllReady);
    *fake_nats.streams.lock().unwrap() = nats_summaries(&[
        "atm-worker_git-sync",
        "atm-worker_git-sync-dlq",
        "atm-worker_feedback-dedup",
        "atm-worker_feedback-dlq",
        "atm-worker_rag-reindex",
        "atm-worker_rag-reembed",
        "atm-worker_rag-dlq",
        "atm-worker_release-poll",
        "atm-worker_project-export",
        "atm-worker_project-export-dlq",
    ]);
    let c2 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c2, ctx.clone()).await.expect("pass 2 ok");

    let done = api.claim("atm", "atm-worker-jetstream");
    let done_st = done.status.as_ref().unwrap();
    assert_eq!(done_st.ready, Some(true));
    assert_eq!(done_st.observed_generation, Some(2));
    assert_eq!(done_st.streams.as_ref().unwrap().declared.len(), 10);

    // Pass 3: once observedGeneration == generation and ready == true, reconcile
    // stays on the lightweight 60s refresh path and writes zero provisioner status.
    api.clear_calls();
    let c3 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c3, ctx.clone()).await.expect("pass 3 ok");
    assert_eq!(api.status_patch_count(), 0);
}

#[test]
fn ready_jetstream_claim_spec_edit_reconciles_new_generation() {
    let raw = make_atm_worker_claim(3, 10, Some(2), true);
    let claim: ResourceClaim = serde_json::from_value(raw).unwrap();
    let st = serde_json::to_value(claim.status.as_ref().unwrap()).unwrap();
    assert!(needs_jetstream_reconcile(&claim, &st));

    let same_raw = make_atm_worker_claim(2, 10, Some(2), true);
    let same: ResourceClaim = serde_json::from_value(same_raw).unwrap();
    let same_st = serde_json::to_value(same.status.as_ref().unwrap()).unwrap();
    assert!(!needs_jetstream_reconcile(&same, &same_st));
}

#[test]
fn ready_non_jetstream_claims_never_reprovision() {
    for kind_ty in ["pg", "redis", "disk", "shared-disk"] {
        let claim: ResourceClaim = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ResourceClaim",
            "metadata": { "name": format!("c-{kind_ty}"), "namespace": "apps", "generation": 5 },
            "spec": { "type": kind_ty, "selector": { "tier": "integrated" } },
            "status": {
                "provider": format!("{kind_ty}-integrated"),
                "ready": true,
                "conditions": [{ "type": "Scheduled", "status": "True", "lastTransitionTime": "2026-09-19T00:00:00Z" }]
            }
        }))
        .unwrap();
        let st = serde_json::to_value(claim.status.as_ref().unwrap()).unwrap();
        assert!(!should_provision(&st), "{kind_ty} must not re-provision");
        assert!(
            !needs_jetstream_reconcile(&claim, &st),
            "{kind_ty} must not trigger jetstream update"
        );
    }
}

#[test]
fn nack_object_ready_checks_observed_generation_and_reports_lag() {
    let mut obj = kube::api::DynamicObject::new("s", &crate::reconcile::jetstream_stream_ar());
    obj.metadata.generation = Some(2);
    obj.data = json!({
        "status": {
            "observedGeneration": 1,
            "conditions": [{ "type": "Ready", "status": "True", "reason": "Created" }]
        }
    });
    assert!(!nack_object_ready(&obj));
    assert!(
        nack_object_detail(&obj)
            .unwrap()
            .contains("ObservedGenerationLag"),
        "{:?}",
        nack_object_detail(&obj)
    );

    obj.data["status"]["observedGeneration"] = json!(2);
    assert!(nack_object_ready(&obj));

    obj.data["status"]["conditions"][0]["status"] = json!("False");
    obj.data["status"]["conditions"][0]["reason"] = json!("Errored");
    obj.data["status"]["conditions"][0]["message"] = json!("immutable field maxBytes");
    assert!(!nack_object_ready(&obj));
    assert_eq!(
        nack_object_detail(&obj).as_deref(),
        Some("Errored: immutable field maxBytes")
    );
}

#[tokio::test]
async fn ready_jetstream_update_over_quota_holds_unready_without_advancing_observed_generation() {
    // 1 stream @ 268435456 (256Mi) small quota; try adding a 512Mi second stream.
    let mut claim_json = make_atm_worker_claim(2, 2, Some(1), true);
    claim_json["spec"]["jetstream"]["streams"][1]["maxBytes"] = json!("512Mi");
    let api = JsFakeApiserver::new(claim_json, 1, NackMode::AllReady);
    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.streams.lock().unwrap() = nats_summaries(&["atm-worker_git-sync"]);
    let ctx = test_context(api.client(), fake_nats);

    let c = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c, ctx).await.expect("over-quota returns requeue");

    let after = api.claim("atm", "atm-worker-jetstream");
    let st = after.status.as_ref().unwrap();
    assert_eq!(st.ready, Some(false));
    assert_eq!(
        st.observed_generation,
        Some(1),
        "observedGeneration stays at last good gen"
    );
    let cond = st
        .conditions
        .as_ref()
        .unwrap()
        .iter()
        .find(|c| c.type_ == "Ready")
        .unwrap();
    assert_eq!(cond.reason.as_deref(), Some("QuotaExceeded"));
    assert!(api.state.lock().unwrap().nack_streams.is_empty());
}

#[tokio::test]
async fn unchanged_pending_status_skips_redundant_patch() {
    let claim_json = make_atm_worker_claim(2, 1, Some(1), false);
    let api = JsFakeApiserver::new(claim_json, 0, NackMode::AllReady);
    let claim = api.claim("atm", "atm-worker-jetstream");
    let cond = ResourceClaimCondition {
        type_: "Ready".into(),
        status: "False".into(),
        reason: Some("AwaitingStreamCreation".into()),
        message: None,
        last_transition_time: "2026-12-18T00:00:00Z".into(),
    };
    api.clear_calls();
    patch_status_if_changed(
        &api.client(),
        &claim,
        "atm",
        "atm-worker-jetstream",
        cond,
        ClaimStatusFields {
            conn_secret_name: Some("atm-worker-jetstream-conn"),
            observed_generation: Some(1),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(api.status_patch_count(), 0);
}

#[tokio::test]
async fn no_account_jetstream_triggers_single_shot_nats_pod_restart_and_recovers() {
    let claim_json = make_atm_worker_claim(1, 1, None, false);
    let api = JsFakeApiserver::new(claim_json, 1, NackMode::AllReady);
    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.no_account_jetstream.lock().unwrap() = true;
    *fake_nats.streams.lock().unwrap() = nats_summaries(&["atm-worker_git-sync"]);
    let ctx = test_context(api.client(), fake_nats.clone());

    // Pass 1: rendered accounts fit 192Mi yet server reports NoAccountJetstream ->
    // restarts nats-0 once and reports AwaitingNatsUserReady.
    let c1 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c1, ctx.clone()).await.expect("pass 1 ok");
    assert_eq!(
        api.state.lock().unwrap().deleted_pods,
        vec![("nats-system".to_string(), "nats-0".to_string())]
    );
    let after1 = api.claim("atm", "atm-worker-jetstream");
    let cond1 = after1
        .status
        .as_ref()
        .unwrap()
        .conditions
        .as_ref()
        .unwrap()
        .iter()
        .find(|c| c.type_ == "Ready")
        .unwrap();
    assert_eq!(cond1.status, "False");
    assert_eq!(cond1.reason.as_deref(), Some("AwaitingNatsUserReady"));

    // Pass 2: same accounts.conf still returns NoAccountJetstream -> must NOT
    // restart nats-0 a second time; falls back to NatsMemoryBudgetExceeded.
    let c2 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c2, ctx.clone()).await.expect("pass 2 ok");
    assert_eq!(api.state.lock().unwrap().deleted_pods.len(), 1);
    let after2 = api.claim("atm", "atm-worker-jetstream");
    let cond2 = after2
        .status
        .as_ref()
        .unwrap()
        .conditions
        .as_ref()
        .unwrap()
        .iter()
        .find(|c| c.type_ == "Ready")
        .unwrap();
    assert_eq!(cond2.reason.as_deref(), Some("NatsMemoryBudgetExceeded"));

    // Pass 3: after nats-0 restarts with clean memory accounting -> Ready=True.
    *fake_nats.no_account_jetstream.lock().unwrap() = false;
    let c3 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c3, ctx).await.expect("pass 3 ok");
    let after3 = api.claim("atm", "atm-worker-jetstream");
    assert_eq!(after3.status.as_ref().unwrap().ready, Some(true));
}

#[tokio::test]
async fn no_account_jetstream_restart_respects_cooldown_across_distinct_configs() {
    let claim_json = make_atm_worker_claim(1, 1, None, false);
    let api = JsFakeApiserver::new(claim_json, 1, NackMode::AllReady);
    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.no_account_jetstream.lock().unwrap() = true;
    *fake_nats.streams.lock().unwrap() = nats_summaries(&["atm-worker_git-sync"]);
    let ctx = test_context(api.client(), fake_nats);

    // Config A triggers the single-shot restart.
    let c1 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c1, ctx.clone()).await.expect("config A ok");
    assert_eq!(api.state.lock().unwrap().deleted_pods.len(), 1);

    // Immediately mutate to config B (2 streams) within the cooldown window ->
    // must NOT delete nats-0 again.
    {
        let mut st = api.state.lock().unwrap();
        let next = make_atm_worker_claim(2, 2, None, false);
        st.claims
            .insert(("atm".into(), "atm-worker-jetstream".into()), next);
    }
    let c2 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c2, ctx).await.expect("config B ok");
    assert_eq!(api.state.lock().unwrap().deleted_pods.len(), 1);
    let after = api.claim("atm", "atm-worker-jetstream");
    let cond = after
        .status
        .as_ref()
        .unwrap()
        .conditions
        .as_ref()
        .unwrap()
        .iter()
        .find(|c| c.type_ == "Ready")
        .unwrap();
    assert_eq!(cond.reason.as_deref(), Some("NatsMemoryBudgetExceeded"));
}

fn make_shared_durable_claim(generation: i64, observed_gen: Option<i64>, ready: bool) -> Value {
    let streams = ["s1", "s2", "s3", "s4"];
    let mut status = json!({
        "provider": "jetstream-integrated",
        "connectionSecretRef": "atm-worker-jetstream-conn",
        "ready": ready,
        "conditions": [
            { "type": "Scheduled", "status": "True", "reason": "MatchFound", "lastTransitionTime": "2026-09-18T22:21:39Z" },
            {
                "type": "Ready",
                "status": if ready { "True" } else { "False" },
                "reason": if ready { "Provisioned" } else { "AwaitingStreamCreation" },
                "lastTransitionTime": "2026-09-19T00:14:05Z"
            }
        ]
    });
    if let Some(og) = observed_gen {
        status["observedGeneration"] = json!(og);
    }
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": {
            "name": "atm-worker-jetstream",
            "namespace": "atm",
            "uid": "9939af34-8e2e-4818-b6f8-e1c593ca722b",
            "generation": generation,
            "finalizers": [PROVISIONER_FINALIZER],
            "ownerReferences": [{
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "Application",
                "name": "atm-worker",
                "uid": "cb921818-4f89-401f-a851-180725f71573",
                "controller": true
            }]
        },
        "spec": {
            "type": "jetstream",
            "selector": { "tier": "integrated" },
            "size": "small",
            "jetstream": {
                "streams": streams.iter().map(|s| stream_decl(s, &format!("atm-worker.{s}.>"), "16Mi")).collect::<Vec<_>>(),
                "consume": streams.iter().map(|s| consume_decl(s, "dead-letter-capture")).collect::<Vec<_>>()
            }
        },
        "status": status
    })
}

#[tokio::test]
async fn same_durable_across_multiple_streams_converges_without_collision() {
    let claim_json = make_shared_durable_claim(1, None, false);
    let api = JsFakeApiserver::new(claim_json, 4, NackMode::AllReady);
    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.streams.lock().unwrap() = nats_summaries(&[
        "atm-worker_s1",
        "atm-worker_s2",
        "atm-worker_s3",
        "atm-worker_s4",
    ]);
    let ctx = test_context(api.client(), fake_nats);

    let c = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c, ctx).await.expect("reconcile ok");

    let st = api.state.lock().unwrap();
    assert_eq!(
        st.nack_consumers.len(),
        4,
        "expected 4 distinct Consumer CRs"
    );
    for (k, obj) in &st.nack_consumers {
        assert_eq!(k.0, "nats-system");
        assert_eq!(
            obj["metadata"]["generation"],
            json!(1),
            "no overwrite collision on {k:?}"
        );
    }
    let after: ResourceClaim =
        serde_json::from_value(st.claims[&("atm".into(), "atm-worker-jetstream".into())].clone())
            .unwrap();
    assert_eq!(after.status.as_ref().unwrap().ready, Some(true));
    assert_eq!(after.status.as_ref().unwrap().observed_generation, Some(1));
}

#[tokio::test]
async fn legacy_consumer_cr_retired_safely_with_prevent_delete_before_delete() {
    let claim_json = make_shared_durable_claim(2, None, true);
    let api = JsFakeApiserver::new(claim_json, 4, NackMode::AllReady);
    let legacy_key = (
        "nats-system".to_string(),
        crate::nats::legacy_consumer_k8s_name("atm", "atm-worker", "dead-letter-capture"),
    );
    api.state.lock().unwrap().nack_consumers.insert(
        legacy_key.clone(),
        json!({
            "apiVersion": "jetstream.nats.io/v1beta2",
            "kind": "Consumer",
            "metadata": {
                "name": legacy_key.1,
                "namespace": "nats-system",
                "generation": 1586,
                "labels": { "apprafter.io/managed-by": "apprafter" }
            },
            "spec": {
                "durableName": "atm-worker_dead-letter-capture",
                "streamName": "atm-worker_s4",
                "account": "ns-atm"
            },
            "status": {
                "observedGeneration": 1586,
                "conditions": [{ "type": "Ready", "status": "True", "reason": "Created" }]
            }
        }),
    );
    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.streams.lock().unwrap() = nats_summaries(&[
        "atm-worker_s1",
        "atm-worker_s2",
        "atm-worker_s3",
        "atm-worker_s4",
    ]);
    let ctx = test_context(api.client(), fake_nats);

    // Pass 1: creates 4 stream-scoped CRs, sets preventDelete=true on legacy CR
    // (generation 1586 -> 1587), does NOT delete legacy CR yet, keeps claim
    // Ready without advancing observedGeneration, and requeues 10s.
    let c1 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    let action1 = reconcile(c1, ctx.clone()).await.expect("pass 1 ok");
    assert_eq!(
        action1,
        kube::runtime::controller::Action::requeue(std::time::Duration::from_secs(10))
    );
    {
        let st = api.state.lock().unwrap();
        assert_eq!(
            st.nack_consumers.len(),
            5,
            "4 new + 1 legacy CR still present"
        );
        let legacy = &st.nack_consumers[&legacy_key];
        assert_eq!(legacy["spec"]["preventDelete"], json!(true));
        assert_eq!(legacy["metadata"]["generation"], json!(1587));
        assert_eq!(legacy["status"]["observedGeneration"], json!(1586));
        let claim: ResourceClaim = serde_json::from_value(
            st.claims[&("atm".into(), "atm-worker-jetstream".into())].clone(),
        )
        .unwrap();
        assert_eq!(claim.status.as_ref().unwrap().ready, Some(true));
        assert_eq!(claim.status.as_ref().unwrap().observed_generation, None);
    }

    // Pass 1b: while NACK has not observed generation 1587, legacy CR MUST NOT be deleted.
    let c1b = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    let action1b = reconcile(c1b, ctx.clone()).await.expect("pass 1b ok");
    assert_eq!(
        action1b,
        kube::runtime::controller::Action::requeue(std::time::Duration::from_secs(10))
    );
    assert!(
        api.state
            .lock()
            .unwrap()
            .nack_consumers
            .contains_key(&legacy_key),
        "legacy CR deleted while nack observedGeneration lagged"
    );

    // Pass 2: once NACK observes generation 1587, legacy CR is safely deleted
    // and claim stamps observedGeneration == generation (2).
    api.state
        .lock()
        .unwrap()
        .nack_consumers
        .get_mut(&legacy_key)
        .unwrap()["status"]["observedGeneration"] = json!(1587);
    let c2 = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c2, ctx).await.expect("pass 2 ok");
    {
        let st = api.state.lock().unwrap();
        assert!(
            !st.nack_consumers.contains_key(&legacy_key),
            "legacy CR should be deleted after preventDelete=true observed"
        );
        assert_eq!(st.nack_consumers.len(), 4);
        let claim: ResourceClaim = serde_json::from_value(
            st.claims[&("atm".into(), "atm-worker-jetstream".into())].clone(),
        )
        .unwrap();
        assert_eq!(claim.status.as_ref().unwrap().ready, Some(true));
        assert_eq!(claim.status.as_ref().unwrap().observed_generation, Some(2));
    }
}

#[tokio::test]
async fn unmanaged_legacy_consumer_cr_is_left_alone() {
    let claim_json = make_shared_durable_claim(1, None, false);
    let api = JsFakeApiserver::new(claim_json, 4, NackMode::AllReady);
    let legacy_key = (
        "nats-system".to_string(),
        crate::nats::legacy_consumer_k8s_name("atm", "atm-worker", "dead-letter-capture"),
    );
    api.state.lock().unwrap().nack_consumers.insert(
        legacy_key.clone(),
        json!({
            "apiVersion": "jetstream.nats.io/v1beta2",
            "kind": "Consumer",
            "metadata": {
                "name": legacy_key.1,
                "namespace": "nats-system",
                "generation": 1
            },
            "spec": {
                "durableName": "atm-worker_dead-letter-capture",
                "streamName": "atm-worker_s4",
                "account": "ns-atm"
            }
        }),
    );
    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.streams.lock().unwrap() = nats_summaries(&[
        "atm-worker_s1",
        "atm-worker_s2",
        "atm-worker_s3",
        "atm-worker_s4",
    ]);
    let ctx = test_context(api.client(), fake_nats);

    let c = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c, ctx).await.expect("reconcile ok");

    let st = api.state.lock().unwrap();
    let untouched = st
        .nack_consumers
        .get(&legacy_key)
        .expect("unmanaged legacy CR must not be deleted");
    assert!(untouched["spec"].get("preventDelete").is_none());
    assert_eq!(st.nack_consumers.len(), 5);
    let claim: ResourceClaim =
        serde_json::from_value(st.claims[&("atm".into(), "atm-worker-jetstream".into())].clone())
            .unwrap();
    assert_eq!(claim.status.as_ref().unwrap().ready, Some(true));
    assert_eq!(claim.status.as_ref().unwrap().observed_generation, Some(1));
}

#[tokio::test]
async fn jetstream_spec_update_preserves_rotated_user_in_secret_and_verify() {
    use base64::Engine as _;

    let claim_json = make_atm_worker_claim(2, 2, Some(1), true);
    let api = JsFakeApiserver::new(claim_json, 2, NackMode::AllReady);
    let rotated_user = "atm_atm_worker_a";
    let rotated_pass = "rotated-secret-pass";
    let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
    api.state.lock().unwrap().secrets.insert(
        ("atm".into(), "atm-worker-jetstream-conn".into()),
        json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": { "name": "atm-worker-jetstream-conn", "namespace": "atm" },
            "data": {
                "user": enc(rotated_user),
                "pass": enc(rotated_pass),
                "url": enc(&format!("nats://{rotated_user}:{rotated_pass}@nats.nats-system.svc:4222")),
            }
        }),
    );

    let fake_nats = Arc::new(FakeNats::default());
    *fake_nats.streams.lock().unwrap() =
        nats_summaries(&["atm-worker_git-sync", "atm-worker_second"]);
    let ctx = test_context(api.client(), fake_nats.clone());

    let c = Arc::new(api.claim("atm", "atm-worker-jetstream"));
    reconcile(c, ctx).await.expect("reconcile ok");

    let verify_calls = fake_nats.verify_calls.lock().unwrap();
    assert!(
        verify_calls.iter().any(|(_, u, _, _)| u == rotated_user),
        "verify_user must use rotated user {rotated_user}, got {verify_calls:?}"
    );
    let st = api.state.lock().unwrap();
    let conn = serde_json::from_value::<kube::api::DynamicObject>(
        st.secrets[&("atm".into(), "atm-worker-jetstream-conn".into())].clone(),
    )
    .unwrap();
    assert_eq!(
        crate::reconcile::decoded_secret_key(&conn, "user")
            .unwrap()
            .as_deref(),
        Some(rotated_user)
    );
}
