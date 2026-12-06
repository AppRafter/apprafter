// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1163's hints read over [`FakeKube`]: the four honest arms of each half, the two
//! halves' independence, the cancellation that stays a cancellation, and the wire
//! facts (names only, sorted and deduplicated; an empty list is the cluster's own
//! answer). No live cluster, no kubectl — every answer is a table entry.
use super::add_hints::{read_with, AddHints, DefaultEnvironmentHint, NamespaceHint, NAMESPACES};
use crate::cancel::CancellationToken;
use crate::kube::{FakeKube, FakeReply, KubeErrorKind, KubeList, KubeScope};
use crate::platform;

/// The stack GET's argv — the platform projection's own constant (B11).
fn stack_argv() -> Vec<String> {
    platform::STACK.args()
}

/// The namespace list's argv — the hints read's own unfiltered collection shape.
fn namespaces_argv() -> Vec<String> {
    NAMESPACES.args()
}

/// A PlatformStack whose `spec.defaultEnvironment` is `env` (None leaves it unset).
fn stack_json(default_environment: Option<&str>) -> String {
    let field = default_environment.map(|e| format!(r#""defaultEnvironment": "{e}""#));
    let spec = match field {
        Some(f) => format!(r#""spec": {{ {f} }}"#),
        None => r#""spec": {}"#.to_string(),
    };
    format!(r#"{{ {spec} }}"#)
}

/// A namespace collection listing `names` (in the given order, duplicates included —
/// the sort and dedup are the read's own work).
fn namespaces_json(names: &[&str]) -> String {
    let items = names
        .iter()
        .map(|n| format!(r#"{{ "metadata": {{ "name": "{n}" }} }}"#))
        .collect::<Vec<_>>()
        .join(", ");
    format!(r#"{{ "items": [{items}] }}"#)
}

#[test]
fn both_answers_carry_their_facts_whole() {
    let kube = FakeKube::new()
        .on_get(
            &platform::STACK,
            FakeReply::Out(stack_json(Some("dev"))),
        )
        .on_list(
            &NAMESPACES,
            FakeReply::Out(namespaces_json(&["default", "apprafter", "web", "default"])),
        );
    let hints = read_with(&kube, &CancellationToken::new()).expect("the read answers");
    assert_eq!(
        hints,
        AddHints {
            default_environment: DefaultEnvironmentHint::Declared { env: "dev".into() },
            namespaces: NamespaceHint::Listed { names: vec![
                "apprafter".into(),
                "default".into(),
                "web".into(),
            ] },
        },
        "names sort and deduplicate; the declared default rides whole"
    );
    kube.assert_all_answered();
}

#[test]
fn an_unset_field_and_an_absent_stack_are_observed_unsets() {
    // The stack answered and the field is unset: an observed unset.
    let kube = FakeKube::new()
        .on_get(&platform::STACK, FakeReply::Out(stack_json(None)))
        .on_list(
            &NAMESPACES,
            FakeReply::Out(namespaces_json(&["default"])),
        );
    let hints = read_with(&kube, &CancellationToken::new()).expect("the read answers");
    assert_eq!(hints.default_environment, DefaultEnvironmentHint::Unset);
    kube.assert_all_answered();

    // The stack object itself is absent — the cluster's own not-found, an observed
    // absence (bootstrap has not put a PlatformStack there): still an unset, never a
    // guessed declaration and never an unknown.
    let kube = FakeKube::new()
        .on_get(
            &platform::STACK,
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): platformstacks.apprafter.io \"default\" not found".into(),
            },
        )
        .on_list(&NAMESPACES, FakeReply::Out(r#"{ "items": [] }"#.into()));
    let hints = read_with(&kube, &CancellationToken::new()).expect("the read answers");
    assert_eq!(hints.default_environment, DefaultEnvironmentHint::Unset);
    assert_eq!(
        hints.namespaces,
        NamespaceHint::Listed { names: Vec::new() },
        "an answered EMPTY list is the cluster's own empty answer, not an unknown"
    );
    kube.assert_all_answered();
}

#[test]
fn the_two_halves_are_independent_denials() {
    // The namespace list is refused; the platform read still answers.
    let kube = FakeKube::new()
        .on_get(&platform::STACK, FakeReply::Out(stack_json(Some("dev"))))
        .on_list(
            &NAMESPACES,
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): namespaces is forbidden: User \"sa\" cannot list resource \"namespaces\"".into(),
            },
        );
    let hints = read_with(&kube, &CancellationToken::new()).expect("the read answers");
    assert_eq!(
        hints.default_environment,
        DefaultEnvironmentHint::Declared { env: "dev".into() }
    );
    assert_eq!(
        hints.namespaces,
        NamespaceHint::Denied {
            kind: KubeErrorKind::Forbidden
        }
    );
    kube.assert_all_answered();

    // The platform read is refused by the credential itself (a 401, its own kind);
    // the namespace list still answers.
    let kube = FakeKube::new()
        .on_get(
            &platform::STACK,
            FakeReply::Fail {
                exit: 1,
                stderr: "error: You must be logged in to the server (Unauthorized)".into(),
            },
        )
        .on_list(
            &NAMESPACES,
            FakeReply::Out(namespaces_json(&["default"])),
        );
    let hints = read_with(&kube, &CancellationToken::new()).expect("the read answers");
    assert_eq!(
        hints.default_environment,
        DefaultEnvironmentHint::Denied {
            kind: KubeErrorKind::Unauthorized
        },
        "the classified kind is preserved — a 401 is not dressed as a 403"
    );
    assert_eq!(
        hints.namespaces,
        NamespaceHint::Listed { names: vec!["default".into()] }
    );
    kube.assert_all_answered();
}

#[test]
fn an_unrunnable_read_is_unknown_and_never_a_claimed_unset_or_empty() {
    // The deadline passes on both reads: no fact either way — the default is NOT
    // reported unset, and the namespaces are NOT reported empty.
    let kube = FakeKube::new()
        .on_get(&platform::STACK, FakeReply::Silent)
        .on_list(&NAMESPACES, FakeReply::Silent);
    let hints = read_with(&kube, &CancellationToken::new()).expect("the read answers");
    assert_eq!(hints.default_environment, DefaultEnvironmentHint::Unknown);
    assert_eq!(hints.namespaces, NamespaceHint::Unknown);
    kube.assert_all_answered();
}

#[test]
fn a_cancel_is_the_reads_error_and_never_an_unknown_hint() {
    // Tripped before the read: Err(Cancelled), and neither half folds into unknown.
    let kube = FakeKube::new()
        .on_get(&platform::STACK, FakeReply::Out(stack_json(Some("dev"))))
        .on_list(&NAMESPACES, FakeReply::Out(namespaces_json(&["default"])));
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = read_with(&kube, &cancel).expect_err("a tripped token is the read's error");
    assert!(matches!(err, crate::error::CoreError::Cancelled));
}

#[test]
fn the_answer_serializes_whole_on_the_wire() {
    // The wire fact, not just the Rust value: an internally-tagged enum whose
    // answered arms carry payloads must serialize (a newtype over a plain string
    // or list would refuse) and read back as the discriminated union TS renders.
    let hints = AddHints {
        default_environment: DefaultEnvironmentHint::Declared {
            env: "dev".into(),
        },
        namespaces: NamespaceHint::Listed {
            names: vec!["default".into()],
        },
    };
    let json = serde_json::to_value(&hints).expect("the answer serializes");
    assert_eq!(
        json,
        serde_json::json!({
            "defaultEnvironment": { "defaultEnvironment": "declared", "env": "dev" },
            "namespaces": { "namespaces": "listed", "names": ["default"] },
        })
    );
    let denied = AddHints {
        default_environment: DefaultEnvironmentHint::Unknown,
        namespaces: NamespaceHint::Denied {
            kind: KubeErrorKind::Forbidden,
        },
    };
    let json = serde_json::to_value(&denied).expect("the answer serializes");
    assert_eq!(
        json,
        serde_json::json!({
            "defaultEnvironment": { "defaultEnvironment": "unknown" },
            "namespaces": { "namespaces": "denied", "kind": "forbidden" },
        })
    );
}

#[test]
fn the_scopes_the_reads_ask_are_the_targets_own() {
    // The list is cluster-scoped (no -n, no -A) — the core's unfiltered collection
    // shape — and the stack get is the platform projection's own constant, never a
    // re-derived argv.
    assert_eq!(
        NAMESPACES.args(),
        vec!["get", "namespaces", "-l", "", "-o", "json"]
    );
    assert_eq!(
        NAMESPACES.args(),
        KubeList {
            resource: "namespaces",
            selector: "",
            scope: KubeScope::Default,
        }
        .args()
    );
    assert_eq!(
        stack_argv(),
        vec![
            "get",
            "platformstack",
            "default",
            "-n",
            "apprafter-system",
            "-o",
            "json"
        ]
    );
}
