// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The pure intra-bundle analysis of an `app validate` package: the four
//! consistency refusals and the workload roster, as functions over the ONE
//! JSON document `cue export . --out json` produces (WI-1127).
//!
//! This moved here from `platform-cli`'s `commands::app_validate` so the
//! Desktop evaluates the SAME ordered checks and builds the SAME roster
//! rows rather than forking the implementation. Everything in this module
//! is pure over its `serde_json::Value` input: no `cue` child is started,
//! no path is discovered, no temp workspace is laid out, and nothing
//! prints — the caller (the CLI's `app validate`, or a desktop client)
//! owns the cue run, the path discovery and the formatting. The diagnostic
//! prose is the sidecar's, verbatim, and must stay that way: an operator
//! meets the same finding on the laptop and on the Argo CD tile, and a
//! paraphrase reads as a second, unrelated problem.
//!
//! The CLI's half of the story — why the checks exist, how the document is
//! produced, what `run_validate` prints — stays in `platform-cli`'s
//! `commands::app_validate`; the render-layer twin is
//! `argocd-cue-cmp/entrypoint.sh`.

// ─────────────────────────────────────────────────────────────
// Intra-bundle consistency — the LOCAL TWIN of the render layer
// (ADR 0063 §Decision 5, subphase 2.27b)
// ─────────────────────────────────────────────────────────────
//
// ADR 0063 §Decision 5's enforcement table puts four inconsistencies on
// one row each: "cue-cmp `exit 1` + `validate`". 2.27a shipped the
// cue-cmp half (`argocd-cue-cmp/entrypoint.sh`, the block above the
// Style-A/Style-B dispatch and the `bundle_refuse` helper); this is the
// `validate` half, and it is a MIRROR rather than a reimplementation.
//
// Mirror down to the wording, deliberately. An operator meets these
// findings twice — once here, on a laptop, before committing, and once
// on an Argo CD Application tile if they commit anyway — and the second
// encounter has to read as the SAME finding. A paraphrase reads as a
// second, unrelated problem, and the reader then has two mysteries
// instead of one. So the summary lines, the detail prose, and even the
// column widths below are the entrypoint's, verbatim. The one
// deliberate difference is the closing paragraph: the sidecar says
// nothing was applied (true of a sync), this says the sidecar would
// refuse it too (true of a laptop).
//
// The promise this restores, stated plainly: before 2.27b a manifest
// the sidecar refuses validated clean locally, and the operator learned
// about it from a red tile. `validate` answering `✓ valid` for exactly
// what the cluster refuses inverts the point of having a local
// validator at all — which is why `bundle_refuse`'s own comment
// refuses to name this command until it is true.
//
// Every check here is pure over the exported JSON plus a declaration
// order: no second `cue` invocation, no cluster access. That is the
// same property ADR 0063 §Decision 5 claims for the render layer.

/// The key the checks use for an unwrapped (Style A) package, whose
/// manifest IS the package scope and so has no top-level name of its
/// own. Byte-identical to the entrypoint's, because it is printed.
pub const PACKAGE_SCOPE_KEY: &str = "(package scope)";

/// One row of the intra-bundle table — the CLI's mirror of
/// `entrypoint.sh`'s tab-separated `$bundle_rows`.
///
/// `environments` has no counterpart there: the sidecar never prints a
/// roster, so it never needs `spec.environments`. It rides along here
/// because the same filtered row set is exactly what the success roster
/// should list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleWorkload {
    /// Top-level CUE key, or [`PACKAGE_SCOPE_KEY`] when unwrapped.
    pub key: String,
    /// `metadata.namespace` — empty string when not declared.
    pub namespace: String,
    /// `metadata.name` — empty string when not declared.
    pub name: String,
    /// `spec.environment` — empty string when not declared.
    pub environment: String,
    /// `spec.environments` keys, sorted; empty when none are declared.
    pub environments: Vec<String>,
}
/// jq's `has("apiVersion") and has("kind")` on an object — the shape
/// probe both layers dispatch on. `has` is true for a declared-but-null
/// field, and `.get(..).is_some()` matches that.
fn is_k8s_shaped(v: &serde_json::Value) -> bool {
    v.is_object() && v.get("apiVersion").is_some() && v.get("kind").is_some()
}

/// jq's `tostring`: a string passes through unquoted, anything else
/// becomes its JSON text.
fn jq_tostring(v: &serde_json::Value) -> String {
    match v.as_str() {
        Some(s) => s.to_string(),
        None => v.to_string(),
    }
}

/// Follow `path` and render the leaf as jq's `… // ""` would: absent,
/// `null` and `false` all read as the empty string.
fn field_or_empty(v: &serde_json::Value, path: &[&str]) -> String {
    let mut cur = v;
    for seg in path {
        match cur.get(seg) {
            Some(next) => cur = next,
            None => return String::new(),
        }
    }
    match cur {
        serde_json::Value::Null | serde_json::Value::Bool(false) => String::new(),
        other => jq_tostring(other),
    }
}

/// Top-level keys of `doc`, sorted — the sequence both layers list a
/// bundle's workloads in.
///
/// `entrypoint.sh` applies the same rule with `jq to_entries |
/// sort_by(.key)`, and jq sorts strings by code point while a Rust
/// `String` compares by UTF-8 byte; for UTF-8 those are the same order,
/// so the two agree on any key CUE accepts.
///
/// The rule is a SORT rather than the exported document's own key order,
/// which is what both layers read until the pair was measured against
/// each other. That order is an evaluator detail: over
/// `argocd-cue-cmp/testdata/bundle-key-order/`'s four keys, cue v0.10.0
/// emits `cacheTier webTier jobsTier apiTier` and cue v0.16.0 emits
/// `cacheTier jobsTier webTier apiTier` — and the sidecar runs the cue
/// its image pins while this runs the developer's, so neither layer can
/// see what the other's cue did. Asserting either sequence is asserting
/// a coincidence, which is how the same two assertions came to pass
/// locally and fail in CI.
///
/// `serde_json` parses objects into a `BTreeMap` and so hands them over
/// sorted already; the explicit sort states the rule rather than
/// inheriting it from a map type, and would survive `preserve_order`
/// being turned on for some unrelated reason.
fn sorted_keys(doc: &serde_json::Value) -> Vec<String> {
    let Some(obj) = doc.as_object() else {
        return Vec::new();
    };
    let mut out: Vec<String> = obj.keys().cloned().collect();
    out.sort();
    out
}
/// Build one row, or `None` when the value is not a workload of THIS
/// bundle.
///
/// The filter is `apiVersion` AND `kind`, never `kind` alone — the
/// entrypoint's row-table comment argues this at length and
/// `testdata/bundle-foreign-kind/` pins it. Argo CD's own CRD is
/// `argoproj.io/v1alpha1, kind: Application`, the one foreign apiVersion
/// that collides exactly with ours, and a package may legitimately ship
/// one beside the workload it registers. Keyed on `kind` alone, such a
/// package reads as two namespaces (`argocd` is where Argo CD's
/// Applications must live) and two environments, and is refused though
/// nothing about it is inconsistent.
fn workload_row(key: &str, v: &serde_json::Value) -> Option<BundleWorkload> {
    if v.get("kind").and_then(|k| k.as_str()) != Some("Application") {
        return None;
    }
    if !v
        .get("apiVersion")
        .map(jq_tostring)
        .unwrap_or_default()
        .starts_with("apprafter.io/")
    {
        return None;
    }
    let mut environments: Vec<String> = v
        .get("spec")
        .and_then(|s| s.get("environments"))
        .and_then(|e| e.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    environments.sort();
    Some(BundleWorkload {
        key: key.to_string(),
        namespace: field_or_empty(v, &["metadata", "namespace"]),
        name: field_or_empty(v, &["metadata", "name"]),
        environment: field_or_empty(v, &["spec", "environment"]),
        environments,
    })
}

/// The bundle's workloads, sorted by top-level key ([`sorted_keys`]).
///
/// An unwrapped (Style A) package yields exactly ONE row by
/// construction, which is what keeps every single-manifest layout —
/// i.e. every manifest written before bundles existed — behaving
/// identically: all three cross-workload checks are no-ops on one row.
pub fn bundle_rows(doc: &serde_json::Value) -> Vec<BundleWorkload> {
    if is_k8s_shaped(doc) {
        return workload_row(PACKAGE_SCOPE_KEY, doc).into_iter().collect();
    }
    sorted_keys(doc)
        .iter()
        .filter_map(|k| {
            let v = doc.get(k)?;
            if !is_k8s_shaped(v) {
                return None;
            }
            workload_row(k, v)
        })
        .collect()
}

#[derive(Debug, Clone)]
struct BundleIdentity {
    key: String,
    kind: String,
    namespace: String,
    name: String,
}

fn identity_row(key: &str, v: &serde_json::Value) -> Option<BundleIdentity> {
    let kind = v.get("kind").and_then(|k| k.as_str())?;
    if !matches!(kind, "Application" | "SharedDatabase" | "SharedVolume") {
        return None;
    }
    if !v
        .get("apiVersion")
        .map(jq_tostring)
        .unwrap_or_default()
        .starts_with("apprafter.io/")
    {
        return None;
    }
    Some(BundleIdentity {
        key: key.to_string(),
        kind: kind.to_string(),
        namespace: field_or_empty(v, &["metadata", "namespace"]),
        name: field_or_empty(v, &["metadata", "name"]),
    })
}

/// All `apprafter.io/` bundle-permitted manifests (`Application`,
/// `SharedDatabase`, `SharedVolume`) checked for duplicate
/// `(kind, namespace, name)` identity in check (3).
fn identity_rows(doc: &serde_json::Value) -> Vec<BundleIdentity> {
    if is_k8s_shaped(doc) {
        return identity_row(PACKAGE_SCOPE_KEY, doc).into_iter().collect();
    }
    sorted_keys(doc)
        .iter()
        .filter_map(|k| {
            let v = doc.get(k)?;
            if !is_k8s_shaped(v) {
                return None;
            }
            identity_row(k, v)
        })
        .collect()
}

/// The named children of a package-scope manifest — check (1)'s subject.
///
/// Deliberately withOUT the `apprafter.io/` predicate `workload_row`
/// carries, and the asymmetry is the point: a foreign apiVersion+kind
/// CHILD really would ride out as a stray top-level key and be pruned in
/// silence, whoever's API group it belongs to. There the question is
/// "will this document survive the render", which is group-agnostic;
/// in the row table it is "is this a workload of this bundle", which is
/// not.
fn mixed_style_wrappers(doc: &serde_json::Value) -> Vec<String> {
    if !is_k8s_shaped(doc) {
        return Vec::new();
    }
    sorted_keys(doc)
        .into_iter()
        .filter(|k| doc.get(k).map(is_k8s_shaped).unwrap_or(false))
        .collect()
}

/// One shape for every intra-bundle refusal — the CLI's `bundle_refuse`.
///
/// The FIRST line carries the whole finding (which workloads, which
/// values they disagree on), exactly as the sidecar's does, because on
/// the Argo CD side that line is the tile and is usually all anyone
/// reads. Keeping it identical here is what lets a reader recognise the
/// tile they see later.
fn bundle_refusal(summary: &str, detail: &str) -> String {
    format!(
        "bundle is inconsistent: {summary}\n\
         \n\
         --- apprafter bundle check ---\n\
         {detail}\n\
         \n\
         The cue-cmp render sidecar runs this same check at sync time, so a\n\
         commit of this bundle would be refused there too — with nothing\n\
         applied and the resources already running left untouched."
    )
}
/// The four checks, in the entrypoint's order, first hit wins.
///
/// Order is load-bearing for (1): the Style-A/Style-B dispatch DISCARDS
/// a mixed package's named wrappers, so the row table below it cannot
/// see past a package-scope manifest — for a mixed package the table
/// takes the package-scope branch and the wrappers are invisible to it.
pub fn check_bundle_consistency(doc: &serde_json::Value) -> Option<String> {
    // (1) Style A mixed with Style B. The one inconsistency the render
    // layer is the ONLY possible place to catch: the dispatch takes the
    // Style-A branch, the named wrapper rides out as a stray top-level
    // key of the emitted document, and the apiserver PRUNES an unknown
    // top-level key without an error. The discarded manifest never
    // becomes an API object at all, so there is nothing downstream left
    // to inspect it.
    let mixed = mixed_style_wrappers(doc);
    if !mixed.is_empty() {
        let mixed = mixed.join(", ");
        return Some(bundle_refusal(
            &format!(
                "package-scope manifest mixed with named wrapper(s) {mixed} \
                 — only one layout renders, the rest are silently dropped"
            ),
            &format!(
                "This package declares a manifest at PACKAGE SCOPE (bare apiVersion /
kind / metadata / spec) and ALSO these named wrappers:

  {mixed}

Only one of the two layouts is rendered. The package-scope manifest
wins, and each named wrapper rides out as an extra top-level key inside
it — which the apiserver removes without reporting anything. The
wrapped workload would simply never appear, and nothing would say why.

Pick one layout for the whole package: either move the package-scope
apiVersion/kind/metadata/spec into a named wrapper of its own, or fold
the wrapped manifests into the package scope (only one manifest fits
there, so several wrappers means the first option)."
            ),
        ));
    }

    let rows = bundle_rows(doc);

    // (2) Divergent `metadata.namespace`.
    //
    // Divergent means TWO OR MORE DISTINCT NON-EMPTY values. An absent
    // namespace is deliberately NOT counted as a third value: Argo CD
    // fills it in from the registration's `destination.namespace`, which
    // neither layer can see, so an absent one may well resolve to the
    // same namespace its sibling declares and refusing would be a guess.
    // Check (4) reasons the opposite way, for the reason stated there —
    // the two are not inconsistent, they differ because one field has a
    // registration-level default and the other does not.
    let namespaces = distinct(
        rows.iter()
            .filter(|r| !r.namespace.is_empty())
            .map(|r| r.namespace.clone()),
    );
    if namespaces.len() > 1 {
        let pairs = join_pairs(
            rows.iter()
                .filter(|r| !r.namespace.is_empty())
                .map(|r| format!("{} -> \"{}\"", r.key, r.namespace)),
            ", ",
        );
        let lines = rows
            .iter()
            .map(|r| {
                let v = if r.namespace.is_empty() {
                    "(not declared)"
                } else {
                    &r.namespace
                };
                format!("  {:<24} metadata.namespace: {v}", r.key)
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Some(bundle_refusal(
            &format!(
                "workloads declare {} different namespaces — {pairs}",
                namespaces.len()
            ),
            &format!(
                "{lines}

One manifest package is one bundle: one registration, one namespace.
Argo CD applies every document this render emits into the single
destination namespace of the registration, so a second namespace
declared here cannot be honoured — the workload would land somewhere
nobody registered, or not at all.

Give every workload in this package the same metadata.namespace. If they
genuinely belong to different namespaces they are different bundles: put
them in separate directories and register each with its own
`apprafter app add --path`."
            ),
        ));
    }

    // (3) Duplicate identity — `(kind, namespace, name)` TOGETHER, never
    // any field alone. An Application and a SharedDatabase may share a
    // name, two resources of the same kind may share a name in different
    // namespaces, and must share a namespace to be a bundle at all; it is
    // the triple that names one Kubernetes object.
    //
    // Applies across all `apprafter.io/` kinds a bundle may declare
    // (`Application`, `SharedDatabase`, `SharedVolume`). Checks (2) and
    // (4) stay Application-only because SharedDatabase / SharedVolume do
    // not declare `spec.environment` and may legitimately omit
    // `metadata.namespace`.
    //
    // An absent namespace participates in the key as its own value: two
    // resources of the same kind that both omit it and share a name
    // resolve to one object under whatever destination namespace the
    // registration carries, the same collision.
    let mut ids: Vec<(String, Vec<String>)> = Vec::new();
    for r in &identity_rows(doc) {
        let ns = if r.namespace.is_empty() {
            "(no namespace)"
        } else {
            &r.namespace
        };
        let id = format!("{} {ns}/{}", r.kind, r.name);
        match ids.iter_mut().find(|(k, _)| *k == id) {
            Some((_, who)) => who.push(r.key.clone()),
            None => ids.push((id, vec![r.key.clone()])),
        }
    }
    let dups: Vec<&(String, Vec<String>)> = ids.iter().filter(|(_, who)| who.len() > 1).collect();
    if !dups.is_empty() {
        let lines = dups
            .iter()
            .map(|(id, who)| format!("  {:<28} declared by: {}", id, who.join(", ")))
            .collect::<Vec<_>>()
            .join("\n");
        // The entrypoint derives this by stripping the leading indent
        // off `$dup_lines` and collapsing its runs of spaces; building
        // it directly from the same parts is the same string.
        let pairs = join_pairs(
            dups.iter()
                .map(|(id, who)| format!("{id} declared by: {}", who.join(", "))),
            "; ",
        );
        return Some(bundle_refusal(
            &format!("two manifests of the same kind share one (namespace, name) — {pairs}"),
            &format!(
                "{lines}

Two CUE values, two rendered documents — but ONE object. Kubernetes
identifies each resource by (kind, namespace, name), so whichever
document is applied last overwrites the other in place. One of these
resources would never take effect, and neither the render nor the sync
would report that a choice had been made.

Rename one of them (metadata.name), or move it to a namespace of its own
— in which case it is a separate bundle and wants its own directory and
its own `apprafter app add --path`."
            ),
        ));
    }

    // (4) Divergent `spec.environment`.
    //
    // Here an ABSENT value IS counted, as its own distinct value, and
    // that is a deliberate choice rather than an inconsistency with (2).
    // An absent `spec.environment` is not "unspecified pending a
    // default", it is the BASE-ONLY deploy — a different deployment
    // semantic from `environment: "dev"`, documented as such in
    // `schemas/v1alpha1/application.cue`. Unlike a namespace there is no
    // `destination.environment` on the registration to fill it in, so
    // "declared on one workload, absent on its sibling" is a real
    // divergence the reader can act on, not a guess. Every workload
    // absent is therefore ONE distinct value, which is the normal
    // single-environment bundle and stays silent.
    let env_label = |r: &BundleWorkload| -> String {
        if r.environment.is_empty() {
            "(not declared)".to_string()
        } else {
            r.environment.clone()
        }
    };
    let environments = distinct(rows.iter().map(env_label));
    if environments.len() > 1 {
        let pairs = join_pairs(
            rows.iter().map(|r| {
                if r.environment.is_empty() {
                    format!("{} -> (not declared)", r.key)
                } else {
                    format!("{} -> \"{}\"", r.key, r.environment)
                }
            }),
            ", ",
        );
        let lines = rows
            .iter()
            .map(|r| {
                let v = if r.environment.is_empty() {
                    "(not declared — base-only deploy)"
                } else {
                    &r.environment
                };
                format!("  {:<24} spec.environment: {v}", r.key)
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Some(bundle_refusal(
            &format!(
                "workloads declare {} different environments — {pairs}",
                environments.len()
            ),
            &format!(
                "{lines}

One manifest package is one bundle: one registration, one environment.
The environment belongs to the REGISTRATION (`apprafter app add --env`),
which stamps the same value onto every document of the package — so a
per-workload spec.environment that disagrees with its siblings either
splits one bundle across two environments, or is quietly overwritten and
never takes effect.

A workload with no spec.environment deploys its base only, which is its
own environment as far as this check is concerned — so \"declared on one,
absent on the other\" counts too.

Either give every workload in this package the same spec.environment (or
drop it from all of them and select the environment at registration
time), or split them into separate directories and register each with
its own `--env`."
            ),
        ));
    }

    None
}

/// Distinct values in first-seen order — `sort -u | grep -c .` without
/// the sort, since only the COUNT is ever read from it.
fn distinct<I: IntoIterator<Item = String>>(values: I) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in values {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// Join an iterator of already-rendered pairs with `sep`.
fn join_pairs<I: IntoIterator<Item = String>>(items: I, sep: &str) -> String {
    items.into_iter().collect::<Vec<_>>().join(sep)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── sorted_keys — the one sequence both layers can hold ──

    #[test]
    fn sorted_keys_sorts_regardless_of_the_documents_own_order() {
        // The text order the export produced is irrelevant: whatever
        // sequence `cue` wrote, the rule is the sort. This is the
        // property that makes the CLI and the sidecar agree while
        // running two different cue binaries.
        let raw = r#"{
    "zeta": {"apiVersion": "apprafter.io/v1alpha1"},
    "alpha": {"apiVersion": "apprafter.io/v1alpha1"},
    "mid": {"apiVersion": "apprafter.io/v1alpha1"}
}"#;
        let doc: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert_eq!(sorted_keys(&doc), vec!["alpha", "mid", "zeta"]);
    }

    #[test]
    fn sorted_keys_agrees_with_jq_sort_by_key_on_byte_order() {
        // jq sorts strings by code point, a Rust `String` by UTF-8 byte;
        // the two coincide, and the keys that could tell them apart are
        // the ones worth pinning: digits before letters, upper before
        // lower, `-` (0x2D) before `.` (0x2E) before `_` (0x5F).
        let doc: serde_json::Value = serde_json::from_str(
            r#"{"web_a": {}, "web-a": {}, "Web": {}, "web.a": {}, "0web": {}}"#,
        )
        .unwrap();
        assert_eq!(
            sorted_keys(&doc),
            vec!["0web", "Web", "web-a", "web.a", "web_a"]
        );
    }

    #[test]
    fn sorted_keys_of_a_non_object_is_empty() {
        // Style A's document IS the manifest, so `bundle_rows` never
        // asks for its keys — but a helper that returns rows for a
        // non-object would be inventing workloads.
        assert!(sorted_keys(&serde_json::json!([1, 2, 3])).is_empty());
        assert!(sorted_keys(&serde_json::json!("string")).is_empty());
    }

    // ── the four refusals and the roster order, pure over JSON ──
    //
    // The direct shared-function check (WI-1127): each of the four
    // inconsistencies is pinned IN ISOLATION — a document whose only defect
    // is the one under test, so a regression in any single check cannot
    // hide behind another or fire a sibling instead — and the consistent
    // document pins the roster order. All pure: no `cue`, no filesystem,
    // no tempdir. The full cue-driven twin of these cases (the sidecar's
    // own fixtures) stays with the CLI's `app validate` tests.

    /// A Style-B wrapper — the shape `cue export` emits for a named
    /// workload of a bundle, agreeing on everything the four checks read
    /// unless the caller says otherwise.
    fn wrapped(name: &str, ns: &str, env: &str) -> serde_json::Value {
        serde_json::json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": { "name": name, "namespace": ns },
            "spec": { "environment": env }
        })
    }

    #[test]
    fn the_four_refusals_fire_one_at_a_time_and_the_roster_stays_sorted() {
        // (1) Style A mixed with Style B — and ONLY that: the package-scope
        // manifest itself is consistent, so this pins the mixed-layout
        // check alone, including that it wins BEFORE the row table is
        // built (a mixed package's named wrappers are invisible to it).
        let mixed = serde_json::json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": { "name": "base", "namespace": "ns" },
            "spec": { "environment": "dev" },
            "wrapped": wrapped("wrapped", "ns", "dev"),
        });
        let refusals: [(&serde_json::Value, &str); 4] = [
            (
                &mixed,
                "package-scope manifest mixed with named wrapper(s) wrapped \
                 — only one layout renders, the rest are silently dropped",
            ),
            (
                // (2) two namespaces, distinct names, one environment.
                &serde_json::json!({
                    "webOne": wrapped("web", "one", "dev"),
                    "webTwo": wrapped("web-two", "two", "dev"),
                }),
                "workloads declare 2 different namespaces \
                 — webOne -> \"one\", webTwo -> \"two\"",
            ),
            (
                // (3) one (namespace, name) declared by two keys.
                &serde_json::json!({
                    "dupOne": wrapped("demo", "ns", "dev"),
                    "dupTwo": wrapped("demo", "ns", "dev"),
                }),
                "two manifests of the same kind share one (namespace, name) \
                 — Application ns/demo declared by: dupOne, dupTwo",
            ),
            (
                // (4) two environments, one namespace, distinct names.
                &serde_json::json!({
                    "envOne": wrapped("env-one", "ns", "dev"),
                    "envTwo": wrapped("env-two", "ns", "prod"),
                }),
                "workloads declare 2 different environments \
                 — envOne -> \"dev\", envTwo -> \"prod\"",
            ),
        ];
        for (doc, needle) in refusals {
            let got = check_bundle_consistency(doc)
                .unwrap_or_else(|| panic!("the refusal '{needle}' must fire"));
            assert!(
                got.starts_with("bundle is inconsistent: "),
                "every refusal carries the sidecar's marker first; got:\n{got}"
            );
            assert!(
                got.contains(needle),
                "expected the sidecar's summary '{needle}' verbatim; got:\n{got}"
            );
        }

        // Success: four consistent workloads whose key order and whose
        // metadata.name order run OPPOSITE — sorted by top-level key is
        // the roster's order, so sorting by what is printed fails here.
        let consistent = serde_json::json!({
            "webTier":   wrapped("zulu", "keyorder", "dev"),
            "jobsTier":  wrapped("yankee", "keyorder", "dev"),
            "cacheTier": wrapped("xray", "keyorder", "dev"),
            "apiTier":   wrapped("whiskey", "keyorder", "dev"),
        });
        assert!(
            check_bundle_consistency(&consistent).is_none(),
            "four agreeing workloads are consistent and must stay silent"
        );
        let rows = bundle_rows(&consistent);
        assert_eq!(
            rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            vec!["apiTier", "cacheTier", "jobsTier", "webTier"],
            "the roster result is ordered by TOP-LEVEL KEY — the one sequence \
             no cue version gets to move"
        );
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["whiskey", "xray", "yankee", "zulu"],
            "the names run OPPOSITE to the key order on purpose: a roster sorted \
             by what it displays is a different rule and must fail here"
        );
        assert!(
            rows.iter()
                .all(|r| r.namespace == "keyorder" && r.environment == "dev"),
            "every row carries its namespace and environment facts"
        );

        // An unwrapped (Style A) document is exactly ONE row keyed
        // `(package scope)` — what keeps every cross-workload check a
        // no-op on the pre-bundle single-manifest layout.
        let style_a = serde_json::json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": { "name": "solo", "namespace": "ns" },
            "spec": { "environment": "dev" }
        });
        assert!(check_bundle_consistency(&style_a).is_none());
        let rows = bundle_rows(&style_a);
        assert_eq!(rows.len(), 1, "Style A is exactly one row");
        assert_eq!(rows[0].key, PACKAGE_SCOPE_KEY);
        assert_eq!(rows[0].name, "solo");
    }

    #[test]
    fn duplicate_shared_databases_with_different_types_are_refused() {
        let doc = serde_json::json!({
            "pgDb": {
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "SharedDatabase",
                "metadata": { "name": "atm", "namespace": "atm" },
                "spec": { "type": "pg" }
            },
            "redisDb": {
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "SharedDatabase",
                "metadata": { "name": "atm", "namespace": "atm" },
                "spec": { "type": "redis" }
            }
        });
        let got = check_bundle_consistency(&doc).expect("duplicate SharedDatabase must refuse");
        assert!(got.contains("two manifests of the same kind share one (namespace, name)"));
        assert!(got.contains("SharedDatabase atm/atm declared by: pgDb, redisDb"));
    }

    #[test]
    fn duplicate_shared_volumes_are_refused() {
        let doc = serde_json::json!({
            "volA": {
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "SharedVolume",
                "metadata": { "name": "uploads", "namespace": "atm" },
                "spec": { "size": "1Gi" }
            },
            "volB": {
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "SharedVolume",
                "metadata": { "name": "uploads", "namespace": "atm" },
                "spec": { "size": "2Gi" }
            }
        });
        let got = check_bundle_consistency(&doc).expect("duplicate SharedVolume must refuse");
        assert!(got.contains("SharedVolume atm/uploads declared by: volA, volB"));
    }

    #[test]
    fn application_and_shared_database_may_share_name_and_omit_ns_env() {
        let doc = serde_json::json!({
            "app": wrapped("atm", "atm", "prod"),
            "db": {
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "SharedDatabase",
                "metadata": { "name": "atm" },
                "spec": { "type": "pg" }
            }
        });
        assert!(
            check_bundle_consistency(&doc).is_none(),
            "distinct kinds may share a name, and SharedDatabase omitting namespace/environment must not trip checks (2) or (4)"
        );
    }
}
