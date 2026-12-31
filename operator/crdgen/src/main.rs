// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! crdgen — generate Kubernetes CRDs from the v1alpha1 CUE schemas
//! (ADR 0047). `generate` writes the operator chart's `crd-*.yaml` from
//! `schemas/v1alpha1`; `check` (Phase 2) gates CUE↔committed and
//! Rust↔CUE drift. CUE is the source of truth — this tool is only the
//! transform engine, like `cli-providers/build.rs`.

mod check;
mod cue;
mod envelope;
mod mp_check;
mod structural;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

/// An in-scope CRD: the `components.schemas` component name (also the
/// `_crdMetas` key) and the chart file stem.
struct Crd {
    component: &'static str,
    file_stem: &'static str,
}

/// Phase 1 ships Application; the other six land in Phase 3 (ADR 0047).
const CRDS: &[Crd] = &[
    Crd {
        component: "Application",
        file_stem: "crd-application",
    },
    Crd {
        component: "ServiceProvider",
        file_stem: "crd-serviceprovider",
    },
    Crd {
        component: "ResourceClaim",
        file_stem: "crd-resourceclaim",
    },
    Crd {
        component: "RetainedClaim",
        file_stem: "crd-retainedclaim",
    },
    Crd {
        component: "MigrationPlan",
        file_stem: "crd-migrationplan",
    },
    Crd {
        component: "SourceCredential",
        file_stem: "crd-sourcecredential",
    },
    Crd {
        component: "PlatformStack",
        file_stem: "crd-platformstack",
    },
    Crd {
        component: "SharedVolume",
        file_stem: "crd-sharedvolume",
    },
    Crd {
        component: "SharedDatabase",
        file_stem: "crd-shareddatabase",
    },
];

/// A rendered CRD: its CUE component name, the chart file path, the YAML
/// text (assertion A compares this to the committed file), and the CRD
/// object (assertion B compares its field set to the kube-rs derivation).
pub(crate) struct Rendered {
    pub component: &'static str,
    pub path: PathBuf,
    pub text: String,
    pub crd: Value,
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("generate") => generate(),
        Some("check") => check::check(),
        other => bail!("usage: crdgen <generate|check>; got {other:?}"),
    }
}

fn find_repo_root() -> Result<PathBuf> {
    let mut dir = std::env::current_dir()?;
    loop {
        if dir.join("cue.mod/module.cue").exists() {
            return Ok(dir);
        }
        if !dir.pop() {
            bail!("could not locate repo root (no cue.mod/module.cue above CWD)");
        }
    }
}

/// Render every in-scope CRD to its `(chart path, YAML text)`. Shared by
/// `generate` (writes them) and `check` (compares them to the committed
/// files), so both see byte-identical output.
pub(crate) fn render_all() -> Result<Vec<Rendered>> {
    let root = find_repo_root()?;
    let schemas = cue::export_schemas(&root)?;
    let metas = cue::export_crd_metas(&root)?;
    let templates = root.join("operator/charts/apprafter-operator/templates");

    let mut rendered = Vec::new();
    for crd in CRDS {
        let component = schemas
            .get(crd.component)
            .with_context(|| format!("components.schemas missing {}", crd.component))?;
        let props = component
            .get("properties")
            .and_then(Value::as_object)
            .with_context(|| format!("{} has no properties", crd.component))?;

        let meta = metas
            .get(crd.component)
            .with_context(|| format!("_crdMetas missing {}", crd.component))?;

        let spec_in = props
            .get("spec")
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object" }));
        let mut spec = structural::resolve(&spec_in, &schemas);
        // CRD-only constraints CUE deliberately keeps out of `cue vet`
        // (e.g. the image non-empty pattern) are restored here.
        if let Some(patches) = meta.get("schemaPatches").and_then(Value::as_object) {
            structural::apply_patches(&mut spec, patches)?;
        }

        // status is operator-owned: tolerate any shape the operator writes.
        let status = match props.get("status") {
            Some(s) => {
                let mut r = structural::resolve(s, &schemas);
                // Status-targeted CRD-only constraints CUE can't express
                // (e.g. the `x-kubernetes-list-type: map` SSA-merge marker on
                // `conditions` so independent field managers' conditions
                // coexist instead of overwriting). Same path mini-language as
                // the spec patches, but rooted at the `status` node. Applied
                // BEFORE the preserve-unknown wrapper so a navigate failure
                // surfaces the bad path.
                if let Some(patches) = meta.get("statusSchemaPatches").and_then(Value::as_object) {
                    structural::apply_patches(&mut r, patches)?;
                }
                if let Some(o) = r.as_object_mut() {
                    o.insert("x-kubernetes-preserve-unknown-fields".into(), json!(true));
                }
                r
            }
            None => json!({ "type": "object", "x-kubernetes-preserve-unknown-fields": true }),
        };

        let crd_obj = envelope::build_crd(meta, spec, status)?;
        let source = format!("schemas/v1alpha1 ({} via _crdMetas)", crd.component);
        let text = envelope::render(&source, &crd_obj)?;

        let path = templates.join(format!("{}.yaml", crd.file_stem));
        rendered.push(Rendered {
            component: crd.component,
            path,
            text,
            crd: crd_obj,
        });
    }
    Ok(rendered)
}

fn generate() -> Result<()> {
    for r in render_all()? {
        std::fs::write(&r.path, &r.text).with_context(|| format!("write {}", r.path.display()))?;
        eprintln!("generated {}", r.path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read a committed chart CRD by file stem (cluster-free, no `cue`).
    /// The file is a Helm template — `metadata.labels` is a single
    /// `{{- include ... }}` directive line that is not plain YAML, so drop
    /// any line containing a `{{` mustache before parsing (it never touches
    /// the `spec.versions[].schema` subtree this guard navigates).
    fn committed_crd(file_stem: &str) -> Value {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../charts/apprafter-operator/templates")
            .join(format!("{file_stem}.yaml"));
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let plain: String = text
            .lines()
            .filter(|l| !l.contains("{{"))
            .collect::<Vec<_>>()
            .join("\n");
        serde_saphyr::from_str(&plain).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
    }

    /// 2.16b walk-found: `status.lastAppliedSpec` rendered as a bare
    /// `{type: object}` is a STRUCTURAL PRUNING BOUNDARY — the status
    /// root's preserve-unknown does NOT cascade past a child that declares
    /// its own `type: object`, so the apiserver strips every key inside it
    /// and the migration baseline round-trips as `{}` (gating never fires).
    /// The `statusSchemaPatches` entry in `_crdMetas: Application` restores
    /// `x-kubernetes-preserve-unknown-fields: true` ON the node so its
    /// children survive. This guards the committed CRD without a cluster
    /// (`crd-validate` can't catch it — the CRD stays structurally valid,
    /// it just prunes).
    #[test]
    fn application_status_last_applied_spec_is_preserve_unknown() {
        let crd = committed_crd("crd-application");
        let laf = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]["status"]
            ["properties"]["lastAppliedSpec"];
        assert_eq!(
            laf["type"],
            json!("object"),
            "status.lastAppliedSpec must stay a typed object node"
        );
        assert_eq!(
            laf["x-kubernetes-preserve-unknown-fields"],
            json!(true),
            "status.lastAppliedSpec lost preserve-unknown — the apiserver \
             will prune the 2.16b migration baseline to {{}} and gating \
             never fires (re-run `just gen-crds`)"
        );
    }

    /// `status.conditions` that more than one SSA field manager writes must
    /// be a list-map keyed by `type`, or each manager's apply replaces the
    /// whole list and with it the other managers' conditions (walk-found on
    /// ResourceClaim). PlatformStack joined the set with WI-400: its
    /// `ReconcileStalled` condition has its own field manager beside
    /// `platform-controller`. The markers live only in the
    /// `statusSchemaPatches` of `schemas/crdmeta/meta.cue`, and nothing else
    /// asserts them: `crd-check` compares bytes (a dropped patch renders and
    /// commits consistently) and the structural schema is valid either way.
    /// A list-map key must also be required on every item, which `type` is
    /// only because the CUE type declares it without `?`.
    #[test]
    fn multi_manager_status_conditions_are_list_maps_keyed_by_type() {
        for stem in [
            "crd-resourceclaim",
            "crd-sharedvolume",
            "crd-shareddatabase",
            "crd-platformstack",
        ] {
            let crd = committed_crd(stem);
            let conditions = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
                ["status"]["properties"]["conditions"];
            assert_eq!(
                conditions["x-kubernetes-list-type"],
                json!("map"),
                "{stem}: status.conditions is not a list-map — two field managers would \
                 overwrite each other's conditions (schemas/crdmeta/meta.cue \
                 statusSchemaPatches, then `just gen-crds`)"
            );
            assert_eq!(
                conditions["x-kubernetes-list-map-keys"],
                json!(["type"]),
                "{stem}: status.conditions must be keyed by `type`"
            );
            let required = conditions["items"]["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                required.contains(&json!("type")),
                "{stem}: a list-map key must be required on every item: {required:?}"
            );
        }
    }

    /// 2.5 / ADR 0061: `needs.jetstream.streams[].subjects` must stay
    /// non-empty at the apiserver, same class of guard as
    /// `application_status_last_applied_spec_is_preserve_unknown` above —
    /// the CUE type deliberately omits this rule (`cue export --out
    /// openapi` can't synthesize a `default` for a non-concrete-typed
    /// `minItems:1` list), so it lives ONLY in the `schemaPatches` entry
    /// in `schemas/crdmeta/meta.cue`. Nothing else asserts it: `cue vet`
    /// never sees it, `crd-check`'s CUE↔committed compare is byte-equal
    /// either way (a dropped patch renders and commits consistently), and
    /// `crd-validate`'s ephemeral apiserver accepts an empty `subjects`
    /// list just as happily as a populated one — `minItems` narrows
    /// acceptance, it doesn't change whether the CRD itself is
    /// structurally valid. Checked under BOTH `base` and
    /// `environments[*]` because the patch needs two separate entries
    /// (`needs` is duplicated under both in the rendered schema).
    #[test]
    fn jetstream_stream_subjects_require_at_least_one_entry() {
        let crd = committed_crd("crd-application");
        let base_subjects = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
            ["spec"]["properties"]["base"]["properties"]["needs"]["properties"]["jetstream"]
            ["properties"]["streams"]["items"]["properties"]["subjects"];
        assert_eq!(
            base_subjects["minItems"],
            json!(1),
            "base.needs.jetstream.streams[].subjects lost its minItems:1 floor \
             (schemas/crdmeta/meta.cue's schemaPatches entry is missing or the \
             CRD wasn't regenerated with `just gen-crds`) — a stream with zero \
             subjects would be accepted"
        );
        let env_subjects = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
            ["spec"]["properties"]["environments"]["additionalProperties"]["properties"]["needs"]
            ["properties"]["jetstream"]["properties"]["streams"]["items"]["properties"]["subjects"];
        assert_eq!(
            env_subjects["minItems"],
            json!(1),
            "environments[*].needs.jetstream.streams[].subjects lost its \
             minItems:1 floor — the `base.…` and `environments[*].…` \
             schemaPatches entries in schemas/crdmeta/meta.cue must both be \
             present"
        );
    }

    /// 2.5 / ADR 0061 (round-5 review, I2): `crdgen`'s own field-comparison
    /// assertion (`check.rs`, `flatten_leaves`) checks `{path → kind}`
    /// between the CUE-derived CRD and the Rust types — NOT required-ness.
    /// A CUE-side relaxation (`maxBytes: string` → `maxBytes?: string`)
    /// regenerates the CRD, leaves every Rust field untouched, and passes
    /// `crd-check`'s assertions A and B either way. The
    /// `examples/applications/jetstream-app.cue` fixture doesn't catch it
    /// either — it SUPPLIES every field, so `cue vet` can't observe one of
    /// them becoming optional (verified against real `cue`: relaxing
    /// `maxBytes`, `subjects`, or `durable` to optional in the CUE type
    /// left `cue vet ./examples/...` green; dropping an enum value or
    /// renaming a field turned it red — the fixture guards tightenings and
    /// renames, not relaxations). This test is the one guard actually
    /// aimed at required-ness: it reads the generated CRD's `required`
    /// lists directly, for both `base` and `environments[*]`.
    ///
    /// Deliberately narrow — asserts only the three fields ADR 0061 §6
    /// calls out as required, not a general `{path → required}` diff
    /// against every leaf `flatten_leaves` already tracks. Generalising
    /// this into `crdgen::check`'s assertion B would extend it to all 8
    /// CRDs at once and could surface pre-existing required-ness drift
    /// anywhere in the repository — real value, but unbounded scope for
    /// this branch. Follow-up, not done here.
    #[test]
    fn jetstream_required_fields_survive_crd_generation() {
        let crd = committed_crd("crd-application");

        fn assert_jetstream_required(scope: &str, jetstream: &Value) {
            let streams_required = jetstream["properties"]["streams"]["items"]["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                streams_required.contains(&json!("maxBytes")),
                "{scope}: needs.jetstream.streams[].maxBytes dropped out of the CRD's \
                 required list — a stream without it silently claims the whole \
                 account quota, and nothing else in this repository would have \
                 caught the relaxation: {streams_required:?}"
            );

            let consume_required = jetstream["properties"]["consume"]["items"]["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for field in ["stream", "durable"] {
                assert!(
                    consume_required.contains(&json!(field)),
                    "{scope}: needs.jetstream.consume[].{field} dropped out of the \
                     CRD's required list: {consume_required:?}"
                );
            }
        }

        let base_jetstream = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
            ["spec"]["properties"]["base"]["properties"]["needs"]["properties"]["jetstream"];
        assert_jetstream_required("base", base_jetstream);

        let env_jetstream = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
            ["spec"]["properties"]["environments"]["additionalProperties"]["properties"]["needs"]
            ["properties"]["jetstream"];
        assert_jetstream_required("environments[*]", env_jetstream);
    }

    /// 2.5 / ADR 0061 §4.2/§6 (round-7 review): `streams[].name` and
    /// `consume[].durable` must be DNS-1123 labels, restored via
    /// `schemas/crdmeta/meta.cue` schemaPatches the same way `subjects`'
    /// `minItems` is above — CUE can't carry a format rule on a bare
    /// `string` (this repo's validation philosophy routes those to the
    /// CRD and the webhook instead), so this `pattern` lives ONLY in
    /// crdmeta and would vanish from the generated CRD with no other
    /// gate noticing (same class of silent loss
    /// `jetstream_required_fields_survive_crd_generation` guards for
    /// required-ness). The rule matters here specifically because the
    /// provisioner composes both names into a NATS-side identifier
    /// joined on `_` — allowing `_` in either would let two different
    /// applications compose the identical NATS name, which is exactly
    /// the gap a prior round found and ADR 0061 §4.2 depends on staying
    /// closed.
    #[test]
    fn jetstream_declared_names_require_dns_1123_pattern() {
        let crd = committed_crd("crd-application");
        const DNS_1123_PATTERN: &str = "^[a-z0-9]([-a-z0-9]*[a-z0-9])?$";

        fn assert_jetstream_name_patterns(scope: &str, jetstream: &Value) {
            let stream_name_pattern =
                &jetstream["properties"]["streams"]["items"]["properties"]["name"]["pattern"];
            assert_eq!(
                stream_name_pattern,
                &json!(DNS_1123_PATTERN),
                "{scope}: needs.jetstream.streams[].name lost its DNS-1123 pattern — \
                 a '_' in a declared stream name would let two different applications \
                 compose the identical NATS stream name (nats_stream_name)"
            );

            let durable_pattern =
                &jetstream["properties"]["consume"]["items"]["properties"]["durable"]["pattern"];
            assert_eq!(
                durable_pattern,
                &json!(DNS_1123_PATTERN),
                "{scope}: needs.jetstream.consume[].durable lost its DNS-1123 pattern — \
                 a '_' in a declared durable name would let two different applications \
                 compose the identical NATS durable name (nats_durable_name)"
            );
        }

        let base_jetstream = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
            ["spec"]["properties"]["base"]["properties"]["needs"]["properties"]["jetstream"];
        assert_jetstream_name_patterns("base", base_jetstream);

        let env_jetstream = &crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"]["properties"]
            ["spec"]["properties"]["environments"]["additionalProperties"]["properties"]["needs"]
            ["properties"]["jetstream"];
        assert_jetstream_name_patterns("environments[*]", env_jetstream);
    }
}
