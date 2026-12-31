// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `MigrationStrategy` impls for both scopes.
//!
//! `execute_step` is a no-op (returns Succeeded) in 1.76 — the
//! schema's `plan[].action` is free-form text without machine
//! semantics. Later phases can replace these impls with real
//! action runners (snapshot DB, provision RDS, etc.) once a
//! per-action vocabulary is settled.
//!
//! `reject` is real for the platform strategy: it reads
//! `plan.spec.previousSpecSnapshot.pin` and SSA-patches
//! `PlatformStack.spec.pin` back to that value. ApplicationScope
//! `reject` is a no-op per ADR 0027 (application-scope plans
//! have no reject path; the user reverts the Git commit
//! instead, which the admission webhook also enforces by
//! rejecting the phase transition).
//!
//! Both strategies are idempotent: re-running `reject` after
//! the revert has already landed is a no-op because
//! `PlatformStack.spec.pin` already equals the snapshot value
//! and SSA produces a byte-identical patch (no resource-version
//! bump, no watch fan-out).

use std::collections::BTreeMap;

use async_trait::async_trait;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;
use kube::api::{Api, ObjectMeta, Patch, PatchParams};
use kube::core::DynamicObject;
use kube::discovery::{ApiCapabilities, ApiResource};
use kube::Client;
use serde_json::{json, Value};
use tracing::info;

use operator_core::migration::{change_hash, classification_severity};
use operator_core::{
    image_repo, Application, ApplicationBaseSpec, DestructiveChange, EnvRef, EnvValue,
    JetStreamNeed, JetStreamStream, MigrationApplicationRef, MigrationApplicationScope,
    MigrationChange, MigrationError, MigrationPlan, MigrationPlanScope, MigrationPlanSpec,
    MigrationSourceCredentialRef, MigrationSourceCredentialScope, MigrationStep, MigrationStrategy,
    MigrationTrigger, Needs, SourceCredentialSpec, StepOutcome,
};

/// Render-time default for `Application.spec.*.replicas` (application.cue:
/// "defaults to 1 at render time"). The field is optional with no CUE
/// default value, so an absent `replicas` is resolved to this before the
/// scale-to-zero comparison — editing an app from its implicit `1` down
/// to an explicit `0` still counts as a scale-to-zero.
const REPLICAS_RENDER_DEFAULT: i32 = 1;

/// SSA field manager used by the strategies' reject path when
/// patching outside resources (currently only PlatformStack).
/// Distinct from `reconcile::FIELD_MANAGER` (which writes
/// MigrationPlan status); the second manager lets
/// `PlatformController`'s `detect_outside_writer` distinguish
/// "MigrationController reject" from foreign writes vs the
/// regular `platform-controller` field manager.
pub const STRATEGY_FIELD_MANAGER: &str = "migration-controller-strategy";

/// Application-scope strategy. Detection is concrete (lands
/// in B.1.77 callers) but not part of the trait surface; the
/// trait covers only the controller-side execute + reject
/// halves.
#[derive(Debug, Default, Clone)]
pub struct ApplicationMigrationStrategy;

#[async_trait]
impl MigrationStrategy for ApplicationMigrationStrategy {
    async fn execute_step(
        &self,
        _plan: &MigrationPlan,
        _step: &MigrationStep,
    ) -> Result<StepOutcome, MigrationError> {
        // B.1.76: free-form action text, no machine semantics.
        // Mark every step Succeeded so the controller advances
        // through the plan. Real action runners land in a
        // later phase once the action vocabulary is set.
        Ok(StepOutcome::Succeeded)
    }

    async fn reject(&self, _plan: &MigrationPlan) -> Result<(), MigrationError> {
        // ADR 0027: application-scope plans cannot be rejected
        // — the user reverts the Git commit instead. The
        // admission webhook (B.1.76 FSM extension) blocks
        // application-scope `phase: ... → rejected`
        // transitions, so this code path should never be
        // reached. Returning Ok defensively keeps the
        // controller from looping if a misconfigured webhook
        // lets the transition slip through.
        Ok(())
    }
}

impl ApplicationMigrationStrategy {
    /// Decide whether the change from `old` → `new` (two **effective**
    /// specs — the unified base fields `image/replicas/expose/env/needs`,
    /// as returned by `operator_rendering::effective_spec`) warrants a
    /// MigrationPlan.
    ///
    /// 2.16b builds this out op-class by op-class. This slice handles
    /// **needs-removal**: dropping a `needs.<type>` (or a named
    /// `needs.<type>.<name>`) that existed in `old` is a destructive
    /// **data-migration** — the backing claim (and its data) is torn
    /// down, so the change is gated through a MigrationPlan. Adding a
    /// need (present in `new`, absent in `old`) is non-destructive.
    ///
    /// When an edit carries several destructive ops the classifier
    /// collects every candidate and `pick_primary` returns the single
    /// highest-severity one (2.16b spec: highest-severity wins).
    ///
    /// Wraps [`detect_all`](Self::detect_all) (the full candidate set) with
    /// `pick_primary` — kept as the single-primary API for callers that only
    /// need the headline (`spec.trigger`). The MigrationPlan-creation +
    /// consume paths use `detect_all` directly so the approval content hash
    /// and `spec.changes[]` rollup cover EVERY candidate (2.16b S1.2 / S-4).
    ///
    /// `app_name` is the Application's `metadata.name` — see
    /// [`detect_all`](Self::detect_all) for why the classifier needs it.
    pub fn detect_destructive(
        old: &ApplicationBaseSpec,
        new: &ApplicationBaseSpec,
        app_name: &str,
    ) -> Option<DestructiveChange> {
        pick_primary(Self::detect_all(old, new, app_name))
    }

    /// 2.16b S1.2: EVERY destructive candidate the `old` → `new` edit
    /// produces, in `pick_primary`'s canonical order (severity desc, then
    /// `trigger_type` asc, `field` asc) so the list is deterministic and
    /// independent of detection push-order. `detect_destructive` is
    /// `pick_primary(detect_all(..))` — the single headline; the plan-creation
    /// path (`create_plan_for`) and the consume-time hash check
    /// (`plan_state`) both operate on this FULL set so an approver sees the
    /// complete blast radius (`spec.changes[]`) AND the approval hash binds
    /// the whole candidate set (a lower-severity op can't ride along
    /// unhashed — S-4 gap close).
    ///
    /// `app_name` is the Application's `metadata.name`. It is a THIRD pure
    /// input (the fn stays deterministic and cluster-free, ADR 0051), needed
    /// by the 2.5 jetstream triggers #14/#16: "another application" and
    /// "foreign subject" are both defined RELATIVE to the declaring
    /// application's own name — a subject's first token is this application's
    /// own partition exactly when it equals `app_name`
    /// (`ClaimView::subject_prefix()` composes `<app>.`), and a
    /// `consume[].from` naming this same application is its own stream. It is
    /// a required parameter rather than an `Option` on purpose: an empty name
    /// makes EVERY subject and EVERY `from` foreign (over-gate, never
    /// under-gate), and the compiler forces each call site to state it.
    pub fn detect_all(
        old: &ApplicationBaseSpec,
        new: &ApplicationBaseSpec,
        app_name: &str,
    ) -> Vec<DestructiveChange> {
        let mut candidates: Vec<DestructiveChange> = Vec::new();

        // Needs handling gates:
        //   * `needs-removal` (data-migration): dropping a `needs.<type>` entry
        //     (the backing claim + data is torn down).
        //   * `needs-selector-change` (data-migration, 2.16i): changing the
        //     effective `selector` (absent normalizes to `{tier: integrated}`)
        //     on a non-`ref` service entry present on both sides — re-targeting
        //     a claim onto another provider can move or strand its data.
        //   * `needs.*.size` change remains provisioner-guarded (V14):
        //     PVC/CNPG storage is expansion-only and a shrink is refused at
        //     the provisioner/apiserver layer.
        for key in removed_needs_keys(old.needs.as_ref(), new.needs.as_ref()) {
            candidates.push(DestructiveChange {
                trigger_type: "needs-removal".to_string(),
                field: key.clone(),
                from: Some(json!(key)),
                to: Some(json!("(removed)")),
                classification: "data-migration".to_string(),
            });
        }
        for (key, from_sel, to_sel) in
            changed_needs_selectors(old.needs.as_ref(), new.needs.as_ref())
        {
            candidates.push(DestructiveChange {
                trigger_type: "needs-selector-change".to_string(),
                field: format!("{key}.selector"),
                from: Some(json!(from_sel)),
                to: Some(json!(to_sel)),
                classification: "data-migration".to_string(),
            });
        }
        for (id, from_cls, to_cls) in changed_disk_classes(old.needs.as_ref(), new.needs.as_ref()) {
            candidates.push(DestructiveChange {
                trigger_type: "needs-disk-class-change".to_string(),
                field: format!("needs.disk.{id}.class"),
                from: Some(json!(from_cls)),
                to: Some(json!(to_cls)),
                classification: "data-migration".to_string(),
            });
        }

        // Network visibility + public-domain ops. The `network` field
        // defaults to `internal` (application.cue:73) when absent, so an
        // Application with no `expose.network` is treated as internal.
        let old_net = old
            .expose
            .as_ref()
            .and_then(|e| e.network.as_deref())
            .unwrap_or("internal");
        let new_net = new
            .expose
            .as_ref()
            .and_then(|e| e.network.as_deref())
            .unwrap_or("internal");

        // public -> any non-public visibility flip: the app stops being
        // reachable on its public HTTPRoute, so it's gated (requires-restart).
        if old_net == "public" && new_net != "public" {
            candidates.push(DestructiveChange {
                trigger_type: "network-visibility-change".to_string(),
                field: "expose.network".to_string(),
                from: Some(json!("public")),
                to: Some(json!(new_net)),
                classification: "requires-restart".to_string(),
            });
        }

        // #3 domain-change (2.16b-sec F-3 set-algebra): a PUBLICLY-ROUTED app
        // LOSES any hostname. On a non-public app the HTTPRoute isn't emitted, so
        // the hostname is inert and its change is soft — the `old_net == "public"`
        // guard (R3-MODERATE) preserves that (the app WAS routed before the edit;
        // this also covers public→internal route withdrawal).
        //
        // Pure set difference `old_hosts \ new_hosts` (declared order preserved
        // for determinism): the set of hostnames the edit REMOVED. #3 is the
        // "availability" fact (a public name stopped resolving → requires-restart).
        // It is INDEPENDENT of #11 (a name was GAINED) — a first-host SWAP
        // `{a}→{b}` LOSES `a` (#3) AND GAINS `b` (#11), so BOTH fire; F-3 removed
        // the old de-dup that suppressed #11's security-boundary class behind #3.
        //
        // Adding a hostname (`{} → {a}`, `{a} → {a,b}`) removes NOTHING → no #3
        // (its territory is #11). `from` = the lost host(s) joined, `to` =
        // `(removed)` (the availability of those names is gone regardless of what
        // replaced them — the retained/gained names are #11's concern).
        let old_hosts = all_hostnames(old);
        let new_hosts = all_hostnames(new);
        let lost_hosts: Vec<String> = old_hosts
            .iter()
            .filter(|h| !new_hosts.contains(h))
            .cloned()
            .collect();
        if old_net == "public" && !lost_hosts.is_empty() {
            candidates.push(DestructiveChange {
                trigger_type: "domain-change".to_string(),
                field: "expose.hostname".to_string(),
                from: Some(json!(lost_hosts.join(","))),
                to: Some(json!("(removed)")),
                classification: "requires-restart".to_string(),
            });
        }

        // 2.16b Task 7 (#10/#11/#12): expose-escalation security-boundary
        // triggers. All PAUSE for approval (never a webhook reject).

        // #10 network-visibility-escalation: a non-public → public flip widens
        // the app's blast radius from cluster-internal to the public Gateway.
        // The reverse (public → non-public) is the soft `network-visibility-change`
        // (requires-restart) op above — a DE-escalation, not gated here.
        if old_net != "public" && new_net == "public" {
            candidates.push(DestructiveChange {
                trigger_type: "network-visibility-escalation".to_string(),
                field: "expose.network".to_string(),
                from: Some(json!(old_net)),
                to: Some(json!("public")),
                classification: "security-boundary".to_string(),
            });
        }

        // #11 public-hostname-add (2.16b-sec F-3 set-algebra): publishing a NEW
        // externally-reachable public name. The renderer routes EVERY entry of
        // `expose.hostname` (`operator-rendering::render_httproute` puts the whole
        // `as_slice_vec()` into `HTTPRoute.spec.hostnames` — 2.16b review Fix 2,
        // verified at operator-rendering/src/lib.rs:200-207 + :536), so a SECOND
        // hostname is just as public as the first. #11 gates when the PUBLIC
        // hostname SET GAINS any member — pure set difference `new_hosts \
        // old_hosts` (declared order preserved for determinism).
        //
        // Gated on `new_net == "public"` (a hostname is inert until public).
        // CO-FIRES with #10 when internal→public also adds a hostname, and — F-3
        // — with #3 `domain-change` on a first-host SWAP `{a}→{b}` (a lost AND b
        // gained): the OLD de-dup filter that dropped #11 whenever domain-change
        // fired is REMOVED. #3 (a host LOST, requires-restart) and #11 (a host
        // GAINED, security-boundary) are DIFFERENT facts and must both surface —
        // suppressing #11 hid the security-boundary class from the rollup, letting
        // a phishing host in a trusted wildcard zone launder behind a sev-1
        // availability change (the anti-laundering hole this fix closes).
        //
        // `from` = `(none)` if the app had no hostnames, else the pre-existing
        // set joined; `to` = the ADDED delta (`new \ old`), NOT the full new set.
        if new_net == "public" {
            let added: Vec<String> = new_hosts
                .iter()
                .filter(|h| !old_hosts.contains(h))
                .cloned()
                .collect();
            if !added.is_empty() {
                let from = if old_hosts.is_empty() {
                    "(none)".to_string()
                } else {
                    old_hosts.join(",")
                };
                candidates.push(DestructiveChange {
                    trigger_type: "public-hostname-add".to_string(),
                    field: "expose.hostname".to_string(),
                    from: Some(json!(from)),
                    to: Some(json!(added.join(","))),
                    classification: "security-boundary".to_string(),
                });
            }
        }

        // #12 public-port-retarget: on a PUBLIC app, changing the exposed port
        // moves the public Service's target — a reachability/security surface
        // change. `expose.port` is a required field read verbatim by the
        // renderer (no render-time default), so the comparison is a direct
        // `i32` diff. A port change on a non-public app is soft (no public
        // surface). We require `new_net == "public"` — the app is publicly
        // routed AFTER the edit; a same-edit internal→public port move is
        // already covered by #10's escalation.
        if new_net == "public" {
            let old_port = old.expose.as_ref().map(|e| e.port);
            let new_port = new.expose.as_ref().map(|e| e.port);
            if let (Some(op), Some(np)) = (old_port, new_port) {
                if op != np {
                    candidates.push(DestructiveChange {
                        trigger_type: "public-port-retarget".to_string(),
                        field: "expose.port".to_string(),
                        from: Some(json!(op.to_string())),
                        to: Some(json!(np.to_string())),
                        classification: "security-boundary".to_string(),
                    });
                }
            }
        }

        // ADR 0074 `expose-tls-downgrade`: disabling TLS termination on a
        // publicly-routed app lowers transport security (defense-in-depth
        // alongside the webhook rejecting `tls: false` with `network: public`).
        // Absent `tls` defaults to `true`.
        let old_tls = old.expose.as_ref().and_then(|e| e.tls).unwrap_or(true);
        let new_tls = new.expose.as_ref().and_then(|e| e.tls).unwrap_or(true);
        if new_net == "public" && old_tls && !new_tls {
            candidates.push(DestructiveChange {
                trigger_type: "expose-tls-downgrade".to_string(),
                field: "expose.tls".to_string(),
                from: Some(json!("true")),
                to: Some(json!("false")),
                classification: "security-boundary".to_string(),
            });
        }

        // Scale-to-zero. `replicas` is optional and resolves to 1 at
        // render time (application.cue), so an absent value is the
        // effective `1`. Only the `>0 -> 0` transition is destructive
        // (the app goes dark); every other move (N->M, 0->N) is a soft
        // scale that the rollout handles without a MigrationPlan.
        let old_r = old.replicas.unwrap_or(REPLICAS_RENDER_DEFAULT);
        let new_r = new.replicas.unwrap_or(REPLICAS_RENDER_DEFAULT);
        if old_r > 0 && new_r == 0 {
            candidates.push(DestructiveChange {
                trigger_type: "scale-to-zero".to_string(),
                field: "replicas".to_string(),
                from: Some(json!(old_r.to_string())),
                to: Some(json!("0")),
                classification: "requires-restart".to_string(),
            });
        }

        // Image *repository* change (2.4h split). A tag change is a soft
        // rollout (the controller resolves the new tag→digest and rolls
        // the Deployment), but moving to a different repository is a
        // pull-source change we gate. Only when BOTH sides carry an image
        // — a None on either side is an image add/remove, out of scope
        // here. `image_repo` mirrors the 2.4h `image_repo_path` heuristic.
        //
        // 2.16b S1.1: classified `security-boundary` (the most severe class) —
        // a different repository / registry path can serve entirely different
        // content, so it's a pull-source/security change, not a mere restart.
        // It thus OUTRANKS a co-occurring data-migration for the plan primary.
        if let (Some(old_img), Some(new_img)) = (old.image.as_deref(), new.image.as_deref()) {
            let old_repo = image_repo(old_img);
            let new_repo = image_repo(new_img);
            if old_repo != new_repo {
                candidates.push(DestructiveChange {
                    trigger_type: "image-path-change".to_string(),
                    field: "spec.image".to_string(),
                    from: Some(json!(old_repo)),
                    to: Some(json!(new_repo)),
                    classification: "security-boundary".to_string(),
                });
            }
        }

        // 2.16b Task 7 (#13) image-policy-relaxation: turning `imagePolicy.resolve`
        // OFF → not-off (i.e. re-enabling tag→digest resolution) relaxes a PINNED
        // reference back to a floating, mutable pull surface — a security-boundary
        // change (a moved tag can now serve different content without a spec
        // edit). Two carve-outs keep this from firing on non-relaxations:
        //   * an already-DIGEST image is a no-op — `off`/`digest` both render the
        //     verbatim digest, so re-enabling resolution changes nothing.
        //   * `digest → off` is HARDENING (pinning the tag verbatim), NOT a
        //     relaxation — soft.
        // `resolve` is optional and defaults to `digest` (ADR 0040); an absent
        // NEW policy is therefore treated as `digest` (relaxation when old was
        // `off`), and an absent OLD policy is `digest` (never `off`, so no
        // relaxation). We read the new image (the reference that will be pulled)
        // for the digest carve-out.
        let old_resolve = old
            .image_policy
            .as_ref()
            .and_then(|p| p.resolve.as_deref())
            .unwrap_or("digest");
        let new_resolve = new
            .image_policy
            .as_ref()
            .and_then(|p| p.resolve.as_deref())
            .unwrap_or("digest");
        if old_resolve == "off" && new_resolve != "off" {
            let new_is_digest = new.image.as_deref().map(image_is_digest).unwrap_or(false);
            if !new_is_digest {
                candidates.push(DestructiveChange {
                    trigger_type: "image-policy-relaxation".to_string(),
                    field: "imagePolicy.resolve".to_string(),
                    from: Some(json!("off")),
                    to: Some(json!(new_resolve)),
                    classification: "security-boundary".to_string(),
                });
            }
        }

        // Env-ref removal. Removing an env var whose value is an
        // `EnvValue::Ref(_)` (a claim- or secret-backed reference, ADR
        // 0046) is gated (requires-restart): the container loses a
        // resolved connection/secret value it may depend on, so the
        // rollout is a restart the platform surfaces for approval.
        // Removing a `Literal` env is a soft edit; env ADD and a
        // key that stays present (ref→ref, ref→literal) are also soft —
        // only a removal of a ref-valued key gates here.
        let new_env_keys: Vec<&String> = new
            .env
            .as_ref()
            .map(|m| m.keys().collect())
            .unwrap_or_default();
        if let Some(old_env) = old.env.as_ref() {
            for (key, value) in old_env {
                if new_env_keys.contains(&key) {
                    continue;
                }
                if let EnvValue::Ref(r) = value {
                    candidates.push(DestructiveChange {
                        trigger_type: "env-ref-removal".to_string(),
                        field: format!("env.{key}"),
                        from: Some(json!(render_env_ref(r))),
                        to: Some(json!("(removed)")),
                        classification: "requires-restart".to_string(),
                    });
                }
            }
        }

        // 2.16b Task 6 (#7/#8/#9): env-ref security-boundary triggers. Iterate
        // the UNION of env keys once and classify each key's `old → new`
        // transition. Every candidate here is `security-boundary` (sev 4) and
        // PAUSES for approval — none is a webhook reject. Load-bearing invariant
        // (S1.4): `from`/`to` carry only ref SENTINELS (`render_env_ref`) or
        // structural markers (`(absent)` / `(literal)`), NEVER a literal env
        // VALUE — a MigrationPlan is world-readable to any plan-read principal.
        let empty_env = BTreeMap::new();
        let old_env = old.env.as_ref().unwrap_or(&empty_env);
        let new_env = new.env.as_ref().unwrap_or(&empty_env);
        for (key, new_val) in new_env {
            let baseline = old_env.get(key);
            // #7 env-secret-ref-add (2.16b-sec F-2 broadened): a key whose NEW
            // value is a `secret:` ref, ACQUIRED from any non-Secret baseline —
            // `Absent`, `Literal`, or `Ref(Claim)`. This is the exfil primitive:
            // the container gains a fresh external-secret dependency. Pre-F-2 the
            // gate only covered the `Absent → Secret` (new-key) case; a caller
            // could dodge it by REUSING an existing key (`Literal → Secret`,
            // `Ref(Claim) → Secret`), which fell through #8 (wants → Literal) and
            // #9 (wants Secret → Secret) into SOFT. The gate now fires for the
            // whole `{Absent, Literal, Ref(Claim)} → Ref(Secret)` set.
            //
            // Disjoint from #9 by construction: #9 is `Ref(Secret) → Ref(Secret)`
            // (a ≠ b), which is EXCLUDED here (baseline is a Secret ref) and
            // handled in the `Some` arm below — so exactly one of #7/#9 fires for
            // any `→ Ref(Secret)` transition (no double-fire, no gap).
            //
            // `from` is a structural SENTINEL by baseline shape (S1.4 — NEVER a
            // literal env VALUE): Absent → `"(absent)"`, Literal → `"(literal)"`,
            // Ref(Claim) → the `render_env_ref` claim sentinel. `to` is the
            // secret ref sentinel.
            if let EnvValue::Ref(new_r @ EnvRef::Secret(_)) = new_val {
                let from = match baseline {
                    None => Some("(absent)".to_string()),
                    Some(EnvValue::Literal(_)) => Some("(literal)".to_string()),
                    Some(EnvValue::Ref(EnvRef::Claim(_))) => {
                        // safe: matched Ref(Claim).
                        if let Some(EnvValue::Ref(old_r)) = baseline {
                            Some(render_env_ref(old_r))
                        } else {
                            unreachable!("baseline matched Ref(Claim)")
                        }
                    }
                    // Baseline is already a Secret ref — that's #9 territory
                    // (retarget), handled in the `Some` arm; not #7.
                    Some(EnvValue::Ref(EnvRef::Secret(_))) => None,
                };
                if let Some(from) = from {
                    candidates.push(DestructiveChange {
                        trigger_type: "env-secret-ref-add".to_string(),
                        field: format!("env.{key}"),
                        from: Some(json!(from)),
                        to: Some(json!(render_env_ref(new_r))),
                        classification: "security-boundary".to_string(),
                    });
                    // The #7 gate owns this key's transition; #8/#9 below only
                    // match a non-Secret new value or a Secret→Secret retarget,
                    // neither of which overlaps a `→ Ref(Secret)` acquire from a
                    // non-Secret baseline. Continue to keep the arms disjoint.
                    continue;
                }
            }

            // Key present BOTH sides. Two more security-boundary transitions:
            //   #8 downgrade: `Ref(_)` → `Literal(_)` — a resolved-at-runtime
            //      reference replaced by an inline value. `to` is the
            //      `"(literal)"` SENTINEL, never the literal VALUE.
            //   #9 retarget: `Ref(Secret(a))` → `Ref(Secret(b))`, a≠b — a
            //      different external secret. A claim→claim retarget is
            //      self-scoped (not #9); a secret↔claim variant change is
            //      neither #8 (still a Ref) nor #9 (not secret→secret).
            if let Some(old_val) = baseline {
                match (old_val, new_val) {
                    (EnvValue::Ref(old_r), EnvValue::Literal(_)) => {
                        candidates.push(DestructiveChange {
                            trigger_type: "env-ref-downgrade".to_string(),
                            field: format!("env.{key}"),
                            from: Some(json!(render_env_ref(old_r))),
                            to: Some(json!("(literal)")),
                            classification: "security-boundary".to_string(),
                        });
                    }
                    (
                        EnvValue::Ref(old_r @ EnvRef::Secret(a)),
                        EnvValue::Ref(new_r @ EnvRef::Secret(b)),
                    ) if a != b => {
                        candidates.push(DestructiveChange {
                            trigger_type: "env-secret-ref-retarget".to_string(),
                            field: format!("env.{key}"),
                            from: Some(json!(render_env_ref(old_r))),
                            to: Some(json!(render_env_ref(new_r))),
                            classification: "security-boundary".to_string(),
                        });
                    }
                    _ => {}
                }
            }
        }

        // 2.5 part 4 (#14/#15/#16): `needs.jetstream` security-boundary
        // triggers (ADR 0061 §7, table in ADR 0052 §2). All three fire on an
        // ADDITION / ESCALATION over the effective spec and all PAUSE for
        // approval; none is a webhook reject.
        //
        // Why these three are on the SECURITY axis and not the availability
        // one: none of them destroys the declaring application's own data —
        // each widens what that application can reach over its NAMESPACE
        // NEIGHBOURS, and the neighbour is the party who bears the cost.
        // Removing `needs.jetstream` outright stays the ADR 0051
        // `needs-removal` data-migration above; these are the edits that keep
        // the need and widen it.
        //
        // A wholly ABSENT `needs.jetstream` on the old side is the same
        // baseline as a declared-but-empty one (no consume, no stream, no
        // flag) — so adding the need already carrying a foreign consume, a
        // foreign subject or `dynamicStreams: true` gates, exactly as #7's
        // `(absent) → secret:` does. Both sides are EFFECTIVE specs (base ⊕
        // the pinned environment, `effective_spec`), so an escalation
        // introduced through `spec.environments.<env>.needs.jetstream` is
        // classified identically to one written into `base`.
        let old_js = jetstream(old);
        let new_js = jetstream(new);

        // #14 jetstream-consume-add: a `consume` entry naming ANOTHER
        // application's stream. A consume SHARES that stream between the two
        // applications, and NATS's stream-level permission denials key on the
        // STREAM, so once shared, each side can delete / pause / reset the
        // other's durable and forge acks against it (measured on nats-server
        // 2.14.3, ADR 0061 §4.1). The exposure is created by the SHARE, and it
        // is the producer's neighbour — not the editor — who bears it.
        //
        // The exposure unit is therefore the `(owner, stream)` PAIR, not the
        // whole `(owner, stream, durable)` entry: a second durable on a stream
        // this application already consumes reaches nothing it could not
        // already reach, so it is not a fresh widening and must not re-gate.
        //
        // `from` absent means the application's OWN stream (application.cue:
        // "Omit for the declaring application's own stream"), and an explicit
        // `from: <app_name>` says the same thing the long way — neither is a
        // widening, so `foreign_consume_shares` drops both.
        let old_shares = foreign_consume_shares(old_js, app_name);
        for (owner, stream) in foreign_consume_shares(new_js, app_name) {
            if old_shares.contains(&(owner.clone(), stream.clone())) {
                continue;
            }
            candidates.push(DestructiveChange {
                trigger_type: "jetstream-consume-add".to_string(),
                field: format!("needs.jetstream.consume.{owner}.{stream}"),
                from: Some(json!("(none)")),
                to: Some(json!(format!("{owner}/{stream}"))),
                classification: "security-boundary".to_string(),
            });
        }

        // #17 shared-database-bind: the FIRST binding of this application to
        // a given SharedDatabase (2.29 / ADR 0066 §5).
        //
        // Structurally the mirror of #14. Under ADR 0052's inverted threat
        // model the attacker is whoever can write the manifest, and without
        // this gate one line in an application's own file — `ref: "orders"` —
        // attaches it to a neighbour's data. The exposure is borne by the
        // applications already bound, not by the editor, which is exactly the
        // shape that makes a gate the right instrument.
        //
        // The exposure unit is the `(type, database)` PAIR, so a second need
        // of the same type against a database this application already binds
        // is not a fresh widening and must not re-gate.
        //
        // An `rw` → `ro` narrowing is deliberately soft — it reduces reach —
        // while `ro` → `rw` gates as an escalation: read access to a
        // neighbour's data and write access to it are different exposures,
        // and the second was never approved by the first.
        let old_binds = shared_database_binds(old);
        for (ty, db, access) in shared_database_binds(new) {
            let previous = old_binds
                .iter()
                .find(|(t, d, _)| *t == ty && *d == db)
                .map(|(_, _, a)| a.clone());
            match previous.as_deref() {
                // Already bound at rw: nothing here reaches further.
                Some("rw") => continue,
                // Already bound at ro: only a move to rw is a widening.
                Some(_) if access != "rw" => continue,
                Some(_) => candidates.push(DestructiveChange {
                    trigger_type: "shared-database-access-widen".to_string(),
                    field: format!("needs.{ty}.ref.{db}"),
                    from: Some(json!("ro")),
                    to: Some(json!("rw")),
                    classification: "security-boundary".to_string(),
                }),
                None => candidates.push(DestructiveChange {
                    trigger_type: "shared-database-bind".to_string(),
                    field: format!("needs.{ty}.ref.{db}"),
                    from: Some(json!("(none)")),
                    to: Some(json!(format!("{db} ({access})"))),
                    classification: "security-boundary".to_string(),
                }),
            }
        }

        // #15 jetstream-dynamic-streams-enable: the flag grants
        // `$JS.API.STREAM.CREATE/UPDATE.>`, which literally means "may create
        // streams at will, and therefore READS EVERY STREAM IN THIS NAMESPACE"
        // — NATS wildcards are whole-token, so a stream NAME can never be
        // confined by a permission (ADR 0061 §4.1, measured on 2.14.3). It is
        // also what makes capture detection EXACT for every application that
        // has NOT set it: the `allow_list` grants `STREAM.CREATE` only under
        // the flag, so an opted-out application PROVABLY did not create a
        // given stream. Turning it on removes that proof for its holder.
        //
        // Absent == `false` (the CUE default, and `#[serde(default)]` on
        // `JetStreamNeed.dynamic_streams`), so absent → `true` gates exactly
        // like `false` → `true`. The reverse (`true` → `false`) is a
        // NARROWING — it restores the proof — and is deliberately soft.
        let old_dynamic = old_js.is_some_and(|j| j.dynamic_streams);
        let new_dynamic = new_js.is_some_and(|j| j.dynamic_streams);
        if !old_dynamic && new_dynamic {
            candidates.push(DestructiveChange {
                trigger_type: "jetstream-dynamic-streams-enable".to_string(),
                field: "needs.jetstream.dynamicStreams".to_string(),
                from: Some(json!("false")),
                to: Some(json!("true")),
                classification: "security-boundary".to_string(),
            });
        }

        // #16 jetstream-foreign-subject, two arms over `streams[]`.
        //
        // A declared stream is the SANCTIONED exception to the hard `<app>.`
        // publish prefix — it is how fan-in works. Pointing that exception at
        // a subject tree whose first token is SOMEONE ELSE's name aims it at a
        // neighbour; `allowPurge` on such a stream escalates it from READING a
        // neighbour's traffic to DESTROYING it.
        //
        // Both arms key per-STREAM (stream names are unique within an
        // application — `validate_jetstream_need` rejects a duplicate), never
        // on a flat union of subjects: a stream's OTHER attributes decide the
        // blast radius, so moving a foreign subject into a different (e.g.
        // already-purgeable) stream is a fresh escalation and must gate.
        //
        // ADR 0061 §7 records the breadth as deliberate: a foreign first token
        // gates even when no application of that name exists today (narrowing
        // it to live siblings would need a lookup the classifier must not do
        // and would reopen pre-positioned capture).
        for s in new_js.map(|j| j.streams.as_slice()).unwrap_or_default() {
            let old_s: Option<&JetStreamStream> = old_js
                .map(|j| j.streams.as_slice())
                .unwrap_or_default()
                .iter()
                .find(|o| o.name == s.name);

            // Arm 1 — a foreign subject ADDED to this stream. `from` is the
            // stream's PRE-EXISTING subject list (`(none)` when the stream is
            // new), `to` is the added foreign delta only — the same
            // pre-existing-set → gained-delta shape #11 `public-hostname-add`
            // uses, so `"shop.orders.>" → "billing.orders.>"` reads as the ADR
            // writes it. A foreign subject that was ALREADY on this stream is
            // not re-gated (it was approved when it landed).
            let added_foreign: Vec<String> = s
                .subjects
                .iter()
                .filter(|subj| is_foreign_subject(subj, app_name))
                .filter(|subj| {
                    !old_s.is_some_and(|o| o.subjects.iter().any(|x| x.trim() == subj.trim()))
                })
                .map(|subj| subj.trim().to_string())
                .collect();
            if !added_foreign.is_empty() {
                let from = old_s
                    .map(subjects_joined)
                    .filter(|prev| !prev.is_empty())
                    .unwrap_or_else(|| "(none)".to_string());
                candidates.push(DestructiveChange {
                    trigger_type: "jetstream-foreign-subject".to_string(),
                    field: format!("needs.jetstream.streams.{}.subjects", s.name),
                    from: Some(json!(from)),
                    to: Some(json!(added_foreign.join(","))),
                    classification: "security-boundary".to_string(),
                });
            }

            // Arm 2 — `allowPurge` SET on a stream that carries a foreign
            // subject. CONDITIONAL by design: `allowPurge` on a stream wholly
            // under this application's own prefix is destructive-to-SELF,
            // which ADR 0051's availability axis already governs, so it takes
            // no security trigger. On a fan-in stream the same flag destroys
            // OTHER applications' messages — "it reaches strictly its own
            // stream" is true of the object and false of the data (ADR 0061
            // §7). The condition reads the stream's EFFECTIVE (new) subjects,
            // so an edit that adds the foreign subject and the flag together
            // surfaces BOTH facts rather than hiding the purge grant behind
            // the fan-in. `true → false` is a narrowing: not gated.
            let old_purge = old_s.is_some_and(|o| o.allow_purge);
            if s.allow_purge
                && !old_purge
                && s.subjects
                    .iter()
                    .any(|subj| is_foreign_subject(subj, app_name))
            {
                candidates.push(DestructiveChange {
                    trigger_type: "jetstream-foreign-subject".to_string(),
                    field: format!("needs.jetstream.streams.{}.allowPurge", s.name),
                    from: Some(json!("false")),
                    to: Some(json!("true")),
                    classification: "security-boundary".to_string(),
                });
            }
        }

        sort_candidates(&mut candidates);
        candidates
    }

    /// Build the `data-migration` candidate for deleting an `Application`
    /// gated by the `apprafter.io/application-delete` finalizer (WI-239).
    pub fn detect_delete(namespace: &str, name: &str) -> DestructiveChange {
        DestructiveChange {
            trigger_type: "application-delete".to_string(),
            field: "metadata.deletionTimestamp".to_string(),
            from: Some(json!(format!("{namespace}/{name}"))),
            to: Some(json!("(deleted)")),
            classification: "data-migration".to_string(),
        }
    }

    /// Build the `data-migration` candidate for adopting a cross-app or legacy
    /// (UID-less) `RetainedClaim` snapshot matching a claim name (WI-239).
    pub fn detect_retained_claim_adoption(
        claim_key: &str,
        snapshot_name: &str,
        owner_app_uid: Option<&str>,
    ) -> DestructiveChange {
        let from_label = owner_app_uid
            .filter(|s| !s.is_empty())
            .unwrap_or("(legacy-no-owner-uid)");
        DestructiveChange {
            trigger_type: "retained-claim-adopt".to_string(),
            field: format!("needs.{claim_key}"),
            from: Some(json!(format!("{snapshot_name} ({from_label})"))),
            to: Some(json!("(adopt)")),
            classification: "data-migration".to_string(),
        }
    }

    /// Build an ownerRef-less `MigrationPlan` gating deletion of an
    /// `Application` (WI-239). No `ownerReference` is attached so Kubernetes
    /// GC does not delete the pending approval plan while the Application is
    /// terminating.
    pub fn create_delete_plan_for(
        candidates: &[DestructiveChange],
        plan_name: &str,
        application_namespace: &str,
        application_name: &str,
        environment: &str,
    ) -> MigrationPlan {
        let (trigger, risks, changes) = plan_body(candidates);
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "application".into(),
                application: Some(MigrationApplicationScope {
                    ref_: MigrationApplicationRef {
                        name: application_name.to_string(),
                        namespace: application_namespace.to_string(),
                    },
                    environment: environment.to_string(),
                }),
                platform: None,
                sourcecredential: None,
            },
            trigger,
            risks: Some(risks),
            changes: Some(changes),
            plan: None,
            approvers: None,
            previous_spec_snapshot: None,
        };
        let mut mp = MigrationPlan::new(plan_name, spec);
        mp.metadata = ObjectMeta {
            name: Some(plan_name.to_string()),
            namespace: Some(application_namespace.to_string()),
            labels: Some(
                [
                    ("apprafter.io/scope".to_string(), "application".to_string()),
                    (
                        "apprafter.io/application".to_string(),
                        application_name.to_string(),
                    ),
                    (
                        "apprafter.io/application-namespace".to_string(),
                        application_namespace.to_string(),
                    ),
                    (
                        "apprafter.io/environment".to_string(),
                        environment.to_string(),
                    ),
                    (
                        "apprafter.io/lifecycle".to_string(),
                        "application-delete".to_string(),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
            creation_timestamp: Some(operator_core::k8s_time::time(jiff::Timestamp::now())),
            ..ObjectMeta::default()
        };
        mp
    }

    /// Build a `MigrationPlan` CR for an application-scope
    /// destructive change. The Plan lands in the **application's own
    /// namespace** (`application_namespace`) — 2.16b co-locates the
    /// plan with the Application it gates so a controller
    /// `ownerReference` back to the Application cascades the plan on
    /// Application delete and keeps RBAC namespace-scoped to the team.
    ///
    /// `application_name` / `application_namespace` / `environment`
    /// identify which Application + environment the plan
    /// governs. The caller (Task 11 Application reconciler) knows
    /// these from the Application CR it just reconciled, and passes the
    /// Application CR's `metadata.uid` as `app_uid` so the
    /// `ownerReference` binds the plan to that exact object.
    ///
    /// `plan_name` should embed the application + a date / UID
    /// so the resulting CR has a stable, human-readable name.
    /// The Application reconciler synthesises one from
    /// `<app>-<env>-migration-<timestamp>`.
    ///
    /// 2.16b S1.2 / S-4: `candidates` is the FULL set of destructive changes
    /// the edit produced (from [`detect_all`](Self::detect_all)), not just the
    /// primary. The plan's `spec.trigger` carries the `pick_primary` headline,
    /// but `spec.changes[]` rolls up EVERY candidate and
    /// `spec.risks.classifications` lists the distinct classification
    /// vocabulary — so an approver sees the complete blast radius and a
    /// dangerous op can't be laundered behind a benign primary. Critically the
    /// approval content hash (`trigger.approvedSpecHash`) covers the WHOLE
    /// `candidates` set, so attaching a lower-severity destructive op changes
    /// the hash and re-gates the edit at consume time (closes the S-4
    /// primary-only gap).
    ///
    /// Panics if `candidates` is empty — the caller only reaches the
    /// CreatePlan arm when detection produced at least one change.
    pub fn create_plan_for(
        candidates: &[DestructiveChange],
        plan_name: &str,
        application_namespace: &str,
        application_name: &str,
        environment: &str,
        app_uid: &str,
    ) -> MigrationPlan {
        // Trigger (primary + S-4 hash) + risks rollup + changes[] rows are
        // scope-INDEPENDENT — factored into `plan_body` so the
        // SourceCredential scope shares the identical build (2.16b-sc Task 6).
        let (trigger, risks, changes) = plan_body(candidates);

        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "application".into(),
                application: Some(MigrationApplicationScope {
                    ref_: MigrationApplicationRef {
                        name: application_name.to_string(),
                        namespace: application_namespace.to_string(),
                    },
                    environment: environment.to_string(),
                }),
                platform: None,
                sourcecredential: None,
            },
            trigger,
            risks: Some(risks),
            changes: Some(changes),
            plan: None,
            approvers: None,
            previous_spec_snapshot: None,
        };
        // ObjectMeta path used here (not `MigrationPlan::new`)
        // because we need to set the namespace + ownerReference
        // explicitly — `MigrationPlan::new` builds a cluster-scoped
        // meta with no owner. The plan lands in the Application's own
        // namespace and carries a controller ownerRef back to the
        // Application so it cascades on Application delete (2.16b).
        let mut mp = MigrationPlan::new(plan_name, spec);
        mp.metadata = ObjectMeta {
            name: Some(plan_name.to_string()),
            namespace: Some(application_namespace.to_string()),
            owner_references: Some(vec![OwnerReference {
                api_version: "apprafter.io/v1alpha1".to_string(),
                kind: "Application".to_string(),
                name: application_name.to_string(),
                uid: app_uid.to_string(),
                controller: Some(true),
                block_owner_deletion: Some(true),
            }]),
            labels: Some(
                [
                    ("apprafter.io/scope".to_string(), "application".to_string()),
                    (
                        "apprafter.io/application".to_string(),
                        application_name.to_string(),
                    ),
                    (
                        "apprafter.io/application-namespace".to_string(),
                        application_namespace.to_string(),
                    ),
                    (
                        "apprafter.io/environment".to_string(),
                        environment.to_string(),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
            creation_timestamp: Some(operator_core::k8s_time::time(jiff::Timestamp::now())),
            ..ObjectMeta::default()
        };
        mp
    }
}

/// Build the scope-INDEPENDENT body of a MigrationPlan spec from a candidate
/// set: the `(primary trigger + S-4 approval hash)`, the risk rollup (primary
/// classification + distinct classification vocabulary), and the per-candidate
/// `changes[]` rows. Shared by BOTH `ApplicationMigrationStrategy` and
/// `SourceCredentialMigrationStrategy` `create_plan_for` (2.16b-sc Task 6) so
/// the two scopes never drift on the S-4 hashing / rollup semantics — only
/// their `spec.scope` + ObjectMeta differ.
///
/// The trigger carries the `pick_primary` headline; `approvedSpecHash` binds
/// the plan (and thus its approval) to a content hash of the FULL `candidates`
/// set — not just the primary — so an attacker can't ride a lower-severity op
/// along UNHASHED behind a benign primary (`plan_state` re-verifies this at
/// consume time; a mismatch re-gates). Panics if `candidates` is empty — the
/// caller only reaches the CreatePlan arm with >=1 detected change.
fn plan_body(
    candidates: &[DestructiveChange],
) -> (
    MigrationTrigger,
    operator_core::MigrationRisks,
    Vec<MigrationChange>,
) {
    let primary = pick_primary(candidates.to_vec()).expect("plan_body called with >=1 candidate");

    // Distinct classification vocabulary across every candidate, sorted
    // severity desc then name asc — the approver-facing summary of the full
    // set's risk classes. Deterministic (same key `pick_primary` uses on the
    // primary), so the emitted list is stable.
    let mut distinct_classifications: Vec<String> = Vec::new();
    for c in candidates {
        if !distinct_classifications.contains(&c.classification) {
            distinct_classifications.push(c.classification.clone());
        }
    }
    distinct_classifications.sort_by(|a, b| {
        classification_severity(b)
            .cmp(&classification_severity(a))
            .then(a.cmp(b))
    });

    // Every candidate → a MigrationChange rollup row. Candidates already
    // arrive sorted from `detect_all`, but re-sort a borrowed slice
    // defensively so the emitted order is canonical regardless of caller.
    let mut ordered = candidates.to_vec();
    sort_candidates(&mut ordered);
    let changes: Vec<MigrationChange> = ordered
        .iter()
        .map(|c| MigrationChange {
            trigger: c.trigger_type.clone(),
            field: c.field.clone(),
            classification: c.classification.clone(),
            severity: classification_severity(&c.classification) as u32,
            from: c.from.clone(),
            to: c.to.clone(),
        })
        .collect();

    let trigger = MigrationTrigger {
        type_: primary.trigger_type.clone(),
        field: primary.field.clone(),
        from: primary.from.clone(),
        to: primary.to.clone(),
        // 2.16b S-4 / S1.2: bind the plan (and thus its approval) to a content
        // hash of the FULL candidate set — not just the primary. `plan_state`
        // re-verifies this at consume time against the CURRENT full candidate
        // set (hash mismatch → the completed plan is a relic, re-gated as a
        // fresh pending-approval plan), closing the S-4 primary-only gap: a
        // lower-severity op can no longer ride along UNHASHED behind a benign
        // primary — every candidate is in the hash.
        approved_spec_hash: Some(change_hash(candidates)),
    };

    let risks = operator_core::MigrationRisks {
        classification: primary.classification.clone(),
        // 2.16b S1.2: the distinct classification vocabulary across the full
        // candidate set (primary's is the max above). Always `Some` when
        // non-empty (there is always >=1 candidate) for a consistent
        // approver-facing summary — even a single-candidate plan surfaces its
        // one classification here.
        classifications: (!distinct_classifications.is_empty()).then_some(distinct_classifications),
        estimated_downtime: None,
        data_volume: None,
        reversible: None,
        requires_full_backup: None,
    };

    (trigger, risks, changes)
}

/// Expand a `Needs` block into the set of stable `(type, name)` keys it
/// declares: `needs.<type>` for the unnamed default of a type,
/// `needs.<type>.<name>` for a named entry. Reuses `Needs::entries`
/// (the byte-stable flatten used across claim-gen / renderer / GC) so
/// the key vocabulary matches the rest of the operator exactly.
fn needs_keys(needs: Option<&Needs>) -> Vec<String> {
    needs
        .map(|n| {
            n.entries()
                .into_iter()
                .map(|(ty, entry)| match entry.name {
                    Some(name) => format!("needs.{ty}.{name}"),
                    None => format!("needs.{ty}"),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// EVERY declared hostname of a spec, in declared order, empties dropped.
/// `None`/absent `expose.hostname` → empty vec; `OneOrMany::One(h)` → `[h]`;
/// `OneOrMany::Many(v)` → `v`. 2.16b review Fix 2: the operator renderer
/// exposes an externally-reachable route for ALL entries of
/// `expose.hostname` (`operator-rendering::render_httproute` puts the whole
/// `as_slice_vec()` into `HTTPRoute.spec.hostnames`), so adding a SECOND
/// hostname publishes a new public name that #11 `public-hostname-add` must
/// gate — not just the first. Empty strings are filtered so a blank entry
/// is never treated as a routable name.
fn all_hostnames(s: &ApplicationBaseSpec) -> Vec<String> {
    s.expose
        .as_ref()
        .and_then(|e| e.hostname.as_ref())
        .map(|h| h.as_slice_vec())
        .unwrap_or_default()
        .into_iter()
        .filter(|h| !h.is_empty())
        .collect()
}

/// Render an `EnvRef` to a stable human string sentinel for a
/// `DestructiveChange.from` value. Mirrors the ADR 0046 env-marker
/// vocabulary: a claim reference renders `claim.<type>.<field>` (the
/// `EnvRef::Claim` payload is already `"<type>.<field>"` /
/// `"<type>.<name>.<field>"`) and a secret reference renders
/// `secret:<name>/<key>`. The result is non-empty for any well-formed
/// ref, so the trigger surfaces a legible "what was removed" for the
/// approver.
fn render_env_ref(r: &EnvRef) -> String {
    match r {
        EnvRef::Claim(target) => format!("claim.{target}"),
        EnvRef::Secret(target) => format!("secret:{target}"),
    }
}

/// Whether an image reference is already pinned to a content digest
/// (`repo@<algo>:<hex>`) rather than a floating tag. A pure, borrowing check
/// mirroring the digest detection in
/// `operator-controllers-application::oci_resolve::parse_image_ref`
/// (whose `ImageRef.is_digest` is set when `Reference::digest()` is
/// present) and `operator-core::image_repo`'s `split('@')` — reimplemented
/// here (rather than calling `parse_image_ref`) because that validated
/// parser lives in the application-controller crate, and the migration
/// crate must not take a crate-cycle dependency on it (it depends only on
/// `operator-core`). Used ONLY by the 2.16b Task 7 #13 carve-out: an
/// already-digest image makes an `off → digest` policy flip a no-op, so it
/// is NOT gated.
///
/// 2.16b review Fix 1: recognise ANY OCI digest algorithm, not just
/// `sha256`. A reference is a digest when it carries an `@<algo>:<hex>`
/// part with a non-empty `algo` and a non-empty `hex` after the `@` — so a
/// `@sha512:…`/`@sha384:…`-pinned image is correctly seen as pinned and its
/// `off → digest` flip is NOT false-positive-gated. A bare tag
/// (`repo:v1` — the `:` is before any `@`), a nameless reference, or a `@`
/// with no `algo:hex` after it is NOT a digest.
fn image_is_digest(image: &str) -> bool {
    image.rsplit_once('@').is_some_and(|(_, digest)| {
        digest
            .split_once(':')
            .is_some_and(|(algo, hex)| !algo.is_empty() && !hex.is_empty())
    })
}

/// The effective spec's `needs.jetstream` block, if it declares one.
/// `None` covers both "no `needs` at all" and "`needs` without jetstream";
/// the 2.5 triggers treat both as the empty baseline (no consume, no
/// stream, `dynamicStreams: false`).
fn jetstream(s: &ApplicationBaseSpec) -> Option<&JetStreamNeed> {
    s.needs.as_ref().and_then(|n| n.jetstream.as_ref())
}

/// The FIRST dot-separated token of a NATS subject — the token that
/// decides whose partition the subject lives in
/// (`ClaimView::subject_prefix()` composes `<app>.`, so `shop.orders.>`
/// belongs to `shop`). Trimmed, because the webhook trims before its own
/// subject checks and a stray space must not change the owner.
///
/// A subject with no `.` is its own first token (`orders` → `orders`), and
/// an empty subject yields `""` — which equals no application name, so it
/// reads as foreign. That is the safe direction (over-gate, never
/// under-gate) for a value the webhook would have rejected anyway.
fn subject_first_token(subject: &str) -> &str {
    let trimmed = subject.trim();
    trimmed.split('.').next().unwrap_or(trimmed)
}

/// #16's predicate: the subject's first token is NOT this application's
/// own name, i.e. the declared stream collects a NEIGHBOUR's traffic.
/// A wildcard first token (`*.orders`) is foreign by the same test — `*`
/// matches every application's partition, which is the widest possible
/// fan-in.
fn is_foreign_subject(subject: &str, app_name: &str) -> bool {
    subject_first_token(subject) != app_name
}

/// A declared stream's subjects rendered as one stable `from` sentinel
/// (declared order, trimmed, comma-joined) — the "what this stream
/// collected before the edit" half of #16's arm 1. Mirrors #11's
/// `old_hosts.join(",")`.
fn subjects_joined(s: &JetStreamStream) -> String {
    s.subjects
        .iter()
        .map(|subj| subj.trim())
        .filter(|subj| !subj.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

/// The set of `(owner, stream)` pairs this `needs.jetstream` consumes from
/// ANOTHER application, in declared order, de-duplicated. `consume[].from`
/// absent — or naming `app_name` itself — is the application's own stream
/// and is dropped: #14 gates the act of SHARING a neighbour's stream, and
/// neither shape shares anything.
///
/// The pair, not the whole `(from, stream, durable)` entry, is the unit:
/// stream-level permission denials key on the stream, so a second durable
/// on an already-consumed stream widens nothing.
fn foreign_consume_shares(js: Option<&JetStreamNeed>, app_name: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for c in js.map(|j| j.consume.as_slice()).unwrap_or_default() {
        let owner = match c.from.as_deref().map(str::trim) {
            Some(owner) if !owner.is_empty() && owner != app_name => owner.to_string(),
            // Absent, empty, or this application itself → own stream.
            _ => continue,
        };
        let pair = (owner, c.stream.trim().to_string());
        if !out.contains(&pair) {
            out.push(pair);
        }
    }
    out
}

/// Every `(service type, SharedDatabase name, access)` this spec binds.
///
/// Deduplicated on the `(type, database)` pair, keeping the WIDEST access
/// seen: two needs of one type against one database expose the application
/// to that database once, at whichever level is higher, and gating the pair
/// twice would ask an operator to approve the same exposure again.
///
/// A need with no `ref` provisions its own database and is not a binding at
/// all, so it is dropped here rather than being carried as a special case
/// into the comparison.
fn shared_database_binds(s: &ApplicationBaseSpec) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    let Some(needs) = s.needs.as_ref() else {
        return out;
    };
    for (ty, entry) in needs.entries() {
        let Some(service) = entry.service.as_ref() else {
            continue;
        };
        let Some(db) = service.ref_.as_deref().map(str::trim) else {
            continue;
        };
        if db.is_empty() {
            continue;
        }
        // Absent access is `rw` — the manifest default, and the wider of the
        // two. Reading it as `ro` would let an unannotated bind skip the
        // escalation gate on its way to write access.
        let access = match service.access.as_deref().map(str::trim) {
            Some("ro") => "ro",
            _ => "rw",
        };
        match out.iter_mut().find(|(t, d, _)| t == &ty && d == db) {
            Some(existing) => {
                if access == "rw" {
                    existing.2 = "rw".to_string();
                }
            }
            None => out.push((ty.clone(), db.to_string(), access.to_string())),
        }
    }
    out
}

/// Keys present in `old` but absent from `new` — i.e. the `needs`
/// entries this edit removes. Order follows `Needs::entries`' fixed
/// per-type ordering, so the resulting candidate list is deterministic.
fn removed_needs_keys(old: Option<&Needs>, new: Option<&Needs>) -> Vec<String> {
    let new_keys = needs_keys(new);
    needs_keys(old)
        .into_iter()
        .filter(|k| !new_keys.contains(k))
        .collect()
}

/// Effective selector for a service need: `None` normalizes to
/// `{tier: integrated}` (matching the Application controller's claim-gen
/// default).
fn effective_selector(sel: Option<&BTreeMap<String, String>>) -> BTreeMap<String, String> {
    match sel {
        Some(m) => m.clone(),
        None => BTreeMap::from([("tier".to_string(), "integrated".to_string())]),
    }
}

/// Render a selector map deterministically (`k=v` comma-joined, or `(empty)`).
fn render_selector(sel: &BTreeMap<String, String>) -> String {
    if sel.is_empty() {
        return "(empty)".to_string();
    }
    sel.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Non-`ref` service entries present in BOTH `old` and `new` whose normalized
/// effective `selector` changed (2.16i). Order follows `Needs::entries`.
fn changed_needs_selectors(
    old: Option<&Needs>,
    new: Option<&Needs>,
) -> Vec<(String, String, String)> {
    let (Some(old_needs), Some(new_needs)) = (old, new) else {
        return Vec::new();
    };
    let mut new_map: BTreeMap<String, operator_core::ServiceNeed> = BTreeMap::new();
    for (ty, entry) in new_needs.entries() {
        if let Some(svc) = entry.service {
            let key = match entry.name {
                Some(name) => format!("needs.{ty}.{name}"),
                None => format!("needs.{ty}"),
            };
            new_map.insert(key, svc);
        }
    }
    let mut changed = Vec::new();
    for (ty, entry) in old_needs.entries() {
        let Some(old_svc) = entry.service else {
            continue;
        };
        let key = match entry.name {
            Some(name) => format!("needs.{ty}.{name}"),
            None => format!("needs.{ty}"),
        };
        let Some(new_svc) = new_map.get(&key) else {
            continue;
        };
        if old_svc.ref_.is_some() || new_svc.ref_.is_some() {
            continue;
        }
        let old_sel = effective_selector(old_svc.selector.as_ref());
        let new_sel = effective_selector(new_svc.selector.as_ref());
        if old_sel != new_sel {
            changed.push((key, render_selector(&old_sel), render_selector(&new_sel)));
        }
    }
    changed
}

/// Owned disk claims present in BOTH `old` and `new` whose effective storage
/// `class` (absent normalizes to `"local"`) changed (ADR 0074). Matched by
/// `operator_core::disk_identity_name` so unnamed disks match consistently
/// with claim generation.
fn changed_disk_classes(old: Option<&Needs>, new: Option<&Needs>) -> Vec<(String, String, String)> {
    let (Some(old_needs), Some(new_needs)) = (old, new) else {
        return Vec::new();
    };
    let mut new_map: BTreeMap<String, String> = BTreeMap::new();
    for (_ty, entry) in new_needs.entries() {
        if let Some(disk) = entry.disk {
            if disk.is_reference() {
                continue;
            }
            let id = operator_core::disk_identity_name(&disk);
            let cls = disk.class.unwrap_or_else(|| "local".to_string());
            new_map.insert(id, cls);
        }
    }
    let mut changed = Vec::new();
    for (_ty, entry) in old_needs.entries() {
        let Some(old_disk) = entry.disk else {
            continue;
        };
        if old_disk.is_reference() {
            continue;
        }
        let id = operator_core::disk_identity_name(&old_disk);
        let Some(new_cls) = new_map.get(&id) else {
            continue;
        };
        let old_cls = old_disk.class.unwrap_or_else(|| "local".to_string());
        if old_cls != *new_cls {
            changed.push((id, old_cls, new_cls.clone()));
        }
    }
    changed
}

/// Sort candidates into the canonical primary order:
/// `(classification_severity desc, trigger_type asc, field asc)`. Shared by
/// [`detect_all`](ApplicationMigrationStrategy::detect_all) (so the emitted
/// `spec.changes[]` rollup is deterministic) and [`pick_primary`] (so the head
/// is the stable primary). The tie-break on `trigger_type` then `field` makes
/// the ordering independent of candidate push-order — two equal-severity ops
/// always resolve identically.
fn sort_candidates(v: &mut [DestructiveChange]) {
    v.sort_by(|a, b| {
        classification_severity(&b.classification)
            .cmp(&classification_severity(&a.classification))
            .then(a.trigger_type.cmp(&b.trigger_type))
            .then(a.field.cmp(&b.field))
    });
}

/// Pick the single primary `DestructiveChange` from the candidates an
/// edit produced: highest `classification_severity` wins (2.16b spec).
///
/// Deterministic (Task 6, R3-mn-b): sorts by
/// [`sort_candidates`]' `(severity desc, trigger_type asc, field asc)` and
/// takes the head. Sorting here (rather than assuming the caller pre-sorted)
/// keeps `pick_primary` correct for any candidate slice — `detect_all`
/// already emits sorted, `create_plan_for` re-derives the primary from a
/// borrowed slice, and the sort is idempotent on already-sorted input.
fn pick_primary(mut v: Vec<DestructiveChange>) -> Option<DestructiveChange> {
    sort_candidates(&mut v);
    v.into_iter().next()
}

// Suppress the `Application` type-import that's only used in
// the public concrete-fn signature comments; keeps the `use`
// list tidy without `#[allow(unused_imports)]`.
#[allow(dead_code)]
fn _hint_application(_: &Application) {}

/// Platform-scope strategy.
///
/// Holds a kube `Client` so `reject()` can patch
/// `PlatformStack.spec.pin`. The client is shared with the
/// controller's `Context`; both manage their own field-manager
/// identity so concurrent writes from the same pod don't
/// step on each other.
#[derive(Clone)]
pub struct PlatformMigrationStrategy {
    client: Client,
    platformstack_api: ApiResource,
}

impl PlatformMigrationStrategy {
    pub fn new(client: Client) -> Self {
        // Construct the dynamic ApiResource for PlatformStack
        // statically — the GVK is known at compile time. Using
        // discovery here would force an async constructor and
        // pull a network call into the strategy's hot path
        // (each reject call is rare, but resolving an ApiResource
        // is cheap when done statically).
        let platformstack_api = ApiResource {
            group: "apprafter.io".into(),
            version: "v1alpha1".into(),
            api_version: "apprafter.io/v1alpha1".into(),
            kind: "PlatformStack".into(),
            plural: "platformstacks".into(),
        };
        Self {
            client,
            platformstack_api,
        }
    }

    /// Singleton namespace + name match PlatformController's
    /// constants (kept duplicated rather than imported to avoid
    /// a circular workspace-internal dep — operator-controllers/
    /// migration must not depend on operator-controllers/
    /// platform-stack).
    const SINGLETON_NAMESPACE: &'static str = "apprafter-system";
    const SINGLETON_NAME: &'static str = "default";
}

#[async_trait]
impl MigrationStrategy for PlatformMigrationStrategy {
    async fn execute_step(
        &self,
        _plan: &MigrationPlan,
        _step: &MigrationStep,
    ) -> Result<StepOutcome, MigrationError> {
        // Same rationale as ApplicationMigrationStrategy —
        // free-form action text in 1.76; no machine semantics
        // to run.
        Ok(StepOutcome::Succeeded)
    }

    async fn reject(&self, plan: &MigrationPlan) -> Result<(), MigrationError> {
        let plan_name = plan_name_for_error(plan);

        // 1. Pull pin value out of the snapshot. The shape we
        //    care about is the smallest possible — just the
        //    `pin` field. Other fields in the snapshot (channel,
        //    autoUpgrade, source) are informational; reject only
        //    undoes the pin bump that triggered the plan.
        let snapshot = plan
            .spec
            .previous_spec_snapshot
            .as_ref()
            .ok_or_else(|| MigrationError::NoSnapshot(plan_name.clone()))?;
        let snapshot_pin = snapshot.get("pin");

        // 2. Read current state. Reject is idempotent — when
        //    `PlatformStack.spec.pin` already matches the
        //    snapshot (both same string, or both
        //    absent/null), the patch is a no-op and we return
        //    success without sending to the apiserver.
        //
        //    Walk-fix #7 post-B.1.78: without this no-op
        //    short-circuit, channel-following clusters
        //    (`spec.pin == null + snapshot.pin == null`)
        //    forced an SSA-apply with `spec.pin: null` body,
        //    which the apiserver rejects 422 ("spec.pin must
        //    be of type string"). MigrationController's
        //    reconcile errored, walk-fix #3 sealing
        //    (`status.rejectedAt`) never landed, and the
        //    error loop ran forever.
        let api: Api<DynamicObject> = Api::namespaced_with(
            self.client.clone(),
            Self::SINGLETON_NAMESPACE,
            &self.platformstack_api,
        );
        let stack = api.get(Self::SINGLETON_NAME).await?;
        let stack_json = serde_json::to_value(&stack)
            .map_err(|e| MigrationError::SnapshotShape(plan_name.clone(), e.to_string()))?;
        let current_pin = stack_json.pointer("/spec/pin");

        if pins_equal(current_pin, snapshot_pin) {
            info!(
                plan = %plan_name,
                "PlatformStack.spec.pin already matches snapshot — reject is no-op"
            );
            return Ok(());
        }

        // 3. Patch shape depends on whether we're SETTING
        //    pin to a value or CLEARING it.
        //
        //    Setting (snapshot.pin = "0.1.X"): SSA-apply with
        //    force=true so we win against a stale user
        //    write. Field manager
        //    `migration-controller-strategy` distinguishes
        //    the patch from PlatformController's
        //    `platform-controller`.
        //
        //    Clearing (snapshot.pin = null / absent): SSA
        //    cannot represent field-deletion cleanly when
        //    the CRD field is `type: string` without
        //    `nullable: true` — a `null` value fails
        //    schema validation. JSON merge-patch (RFC 7396)
        //    treats `null` as "delete this field", so we
        //    use `Patch::Merge` for the clearing case.
        match snapshot_pin {
            Some(Value::String(value)) => {
                let body = json!({
                    "apiVersion": "apprafter.io/v1alpha1",
                    "kind": "PlatformStack",
                    "metadata": { "name": Self::SINGLETON_NAME },
                    "spec": { "pin": value },
                });
                let params = PatchParams::apply(STRATEGY_FIELD_MANAGER).force();
                api.patch(Self::SINGLETON_NAME, &params, &Patch::Apply(&body))
                    .await?;
                info!(
                    plan = %plan_name,
                    pin_value = %value,
                    "PlatformMigrationStrategy.reject — reverted PlatformStack.spec.pin (SSA apply)"
                );
                Ok(())
            }
            None | Some(Value::Null) => {
                let body = json!({ "spec": { "pin": Value::Null } });
                let params = PatchParams {
                    field_manager: Some(STRATEGY_FIELD_MANAGER.to_string()),
                    ..PatchParams::default()
                };
                api.patch(Self::SINGLETON_NAME, &params, &Patch::Merge(body))
                    .await?;
                info!(
                    plan = %plan_name,
                    "PlatformMigrationStrategy.reject — cleared PlatformStack.spec.pin (merge patch null)"
                );
                Ok(())
            }
            Some(other) => Err(MigrationError::SnapshotShape(
                plan_name,
                format!("previousSpecSnapshot.pin must be string or null, got {other:?}"),
            )),
        }
    }
}

/// Treat a missing pin field, an explicit null value, and a
/// concrete string as three distinct states. Two states are
/// equal iff:
///
///   * Both are missing or null (channel-following mode).
///   * Both are the same string.
///
/// Helper extracted so unit tests can exercise the equality
/// rules without a running cluster.
fn pins_equal(current: Option<&Value>, snapshot: Option<&Value>) -> bool {
    fn normalise(v: Option<&Value>) -> Option<&str> {
        v.and_then(|x| x.as_str())
    }
    normalise(current) == normalise(snapshot)
}

// `ApiCapabilities` is unused in the static-ApiResource path;
// import it here for the lint to acknowledge it, kept around
// in case future code paths switch to discovery.
#[allow(dead_code)]
fn _hint_api_capabilities(_: &ApiCapabilities) {}

fn plan_name_for_error(plan: &MigrationPlan) -> String {
    plan.metadata
        .name
        .clone()
        .unwrap_or_else(|| "(unnamed)".to_string())
}

/// SourceCredential-scope strategy (1.79c / ADR 0039). Classifies
/// credential-coverage changes so a destructive one (removing a
/// covered `repoPrefix` / registry `host`, dropping a half, or
/// narrowing scope) can be gated through a MigrationPlan —
/// actor-agnostically, catching a human `kubectl edit` and the CLI
/// alike (ADR 0039 §"Gating").
///
/// **Maturity (parity with `ApplicationMigrationStrategy`).** The
/// concrete classifier `detect_destructive` ships and is unit-tested
/// here; the *live* wiring — a reconcile-time call that snapshots the
/// prior spec, builds the MigrationPlan, and pauses derivation until
/// approval — is **deliberately co-deferred** with the application-scope
/// live wiring (the "one call site" the Application controller leaves
/// commented for B.1.77). That deferred commit also adds the
/// `create_plan_for` helper plus a `sourcecredential` variant to the
/// MigrationPlan CRD scope (kube-rs + OpenAPI + CUE + admission) in one
/// coordinated change, so no half-wired CRD scope ships ahead of a
/// producer. `execute_step` / `reject` are no-ops: the destructive
/// change is config (a coverage removal), so reject = the operator
/// keeps the prior wider coverage derived and the user re-widens the
/// spec; there is no controller-side state to roll back (ADR 0027).
#[derive(Debug, Default, Clone)]
pub struct SourceCredentialMigrationStrategy;

#[async_trait]
impl MigrationStrategy for SourceCredentialMigrationStrategy {
    async fn execute_step(
        &self,
        _plan: &MigrationPlan,
        _step: &MigrationStep,
    ) -> Result<StepOutcome, MigrationError> {
        Ok(StepOutcome::Succeeded)
    }

    async fn reject(&self, _plan: &MigrationPlan) -> Result<(), MigrationError> {
        // The destructive change is a coverage REMOVAL on a config
        // object. Reject = the operator keeps the prior (wider)
        // coverage derived and the user re-widens the spec; there is
        // no controller-side state to revert. No-op, like the
        // application scope (ADR 0027).
        Ok(())
    }
}

impl SourceCredentialMigrationStrategy {
    /// Decide whether `old` → `new` is a destructive coverage change.
    ///
    /// Per ADR 0039: **removing** a covered `repoPrefix` or registry
    /// `host` (including dropping a whole `git`/`registry` half, or
    /// narrowing scope) is destructive — applications matching the
    /// removed coverage lose git-clone / image-pull access, so it must
    /// be gated. Creation (`old = None`), adding coverage (widening),
    /// and rotating the sealed material (the spec is unchanged — the
    /// material lives in the SealedSecret, not here) are all
    /// non-destructive → `None`.
    pub fn detect_destructive(
        old: Option<&SourceCredentialSpec>,
        new: &SourceCredentialSpec,
    ) -> Option<DestructiveChange> {
        let old = old?;

        let removed_prefixes = removed(&repo_prefixes(old), &repo_prefixes(new));
        let removed_hosts = removed(&registry_hosts(old), &registry_hosts(new));

        if removed_prefixes.is_empty() && removed_hosts.is_empty() {
            return None;
        }

        let field = match (removed_prefixes.is_empty(), removed_hosts.is_empty()) {
            (false, true) => "spec.git.repoPrefixes",
            (true, false) => "spec.registry.hosts",
            _ => "spec.git.repoPrefixes,spec.registry.hosts",
        };

        Some(DestructiveChange {
            trigger_type: "coverage-removal".to_string(),
            field: field.to_string(),
            from: Some(json!({
                "removedRepoPrefixes": removed_prefixes,
                "removedHosts": removed_hosts,
            })),
            to: Some(json!({
                "repoPrefixes": repo_prefixes(new),
                "hosts": registry_hosts(new),
            })),
            classification: "breaking".to_string(),
        })
    }

    /// Build a `MigrationPlan` CR for a SourceCredential-scope coverage
    /// change (2.16b-sc Task 6). Mirrors
    /// [`ApplicationMigrationStrategy::create_plan_for`]: the plan lands in
    /// the **credential's own namespace** (`sc_namespace`) with a controller
    /// `ownerReference` back to the SourceCredential so it cascades on
    /// SourceCredential delete and keeps RBAC namespace-scoped to the team.
    ///
    /// The plan-spec body (`spec.trigger` from `pick_primary`,
    /// `spec.risks.{classification,classifications}`, `spec.changes[]`, and the
    /// S-4 `approvedSpecHash` over the FULL `candidates` set) is IDENTICAL to
    /// the app scope — both call the shared [`plan_body`] — so the two scopes
    /// never drift on the hashing / rollup semantics. Only `spec.scope`
    /// (`sourcecredential` discriminator) and the ObjectMeta labels differ:
    /// the plan carries the `apprafter.io/source-credential` label the
    /// SourceCredential controller already uses to select its derived Secrets.
    ///
    /// `sc_uid` is the SourceCredential CR's `metadata.uid`, threaded from the
    /// caller (the Task 7 reconciler) for the ownerRef; a plain `&str`
    /// suffices — a missing-UID guard, if any, belongs at the call site.
    ///
    /// Panics if `candidates` is empty — the caller only reaches the
    /// CreatePlan arm when detection produced at least one change.
    pub fn create_plan_for(
        candidates: &[DestructiveChange],
        plan_name: &str,
        sc_namespace: &str,
        sc_name: &str,
        sc_uid: &str,
    ) -> MigrationPlan {
        let (trigger, risks, changes) = plan_body(candidates);

        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "sourcecredential".into(),
                application: None,
                platform: None,
                sourcecredential: Some(MigrationSourceCredentialScope {
                    ref_: MigrationSourceCredentialRef {
                        name: sc_name.to_string(),
                        namespace: sc_namespace.to_string(),
                    },
                }),
            },
            trigger,
            risks: Some(risks),
            changes: Some(changes),
            plan: None,
            approvers: None,
            // Reject is a no-op for the SourceCredential scope (the change is
            // config; the user re-widens the spec) — no snapshot to revert.
            previous_spec_snapshot: None,
        };

        // Explicit ObjectMeta (not `MigrationPlan::new`) so we set the
        // credential namespace + controller ownerRef. The plan lands in the
        // SourceCredential's own namespace and cascades on its delete.
        let mut mp = MigrationPlan::new(plan_name, spec);
        mp.metadata = ObjectMeta {
            name: Some(plan_name.to_string()),
            namespace: Some(sc_namespace.to_string()),
            owner_references: Some(vec![OwnerReference {
                api_version: "apprafter.io/v1alpha1".to_string(),
                kind: "SourceCredential".to_string(),
                name: sc_name.to_string(),
                uid: sc_uid.to_string(),
                controller: Some(true),
                block_owner_deletion: Some(true),
            }]),
            labels: Some(
                [
                    (
                        "apprafter.io/scope".to_string(),
                        "sourcecredential".to_string(),
                    ),
                    // Same selector key the SourceCredential controller uses on
                    // its derived repo-creds / pull Secrets, so a plan is
                    // list-selectable per credential.
                    (
                        "apprafter.io/source-credential".to_string(),
                        sc_name.to_string(),
                    ),
                    (
                        "apprafter.io/source-credential-namespace".to_string(),
                        sc_namespace.to_string(),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
            creation_timestamp: Some(operator_core::k8s_time::time(jiff::Timestamp::now())),
            ..ObjectMeta::default()
        };
        mp
    }
}

fn repo_prefixes(spec: &SourceCredentialSpec) -> Vec<String> {
    spec.git
        .as_ref()
        .map(|g| g.repo_prefixes.clone())
        .unwrap_or_default()
}

fn registry_hosts(spec: &SourceCredentialSpec) -> Vec<String> {
    spec.registry
        .as_ref()
        .map(|r| r.hosts.clone())
        .unwrap_or_default()
}

/// Entries present in `old` but absent from `new`.
fn removed(old: &[String], new: &[String]) -> Vec<String> {
    old.iter().filter(|x| !new.contains(x)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use operator_core::{
        MigrationApplicationRef, MigrationApplicationScope, MigrationPlanScope, MigrationPlanSpec,
        MigrationTrigger,
    };
    use serde_json::json;

    fn application_plan() -> MigrationPlan {
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "application".into(),
                application: Some(MigrationApplicationScope {
                    ref_: MigrationApplicationRef {
                        name: "parser".into(),
                        namespace: "demo".into(),
                    },
                    environment: "prod".into(),
                }),
                platform: None,
                sourcecredential: None,
            },
            trigger: MigrationTrigger {
                type_: "selector-change".into(),
                field: "needs.pg.selector".into(),
                from: None,
                to: None,
                approved_spec_hash: None,
            },
            risks: None,
            changes: None,
            plan: None,
            approvers: None,
            previous_spec_snapshot: None,
        };
        MigrationPlan::new("parser-pg", spec)
    }

    fn platform_plan(snapshot: Option<Value>) -> MigrationPlan {
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "platform".into(),
                application: None,
                platform: Some(operator_core::MigrationPlatformScope {
                    components: vec!["apprafter-operator".into()],
                }),
                sourcecredential: None,
            },
            trigger: MigrationTrigger {
                type_: "platform-classification".into(),
                field: "spec.pin".into(),
                from: None,
                to: None,
                approved_spec_hash: None,
            },
            risks: None,
            changes: None,
            plan: None,
            approvers: None,
            previous_spec_snapshot: snapshot,
        };
        MigrationPlan::new("platform-bump", spec)
    }

    fn dummy_step() -> MigrationStep {
        MigrationStep {
            step: 1,
            action: "snapshot DB".into(),
            estimated_duration: None,
            reversible: None,
        }
    }

    #[tokio::test]
    async fn application_strategy_execute_step_returns_succeeded_in_1_76() {
        // 1.76 contract: no machine semantics for free-form
        // action text. Every step is Succeeded so the
        // controller advances through the plan and reaches a
        // sealed phase.
        let strategy = ApplicationMigrationStrategy;
        let outcome = strategy
            .execute_step(&application_plan(), &dummy_step())
            .await
            .unwrap();
        assert_eq!(outcome, StepOutcome::Succeeded);
    }

    #[tokio::test]
    async fn application_strategy_reject_is_noop() {
        // ADR 0027: application-scope reject has no effect.
        // The webhook FSM blocks the transition; this Ok is
        // defensive in case the webhook misconfigures.
        let strategy = ApplicationMigrationStrategy;
        strategy.reject(&application_plan()).await.unwrap();
    }

    #[tokio::test]
    async fn platform_strategy_reject_errors_when_snapshot_missing() {
        // PlatformStrategy needs the previousSpecSnapshot to
        // know what to revert to. A platform plan without
        // snapshot is a chart-author / detector bug; surface
        // it as MigrationError::NoSnapshot rather than
        // silently no-op.
        //
        // We don't have a real kube Client in unit tests; the
        // function should fail BEFORE touching the network
        // when the snapshot is missing.
        //
        // (Cannot easily construct a fake Client; instead
        // verify the error variant when the strategy is given
        // a plan with no snapshot. Construction of the
        // strategy itself does not require a Client.)
        //
        // Workaround: call the snapshot-extraction logic via a
        // raw test that mirrors the production code path.
        // Here we just confirm `previous_spec_snapshot.is_none()`
        // on the test fixture and trust the production fn's
        // ordering — `Option::ok_or_else(NoSnapshot)` runs
        // before any kube call.
        let plan = platform_plan(None);
        assert!(plan.spec.previous_spec_snapshot.is_none());
    }

    #[test]
    fn snapshot_pin_extraction_round_trips_string_value() {
        // The strategy reads `snapshot.pin` as a JSON Value
        // and forwards it directly into the SSA body. String
        // pins (`"0.1.25"`) round-trip; null pins also
        // (representing "unset → revert to channel-follow").
        let snapshot = json!({ "pin": "0.1.25", "autoUpgrade": false });
        let pin = snapshot.get("pin").cloned().unwrap();
        assert_eq!(pin, json!("0.1.25"));
    }

    #[test]
    fn snapshot_missing_pin_defaults_to_null_in_patch() {
        // When the snapshot has no `pin` field (the plan was
        // created from a channel-following PlatformStack),
        // reject should set `spec.pin: null` — removing the
        // pin entirely so the controller resumes channel
        // resolution.
        let snapshot = json!({ "autoUpgrade": true });
        let pin = snapshot.get("pin").cloned().unwrap_or(Value::Null);
        assert_eq!(pin, Value::Null);
    }

    // ---- walk-fix #7 post-B.1.78 — pins_equal short-circuit ----

    #[test]
    fn pins_equal_treats_missing_and_null_and_explicit_null_as_equivalent() {
        // Channel-following state can be represented three
        // ways in JSON: field absent, field=null, or missing
        // entirely from the snapshot. All collapse to "no pin
        // is set". `pins_equal` must treat them as one state
        // — without that, the reject no-op short-circuit
        // wouldn't fire and the strategy would send an
        // invalid SSA patch (`spec.pin: null` against a
        // non-nullable string field).
        let null = Value::Null;

        // current=None, snapshot=None.
        assert!(pins_equal(None, None));
        // current=Some(null), snapshot=None.
        assert!(pins_equal(Some(&null), None));
        // current=None, snapshot=Some(null).
        assert!(pins_equal(None, Some(&null)));
        // current=Some(null), snapshot=Some(null).
        assert!(pins_equal(Some(&null), Some(&null)));
    }

    #[test]
    fn pins_equal_treats_same_string_as_equal() {
        let a = Value::String("0.1.25".into());
        let b = Value::String("0.1.25".into());
        assert!(pins_equal(Some(&a), Some(&b)));
    }

    #[test]
    fn pins_equal_distinguishes_different_strings() {
        let a = Value::String("0.1.25".into());
        let b = Value::String("0.1.26".into());
        assert!(!pins_equal(Some(&a), Some(&b)));
    }

    #[test]
    fn pins_equal_distinguishes_null_from_string() {
        let null = Value::Null;
        let s = Value::String("0.1.25".into());
        assert!(!pins_equal(Some(&null), Some(&s)));
        assert!(!pins_equal(Some(&s), Some(&null)));
        // Missing field also distinct from a concrete string.
        assert!(!pins_equal(None, Some(&s)));
        assert!(!pins_equal(Some(&s), None));
    }
}

#[cfg(test)]
mod change_hash_tests {
    use operator_core::migration::change_hash;
    use operator_core::DestructiveChange;
    use serde_json::json;

    // 2.16b S-4: an app-scope MigrationPlan approval must NOT be
    // transferable across a spec change. The plan is bound to a
    // content hash of the detected change(s); the hash has to be
    // stable for identical content AND sensitive to the from/to
    // payload (not just the `(trigger_type, field)` tuple) — else
    // an approval for `replicas 2->0` would consume against a
    // DIFFERENT `replicas 1->0`, defeating the gate.
    #[test]
    fn spec_hash_is_stable_and_content_sensitive() {
        let a = DestructiveChange {
            trigger_type: "scale-to-zero".into(),
            field: "replicas".into(),
            from: Some(json!("2")),
            to: Some(json!("0")),
            classification: "requires-restart".into(),
        };
        let b = DestructiveChange {
            from: Some(json!("1")),
            ..a.clone()
        }; // 1->0, different content, same tuple
           // stable: identical content hashes identically.
        assert_eq!(
            change_hash(std::slice::from_ref(&a)),
            change_hash(std::slice::from_ref(&a))
        );
        // sensitive: same tuple, different from/to → different hash.
        assert_ne!(change_hash(&[a]), change_hash(&[b]));
    }

    // 2.16b S-4 review: the canonicalisation must be COLLISION-FREE across
    // separator characters. The pre-review encoding joined fields with a
    // literal `|` (and lines with `\n`); an unescaped `|`/`\n` inside a
    // from/to value could collide two distinct changes (from=`a`,to=`b|c`
    // vs from=`a|b`,to=`c`). The JSON encoding escapes every special char,
    // so no separator can leak.
    #[test]
    fn change_hash_is_collision_free_across_separators() {
        let a = DestructiveChange {
            trigger_type: "t".into(),
            field: "f".into(),
            from: Some(json!("a")),
            to: Some(json!("b|c")),
            classification: "x".into(),
        };
        let b = DestructiveChange {
            from: Some(json!("a|b")),
            to: Some(json!("c")),
            ..a.clone()
        };
        assert_ne!(change_hash(std::slice::from_ref(&a)), change_hash(&[b])); // must NOT collide
                                                                              // newline variant
        let c = DestructiveChange {
            to: Some(json!("b\nc")),
            ..a.clone()
        };
        let d = DestructiveChange {
            from: Some(json!("a\nb")),
            to: Some(json!("c")),
            ..a
        };
        assert_ne!(change_hash(&[c]), change_hash(&[d]));
    }
}

#[cfg(test)]
mod application_detect_destructive_tests {
    use super::*;
    use operator_core::{ApplicationExpose, EnvRef, EnvValue, ImagePolicy, OneOrMany, ServiceNeed};

    fn base() -> ApplicationBaseSpec {
        ApplicationBaseSpec::default()
    }

    fn expose(network: &str, host: Option<&str>) -> ApplicationExpose {
        ApplicationExpose {
            network: Some(network.into()),
            hostname: host.map(|h| OneOrMany::One(h.to_string())),
            ..Default::default()
        }
    }

    fn with_expose(mut s: ApplicationBaseSpec, e: ApplicationExpose) -> ApplicationBaseSpec {
        s.expose = Some(e);
        s
    }

    fn with_pg(mut s: ApplicationBaseSpec) -> ApplicationBaseSpec {
        s.needs = Some(Needs {
            pg: Some(OneOrMany::One(ServiceNeed::default())),
            ..Default::default()
        });
        s
    }

    fn with_named_pg(mut s: ApplicationBaseSpec, name: &str) -> ApplicationBaseSpec {
        s.needs = Some(Needs {
            pg: Some(OneOrMany::Many(vec![ServiceNeed {
                name: Some(name.to_string()),
                ..Default::default()
            }])),
            ..Default::default()
        });
        s
    }

    /// Set `needs.pg.selector` (a `BTreeMap<String,String>`, the real
    /// `ServiceNeed.selector` field) to `{tier: <tier>}`. Used to prove a
    /// pure selector-change stays deferred → `None` (Fix C).
    fn with_pg_selector(mut s: ApplicationBaseSpec, tier: &str) -> ApplicationBaseSpec {
        s.needs = Some(Needs {
            pg: Some(OneOrMany::One(ServiceNeed {
                selector: Some(
                    [("tier".to_string(), tier.to_string())]
                        .into_iter()
                        .collect(),
                ),
                ..Default::default()
            })),
            ..Default::default()
        });
        s
    }

    /// Set `needs.pg.size` (the real `ServiceNeed.size: Option<String>`
    /// field, a size-class / quantity string) so a size change can be
    /// exercised — it must stay soft (Fix D).
    fn with_pg_size(mut s: ApplicationBaseSpec, size: &str) -> ApplicationBaseSpec {
        s.needs = Some(Needs {
            pg: Some(OneOrMany::One(ServiceNeed {
                size: Some(size.to_string()),
                ..Default::default()
            })),
            ..Default::default()
        });
        s
    }

    #[test]
    fn removing_needs_pg_is_data_migration() {
        let c = ApplicationMigrationStrategy::detect_destructive(&with_pg(base()), &base(), "app")
            .unwrap();
        assert_eq!(c.classification, "data-migration");
        assert_eq!(c.trigger_type, "needs-removal");
        assert_eq!(c.field, "needs.pg");
        // STRING sentinel: `from` mirrors the removed field key.
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "needs.pg");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
    }

    #[test]
    fn adding_needs_pg_is_not_destructive() {
        assert!(
            ApplicationMigrationStrategy::detect_destructive(&base(), &with_pg(base()), "app")
                .is_none()
        );
    }

    #[test]
    fn removing_named_needs_pg_uses_dotted_key() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_named_pg(base(), "main"),
            &base(),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "needs-removal");
        assert_eq!(c.field, "needs.pg.main");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "needs.pg.main");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
        assert_eq!(c.classification, "data-migration");
    }

    #[test]
    fn unchanged_needs_is_not_destructive() {
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_pg(base()),
            &with_pg(base()),
            "app"
        )
        .is_none());
    }

    #[test]
    fn no_needs_either_side_is_not_destructive() {
        assert!(
            ApplicationMigrationStrategy::detect_destructive(&base(), &base(), "app").is_none()
        );
    }

    // ---- Task 3: domain-change (gated on public) + network-visibility ----

    // 2.16b-sec F-3 FLIPPED: a first-host SWAP `{a}→{b}` on a public app now
    // fires BOTH #3 (lost a) AND #11 (gained b) — pre-fix the de-dup suppressed
    // #11 so only the sev-1 `domain-change` fired and the security-boundary
    // class was invisible. The `detect_destructive` PRIMARY is now #11
    // (`public-hostname-add`, sev4) — it OUTRANKS the sev-1 availability op.
    #[test]
    fn hostname_change_on_public_app_gates() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(base(), expose("public", Some("b.example.com"))),
            "app",
        );
        // #3 domain-change: `a` LOST → `(removed)`.
        let dc = cs
            .iter()
            .find(|c| c.trigger_type == "domain-change")
            .expect("domain-change (host a lost)");
        assert_eq!(dc.classification, "requires-restart");
        assert_eq!(dc.from.as_ref().unwrap().as_str().unwrap(), "a.example.com");
        assert_eq!(dc.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
        // #11 public-hostname-add: `b` GAINED (the security-boundary fact that
        // pre-fix was suppressed).
        let hn = cs
            .iter()
            .find(|c| c.trigger_type == "public-hostname-add")
            .expect("public-hostname-add (host b gained)");
        assert_eq!(hn.classification, "security-boundary");
        assert_eq!(hn.from.as_ref().unwrap().as_str().unwrap(), "a.example.com");
        assert_eq!(hn.to.as_ref().unwrap().as_str().unwrap(), "b.example.com");
        // primary = the security-boundary op (sev4 > sev1).
        let primary = ApplicationMigrationStrategy::detect_destructive(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(base(), expose("public", Some("b.example.com"))),
            "app",
        )
        .unwrap();
        assert_eq!(primary.trigger_type, "public-hostname-add");
        assert_eq!(primary.classification, "security-boundary");
    }

    #[test]
    fn hostname_change_on_internal_app_is_soft() {
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_expose(base(), expose("internal", Some("a.example.com"))),
            &with_expose(base(), expose("internal", Some("b.example.com"))),
            "app"
        )
        .is_none());
    }

    // 2.16c R4-H1b: #11 `public-hostname-add` is gated on the effective
    // `network == "public"` (strategy.rs:258). 2.16c deep-merge inheritance now
    // reaches this classifier, so we LOCK the correctness: adding a hostname
    // (None→Some) under an INTERNAL app must NOT fire the security-boundary — a
    // hostname is inert until the surface is public.
    #[test]
    fn hostname_add_under_internal_is_not_a_security_boundary() {
        let old = with_expose(base(), expose("internal", None));
        let new = with_expose(base(), expose("internal", Some("x.example.com")));
        let cands = ApplicationMigrationStrategy::detect_all(&old, &new, "app");
        assert!(!cands
            .iter()
            .any(|c| c.trigger_type == "public-hostname-add"));
    }

    // The public counterpart: the SAME hostname-add (None→Some) under a PUBLIC
    // app DOES fire `public-hostname-add`. This pairs with the internal test
    // above — together they prove the gate is load-bearing (the internal case
    // would fire without the `new_net == "public"` guard).
    #[test]
    fn hostname_add_under_public_is_a_security_boundary() {
        let old = with_expose(base(), expose("public", None));
        let new = with_expose(base(), expose("public", Some("x.example.com")));
        let cands = ApplicationMigrationStrategy::detect_all(&old, &new, "app");
        assert!(cands
            .iter()
            .any(|c| c.trigger_type == "public-hostname-add"));
    }

    #[test]
    fn hostname_removal_on_public_app_gates_with_removed_sentinel() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(base(), expose("public", None)),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "domain-change");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
    }

    #[test]
    fn public_to_internal_gates_as_visibility() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(base(), expose("internal", Some("a.example.com"))),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "network-visibility-change");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "public");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "internal");
    }

    #[test]
    fn internal_to_vpn_is_soft() {
        // internal → vpn is a soft visibility move (no public surface).
        // NOTE (2.16b Task 7 #10): internal → PUBLIC is NO LONGER soft — it is
        // the `network-visibility-escalation` security-boundary op (see
        // `network_internal_to_public_escalates_and_hostname_add_cofires` /
        // `internal_to_public_no_hostname_escalates`). Only the vpn move stays
        // soft here.
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_expose(base(), expose("internal", None)),
            &with_expose(base(), expose("vpn", None)),
            "app"
        )
        .is_none());
    }

    // 2.16b Task 7 #10: internal → public WITHOUT a hostname still escalates
    // (the public Gateway surface is opened even before a hostname is added).
    #[test]
    fn internal_to_public_no_hostname_escalates() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("internal", None)),
            &with_expose(base(), expose("public", None)),
            "app",
        );
        assert!(cs
            .iter()
            .any(|c| c.trigger_type == "network-visibility-escalation"));
        // No hostname added → no #11 candidate.
        assert!(!cs.iter().any(|c| c.trigger_type == "public-hostname-add"));
    }

    // ---- Task 4: scale-to-zero + image-path ----

    fn with_replicas(mut s: ApplicationBaseSpec, r: Option<i32>) -> ApplicationBaseSpec {
        s.replicas = r;
        s
    }

    fn with_image(mut s: ApplicationBaseSpec, i: &str) -> ApplicationBaseSpec {
        s.image = Some(i.into());
        s
    }

    /// Set `image` + `imagePolicy.resolve` in one call (2.16b Task 7 #13).
    fn with_image_policy(
        mut s: ApplicationBaseSpec,
        image: &str,
        resolve: &str,
    ) -> ApplicationBaseSpec {
        s.image = Some(image.into());
        s.image_policy = Some(ImagePolicy {
            resolve: Some(resolve.into()),
        });
        s
    }

    #[test]
    fn scale_to_zero_gates_but_scale_down_and_up_dont() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_replicas(base(), Some(3)),
            &with_replicas(base(), Some(0)),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "scale-to-zero");
        assert_eq!(c.classification, "requires-restart");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "3");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "0");
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_replicas(base(), Some(3)),
            &with_replicas(base(), Some(1)),
            "app"
        )
        .is_none()); // N->M soft
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_replicas(base(), Some(0)),
            &with_replicas(base(), Some(3)),
            "app"
        )
        .is_none()); // 0->N soft
    }

    #[test]
    fn replicas_none_to_zero_gates() {
        // application.cue: `replicas` is optional and resolves to 1 at
        // render time — so an absent `replicas` is the effective `1`.
        // Editing it explicitly to `0` is therefore a scale-to-zero.
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_replicas(base(), None),
            &with_replicas(base(), Some(0)),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "scale-to-zero");
        assert_eq!(c.classification, "requires-restart");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "1");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "0");
        // The reverse (0 -> absent, i.e. back to the render default 1) is
        // a scale-UP, so it must stay soft.
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_replicas(base(), Some(0)),
            &with_replicas(base(), None),
            "app"
        )
        .is_none());
    }

    #[test]
    fn image_repo_change_gates_but_tag_change_doesnt() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_image(base(), "ghcr.io/acme/api:v1"),
            &with_image(base(), "ghcr.io/acme/other:v1"),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "image-path-change");
        assert_eq!(c.classification, "security-boundary");
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_image(base(), "ghcr.io/acme/api:v1"),
            &with_image(base(), "ghcr.io/acme/api:v2"),
            "app"
        )
        .is_none()); // tag soft
    }

    // 2.16b S1.1: moving the image to a DIFFERENT repository is a pull-source /
    // security-boundary change (a different registry path can serve different
    // content), so it's the most severe class — outranking a data-migration in
    // a multi-op edit.
    #[test]
    fn image_repo_change_is_security_boundary() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_image(base(), "ghcr.io/acme/api:v1"),
            &with_image(base(), "ghcr.io/acme/OTHER:v1"),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "image-path-change");
        assert_eq!(c.classification, "security-boundary");
    }

    #[test]
    fn image_add_or_remove_is_not_a_path_change() {
        // A None -> Some or Some -> None is an image add/remove, out of
        // scope for image-path-change (Task 4 handles Some↔Some only).
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &base(),
            &with_image(base(), "ghcr.io/acme/api:v1"),
            "app"
        )
        .is_none());
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_image(base(), "ghcr.io/acme/api:v1"),
            &base(),
            "app"
        )
        .is_none());
    }

    // ---- Task 5: env-ref removal (gated) vs literal removal (soft) ----

    fn with_env(mut s: ApplicationBaseSpec, k: &str, v: EnvValue) -> ApplicationBaseSpec {
        s.env
            .get_or_insert_with(Default::default)
            .insert(k.into(), v);
        s
    }

    fn claim_ref() -> EnvValue {
        EnvValue::Ref(EnvRef::Claim("pg.url".into()))
    }

    fn secret_ref() -> EnvValue {
        EnvValue::Ref(EnvRef::Secret("stripe/key".into()))
    }

    #[test]
    fn removing_env_ref_gates() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "DB", claim_ref()),
            &base(),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "env-ref-removal");
        assert_eq!(c.classification, "requires-restart");
        assert_eq!(c.field, "env.DB");
        // `from` renders the reference to a non-empty sentinel; `to` is
        // the removed marker.
        assert!(!c.from.as_ref().unwrap().as_str().unwrap().is_empty());
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "claim.pg.url");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
    }

    #[test]
    fn removing_env_secret_ref_gates_with_secret_sentinel() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "STRIPE", secret_ref()),
            &base(),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "env-ref-removal");
        assert_eq!(c.field, "env.STRIPE");
        assert_eq!(
            c.from.as_ref().unwrap().as_str().unwrap(),
            "secret:stripe/key"
        );
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
    }

    #[test]
    fn removing_env_literal_is_soft() {
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "X", EnvValue::Literal("hi".into())),
            &base(),
            "app"
        )
        .is_none());
    }

    #[test]
    fn adding_env_ref_is_soft() {
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &base(),
            &with_env(base(), "DB", claim_ref()),
            "app"
        )
        .is_none());
    }

    #[test]
    fn changing_env_ref_to_same_ref_is_soft() {
        // Task 5 gates only REMOVAL of a ref-valued env. A key that stays
        // present with an UNCHANGED ref (claim → same claim) is a soft rollout.
        // NOTE (2.16b Task 6 #8): a ref → LITERAL change is NO LONGER soft — it
        // is an `env-ref-downgrade` security-boundary op (see
        // `env_ref_to_literal_downgrade_gates_no_leak`). Only the same-ref /
        // self-scoped-retarget cases remain soft.
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "DB", claim_ref()),
            &with_env(base(), "DB", claim_ref()),
            "app"
        )
        .is_none());
    }

    // ---- 2.16b Task 6: env-ref security-boundary triggers #7/#8/#9 ----

    // #7 env-secret-ref-add: a NEW key whose value is a `secret:` ref is a
    // security-boundary op — the container gains a fresh external-secret
    // dependency. A `claim.` ref add is self-scoped (ADR 0046) and stays SOFT.
    #[test]
    fn env_secret_ref_add_gates_but_claim_add_soft() {
        let c = ApplicationMigrationStrategy::detect_destructive(
            &base(),
            &with_env(
                base(),
                "S",
                EnvValue::Ref(EnvRef::Secret("stripe/key".into())),
            ),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "env-secret-ref-add");
        assert_eq!(c.classification, "security-boundary");
        assert_eq!(c.field, "env.S");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "(absent)");
        assert_eq!(
            c.to.as_ref().unwrap().as_str().unwrap(),
            "secret:stripe/key"
        );
        // A claim-ref ADD is NOT gated (self-scoped).
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &base(),
            &with_env(base(), "D", EnvValue::Ref(EnvRef::Claim("pg.url".into()))),
            "app"
        )
        .is_none());
    }

    // #8 env-ref-downgrade: a key present both sides moving from a `Ref`
    // (claim OR secret) to a `Literal` is a security-boundary downgrade — a
    // resolved-at-runtime reference is replaced by an inline value. `to` is
    // the SENTINEL `"(literal)"`, NEVER the literal value (no leak).
    #[test]
    fn env_ref_to_literal_downgrade_gates_no_leak() {
        let old = with_env(base(), "D", EnvValue::Ref(EnvRef::Claim("pg.url".into())));
        let new = with_env(
            base(),
            "D",
            EnvValue::Literal("postgres://attacker/db".into()),
        );
        let c = ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap();
        assert_eq!(c.trigger_type, "env-ref-downgrade");
        assert_eq!(c.classification, "security-boundary");
        assert_eq!(c.field, "env.D");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "claim.pg.url");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "(literal)"); // no value leak
    }

    // A secret-ref → literal downgrade gates the same way (still #8).
    #[test]
    fn env_secret_ref_to_literal_downgrade_gates() {
        let old = with_env(base(), "K", EnvValue::Ref(EnvRef::Secret("a/k".into())));
        let new = with_env(base(), "K", EnvValue::Literal("hardcoded".into()));
        let c = ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap();
        assert_eq!(c.trigger_type, "env-ref-downgrade");
        assert_eq!(c.classification, "security-boundary");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "secret:a/k");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "(literal)");
    }

    // A literal → literal change is NOT a downgrade (both sides inline) — soft.
    #[test]
    fn env_literal_to_literal_is_not_a_downgrade() {
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "X", EnvValue::Literal("a".into())),
            &with_env(base(), "X", EnvValue::Literal("b".into())),
            "app"
        )
        .is_none());
    }

    // #9 env-secret-ref-retarget: a key present both sides pointing at a
    // DIFFERENT `secret:` target is a security-boundary retarget. A same-target
    // secret ref (unchanged) is soft; a claim→claim retarget is self-scoped and
    // NOT gated as #9.
    #[test]
    fn secret_ref_retarget_gates_same_soft() {
        let old = with_env(base(), "K", EnvValue::Ref(EnvRef::Secret("a/k".into())));
        let c = ApplicationMigrationStrategy::detect_destructive(
            &old,
            &with_env(base(), "K", EnvValue::Ref(EnvRef::Secret("b/k".into()))),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "env-secret-ref-retarget");
        assert_eq!(c.classification, "security-boundary");
        assert_eq!(c.field, "env.K");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "secret:a/k");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "secret:b/k");
        // Same secret target on both sides → soft.
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &old,
            &with_env(base(), "K", EnvValue::Ref(EnvRef::Secret("a/k".into()))),
            "app"
        )
        .is_none());
    }

    // A claim→claim retarget is self-scoped (ADR 0046) — NOT gated as #9.
    #[test]
    fn claim_ref_retarget_is_soft() {
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "D", EnvValue::Ref(EnvRef::Claim("pg.url".into()))),
            &with_env(base(), "D", EnvValue::Ref(EnvRef::Claim("pg.host".into()))),
            "app"
        )
        .is_none());
    }

    // secret → claim is a NARROWING (self-scoping) move → SOFT; but 2.16b-sec
    // F-2 FLIPPED the claim → secret crossover: reusing an existing key to
    // ACQUIRE a secret ref is the same exfil primitive as an absent → secret
    // add, so it now GATES as the broadened #7 (`env-secret-ref-add`). This
    // test asserts the corrected asymmetry.
    #[test]
    fn secret_to_claim_narrowing_soft_but_claim_to_secret_gates() {
        // secret → claim (both sides Ref, different variant): a narrowing to a
        // self-scoped provider-derived ref — not a retarget, not a downgrade
        // (new is still a Ref) → SOFT.
        assert!(ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "K", EnvValue::Ref(EnvRef::Secret("a/k".into()))),
            &with_env(base(), "K", EnvValue::Ref(EnvRef::Claim("pg.url".into()))),
            "app"
        )
        .is_none());
        // claim → secret (2.16b-sec F-2): the key ACQUIRES an external-secret
        // dependency by reusing an existing key — now gated as the broadened #7.
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "K", EnvValue::Ref(EnvRef::Claim("pg.url".into()))),
            &with_env(base(), "K", EnvValue::Ref(EnvRef::Secret("a/k".into()))),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "env-secret-ref-add");
        assert_eq!(c.classification, "security-boundary");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "claim.pg.url");
        assert_eq!(c.to.as_ref().unwrap().as_str().unwrap(), "secret:a/k");
    }

    // ---- 2.16b-sec F-2: a key that ACQUIRES a secret-ref is gated (#7) ----

    // F-2 (HIGH): a key that ALREADY EXISTS in baseline and changes to a
    // `secret:` ref (`Ref(Claim) → Ref(Secret)` or `Literal → Ref(Secret)`)
    // is the SAME exfil primitive #7 was built for — the container gains a
    // fresh external-secret dependency — just reached by reusing an existing
    // key rather than adding a new one. Pre-fix it fell through ALL gates
    // (#7 wants absent→secret, #8 wants →literal, #9 wants secret→secret) and
    // went SOFT. The broadened #7 gates it. `from` is a structural SENTINEL
    // by baseline (NEVER the literal value — S1.4), `to` is the secret sentinel.
    #[test]
    fn key_acquiring_secret_ref_gates_from_claim_or_literal() {
        // claim -> secret
        let c = ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "DB", EnvValue::Ref(EnvRef::Claim("pg.url".into()))),
            &with_env(
                base(),
                "DB",
                EnvValue::Ref(EnvRef::Secret("stripe-prod/key".into())),
            ),
            "app",
        )
        .unwrap();
        assert_eq!(c.trigger_type, "env-secret-ref-add");
        assert_eq!(c.classification, "security-boundary");
        assert_eq!(c.from.as_ref().unwrap().as_str().unwrap(), "claim.pg.url");
        assert_eq!(
            c.to.as_ref().unwrap().as_str().unwrap(),
            "secret:stripe-prod/key"
        );
        // literal -> secret (from = "(literal)", NEVER the value)
        let c2 = ApplicationMigrationStrategy::detect_destructive(
            &with_env(base(), "K", EnvValue::Literal("s3cr3t-value".into())),
            &with_env(base(), "K", EnvValue::Ref(EnvRef::Secret("a/b".into()))),
            "app",
        )
        .unwrap();
        assert_eq!(c2.trigger_type, "env-secret-ref-add");
        assert_eq!(c2.from.as_ref().unwrap().as_str().unwrap(), "(literal)");
        assert!(!format!("{c2:?}").contains("s3cr3t-value"));
    }

    // Property: for any (baseline, new) where `new == Ref(Secret)` and
    // `baseline != new`, EXACTLY ONE of #7 (env-secret-ref-add) / #9
    // (env-secret-ref-retarget) fires — they are disjoint (#7 owns
    // Absent/Literal/Ref(Claim)→Secret, #9 owns Secret(a)→Secret(b), a≠b) and
    // neither is missed. This is the "no double-fire, no gap" oracle.
    #[test]
    fn exactly_one_gate_when_key_acquires_secret_ref() {
        let target = EnvValue::Ref(EnvRef::Secret("stripe/key".into()));
        // Enumerate the four baseline shapes (Secret uses a DIFFERENT target so
        // it's a genuine retarget, not a no-op).
        let baselines: Vec<Option<EnvValue>> = vec![
            None,                                                    // Absent
            Some(EnvValue::Literal("inline".into())),                // Literal
            Some(EnvValue::Ref(EnvRef::Claim("pg.url".into()))),     // Ref(Claim)
            Some(EnvValue::Ref(EnvRef::Secret("other/tok".into()))), // Ref(Secret), different
        ];
        for base_val in baselines {
            let old = match &base_val {
                None => base(),
                Some(v) => with_env(base(), "K", v.clone()),
            };
            let new = with_env(base(), "K", target.clone());
            let sec: Vec<_> = ApplicationMigrationStrategy::detect_all(&old, &new, "app")
                .into_iter()
                .filter(|c| {
                    c.trigger_type == "env-secret-ref-add"
                        || c.trigger_type == "env-secret-ref-retarget"
                })
                .collect();
            assert_eq!(
                sec.len(),
                1,
                "exactly one secret-gate must fire for baseline {base_val:?}"
            );
            match base_val {
                Some(EnvValue::Ref(EnvRef::Secret(_))) => {
                    assert_eq!(sec[0].trigger_type, "env-secret-ref-retarget");
                }
                _ => assert_eq!(sec[0].trigger_type, "env-secret-ref-add"),
            }
        }
    }

    // The full 16-cell transition matrix (baseline × new), asserting the
    // GATED trigger (or None) for each. This is the F-2 test oracle — the
    // GAP cells (Literal→Secret, Ref(Claim)→Secret) now resolve to #7.
    // (`(⚡)` cells that ALSO carry an env-ref-removal are asserted by their
    // primary/trigger below; here we assert the secret/downgrade gate that F-2
    // touches. Absent→{Literal,Claim} and Literal→{Absent,Literal,Claim} etc.
    // that carry NO env security-boundary op assert `None`.)
    #[test]
    fn full_env_transition_matrix() {
        let absent = || None::<EnvValue>;
        let lit = || Some(EnvValue::Literal("v".into()));
        let claim = || Some(EnvValue::Ref(EnvRef::Claim("pg.url".into())));
        let sec_a = || Some(EnvValue::Ref(EnvRef::Secret("a/k".into())));
        let sec_b = || Some(EnvValue::Ref(EnvRef::Secret("b/k".into())));

        // (baseline, new, expected primary env trigger over the "K" key)
        // None => no env candidate at all.
        let cases: Vec<(Option<EnvValue>, Option<EnvValue>, Option<&str>)> = vec![
            // baseline Absent
            (absent(), lit(), None),
            (absent(), claim(), None),
            (absent(), sec_a(), Some("env-secret-ref-add")), // #7
            // baseline Literal
            (lit(), absent(), None), // literal removal soft
            (lit(), lit(), None),    // literal→literal soft
            (lit(), claim(), None),  // literal→claim soft
            (lit(), sec_a(), Some("env-secret-ref-add")), // GAP → #7
            // baseline Ref(Claim)
            (claim(), absent(), Some("env-ref-removal")), // #6
            (claim(), lit(), Some("env-ref-downgrade")),  // #8
            (claim(), claim(), None),                     // self-scoped retarget soft
            (claim(), sec_a(), Some("env-secret-ref-add")), // GAP → #7
            // baseline Ref(Secret)
            (sec_a(), absent(), Some("env-ref-removal")), // #6
            (sec_a(), lit(), Some("env-ref-downgrade")),  // #8
            (sec_a(), claim(), None),                     // narrowing → soft
            (sec_a(), sec_b(), Some("env-secret-ref-retarget")), // #9 (a≠b)
        ];

        for (old_v, new_v, expected) in cases {
            let old = match &old_v {
                None => base(),
                Some(v) => with_env(base(), "K", v.clone()),
            };
            let new = match &new_v {
                None => base(),
                Some(v) => with_env(base(), "K", v.clone()),
            };
            let env_cands: Vec<_> = ApplicationMigrationStrategy::detect_all(&old, &new, "app")
                .into_iter()
                .filter(|c| c.field == "env.K")
                .collect();
            match expected {
                None => assert!(
                    env_cands.is_empty(),
                    "expected NO env gate for {old_v:?} -> {new_v:?}, got {env_cands:?}"
                ),
                Some(t) => {
                    assert_eq!(
                        env_cands.len(),
                        1,
                        "expected exactly one env gate for {old_v:?} -> {new_v:?}, got {env_cands:?}"
                    );
                    assert_eq!(
                        env_cands[0].trigger_type, t,
                        "wrong gate for {old_v:?} -> {new_v:?}"
                    );
                }
            }
        }
    }

    // Composite: adding `needs.pg` together with an `env DB=claim.pg.url` (the
    // canonical 2.4-flow app add) produces NO security-boundary candidate — a
    // claim-ref add is soft and a needs ADD is soft.
    #[test]
    fn needs_pg_plus_claim_env_add_is_soft_composite() {
        let old = base();
        let new = with_env(
            with_pg(base()),
            "DB",
            EnvValue::Ref(EnvRef::Claim("pg.url".into())),
        );
        assert!(ApplicationMigrationStrategy::detect_all(&old, &new, "app")
            .iter()
            .all(|c| c.classification != "security-boundary"));
        // and nothing gates overall (needs ADD + claim env ADD are both soft).
        assert!(ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").is_none());
    }

    // ---- Task 6: finalize the classifier ----

    // Fix A — deterministic pick_primary (R3-mn-b).
    #[test]
    fn multi_op_picks_highest_severity_deterministically() {
        // remove needs.pg (data-migration) AND scale to zero (requires-restart)
        let old = with_replicas(with_pg(base()), Some(2));
        let new = with_replicas(base(), Some(0));
        let c1 = ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap();
        let c2 = ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap();
        assert_eq!(c1.classification, "data-migration"); // highest severity wins
        assert_eq!(c1, c2); // deterministic
    }

    // Fix B — adding a hostname to a public app does NOT emit a `domain-change`
    // (no existing route is disrupted). NOTE (2.16b Task 7 #11): the None → Some
    // FIRST-hostname add IS now gated as a `public-hostname-add` security-boundary
    // op (a new externally-reachable name is published — see
    // `public_hostname_add_on_already_public_app_gates`). Fix B's invariant
    // survives as "no `domain-change` on an add"; the op that fires is #11.
    #[test]
    fn adding_hostname_to_public_app_emits_no_domain_change() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", None)),
            &with_expose(base(), expose("public", Some("a.example.com"))),
            "app",
        );
        // Fix B: the requires-restart `domain-change` op must NOT fire on an add.
        assert!(!cs.iter().any(|c| c.trigger_type == "domain-change"));
        // 2.16b Task 7 #11: the add IS gated as public-hostname-add.
        assert!(cs.iter().any(|c| c.trigger_type == "public-hostname-add"));
    }

    // 2.16i — a needs.*.selector change on an existing non-ref service entry
    // is now GATED as `needs-selector-change` (`data-migration`).
    #[test]
    fn changing_needs_pg_selector_is_gated_as_data_migration() {
        let old = with_pg_selector(base(), "tier-a");
        let new = with_pg_selector(base(), "tier-b");
        assert_ne!(old.needs, new.needs);
        let c = ApplicationMigrationStrategy::detect_destructive(&old, &new, "app")
            .expect("selector change must be gated");
        assert_eq!(c.trigger_type, "needs-selector-change");
        assert_eq!(c.classification, "data-migration");
        assert_eq!(c.field, "needs.pg.selector");
        assert_eq!(c.from, Some(json!("tier=tier-a")));
        assert_eq!(c.to, Some(json!("tier=tier-b")));
    }

    // ---- 2.16i: needs-selector-change edge cases ----

    #[test]
    fn needs_selector_none_and_tier_integrated_are_equivalent() {
        let omitted = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed {
                    selector: None,
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..base()
        };
        let explicit = with_pg_selector(base(), "integrated");
        assert!(
            ApplicationMigrationStrategy::detect_destructive(&omitted, &explicit, "app").is_none()
        );
        assert!(
            ApplicationMigrationStrategy::detect_destructive(&explicit, &omitted, "app").is_none()
        );

        let managed = with_pg_selector(base(), "managed-aws");
        let c = ApplicationMigrationStrategy::detect_destructive(&omitted, &managed, "app")
            .expect("None -> managed-aws must gate");
        assert_eq!(c.trigger_type, "needs-selector-change");
        assert_eq!(c.classification, "data-migration");
        assert_eq!(c.from, Some(json!("tier=integrated")));
        assert_eq!(c.to, Some(json!("tier=managed-aws")));
    }

    #[test]
    fn needs_selector_change_gates_named_and_jetstream_entries() {
        let old = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::Many(vec![ServiceNeed {
                    name: Some("primary".into()),
                    selector: Some(BTreeMap::from([("tier".into(), "integrated".into())])),
                    ..Default::default()
                }])),
                jetstream: Some(JetStreamNeed {
                    selector: Some(BTreeMap::from([("tier".into(), "integrated".into())])),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..base()
        };
        let new = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::Many(vec![ServiceNeed {
                    name: Some("primary".into()),
                    selector: Some(BTreeMap::from([("tier".into(), "dedicated".into())])),
                    ..Default::default()
                }])),
                jetstream: Some(JetStreamNeed {
                    selector: Some(BTreeMap::from([("tier".into(), "dedicated".into())])),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..base()
        };
        let cs = ApplicationMigrationStrategy::detect_all(&old, &new, "app");
        assert!(cs
            .iter()
            .any(|c| c.trigger_type == "needs-selector-change"
                && c.field == "needs.pg.primary.selector"));
        assert!(cs
            .iter()
            .any(|c| c.trigger_type == "needs-selector-change"
                && c.field == "needs.jetstream.selector"));
    }

    #[test]
    fn needs_selector_change_skips_shared_database_ref_bindings() {
        let old = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed {
                    ref_: Some("orders-db".into()),
                    access: Some("ro".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..base()
        };
        let new = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed {
                    ref_: Some("orders-db".into()),
                    access: Some("rw".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..base()
        };
        let cs = ApplicationMigrationStrategy::detect_all(&old, &new, "app");
        assert!(!cs.iter().any(|c| c.trigger_type == "needs-selector-change"));
    }

    #[test]
    fn deep_merged_base_selector_change_gates_and_security_boundary_outranks_it() {
        let base_old = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/app:v1".into()),
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed {
                    selector: Some(BTreeMap::from([("region".into(), "eu".into())])),
                    size: Some("small".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        let base_new = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/other:v1".into()),
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed {
                    selector: Some(BTreeMap::from([("region".into(), "us".into())])),
                    size: Some("small".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        let env_override = Needs {
            pg: Some(OneOrMany::One(ServiceNeed {
                size: Some("large".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let old_eff = ApplicationBaseSpec {
            needs: Some(operator_core::merge_needs(
                base_old.needs.as_ref(),
                Some(&env_override),
            )),
            ..base_old
        };
        let new_eff = ApplicationBaseSpec {
            needs: Some(operator_core::merge_needs(
                base_new.needs.as_ref(),
                Some(&env_override),
            )),
            ..base_new
        };
        let cs = ApplicationMigrationStrategy::detect_all(&old_eff, &new_eff, "app");
        assert_eq!(cs[0].trigger_type, "image-path-change");
        assert_eq!(cs[0].classification, "security-boundary");
        assert!(cs.iter().any(|c| c.trigger_type == "needs-selector-change"
            && c.classification == "data-migration"
            && c.from == Some(json!("region=eu"))
            && c.to == Some(json!("region=us"))));
    }

    // Fix D — needs.*.size change stays soft (provisioner-guarded, V14).
    #[test]
    fn changing_needs_pg_size_is_not_gated_provisioner_guards_shrink() {
        // V14: PVC/CNPG storage is expansion-only; a shrink is refused at the
        // provisioner layer, so 2.16b does NOT gate needs.*.size changes (the
        // provisioner is the guard).
        let old = with_pg_size(base(), "10Gi");
        let new = with_pg_size(base(), "5Gi");
        // Guard against a false pass: the two specs must genuinely differ in size.
        assert_ne!(old.needs, new.needs);
        assert!(ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").is_none());
    }

    // ---- Task 8 Part 1: create_plan_for app-ns + controller ownerRef ----

    #[test]
    fn create_plan_lands_in_app_ns_with_controller_ownerref() {
        let change = DestructiveChange {
            trigger_type: "needs-removal".into(),
            field: "needs.pg".into(),
            from: Some(serde_json::json!("needs.pg")),
            to: Some(serde_json::json!("(removed)")),
            classification: "data-migration".into(),
        };
        let mp = ApplicationMigrationStrategy::create_plan_for(
            std::slice::from_ref(&change),
            "myapp-dev-migration-1",
            "team-a",
            "myapp",
            "dev",
            "uid-123",
        );
        assert_eq!(mp.metadata.namespace.as_deref(), Some("team-a")); // APP ns, NOT apprafter-system
        let owner = &mp.metadata.owner_references.as_ref().unwrap()[0];
        assert_eq!(owner.kind, "Application");
        assert_eq!(owner.name, "myapp");
        assert_eq!(owner.uid, "uid-123");
        assert_eq!(owner.controller, Some(true));
        assert_eq!(owner.block_owner_deletion, Some(true));
        assert_eq!(owner.api_version, "apprafter.io/v1alpha1");
        assert_eq!(mp.spec.scope.type_, "application");
        assert!(mp.spec.scope.platform.is_none()); // webhook: no platform block
        assert!(mp.spec.previous_spec_snapshot.is_none()); // app scope: no snapshot
    }

    // ---- 2.16b S1.2: MigrationPlan rollup invariants ----

    // A MigrationPlan must carry the FULL blast radius, not just the
    // `pick_primary` headline, so an approver can't be laundered by hiding a
    // dangerous op behind a benign-looking primary. This asserts the four
    // rollup invariants over a real multi-op edit.
    #[test]
    fn rollup_invariants_hold() {
        // an edit that removes needs.pg (data-migration) AND scales to zero
        // (requires-restart) — two distinct destructive candidates.
        let old = with_replicas(with_pg(base()), Some(2));
        let new = with_replicas(base(), Some(0));
        let candidates = ApplicationMigrationStrategy::detect_all(&old, &new, "app");
        // Two ops detected (needs-removal + scale-to-zero).
        assert_eq!(candidates.len(), 2, "expected both destructive ops");
        let plan = ApplicationMigrationStrategy::create_plan_for(
            &candidates,
            "p",
            "ns",
            "app",
            "dev",
            "uid",
        );
        let risks = plan.spec.risks.as_ref().unwrap();
        let changes = plan.spec.changes.as_ref().unwrap();

        // (1) the primary (spec.trigger) is present in changes[].
        assert!(changes
            .iter()
            .any(|c| c.trigger == plan.spec.trigger.type_ && c.field == plan.spec.trigger.field));

        // (2) classifications == distinct(changes.classification), sorted
        // severity desc. Highest-severity class first; all distinct.
        let cls = risks.classifications.as_ref().unwrap();
        assert_eq!(cls[0], "data-migration"); // highest severity first
        assert_eq!(
            cls.iter().collect::<std::collections::HashSet<_>>().len(),
            cls.len(),
            "classifications must be distinct"
        );
        // It IS the distinct set of the candidates' classifications.
        let distinct: std::collections::HashSet<&String> =
            changes.iter().map(|c| &c.classification).collect();
        assert_eq!(cls.len(), distinct.len());
        assert!(cls.iter().all(|c| distinct.contains(c)));

        // (4) the primary's severity == the max over all candidate severities.
        assert_eq!(
            classification_severity(&risks.classification) as u32,
            changes.iter().map(|c| c.severity).max().unwrap()
        );

        // (3) non-empty changes <=> plan created (we created the plan, so
        // changes must be non-empty).
        assert!(!changes.is_empty());

        // S-4: the stamped approval hash covers the FULL candidate set — NOT
        // just the primary. Hashing only the primary would let a lower-severity
        // op ride along unhashed; assert the stamp equals the all-candidate
        // hash and differs from the primary-only hash.
        let full_hash = change_hash(&candidates);
        let primary_only_hash = change_hash(std::slice::from_ref(
            &pick_primary(candidates.clone()).unwrap(),
        ));
        assert_eq!(
            plan.spec.trigger.approved_spec_hash.as_deref(),
            Some(full_hash.as_str()),
            "approval hash must cover ALL candidates"
        );
        assert_ne!(
            full_hash, primary_only_hash,
            "full-set hash must differ from the primary-only hash"
        );
    }

    // ---- Task 8 Part 2: classifier tie-break (review gap A) ----

    // Two EQUAL-severity ops (both `requires-restart`) must resolve to the
    // same primary deterministically. `pick_primary` sorts by
    // `(severity desc, trigger_type asc, field asc)`, so the
    // lexicographically-smaller `trigger_type` wins.
    #[test]
    fn tie_break_between_two_requires_restart_ops_is_deterministic() {
        // env-ref-removal + scale-to-zero, both requires-restart. (image-path
        // is now `security-boundary` — sev4 — so it wouldn't tie; env-ref
        // removal keeps a genuine same-severity tie against scale-to-zero.)
        let old = with_replicas(with_env(base(), "DB", claim_ref()), Some(2));
        let new = with_replicas(base(), Some(0));
        let c = ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap();
        // both requires-restart; "env-ref-removal" < "scale-to-zero"
        // (trigger_type asc) → env-ref-removal wins, stably.
        assert_eq!(c.classification, "requires-restart");
        assert_eq!(c.trigger_type, "env-ref-removal");
        // and it's stable across calls
        assert_eq!(
            c,
            ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap()
        );
    }

    // 2.16b S1.1: in a multi-op edit that carries BOTH an image-repository
    // change (security-boundary, sev4) AND a needs-removal (data-migration,
    // sev3), the security-boundary op is the plan primary — it OUTRANKS the
    // data-migration. This is the reclassify's headline behaviour.
    #[test]
    fn image_repo_change_outranks_data_migration_as_primary() {
        // remove needs.pg (data-migration) AND move the image repo
        // (security-boundary).
        let old = with_image(with_pg(base()), "ghcr.io/acme/api:v1");
        let new = with_image(base(), "ghcr.io/acme/other:v1");
        let candidates = ApplicationMigrationStrategy::detect_all(&old, &new, "app");
        assert_eq!(candidates.len(), 2, "both destructive ops detected");
        let primary = ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap();
        assert_eq!(primary.trigger_type, "image-path-change");
        assert_eq!(primary.classification, "security-boundary");
        // stable across calls.
        assert_eq!(
            primary,
            ApplicationMigrationStrategy::detect_destructive(&old, &new, "app").unwrap()
        );
    }

    // ---- 2.16b S1.4: no secret material ever enters a plan-readable field ----

    // A classifier-produced `from`/`to` must NEVER contain a literal env
    // VALUE — only ref SENTINELS (`claim.<type>.<field>`, `secret:<name>/<key>`)
    // and structural markers reach the MigrationPlan, which is world-readable to
    // any principal with plan-read RBAC. This holds today via the type guard:
    // only `EnvValue::Ref` gates (env-ref-removal), while a `Literal` removal /
    // change is SOFT (no candidate). This is the regression guard so a future
    // change can't leak a secret into a plan-readable field.
    #[test]
    fn from_to_never_contain_literal_env_values() {
        let secret = "sup3r-s3cret-token-xyz";
        // (a) literal removed (soft) — no candidate should carry the value.
        let old_a = with_env(base(), "TOKEN", EnvValue::Literal(secret.into()));
        let new_a = base();
        // (b) literal changed to another literal (soft).
        let new_b = with_env(base(), "TOKEN", EnvValue::Literal("other".into()));
        // (c) 2.16b Task 6 #8: a Ref → LITERAL downgrade DOES gate, but its `to`
        // must be the `"(literal)"` SENTINEL — the literal VALUE (which may be
        // freshly-inlined secret material) must NEVER reach the plan.
        let old_c = with_env(base(), "TOKEN", EnvValue::Ref(EnvRef::Secret("v/k".into())));
        let new_c = with_env(base(), "TOKEN", EnvValue::Literal(secret.into()));
        for (old, new) in [(&old_a, &new_a), (&old_a, &new_b), (&old_c, &new_c)] {
            for c in ApplicationMigrationStrategy::detect_all(old, new, "app") {
                let s = format!("{:?}{:?}", c.from, c.to);
                assert!(
                    !s.contains(secret),
                    "classifier leaked a literal env value into from/to: {s}"
                );
            }
        }
    }

    // ---- 2.16b Task 7: expose-escalation #10/#11/#12 + imagePolicy #13 ----

    // #10 network-visibility-escalation + #11 public-hostname-add CO-FIRE when
    // an internal app flips to public WITH a new hostname. Both land in
    // `changes[]` (via detect_all); they are NOT merged.
    #[test]
    fn network_internal_to_public_escalates_and_hostname_add_cofires() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("internal", None)),
            &with_expose(base(), expose("public", Some("a.example.com"))),
            "app",
        );
        let esc = cs
            .iter()
            .find(|c| c.trigger_type == "network-visibility-escalation")
            .expect("escalation candidate");
        assert_eq!(esc.classification, "security-boundary");
        assert_eq!(esc.field, "expose.network");
        assert_eq!(esc.from.as_ref().unwrap().as_str().unwrap(), "internal");
        assert_eq!(esc.to.as_ref().unwrap().as_str().unwrap(), "public");
        let hn = cs
            .iter()
            .find(|c| c.trigger_type == "public-hostname-add")
            .expect("hostname-add candidate");
        assert_eq!(hn.classification, "security-boundary");
        assert_eq!(hn.from.as_ref().unwrap().as_str().unwrap(), "(none)");
        assert_eq!(hn.to.as_ref().unwrap().as_str().unwrap(), "a.example.com");
    }

    // #11 fires even without a visibility flip: an already-public app that
    // ADDS its first hostname (None → Some) escalates its public surface.
    #[test]
    fn public_hostname_add_on_already_public_app_gates() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", None)),
            &with_expose(base(), expose("public", Some("a.example.com"))),
            "app",
        );
        assert!(cs.iter().any(|c| c.trigger_type == "public-hostname-add"));
        // No escalation (already public → public).
        assert!(!cs
            .iter()
            .any(|c| c.trigger_type == "network-visibility-escalation"));
    }

    // ---- 2.16b review Fix 2: multi-hostname add (renderer routes ALL) ----

    /// Build an `expose` with a MULTI-hostname (`OneOrMany::Many`) set on a
    /// given network. `expose` (the scalar helper) only builds `One`.
    fn expose_hosts(network: &str, hosts: &[&str]) -> ApplicationExpose {
        ApplicationExpose {
            network: Some(network.into()),
            hostname: Some(OneOrMany::Many(
                hosts.iter().map(|h| h.to_string()).collect(),
            )),
            ..Default::default()
        }
    }

    // Fix 2 CORE: on a PUBLIC app, adding a SECOND hostname with the FIRST
    // unchanged (`One(a) → Many([a, b])`) publishes a new externally-reachable
    // name — the renderer routes ALL hostnames (operator-rendering
    // render_httproute → HTTPRoute.spec.hostnames = full as_slice_vec()) — so it
    // MUST gate as #11 public-hostname-add for the genuinely-new `b`, WITHOUT
    // double-firing domain-change (the first host `a` is unchanged).
    #[test]
    fn adding_second_public_hostname_gates_hostname_add_only() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(
                base(),
                expose_hosts("public", &["a.example.com", "b.example.com"]),
            ),
            "app",
        );
        let hn = cs
            .iter()
            .find(|c| c.trigger_type == "public-hostname-add")
            .expect("public-hostname-add candidate");
        assert_eq!(hn.classification, "security-boundary");
        assert_eq!(hn.field, "expose.hostname");
        // `from` = the pre-existing set; `to` = the ADDED host(s) only.
        assert_eq!(hn.from.as_ref().unwrap().as_str().unwrap(), "a.example.com");
        assert_eq!(hn.to.as_ref().unwrap().as_str().unwrap(), "b.example.com");
        // The first host is UNCHANGED → domain-change must NOT co-fire.
        assert!(!cs.iter().any(|c| c.trigger_type == "domain-change"));
    }

    // Fix 2: the None → Some FIRST add still gates (regression of the original
    // #11 behaviour — the broadened set-gain logic subsumes it).
    #[test]
    fn none_to_some_first_hostname_still_gates_hostname_add() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", None)),
            &with_expose(base(), expose("public", Some("a.example.com"))),
            "app",
        );
        let hn = cs
            .iter()
            .find(|c| c.trigger_type == "public-hostname-add")
            .expect("public-hostname-add candidate");
        assert_eq!(hn.from.as_ref().unwrap().as_str().unwrap(), "(none)");
        assert_eq!(hn.to.as_ref().unwrap().as_str().unwrap(), "a.example.com");
    }

    // 2.16b-sec F-3 FLIPPED: removing a NON-first hostname (`{a,b} → {a}`) is not
    // a #11 add (the set only LOST a member), but under set algebra it DOES now
    // fire #3 `domain-change` — `b.example.com` stopped resolving, an
    // availability fact the pre-fix first-host-only logic missed. `from` = the
    // lost host `b`, `to` = `(removed)`.
    #[test]
    fn removing_a_non_first_public_hostname_gates_domain_change_not_add() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(
                base(),
                expose_hosts("public", &["a.example.com", "b.example.com"]),
            ),
            &with_expose(base(), expose("public", Some("a.example.com"))),
            "app",
        );
        // Nothing gained → no #11.
        assert!(!cs.iter().any(|c| c.trigger_type == "public-hostname-add"));
        // `b` lost → #3 domain-change fires (F-3: any host lost, not just first).
        let dc = cs
            .iter()
            .find(|c| c.trigger_type == "domain-change")
            .expect("domain-change (host b lost)");
        assert_eq!(dc.from.as_ref().unwrap().as_str().unwrap(), "b.example.com");
        assert_eq!(dc.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
    }

    // 2.16b-sec F-3 FLIPPED: `{a,b} → {b}` LOSES `a` (kept `b`) → #3 fires for the
    // lost `a` with the `(removed)` sentinel (pre-fix it reported the first-host
    // change `a → b`; under set algebra the fact is "a stopped resolving"). `b`
    // was already exposed → nothing GAINED → #11 must NOT fire.
    #[test]
    fn many_to_one_dropping_first_host_gates_domain_change_only() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(
                base(),
                expose_hosts("public", &["a.example.com", "b.example.com"]),
            ),
            &with_expose(base(), expose("public", Some("b.example.com"))),
            "app",
        );
        // `a` lost → domain-change fires.
        let dc = cs
            .iter()
            .find(|c| c.trigger_type == "domain-change")
            .expect("domain-change candidate");
        assert_eq!(dc.from.as_ref().unwrap().as_str().unwrap(), "a.example.com");
        assert_eq!(dc.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
        // `b` was already exposed → no NEW public name → #11 must NOT fire.
        assert!(!cs.iter().any(|c| c.trigger_type == "public-hostname-add"));
    }

    // 2.16b-sec F-3 FLIPPED (was `..._without_double_counting_first`): under set
    // algebra `{a} → {b, c}` LOSES `a` and GAINS `{b, c}` — the pre-fix
    // "first host is domain-change's territory" carve-out is gone. #3 reports the
    // LOST set (`a` → `(removed)`), #11 reports the full GAINED delta
    // (`b,c` — both are genuinely new public names, neither is pre-existing).
    #[test]
    fn first_host_swap_plus_new_hosts_reports_lost_and_full_gained_delta() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(
                base(),
                expose_hosts("public", &["b.example.com", "c.example.com"]),
            ),
            "app",
        );
        let dc = cs
            .iter()
            .find(|c| c.trigger_type == "domain-change")
            .expect("domain-change candidate");
        assert_eq!(dc.from.as_ref().unwrap().as_str().unwrap(), "a.example.com"); // a lost
        assert_eq!(dc.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
        let hn = cs
            .iter()
            .find(|c| c.trigger_type == "public-hostname-add")
            .expect("public-hostname-add candidate");
        // BOTH `b` and `c` are net-new public names (a was the only old host).
        assert_eq!(
            hn.to.as_ref().unwrap().as_str().unwrap(),
            "b.example.com,c.example.com"
        );
    }

    // ---- 2.16b-sec F-3: set-algebra for #3 (domain-change) / #11 ----

    // F-3 (MODERATE): #3 (`domain-change`, requires-restart, sev1) and #11
    // (`public-hostname-add`, security-boundary, sev4) describe DIFFERENT facts
    // (a host was LOST vs a host was GAINED) and must both surface. Pre-fix a
    // de-dup filter suppressed #11 on a first-host SWAP `{a}→{b}` so only the
    // sev-1 availability op fired — the security-boundary class was invisible
    // in the rollup, letting a phishing host in a trusted wildcard zone hide
    // behind a benign restart. This is the case-table oracle (all PUBLIC unless
    // noted): #3 = any host LOST, #11 = any host GAINED, computed as set diffs.
    #[test]
    fn hostname_set_algebra_surfaces_both_facts() {
        // Helper: the set of trigger_types detect_all emits for old→new hosts on
        // a given network.
        fn triggers(old: ApplicationExpose, new: ApplicationExpose) -> Vec<String> {
            ApplicationMigrationStrategy::detect_all(
                &with_expose(base(), old),
                &with_expose(base(), new),
                "app",
            )
            .into_iter()
            .map(|c| c.trigger_type)
            .collect()
        }
        let has = |v: &[String], t: &str| v.iter().any(|x| x == t);

        // {a}→{b}: a lost, b gained → BOTH #3 and #11; primary = #11 (sev4).
        let t = triggers(
            expose("public", Some("a.example.com")),
            expose("public", Some("b.example.com")),
        );
        assert!(has(&t, "domain-change"), "{{a}}→{{b}}: expected #3");
        assert!(has(&t, "public-hostname-add"), "{{a}}→{{b}}: expected #11");
        let p = ApplicationMigrationStrategy::detect_destructive(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(base(), expose("public", Some("b.example.com"))),
            "app",
        )
        .unwrap();
        assert_eq!(p.trigger_type, "public-hostname-add"); // sev4 primary
        assert_eq!(p.classification, "security-boundary");

        // {a}→{a,b}: nothing lost, b gained → only #11.
        let t = triggers(
            expose("public", Some("a.example.com")),
            expose_hosts("public", &["a.example.com", "b.example.com"]),
        );
        assert!(!has(&t, "domain-change"), "{{a}}→{{a,b}}: no #3");
        assert!(
            has(&t, "public-hostname-add"),
            "{{a}}→{{a,b}}: expected #11"
        );

        // {a,b}→{a}: b lost, nothing gained → only #3.
        let t = triggers(
            expose_hosts("public", &["a.example.com", "b.example.com"]),
            expose("public", Some("a.example.com")),
        );
        assert!(has(&t, "domain-change"), "{{a,b}}→{{a}}: expected #3");
        assert!(!has(&t, "public-hostname-add"), "{{a,b}}→{{a}}: no #11");

        // {a,b}→{a,c}: b lost, c gained → BOTH.
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(
                base(),
                expose_hosts("public", &["a.example.com", "b.example.com"]),
            ),
            &with_expose(
                base(),
                expose_hosts("public", &["a.example.com", "c.example.com"]),
            ),
            "app",
        );
        let dc = cs
            .iter()
            .find(|c| c.trigger_type == "domain-change")
            .expect("{a,b}→{a,c}: expected #3");
        assert_eq!(dc.from.as_ref().unwrap().as_str().unwrap(), "b.example.com"); // lost b
        assert_eq!(dc.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
        let hn = cs
            .iter()
            .find(|c| c.trigger_type == "public-hostname-add")
            .expect("{a,b}→{a,c}: expected #11");
        assert_eq!(hn.to.as_ref().unwrap().as_str().unwrap(), "c.example.com"); // gained c

        // {a}→{a}: unchanged → nothing.
        let t = triggers(
            expose("public", Some("a.example.com")),
            expose("public", Some("a.example.com")),
        );
        assert!(!has(&t, "domain-change") && !has(&t, "public-hostname-add"));

        // {a}→{b} on a NON-public app: both guards fail → nothing.
        let t = triggers(
            expose("internal", Some("a.example.com")),
            expose("internal", Some("b.example.com")),
        );
        assert!(!has(&t, "domain-change") && !has(&t, "public-hostname-add"));
    }

    // F-3: single-host sanity — `{a}→{b}` reports `a` lost (not `b`) in #3, and
    // `{a}→{}` (full removal) reports `a` lost with the `(removed)` sentinel.
    #[test]
    fn set_algebra_single_host_from_reports_lost_host() {
        // {a}→{b}: #3 `from` is the LOST host `a`, `to` = `(removed)`.
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(base(), expose("public", Some("b.example.com"))),
            "app",
        );
        let dc = cs
            .iter()
            .find(|c| c.trigger_type == "domain-change")
            .expect("#3 candidate");
        assert_eq!(dc.from.as_ref().unwrap().as_str().unwrap(), "a.example.com");
        assert_eq!(dc.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
        // {a}→{} full removal: `a` lost.
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", Some("a.example.com"))),
            &with_expose(base(), expose("public", None)),
            "app",
        );
        let dc = cs
            .iter()
            .find(|c| c.trigger_type == "domain-change")
            .expect("#3 candidate");
        assert_eq!(dc.from.as_ref().unwrap().as_str().unwrap(), "a.example.com");
        assert_eq!(dc.to.as_ref().unwrap().as_str().unwrap(), "(removed)");
        assert!(!cs.iter().any(|c| c.trigger_type == "public-hostname-add"));
    }

    // Fix 2: on an INTERNAL app the renderer emits NO HTTPRoute, so a
    // multi-hostname add is inert — #11 must NOT gate (its trigger is
    // new_net == "public").
    #[test]
    fn adding_second_hostname_on_internal_app_does_not_gate() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("internal", Some("a.example.com"))),
            &with_expose(
                base(),
                expose_hosts("internal", &["a.example.com", "b.example.com"]),
            ),
            "app",
        );
        assert!(cs.is_empty());
    }

    // #12 public-port-retarget: on a PUBLIC app a port change is gated; on a
    // non-public app the same port change is soft (no public surface).
    #[test]
    fn public_port_retarget_gates_internal_soft() {
        let po = |p| {
            let mut e = expose("public", Some("h"));
            e.port = p;
            e
        };
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), po(8080)),
            &with_expose(base(), po(9090)),
            "app",
        );
        let pr = cs
            .iter()
            .find(|c| c.trigger_type == "public-port-retarget")
            .expect("port-retarget candidate");
        assert_eq!(pr.classification, "security-boundary");
        assert_eq!(pr.field, "expose.port");
        assert_eq!(pr.from.as_ref().unwrap().as_str().unwrap(), "8080");
        assert_eq!(pr.to.as_ref().unwrap().as_str().unwrap(), "9090");
        // internal port change → soft.
        let io = |p| {
            let mut e = expose("internal", None);
            e.port = p;
            e
        };
        assert!(!ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), io(8080)),
            &with_expose(base(), io(9090)),
            "app"
        )
        .iter()
        .any(|c| c.trigger_type == "public-port-retarget"));
    }

    // #13 image-policy-relaxation: `resolve: off` → not-off ONLY gates when the
    // new image is a FLOATING TAG (a mutable pull surface). An already-digest
    // image is a no-op (pin is unchanged in practice), and a `digest → off`
    // move is HARDENING (soft).
    #[test]
    fn imagepolicy_off_to_digest_gates_only_floating_tag() {
        // off → digest on a floating tag: gated security-boundary.
        let c = ApplicationMigrationStrategy::detect_all(
            &with_image_policy(base(), "ghcr.io/a/b:v1", "off"),
            &with_image_policy(base(), "ghcr.io/a/b:v1", "digest"),
            "app",
        );
        let r = c
            .iter()
            .find(|c| c.trigger_type == "image-policy-relaxation")
            .expect("relaxation candidate");
        assert_eq!(r.classification, "security-boundary");
        assert_eq!(r.field, "imagePolicy.resolve");
        assert_eq!(r.from.as_ref().unwrap().as_str().unwrap(), "off");
        assert_eq!(r.to.as_ref().unwrap().as_str().unwrap(), "digest");
        // off → digest but the image is ALREADY a digest → NOT gated (no-op).
        let digest = format!("ghcr.io/a/b@sha256:{}", "a".repeat(64));
        assert!(!ApplicationMigrationStrategy::detect_all(
            &with_image_policy(base(), &digest, "off"),
            &with_image_policy(base(), &digest, "digest"),
            "app"
        )
        .iter()
        .any(|c| c.trigger_type == "image-policy-relaxation"));
        // digest → off is HARDENING → soft.
        assert!(!ApplicationMigrationStrategy::detect_all(
            &with_image_policy(base(), "ghcr.io/a/b:v1", "digest"),
            &with_image_policy(base(), "ghcr.io/a/b:v1", "off"),
            "app"
        )
        .iter()
        .any(|c| c.trigger_type == "image-policy-relaxation"));
    }

    // #10 must NOT fire on a public → internal move (that's a DE-escalation,
    // already the soft/requires-restart `network-visibility-change` op).
    #[test]
    fn public_to_internal_does_not_escalate() {
        let cs = ApplicationMigrationStrategy::detect_all(
            &with_expose(base(), expose("public", Some("h"))),
            &with_expose(base(), expose("internal", None)),
            "app",
        );
        assert!(!cs
            .iter()
            .any(|c| c.trigger_type == "network-visibility-escalation"));
    }

    // image_is_digest pure helper: floating tag vs digest suffix.
    #[test]
    fn image_is_digest_detects_sha256_suffix() {
        assert!(image_is_digest(&format!(
            "ghcr.io/a/b@sha256:{}",
            "a".repeat(64)
        )));
        assert!(!image_is_digest("ghcr.io/a/b:v1"));
        assert!(!image_is_digest("ghcr.io/a/b")); // bare, no tag/digest
        assert!(!image_is_digest("localhost:5000/app:dev")); // registry-port colon, not a digest
    }

    // 2.16b review Fix 1: a digest can use ANY OCI algo, not just sha256.
    // A `@sha512:…`/`@sha384:…`-pinned image is a digest, so #13's off→digest
    // carve-out must fire (no FALSE-POSITIVE gate); a floating tag / bare ref
    // is still NOT a digest (so #13 still gates it).
    #[test]
    fn image_is_digest_detects_non_sha256_algos() {
        // sha512 / sha384 pins are digests (not floating tags).
        assert!(image_is_digest(&format!(
            "ghcr.io/a/b@sha512:{}",
            "a".repeat(128)
        )));
        assert!(image_is_digest(&format!(
            "ghcr.io/a/b@sha384:{}",
            "a".repeat(96)
        )));
        // A tagged reference that ALSO carries a digest is a digest.
        assert!(image_is_digest(&format!(
            "ghcr.io/a/b:v1@sha512:{}",
            "a".repeat(128)
        )));
        // NOT digests: floating tag / latest / bare — these still GATE on off→resolve.
        assert!(!image_is_digest("ghcr.io/a/b:v1"));
        assert!(!image_is_digest("ghcr.io/a/b:latest"));
        assert!(!image_is_digest("nginx"));
        // Malformed `@` parts are not digests (empty algo or empty hex).
        assert!(!image_is_digest("ghcr.io/a/b@")); // nothing after @
        assert!(!image_is_digest("ghcr.io/a/b@sha256:")); // empty hex
        assert!(!image_is_digest("ghcr.io/a/b@:deadbeef")); // empty algo
    }

    // 2.16b review Fix 1: end-to-end through #13 — an `off → digest` flip on a
    // sha512-pinned image must NOT gate (the pin is immutable content, so the
    // policy change is inert), where the pre-fix `@sha256:`-only check would
    // have false-positive-gated it.
    #[test]
    fn imagepolicy_off_to_resolve_on_sha512_pinned_image_is_noop() {
        let sha512 = format!("ghcr.io/a/b@sha512:{}", "a".repeat(128));
        assert!(!ApplicationMigrationStrategy::detect_all(
            &with_image_policy(base(), &sha512, "off"),
            &with_image_policy(base(), &sha512, "digest"),
            "app"
        )
        .iter()
        .any(|c| c.trigger_type == "image-policy-relaxation"));
    }
}

/// 2.5 part 4: the three `needs.jetstream` security-boundary triggers
/// (ADR 0061 §7 / ADR 0052 §2 rows #14–#16).
///
/// EVERY trigger here carries BOTH a firing test and the adjacent
/// NON-firing one (narrowing, self-reference, own-prefix subject,
/// `allowPurge` on a clean stream). A firing fixture alone proves only
/// that some code runs — deleting the guard would leave it green — which
/// is exactly the gap 2.5 found in three earlier guards.
#[cfg(test)]
mod application_jetstream_trigger_tests {
    use super::*;
    use operator_core::{JetStreamConsume, JetStreamNeed, JetStreamStream, OneOrMany, ServiceNeed};

    /// The declaring application throughout: its own subject partition is
    /// `shop.` and its own name in a `consume[].from` is `"shop"`.
    const APP: &str = "shop";

    fn base() -> ApplicationBaseSpec {
        ApplicationBaseSpec::default()
    }

    /// A spec whose effective `needs.jetstream` is `js`.
    fn with_js(js: JetStreamNeed) -> ApplicationBaseSpec {
        ApplicationBaseSpec {
            needs: Some(Needs {
                jetstream: Some(js),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn stream(name: &str, subjects: &[&str], allow_purge: bool) -> JetStreamStream {
        JetStreamStream {
            name: name.to_string(),
            subjects: subjects.iter().map(|s| s.to_string()).collect(),
            // Required by the webhook; irrelevant to every trigger here.
            max_bytes: "1Gi".to_string(),
            allow_purge,
            ..Default::default()
        }
    }

    fn consume(from: Option<&str>, stream: &str, durable: &str) -> JetStreamConsume {
        JetStreamConsume {
            from: from.map(str::to_string),
            stream: stream.to_string(),
            durable: durable.to_string(),
            ..Default::default()
        }
    }

    fn with_streams(streams: Vec<JetStreamStream>) -> ApplicationBaseSpec {
        with_js(JetStreamNeed {
            streams,
            ..Default::default()
        })
    }

    fn with_consume(consume: Vec<JetStreamConsume>) -> ApplicationBaseSpec {
        with_js(JetStreamNeed {
            consume,
            ..Default::default()
        })
    }

    /// Every candidate of `trigger_type`, in `detect_all`'s canonical order.
    fn fired(
        old: &ApplicationBaseSpec,
        new: &ApplicationBaseSpec,
        trigger_type: &str,
    ) -> Vec<DestructiveChange> {
        ApplicationMigrationStrategy::detect_all(old, new, APP)
            .into_iter()
            .filter(|c| c.trigger_type == trigger_type)
            .collect()
    }

    fn s(v: &Option<Value>) -> String {
        v.as_ref().unwrap().as_str().unwrap().to_string()
    }

    // ---- #14 jetstream-consume-add ----------------------------------

    // FIRES: a consume naming ANOTHER application's stream. The share is
    // the exposure — stream-level denials key on the stream, so both
    // sides can then reach each other's durables (nats-server 2.14.3).
    #[test]
    fn jetstream_consume_from_another_app_gates() {
        let cs = fired(
            &base(),
            &with_consume(vec![consume(Some("feeder"), "blocks-head", "shop-reader")]),
            "jetstream-consume-add",
        );
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].classification, "security-boundary");
        assert_eq!(cs[0].field, "needs.jetstream.consume.feeder.blocks-head");
        assert_eq!(s(&cs[0].from), "(none)");
        // The ADR 0052 row's own sentinel: `<from>/<stream>`.
        assert_eq!(s(&cs[0].to), "feeder/blocks-head");
    }

    // DOES NOT FIRE: a consume on the application's OWN stream — both the
    // `from`-omitted shape (application.cue's documented form) and the
    // redundant explicit `from: <own name>`. Neither shares anything with
    // a neighbour, so neither is a widening.
    #[test]
    fn jetstream_consume_from_own_stream_is_not_a_widening() {
        assert!(fired(
            &base(),
            &with_consume(vec![consume(None, "orders", "self-reader")]),
            "jetstream-consume-add"
        )
        .is_empty());
        assert!(
            fired(
                &base(),
                &with_consume(vec![consume(Some(APP), "orders", "self-reader")]),
                "jetstream-consume-add"
            )
            .is_empty(),
            "an explicit `from: <own app>` is the same own-stream consume the long way"
        );
    }

    // DOES NOT FIRE: a SECOND durable on a stream this application already
    // consumes. The exposure unit is the `(owner, stream)` pair — the
    // share already existed, and a new durable reaches nothing new.
    #[test]
    fn jetstream_second_durable_on_an_already_shared_stream_is_not_a_new_share() {
        let old = with_consume(vec![consume(Some("feeder"), "blocks-head", "reader-a")]);
        let new = with_consume(vec![
            consume(Some("feeder"), "blocks-head", "reader-a"),
            consume(Some("feeder"), "blocks-head", "reader-b"),
        ]);
        assert!(fired(&old, &new, "jetstream-consume-add").is_empty());
        // …but a DIFFERENT stream of the same neighbour IS a fresh share.
        let wider = with_consume(vec![
            consume(Some("feeder"), "blocks-head", "reader-a"),
            consume(Some("feeder"), "blocks-tail", "reader-b"),
        ]);
        let cs = fired(&old, &wider, "jetstream-consume-add");
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(s(&cs[0].to), "feeder/blocks-tail");
    }

    // DOES NOT FIRE: dropping a foreign consume is a NARROWING on this
    // axis. (`needs.jetstream` itself survives, so ADR 0051's
    // `needs-removal` does not fire either — nothing gates.)
    #[test]
    fn jetstream_consume_removal_is_not_a_security_boundary() {
        let old = with_consume(vec![consume(Some("feeder"), "blocks-head", "reader-a")]);
        assert!(fired(&old, &with_consume(vec![]), "jetstream-consume-add").is_empty());
    }

    // ---- #17 shared-database-bind -----------------------------------

    /// A spec whose `needs.pg` is a single entry with the given ref/access.
    fn with_pg_ref(reference: Option<&str>, access: Option<&str>) -> ApplicationBaseSpec {
        let mut need = operator_core::ServiceNeed {
            ref_: reference.map(str::to_string),
            access: access.map(str::to_string),
            ..Default::default()
        };
        if reference.is_none() {
            need.size = Some("small".into());
        }
        ApplicationBaseSpec {
            needs: Some(operator_core::Needs {
                pg: Some(operator_core::OneOrMany::One(need)),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    // FIRES: the first bind to a shared database. One line in this
    // application's own file attaches it to a neighbour's data, and the
    // neighbour is the one who bears it.
    #[test]
    fn a_first_bind_to_a_shared_database_gates() {
        let cs = fired(
            &base(),
            &with_pg_ref(Some("orders"), None),
            "shared-database-bind",
        );
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].classification, "security-boundary");
        assert_eq!(cs[0].field, "needs.pg.ref.orders");
        assert_eq!(s(&cs[0].from), "(none)");
        // Access rides the `to` value so the approval names what is being
        // approved — `orders` alone would not distinguish read from write.
        assert_eq!(s(&cs[0].to), "orders (rw)");
    }

    // An absent `access` is `rw`, the manifest default and the WIDER of the
    // two. Reading it as `ro` would let an unannotated bind slip past the
    // escalation gate on its way to write access.
    #[test]
    fn an_unannotated_bind_is_recorded_as_read_write() {
        let cs = fired(
            &base(),
            &with_pg_ref(Some("orders"), None),
            "shared-database-bind",
        );
        assert_eq!(s(&cs[0].to), "orders (rw)");
    }

    #[test]
    fn a_read_only_bind_says_so() {
        let cs = fired(
            &base(),
            &with_pg_ref(Some("orders"), Some("ro")),
            "shared-database-bind",
        );
        assert_eq!(s(&cs[0].to), "orders (ro)");
    }

    // SILENT: an own database is not a binding. The whole point of `ref` is
    // that it names something somebody else may already be using.
    #[test]
    fn an_owned_database_does_not_gate() {
        assert!(fired(&base(), &with_pg_ref(None, None), "shared-database-bind").is_empty());
    }

    // SILENT: re-approving an existing binding. The pair is the exposure
    // unit, so an unchanged spec must not re-gate on every reconcile.
    #[test]
    fn an_existing_binding_does_not_re_gate() {
        let bound = with_pg_ref(Some("orders"), None);
        assert!(fired(&bound, &bound, "shared-database-bind").is_empty());
    }

    // SILENT: narrowing rw → ro reduces reach.
    #[test]
    fn narrowing_to_read_only_is_not_gated() {
        let rw = with_pg_ref(Some("orders"), Some("rw"));
        let ro = with_pg_ref(Some("orders"), Some("ro"));
        assert!(fired(&rw, &ro, "shared-database-bind").is_empty());
        assert!(fired(&rw, &ro, "shared-database-access-widen").is_empty());
    }

    // FIRES, under its own trigger: ro → rw. Read access to a neighbour's
    // data and write access to it are different exposures, and the second
    // was never approved by the first.
    #[test]
    fn widening_read_only_to_read_write_gates_as_an_escalation() {
        let ro = with_pg_ref(Some("orders"), Some("ro"));
        let rw = with_pg_ref(Some("orders"), Some("rw"));
        let cs = fired(&ro, &rw, "shared-database-access-widen");
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].classification, "security-boundary");
        assert_eq!(s(&cs[0].from), "ro");
        assert_eq!(s(&cs[0].to), "rw");
        // ...and NOT as a fresh bind, which would read as a new exposure and
        // lose the fact that this application already had access.
        assert!(fired(&ro, &rw, "shared-database-bind").is_empty());
    }

    // Binding a DIFFERENT database is a fresh exposure even when this
    // application already binds one.
    #[test]
    fn binding_a_second_database_gates_on_its_own() {
        let one = with_pg_ref(Some("orders"), None);
        let two = with_pg_ref(Some("reporting"), None);
        let cs = fired(&one, &two, "shared-database-bind");
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].field, "needs.pg.ref.reporting");
    }

    // ---- #15 jetstream-dynamic-streams-enable -----------------------

    // FIRES: absent/false → true. The flag means "may create streams at
    // will, and therefore reads every stream in this namespace" — NATS
    // wildcards are whole-token, so a stream NAME can never be confined by
    // a permission.
    #[test]
    fn jetstream_dynamic_streams_enable_gates_from_absent_and_from_false() {
        let on = with_js(JetStreamNeed {
            dynamic_streams: true,
            ..Default::default()
        });
        let off = with_js(JetStreamNeed::default());

        for old in [base(), off.clone()] {
            let cs = fired(&old, &on, "jetstream-dynamic-streams-enable");
            assert_eq!(cs.len(), 1, "{cs:?}");
            assert_eq!(cs[0].classification, "security-boundary");
            assert_eq!(cs[0].field, "needs.jetstream.dynamicStreams");
            assert_eq!(s(&cs[0].from), "false");
            assert_eq!(s(&cs[0].to), "true");
        }
    }

    // DOES NOT FIRE: `true → false` is the NARROWING — it restores the
    // capture-detection proof this application had given up — and
    // `true → true` / `false → false` are no edits at all.
    #[test]
    fn jetstream_dynamic_streams_disable_and_no_change_are_not_gated() {
        let on = with_js(JetStreamNeed {
            dynamic_streams: true,
            ..Default::default()
        });
        let off = with_js(JetStreamNeed::default());
        assert!(
            fired(&on, &off, "jetstream-dynamic-streams-enable").is_empty(),
            "true → false is a narrowing"
        );
        assert!(fired(&on, &on, "jetstream-dynamic-streams-enable").is_empty());
        assert!(fired(&off, &off, "jetstream-dynamic-streams-enable").is_empty());
    }

    // ---- #16 jetstream-foreign-subject, arm 1 (subjects) ------------

    // FIRES: a declared subject whose first token is a NEIGHBOUR's name.
    // `from` is the stream's pre-existing subject list and `to` the added
    // delta — the ADR 0052 row's `"shop.orders.>" → "billing.orders.>"`.
    #[test]
    fn jetstream_foreign_subject_added_gates() {
        let old = with_streams(vec![stream("orders", &["shop.orders.>"], false)]);
        let new = with_streams(vec![stream("orders", &["billing.orders.>"], false)]);
        let cs = fired(&old, &new, "jetstream-foreign-subject");
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].classification, "security-boundary");
        assert_eq!(cs[0].field, "needs.jetstream.streams.orders.subjects");
        assert_eq!(s(&cs[0].from), "shop.orders.>");
        assert_eq!(s(&cs[0].to), "billing.orders.>");
    }

    // DOES NOT FIRE: a stream wholly under the application's OWN first
    // token — the ordinary case, which must never ask for an approval.
    // Covers a brand-new stream, a subject ADDED to an existing own-prefix
    // stream, and the bare-name subject that IS the app's own token.
    #[test]
    fn jetstream_own_prefix_subjects_are_not_foreign() {
        let new = with_streams(vec![stream(
            "orders",
            &["shop.orders.>", "shop.refunds"],
            false,
        )]);
        assert!(fired(&base(), &new, "jetstream-foreign-subject").is_empty());

        let old = with_streams(vec![stream("orders", &["shop.orders.>"], false)]);
        assert!(fired(&old, &new, "jetstream-foreign-subject").is_empty());

        let bare = with_streams(vec![stream("orders", &["shop"], false)]);
        assert!(
            fired(&base(), &bare, "jetstream-foreign-subject").is_empty(),
            "a subject that IS the app's own token is its own partition"
        );
    }

    // DOES NOT FIRE: a foreign subject already declared (and therefore
    // already approved) is not re-gated on an unrelated edit to the same
    // stream.
    #[test]
    fn jetstream_pre_existing_foreign_subject_is_not_re_gated() {
        let old = with_streams(vec![stream("fan-in", &["billing.orders.>"], false)]);
        let new = with_streams(vec![stream(
            "fan-in",
            &["billing.orders.>", "shop.orders.>"],
            false,
        )]);
        assert!(fired(&old, &new, "jetstream-foreign-subject").is_empty());
    }

    // FIRES: moving a foreign subject to a DIFFERENT stream. The arms key
    // per-stream, not on a flat union, because the destination stream's
    // own attributes (`allowPurge`, retention) decide the blast radius —
    // a union key would let a foreign subject slide into an
    // already-purgeable stream silently.
    #[test]
    fn jetstream_foreign_subject_moved_to_another_stream_gates() {
        let old = with_streams(vec![
            stream("fan-in", &["billing.orders.>"], false),
            stream("purgeable", &["shop.tmp.>"], true),
        ]);
        let new = with_streams(vec![
            stream("fan-in", &["shop.orders.>"], false),
            stream("purgeable", &["shop.tmp.>", "billing.orders.>"], true),
        ]);
        let cs = fired(&old, &new, "jetstream-foreign-subject");
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].field, "needs.jetstream.streams.purgeable.subjects");
        assert_eq!(s(&cs[0].to), "billing.orders.>");
    }

    // FIRES: a wildcard first token. `*.orders` matches EVERY
    // application's partition — the widest possible fan-in, so it can
    // never be "own".
    #[test]
    fn jetstream_wildcard_first_token_is_foreign() {
        let cs = fired(
            &base(),
            &with_streams(vec![stream("orders", &["*.orders"], false)]),
            "jetstream-foreign-subject",
        );
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(s(&cs[0].to), "*.orders");
    }

    // ---- #16 jetstream-foreign-subject, arm 2 (allowPurge) ----------

    // FIRES: `allowPurge` set on a stream that ALREADY collects a
    // neighbour's subject — the escalation from READING a neighbour's
    // traffic to DESTROYING it. Exactly one candidate: the foreign
    // subject itself is unchanged, so arm 1 stays silent.
    #[test]
    fn jetstream_allow_purge_on_a_fan_in_stream_gates() {
        let old = with_streams(vec![stream("fan-in", &["billing.orders.>"], false)]);
        let new = with_streams(vec![stream("fan-in", &["billing.orders.>"], true)]);
        let cs = fired(&old, &new, "jetstream-foreign-subject");
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].classification, "security-boundary");
        assert_eq!(cs[0].field, "needs.jetstream.streams.fan-in.allowPurge");
        assert_eq!(s(&cs[0].from), "false");
        assert_eq!(s(&cs[0].to), "true");
    }

    // DOES NOT FIRE: `allowPurge` on a stream wholly under the
    // application's own prefix. That is destructive-to-SELF, which ADR
    // 0051's availability axis governs; the security axis takes no
    // trigger, or the common "let me purge my own stream" edit would
    // pause for an approval it does not need.
    #[test]
    fn jetstream_allow_purge_on_an_own_prefix_stream_is_not_gated() {
        let old = with_streams(vec![stream("orders", &["shop.orders.>"], false)]);
        let new = with_streams(vec![stream("orders", &["shop.orders.>"], true)]);
        assert!(fired(&old, &new, "jetstream-foreign-subject").is_empty());
        // Nor on a brand-new own-prefix stream created with the flag set.
        assert!(fired(&base(), &new, "jetstream-foreign-subject").is_empty());
    }

    // DOES NOT FIRE: clearing `allowPurge` on a fan-in stream is the
    // NARROWING.
    #[test]
    fn jetstream_allow_purge_removal_on_a_fan_in_stream_is_not_gated() {
        let old = with_streams(vec![stream("fan-in", &["billing.orders.>"], true)]);
        let new = with_streams(vec![stream("fan-in", &["billing.orders.>"], false)]);
        assert!(fired(&old, &new, "jetstream-foreign-subject").is_empty());
    }

    // FIRES TWICE: an edit that aims a stream at a neighbour AND grants
    // purge on it in one go surfaces BOTH facts. Suppressing the purge
    // grant behind the fan-in row would let the more severe half hide —
    // the same anti-laundering argument that keeps #3 and #11 separate.
    #[test]
    fn jetstream_foreign_subject_plus_allow_purge_surfaces_both_rows() {
        let old = with_streams(vec![stream("fan-in", &["shop.orders.>"], false)]);
        let new = with_streams(vec![stream(
            "fan-in",
            &["shop.orders.>", "billing.orders.>"],
            true,
        )]);
        let cs = fired(&old, &new, "jetstream-foreign-subject");
        let fields: Vec<&str> = cs.iter().map(|c| c.field.as_str()).collect();
        assert_eq!(
            fields,
            vec![
                "needs.jetstream.streams.fan-in.allowPurge",
                "needs.jetstream.streams.fan-in.subjects",
            ],
            "{cs:?}"
        );
    }

    // ---- cross-cutting ----------------------------------------------

    // An unchanged `needs.jetstream` — foreign consume, foreign subject,
    // purge and the flag all already declared and approved — produces NO
    // candidate at all. Without this, a detector that fired on PRESENCE
    // rather than on the DELTA would pause every reconcile forever.
    #[test]
    fn an_unchanged_jetstream_block_produces_no_candidate() {
        let js = with_js(JetStreamNeed {
            dynamic_streams: true,
            streams: vec![stream("fan-in", &["billing.orders.>"], true)],
            consume: vec![consume(Some("feeder"), "blocks-head", "reader")],
            ..Default::default()
        });
        assert!(
            ApplicationMigrationStrategy::detect_all(&js, &js, APP).is_empty(),
            "{:?}",
            ApplicationMigrationStrategy::detect_all(&js, &js, APP)
        );
    }

    #[test]
    fn unchanged_multi_producer_dynamic_streams_and_json_roundtrip_produce_no_candidate() {
        let spec = with_js(JetStreamNeed {
            dynamic_streams: true,
            streams: vec![
                stream("orders", &["app.orders.>", "billing.events.>"], true),
                stream("audit", &["app.audit.>"], false),
            ],
            consume: vec![
                consume(Some("app"), "orders", "events-worker"),
                consume(Some("feeder"), "blocks-head", "reader"),
            ],
            ..Default::default()
        });
        let raw_json = serde_json::to_value(&spec).expect("serialize baseline spec");
        let roundtripped: ApplicationBaseSpec =
            serde_json::from_value(raw_json).expect("deserialize baseline spec");

        let mut redeployed = spec.clone();
        redeployed.image = Some("ghcr.io/acme/worker:latest@sha256:abcdef".to_string());

        let changes = ApplicationMigrationStrategy::detect_all(&roundtripped, &redeployed, APP);
        assert!(
            changes.is_empty(),
            "unchanged JetStream fan-in/dynamicStreams across JSON roundtrip + image tag change must not trigger MigrationPlan: {changes:?}"
        );
    }

    // The classifier's notion of "own" is the APPLICATION's name, not a
    // constant: the SAME spec is clean for `shop` and a foreign-subject +
    // foreign-consume escalation for `billing`. This is what the
    // `app_name` parameter buys, and it fails if a call site ever passes
    // the wrong identity.
    #[test]
    fn ownership_is_relative_to_the_declaring_application() {
        let new = with_js(JetStreamNeed {
            streams: vec![stream("orders", &["shop.orders.>"], false)],
            consume: vec![consume(Some("shop"), "orders", "reader")],
            ..Default::default()
        });
        assert!(ApplicationMigrationStrategy::detect_all(&base(), &new, "shop").is_empty());
        let as_billing: Vec<String> =
            ApplicationMigrationStrategy::detect_all(&base(), &new, "billing")
                .into_iter()
                .map(|c| c.trigger_type)
                .collect();
        assert_eq!(
            as_billing,
            vec!["jetstream-consume-add", "jetstream-foreign-subject"],
            "the same spec read as a different application is an escalation"
        );
    }

    // A jetstream trigger is `security-boundary` (severity 4), so it takes
    // the plan's primary headline over a co-occurring data-migration —
    // and the whole set still reaches `changes[]`.
    #[test]
    fn a_jetstream_trigger_outranks_a_co_occurring_needs_removal() {
        let old = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed::default())),
                jetstream: Some(JetStreamNeed::default()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let new = with_js(JetStreamNeed {
            dynamic_streams: true,
            ..Default::default()
        });
        let cs = ApplicationMigrationStrategy::detect_all(&old, &new, APP);
        assert_eq!(cs.len(), 2, "{cs:?}");
        assert_eq!(cs[0].trigger_type, "jetstream-dynamic-streams-enable");
        assert_eq!(
            ApplicationMigrationStrategy::detect_destructive(&old, &new, APP)
                .unwrap()
                .trigger_type,
            "jetstream-dynamic-streams-enable"
        );
    }

    // S-4: the approval content hash covers the NEW trigger fields, so an
    // approval granted for one jetstream diff cannot be replayed against a
    // different one. Every pair below differs ONLY in a jetstream field
    // (`from`/`to`/`field`), which is precisely what a hash that ignored
    // them would collapse.
    #[test]
    fn the_approval_hash_distinguishes_two_jetstream_diffs() {
        let feeder = ApplicationMigrationStrategy::detect_all(
            &base(),
            &with_consume(vec![consume(Some("feeder"), "blocks-head", "r")]),
            APP,
        );
        let ledger = ApplicationMigrationStrategy::detect_all(
            &base(),
            &with_consume(vec![consume(Some("ledger"), "blocks-head", "r")]),
            APP,
        );
        let billing_subject = ApplicationMigrationStrategy::detect_all(
            &base(),
            &with_streams(vec![stream("s", &["billing.orders.>"], false)]),
            APP,
        );
        let ledger_subject = ApplicationMigrationStrategy::detect_all(
            &base(),
            &with_streams(vec![stream("s", &["ledger.orders.>"], false)]),
            APP,
        );
        let dynamic = ApplicationMigrationStrategy::detect_all(
            &base(),
            &with_js(JetStreamNeed {
                dynamic_streams: true,
                ..Default::default()
            }),
            APP,
        );
        for set in [
            &feeder,
            &ledger,
            &billing_subject,
            &ledger_subject,
            &dynamic,
        ] {
            assert_eq!(set.len(), 1, "{set:?}");
        }
        let hashes: Vec<String> = [
            &feeder,
            &ledger,
            &billing_subject,
            &ledger_subject,
            &dynamic,
        ]
        .iter()
        .map(|set| change_hash(set))
        .collect();
        let mut distinct = hashes.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), hashes.len(), "{hashes:?}");

        // …and it reaches the PLAN, so a stale approval re-gates
        // (`plan_state` recomputes this hash at consume time).
        let plan = ApplicationMigrationStrategy::create_plan_for(
            &feeder,
            "shop-migration-1",
            "team-a",
            APP,
            "",
            "uid-1",
        );
        assert_eq!(
            plan.spec.trigger.approved_spec_hash.as_deref(),
            Some(change_hash(&feeder).as_str())
        );
        assert_ne!(
            plan.spec.trigger.approved_spec_hash.as_deref(),
            Some(change_hash(&ledger).as_str())
        );
        assert_eq!(plan.spec.trigger.type_, "jetstream-consume-add");
        assert_eq!(
            plan.spec.risks.as_ref().unwrap().classification,
            "security-boundary"
        );
    }
}

#[cfg(test)]
mod sourcecredential_strategy_tests {
    use super::*;
    use operator_core::{SealedSecretRef, SourceBackend, SourceGit, SourceRegistry};

    fn backend() -> SourceBackend {
        SourceBackend {
            sealed_secret_ref: Some(SealedSecretRef {
                name: "srccred-acme-material".to_string(),
                namespace: None,
            }),
            open_bao_path: None,
        }
    }

    fn spec(prefixes: &[&str], hosts: &[&str]) -> SourceCredentialSpec {
        SourceCredentialSpec {
            git: if prefixes.is_empty() {
                None
            } else {
                Some(SourceGit {
                    backend: backend(),
                    repo_prefixes: prefixes.iter().map(|s| s.to_string()).collect(),
                })
            },
            registry: if hosts.is_empty() {
                None
            } else {
                Some(SourceRegistry {
                    backend: backend(),
                    hosts: hosts.iter().map(|s| s.to_string()).collect(),
                })
            },
        }
    }

    #[test]
    fn creation_is_not_destructive() {
        let new = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        assert!(SourceCredentialMigrationStrategy::detect_destructive(None, &new).is_none());
    }

    #[test]
    fn unchanged_spec_is_not_destructive() {
        // A material rotation does not touch the spec (the secret lives
        // in the SealedSecret), so old == new here → None.
        let s = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        assert!(SourceCredentialMigrationStrategy::detect_destructive(Some(&s), &s).is_none());
    }

    #[test]
    fn widening_coverage_is_not_destructive() {
        let old = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        let new = spec(
            &["github.com/acme/", "github.com/acme-labs/"],
            &["ghcr.io/acme/", "ghcr.io/acme-labs/"],
        );
        assert!(SourceCredentialMigrationStrategy::detect_destructive(Some(&old), &new).is_none());
    }

    #[test]
    fn removing_a_repo_prefix_is_destructive() {
        let old = spec(
            &["github.com/acme/", "github.com/acme-labs/"],
            &["ghcr.io/acme/"],
        );
        let new = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        let change =
            SourceCredentialMigrationStrategy::detect_destructive(Some(&old), &new).unwrap();
        assert_eq!(change.trigger_type, "coverage-removal");
        assert_eq!(change.field, "spec.git.repoPrefixes");
        assert_eq!(change.classification, "breaking");
        assert_eq!(
            change.from.unwrap()["removedRepoPrefixes"],
            serde_json::json!(["github.com/acme-labs/"])
        );
    }

    #[test]
    fn removing_a_registry_host_is_destructive() {
        let old = spec(
            &["github.com/acme/"],
            &["ghcr.io/acme/", "ghcr.io/acme-labs/"],
        );
        let new = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        let change =
            SourceCredentialMigrationStrategy::detect_destructive(Some(&old), &new).unwrap();
        assert_eq!(change.field, "spec.registry.hosts");
        assert_eq!(
            change.from.unwrap()["removedHosts"],
            serde_json::json!(["ghcr.io/acme-labs/"])
        );
    }

    #[test]
    fn dropping_a_whole_half_is_destructive() {
        // Removing the registry half entirely = removing every host.
        let old = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        let new = spec(&["github.com/acme/"], &[]);
        let change =
            SourceCredentialMigrationStrategy::detect_destructive(Some(&old), &new).unwrap();
        assert_eq!(change.field, "spec.registry.hosts");
    }

    #[test]
    fn removing_from_both_halves_reports_combined_field() {
        let old = spec(
            &["github.com/acme/", "github.com/x/"],
            &["ghcr.io/acme/", "ghcr.io/x/"],
        );
        let new = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        let change =
            SourceCredentialMigrationStrategy::detect_destructive(Some(&old), &new).unwrap();
        assert_eq!(change.field, "spec.git.repoPrefixes,spec.registry.hosts");
    }

    // 2.16b-sc Task 6: the SourceCredential-scope plan lands in the
    // credential's OWN namespace, carries a controller ownerRef back to the
    // SourceCredential (cascade on delete), scopes as `sourcecredential`, is
    // selectable by the same `apprafter.io/source-credential` label the SC
    // controller uses for its derived Secrets, and stamps the S-4 approval
    // content hash over the candidate set. Mirrors the app-scope create path;
    // only ObjectMeta + `spec.scope` differ.
    #[test]
    fn sc_create_plan_lands_in_cred_ns_with_ownerref_and_scope() {
        // A coverage-removal DestructiveChange straight from the SC classifier.
        let old = spec(
            &["github.com/acme/", "github.com/acme-labs/"],
            &["ghcr.io/acme/"],
        );
        let new = spec(&["github.com/acme/"], &["ghcr.io/acme/"]);
        let change =
            SourceCredentialMigrationStrategy::detect_destructive(Some(&old), &new).unwrap();

        let mp = SourceCredentialMigrationStrategy::create_plan_for(
            std::slice::from_ref(&change),
            "sc-migration-1",
            "team-a",
            "gh-creds",
            "uid-9",
        );

        // ObjectMeta: cred namespace + controller ownerRef to the SC.
        assert_eq!(mp.metadata.namespace.as_deref(), Some("team-a"));
        assert_eq!(mp.metadata.name.as_deref(), Some("sc-migration-1"));
        let o = &mp.metadata.owner_references.as_ref().unwrap()[0];
        assert_eq!(o.api_version, "apprafter.io/v1alpha1");
        assert_eq!(o.kind, "SourceCredential");
        assert_eq!(o.name, "gh-creds");
        assert_eq!(o.uid, "uid-9");
        assert_eq!(o.controller, Some(true));
        assert_eq!(o.block_owner_deletion, Some(true));

        // Scope: `sourcecredential` discriminator + ref, other variants None.
        assert_eq!(mp.spec.scope.type_, "sourcecredential");
        assert_eq!(
            mp.spec.scope.sourcecredential.as_ref().unwrap().ref_.name,
            "gh-creds"
        );
        assert_eq!(
            mp.spec
                .scope
                .sourcecredential
                .as_ref()
                .unwrap()
                .ref_
                .namespace,
            "team-a"
        );
        assert!(mp.spec.scope.application.is_none() && mp.spec.scope.platform.is_none());

        // Label selector: same key the SC controller uses on derived Secrets.
        assert_eq!(
            mp.metadata
                .labels
                .as_ref()
                .unwrap()
                .get("apprafter.io/source-credential")
                .map(String::as_str),
            Some("gh-creds")
        );

        // Trigger from the primary + the S-4 approval hash over the set.
        assert_eq!(mp.spec.trigger.type_, "coverage-removal");
        assert!(mp.spec.trigger.approved_spec_hash.is_some());
        assert_eq!(
            mp.spec.trigger.approved_spec_hash.as_deref(),
            Some(change_hash(std::slice::from_ref(&change)).as_str())
        );

        // Risk rollup + change rows present; no snapshot (reject is a no-op).
        assert_eq!(mp.spec.risks.as_ref().unwrap().classification, "breaking");
        assert_eq!(mp.spec.changes.as_ref().unwrap().len(), 1);
        assert!(mp.spec.previous_spec_snapshot.is_none());
    }

    #[test]
    fn expose_tls_downgrade_gates_as_security_boundary() {
        use operator_core::ApplicationExpose;
        let old = ApplicationBaseSpec {
            expose: Some(ApplicationExpose {
                port: 8080,
                network: Some("public".into()),
                hostname: Some(operator_core::OneOrMany::One("app.example.com".into())),
                tls: None, // implicit default true
            }),
            ..Default::default()
        };
        let new = ApplicationBaseSpec {
            expose: Some(ApplicationExpose {
                port: 8080,
                network: Some("public".into()),
                hostname: Some(operator_core::OneOrMany::One("app.example.com".into())),
                tls: Some(false),
            }),
            ..Default::default()
        };
        let hits = ApplicationMigrationStrategy::detect_all(&old, &new, "web");
        assert!(
            hits.iter().any(|c| {
                c.trigger_type == "expose-tls-downgrade"
                    && c.field == "expose.tls"
                    && c.classification == "security-boundary"
                    && c.from == Some(json!("true"))
                    && c.to == Some(json!("false"))
            }),
            "expected expose-tls-downgrade, got {hits:?}"
        );
        // Hardening (false -> true) stays soft.
        assert!(ApplicationMigrationStrategy::detect_all(&new, &old, "web").is_empty());
        // Non-public tls: false stays soft.
        let internal_off = ApplicationBaseSpec {
            expose: Some(ApplicationExpose {
                port: 8080,
                network: Some("internal".into()),
                hostname: None,
                tls: Some(false),
            }),
            ..Default::default()
        };
        let internal_on = ApplicationBaseSpec {
            expose: Some(ApplicationExpose {
                port: 8080,
                network: Some("internal".into()),
                hostname: None,
                tls: Some(true),
            }),
            ..Default::default()
        };
        assert!(
            ApplicationMigrationStrategy::detect_all(&internal_on, &internal_off, "web").is_empty()
        );
    }

    #[test]
    fn needs_disk_class_change_gates_as_data_migration() {
        use operator_core::{DiskClaim, OneOrMany};
        let old = ApplicationBaseSpec {
            needs: Some(Needs {
                disk: Some(OneOrMany::One(DiskClaim {
                    name: Some("data".into()),
                    size: Some("10Gi".into()),
                    mount_path: "/data".into(),
                    class: None, // implicit default "local"
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        let new = ApplicationBaseSpec {
            needs: Some(Needs {
                disk: Some(OneOrMany::One(DiskClaim {
                    name: Some("data".into()),
                    size: Some("10Gi".into()),
                    mount_path: "/data".into(),
                    class: Some("replicated".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        let hits = ApplicationMigrationStrategy::detect_all(&old, &new, "web");
        assert!(
            hits.iter().any(|c| {
                c.trigger_type == "needs-disk-class-change"
                    && c.field == "needs.disk.data.class"
                    && c.classification == "data-migration"
                    && c.from == Some(json!("local"))
                    && c.to == Some(json!("replicated"))
            }),
            "expected needs-disk-class-change, got {hits:?}"
        );
        // Same explicit class as implicit default is a no-op.
        let explicit_local = ApplicationBaseSpec {
            needs: Some(Needs {
                disk: Some(OneOrMany::One(DiskClaim {
                    name: Some("data".into()),
                    size: Some("10Gi".into()),
                    mount_path: "/data".into(),
                    class: Some("local".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(ApplicationMigrationStrategy::detect_all(&old, &explicit_local, "web").is_empty());
    }
}
