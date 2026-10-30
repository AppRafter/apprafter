// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The H1 access-state fixture pack (WI-665): the nine access scenes the D.5 screens key
//! their access state on, every reach produced by the core's own fixture producers and
//! error projections through the desktop's real envelope constructors — the two answered
//! scenes from the core's committed fixtures, the other seven from a fresh synthetic
//! `CoreError` value through [`LiveRead::from_top`]. Plus the one separate desktop fence
//! sample: a fixture-only `UiError` literal that models the future UI-side rejection
//! (overview §3.6/§4.4), never a reach and never a Core variant — no production constant,
//! registry entry or handler exists for it here.
//!
//! Fixture-only, like every `fixtures` consumer: no clock, file, environment, process,
//! provider, store or cluster is touched. `CoreError` is not `Clone`, so every call
//! builds its own fresh owned error values.

use std::collections::BTreeMap;

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::error::{CoreError, CoreResult};
use apprafter_core::fixtures::report::{self, PlatformCase, TopCase, FIXED_EPOCH_MS};
use apprafter_core::kube::KubeErrorKind;
use apprafter_core::top::TopRead;
use apprafter_desktop_ipc::{LiveRead, UiError};
use serde::Serialize;

/// The pack both paired artifacts are cut from: the receipt time, the synthetic target,
/// the nine access scenes keyed by catalog id, and the separate fence sample. Test-only —
/// it exists to be serialized and checked, never an IPC type: no production result
/// signature changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct H1AccessFixtures {
    /// Every reach's receipt time: the fixtures' fixed epoch.
    pub at: u64,
    /// The synthetic target the scenes name: fixture metadata, not a real store's.
    pub target: String,
    /// The nine access scenes' reaches, keyed by catalog id.
    pub reaches: BTreeMap<String, ClusterReach>,
    /// The separate desktop fence sample: the future UI's own rejection, never a reach.
    pub fence: UiError,
}

/// The synthetic target the scenes name.
const TARGET: &str = "fixture-prod";
/// The synthetic path string the store-refusal scene names: scenario data the core's own
/// error carries — nothing reads, creates or checks it.
const REFUSED_STORE_PATH: &str = "fixture-store/age.key";
/// The synthetic `kubectl` the tool-missing scene names: the value the core's own access
/// resolves for, as scenario data — no resolver ever runs here.
const TOOL: &str = "kubectl";
/// The synthetic scene text the tool-missing error names: who needed the tool.
const NEEDED_BY: &str = "cluster reads";
/// The synthetic scene text the tool-missing error names: what for.
const PURPOSE: &str = "read the cluster";
/// The synthetic scene text the tool-missing error names, source-neutral — a sentence,
/// never a CLI command: the core's projection embeds it in the help the screens show.
const INSTALL: &str =
    "AppRafter needs kubectl on PATH: install it with your usual package manager.";
/// The synthetic scene text the unreachable error carries: scenario data, never an
/// actual cluster's answer.
const UNREACHABLE_DETAIL: &str = "fixture: the cluster API request got no answer";
/// The synthetic scene text the unauthorized error carries: scenario data, never an
/// actual credential's fate.
const UNAUTHORIZED_DETAIL: &str = "fixture: the cached credential no longer opens the cluster";
/// The synthetic scene text the failed error carries: scenario data, never an actual
/// cluster's answer.
const FAILED_DETAIL: &str = "fixture: the cluster API request failed for another reason";
/// The fence sample's sentence, fixture-only (overview §3.6/§4.4): a source-neutral
/// description of the future development-build fence, with no command or instruction.
const FENCE_MESSAGE: &str =
    "This development build reads clusters only of a store inside APPRAFTER_SANDBOX.";

/// The paired TS literal's three exact parts: the double-quoted import the existing
/// resolver requires, the const's prefix, and its `satisfies` suffix. The tests cut the
/// embedded JSON back out with these — no generic cast, no parse-and-pray.
const TS_IMPORT_LINE: &str = "import type { H1AccessFixtures } from \"../H1AccessFixtures\";\n";
const TS_CONST_PREFIX: &str = "export const H1_ACCESS_FIXTURES = ";
const TS_CONST_SUFFIX: &str = " satisfies H1AccessFixtures;\n";

/// The fence sample, built fresh: the desktop's own future UI-side rejection as a
/// fixture-only `UiError` literal (overview §3.6/§4.4) — not a [`ClusterReach`], not a
/// Core variant, and nothing here implements or enforces it.
fn fence() -> UiError {
    UiError {
        code: Some("apprafter::desktop::outside_sandbox".to_string()),
        message: FENCE_MESSAGE.to_string(),
        help: None,
        causes: Vec::new(),
        fields: BTreeMap::new(),
    }
}

/// The scene's fresh error value: `CoreError` is not `Clone`, so every call builds a new
/// owned value — nothing is stored or shared. Every field is synthetic scenario data; no
/// resolver, file, store or cluster ever sees it. A cancel is never one of these: it is
/// the caller's error, and the constructors keep it one.
fn error_of(id: &str) -> CoreError {
    match id {
        "unreachable" => CoreError::Kube {
            kind: KubeErrorKind::Unreachable,
            detail: UNREACHABLE_DETAIL.to_string(),
        },
        "unauthorized" => CoreError::Kube {
            kind: KubeErrorKind::Unauthorized,
            detail: UNAUTHORIZED_DETAIL.to_string(),
        },
        "no_cluster_not_provisioned" => CoreError::NoCluster {
            target: TARGET.to_string(),
            why: NoClusterWhy::NotProvisioned,
        },
        "no_cluster_not_cached" => CoreError::NoCluster {
            target: TARGET.to_string(),
            why: NoClusterWhy::NotCached,
        },
        "store_refused" => CoreError::AgeKeyMissing {
            path: REFUSED_STORE_PATH.to_string(),
        },
        "tool_missing" => CoreError::Cli(cli_core::CliError::ExternalToolNotFound {
            tool: TOOL.to_string(),
            needed_by: NEEDED_BY.to_string(),
            purpose: PURPOSE.to_string(),
            install: INSTALL.to_string(),
        }),
        "failed" => CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: FAILED_DETAIL.to_string(),
        },
        other => panic!("no error scene named {other}"),
    }
}

/// The scene's envelope through the real `from_top` constructor, at the fixed epoch: a
/// failed read is an answer — the core's own classification with no report.
fn envelope_of(error: CoreError) -> CoreResult<LiveRead<TopRead>> {
    LiveRead::from_top(Err(error), FIXED_EPOCH_MS)
}

/// The scene's reach: a fresh error through the real constructor. Only a cancel comes
/// back as `Err` — the command's error, never a fixture reach.
fn reach_of(error: CoreError) -> ClusterReach {
    envelope_of(error)
        .expect("a fixture envelope is never cancelled")
        .reach
}

/// Builds the nine-scene pack at the fixtures' fixed epoch. The two answered scenes come
/// from the core's own fixture producers through the real envelope constructors; the
/// seven error scenes go through the same constructor with fresh synthetic errors.
/// Nothing is unwrapped early, reclassified or overridden — the constructors and
/// [`ClusterReach`]'s own `from_error` do all the classifying.
///
/// # Panics
///
/// Panics when a core fixture producer fails: an unexpected producer error fails the
/// build — it is never silently serialized as a successful empty case. The envelope
/// constructors' `expect` is safe the same way: they err only on a cancel, and no
/// fixture error here is a cancel.
pub fn build_pack() -> H1AccessFixtures {
    let now = report::fixed_now();

    let top = report::top(TopCase::NoNodes);
    assert!(
        top.is_ok(),
        "reached: the core fixture producer failed: {:?}",
        top.as_ref().err()
    );
    let reached = LiveRead::from_top(top, FIXED_EPOCH_MS)
        .expect("a fixture envelope is never cancelled")
        .reach;

    let platform = report::platform(PlatformCase::NoStack, now);
    assert!(
        platform.is_ok(),
        "not_bootstrapped: the core fixture producer failed: {:?}",
        platform.as_ref().err()
    );
    let not_bootstrapped = LiveRead::from_platform(platform, FIXED_EPOCH_MS)
        .expect("a fixture envelope is never cancelled")
        .reach;

    let mut reaches = BTreeMap::from([
        ("reached".to_string(), reached),
        ("not_bootstrapped".to_string(), not_bootstrapped),
    ]);
    for id in [
        "unreachable",
        "unauthorized",
        "no_cluster_not_provisioned",
        "no_cluster_not_cached",
        "store_refused",
        "tool_missing",
        "failed",
    ] {
        reaches.insert(id.to_string(), reach_of(error_of(id)));
    }

    H1AccessFixtures {
        at: FIXED_EPOCH_MS,
        target: TARGET.to_string(),
        reaches,
        fence: fence(),
    }
}

/// The paired artifacts from ONE serialized [`serde_json::Value`]: `(json, ts)`. The pack
/// becomes a `Value` once, `body` is that value's pretty text, and both artifacts are cut
/// from that one body — `json` is `body` plus the JSON artifact's own terminating newline,
/// `ts` is the TypeScript literal embedding `body` itself, so the newline stays outside
/// the literal and `satisfies` attaches to the value (a newline before the operator is a
/// TypeScript syntax error). Never a parse, a cast, or a second authoring of the facts.
pub fn paired_artifacts() -> (String, String) {
    let value = serde_json::to_value(build_pack()).expect("the pack serializes");
    let body = serde_json::to_string_pretty(&value).expect("the wire value prints");
    let json = format!("{body}\n");
    let ts = format!("{TS_IMPORT_LINE}{TS_CONST_PREFIX}{body}{TS_CONST_SUFFIX}");
    (json, ts)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{json, Value};

    use super::*;

    /// The one classification of a reach, for the catalog test's wire check: an
    /// exhaustive test-only match with no wildcard, so a new Core reach variant stops
    /// compiling here until the catalog decides it — never silently unsampled.
    fn tag_of(reach: &ClusterReach) -> &'static str {
        match reach {
            ClusterReach::Reached => "reached",
            ClusterReach::NotBootstrapped => "not_bootstrapped",
            ClusterReach::NoCluster { .. } => "no_cluster",
            ClusterReach::StoreRefused { .. } => "store_refused",
            ClusterReach::ToolMissing { .. } => "tool_missing",
            ClusterReach::Unreachable { .. } => "unreachable",
            ClusterReach::Unauthorized { .. } => "unauthorized",
            ClusterReach::Failed { .. } => "failed",
        }
    }

    /// The catalog: exactly the nine contract ids, exactly the eight distinct core status
    /// tags on the wire (the two no-cluster scenes share theirs), the fixed epoch and the
    /// synthetic target, and both no-cluster reasons sampled as the core's typed values.
    #[test]
    fn catalog_has_nine_cases_and_eight_core_reach_tags() {
        let pack = build_pack();
        assert_eq!(pack.at, FIXED_EPOCH_MS);
        assert_eq!(pack.target, "fixture-prod");
        assert_eq!(pack.reaches.len(), 9);
        assert_eq!(
            pack.reaches
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "reached",
                "not_bootstrapped",
                "unreachable",
                "unauthorized",
                "no_cluster_not_provisioned",
                "no_cluster_not_cached",
                "store_refused",
                "tool_missing",
                "failed",
            ])
        );

        // The wire's own tags, one per scene, exactly eight distinct — checked against
        // the exhaustive oracle, never against prose.
        let mut tags = BTreeSet::new();
        for (id, reach) in &pack.reaches {
            let wire = serde_json::to_value(reach).expect("the reach serializes");
            let tag = wire["status"]
                .as_str()
                .expect("every reach is status-tagged")
                .to_string();
            assert_eq!(
                tag,
                tag_of(reach),
                "{id}: the wire tag and the oracle disagree"
            );
            tags.insert(tag);
        }
        assert_eq!(
            tags,
            BTreeSet::from([
                "reached".to_string(),
                "not_bootstrapped".to_string(),
                "no_cluster".to_string(),
                "store_refused".to_string(),
                "tool_missing".to_string(),
                "unreachable".to_string(),
                "unauthorized".to_string(),
                "failed".to_string(),
            ])
        );

        assert_eq!(
            pack.reaches["no_cluster_not_provisioned"],
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotProvisioned
            }
        );
        assert_eq!(
            pack.reaches["no_cluster_not_cached"],
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotCached
            }
        );
    }

    /// The seven error scenes are the core's own projections of real error values: every
    /// envelope carries no report and the fixed receipt time, a fresh error projects to
    /// exactly the pack's reach, and the typed facts — code, kind, detail, path, why,
    /// tool fields — are the core's own, never re-classified or re-parsed from prose.
    /// Nothing here invokes a tool, the network, a store or auth.
    #[test]
    fn error_projections_keep_core_kind_code_detail_and_absent_reports() {
        let pack = build_pack();
        for id in [
            "unreachable",
            "unauthorized",
            "no_cluster_not_provisioned",
            "no_cluster_not_cached",
            "store_refused",
            "tool_missing",
            "failed",
        ] {
            let envelope =
                envelope_of(error_of(id)).expect("a fixture envelope is never cancelled");
            assert!(
                envelope.report.is_none(),
                "{id}: an error scene fabricates no report"
            );
            assert_eq!(envelope.at, FIXED_EPOCH_MS, "{id}");
            assert_eq!(
                envelope.reach, pack.reaches[id],
                "{id}: a fresh error projects identically"
            );
        }

        let ClusterReach::Unreachable { error } = &pack.reaches["unreachable"] else {
            panic!(
                "expected unreachable, got {:?}",
                pack.reaches["unreachable"]
            )
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::cluster::kube_failed")
        );
        assert_eq!(error.fields["kind"], json!("unreachable"));
        assert!(error.message.contains(UNREACHABLE_DETAIL), "{error:?}");

        let ClusterReach::Unauthorized { error } = &pack.reaches["unauthorized"] else {
            panic!(
                "expected unauthorized, got {:?}",
                pack.reaches["unauthorized"]
            )
        };
        assert_eq!(error.fields["kind"], json!("unauthorized"));

        let ClusterReach::Failed { error } = &pack.reaches["failed"] else {
            panic!("expected failed, got {:?}", pack.reaches["failed"])
        };
        assert_eq!(error.fields["kind"], json!("other"));

        // The no-cluster reach carries the core's own typed reason; its projection keeps
        // code, target and why as structured fields.
        for (id, why) in [
            ("no_cluster_not_provisioned", "not_provisioned"),
            ("no_cluster_not_cached", "not_cached"),
        ] {
            assert!(matches!(&pack.reaches[id], ClusterReach::NoCluster { .. }));
            let projected = UiError::from(&error_of(id));
            assert_eq!(
                projected.code.as_deref(),
                Some("apprafter::cluster::no_cluster")
            );
            assert_eq!(projected.fields["target"], json!("fixture-prod"));
            assert_eq!(projected.fields["why"], json!(why));
        }

        let ClusterReach::StoreRefused { error } = &pack.reaches["store_refused"] else {
            panic!(
                "expected store refused, got {:?}",
                pack.reaches["store_refused"]
            )
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::secrets::age_key_missing")
        );
        assert_eq!(error.fields["path"], json!(REFUSED_STORE_PATH));

        let ClusterReach::ToolMissing { error } = &pack.reaches["tool_missing"] else {
            panic!(
                "expected tool missing, got {:?}",
                pack.reaches["tool_missing"]
            )
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::env::tool_not_found")
        );
        assert_eq!(error.fields["tool"], json!("kubectl"));
        assert_eq!(error.fields["neededBy"], json!(NEEDED_BY));
        assert_eq!(error.fields["purpose"], json!(PURPOSE));
        let help = error
            .help
            .as_deref()
            .expect("the core projects a neutral help");
        assert!(!help.contains('`'), "no CLI command in the help: {help}");
    }

    /// The two answered scenes come from the core's own fixtures through the real
    /// envelope constructors, and a cancel never becomes a fixture reach: `from_top`
    /// returns it as the caller's `Err`.
    #[test]
    fn reached_and_bootstrap_answers_use_core_and_cancellation_stays_an_error() {
        let top = report::top(TopCase::NoNodes);
        assert!(
            top.is_ok(),
            "the core fixture producer failed: {:?}",
            top.as_ref().err()
        );
        let envelope =
            LiveRead::from_top(top, FIXED_EPOCH_MS).expect("a fixture envelope is never cancelled");
        assert_eq!(envelope.reach, ClusterReach::Reached);
        assert_eq!(envelope.report.as_ref(), Some(&TopRead::NoNodes));

        let platform = report::platform(PlatformCase::NoStack, report::fixed_now());
        assert!(
            platform.is_ok(),
            "the core fixture producer failed: {:?}",
            platform.as_ref().err()
        );
        let envelope = LiveRead::from_platform(platform, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        assert_eq!(envelope.reach, ClusterReach::NotBootstrapped);
        let report = envelope
            .report
            .as_ref()
            .expect("the envelope carries the report");
        assert!(
            report.stack.is_none(),
            "an absent stack is None, never an error"
        );

        let cancelled = LiveRead::from_top(Err(CoreError::Cancelled), FIXED_EPOCH_MS);
        assert!(
            matches!(cancelled, Err(CoreError::Cancelled)),
            "a cancel is the command's error, never a fixture reach: {cancelled:?}"
        );
    }

    /// The fence sample is a separate fixture-only `UiError`: the exact overview code and
    /// sentence, the core `UiError` shape with no help, causes or fields — not a reach,
    /// and no reach carries its code. Its copy carries no CLI command instructions; the
    /// sample models the future UI's rejection and nothing here enforces it.
    #[test]
    fn fence_is_a_separate_source_neutral_error_fixture() {
        let pack = build_pack();
        let fence = &pack.fence;
        assert_eq!(
            fence.code.as_deref(),
            Some("apprafter::desktop::outside_sandbox")
        );
        assert_eq!(
            fence.message,
            "This development build reads clusters only of a store inside APPRAFTER_SANDBOX."
        );
        assert_eq!(fence.help, None);
        assert!(fence.causes.is_empty());
        assert!(fence.fields.is_empty());

        // Separate from the reaches: no scene's wire carries the fence's code, and no
        // fence variant exists in the reach catalog at all (the oracle above compiles
        // without one).
        for (id, reach) in &pack.reaches {
            let wire = serde_json::to_value(reach)
                .expect("the reach serializes")
                .to_string();
            assert!(
                !wire.contains("outside_sandbox"),
                "{id}: a reach carries the fence's code: {wire}"
            );
        }

        // Source-neutral copy, this one fixture's own text only — never a production-wide
        // absence claim: no command formatting, no install or run instruction.
        let copy = fence.message.to_lowercase();
        assert!(!fence.message.contains('`'), "{fence:?}");
        for word in ["install", "command", "run"] {
            assert!(
                !copy.contains(word),
                "the fence copy says {word:?}: {fence:?}"
            );
        }
    }

    /// The pair is one truth twice: the TS literal embeds the very pretty body, the JSON
    /// artifact's newline sits outside the literal, both parse back to exactly the pack's
    /// own wire value, two independent builds agree byte for byte, and `satisfies`
    /// attaches to the value.
    #[test]
    fn paired_access_artifacts_are_identical_and_byte_stable() {
        let (json, ts) = paired_artifacts();
        assert!(
            json.ends_with('\n'),
            "the JSON artifact is newline-terminated"
        );
        let parsed: Value = serde_json::from_str(&json).expect("the JSON artifact parses");
        assert_eq!(
            parsed,
            serde_json::to_value(build_pack()).expect("the pack serializes")
        );

        let body = ts
            .strip_prefix(TS_IMPORT_LINE)
            .expect("the TS import line, double-quoted");
        let body = body
            .strip_prefix(TS_CONST_PREFIX)
            .expect("the TS const prefix");
        let body = body
            .strip_suffix(TS_CONST_SUFFIX)
            .expect("the TS const suffix");
        let json_body = json
            .strip_suffix('\n')
            .expect("the JSON artifact's one terminating newline");
        assert_eq!(
            body, json_body,
            "the TS literal embeds the very pretty body; the artifact newline is outside it"
        );
        let from_ts: Value = serde_json::from_str(body).expect("the embedded JSON parses");
        assert_eq!(from_ts, parsed);

        let (json_again, ts_again) = paired_artifacts();
        assert_eq!(json, json_again, "the JSON artifact is byte-stable");
        assert_eq!(ts, ts_again, "the TS artifact is byte-stable");
        assert!(
            ts.ends_with("} satisfies H1AccessFixtures;\n"),
            "`satisfies` must attach to the value; the literal's last line: {:?}",
            ts.lines().last().expect("the artifact ends with a newline")
        );
    }
}
