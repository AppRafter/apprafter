// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Add wizard's registration wire (D.6, WI-1085): the form the page fills, the
//! typed answer the prepare read completes with, and the coverage gate it names —
//! the types only. The gates themselves, the plan hold and the confirmed write stay
//! in the native shell (`desktop/src-tauri/src/target_ops/app_add.rs`, WI-1084);
//! these declarations are the contract both sides compile against, and the TypeScript
//! the export test writes is generated from exactly these items — never guessed.
//!
//! The wire carries nothing private: the form is exactly the user-editable fields,
//! the prepared answer shows the bounded review ([`PlanView`]) and typed refusals,
//! and the manifest, the ready plan's payload and the kubeconfig never cross.

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// The form the Add wizard confirms: exactly the user-editable fields, in the
/// page's own words. Every text field is trimmed by the native gate (the CLI's
/// wizard trims its prompts the same way) and refused when the trimmed value is
/// clearly unusable — empty, option-shaped (`-…`), credential-bearing, or not an
/// identity Kubernetes could ever have given an object — before anything is read
/// or probed.
///
/// No caller-supplied manifest, plan, provenance or Argo name exists: those are
/// derived in Rust from the shared core helpers, never accepted from the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AppAddForm {
    /// The explicitly selected target the registration is prepared against.
    /// Resolved as [`apprafter_core::TargetRef::named`] — never the CLI's active
    /// pointer, never substituted.
    pub target: String,
    /// The Git repository, in any form the shared canonicalisation accepts (the
    /// registration shape Argo CD clones is derived here, not carried).
    pub repo_url: String,
    /// `spec.source.targetRevision` — the branch or tag as typed.
    pub revision: String,
    /// The in-repo source directory as typed (`/`, empty and a leading `/`
    /// all mean the repository root, per the shared normalisation).
    pub directory: String,
    /// The logical application name (the `apprafter.io/application` label).
    pub logical_name: String,
    /// The Argo CD AppProject (`spec.project`) — a Kubernetes object name
    /// (an RFC 1123 subdomain, the core's own object-name rule), not a
    /// label: the native gate refuses anything else before any read.
    pub project: String,
    /// The destination namespace (`spec.destination.namespace`) — the exact
    /// caller value is kept, never derived from the name.
    pub namespace: String,
    /// The deployment environment (ADR 0044), if any: `<name>-<env>` is
    /// derived from it, never typed twice.
    pub env: Option<String>,
    /// The credential-coverage choice (1.79c S5): `Present` never blocks,
    /// `Confirmed` pre-flights a private repo against the cluster's
    /// validated credentials.
    pub gate: apprafter_core::apps::CoverageGate,
    /// The reachability choice, the user's own (the CLI's `--no-ping`,
    /// typed): omitted or `false` runs the CLI's normal pre-flight — ONE
    /// bounded, cancellable, noninteractive `git ls-remote --exit-code <url>
    /// HEAD` against the validated canonical HTTPS form, before any cluster
    /// read; `true` runs no git child at all. Nothing else probes, and no
    /// `verified` fact is invented either way: the probe is a gate, its
    /// answer never becomes a wire claim.
    #[serde(default)]
    pub skip_git_check: bool,
}

/// Why the form itself is refused — the native gate's typed answer, decided
/// before the target is resolved, before any access opens, before any Git or
/// cluster action (a `skipGitCheck` never skips this gate). Every refusal says
/// WHICH field; a `repo` fact is always the display form (the scheme kept, any
/// embedded login, query and fragment cut), exactly the reduction the review
/// and the `app list` cell take. No arm echoes the raw rejected text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppAddFormRefusal {
    /// A required field is empty after trimming. Nothing is guessed in its
    /// place — a default would be a destination the operator did not name.
    Empty {
        /// Which form field (`"repository"`, `"name"`, …).
        field: &'static str,
    },
    /// The field begins with `-`: an option-shaped value, the shape of a
    /// CLI flag pasted into a form field. Refused as itself, never parsed
    /// into a value it was not meant to be.
    OptionShaped {
        /// Which form field.
        field: &'static str,
    },
    /// The remote, after the shared canonicalisation, still carries a place
    /// a credential hides: a userinfo in its authority, or a query or
    /// fragment. Such a URL would paste those bytes into the cluster's
    /// Application object, where anyone who can read the CR can read them.
    /// Refused, never cleaned up silently.
    UnsafeRemote {
        /// The remote as displayed (login, query and fragment cut).
        repo: String,
    },
    /// A scheme-less remote whose first path-free segment reads as
    /// credentials in search of a scheme (`user:secret@host/org/repo` — a
    /// colon before the `@`). Which part is login and which is host cannot
    /// be known, so no canonical form exists to register and no display cut
    /// can be trusted with it: the core's own suggestion path refuses the
    /// same shape rather than guess, and this refusal echoes nothing back.
    AmbiguousRemote,
    /// The remote is not a repository this surface can register at all —
    /// another scheme (`file://`, `git://`), git's remote-helper syntax
    /// (`ext::…`), a local or bare path, a drive letter, or an `https://`
    /// URL with no host. The supported forms are the normalised HTTPS
    /// remote and its scp/ssh input aliases, exactly the shapes the shared
    /// canonicalisation documents. Refused BEFORE any Git or cluster
    /// action — a skipped reachability check never skips this gate — and
    /// without reflecting the rejected text back.
    UnsupportedRemote,
    /// The source path names a manifest FILE, not a directory (ADR 0063
    /// §Decision 4): Argo CD only rejects it at manifest-generation time,
    /// so the Application would be admitted and then sit in
    /// `ComparisonError` forever with nothing else to catch it. The CLI's
    /// same rule — the local-checkout arm is the source-suggestion step's,
    /// so this gate carries its remote-only half: a known manifest
    /// extension on the last segment.
    ManifestFile {
        /// The path as the render would store it (the normalised shape).
        path: String,
    },
    /// An identity that is clearly not a Kubernetes name: the namespace
    /// (and, as a fast pre-check agreeing with the core prepare's own
    /// authority, the logical name and env) is not a DNS-1123 label, or the
    /// AppProject is not a Kubernetes object name (an RFC 1123 subdomain —
    /// the core's `apps::is_dns_subdomain` rule, dots included). The exact
    /// typed refusal for the first two remains the core prepare's
    /// `InvalidName` — this gate only refuses what no read is needed to
    /// see.
    InvalidIdentity {
        /// Which form field (`"namespace"`, `"name"`, `"environment"`).
        field: &'static str,
        /// The value that failed.
        name: String,
    },
}

/// What the prepare read answers, typed, as its operation's completed
/// result. All five arms are truthful ends: nothing has been applied in
/// any of them, and a `Ready` plan is only ever answered while this
/// operation's admission still stands — the page confirms it once, by its
/// held `OpId`, through the normal `op_execute`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppAddPrepared {
    /// The checks passed and the bounded review is HELD in the operation
    /// manager: confirm runs it by its [`OpId`](crate::OpId) through the
    /// normal `op_execute`, and nothing about it is accepted again.
    Ready {
        /// What the page shows and confirms; the plan itself stays in Rust.
        plan: PlanView,
    },
    /// The exact typed preflight refusal the core prepare produced —
    /// verbatim (`name_taken`, `coverage_uncovered`, `coverage_unverified`,
    /// `invalid_name`, `identity_mismatch`, `wrong_target`), never
    /// re-worded, no read invented for it.
    Refused {
        /// The typed why.
        why: apprafter_core::apps::NoRegistration,
    },
    /// The form was refused by the native gate — typed
    /// ([`AppAddFormRefusal`]), before the target was resolved and before
    /// anything was probed.
    Invalid {
        /// The typed why, naming the field.
        why: AppAddFormRefusal,
    },
    /// The normal pre-flight (the user's reachability choice left it on)
    /// refused: the validated canonical HTTPS remote did not answer
    /// `git ls-remote --exit-code … HEAD`. Typed and controlled — the repo
    /// as DISPLAYED, never the raw URL, never git's stderr — and NO
    /// cluster read follows it.
    Unreachable {
        /// The repo as displayed.
        repo: String,
    },
    /// The pre-flight could not be asked at all — git missing on the tool
    /// search path, the read outliving its bound, or the URL not being the
    /// safe validated HTTPS form (no child ever runs for that one).
    /// Distinct from `Unreachable` on purpose: nothing was learned about
    /// the remote, and that is a different truth.
    ProbeUnavailable {
        /// The typed impossibility.
        why: apprafter_core::apps::source::ProbeUnavailable,
        /// The repo as displayed.
        repo: String,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{AppAddForm, AppAddFormRefusal, AppAddPrepared};

    /// The form every wire-shape assertion starts from.
    fn form() -> AppAddForm {
        AppAddForm {
            target: "prod".into(),
            repo_url: "git@git.example.com:org/web.git".into(),
            revision: "main".into(),
            directory: "/apps/web".into(),
            logical_name: "web".into(),
            project: "apps".into(),
            namespace: "web-prod-ns".into(),
            env: Some("prod".into()),
            gate: apprafter_core::apps::CoverageGate::Present,
            skip_git_check: false,
        }
    }

    #[test]
    fn the_form_crosses_camel_case_with_only_the_editable_fields() {
        let wire = serde_json::to_value(form()).unwrap();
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
                "directory",
                "env",
                "gate",
                "logicalName",
                "namespace",
                "project",
                "repoUrl",
                "revision",
                "skipGitCheck",
                "target",
            ],
            "{wire}"
        );
        assert_eq!(wire["skipGitCheck"], json!(false));
        assert_eq!(wire["gate"], json!("present"));
    }

    /// The page may omit the reachability choice: it defaults to false —
    /// the CLI's normal pre-flight — never to a skipped check.
    #[test]
    fn an_omitted_skip_git_check_defaults_to_false() {
        let raw = r#"{"target":"prod","repoUrl":"https://git.example.com/org/web","revision":"main","directory":"apps/web","logicalName":"web","project":"apps","namespace":"web-prod-ns","env":null,"gate":"confirmed"}"#;
        let parsed: AppAddForm = serde_json::from_str(raw).unwrap();
        assert!(!parsed.skip_git_check);
        assert_eq!(parsed.gate, apprafter_core::apps::CoverageGate::Confirmed);
    }

    #[test]
    fn the_prepared_arms_have_their_wire_tags() {
        let invalid = AppAddPrepared::Invalid {
            why: AppAddFormRefusal::UnsupportedRemote,
        };
        assert_eq!(
            serde_json::to_value(&invalid).unwrap(),
            json!({ "prepare": "invalid", "why": { "why": "unsupported_remote" } })
        );
        let unreachable = AppAddPrepared::Unreachable {
            repo: "git.example.com/org/web".into(),
        };
        let wire = serde_json::to_value(&unreachable).unwrap();
        assert_eq!(wire["prepare"], json!("unreachable"));
        assert_eq!(wire["repo"], json!("git.example.com/org/web"));
        let probe = AppAddPrepared::ProbeUnavailable {
            why: apprafter_core::apps::source::ProbeUnavailable::NoGit,
            repo: "git.example.com/org/web".into(),
        };
        let wire = serde_json::to_value(&probe).unwrap();
        assert_eq!(wire["prepare"], json!("probe_unavailable"));
        assert_eq!(wire["why"], json!("no_git"));
        assert_eq!(wire["repo"], json!("git.example.com/org/web"));
    }

    /// A ready answer shows the review's shape and nothing private: the plan
    /// view's own keys, no payload anywhere.
    #[test]
    fn a_ready_answer_is_the_review_view_and_nothing_else() {
        use apprafter_core::{ChangeAction, PlanClass, PlannedChange};
        let ready = AppAddPrepared::Ready {
            plan: crate::ops::PlanView {
                op_id: crate::ops::OpId(7),
                class: PlanClass::Bounded,
                title: "Register Argo CD Application 'web-prod'".into(),
                changes: vec![PlannedChange {
                    kind: "Application".into(),
                    object: "web-prod".into(),
                    action: ChangeAction::Create,
                    detail: Some("repository: git.example.com/org/web".into()),
                }],
                target: Some("prod".into()),
                expires_at_ms: 600_000,
                gesture: crate::ops::Gesture::None,
            },
        };
        let wire = serde_json::to_value(&ready).unwrap();
        assert_eq!(wire["prepare"], json!("ready"));
        let plan = wire["plan"].as_object().expect("the plan view");
        assert!(plan.contains_key("opId") && plan.contains_key("changes"));
        assert!(
            !serde_json::to_string(&wire).unwrap().contains("kubeconfig"),
            "no private payload rides the answer"
        );
    }

    #[test]
    fn every_refusal_names_its_shape_and_none_echoes_raw_text() {
        let refusals = [
            (
                AppAddFormRefusal::Empty {
                    field: "repository",
                },
                "empty",
            ),
            (
                AppAddFormRefusal::OptionShaped { field: "revision" },
                "option_shaped",
            ),
            (
                AppAddFormRefusal::UnsafeRemote {
                    repo: "git.example.com/org/web".into(),
                },
                "unsafe_remote",
            ),
            (AppAddFormRefusal::AmbiguousRemote, "ambiguous_remote"),
            (AppAddFormRefusal::UnsupportedRemote, "unsupported_remote"),
            (
                AppAddFormRefusal::ManifestFile {
                    path: "apps/web/App.cue".into(),
                },
                "manifest_file",
            ),
            (
                AppAddFormRefusal::InvalidIdentity {
                    field: "namespace",
                    name: "Web_Prod".into(),
                },
                "invalid_identity",
            ),
        ];
        for (refusal, tag) in refusals {
            let wire = serde_json::to_value(&refusal).unwrap();
            assert_eq!(wire["why"], json!(tag), "{refusal:?}");
            assert!(wire.as_object().unwrap().contains_key("why"));
        }
        // The two refusals that carry no fact at all carry no fact at all.
        for bare in [
            AppAddFormRefusal::AmbiguousRemote,
            AppAddFormRefusal::UnsupportedRemote,
        ] {
            let wire = serde_json::to_value(&bare).unwrap();
            let keys: Vec<&str> = wire
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(keys, ["why"], "{bare:?} echoes nothing but its tag");
        }
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_keep_the_tags_and_the_optional_choice() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let form = AppAddForm::decl(&cfg);
        for part in [
            "target: string",
            "repoUrl: string",
            "logicalName: string",
            "env: string | null",
            "gate: CoverageGate",
            "skipGitCheck",
        ] {
            assert!(form.contains(part), "{part} missing from {form}");
        }
        let refusal = AppAddFormRefusal::decl(&cfg);
        for part in ["\"why\": \"unsupported_remote\"", "\"why\": \"empty\""] {
            assert!(refusal.contains(part), "{part} missing from {refusal}");
        }
        let prepared = AppAddPrepared::decl(&cfg);
        for part in [
            "\"prepare\": \"ready\"",
            "\"prepare\": \"refused\"",
            "\"prepare\": \"invalid\"",
            "\"prepare\": \"unreachable\"",
            "\"prepare\": \"probe_unavailable\"",
            "plan: PlanView",
            "why: NoRegistration",
        ] {
            assert!(prepared.contains(part), "{part} missing from {prepared}");
        }
    }
}
