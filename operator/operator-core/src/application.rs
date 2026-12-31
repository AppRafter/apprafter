// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! kube-rs CRD types for v1alpha1 `Application`.
//!
//! Mirrors the OpenAPI v3 CRD shipped by the `apprafter-operator`
//! Helm chart (`templates/crd-application.yaml`) and
//! `schemas/v1alpha1/application.cue`. The `kube::CustomResource`
//! derive macro generates the wrapper struct `Application` with the
//! standard apiVersion / kind / metadata / spec / status layout —
//! possible because v0.1.25 wrapped the field tree under `spec`.

use std::collections::BTreeMap;

use kube::CustomResource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(CustomResource, Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[kube(
    group = "apprafter.io",
    version = "v1alpha1",
    kind = "Application",
    namespaced,
    status = "ApplicationStatus"
)]
pub struct ApplicationSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<ApplicationBaseSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environments: Option<BTreeMap<String, ApplicationEnvOverride>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ApplicationBaseSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expose: Option<ApplicationExpose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, EnvValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<Needs>,
    /// Image resolution policy (ADR 0040). Absent => default `digest`
    /// (the controller resolves the tag to a registry digest each
    /// reconcile). Mirrors `#ImagePolicy` in application.cue + the CRD.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "imagePolicy"
    )]
    pub image_policy: Option<ImagePolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<AppResources>,
    /// Liveness / readiness / startup probes (2.28 / ADR 0065). Absent still
    /// yields a default TCP readiness probe when `expose` is set — see
    /// `operator-rendering::probes::resolve_probes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probes: Option<Probes>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ApplicationExpose {
    pub port: i32,
    /// Visibility (ADR 0048 / 1.83b). `public` → emit an HTTPRoute on the
    /// platform Gateway; `internal` (default) → ClusterIP only; `vpn` →
    /// reserved (the webhook rejects it until AccessGrant/ExternalSurface).
    /// Enforced as an enum by the CRD; a plain `String` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// One or several public hostnames (1.83b). `OneOrMany` (the 2.6b `needs`
    /// union): a bare string OR a list of strings. Consumed only when
    /// `network == "public"`; the renderer normalizes it to a `Vec<String>`
    /// for the HTTPRoute `hostnames`. The CRD field is
    /// `x-kubernetes-preserve-unknown-fields` (CUE can't express scalar|array
    /// structurally); the webhook validates each entry is a DNS-1123 subdomain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<OneOrMany<String>>,
    /// Terminate TLS (1.83b). Minimal `bool` form; the full `#TlsOptions`
    /// lands with 4.1b. Absent → default `true` (the public HTTPS route, TLS
    /// on the 1.83a per-listener static cert). `false` + `network: public` is
    /// rejected by the webhook for now (no HTTP-only public route in this
    /// slice — the route attaches to `:443` only). Enforced as a `bool` by the
    /// CRD; an `Option<bool>` here (`None` == default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<bool>,
}

/// The per-environment PARTIAL `expose` override (2.16c). Mirrors
/// `ApplicationExpose` but every field — INCLUDING `port` — is optional,
/// so an env carries only the diff. `merge_expose` folds it onto the
/// base `ApplicationExpose`; a base-absent env override with no port
/// fails `try_into_expose` (surfaced as `InvalidEffectiveSpec`).
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ExposeOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<OneOrMany<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<bool>,
}

/// The per-environment PARTIAL override for `Application.spec.environments[*]`
/// (2.16c). All-optional mirror of `ApplicationBaseSpec` with `expose` as
/// the all-optional `ExposeOverride`. `needs`/`imagePolicy` reuse the base
/// types (`needs` deep-merges per entry via [`merge_needs`] — 2.16i;
/// `imagePolicy` is one field).
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ApplicationEnvOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expose: Option<ExposeOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, EnvValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<Needs>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "imagePolicy"
    )]
    pub image_policy: Option<ImagePolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<AppResources>,
    /// 2.28: the per-environment probe override. `Probes` is reused from the
    /// base scope — every field is optional, so it is already partial — and
    /// `merge_probes` folds it on per probe AND per field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probes: Option<Probes>,
}

/// Container resource requests/limits (2.16d). NOT k8s_openapi::ResourceRequirements
/// (its `claims` field + a `ResourceClaim` name-collision with operator-core's own
/// ResourceClaim). Maps of resource-name -> quantity-string; deep-merges MAP-of-map
/// at render (requests/limits each merge key-by-key — an env setting limits.memory
/// keeps base limits.cpu). Mirrors #Resources in application.cue.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct AppResources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<BTreeMap<String, String>>,
}

/// The three Kubernetes probes (2.28 / ADR 0065 §1). Mirrors `#Probes` in
/// `schemas/v1alpha1/application.cue`.
///
/// Reused verbatim as the per-environment partial override — every field is
/// already optional, so it is its own override type, the same reason
/// `AppResources` and `ImagePolicy` are reused rather than mirrored.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct Probes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liveness: Option<Probe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readiness: Option<Probe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<Probe>,
}

/// One probe. `path` present => HTTP GET; absent => TCP connect — the form
/// is discriminated by the field, not by a nested action object (ADR 0065
/// §1.1). Mirrors `#Probe` in `schemas/v1alpha1/application.cue`.
///
/// Every field is `Option` and `None` means "apply the renderer's default"
/// — NOT zero, and NOT the CUE marker's value. The defaults live in
/// `operator-rendering::probes`; nothing stamps them into the stored object,
/// because crdgen strips CUE defaults out of the CRD by standing rule
/// (R4-M2), so this type is the exact shape of what the user wrote.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct Probe {
    /// Render this probe. `false` keeps the declaration in git while taking
    /// the probe off the pod, which is why it is a field and not an
    /// omission; declaring it beside a full probe body is not a
    /// contradiction and the webhook accepts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Absent => this scope's effective `expose.port`. A probe with neither
    /// is rejected by the webhook, naming which probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<i32>,
    /// `http` (default) or `https`; HTTP form only. Lowercase on the wire,
    /// uppercased by the renderer because Kubernetes wants `HTTP`/`HTTPS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "initialDelaySeconds"
    )]
    pub initial_delay_seconds: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "periodSeconds"
    )]
    pub period_seconds: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "timeoutSeconds"
    )]
    pub timeout_seconds: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "failureThreshold"
    )]
    pub failure_threshold: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "successThreshold"
    )]
    pub success_threshold: Option<i32>,
}

/// One declared platform-service dependency under
/// `Application.spec.*.needs`, keyed by service type. The 2.4d
/// controller turns each entry into a `ResourceClaim`; the 2.3
/// scheduler routes it via `selector`. Mirrors `#ServiceNeed` in
/// `schemas/v1alpha1/application.cue` and the `needs` block of the
/// OpenAPI v3 CRD.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ServiceNeed {
    /// `(type, name)` claim identity (2.6b). Omit for the unnamed
    /// default claim (`<app>-<type>`); a named entry produces
    /// `<app>-<type>-<name>` and a `<VAR>_<NAME>` env suffix. At most
    /// one unnamed entry per type; names unique within a type
    /// (enforced by the webhook). Mirrors `#ServiceNeed.name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Label selector matched against `ServiceProvider.metadata.labels`.
    /// Optional — the controller injects `{tier: integrated}` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<BTreeMap<String, String>>,
    /// Requested size class (`nano|small|medium|large|xlarge`).
    /// Optional — tier defaults fill it. Enforced as an enum by the
    /// CRD; a plain `String` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// Persist the provisioned resource across Application deletion
    /// (default false). For redis: routes the claim to a *persistent*
    /// pool instance (snapshot→PVC) instead of an ephemeral one (ADR 0042).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent: Option<bool>,
    /// 2.29 (ADR 0066 §2): bind an existing `SharedDatabase` in this
    /// application's own namespace instead of provisioning a new resource.
    /// Mutually exclusive with `size`, `persistent` and `selector`
    /// (webhook-enforced) — the SharedDatabase already made those decisions.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub ref_: Option<String>,
    /// `rw` (default) or `ro` — this application's own privilege level on the
    /// shared database. Rejected without `ref`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    /// pg only: extensions for the OWNED database this need provisions.
    /// Rejected together with `ref`, because a shared database's extensions
    /// belong to the `SharedDatabase` and not to one of its consumers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Vec<crate::shareddatabase::PgExtension>>,
    /// Per-claim credential rotation opt-out or interval override (2.16a / WI-223).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<CredentialRotationPolicy>,
}

/// Per-claim credential rotation policy override (2.16a / WI-223).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct CredentialRotationPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<String>,
}

/// A `needs.<type>` value that is either a single (scalar) entry or an
/// array of named entries (2.6b). `#[serde(untagged)]` accepts both
/// JSON shapes natively — the scalar form is the unnamed default claim
/// (zero migration), the array form carries `(type, name)` identities.
/// In the hand-rolled CRD this is an OpenAPI `oneOf: [{object},
/// {array}]`; the `JsonSchema` derive (anyOf) is not the CRD source of
/// truth — the chart is.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(untagged)]
pub enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

impl<T: Clone> OneOrMany<T> {
    /// Normalize to a `Vec`: a scalar becomes a one-element vec, an
    /// array passes through. Consumes self.
    pub fn into_vec(self) -> Vec<T> {
        match self {
            Self::One(t) => vec![t],
            Self::Many(v) => v,
        }
    }

    /// Borrowing variant of [`into_vec`](Self::into_vec) — clones the
    /// entries so the original is untouched.
    pub fn as_slice_vec(&self) -> Vec<T> {
        self.clone().into_vec()
    }
}

/// One persistent-disk dependency under `Application.spec.*.needs.disk`
/// (2.6b/2.6c). Two discriminated shapes share this struct (the CUE
/// disjunction + webhook enforce which fields co-exist at admission):
///
/// **Owned shape** (`reference.is_none()`): the provisioner
/// (`Backend::Disk`) creates a standalone, **unowned** RWO PVC; the
/// renderer mounts the ready claim at `mountPath` into the
/// `replicas: 1` Deployment (`strategy: Recreate`). `size` is required
/// on this path; `mountPath`/`readOnly` stay render-side — only `size`
/// (and the tier `selector`) reach the ResourceClaim.
///
/// **Referenced shape** (`reference.is_some()`): binds an existing
/// `SharedVolume` by name (`ref` wire key). `size` is absent; the
/// actual reference-claim generation is T9/T10.
///
/// Mirrors `#DiskClaim` in `application.cue` and the `disk` block of
/// the OpenAPI v3 CRD.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiskClaim {
    /// `(disk, name)` identity. Omit → derived from the last segment of
    /// `mountPath` (`/var/lib/uploads` → `uploads`); explicit wins. A
    /// DNS-1123 label (it becomes part of the PVC name); validated by
    /// the webhook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Requested capacity (`"10Gi"`) — required for the owned shape;
    /// absent on the referenced shape (discriminated by `reference`).
    /// A Kubernetes quantity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// Name of an existing `SharedVolume` to bind (wire key `ref`).
    /// Present on the referenced shape; absent on the owned shape.
    /// `ref` is a Rust keyword, so the field is named `reference` here.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "ref")]
    pub reference: Option<String>,
    /// Container mount point (`"/data"`) — required on both shapes.
    /// `rename_all = "camelCase"` already yields the `mountPath` wire
    /// key.
    pub mount_path: String,
    /// Storage class abstraction — `"local"` only at launch (the matched
    /// `disk-local` provider maps it to a concrete `storageClass`).
    /// Absent → platform default `local`. Enforced as an enum by the
    /// CRD; a plain `String` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Mount the volume read-only (default false). `rename_all =
    /// "camelCase"` already yields the `readOnly` wire key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

impl DiskClaim {
    /// Returns `true` when this entry references an existing
    /// `SharedVolume` (`ref` shape); `false` for the owned shape.
    /// Used to gate reference-claim generation in T9/T10.
    pub fn is_reference(&self) -> bool {
        self.reference.is_some()
    }
}

/// `needs.jetstream` (2.5 / ADR 0061). Mirrors `#JetStreamNeed` in
/// `schemas/v1alpha1/application.cue`. `name` and `persistent` are
/// present so the admission webhook can reject them by name — a
/// structural schema prunes unknown fields before a validating webhook
/// runs, so omitting them would drop `persistent: true` silently.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JetStreamNeed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<BTreeMap<String, String>>,
    /// `nano|small|medium|large|xlarge`. A plain `String` here, an enum in
    /// the CRD — matching `ServiceNeed.size`, the existing convention in
    /// this file. There is no `Size` Rust type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(default)]
    pub dynamic_streams: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<JetStreamStream>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consume: Vec<JetStreamConsume>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<CredentialRotationPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JetStreamStream {
    pub name: String,
    pub subjects: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<String>,
    pub max_bytes: String,
    #[serde(default)]
    pub allow_purge: bool,

    // 2.28 tuning (ADR 0065 §2.1). Each maps 1:1 onto the NACK
    // `Stream.spec` field of the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_msgs: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_msgs_per_subject: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_msg_size: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_consumers: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard: Option<String>,
    /// Requires `discard: "new"` AND `max_msgs_per_subject > 0` — a server
    /// rule (10052) measured on 2.14.3 and re-stated by the webhook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_per_subject: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_direct: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_rollup: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer_limits: Option<JetStreamConsumerLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    // Declared in order to be REJECTED (ADR 0065 §2.3) — a structural
    // schema prunes an unknown field before the webhook runs, so omitting
    // these would make `mirror:` vanish silently and appear to work.
    // Opaque MAPS, not bare `serde_json::Value`: the shapes are NACK's and
    // we only ever need to know whether the user wrote one — but a bare
    // `Value` renders in schemars as the any-schema `true`, which the
    // Rust↔CUE gate reads as `unknown` against the CUE's `object`. A map
    // keeps the kind honest on both sides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<BTreeMap<String, serde_json::Value>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub republish: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject_transform: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<i64>,
}

/// Per-stream defaults NACK applies to consumers created on it (2.28).
/// Mirrors `#JetStreamConsumerLimits`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JetStreamConsumerLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inactive_threshold: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ack_pending: Option<i64>,
}

/// Where a message goes when a consumer exhausts `maxDeliver` (2.28 /
/// ADR 0065 §2.4). Materialises an ORDINARY declared stream owned by the
/// application, collecting one exact advisory subject — see
/// `#JetStreamDeadLetter` in `application.cue` for the full argument.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JetStreamDeadLetter {
    pub stream: String,
    pub max_bytes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JetStreamConsume {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub stream: String,
    pub durable: String,

    // 2.28 tuning (ADR 0065 §2.2). Durations are Go duration strings, as
    // NACK expects — unlike `Probe`, whose timings are integer seconds
    // because that is what a Kubernetes probe is specified in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack_wait: Option<String>,
    /// `max_deliver > backoff.len()`, STRICTLY (server error 10116).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_deliver: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ack_pending: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_subjects: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opt_start_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opt_start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_waiting: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_request_batch: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_request_expires: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_request_max_bytes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inactive_threshold: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_bps: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_storage: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_freq: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Rejected without `max_deliver > 0`: with no ceiling the advisory
    /// never fires and the DLQ is permanently empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_letter: Option<JetStreamDeadLetter>,

    // Declared in order to be REJECTED (ADR 0065 §2.3) — the push surface.
    // Push delivery is performed by the SERVER, outside the application's
    // publish permissions: a write channel into a neighbour's prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver_subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_control: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat_interval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<i64>,
}

impl JetStreamNeed {
    /// The single unnamed claim this need generates. jetstream takes no
    /// `name` (ADR 0061 §6), so there is exactly one. This is also where
    /// the raw `self.name`/`self.persistent` are DISCARDED — they exist
    /// on `JetStreamNeed` only so the admission webhook can reject them
    /// (`validate_jetstream_need` in `admission-webhook/src/validator.rs`
    /// does exactly that — a manifest setting either never reaches this
    /// far in production), never as claim identity.
    pub fn as_service_need(&self) -> ServiceNeed {
        ServiceNeed {
            name: None,
            selector: self.selector.clone(),
            size: self.size.clone(),
            persistent: None,
            // 2.29: `#JetStreamNeed` has no `ref`/`access`/`extensions` and
            // never will — a shared JetStream account is ADR 0066's explicit
            // out-of-scope, and extensions are a PostgreSQL concept. Written
            // out rather than `..Default::default()` so that adding a field
            // to `ServiceNeed` makes this conversion fail to compile and a
            // human decides, which is the whole reason this struct literal is
            // exhaustive.
            ref_: None,
            access: None,
            extensions: None,
            rotation: self.rotation.clone(),
        }
    }
}

/// `Application.spec.*.needs` — an explicit closed struct (2.6b) so
/// `disk` and `jetstream` can each carry their own value type while
/// most service keys accept a scalar **or** an array of named entries.
/// `jetstream` (2.5 / ADR 0061 §6) is the one exception among the
/// "service" keys: `JetStreamNeed`, scalar-only, no `(type, name)`
/// identity. Replaces the former `BTreeMap<String, ServiceNeed>`
/// pattern-map. Mirrors the `needs` block in `application.cue` and the
/// OpenAPI v3 CRD. Unknown keys are rejected at the CUE/CRD layer.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Needs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pg: Option<OneOrMany<ServiceNeed>>,
    /// Scalar only — no array (ADR 0061 §6). Its own value type
    /// (`JetStreamNeed`), not `OneOrMany<ServiceNeed>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jetstream: Option<JetStreamNeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clickhouse: Option<OneOrMany<ServiceNeed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redis: Option<OneOrMany<ServiceNeed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3: Option<OneOrMany<ServiceNeed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<OneOrMany<ServiceNeed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<OneOrMany<DiskClaim>>,
}

/// 2.12 (ADR 0046): an env value is a literal string OR a single-key
/// reference. The `#[serde(untagged)]` attribute makes the literal variant
/// deserialise from a plain JSON string, and the `Ref` variant from a
/// `{"claim":…}` or `{"secret":…}` object. Mirrors `#EnvValue` in
/// `schemas/v1alpha1/application.cue`.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum EnvValue {
    Literal(String),
    Ref(EnvRef),
}

/// Single-key discriminated reference inside an `EnvValue::Ref`.
/// `claim` resolves to a provisioned connection-Secret field;
/// `secret` resolves to an external Secret in the app namespace.
/// Mirrors `#EnvRef` in `schemas/v1alpha1/application.cue`.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum EnvRef {
    /// `"<type>.<field>"` or `"<type>.<name>.<field>"` — claim-backed
    /// connection-Secret field (pg / redis / jetstream field vocabulary,
    /// ADR 0046 / ADR 0061 §6).
    Claim(String),
    /// `"<name>/<key>"` — external Secret in the app namespace.
    Secret(String),
}

/// A single flattened `needs` entry produced by [`Needs::entries`]. A
/// service entry carries `service` (a `ServiceNeed`); a disk entry
/// carries `disk` (a `DiskClaim`). `name` is the `(type, name)`
/// identity — `None` for the unnamed default of a type. Exactly one of
/// `service` / `disk` is `Some`.
#[derive(Clone, Debug, PartialEq)]
pub struct NeedEntry {
    /// `(type, name)` identity; `None` = the unnamed default for the type.
    pub name: Option<String>,
    /// Set for the six service types (pg/jetstream/clickhouse/redis/s3/
    /// notifications); `None` for a disk entry.
    pub service: Option<ServiceNeed>,
    /// Set for a `disk` entry; `None` for a service entry.
    pub disk: Option<DiskClaim>,
}

impl Needs {
    /// True when no `needs` entry is declared (every key absent / every
    /// array empty). Equivalent to `self.entries().is_empty()` — used by
    /// the Application controller's claim-gen gate.
    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    /// Flatten every declared `needs` entry into `(type, NeedEntry)`
    /// pairs in a deterministic order: keys in the fixed order
    /// `pg, jetstream, clickhouse, redis, s3, notifications, disk`, and
    /// array entries by their declared index within a type. The result
    /// is byte-stable so downstream consumers (claim-gen, renderer, GC)
    /// emit byte-stable objects under server-side apply.
    pub fn entries(&self) -> Vec<(String, NeedEntry)> {
        let mut out: Vec<(String, NeedEntry)> = Vec::new();
        // One list of `ServiceNeed`s per service key, in the fixed
        // declaration order. jetstream is the one special case: its own
        // type (`JetStreamNeed`, not `OneOrMany<ServiceNeed>`) and
        // scalar-only, so it always projects to exactly one unnamed
        // `ServiceNeed` (via `as_service_need()`, ADR 0061 §6) instead of
        // `OneOrMany::as_slice_vec`'s 0-or-N.
        let service_keys: [(&str, Option<Vec<ServiceNeed>>); 6] = [
            ("pg", self.pg.as_ref().map(OneOrMany::as_slice_vec)),
            (
                "jetstream",
                self.jetstream.as_ref().map(|j| vec![j.as_service_need()]),
            ),
            (
                "clickhouse",
                self.clickhouse.as_ref().map(OneOrMany::as_slice_vec),
            ),
            ("redis", self.redis.as_ref().map(OneOrMany::as_slice_vec)),
            ("s3", self.s3.as_ref().map(OneOrMany::as_slice_vec)),
            (
                "notifications",
                self.notifications.as_ref().map(OneOrMany::as_slice_vec),
            ),
        ];
        for (ty, slot) in service_keys {
            if let Some(needs_vec) = slot {
                for need in needs_vec {
                    out.push((
                        ty.to_string(),
                        NeedEntry {
                            name: need.name.clone(),
                            service: Some(need),
                            disk: None,
                        },
                    ));
                }
            }
        }
        if let Some(disks) = &self.disk {
            for disk in disks.as_slice_vec() {
                out.push((
                    "disk".to_string(),
                    NeedEntry {
                        name: disk.name.clone(),
                        service: None,
                        disk: Some(disk),
                    },
                ));
            }
        }
        out
    }
}

/// Derive a disk entry's DNS-1123 identity name (2.6b / ADR 0043): the explicit
/// `name` when set, else the last non-empty path segment of `mountPath` folded
/// to a DNS-1123 label (`/var/lib/uploads` -> `uploads`). Used both as the
/// `disk-<name>` volume name / `<app>-disk-<name>` claim suffix and as the
/// deep-merge identity key in [`merge_needs`] (2.16i).
pub fn disk_identity_name(disk: &DiskClaim) -> String {
    let raw = match disk.name.as_deref().filter(|n| !n.is_empty()) {
        Some(explicit) => explicit.to_string(),
        None => disk
            .mount_path
            .rsplit('/')
            .find(|seg| !seg.is_empty())
            .unwrap_or("disk")
            .to_string(),
    };
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        out.push(if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '-'
        });
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "disk".to_string()
    } else {
        trimmed
    }
}

fn normalized_name(name: Option<&str>) -> Option<&str> {
    name.filter(|s| !s.is_empty())
}

fn merge_selector(
    base: Option<&BTreeMap<String, String>>,
    over: Option<&BTreeMap<String, String>>,
) -> Option<BTreeMap<String, String>> {
    match (base, over) {
        (None, None) => None,
        (Some(b), None) => Some(b.clone()),
        (None, Some(o)) => Some(o.clone()),
        (Some(b), Some(o)) => {
            let mut merged = b.clone();
            for (k, v) in o {
                merged.insert(k.clone(), v.clone());
            }
            Some(merged)
        }
    }
}

fn merge_service_need(base: &ServiceNeed, over: &ServiceNeed) -> ServiceNeed {
    let ServiceNeed {
        name: b_name,
        selector: b_selector,
        size: b_size,
        persistent: b_persistent,
        ref_: b_ref,
        access: b_access,
        extensions: b_extensions,
        rotation: b_rotation,
    } = base;
    let ServiceNeed {
        name: o_name,
        selector: o_selector,
        size: o_size,
        persistent: o_persistent,
        ref_: o_ref,
        access: o_access,
        extensions: o_extensions,
        rotation: o_rotation,
    } = over;
    ServiceNeed {
        name: normalized_name(o_name.as_deref())
            .map(str::to_string)
            .or_else(|| b_name.clone()),
        selector: merge_selector(b_selector.as_ref(), o_selector.as_ref()),
        size: o_size.clone().or_else(|| b_size.clone()),
        persistent: o_persistent.or(*b_persistent),
        ref_: o_ref.clone().or_else(|| b_ref.clone()),
        access: o_access.clone().or_else(|| b_access.clone()),
        extensions: o_extensions.clone().or_else(|| b_extensions.clone()),
        rotation: match (b_rotation, o_rotation) {
            (None, None) => None,
            (Some(b), None) => Some(b.clone()),
            (None, Some(o)) => Some(o.clone()),
            (Some(b), Some(o)) => Some(CredentialRotationPolicy {
                enabled: o.enabled.or(b.enabled),
                interval: o.interval.clone().or_else(|| b.interval.clone()),
            }),
        },
    }
}

fn merge_one_or_many_service(
    base: Option<&OneOrMany<ServiceNeed>>,
    over: Option<&OneOrMany<ServiceNeed>>,
) -> Option<OneOrMany<ServiceNeed>> {
    match (base, over) {
        (None, None) => None,
        (Some(b), None) => Some(b.clone()),
        (None, Some(o)) => Some(o.clone()),
        (Some(OneOrMany::One(b)), Some(OneOrMany::One(o))) => {
            Some(OneOrMany::One(merge_service_need(b, o)))
        }
        (Some(b), Some(o)) => {
            let mut out = b.as_slice_vec();
            for entry in o.as_slice_vec() {
                let target = normalized_name(entry.name.as_deref()).map(str::to_string);
                if let Some(pos) = out.iter().position(|existing| {
                    normalized_name(existing.name.as_deref()) == target.as_deref()
                }) {
                    let merged = merge_service_need(&out[pos], &entry);
                    out[pos] = merged;
                } else {
                    out.push(entry);
                }
            }
            Some(OneOrMany::Many(out))
        }
    }
}

fn merge_disk_claim(base: &DiskClaim, over: &DiskClaim) -> DiskClaim {
    let DiskClaim {
        name: b_name,
        size: b_size,
        reference: b_ref,
        mount_path: b_mount_path,
        class: b_class,
        read_only: b_read_only,
    } = base;
    let DiskClaim {
        name: o_name,
        size: o_size,
        reference: o_ref,
        mount_path: o_mount_path,
        class: o_class,
        read_only: o_read_only,
    } = over;
    DiskClaim {
        name: normalized_name(o_name.as_deref())
            .map(str::to_string)
            .or_else(|| b_name.clone()),
        size: o_size.clone().or_else(|| b_size.clone()),
        reference: o_ref.clone().or_else(|| b_ref.clone()),
        mount_path: if o_mount_path.is_empty() {
            b_mount_path.clone()
        } else {
            o_mount_path.clone()
        },
        class: o_class.clone().or_else(|| b_class.clone()),
        read_only: o_read_only.or(*b_read_only),
    }
}

fn merge_one_or_many_disk(
    base: Option<&OneOrMany<DiskClaim>>,
    over: Option<&OneOrMany<DiskClaim>>,
) -> Option<OneOrMany<DiskClaim>> {
    match (base, over) {
        (None, None) => None,
        (Some(b), None) => Some(b.clone()),
        (None, Some(o)) => Some(o.clone()),
        (Some(OneOrMany::One(b)), Some(OneOrMany::One(o))) => {
            if disk_identity_name(b) == disk_identity_name(o) {
                Some(OneOrMany::One(merge_disk_claim(b, o)))
            } else {
                Some(OneOrMany::Many(vec![b.clone(), o.clone()]))
            }
        }
        (Some(b), Some(o)) => {
            let mut out = b.as_slice_vec();
            for entry in o.as_slice_vec() {
                let target = disk_identity_name(&entry);
                if let Some(pos) = out
                    .iter()
                    .position(|existing| disk_identity_name(existing) == target)
                {
                    let merged = merge_disk_claim(&out[pos], &entry);
                    out[pos] = merged;
                } else {
                    out.push(entry);
                }
            }
            Some(OneOrMany::Many(out))
        }
    }
}

fn merge_jetstream_need(
    base: Option<&JetStreamNeed>,
    over: Option<&JetStreamNeed>,
) -> Option<JetStreamNeed> {
    match (base, over) {
        (None, None) => None,
        (Some(b), None) => Some(b.clone()),
        (None, Some(o)) => Some(o.clone()),
        (Some(b), Some(o)) => {
            let JetStreamNeed {
                selector: b_selector,
                size: b_size,
                dynamic_streams: b_dyn,
                streams: b_streams,
                consume: b_consume,
                name: b_name,
                persistent: b_persistent,
                rotation: b_rotation,
            } = b;
            let JetStreamNeed {
                selector: o_selector,
                size: o_size,
                dynamic_streams: o_dyn,
                streams: o_streams,
                consume: o_consume,
                name: o_name,
                persistent: o_persistent,
                rotation: o_rotation,
            } = o;

            let streams = if o_streams.is_empty() {
                b_streams.clone()
            } else {
                let mut merged = b_streams.clone();
                for entry in o_streams {
                    if let Some(pos) = merged.iter().position(|s| s.name == entry.name) {
                        merged[pos] = entry.clone();
                    } else {
                        merged.push(entry.clone());
                    }
                }
                merged
            };

            let consume = if o_consume.is_empty() {
                b_consume.clone()
            } else {
                let mut merged = b_consume.clone();
                for entry in o_consume {
                    let key = (
                        entry.from.as_deref(),
                        entry.stream.as_str(),
                        entry.durable.as_str(),
                    );
                    if let Some(pos) = merged.iter().position(|c| {
                        (c.from.as_deref(), c.stream.as_str(), c.durable.as_str()) == key
                    }) {
                        merged[pos] = entry.clone();
                    } else {
                        merged.push(entry.clone());
                    }
                }
                merged
            };

            Some(JetStreamNeed {
                selector: merge_selector(b_selector.as_ref(), o_selector.as_ref()),
                size: o_size.clone().or_else(|| b_size.clone()),
                dynamic_streams: *b_dyn || *o_dyn,
                streams,
                consume,
                name: o_name.clone().or_else(|| b_name.clone()),
                persistent: o_persistent.or(*b_persistent),
                rotation: match (b_rotation, o_rotation) {
                    (None, None) => None,
                    (Some(b), None) => Some(b.clone()),
                    (None, Some(o)) => Some(o.clone()),
                    (Some(b), Some(o)) => Some(CredentialRotationPolicy {
                        enabled: o.enabled.or(b.enabled),
                        interval: o.interval.clone().or_else(|| b.interval.clone()),
                    }),
                },
            })
        }
    }
}

/// Deep-merge `env_needs` onto `base` per entry (2.16i):
///   - Scalar `ServiceNeed` + scalar `ServiceNeed`: merge subfields (`selector`
///     map-merges with override-wins; other `Option` fields override-wins).
///   - Any `Many` on either side: match by normalized `name` and merge in place;
///     unmatched base entries survive and unmatched override entries append.
///   - `disk`: match by [`disk_identity_name`] across scalar and array shapes;
///     an empty override `mount_path` inherits the base `mount_path`.
///   - `jetstream`: `selector` map-merges, `size`/`name`/`persistent`
///     override-wins, `dynamic_streams` ORs, `streams` inherit when empty else
///     replace-by-`name`/append, `consume` inherit when empty else
///     replace-by-`(from, stream, durable)`/append.
pub fn merge_needs(base: Option<&Needs>, env_needs: Option<&Needs>) -> Needs {
    let empty = Needs::default();
    let Needs {
        pg: b_pg,
        jetstream: b_js,
        clickhouse: b_ch,
        redis: b_redis,
        s3: b_s3,
        notifications: b_notif,
        disk: b_disk,
    } = base.unwrap_or(&empty);
    let Needs {
        pg: o_pg,
        jetstream: o_js,
        clickhouse: o_ch,
        redis: o_redis,
        s3: o_s3,
        notifications: o_notif,
        disk: o_disk,
    } = env_needs.unwrap_or(&empty);

    Needs {
        pg: merge_one_or_many_service(b_pg.as_ref(), o_pg.as_ref()),
        jetstream: merge_jetstream_need(b_js.as_ref(), o_js.as_ref()),
        clickhouse: merge_one_or_many_service(b_ch.as_ref(), o_ch.as_ref()),
        redis: merge_one_or_many_service(b_redis.as_ref(), o_redis.as_ref()),
        s3: merge_one_or_many_service(b_s3.as_ref(), o_s3.as_ref()),
        notifications: merge_one_or_many_service(b_notif.as_ref(), o_notif.as_ref()),
        disk: merge_one_or_many_disk(b_disk.as_ref(), o_disk.as_ref()),
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ImagePolicy {
    /// `"digest"` (default) resolves the tag to `repo@sha256:…`; `"off"`
    /// renders the reference verbatim and performs no registry poll.
    /// Enforced as an enum by the CRD; a plain `String` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve: Option<String>,
}

/// One container's VPA recommendation, mirrored read-only from
/// `VerticalPodAutoscaler.status.recommendation` (2.16e / ADR 0054). `target`
/// is the applied (capped) recommendation; `uncappedTarget` is the un-capped
/// estimate — when it exceeds `target` the app's own `limits.memory` is the
/// wall. `lowerBound`/`upperBound` are intentionally NOT mirrored.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ContainerRecommendation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<BTreeMap<String, String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "uncappedTarget"
    )]
    pub uncapped_target: Option<BTreeMap<String, String>>,
}

/// VPA recommendation mirror + infeasible signal (2.16e). `not_applied` set =
/// the updater cannot satisfy the recommendation (node capacity) — DISTINCT
/// from the `uncappedTarget` own-memory-limit case.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct RecommendedResources {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "containerName"
    )]
    pub container_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<ContainerRecommendation>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "notApplied"
    )]
    pub not_applied: Option<String>,
}

/// The repository portion of an image reference, with any tag or digest
/// stripped: `"ghcr.io/acme/app:v1"` → `"ghcr.io/acme/app"`,
/// `"ghcr.io/acme/app@sha256:…"` → `"ghcr.io/acme/app"`,
/// `"localhost:5000/app:v1"` → `"localhost:5000/app"` (a `:` before the
/// last `/` is a registry port, not a tag), `"nginx:1.27"` → `"nginx"`.
///
/// Mirrors the 2.4h split heuristic in
/// `operator-controllers-application::pull_secret::image_repo_path`
/// (kept here as a **borrowing** `&str` variant so the migration
/// classifier — which may only depend on `operator-core` — can tell a
/// repository change (gate) from a tag change (soft rollout) without a
/// crate cycle into the application controller). The stricter
/// `oci_resolve::parse_image_ref` is a full OCI grammar validator; this
/// helper only needs the tag/port split, matching `image_repo_path`.
pub fn image_repo(image: &str) -> &str {
    let no_digest = image.split('@').next().unwrap_or(image);
    let last_slash = no_digest.rfind('/');
    let tag_colon = no_digest.rfind(':');
    let cut = match (last_slash, tag_colon) {
        // A ':' after the last '/' is a tag separator; one before it is
        // a registry port (e.g. localhost:5000/app) and is NOT a tag.
        (Some(ls), Some(tc)) if tc > ls => Some(tc),
        (None, Some(tc)) => Some(tc),
        _ => None,
    };
    match cut {
        Some(c) => &no_digest[..c],
        None => no_digest,
    }
}

/// `status.envConfig` — the resolved-secret configuration the operator most
/// recently computed, and when it last CHANGED (2.22c / D6).
///
/// `digest` is a hash over the resolved `secret:` env values, never the
/// values themselves; `changedAt` moves only when the digest does, which is
/// what makes it usable as a drift boundary: a pod started before it is
/// running an older configuration.
///
/// This deliberately does NOT live on the pod template. Putting the digest
/// there would roll the Deployment on every change, which is precisely the
/// automatic rollout rejected as a Tier-1 default (D6) — a secret is not
/// owned by one application, so the blast radius of an automatic roll is
/// unknowable to whoever sealed it. Keeping the digest in status makes the
/// drift VISIBLE without making it act.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct EnvConfigStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "changedAt")]
    pub changed_at: Option<String>,
}

/// `status.image` — the resolved-image truth (ADR 0040). `tag` is the
/// reference as written in `spec`; `resolved` is `repo@sha256:…`
/// actually rendered into the Deployment; `resolvedAt` is the RFC3339
/// time of the last successful resolution.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct StatusImage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "resolvedAt"
    )]
    pub resolved_at: Option<String>,
    /// The resolution BEFORE the current one — what a rollback rolls back
    /// *to* (ADR 0059). Absent until the digest has moved at least once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<StatusImagePrevious>,
    /// Set while the application is held at a digest by `app rollback`
    /// (ADR 0059). Its presence is what every surface reads to say the
    /// application is no longer following its tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<StatusImagePin>,
}

/// The previously resolved image (ADR 0059) — the rollback target.
///
/// A RECORD rather than a bare digest, because after a manifest tag change
/// (`v1`→`v2`) a bare digest cannot say which tag it belonged to, and a
/// status line offering to roll back to it would read as a claim about the
/// current tag. Carrying `tag` lets the CLI say "held at the digest `v1`
/// resolved to" instead.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct StatusImagePrevious {
    /// `repo@sha256:…` — the reference that was rendered before the current one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    /// The `spec` tag this digest was resolved from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// When it was resolved.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "resolvedAt"
    )]
    pub resolved_at: Option<String>,
}

/// The pin currently in effect (ADR 0059).
///
/// Written only when the pin is HONOURED. A rejected pin leaves this absent
/// on purpose: marking an application pinned when the pin is not in effect
/// is the assertion that passes in the degenerate case, and every surface
/// downstream — `app status`, `platform status`, the Argo health script —
/// reads this one field.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct StatusImagePin {
    /// `repo@sha256:…` the workload is held at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    /// RFC3339 time the pin was placed, copied from the annotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// Annotation carrying the pinned image reference (`repo@sha256:…`),
/// written by `apprafter app rollback` under the dedicated field manager
/// `apprafter-cli-pin` and removed by `apprafter app unpin` (ADR 0059).
pub const ANN_IMAGE_PIN: &str = "apprafter.io/image-pin";

/// Annotation carrying the RFC3339 time the pin was placed (ADR 0059).
pub const ANN_IMAGE_PINNED_AT: &str = "apprafter.io/image-pinned-at";

/// Annotation carrying the name of the pending app-scope MigrationPlan approved
/// via Argo CD UI action (`resource.customizations.actions.apprafter.io_Application`,
/// WI-294). Only `argocd-server`, the operator SA, or cluster-admin may set it
/// (enforced by the admission webhook and refused in Git manifests by cue-cmp).
pub const ANN_APPROVE_MIGRATION: &str = "apprafter.io/approve-migration";

/// Finalizer gating `Application` deletion behind a `data-migration`
/// `MigrationPlan` (`trigger.type == "application-delete"`, WI-239).
pub const APPLICATION_DELETE_FINALIZER: &str = "apprafter.io/application-delete";

/// Operator-written annotation stamped onto a `ResourceClaim` once a
/// `retained-claim-adopt` `MigrationPlan` approves adopting a cross-app or
/// legacy `RetainedClaim` snapshot (WI-239). Value is the adopted
/// `RetainedClaim`'s `metadata.uid`. Protected by the admission webhook.
pub const ANN_ADOPTED_RETAINED_CLAIM_UID: &str = "apprafter.io/adopted-retained-claim-uid";

/// Annotation carrying a manual credential rotation trigger token on a
/// `ResourceClaim` (2.16a / WI-223). Changing it triggers an immediate
/// zero-downtime rotation regardless of interval or the auto concurrency cap.
pub const ANN_ROTATE_CREDENTIALS: &str = "apprafter.io/rotate-credentials";

/// Pod-template annotation carrying the hash of active claim credential
/// generations (`generation > 0`, 2.16a / WI-223). Omitted when no claim has
/// rotated yet so existing workloads do not roll on operator upgrade.
pub const ANN_CLAIM_CREDENTIALS_HASH: &str = "apprafter.io/claim-credentials-hash";

/// Summary of the active gating app-scope `MigrationPlan`, surfaced on
/// `Application.status.pendingMigration` so Argo CD resource health/actions can
/// display the badge and approve action directly on the bundle's `Application`
/// node (WI-294).
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PendingMigrationStatus {
    pub plan: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classifications: Vec<String>,
    pub changes_count: u32,
}

/// `COND_IMAGE_RESOLVED` — tri-state since ADR 0059, because "absent" was already
/// spent on `imagePolicy.resolve: off` and could not carry a fourth meaning.
///
///  * `True` / `Resolved` — tag→digest lookup succeeded.
///  * `True` / `Pinned` — held at a digest by `app rollback`. `True` because
///    the rendered reference IS a digest, which is what this condition
///    asserts; `False` would read as a fault to health-gated automation.
///  * `False` / `PinRejected` — a pin annotation is present but not
///    honourable (malformed, or naming a different repository), so the
///    application is still following its tag. Loud, because the user's
///    stated intent is not in effect.
///  * `False` / `ResolveFailed` — resolution failed this cycle (registry
///    unreachable, no covering credential, malformed reference); the
///    Deployment keeps the digest already running for the same tag, or
///    gets the verbatim tag when there is none. Resolution NEVER blocks the
///    rollout (ADR 0040), and a failure alone never starts one.
///
/// Absent when `imagePolicy.resolve: off`.
pub const COND_IMAGE_RESOLVED: &str = "ImageResolved";

/// `PublicRouteReady` — SOFT, informational condition for a `network: public`
/// Application (1.83b). NEVER gates `Ready`. `True` when every hostname is
/// under a registered `allowedDomains` zone AND the rendered HTTPRoute reports
/// `Accepted`+`ResolvedRefs`; `False` (reason `NoMatchingZone`) when a hostname
/// is under no zone (the route is STILL emitted, so adding the zone later
/// attaches it); `False` (reason `Pending`) while the Gateway settles.
pub const COND_PUBLIC_ROUTE_READY: &str = "PublicRouteReady";

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ApplicationStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "observedGeneration"
    )]
    pub observed_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<Vec<ApplicationCondition>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "endpointURL"
    )]
    pub endpoint_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<StatusImage>,
    /// The resolved-secret configuration digest and when it last changed
    /// (2.22c / D6). Absent when the application binds no `secret:` refs.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "envConfig")]
    pub env_config: Option<EnvConfigStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    /// Full `ApplicationSpec` snapshot the operator stamps after a
    /// successful apply (2.16b). The app-scope migration classifier diffs
    /// the incoming spec against this baseline to decide whether a change
    /// is safe or needs a gating MigrationPlan. Operator-owned; lives in
    /// `status` so Argo (which ignores status) never sees it as drift. The
    /// CUE-derived CRD carries the whole `status` node as
    /// `x-kubernetes-preserve-unknown-fields`, so this nested spec snapshot
    /// is opaque there and needs no structural schema.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "lastAppliedSpec"
    )]
    pub last_applied_spec: Option<ApplicationSpec>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "recommendedResources"
    )]
    pub recommended_resources: Option<RecommendedResources>,
    /// Recent UNDESIGNED reconcile failures (2.22h / D16).
    ///
    /// **Deserialize-only.** `skip_serializing` makes it structurally
    /// impossible for the whole-status SSA apply under `apprafter-operator` to
    /// carry this field — and therefore to own it, and therefore to prune it.
    /// The only writer is the problems flush, under its own field manager.
    ///
    /// That is not belt-and-braces: this repository has shipped the same prune
    /// three times (`envConfig`, `status.image` across five builders, and the
    /// 2.22d size sampler, which deleted a live claim's whole allocation). A
    /// carry-forward you must remember is a carry-forward you will eventually
    /// forget; a field the serializer cannot emit needs no remembering.
    ///
    /// No CRD change: the Application CRD carries
    /// `x-kubernetes-preserve-unknown-fields` on the whole `status` node, and
    /// five other status fields already ride it.
    #[serde(default, skip_serializing, rename = "recentProblems")]
    pub recent_problems: Vec<crate::problems::RecentProblem>,
    /// Active gating app-scope MigrationPlan summary (WI-294).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "pendingMigration"
    )]
    pub pending_migration: Option<PendingMigrationStatus>,
}

// `PHASE_AWAITING_MIGRATION_APPROVAL` + `COND_MIGRATION_PENDING` moved to
// `operator_core::migration_state` in 2.16b-sc so the Application AND
// SourceCredential controllers share one source of truth (the state machine
// that yields the pause lives there). Both are re-exported from the crate
// root, so `operator_core::{PHASE_AWAITING_MIGRATION_APPROVAL,
// COND_MIGRATION_PENDING}` imports are unchanged.

/// Reserved phase: the Application reconciler is paused awaiting a
/// generated `ResourceClaim` (from `spec.*.needs`) to be provisioned
/// (`status.ready` + `connectionSecretRef`). Phase 2.4d.
pub const PHASE_AWAITING_RESOURCE_CLAIM: &str = "AwaitingResourceClaim";

/// Condition emitted alongside `AwaitingResourceClaim`; `message`
/// carries the unready claim name(s). Phase 2.4d.
pub const COND_RESOURCE_CLAIM_PENDING: &str = "ResourceClaimPending";

/// Reserved phase: the Application reconciler is blocked because one or more
/// `env` secret refs point at a Secret / key that does not exist in the app
/// namespace. 2.12 / ADR 0046 Decision #4.
pub const PHASE_ENV_SECRET_MISSING: &str = "EnvSecretMissing";

/// Reserved phase: the effective spec (base ⊕ the pinned environment) is
/// invalid — the renderer can't materialize it (e.g. an env-only `expose`
/// override with no port and no `base.expose` to inherit from). 2.16c. The
/// reconcile applies NOTHING (no detection, no plan, no render) and requeues;
/// the webhook should reject this at admission, so it is a defense-in-depth
/// terminal state, not a routine one.
pub const PHASE_INVALID_EFFECTIVE_SPEC: &str = "InvalidEffectiveSpec";

/// `status.phase`: Deployment has 0 ready replicas and is still rolling/starting
/// with no crashing container observed yet (WI-295).
pub const PHASE_PROGRESSING: &str = "Progressing";

/// `status.phase`: Deployment has 0 ready replicas and at least one pod is in a
/// failing state such as `CrashLoopBackOff` or `ImagePullBackOff` (WI-295).
pub const PHASE_DEGRADED: &str = "Degraded";

/// Condition reflecting live workload pod/Deployment health alongside apply status (WI-295).
pub const COND_WORKLOAD_HEALTHY: &str = "WorkloadHealthy";

/// Reason emitted on `Ready` and `WorkloadHealthy` while 0 replicas are ready and
/// pods are still starting without failure (WI-295).
pub const REASON_WORKLOAD_PROGRESSING: &str = "WorkloadProgressing";

/// k8s-style condition (mirrors `meta/v1.Condition`). Operator
/// emits `Ready` of `True` after a successful reconcile.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
pub struct ApplicationCondition {
    #[serde(rename = "type")]
    pub type_: String,
    pub status: String,
    #[serde(rename = "lastTransitionTime")]
    pub last_transition_time: String,
    pub reason: String,
    pub message: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "observedGeneration"
    )]
    pub observed_generation: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use kube::Resource;
    use serde_json::json;

    #[test]
    fn a_probe_round_trips_through_its_wire_shape() {
        // The wire names are Kubernetes' own (camelCase seconds fields), and an
        // absent field must NOT serialize: an omitted `port` means "inherit the
        // scope's expose.port", which is not the same statement as `port: null`,
        // and an omitted `enabled` must stay None rather than becoming
        // Some(true) — the renderer, not this type, applies the default
        // (ADR 0065 §1.2; crdgen strips CUE defaults, R4-M2).
        let json = json!({
            "readiness": {"path": "/healthz", "periodSeconds": 5},
            "liveness": {"path": "/livez", "port": 9000, "scheme": "https"},
        });
        let p: Probes = serde_json::from_value(json.clone()).expect("probes decode");
        let r = p.readiness.as_ref().expect("readiness");
        assert_eq!(r.path.as_deref(), Some("/healthz"));
        assert_eq!(r.period_seconds, Some(5));
        assert_eq!(r.port, None);
        assert_eq!(
            r.enabled, None,
            "absent `enabled` stays None, not Some(true)"
        );
        assert_eq!(
            p.liveness.as_ref().unwrap().scheme.as_deref(),
            Some("https")
        );
        assert_eq!(p.startup, None);
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json,
            "re-serialize is byte-identical"
        );
    }

    #[test]
    fn probes_ride_both_the_base_spec_and_the_env_override() {
        // `probes` must exist on BOTH scopes: it is a partial per-environment
        // override (2.16c), so a field present on base but absent from the
        // override type would silently drop an env's probe tuning.
        let base: ApplicationBaseSpec =
            serde_json::from_value(json!({"probes": {"liveness": {"path": "/livez"}}}))
                .expect("base decode");
        assert!(base.probes.expect("base probes").liveness.is_some());
        let over: ApplicationEnvOverride =
            serde_json::from_value(json!({"probes": {"readiness": {"periodSeconds": 3}}}))
                .expect("override decode");
        assert_eq!(
            over.probes
                .expect("override probes")
                .readiness
                .expect("readiness")
                .period_seconds,
            Some(3)
        );
    }

    #[test]
    fn status_roundtrips_last_applied_spec() {
        // 2.16b Task 7: `status.lastAppliedSpec` is a full ApplicationSpec
        // snapshot the operator stamps after a successful apply; the classifier
        // diffs against it. `ApplicationSpec` has no direct `image` — it lives
        // on `base` (ApplicationBaseSpec) — so the snapshot carries a `base`.
        let st = ApplicationStatus {
            last_applied_spec: Some(ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("x:1".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let j = serde_json::to_value(&st).unwrap();
        assert_eq!(j["lastAppliedSpec"]["base"]["image"], "x:1");
        let back: ApplicationStatus = serde_json::from_value(j).unwrap();
        assert_eq!(
            back.last_applied_spec
                .unwrap()
                .base
                .unwrap()
                .image
                .as_deref(),
            Some("x:1")
        );
    }

    #[test]
    fn application_kind_and_apiversion_match_crd() {
        // The kube derive macro wires <Application as Resource>::kind()
        // and api_version() to "Application" / "apprafter.io/v1alpha1".
        assert_eq!(Application::kind(&()), "Application");
        assert_eq!(Application::api_version(&()), "apprafter.io/v1alpha1");
        assert_eq!(Application::group(&()), "apprafter.io");
        assert_eq!(Application::version(&()), "v1alpha1");
    }

    #[test]
    fn application_round_trips_through_serde_json() {
        let json_obj = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": { "name": "web", "namespace": "default" },
            "spec": {
                "base": {
                    "image": "ghcr.io/acme/web:1.0",
                    "replicas": 3,
                    "expose": { "port": 8080, "network": "internal" },
                    "env": { "LOG_LEVEL": "info" }
                },
                "environments": {
                    "prod": { "replicas": 5 }
                }
            }
        });
        let app: Application = serde_json::from_value(json_obj).unwrap();

        let base = app.spec.base.as_ref().expect("base decoded");
        assert_eq!(base.image.as_deref(), Some("ghcr.io/acme/web:1.0"));
        assert_eq!(base.replicas, Some(3));
        let expose = base.expose.as_ref().expect("expose decoded");
        assert_eq!(expose.port, 8080);
        assert_eq!(expose.network.as_deref(), Some("internal"));
        let env = base.env.as_ref().expect("env decoded");
        assert_eq!(env["LOG_LEVEL"], EnvValue::Literal("info".into()));

        let envs = app
            .spec
            .environments
            .as_ref()
            .expect("environments decoded");
        let prod = envs.get("prod").expect("prod decoded");
        assert_eq!(prod.replicas, Some(5));

        // Round-trip serialize → deserialize.
        let serialized = serde_json::to_value(&app).unwrap();
        let deserialized: Application = serde_json::from_value(serialized).unwrap();
        assert_eq!(deserialized.spec, app.spec);
    }

    #[test]
    fn needs_round_trips_through_serde_json() {
        let json_obj = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": { "name": "web", "namespace": "default" },
            "spec": {
                "base": {
                    "image": "ghcr.io/acme/web:1.0",
                    "needs": {
                        "pg": { "selector": { "tier": "integrated" } }
                    }
                },
                "environments": {
                    "prod": {
                        "needs": { "pg": { "selector": { "tier": "managed-aws" }, "size": "small" } }
                    }
                }
            }
        });
        let app: Application = serde_json::from_value(json_obj).unwrap();

        let base_needs = app
            .spec
            .base
            .as_ref()
            .unwrap()
            .needs
            .as_ref()
            .expect("base needs");
        let pg = base_needs.pg.as_ref().expect("pg need").as_slice_vec();
        assert_eq!(pg.len(), 1);
        assert_eq!(
            pg[0]
                .selector
                .as_ref()
                .and_then(|s| s.get("tier"))
                .map(String::as_str),
            Some("integrated")
        );
        assert_eq!(pg[0].size, None);

        let prod = app.spec.environments.as_ref().unwrap().get("prod").unwrap();
        let prod_pg = prod
            .needs
            .as_ref()
            .unwrap()
            .pg
            .as_ref()
            .unwrap()
            .as_slice_vec();
        assert_eq!(prod_pg[0].size.as_deref(), Some("small"));

        // Round-trip serialize → deserialize.
        let serialized = serde_json::to_value(&app).unwrap();
        let deserialized: Application = serde_json::from_value(serialized).unwrap();
        assert_eq!(deserialized.spec, app.spec);
    }

    #[test]
    fn needs_accepts_scalar_and_array_and_disk() {
        // Scalar form (today's single unnamed claim) still deserializes.
        let scalar: ApplicationBaseSpec = serde_json::from_value(json!({
            "image": "x",
            "needs": { "pg": { "selector": { "tier": "integrated" } } }
        }))
        .unwrap();
        let scalar_pg = scalar.needs.unwrap().pg.unwrap();
        assert!(matches!(scalar_pg, OneOrMany::One(_)));
        assert_eq!(scalar_pg.into_vec().len(), 1);

        // Array form + disk array (the 2.6b named multi-claim shape).
        let base: ApplicationBaseSpec = serde_json::from_value(json!({
            "image": "x",
            "needs": {
                "pg": [{ "name": "a" }, { "name": "b" }],
                "disk": [{ "name": "data", "size": "1Gi", "mountPath": "/data" }]
            }
        }))
        .unwrap();
        let needs = base.needs.unwrap();
        let pg = needs.pg.unwrap().into_vec();
        assert_eq!(pg.len(), 2);
        assert_eq!(pg[0].name.as_deref(), Some("a"));
        assert_eq!(pg[1].name.as_deref(), Some("b"));
        let disk = needs.disk.unwrap().into_vec();
        assert_eq!(disk.len(), 1);
        assert_eq!(disk[0].name.as_deref(), Some("data"));
        assert_eq!(disk[0].size.as_deref(), Some("1Gi"));
        assert_eq!(disk[0].mount_path, "/data");
        // Launch defaults are absent on the wire (filled by the platform).
        assert_eq!(disk[0].class, None);
        assert_eq!(disk[0].read_only, None);
    }

    #[test]
    fn disk_claim_round_trips_camel_case() {
        let dc: DiskClaim = serde_json::from_value(json!({
            "name": "uploads",
            "size": "10Gi",
            "mountPath": "/var/lib/uploads",
            "class": "local",
            "readOnly": true
        }))
        .unwrap();
        assert_eq!(dc.name.as_deref(), Some("uploads"));
        assert_eq!(dc.mount_path, "/var/lib/uploads");
        assert_eq!(dc.class.as_deref(), Some("local"));
        assert_eq!(dc.read_only, Some(true));
        // Round-trips back to camelCase wire keys.
        let v = serde_json::to_value(&dc).unwrap();
        assert!(v.get("mountPath").is_some());
        assert!(v.get("readOnly").is_some());
        assert!(v.get("mount_path").is_none());
    }

    #[test]
    fn jetstream_need_deserialises_with_streams_and_consume() {
        let n: Needs = serde_json::from_value(serde_json::json!({
            "jetstream": {
                "dynamicStreams": true,
                "streams": [{
                    "name": "orders",
                    "subjects": ["shop.orders.>"],
                    "maxBytes": "1Gi",
                    "allowPurge": true
                }],
                "consume": [{"from": "feeder", "stream": "blocks-head", "durable": "indexer"}]
            }
        }))
        .expect("jetstream need must deserialise");
        let js = n.jetstream.expect("jetstream present");
        assert!(js.dynamic_streams);
        assert_eq!(js.streams.len(), 1);
        assert_eq!(js.streams[0].name, "orders");
        assert_eq!(js.streams[0].max_bytes, "1Gi");
        assert!(js.streams[0].allow_purge);
        assert_eq!(js.consume[0].from.as_deref(), Some("feeder"));
        assert_eq!(js.consume[0].durable, "indexer");
    }

    #[test]
    fn bare_jetstream_need_is_valid_and_defaults_to_constrained() {
        let n: Needs = serde_json::from_value(serde_json::json!({"jetstream": {}}))
            .expect("bare jetstream need must deserialise");
        let js = n.jetstream.expect("jetstream present");
        assert!(!js.dynamic_streams, "dynamicStreams defaults to false");
        assert!(js.streams.is_empty());
        assert!(js.consume.is_empty());
    }

    #[test]
    fn jetstream_entries_carry_selector_and_size_but_drop_name_and_persistent() {
        // `Needs::entries()` -> `JetStreamNeed::as_service_need()` is the
        // only place jetstream's selector/size reach the scheduler (tier
        // routing) and the only place its raw `name`/`persistent` get
        // dropped (ADR 0061 §6 — they exist only so the webhook CAN
        // reject them, not as claim identity). A fixture of `{}` (as
        // `needs_entries_flatten_is_deterministic` uses) can't tell a
        // real carry-over from `ServiceNeed::default()` — both are None.
        let needs: Needs = serde_json::from_value(serde_json::json!({
            "jetstream": {
                "selector": {"tier": "integrated"},
                "size": "small",
                "name": "x",
                "persistent": true
            }
        }))
        .unwrap();
        let entries = needs.entries();
        assert_eq!(entries.len(), 1);
        let (ty, entry) = &entries[0];
        assert_eq!(ty, "jetstream");
        assert_eq!(entry.name, None, "jetstream has no (type, name) identity");
        let service = entry
            .service
            .as_ref()
            .expect("jetstream entry carries a ServiceNeed");
        assert_eq!(
            service.selector,
            Some(BTreeMap::from([(
                "tier".to_string(),
                "integrated".to_string()
            )])),
            "selector must carry over — it drives tier routing"
        );
        assert_eq!(
            service.size.as_deref(),
            Some("small"),
            "size must carry over"
        );
        assert_eq!(
            service.name, None,
            "jetstream's own `name` is not a claim identity — must be dropped"
        );
        assert_eq!(
            service.persistent, None,
            "jetstream's own `persistent` is not a claim flag — must be dropped"
        );
    }

    #[test]
    fn needs_entries_flatten_is_deterministic() {
        let needs: Needs = serde_json::from_value(json!({
            "disk": [{ "name": "data", "size": "1Gi", "mountPath": "/data" }],
            "redis": { "selector": { "tier": "integrated" } },
            "pg": [{ "name": "a" }, { "name": "b" }],
            "jetstream": {},
            "clickhouse": {},
            "s3": {},
            "notifications": {}
        }))
        .unwrap();
        let entries = needs.entries();
        // Deterministic key order: pg, jetstream, clickhouse, redis, s3,
        // notifications, disk — array entries by index within each type.
        // ALL SEVEN types are in the fixture (not just pg/redis/disk) so
        // every position in that order is load-bearing — moving, say,
        // jetstream to after clickhouse would previously emit a
        // byte-identical sequence (neither was in the fixture) and stay
        // green; now it can't (walk-found gap: the prior fixture only
        // exercised 3 of 7 slots, then 4 of 7).
        let shape: Vec<(String, Option<String>, bool)> = entries
            .iter()
            .map(|(ty, e)| (ty.clone(), e.name.clone(), e.disk.is_some()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("pg".to_string(), Some("a".to_string()), false),
                ("pg".to_string(), Some("b".to_string()), false),
                ("jetstream".to_string(), None, false),
                ("clickhouse".to_string(), None, false),
                ("redis".to_string(), None, false),
                ("s3".to_string(), None, false),
                ("notifications".to_string(), None, false),
                ("disk".to_string(), Some("data".to_string()), true),
            ]
        );
        // Service entries carry the ServiceNeed; disk entries carry DiskClaim.
        let redis = entries.iter().find(|(ty, _)| ty == "redis").unwrap();
        assert!(redis.1.service.is_some());
        assert!(redis.1.disk.is_none());
        let disk = entries.iter().find(|(ty, _)| ty == "disk").unwrap();
        assert!(disk.1.disk.is_some());
        assert!(disk.1.service.is_none());
    }

    #[test]
    fn service_need_persistent_round_trips() {
        let sn: ServiceNeed = serde_json::from_value(serde_json::json!({
            "persistent": true
        }))
        .unwrap();
        assert_eq!(sn.persistent, Some(true));
        // Absent → None (default false at the platform layer).
        let empty: ServiceNeed = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty.persistent, None);
    }

    #[test]
    fn image_policy_and_status_image_round_trip() {
        let json_obj = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": { "name": "web", "namespace": "default" },
            "spec": { "base": {
                "image": "ghcr.io/acme/web:latest",
                "imagePolicy": { "resolve": "off" }
            }},
            "status": {
                "image": {
                    "tag": "ghcr.io/acme/web:latest",
                    "resolved": "ghcr.io/acme/web@sha256:abc",
                    "resolvedAt": "2026-06-05T00:00:00Z"
                }
            }
        });
        let app: Application = serde_json::from_value(json_obj).unwrap();
        assert_eq!(
            app.spec
                .base
                .unwrap()
                .image_policy
                .unwrap()
                .resolve
                .as_deref(),
            Some("off")
        );
        let img = app.status.unwrap().image.unwrap();
        assert_eq!(img.resolved.as_deref(), Some("ghcr.io/acme/web@sha256:abc"));
        assert_eq!(img.tag.as_deref(), Some("ghcr.io/acme/web:latest"));
    }

    #[test]
    fn status_subresource_is_optional() {
        let json_obj = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": { "name": "x" },
            "spec": {}
        });
        let app: Application = serde_json::from_value(json_obj).unwrap();
        assert!(app.status.is_none());
    }

    #[test]
    fn spec_and_status_environment_round_trip() {
        let spec: ApplicationSpec = serde_json::from_value(serde_json::json!({
            "base": { "image": "ghcr.io/acme/web:1.0" },
            "environments": { "dev": { "replicas": 1 } },
            "environment": "dev"
        }))
        .unwrap();
        assert_eq!(spec.environment.as_deref(), Some("dev"));
        let bare: ApplicationSpec =
            serde_json::from_value(serde_json::json!({ "base": { "image": "x" } })).unwrap();
        assert!(bare.environment.is_none());
        assert!(serde_json::to_value(&bare)
            .unwrap()
            .get("environment")
            .is_none());
        let status: ApplicationStatus =
            serde_json::from_value(serde_json::json!({ "phase": "Ready", "environment": "dev" }))
                .unwrap();
        assert_eq!(status.environment.as_deref(), Some("dev"));
    }

    #[test]
    fn env_value_deserialises_literal_claim_secret() {
        let j = serde_json::json!({"LOG":"info","DB":{"claim":"pg.url"},"K":{"secret":"stripe/api-key"}});
        let m: std::collections::BTreeMap<String, EnvValue> = serde_json::from_value(j).unwrap();
        assert_eq!(m["LOG"], EnvValue::Literal("info".into()));
        assert_eq!(m["DB"], EnvValue::Ref(EnvRef::Claim("pg.url".into())));
        assert_eq!(
            m["K"],
            EnvValue::Ref(EnvRef::Secret("stripe/api-key".into()))
        );
    }

    #[test]
    fn expose_hostname_round_trips_scalar_and_array_and_drops_public() {
        // network: "public" + a scalar hostname + explicit tls.
        let scalar: ApplicationExpose = serde_json::from_value(serde_json::json!({
            "port": 8080, "network": "public", "hostname": "app.demo.dev", "tls": true
        }))
        .unwrap();
        assert_eq!(scalar.network.as_deref(), Some("public"));
        assert_eq!(scalar.tls, Some(true));
        assert_eq!(
            scalar.hostname.clone().unwrap().into_vec(),
            vec!["app.demo.dev".to_string()]
        );

        // Array hostname form.
        let many: ApplicationExpose = serde_json::from_value(serde_json::json!({
            "port": 8080, "network": "public", "hostname": ["a.demo.dev", "b.demo.dev"]
        }))
        .unwrap();
        assert_eq!(
            many.hostname.unwrap().into_vec(),
            vec!["a.demo.dev".to_string(), "b.demo.dev".to_string()]
        );

        // `public` is gone: an unknown field is ignored (serde default), and the
        // struct no longer carries it. Absent hostname/tls are None, not serialized
        // (tls defaults to true at the webhook/render layer, not on the wire).
        let internal: ApplicationExpose =
            serde_json::from_value(serde_json::json!({ "port": 8080 })).unwrap();
        assert!(internal.hostname.is_none());
        assert!(internal.tls.is_none());
        let v = serde_json::to_value(&internal).unwrap();
        assert!(v.get("hostname").is_none());
        assert!(v.get("tls").is_none());
        assert!(v.get("public").is_none());
    }

    #[test]
    fn disk_claim_referenced_shape_parses() {
        let d: DiskClaim = serde_json::from_value(serde_json::json!({
            "ref": "shared", "mountPath": "/data"
        }))
        .unwrap();
        assert_eq!(d.reference.as_deref(), Some("shared"));
        assert!(d.size.is_none());
        assert!(d.is_reference());
    }

    #[test]
    fn disk_claim_owned_shape_parses() {
        let d: DiskClaim = serde_json::from_value(serde_json::json!({
            "size": "1Gi", "mountPath": "/data"
        }))
        .unwrap();
        assert_eq!(d.size.as_deref(), Some("1Gi"));
        assert!(d.reference.is_none());
        assert!(!d.is_reference());
    }

    #[test]
    fn image_repo_strips_tag_but_keeps_repo() {
        // A tag change leaves the repo untouched (soft rollout, 2.16b).
        assert_eq!(image_repo("ghcr.io/acme/api:v1"), "ghcr.io/acme/api");
        assert_eq!(image_repo("ghcr.io/acme/api:v2"), "ghcr.io/acme/api");
        assert_eq!(
            image_repo("ghcr.io/acme/api:v1"),
            image_repo("ghcr.io/acme/api:v2")
        );
        // A repo change moves the repo (gated).
        assert_ne!(
            image_repo("ghcr.io/acme/api:v1"),
            image_repo("ghcr.io/acme/other:v1")
        );
    }

    #[test]
    fn image_repo_strips_digest() {
        assert_eq!(
            image_repo("ghcr.io/acme/api@sha256:abc"),
            "ghcr.io/acme/api"
        );
    }

    #[test]
    fn image_repo_keeps_registry_port() {
        // A ':' before the last '/' is a registry port, NOT a tag.
        assert_eq!(image_repo("localhost:5000/app"), "localhost:5000/app");
        assert_eq!(image_repo("localhost:5000/app:v1"), "localhost:5000/app");
    }

    #[test]
    fn image_repo_bare_name_and_tagged_bare_name() {
        assert_eq!(image_repo("nginx"), "nginx");
        assert_eq!(image_repo("nginx:1.27"), "nginx");
    }

    #[test]
    fn recommended_resources_skips_when_none() {
        let s = ApplicationStatus::default();
        let v = serde_json::to_value(&s).unwrap();
        assert!(v.get("recommendedResources").is_none());
    }

    #[test]
    fn merge_needs_merges_scalar_service_subfields_and_selectors() {
        let base = Needs {
            pg: Some(OneOrMany::One(ServiceNeed {
                selector: Some(BTreeMap::from([
                    ("tier".into(), "integrated".into()),
                    ("region".into(), "eu".into()),
                ])),
                size: Some("small".into()),
                persistent: Some(true),
                ..Default::default()
            })),
            ..Default::default()
        };
        let over = Needs {
            pg: Some(OneOrMany::One(ServiceNeed {
                selector: Some(BTreeMap::from([("tier".into(), "dedicated".into())])),
                size: None,
                ..Default::default()
            })),
            ..Default::default()
        };
        let merged = merge_needs(Some(&base), Some(&over));
        let Some(OneOrMany::One(pg)) = merged.pg else {
            panic!("expected scalar pg");
        };
        assert_eq!(pg.size.as_deref(), Some("small"));
        assert_eq!(pg.persistent, Some(true));
        let sel = pg.selector.expect("selector");
        assert_eq!(sel.get("tier").map(String::as_str), Some("dedicated"));
        assert_eq!(sel.get("region").map(String::as_str), Some("eu"));
    }

    #[test]
    fn merge_needs_matches_arrays_and_mixed_one_or_many_by_name() {
        let base = Needs {
            pg: Some(OneOrMany::Many(vec![
                ServiceNeed {
                    name: Some("primary".into()),
                    size: Some("small".into()),
                    ..Default::default()
                },
                ServiceNeed {
                    name: Some("ro".into()),
                    size: Some("nano".into()),
                    ..Default::default()
                },
            ])),
            redis: Some(OneOrMany::One(ServiceNeed {
                size: Some("nano".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let over = Needs {
            pg: Some(OneOrMany::One(ServiceNeed {
                name: Some("primary".into()),
                size: Some("large".into()),
                ..Default::default()
            })),
            redis: Some(OneOrMany::Many(vec![
                ServiceNeed {
                    persistent: Some(true),
                    ..Default::default()
                },
                ServiceNeed {
                    name: Some("cache".into()),
                    size: Some("small".into()),
                    ..Default::default()
                },
            ])),
            ..Default::default()
        };
        let merged = merge_needs(Some(&base), Some(&over));
        let pg = merged.pg.unwrap().into_vec();
        assert_eq!(pg.len(), 2);
        assert_eq!(pg[0].name.as_deref(), Some("primary"));
        assert_eq!(pg[0].size.as_deref(), Some("large"));
        assert_eq!(pg[1].name.as_deref(), Some("ro"));
        assert_eq!(pg[1].size.as_deref(), Some("nano"));

        let redis = merged.redis.unwrap().into_vec();
        assert_eq!(redis.len(), 2);
        assert_eq!(redis[0].name, None);
        assert_eq!(redis[0].size.as_deref(), Some("nano"));
        assert_eq!(redis[0].persistent, Some(true));
        assert_eq!(redis[1].name.as_deref(), Some("cache"));
        assert_eq!(redis[1].size.as_deref(), Some("small"));
    }

    #[test]
    fn merge_needs_handles_disk_identity_and_empty_mount_path() {
        let same_base = Needs {
            disk: Some(OneOrMany::One(DiskClaim {
                name: None,
                size: Some("10Gi".into()),
                mount_path: "/var/lib/uploads".into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let same_over = Needs {
            disk: Some(OneOrMany::One(DiskClaim {
                name: Some("uploads".into()),
                mount_path: String::new(),
                read_only: Some(true),
                ..Default::default()
            })),
            ..Default::default()
        };
        let merged = merge_needs(Some(&same_base), Some(&same_over));
        let Some(OneOrMany::One(disk)) = merged.disk else {
            panic!("expected single merged disk");
        };
        assert_eq!(disk.name.as_deref(), Some("uploads"));
        assert_eq!(disk.size.as_deref(), Some("10Gi"));
        assert_eq!(disk.mount_path, "/var/lib/uploads");
        assert_eq!(disk.read_only, Some(true));

        let distinct_over = Needs {
            disk: Some(OneOrMany::One(DiskClaim {
                name: Some("other".into()),
                size: Some("2Gi".into()),
                mount_path: "/var/lib/uploads".into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let Some(OneOrMany::Many(disks)) = merge_needs(Some(&same_base), Some(&distinct_over)).disk
        else {
            panic!("expected two distinct disk entries");
        };
        assert_eq!(disks.len(), 2);
        assert_eq!(disk_identity_name(&disks[0]), "uploads");
        assert_eq!(disk_identity_name(&disks[1]), "other");
    }

    #[test]
    fn merge_needs_handles_jetstream_streams_consume_and_flags() {
        let base = Needs {
            jetstream: Some(JetStreamNeed {
                selector: Some(BTreeMap::from([("tier".into(), "integrated".into())])),
                size: Some("nano".into()),
                dynamic_streams: false,
                streams: vec![
                    JetStreamStream {
                        name: "orders".into(),
                        subjects: vec!["app.orders.>".into()],
                        max_bytes: "1Gi".into(),
                        ..Default::default()
                    },
                    JetStreamStream {
                        name: "events".into(),
                        subjects: vec!["app.events.>".into()],
                        max_bytes: "1Gi".into(),
                        ..Default::default()
                    },
                ],
                consume: vec![JetStreamConsume {
                    from: Some("billing".into()),
                    stream: "invoices".into(),
                    durable: "reader".into(),
                    ack_wait: Some("30s".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let over = Needs {
            jetstream: Some(JetStreamNeed {
                selector: Some(BTreeMap::from([("region".into(), "eu".into())])),
                size: Some("small".into()),
                dynamic_streams: true,
                streams: vec![JetStreamStream {
                    name: "orders".into(),
                    subjects: vec!["app.orders.>".into()],
                    max_bytes: "5Gi".into(),
                    ..Default::default()
                }],
                consume: vec![
                    JetStreamConsume {
                        from: Some("billing".into()),
                        stream: "invoices".into(),
                        durable: "reader".into(),
                        ack_wait: Some("60s".into()),
                        ..Default::default()
                    },
                    JetStreamConsume {
                        from: Some("shipping".into()),
                        stream: "parcels".into(),
                        durable: "worker".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        let js = merge_needs(Some(&base), Some(&over)).jetstream.unwrap();
        assert_eq!(js.size.as_deref(), Some("small"));
        assert!(js.dynamic_streams);
        assert_eq!(
            js.selector
                .as_ref()
                .and_then(|s| s.get("tier"))
                .map(String::as_str),
            Some("integrated")
        );
        assert_eq!(
            js.selector
                .as_ref()
                .and_then(|s| s.get("region"))
                .map(String::as_str),
            Some("eu")
        );
        assert_eq!(js.streams.len(), 2);
        assert_eq!(js.streams[0].max_bytes, "5Gi");
        assert_eq!(js.streams[1].name, "events");
        assert_eq!(js.consume.len(), 2);
        assert_eq!(js.consume[0].ack_wait.as_deref(), Some("60s"));
        assert_eq!(js.consume[1].durable, "worker");

        // Omitting streams/consume inherits them from base, and dynamic_streams ORs.
        let empty_over = Needs {
            jetstream: Some(JetStreamNeed {
                size: Some("medium".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let js2 = merge_needs(Some(&base), Some(&empty_over))
            .jetstream
            .unwrap();
        assert_eq!(js2.streams.len(), 2);
        assert_eq!(js2.consume.len(), 1);
        assert!(!js2.dynamic_streams);
    }
}
