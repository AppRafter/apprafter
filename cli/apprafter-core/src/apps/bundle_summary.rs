// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The bundle overview (WI-1161): `app status`'s multi-workload summary — the CLI's
//! `print_workload_summary` (platform-cli `commands/app.rs`) — as typed facts beside the
//! composed registration read, so Desktop's normal status path carries what the CLI prints
//! and never re-derives it. One registration = one bundle of 1..N workloads = ONE
//! namespace (ADR 0062), so the whole overview costs AT MOST TWO namespace-scoped bulk
//! reads, not a broad scan or a per-row read: every `application.apprafter.io` CR in the
//! namespace (phase + effective image per workload) and every operator-rendered pod in
//! the namespace bucketed per workload by the label the operator already stamped.
//!
//! The bulk reads belong to the CLI's SUMMARY plan only ([`super::status_render_plan`] —
//! the same pure decision both clients share): no pick and more than one workload. An
//! EXACT workload pick, or a single-workload bundle read without one, is the Detail plan
//! — the picked workload's own reads answer and the overview answers
//! [`BundleSummary::NotRequested`]: a detail ask never asks a wider namespace-list
//! permission nor pays redundant reads for facts it did not request.
//!
//! The read's scope is the registration's own: the namespace comes from the registration's
//! workload refs, and a bundle whose refs do not agree on one KNOWN namespace issues NO
//! read at all — guessing would read someone else's namespace or silently lose a workload,
//! and an all-namespaces search is exactly the unsafe broad scan this summary exists to
//! avoid. For such a bundle the per-workload drill-in is the only exact view, and the
//! typed answer says so.
//!
//! Every refusal is typed and stays `Ok` — the CR facts and the pod facts are
//! INDEPENDENT, each read failing without costing the other its facts — and the three
//! states stay three: a read that answered, a read that was denied (a classified
//! [`KubeErrorKind`], never a zero), and workloads nothing reported. A successful pod
//! list with no pod of a workload is a MEASURED `0/0`; a denied pod list is unmeasured.
//! Namespace mismatch and forbidden are never rendered as `0/0`. Only a CANCELLED read
//! is this module's `Err` — cancellation propagates, never into a made-up fact.
//!
//! The pure helpers moved here from platform-cli so both clients read one copy
//! ([`bucket_pod_readiness`], [`workload_effective_image`]); the CLI's render strings
//! (`—`, the table) stay the CLI's — the words are the client's, the facts are these.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{kube_error_kind, Kube, KubeErrorKind, KubeList, KubeScope};

use super::WorkloadRef;

/// The label selector that matches every operator-rendered pod in a namespace, whatever
/// workload it belongs to — the CLI's `BUNDLE_POD_SELECTOR`.
/// `operator-rendering::make_labels` stamps `apprafter: "true"` and
/// `app.kubernetes.io/name: <cr>` on the SAME label map, and that map goes on the
/// Deployment's pod template — so one read covers the whole bundle and
/// [`bucket_pod_readiness`] splits it by workload. That is what keeps the overview at two
/// reads for N workloads rather than the four-per-workload of the detail path.
pub const BUNDLE_POD_SELECTOR: &str = "apprafter=true";

/// Pure helper — split one namespace-wide pod list into
/// `workload -> (ready, total)`, moved verbatim from platform-cli.
///
/// A pod with no `app.kubernetes.io/name` label belongs to no workload
/// this read speaks for and is dropped rather than bucketed under an
/// empty key.
pub fn bucket_pod_readiness(pods: &[Value]) -> BTreeMap<String, (usize, usize)> {
    let mut out: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for pod in pods {
        let Some(name) = pod
            .pointer("/metadata/labels/app.kubernetes.io~1name")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let ready = pod
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .is_some_and(|cs| {
                cs.iter().any(|c| {
                    c.get("type").and_then(Value::as_str) == Some("Ready")
                        && c.get("status").and_then(Value::as_str) == Some("True")
                })
            });
        let bucket = out.entry(name.to_string()).or_insert((0, 0));
        bucket.1 += 1;
        if ready {
            bucket.0 += 1;
        }
    }
    out
}

/// Pure helper — the overview's EFFECTIVE image for one workload CR, as a fact
/// (`None` when nothing reports one; each client words its own empty cell).
///
/// `status.image.tag` first: that is what the operator actually
/// deployed, with the per-environment merge already applied, and it is
/// the same field the detail block's `image:` line reads. It is absent
/// under `imagePolicy.resolve: off`, and then the DECLARED image is the
/// honest answer — the effective one, so the env override wins over
/// `base` exactly as the operator resolves it.
pub fn workload_effective_image(cr: &Value) -> Option<String> {
    cr.pointer("/status/image/tag")
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| {
            cr.pointer("/spec/environment")
                .and_then(Value::as_str)
                .and_then(|env| {
                    cr.pointer("/spec/environments")
                        .and_then(|envs| envs.get(env))
                        .and_then(|e| e.get("image"))
                        .and_then(Value::as_str)
                })
                .map(String::from)
        })
        .or_else(|| {
            cr.pointer("/spec/base/image")
                .and_then(Value::as_str)
                .map(String::from)
        })
}

/// The ONE namespace a bundle lives in (ADR 0062: one package = one registration = one
/// namespace), over the registration's own workload refs. `None` when the refs disagree
/// or any of them is UNKNOWN. Neither is a thing to average or to drop: the overview's
/// two reads are namespace-scoped, and guessing would read someone else's namespace
/// or silently lose a workload.
pub fn bundle_namespace(refs: &[WorkloadRef]) -> Option<String> {
    let mut it = refs.iter();
    let first = it.next()?.namespace.clone()?;
    it.all(|r| r.namespace.as_deref() == Some(first.as_str()))
        .then_some(first)
}

/// One bulk read's two answers inside the overview: the list answered (an empty list
/// included — a measured nothing), or it was refused and `reason` classifies the why.
/// A denial never renders as a zero: the cells it feeds stay unmeasured instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "read", rename_all = "snake_case")]
pub enum SummaryListRead {
    /// The namespace-scoped list answered — possibly empty: empty is a MEASURED fact
    /// (the selector matched nothing), never a failure.
    Listed,
    /// The list was refused or could not answer; `reason` is the classification every
    /// read gets ([`kube_error_kind`]). The OTHER read's facts are unaffected.
    Denied {
        /// The classified why.
        reason: KubeErrorKind,
    },
}

/// One pod bucket's measured counts: `ready` pods out of the workload's own `total`, as
/// the namespace-wide pod list answered. `0/0` is a real answer (the list succeeded and
/// matched no pod of this workload — scaled to zero, or nothing scheduled yet), never a
/// denial: a denied list leaves the counts off the row entirely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WorkloadPodCounts {
    /// Pods with a `Ready` condition in the kubelet's own words.
    pub ready: u32,
    /// All pods the bucket listed for this workload.
    pub total: u32,
}

/// One row of the overview: one workload the registration deploys, in the refs' order.
/// `phase` and `image` are the CR's answers — `None` when the CR list read but this
/// workload's CR is not in it (Argo CD tracks a resource the apiserver does not have:
/// mid-prune, or a failed apply) or writes no such field, and ALSO when the CR list was
/// denied; the `crs` state on the overview says which. Same rule for `pods` under the
/// `pods` state. Nothing here is invented: an unobserved cell is absent, never a zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WorkloadSummaryRow {
    /// The workload's name — the drill-in pick that reads it exactly.
    pub name: String,
    /// The CR's `status.phase`, verbatim, under the absence rule in the type docs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub phase: Option<String>,
    /// The effective image ([`workload_effective_image`]), under the same absence rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub image: Option<String>,
    /// The measured pod counts ([`WorkloadPodCounts`]), when the pod list answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub pods: Option<WorkloadPodCounts>,
}

/// The bundle overview (WI-1161): the typed answer the composed status read carries
/// beside the registration's facts. Four shapes, never folded: nothing reported, no
/// safe namespace, an overview this read was not asked for (an exact detail ask), or
/// the two bulk reads' answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "bundle", rename_all = "snake_case")]
pub enum BundleSummary {
    /// The registration reports no AppRafter workloads, so the overview has no subject.
    /// NOT read as a sync verdict: a synced registration can also track only other kinds.
    NoWorkloads,
    /// The workloads do not share one KNOWN namespace — mixed namespaces, or a ref whose
    /// namespace nothing resolved. NO overview read was issued: the two namespace-scoped
    /// reads would need a namespace guess (someone else's namespace, or a silently lost
    /// workload), and no all-namespaces search was run instead — that is the unsafe broad
    /// scan, not a scope. The per-workload drill-in is the exact view for such a bundle.
    MixedNamespaces,
    /// This read was NOT asked for the overview — the CLI's Detail plan: an exact
    /// workload pick was requested, or the registration's single workload was read
    /// exactly without one. The picked workload's own CR and pod reads answer, and NO
    /// bulk namespace list is issued: a detail ask never asks a wider (namespace-list)
    /// permission or pays redundant reads for facts it did not request. Nothing here is
    /// unmeasured ABOUT the bundle — it was simply not this read's subject.
    NotRequested,
    /// The overview read: the one namespace every workload shares, the two bulk reads'
    /// answers, and one row per workload in the refs' order.
    Read {
        /// The namespace both bulk reads were scoped to — the bundle's own (ADR 0062),
        /// never a guess.
        namespace: String,
        /// The namespace-scoped `application.apprafter.io` CR list's answer
        /// ([`SummaryListRead`]): every workload's phase and effective image ride it.
        crs: SummaryListRead,
        /// The namespace-scoped operator-pod list's answer ([`SummaryListRead`]):
        /// every workload's ready/total counts ride it.
        pods: SummaryListRead,
        /// One row per workload, in the registration's own ref order — never sorted.
        rows: Vec<WorkloadSummaryRow>,
    },
}

/// The overview read itself: at most the two namespace-scoped bulk reads over the same
/// [`Kube`] seam and the same cancellation token, for one registration's workload refs.
/// `NoWorkloads` and `MixedNamespaces` issue NO read; the `Read` arm runs the CR list
/// and the pod list INDEPENDENTLY — either refusal stays a typed [`SummaryListRead`]
/// beside the other read's facts, and only a CANCELLED read is this function's `Err`.
pub fn bundle_summary_with(
    kube: &dyn Kube,
    workloads: &[WorkloadRef],
    cancel: &CancellationToken,
) -> CoreResult<BundleSummary> {
    if workloads.is_empty() {
        return Ok(BundleSummary::NoWorkloads);
    }
    // Only an address that could name a Kubernetes object is read (the child reads' same
    // rule): a ref whose namespace nothing resolved, or whose namespace is not a DNS
    // label, is UNKNOWN for the namespace-agreement decision — such a bundle answers
    // [`BundleSummary::MixedNamespaces`] and nothing is asked of the cluster.
    let safe: Vec<WorkloadRef> = workloads
        .iter()
        .map(|r| WorkloadRef {
            namespace: r
                .namespace
                .as_deref()
                .filter(|ns| super::is_dns_label(ns))
                .map(String::from),
            name: r.name.clone(),
        })
        .collect();
    let Some(namespace) = bundle_namespace(&safe) else {
        return Ok(BundleSummary::MixedNamespaces);
    };
    // Read 1 — every AppRafter CR in the namespace: phase + effective image, keyed by
    // the CR's own name.
    let crs: Result<BTreeMap<String, Value>, KubeErrorKind> = match kube.list(
        &KubeList {
            resource: "application.apprafter.io",
            selector: "",
            scope: KubeScope::Namespace(&namespace),
        },
        cancel,
    ) {
        Ok(items) => Ok(items
            .into_iter()
            .filter_map(|cr| {
                let name = cr
                    .pointer("/metadata/name")
                    .and_then(Value::as_str)?
                    .to_string();
                Some((name, cr))
            })
            .collect()),
        Err(e @ CoreError::Cancelled) => return Err(e),
        Err(e) => Err(kube_error_kind(&e).unwrap_or(KubeErrorKind::Other)),
    };
    // Read 2 — every operator-rendered pod in the namespace, bucketed per workload.
    let pods: Result<BTreeMap<String, (usize, usize)>, KubeErrorKind> = match kube.list(
        &KubeList {
            resource: "pods",
            selector: BUNDLE_POD_SELECTOR,
            scope: KubeScope::Namespace(&namespace),
        },
        cancel,
    ) {
        Ok(items) => Ok(bucket_pod_readiness(&items)),
        Err(e @ CoreError::Cancelled) => return Err(e),
        Err(e) => Err(kube_error_kind(&e).unwrap_or(KubeErrorKind::Other)),
    };
    let rows = workloads
        .iter()
        .map(|r| {
            let cr = crs.as_ref().ok().and_then(|m| m.get(&r.name));
            WorkloadSummaryRow {
                name: r.name.clone(),
                phase: cr
                    .and_then(|c| c.pointer("/status/phase"))
                    .and_then(Value::as_str)
                    .map(String::from),
                image: cr.and_then(workload_effective_image),
                pods: pods.as_ref().ok().map(|buckets| {
                    let (ready, total) = buckets.get(&r.name).copied().unwrap_or((0, 0));
                    WorkloadPodCounts {
                        ready: ready as u32,
                        total: total as u32,
                    }
                }),
            }
        })
        .collect();
    Ok(BundleSummary::Read {
        namespace,
        crs: match crs {
            Ok(_) => SummaryListRead::Listed,
            Err(reason) => SummaryListRead::Denied { reason },
        },
        pods: match pods {
            Ok(_) => SummaryListRead::Listed,
            Err(reason) => SummaryListRead::Denied { reason },
        },
        rows,
    })
}
