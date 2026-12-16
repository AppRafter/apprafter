// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Add wizard's LOCAL scaffold wire (D.6, WI-1089): the request the source
//! step sends, the held ready plan it confirms once, the typed refusals, the
//! runtime suggestions DTO, and the generate outcome's shape — the types only.
//! Moved from the native adapter (WI-1087, `desktop/src-tauri`'s
//! `target_ops/app_scaffold`) so this crate's TypeScript export generates them;
//! the gates themselves, the plan hold and the confirmed write stay in the
//! native shell, and execution rides the existing `op_execute` by the held
//! [`PlanView::op_id`](crate::ops::PlanView) alone.
//!
//! The review, the refusals' core arms and the generate outcome are the CORE's
//! own types ([`apprafter_core::apps::scaffold`]) reused WHOLE — no mirrors:
//! the manifest body, the destination paths and the gitignore effect are always
//! Core's render, and nothing outside Rust can hand a plan or content back (no
//! `Deserialize` on anything but the request). The wire carries nothing
//! private: the request is exactly the page's wizard choices, the ready answer
//! shows the held [`PlanView`] and the reviewed facts the confirm sheet shows,
//! and no cluster, no credential and no kubeconfig exist anywhere on it.

use serde::{Deserialize, Serialize};

use apprafter_core::apps::scaffold::{LocalScaffoldReview, NoLocalManifest};

use crate::ops::PlanView;

/// The Add wizard's local-scaffold request, as the page's wizard state holds
/// it: the selected folder plus CHOICES only. The manifest body, the
/// destination paths and the gitignore effect are never inputs — Core renders
/// and binds them. The runtime slug must be one the shared registry knows (the
/// suggestions' slugs); the name, the namespace and the `needs` kinds are
/// judged by Core before anything renders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LocalScaffoldArgs {
    /// The selected project folder, as the page holds it (`~/` allowed).
    pub folder: String,
    /// A runtime slug from the shared registry (the suggestions' slugs).
    pub runtime_slug: String,
    /// `metadata.name` — DNS-1123 (judged by Core, before anything renders).
    pub name: String,
    /// `metadata.namespace` — DNS-1123 (judged by Core).
    pub namespace: String,
    /// `--needs` kinds from the closed launch set (judged by Core).
    pub needs: Vec<String>,
}

/// The one `why` value only the native shell can refuse a local scaffold with:
/// a slug the shared registry does not know. Every other refusal is Core's own
/// [`NoLocalManifest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ExtraWhy {
    /// The runtime slug is not one the shared registry knows.
    UnknownRuntime,
}

/// Why no local plan exists, as the caller words each arm its own way. Shaped
/// so every arm carries the core's own `why` key: the shell's one extra arm
/// names itself `unknown_runtime` (the page's choices must come from the
/// suggestions), the rest are Core's typed refusals moved whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(untagged)]
pub enum LocalScaffoldRefusal {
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
    /// Core's own typed refusal ([`NoLocalManifest`]): the identity, the
    /// destination's facts or the render. Nothing was written, and no plan was
    /// registered.
    Core(NoLocalManifest),
}

/// A READY local scaffold, held: the plan view whose `op_id` is the ONLY way
/// to generate, plus the typed review the confirm sheet shows (the exact
/// bytes, the runtime facts, the reviewed gitignore effect). The plan's
/// payload stays in Rust — only this view and the review cross.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HeldLocalScaffold {
    /// The held plan: `op_execute` once, on this id, or nothing is written.
    pub view: PlanView,
    /// The reviewed facts ([`LocalScaffoldReview`]): the project, the exact
    /// destination, the exact bytes, runtime/name/namespace/port and the
    /// reviewed `.gitignore` action.
    pub review: LocalScaffoldReview,
}

/// What planning answered: a held, inspectable plan — or a typed refusal, with
/// no plan registered and nothing touched.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "scaffold", rename_all = "snake_case")]
pub enum LocalScaffoldPlanned {
    /// Every check passed; the exact effects are inspectable; nothing is
    /// written until the view's `op_id` is executed.
    Ready {
        /// The held plan and its review.
        plan: Box<HeldLocalScaffold>,
    },
    /// Refused before any plan existed ([`LocalScaffoldRefusal`]); the
    /// project was not touched.
    Refused {
        /// The typed why.
        why: LocalScaffoldRefusal,
    },
}

/// Detection confidence, as the CLI's wizard renders it (lower-cased).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum LocalScaffoldConfidence {
    /// No markers at all: the blank fallback is the only candidate.
    Fallback,
    /// Only a weak signal (a Dockerfile alone).
    Low,
    /// The primary marker is there, no lockfile (a bare `package.json`).
    Medium,
    /// Lockfile present: runtime and pin-source both evident.
    High,
}

/// One detected runtime candidate for the chosen folder: the registry slug,
/// the confidence, and the marker that triggered the match (so the wizard can
/// show "detected via `bun.lock`"). Read-only facts — nothing was probed but
/// the folder's own files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LocalScaffoldDetection {
    /// The preset's slug (the `--runtime` spelling) — the form's
    /// `runtimeSlug` value.
    pub runtime: String,
    /// How strong the match is.
    pub confidence: LocalScaffoldConfidence,
    /// The marker file (or content excerpt) that matched, when one did.
    pub marker: Option<String>,
}

/// One runtime choice the shared registry can render: the slug the form sends
/// and the display name the picker shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LocalScaffoldRuntimeChoice {
    /// The registry slug (the `--runtime` spelling).
    pub runtime: String,
    /// The registry's display wording.
    pub display: String,
}

/// The source step's runtime suggestions for ONE selected folder: the shared
/// detection of that folder beside the shared registry's closed choices — the
/// one place both facts come from, so the page's choices and the detection can
/// never drift apart. Read-only: filesystem marker reads only, no shell-out,
/// no network, no write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LocalScaffoldSuggestions {
    /// The folder's own detection, in the registry's stable marker order. A
    /// folder that holds nothing detects the blank fallback.
    pub detected: Vec<LocalScaffoldDetection>,
    /// Every preset the registry can render, in the picker's stable order.
    pub runtimes: Vec<LocalScaffoldRuntimeChoice>,
    /// The closed launch `--needs` set, in the CLI's own order.
    pub needs: Vec<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use apprafter_core::apps::scaffold::{GitignorePlan, LocalScaffoldReview, NoLocalManifest};
    use apprafter_core::{ChangeAction, PlanClass, PlannedChange};

    use super::{
        ExtraWhy, HeldLocalScaffold, LocalScaffoldArgs, LocalScaffoldConfidence,
        LocalScaffoldDetection, LocalScaffoldPlanned, LocalScaffoldRefusal,
        LocalScaffoldRuntimeChoice, LocalScaffoldSuggestions,
    };
    use crate::ops::{Gesture, OpId, PlanView};

    /// The request every wire-shape assertion starts from.
    fn args() -> LocalScaffoldArgs {
        LocalScaffoldArgs {
            folder: "~/code/demo".into(),
            runtime_slug: "bun".into(),
            name: "demo".into(),
            namespace: "demo-ns".into(),
            needs: vec!["pg".into()],
        }
    }

    /// The review, Core-shaped: the same struct the held plan carries.
    fn review() -> LocalScaffoldReview {
        LocalScaffoldReview {
            project: "/home/alex/code/demo".into(),
            apprafter_dir: "/home/alex/code/demo/apprafter".into(),
            destination: "/home/alex/code/demo/apprafter/Application.cue".into(),
            content: "package apprafter\n".into(),
            runtime_slug: "bun".into(),
            runtime_display: "Bun".into(),
            port: 3000,
            name: "demo".into(),
            namespace: "demo-ns".into(),
            needs: vec!["pg".into()],
            gitignore: GitignorePlan::Absent,
        }
    }

    /// The held view, as the operation manager answers it.
    fn view() -> PlanView {
        PlanView {
            op_id: OpId(7),
            class: PlanClass::Bounded,
            title: "Generate the local manifest of demo".into(),
            changes: vec![PlannedChange {
                kind: "LocalManifest".into(),
                object: "/home/alex/code/demo/apprafter/Application.cue".into(),
                action: ChangeAction::Create,
                detail: Some("Bun · port 3000".into()),
            }],
            target: None,
            expires_at_ms: 600_000,
            gesture: Gesture::None,
        }
    }

    #[test]
    fn the_request_crosses_camel_case_with_only_the_page_s_choices() {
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
            ["folder", "name", "namespace", "needs", "runtimeSlug"],
            "{wire}"
        );
        assert_eq!(wire["runtimeSlug"], json!("bun"));
        assert_eq!(wire["needs"], json!(["pg"]));
        // The request round-trips: the page's words come back unchanged.
        let back: LocalScaffoldArgs = serde_json::from_value(wire).unwrap();
        assert_eq!(back, args());
    }

    /// The refusal's shell-only arm names itself `unknown_runtime`; a core
    /// arm is Core's own serialisation MOVED WHOLE — byte-equal to the core
    /// enum's own wire value (the no-mirror drift guard).
    #[test]
    fn the_refusal_arms_are_the_shell_s_one_and_the_core_s_own() {
        let unknown = LocalScaffoldRefusal::UnknownRuntime {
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

        let core = NoLocalManifest::ManifestExists {
            path: "/home/alex/code/demo/apprafter/Application.cue".into(),
        };
        let carried = LocalScaffoldRefusal::Core(core.clone());
        assert_eq!(
            serde_json::to_value(&carried).unwrap(),
            serde_json::to_value(&core).unwrap(),
            "a core arm is the core's own wire shape, never a re-shape"
        );
    }

    /// The planned answer's two arms, as the wire tags them: `ready` holds the
    /// view and the review and nothing private (no plan payload anywhere),
    /// `refused` carries the typed why.
    #[test]
    fn the_planned_arms_carry_the_held_plan_or_the_typed_why() {
        let held = HeldLocalScaffold {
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
        assert_eq!(
            held_wire["review"],
            serde_json::to_value(review()).unwrap(),
            "the review is Core's own serialisation"
        );
        assert!(
            !serde_json::to_string(&held_wire)
                .unwrap()
                .contains("payload"),
            "the plan's Rust-side payload never crosses"
        );

        let ready = LocalScaffoldPlanned::Ready {
            plan: Box::new(held),
        };
        let wire = serde_json::to_value(&ready).unwrap();
        assert_eq!(wire["scaffold"], json!("ready"), "{wire}");
        assert_eq!(wire["plan"]["view"]["opId"], json!(7));
        assert_eq!(wire["plan"]["view"]["target"], Value::Null);

        let refused = LocalScaffoldPlanned::Refused {
            why: LocalScaffoldRefusal::Core(NoLocalManifest::ProjectMissing {
                path: "~/code/ghost".into(),
            }),
        };
        let wire = serde_json::to_value(&refused).unwrap();
        assert_eq!(wire["scaffold"], json!("refused"), "{wire}");
        assert_eq!(wire["why"]["why"], json!("project_missing"), "{wire}");
    }

    /// The suggestions DTO: the folder's detection beside the registry's
    /// closed choices — confidence lower-cased, the marker the trigger's own
    /// name, the slug the form sends back.
    #[test]
    fn the_suggestions_dto_is_the_detection_beside_the_closed_choices() {
        let suggestions = LocalScaffoldSuggestions {
            detected: vec![
                LocalScaffoldDetection {
                    runtime: "bun".into(),
                    confidence: LocalScaffoldConfidence::High,
                    marker: Some("bun.lock".into()),
                },
                LocalScaffoldDetection {
                    runtime: "blank".into(),
                    confidence: LocalScaffoldConfidence::Fallback,
                    marker: None,
                },
            ],
            runtimes: vec![
                LocalScaffoldRuntimeChoice {
                    runtime: "bun".into(),
                    display: "Bun".into(),
                },
                LocalScaffoldRuntimeChoice {
                    runtime: "blank".into(),
                    display: "blank".into(),
                },
            ],
            needs: vec!["pg".into(), "redis".into(), "disk".into()],
        };
        let wire = serde_json::to_value(&suggestions).unwrap();
        assert_eq!(
            wire["detected"],
            json!([
                { "runtime": "bun", "confidence": "high", "marker": "bun.lock" },
                { "runtime": "blank", "confidence": "fallback", "marker": null },
            ]),
            "{wire}"
        );
        assert_eq!(
            wire["runtimes"],
            json!([
                { "runtime": "bun", "display": "Bun" },
                { "runtime": "blank", "display": "blank" },
            ]),
            "{wire}"
        );
        assert_eq!(wire["needs"], json!(["pg", "redis", "disk"]), "{wire}");
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_keep_the_tags_and_the_request() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let request = LocalScaffoldArgs::decl(&cfg);
        for part in [
            "folder: string",
            "runtimeSlug: string",
            "name: string",
            "namespace: string",
            "needs: Array<string>",
        ] {
            assert!(request.contains(part), "{part} missing from {request}");
        }
        let refusal = LocalScaffoldRefusal::decl(&cfg);
        for part in [
            "why: ExtraWhy",
            "slug: string",
            "supported: Array<string>",
            "| NoLocalManifest",
        ] {
            assert!(refusal.contains(part), "{part} missing from {refusal}");
        }
        let extra = ExtraWhy::decl(&cfg);
        assert!(
            extra.contains("\"unknown_runtime\""),
            "the shell-only arm's literal: {extra}"
        );
        let planned = LocalScaffoldPlanned::decl(&cfg);
        for part in [
            "\"scaffold\": \"ready\"",
            "\"scaffold\": \"refused\"",
            "plan: HeldLocalScaffold",
            "why: LocalScaffoldRefusal",
        ] {
            assert!(planned.contains(part), "{part} missing from {planned}");
        }
        let held = HeldLocalScaffold::decl(&cfg);
        for part in ["view: PlanView", "review: LocalScaffoldReview"] {
            assert!(held.contains(part), "{part} missing from {held}");
        }
        let suggestions = LocalScaffoldSuggestions::decl(&cfg);
        for part in [
            "detected: Array<LocalScaffoldDetection>",
            "runtimes: Array<LocalScaffoldRuntimeChoice>",
            "needs: Array<string>",
        ] {
            assert!(
                suggestions.contains(part),
                "{part} missing from {suggestions}"
            );
        }
        let confidence = LocalScaffoldConfidence::decl(&cfg);
        for part in ["\"high\"", "\"fallback\""] {
            assert!(
                confidence.contains(part),
                "{part} missing from {confidence}"
            );
        }
    }
}
