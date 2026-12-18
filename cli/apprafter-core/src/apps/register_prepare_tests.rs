// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1077's prepare tests: the collision GET and the confirmed-mode SourceCredential
//! coverage list over [`FakeKube`] — the exact resource, namespace, name and CALL ORDER;
//! no credential list on present mode, a non-https repo or a collision; the three coverage
//! verdicts distinct; a denied or unreachable read the read's own classified error, never
//! a made-up refusal; and a ready plan whose wire is exactly the WI-1072 review with the
//! payload bound and never serialised. No cluster, no subprocess, no clock.

use serde_json::{json, Value};

use super::register::prepare::{
    prepare_registration, NoRegistration, RegistrationPlanPayload, RegistrationPrepared,
};
use super::register::{registration_review, RegistrationProposal};
use super::CoverageGate;
use crate::cancel::CancellationToken;
use crate::error::CoreError;
use crate::kube::{
    kube_error_kind, FakeKube, FakeReply, Kube, KubeErrorKind, KubeGet, KubeList, KubeScope,
    KubeVersion,
};
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// A target that exists in a scratch store at resolution time — exactly how a desktop
/// tab binds its target ([`TargetRef::named`]). The ref is only the validated name; the
/// scratch store may pass. The name is deliberately distinct from every fixture string
/// below, so a wire that leaked the target could be caught by substring.
fn target_ref() -> TargetRef {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
    let t = cli_core::target::Target {
        name: "cluster-x".into(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::target::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, "cluster-x").unwrap()
}

/// The proposal every case starts from — already resolved and validated upstream
/// (WI-1072): one env deploy of `web` from an https GitHub repo.
fn proposal() -> RegistrationProposal {
    RegistrationProposal {
        logical_name: "web".to_string(),
        argo_app_name: "web-prod".to_string(),
        repo_url: "https://github.com/foo/bar".to_string(),
        target_revision: "main".to_string(),
        path: "/".to_string(),
        project: "apps".to_string(),
        destination_namespace: "web".to_string(),
        env: Some("prod".to_string()),
        origin: "desktop".to_string(),
    }
}

/// The EXACT collision GET the prepare must make: `get application.argoproj.io <name>
/// -n argocd -o json` — argv equality against the fake's record proves the resource,
/// the namespace and the name in one fact.
fn collision_get(name: &'static str) -> KubeGet<'static> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
}

fn collision_get_argv(name: &str) -> Vec<String> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
    .args()
}

/// The EXACT credential list the confirmed gate must make: every SourceCredential of
/// apprafter-system, no selector beyond the empty one (the CLI's own unfiltered fetch).
fn creds_list_argv() -> Vec<String> {
    KubeList {
        resource: "sourcecredential",
        selector: "",
        scope: KubeScope::Namespace(crate::platform::NAMESPACE),
    }
    .args()
}

/// One SourceCredential fixture: a declared repo prefix and, when given, a GitValid
/// condition of that status.
fn credential(prefix: &str, git_valid: Option<&str>) -> Value {
    let mut cred = json!({ "spec": { "git": { "repoPrefixes": [prefix] } } });
    if let Some(state) = git_valid {
        cred["status"]["conditions"] = json!([{ "type": "GitValid", "status": state }]);
    }
    cred
}

/// The GET's NotFound answer — kubectl's own stderr shape, read back as `Ok(None)` by
/// the same rule the real client uses.
fn not_found(name: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: format!(
            "Error from server (NotFound): applications.argoproj.io \"{name}\" not found"
        ),
    }
}

/// A forbidden read — kubectl's own stderr shape for a 403.
fn forbidden(resource: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: format!(
            "Error from server (Forbidden): {resource}.apprafter.io is forbidden: User \
             \"operator\" cannot list resource \"{resource}\""
        ),
    }
}

fn ready(outcome: RegistrationPrepared) -> crate::op::Plan<RegistrationPlanPayload> {
    match outcome {
        RegistrationPrepared::Ready { plan } => *plan,
        other => panic!("expected a ready plan, got {other:?}"),
    }
}

fn refused(outcome: RegistrationPrepared) -> NoRegistration {
    match outcome {
        RegistrationPrepared::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The happy path (confirmed, https): the collision GET first, THEN the credential
/// list — exact argv, exact order, nothing else — and a ready plan whose wire is the
/// WI-1072 review unchanged and whose payload binds target + proposal + gate.
#[test]
fn confirmed_https_validated_lists_credentials_after_the_collision_get_and_readies() {
    let target = target_ref();
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(&collision_get("web-prod"), not_found("web-prod"))
        .on(
            creds_list_argv(),
            FakeReply::Out(
                serde_json::to_string(
                    &json!({ "items": [credential("github.com/foo/", Some("True"))] }),
                )
                .unwrap(),
            ),
        );
    let outcome = prepare_registration(
        &kube,
        &target,
        proposal.clone(),
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    )
    .expect("the prepare read");
    kube.assert_all_answered();
    // The exact calls, in the exact order — and no third read of any kind.
    assert_eq!(
        kube.calls(),
        vec![collision_get_argv("web-prod"), creds_list_argv()],
        "call order"
    );
    let plan = ready(outcome);
    // The wire is WI-1072's bounded review, unchanged: one derivation, no drift.
    let review = registration_review(&proposal);
    assert_eq!(plan.class, review.class);
    assert_eq!(plan.title, review.title);
    assert_eq!(plan.changes, review.changes);
    // The payload binds the exact target, the original proposal and the gate.
    assert_eq!(
        plan.payload,
        RegistrationPlanPayload {
            target: target.clone(),
            proposal: proposal.clone(),
            gate: CoverageGate::Confirmed,
        }
    );
}

/// The ready plan's serialisation carries the review and NEVER the payload — no target,
/// no raw repo URL, nothing to read back: there is no `Deserialize` and no payload on
/// the wire.
#[test]
fn the_ready_wire_shows_the_review_and_never_the_payload_or_a_private_url() {
    let target = target_ref();
    let mut proposal = proposal();
    // Every shape a credential can hide behind in the repo URL.
    proposal.repo_url = "https://ci-bot:s3cr3t@github.com/foo/bar?token=t0k3n#frag".to_string();
    let kube = FakeKube::new().on_get(
        // A present object → the wrong case for this test; answer NotFound so the
        // present-mode prepare readies without any credential read.
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("web-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        not_found("web-prod"),
    );
    let outcome = prepare_registration(
        &kube,
        &target,
        proposal.clone(),
        CoverageGate::Present,
        &CancellationToken::new(),
    )
    .expect("the prepare read");
    // Present mode: the collision GET is the only read.
    assert_eq!(kube.calls(), vec![collision_get_argv("web-prod")]);
    let plan = ready(outcome);
    let wire = serde_json::to_value(&plan).unwrap();
    let text = serde_json::to_string(&wire).unwrap();
    assert!(wire.get("payload").is_none(), "payload on the wire: {wire}");
    assert!(!text.contains("s3cr3t"), "wire leaked a login: {text}");
    assert!(!text.contains("t0k3n"), "wire leaked a query: {text}");
    assert!(!text.contains("frag"), "wire leaked a fragment: {text}");
    assert!(
        !text.contains("cluster-x"),
        "wire leaked the target name: {text}"
    );
    // What the review DOES name: the display fact, exactly as `app list` shows it.
    assert!(text.contains("github.com/foo/bar"), "{text}");
}

/// Present mode NEVER reads credentials: only the collision GET runs, and the plan is
/// ready whatever the credentials would have said.
#[test]
fn present_mode_makes_no_credential_list_at_all() {
    let target = target_ref();
    let proposal = proposal();
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("web-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        not_found("web-prod"),
    );
    let outcome = prepare_registration(
        &kube,
        &target,
        proposal.clone(),
        CoverageGate::Present,
        &CancellationToken::new(),
    )
    .expect("the prepare read");
    kube.assert_all_answered();
    assert_eq!(kube.calls(), vec![collision_get_argv("web-prod")]);
    let plan = ready(outcome);
    assert_eq!(plan.payload.gate, CoverageGate::Present);
    // The wire is still exactly the WI-1072 review.
    assert_eq!(plan.changes, registration_review(&proposal).changes);
}

/// A non-https repo is never gated — confirmed mode follows the CLI and skips the
/// credential read for anything but `https://` (SSH is a credential shape not probed).
#[test]
fn confirmed_non_https_makes_no_credential_list() {
    let target = target_ref();
    let mut proposal = proposal();
    proposal.repo_url = "ssh://git@github.com/foo/bar".to_string();
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("web-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        not_found("web-prod"),
    );
    let outcome = prepare_registration(
        &kube,
        &target,
        proposal.clone(),
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    )
    .expect("the prepare read");
    kube.assert_all_answered();
    assert_eq!(kube.calls(), vec![collision_get_argv("web-prod")]);
    ready(outcome);
}

/// A collision short-circuits: ANY Application by the derived name in Argo CD's
/// namespace — whatever its AppProject or management labels — refuses before any
/// credential read, and the answer is the typed `NameTaken`, never a ready plan.
#[test]
fn a_collision_refuses_and_makes_no_credential_list() {
    let target = target_ref();
    let proposal = proposal();
    let existing = json!({
        "metadata": { "name": "web-prod", "labels": { "apprafter.io/managed-by": "other" } },
        "spec": { "project": "elsewhere" },
    });
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("web-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        FakeReply::Out(serde_json::to_string(&existing).unwrap()),
    );
    let outcome = prepare_registration(
        &kube,
        &target,
        proposal,
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    )
    .expect("the prepare read");
    kube.assert_all_answered();
    // No list followed the collision: the GET is the only read.
    assert_eq!(kube.calls(), vec![collision_get_argv("web-prod")]);
    match refused(outcome) {
        NoRegistration::NameTaken { name } => assert_eq!(name, "web-prod"),
        other => panic!("expected NameTaken, got {other:?}"),
    }
}

/// The identity is validated BEFORE the cluster is asked, per the CLI's own rules: a
/// logical name or an env that is not a DNS-1123 label refuses with NO read at all.
#[test]
fn an_objectionable_name_issues_no_read_at_all() {
    let target = target_ref();
    let kube = FakeKube::new();
    // (logical, env, the name the refusal must name, what)
    let cases: [(&str, Option<&str>, &str, &str); 6] = [
        ("Bad_Name", Some("prod"), "Bad_Name", "logical name"),
        ("", Some("prod"), "", "empty logical name"),
        ("-web", Some("prod"), "-web", "leading-hyphen logical name"),
        ("web", Some("Bad_Env"), "Bad_Env", "env name"),
        ("web", Some("dev_env"), "dev_env", "underscore env name"),
        ("web", Some(""), "", "empty env name"),
    ];
    for (logical, env, want, what) in cases {
        let mut proposal = proposal();
        proposal.logical_name = logical.to_string();
        proposal.env = env.map(str::to_string);
        let outcome = prepare_registration(
            &kube,
            &target,
            proposal,
            CoverageGate::Confirmed,
            &CancellationToken::new(),
        )
        .expect("a refusal is never an error");
        match refused(outcome) {
            NoRegistration::InvalidName { name } => assert_eq!(name, want, "{what}"),
            other => panic!("{what}: expected InvalidName, got {other:?}"),
        }
    }
    assert!(
        kube.calls().is_empty(),
        "a read was issued: {:?}",
        kube.calls()
    );
    kube.assert_all_answered();
}

/// The exact-derivation rule: `argo_app_name` must be EXACTLY
/// `argo_application_name(logical, env)` — the name the manifest render and the review
/// stamp. A proposal whose pieces disagree refuses with NO read at all.
#[test]
fn a_mismatched_identity_issues_no_read_at_all() {
    let target = target_ref();
    let kube = FakeKube::new();
    // A valid-looking name that is not the derivation of its own pieces.
    let mut p = proposal();
    p.argo_app_name = "wrong-name".to_string();
    let outcome = prepare_registration(
        &kube,
        &target,
        p,
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    )
    .expect("a refusal is never an error");
    match refused(outcome) {
        NoRegistration::IdentityMismatch { name, derived } => {
            assert_eq!(name, "wrong-name");
            assert_eq!(derived, "web-prod");
        }
        other => panic!("expected IdentityMismatch, got {other:?}"),
    }
    // The same for a base-only proposal that carries an env name anyway.
    let mut p = proposal();
    p.env = None;
    p.argo_app_name = "web-prod".to_string();
    let outcome = prepare_registration(
        &kube,
        &target,
        p,
        CoverageGate::Present,
        &CancellationToken::new(),
    )
    .expect("a refusal is never an error");
    match refused(outcome) {
        NoRegistration::IdentityMismatch { name, derived } => {
            assert_eq!(name, "web-prod");
            assert_eq!(derived, "web");
        }
        other => panic!("expected IdentityMismatch, got {other:?}"),
    }
    assert!(
        kube.calls().is_empty(),
        "a read was issued: {:?}",
        kube.calls()
    );
    kube.assert_all_answered();
}

/// A cancel that lands during the FINAL read — even one that then SUCCEEDS — yields no
/// ready plan: the cancel is checked once more before `Ready` is built (B84).
#[test]
fn a_cancel_landing_in_the_final_read_yields_no_ready_plan() {
    /// A cluster whose credential list answers fine but trips the caller's cancel on
    /// the way out — the exact gap an in-seam check alone cannot close.
    struct CancelsMidList {
        cancel: CancellationToken,
    }
    impl Kube for CancelsMidList {
        fn server_version(
            &self,
            _cancel: &CancellationToken,
        ) -> crate::error::CoreResult<KubeVersion> {
            Err(crate::error::CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: "unused".into(),
            })
        }
        fn get(
            &self,
            _q: &KubeGet<'_>,
            _cancel: &CancellationToken,
        ) -> crate::error::CoreResult<Option<Value>> {
            // The collision check passes: no object by this name.
            Ok(None)
        }
        fn list(
            &self,
            _q: &KubeList<'_>,
            _cancel: &CancellationToken,
        ) -> crate::error::CoreResult<Vec<Value>> {
            // The cancel lands while the read is in flight — but the read itself
            // SUCCEEDS, with a credential that validates the repo outright.
            self.cancel.cancel();
            Ok(vec![credential("github.com/foo/", Some("True"))])
        }
        fn raw(
            &self,
            _path: &str,
            _cancel: &CancellationToken,
        ) -> crate::error::CoreResult<Result<Value, String>> {
            Ok(Err("unused".into()))
        }
    }

    let cancel = CancellationToken::new();
    let kube = CancelsMidList {
        cancel: cancel.clone(),
    };
    let got = prepare_registration(
        &kube,
        &target_ref(),
        proposal(),
        CoverageGate::Confirmed,
        &cancel,
    );
    assert!(
        matches!(got, Err(CoreError::Cancelled)),
        "a ready plan survived a cancel that landed in the final read: {got:?}"
    );
}

/// The three coverage verdicts are DISTINCT outcomes: validated readies; covered-but-
/// unverified and uncovered are two different typed refusals — never collapsed.
#[test]
fn covered_unverified_and_uncovered_are_three_distinct_verdicts() {
    enum Want {
        Ready,
        Refused(NoRegistration),
    }
    let target = target_ref();
    let cases = [
        (Some("True"), Want::Ready, "validated admits"),
        (
            Some("Unknown"),
            Want::Refused(NoRegistration::CoverageUnverified {
                repo: "github.com/foo/bar".to_string(),
            }),
            "covered but not GitValid=True",
        ),
        (
            None,
            Want::Refused(NoRegistration::CoverageUncovered {
                repo: "github.com/foo/bar".to_string(),
            }),
            "no prefix covers",
        ),
    ];
    for (git_valid, want, what) in cases {
        // Validated and unverified keep the covering prefix; uncovered answers from a
        // credential declared elsewhere entirely.
        let cred = match git_valid {
            Some(state) => credential("github.com/foo/", Some(state)),
            None => credential("gitlab.com/other/", None),
        };
        let kube = FakeKube::new()
            .on_get(&collision_get("web-prod"), not_found("web-prod"))
            .on(
                creds_list_argv(),
                FakeReply::Out(serde_json::to_string(&json!({ "items": [cred] })).unwrap()),
            );
        let outcome = prepare_registration(
            &kube,
            &target,
            proposal(),
            CoverageGate::Confirmed,
            &CancellationToken::new(),
        )
        .expect("a refusal is never an error");
        match (&want, &outcome) {
            (Want::Ready, RegistrationPrepared::Ready { .. }) => {}
            (Want::Ready, got) => panic!("{what}: expected a ready plan, got {got:?}"),
            (Want::Refused(want), RegistrationPrepared::Refused { why }) => {
                assert_eq!(why, want, "{what}")
            }
            (Want::Refused(_), got) => panic!("{what}: expected a refusal, got {got:?}"),
        }
    }
}

/// A denied credential list in confirmed mode is the read's own classified error —
/// distinct from a collision, from a coverage refusal, and never a made-up arm.
#[test]
fn a_denied_credential_list_is_the_classified_error_not_a_refusal() {
    let target = target_ref();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on(creds_list_argv(), forbidden("sourcecredential"));
    let got = prepare_registration(
        &kube,
        &target,
        proposal(),
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    );
    match got {
        Err(e) => assert_eq!(kube_error_kind(&e), Some(KubeErrorKind::Forbidden), "{e:?}"),
        other => panic!("expected the read's error, got {other:?}"),
    }
}

/// An unreachable cluster behind the credential list is `unreachable` — the second
/// distinct denied-shape, again the read's own error.
#[test]
fn an_unreachable_credential_list_is_unreachable_not_a_refusal() {
    let target = target_ref();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on(creds_list_argv(), FakeReply::Silent);
    let got = prepare_registration(
        &kube,
        &target,
        proposal(),
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    );
    match got {
        Err(e) => assert_eq!(
            kube_error_kind(&e),
            Some(KubeErrorKind::Unreachable),
            "{e:?}"
        ),
        other => panic!("expected the read's error, got {other:?}"),
    }
}

/// A denied collision GET is the read's own error too — distinct from `NameTaken`,
/// and no credential read follows it.
#[test]
fn a_denied_collision_get_is_the_classified_error_and_lists_nothing() {
    let target = target_ref();
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("web-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        forbidden("application.argoproj.io"),
    );
    let got = prepare_registration(
        &kube,
        &target,
        proposal(),
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    );
    match got {
        Err(e) => assert_eq!(kube_error_kind(&e), Some(KubeErrorKind::Forbidden)),
        other => panic!("expected the read's error, got {other:?}"),
    }
    // The refusal of the FIRST read ends the prepare: no credential list ran.
    assert_eq!(kube.calls(), vec![collision_get_argv("web-prod")]);
}

/// A cancel that landed before the prepare is the typed `Err`, and no read is issued.
#[test]
fn a_cancel_before_the_prepare_issues_no_read() {
    let target = target_ref();
    let kube = FakeKube::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let got = prepare_registration(&kube, &target, proposal(), CoverageGate::Confirmed, &cancel);
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
    assert!(kube.calls().is_empty(), "a cancelled prepare read anyway");
    kube.assert_all_answered();
}

/// The refusal wire is typed and carries nothing raw: the coverage refusal names the
/// repo only through the display fact, and no raw SourceCredential object (its material
/// reference, its conditions) ever rides along.
#[test]
fn the_refusal_wire_names_no_raw_credential_fact() {
    let target = target_ref();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on(
            creds_list_argv(),
            FakeReply::Out(
                serde_json::to_string(&json!({
                    "items": [{
                        "spec": { "git": { "repoPrefixes": ["github.com/foo/"] } },
                        "status": { "conditions": [{ "type": "GitValid", "status": "Unknown" }] },
                        "material": { "sealedSecretRef": { "name": "srccred-x-material" } }
                    }]
                }))
                .unwrap(),
            ),
        );
    let outcome = prepare_registration(
        &kube,
        &target,
        proposal(),
        CoverageGate::Confirmed,
        &CancellationToken::new(),
    )
    .expect("a refusal is never an error");
    let wire = serde_json::to_value(&outcome).unwrap();
    let text = serde_json::to_string(&wire).unwrap();
    // The typed why, on the wire.
    assert_eq!(wire["prepare"], "refused");
    assert_eq!(wire["why"]["why"], "coverage_unverified", "{wire}");
    // No raw credential shape on the wire: no CR field, no condition, no material.
    assert!(
        !text.contains("sealedSecretRef"),
        "wire carried a raw credential field: {text}"
    );
    assert!(
        !text.contains("GitValid"),
        "wire carried a condition: {text}"
    );
    assert!(!text.contains("srccred"), "wire carried a material: {text}");
    // What it DOES name: the display fact, exactly as `app list` shows it.
    assert_eq!(wire["why"]["repo"], "github.com/foo/bar");
}
