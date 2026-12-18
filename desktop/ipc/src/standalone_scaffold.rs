// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The STANDALONE scaffold wire (D.6, WI-1134): the request the standalone
//! door sends for ONE explicitly chosen folder — the closed Create/Replace
//! intent beside the runtime/name/namespace/needs choices — the held ready
//! plan it confirms once, and the typed refusals. Types only, exactly as
//! WI-1089 moved the Add wire here: the gates, the plan hold and the
//! confirmed write stay in the native shell (`desktop/src-tauri`'s
//! `target_ops/app_scaffold`), and execution rides the existing `op_execute`
//! by the held [`PlanView::op_id`](crate::ops::PlanView) alone.
//!
//! The review, the refusal arms and the generate outcome are the CORE's own
//! types ([`apprafter_core::apps::scaffold::standalone`]) reused WHOLE — no
//! mirrors: the manifest body, the destination paths, the replacement's
//! facts, the reviewed legacy module's paths and the gitignore effect are
//! always Core's render, and nothing outside Rust can hand a plan or content
//! back (no `Deserialize` on anything but the request). The wire carries
//! nothing private: the request is exactly the door's choices, the ready
//! answer shows the held [`PlanView`] and the reviewed facts, and no old-file
//! bytes, no identities, no digests and no held tree snapshot ever cross —
//! no cluster, no credential and no kubeconfig exist anywhere on it.

use serde::{Deserialize, Serialize};

use apprafter_core::apps::scaffold::{NoStandaloneScaffold, StandaloneScaffoldReview};

use crate::app_scaffold::ExtraWhy;
use crate::ops::PlanView;

/// The standalone door's request for ONE chosen folder, as the page holds
/// it: the selected folder, the closed intent, and CHOICES only. The
/// manifest body, the destination paths, the replacement's facts and the
/// gitignore effect are never inputs — Core renders and binds them. The
/// runtime slug must be one the shared registry knows (the suggestions'
/// slugs); the name, the namespace and the `needs` kinds are judged by Core
/// before anything renders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StandaloneScaffoldArgs {
    /// The selected project folder, as the page holds it (`~/` allowed).
    pub folder: String,
    /// The closed intent: nothing widens it, and neither intent silently
    /// becomes the other.
    pub intent: StandaloneScaffoldIntent,
    /// A runtime slug from the shared registry (the suggestions' slugs).
    pub runtime_slug: String,
    /// `metadata.name` — DNS-1123 (judged by Core, before anything renders).
    pub name: String,
    /// `metadata.namespace` — DNS-1123 (judged by Core).
    pub namespace: String,
    /// `--needs` kinds from the closed launch set (judged by Core).
    pub needs: Vec<String>,
}

/// The caller's closed intent for one standalone prepare, as the wire
/// carries it: a fresh create or an explicitly permitted replacement
/// review. Each refuses the world the other one describes — an existing
/// manifest refuses a create, and nothing standing there refuses a replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StandaloneScaffoldIntent {
    /// Create fresh — the default posture. Any file standing at the
    /// destination refuses without a plan; nothing standing there is ever
    /// replaced by this intent.
    Create,
    /// Explicitly permit REVIEWING the replacement of an existing
    /// `apprafter/Application.cue`. The review names the file and its size;
    /// the actual replacement is a later, separately confirmed execute.
    Replace,
}

/// Why no standalone plan exists, as the caller words each arm its own way.
/// Shaped exactly as the Add wire's refusal: the shell's one extra arm names
/// itself `unknown_runtime` (the page's choices must come from the
/// suggestions), the rest are Core's own typed refusals moved whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(untagged)]
pub enum StandaloneScaffoldRefusal {
    /// The runtime slug is not one the shared registry knows. Nothing was
    /// read.
    UnknownRuntime {
        /// `unknown_runtime`.
        why: ExtraWhy,
        /// The slug that failed.
        slug: String,
        /// The slugs the shared registry knows.
        supported: Vec<String>,
    },
    /// Core's own typed refusal ([`NoStandaloneScaffold`]): the identity,
    /// the destination's facts as the intent named them, or the render.
    /// Nothing was written, removed or cleaned, and no plan was registered.
    Core(NoStandaloneScaffold),
}

/// A READY standalone scaffold, held: the plan view whose `op_id` is the
/// ONLY way anything is written, plus the typed review the confirm sheet
/// shows (the exact new bytes, the runtime facts, the reviewed replacement,
/// the reviewed legacy module's paths and the reviewed gitignore effect).
/// The plan's payload stays in Rust — only this view and the review cross.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HeldStandaloneScaffold {
    /// The held plan: `op_execute` once, on this id, or nothing is written.
    pub view: PlanView,
    /// The reviewed facts ([`StandaloneScaffoldReview`]): the project, the
    /// exact destination, the EXACT new bytes, the reviewed replacement (if
    /// any), the reviewed legacy module's paths (if any) and the reviewed
    /// `.gitignore` action.
    pub review: StandaloneScaffoldReview,
}

/// What planning answered: a held, inspectable plan — or a typed refusal,
/// with no plan registered and nothing touched.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "standalone", rename_all = "snake_case")]
pub enum StandaloneScaffoldPlanned {
    /// Every check passed; the exact effects are inspectable; nothing is
    /// written, removed or cleaned until the view's `op_id` is executed.
    Ready {
        /// The held plan and its review.
        plan: Box<HeldStandaloneScaffold>,
    },
    /// Refused before any plan existed ([`StandaloneScaffoldRefusal`]); the
    /// project was not touched.
    Refused {
        /// The typed why.
        why: StandaloneScaffoldRefusal,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use apprafter_core::apps::scaffold::{
        GitignorePlan, LegacyModuleCleanup, NoStandaloneScaffold, ReplacedManifest,
        StandaloneScaffoldReview,
    };
    use apprafter_core::{ChangeAction, PlanClass, PlannedChange};

    use super::{
        HeldStandaloneScaffold, StandaloneScaffoldArgs, StandaloneScaffoldIntent,
        StandaloneScaffoldPlanned, StandaloneScaffoldRefusal,
    };
    use crate::app_scaffold::ExtraWhy;
    use crate::ops::{Gesture, OpId, PlanView};

    /// The request every wire-shape assertion starts from.
    fn args() -> StandaloneScaffoldArgs {
        StandaloneScaffoldArgs {
            folder: "~/code/demo".into(),
            intent: StandaloneScaffoldIntent::Create,
            runtime_slug: "bun".into(),
            name: "demo".into(),
            namespace: "demo-ns".into(),
            needs: vec!["pg".into()],
        }
    }

    /// The review, Core-shaped: the same struct the held plan carries —
    /// here with every optional fact present, so the wire shape of the
    /// full review is pinned once.
    fn review() -> StandaloneScaffoldReview {
        StandaloneScaffoldReview {
            project: "/home/alex/code/demo".into(),
            apprafter_dir: "/home/alex/code/demo/apprafter".into(),
            destination: "/home/alex/code/demo/apprafter/Application.cue".into(),
            content: "package apprafter\n".into(),
            replaces: Some(ReplacedManifest {
                path: "/home/alex/code/demo/apprafter/Application.cue".into(),
                size_bytes: 18,
            }),
            runtime_slug: "bun".into(),
            runtime_display: "Bun".into(),
            port: 3000,
            name: "demo".into(),
            namespace: "demo-ns".into(),
            needs: vec!["pg".into()],
            gitignore: GitignorePlan::Append,
            legacy_module: Some(LegacyModuleCleanup {
                paths: vec![
                    "apprafter/cue.mod".into(),
                    "apprafter/cue.mod/main.cue".into(),
                ],
            }),
        }
    }

    /// The held view, as the operation manager answers it.
    fn view() -> PlanView {
        PlanView {
            op_id: OpId(11),
            class: PlanClass::Bounded,
            title: "Generate the standalone manifest of demo".into(),
            changes: vec![PlannedChange {
                kind: "LocalManifest".into(),
                object: "/home/alex/code/demo/apprafter/Application.cue".into(),
                action: ChangeAction::Replace,
                detail: Some("replaces an 18-byte manifest".into()),
            }],
            target: None,
            expires_at_ms: 600_000,
            gesture: Gesture::None,
        }
    }

    /// The request crosses camel case with only the door's choices: the
    /// intent names itself `create`/`replace` and nothing else rides.
    #[test]
    fn the_request_crosses_camel_case_with_the_closed_intent_and_choices() {
        let wire = serde_json::to_value(args()).unwrap();
        let mut keys: Vec<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "folder",
                "intent",
                "name",
                "namespace",
                "needs",
                "runtimeSlug"
            ],
            "{wire}"
        );
        assert_eq!(wire["intent"], json!("create"));
        assert_eq!(wire["runtimeSlug"], json!("bun"));
        assert_eq!(wire["needs"], json!(["pg"]));
        // The request round-trips: the page's words come back unchanged.
        let back: StandaloneScaffoldArgs = serde_json::from_value(wire).unwrap();
        assert_eq!(back, args());

        // The other intent names itself too, and round-trips.
        let replace = StandaloneScaffoldIntent::Replace;
        assert_eq!(serde_json::to_value(replace).unwrap(), json!("replace"));
        let back: StandaloneScaffoldIntent = serde_json::from_value(json!("replace")).unwrap();
        assert_eq!(back, StandaloneScaffoldIntent::Replace);
    }

    /// The refusal's shell-only arm names itself `unknown_runtime`; a core
    /// arm is Core's own serialisation MOVED WHOLE — byte-equal to the core
    /// enum's own wire value (the no-mirror drift guard).
    #[test]
    fn the_refusal_arms_are_the_shell_s_one_and_the_core_s_own() {
        let unknown = StandaloneScaffoldRefusal::UnknownRuntime {
            why: ExtraWhy::UnknownRuntime,
            slug: "makefiles".into(),
            supported: vec!["bun".into(), "blank".into()],
        };
        let wire = serde_json::to_value(&unknown).unwrap();
        assert_eq!(
            wire,
            json!({ "why": "unknown_runtime", "slug": "makefiles", "supported": ["bun", "blank"] }),
            "{wire}"
        );

        let core = NoStandaloneScaffold::NothingToReplace {
            path: "/home/alex/code/demo/apprafter/Application.cue".into(),
        };
        let carried = StandaloneScaffoldRefusal::Core(core.clone());
        assert_eq!(
            serde_json::to_value(&carried).unwrap(),
            serde_json::to_value(&core).unwrap(),
            "a core arm is the core's own wire shape, never a re-shape"
        );
    }

    /// The planned answer's two arms, as the wire tags them: `ready` holds
    /// the view and the review and nothing private (no payload, no held
    /// tree, no digests anywhere), `refused` carries the typed why. The
    /// review is Core's own serialisation, optional facts absent when
    /// there are none.
    #[test]
    fn the_planned_arms_carry_the_held_plan_or_the_typed_why() {
        let held = HeldStandaloneScaffold {
            view: view(),
            review: review(),
        };
        let held_wire = serde_json::to_value(&held).unwrap();
        let keys: Vec<&str> = held_wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["review", "view"], "{held_wire}");
        let review_wire = &held_wire["review"];
        assert_eq!(
            review_wire["replaces"],
            json!({
                "path": "/home/alex/code/demo/apprafter/Application.cue",
                "sizeBytes": 18,
            }),
            "the reviewed replacement names the file and its size — never its bytes"
        );
        assert_eq!(
            review_wire["legacyModule"],
            json!({ "paths": ["apprafter/cue.mod", "apprafter/cue.mod/main.cue"] }),
            "the reviewed legacy module names the exact relative paths"
        );
        let text = serde_json::to_string(&held_wire).unwrap();
        assert!(
            !text.contains("payload") && !text.contains("digest") && !text.contains("dev"),
            "the plan's Rust-side payload never crosses: {text}"
        );

        let ready = StandaloneScaffoldPlanned::Ready {
            plan: Box::new(held),
        };
        let wire = serde_json::to_value(&ready).unwrap();
        assert_eq!(wire["standalone"], json!("ready"), "{wire}");
        assert_eq!(wire["plan"]["view"]["opId"], json!(11));
        assert_eq!(wire["plan"]["view"]["target"], Value::Null);

        let refused = StandaloneScaffoldPlanned::Refused {
            why: StandaloneScaffoldRefusal::Core(NoStandaloneScaffold::ReplacementChanged {
                path: "/home/alex/code/demo/apprafter/Application.cue".into(),
                detail: "the reviewed manifest's bytes changed".into(),
            }),
        };
        let wire = serde_json::to_value(&refused).unwrap();
        assert_eq!(wire["standalone"], json!("refused"), "{wire}");
        assert_eq!(wire["why"]["why"], json!("replacement_changed"), "{wire}");
    }

    /// A create's review carries neither the replacement nor the legacy
    /// module: the optional facts are absent keys, not nulls.
    #[test]
    fn a_create_s_review_carries_only_the_create_s_facts() {
        let create = StandaloneScaffoldReview {
            replaces: None,
            legacy_module: None,
            ..review()
        };
        let wire = serde_json::to_value(&create).unwrap();
        let keys: Vec<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "apprafterDir",
                "content",
                "destination",
                "gitignore",
                "name",
                "namespace",
                "needs",
                "port",
                "project",
                "runtimeDisplay",
                "runtimeSlug",
            ],
            "{wire}"
        );
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_keep_the_tags_the_intent_and_the_request() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let request = StandaloneScaffoldArgs::decl(&cfg);
        for part in [
            "folder: string",
            "intent: StandaloneScaffoldIntent",
            "runtimeSlug: string",
            "name: string",
            "namespace: string",
            "needs: Array<string>",
        ] {
            assert!(request.contains(part), "{part} missing from {request}");
        }
        let intent = StandaloneScaffoldIntent::decl(&cfg);
        assert!(
            intent.contains("\"create\"") && intent.contains("\"replace\""),
            "the closed intent's two literals: {intent}"
        );
        let refusal = StandaloneScaffoldRefusal::decl(&cfg);
        for part in [
            "why: ExtraWhy",
            "slug: string",
            "supported: Array<string>",
            "| NoStandaloneScaffold",
        ] {
            assert!(refusal.contains(part), "{part} missing from {refusal}");
        }
        let planned = StandaloneScaffoldPlanned::decl(&cfg);
        for part in [
            "\"standalone\": \"ready\"",
            "\"standalone\": \"refused\"",
            "plan: HeldStandaloneScaffold",
            "why: StandaloneScaffoldRefusal",
        ] {
            assert!(planned.contains(part), "{part} missing from {planned}");
        }
        let held = HeldStandaloneScaffold::decl(&cfg);
        for part in ["view: PlanView", "review: StandaloneScaffoldReview"] {
            assert!(held.contains(part), "{part} missing from {held}");
        }
        // The two optional review facts are `ts(optional)`: the generated
        // type promises OPTIONAL non-null properties, exactly the wire's own
        // omission (`skip_serializing_if`) — a create's review has NEITHER
        // key, and neither type ever offers a null in its place.
        let review_decl = StandaloneScaffoldReview::decl(&cfg);
        for part in [
            "replaces?: ReplacedManifest",
            "legacyModule?: LegacyModuleCleanup",
        ] {
            assert!(
                review_decl.contains(part),
                "{part} missing from {review_decl}"
            );
        }
        let create_wire = serde_json::to_value(&StandaloneScaffoldReview {
            replaces: None,
            legacy_module: None,
            ..review()
        })
        .unwrap();
        let create_keys = create_wire.as_object().unwrap();
        assert!(
            !create_keys.contains_key("replaces") && !create_keys.contains_key("legacyModule"),
            "a create's review omits both optional facts: {create_wire}"
        );
    }
}
