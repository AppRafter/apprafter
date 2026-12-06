// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1078's execute tests: the confirmed plan over [`FakeKube`] — the same collision
//! GET and (confirmed, https) coverage list as the prepare, in that order, then EXACTLY
//! ONE create whose manifest is byte-for-byte the rendered Application of the payload's
//! proposal; a late registration refused before any write; the apiserver's
//! `(AlreadyExists)` reported and never retried; a denied write the classified error;
//! an ambiguous write `Unknown` and never retried; a plan from another target refused
//! without a read; a cancel before the door writing nothing; and the present-mode
//! coverage notice that is best-effort — its failure never turning a successful write
//! into a failure, and its one anonymous advert probe (WI-1083) fired only when the
//! notice is eligible AND the repo form is safely anonymous (a credential-bearing or
//! ambiguous URL skips the request entirely): a 200 suppresses the notice, every other
//! answer — and every ineligible or unsafe arm — keeps it (or notices nothing). No
//! cluster, no subprocess, no clock, no credential, no raw URL.

use serde_json::{json, Value};
use std::cell::RefCell;

use super::register::execute::{
    execute_registration, present_notice, RegistrationApplied, RegistrationNotice,
};
use super::register::prepare::{NoRegistration, RegistrationPlanPayload};
use super::register::probe;
use super::register::{registration_review, render_application_manifest, RegistrationProposal};
use super::CoverageGate;
use crate::cancel::CancellationToken;
use crate::error::CoreError;
use crate::kube::{
    kube_error_kind, FakeKube, FakeReply, KubeErrorKind, KubeGet, KubeList, KubeScope,
};
use crate::op::Plan;
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// A target that exists in a scratch store at resolution time — exactly how a desktop
/// tab binds its target ([`TargetRef::named`]). The name is deliberately distinct from
/// every fixture string below, so a wire that leaked the target could be caught by
/// substring.
fn target_ref(name: &str) -> TargetRef {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
    let t = cli_core::target::Target {
        name: name.into(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::target::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, name).unwrap()
}

/// The proposal every case starts from — already resolved, validated and prepared
/// upstream (WI-1072/1077): one env deploy of `web` from an https GitHub repo.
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

/// The confirmed plan: prepare's Ready shape, hand-bound exactly as its ready arm does
/// — the WI-1072 review with the payload (target, proposal, gate) on the serde-skipped
/// slot.
fn confirmed_plan(
    target: &TargetRef,
    proposal: &RegistrationProposal,
    gate: CoverageGate,
) -> Plan<RegistrationPlanPayload> {
    let review = registration_review(proposal);
    Plan {
        class: review.class,
        title: review.title,
        changes: review.changes,
        payload: RegistrationPlanPayload {
            target: target.clone(),
            proposal: proposal.clone(),
            gate,
        },
    }
}

/// The synthetic call-order key the fake records for the create (the real argv's
/// tempfile path is dynamic).
fn create_call() -> Vec<String> {
    vec![
        "create".to_string(),
        "--save-config".to_string(),
        "-f".to_string(),
        "-".to_string(),
    ]
}

fn collision_get_argv(name: &str) -> Vec<String> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
    .args()
}

fn creds_list() -> KubeList<'static> {
    KubeList {
        resource: "sourcecredential",
        selector: "",
        scope: KubeScope::Namespace(crate::platform::NAMESPACE),
    }
}

fn creds_list_argv() -> Vec<String> {
    creds_list().args()
}

/// The anonymous probe fixture (WI-1083): records every advert URL the notice asked
/// for and answers the one canned status. No network, no transport — the probe's own
/// wire (the exact endpoint, the anonymous headers, the bound) is proven by the
/// loopback fixtures in [`probe`]'s own tests.
struct ProbeSpy {
    urls: RefCell<Vec<String>>,
    status: Option<u16>,
}

impl ProbeSpy {
    /// A probe that answers `status` for every URL it is asked about — an HTTP status,
    /// or `None` for a transport failure (the CLI's own probe's shape).
    fn answering(status: Option<u16>) -> Self {
        Self {
            urls: RefCell::new(Vec::new()),
            status,
        }
    }

    fn call(&self, url: &str) -> Option<u16> {
        self.urls.borrow_mut().push(url.to_string());
        self.status
    }

    /// Every advert URL the notice asked for, in order.
    fn asked(&self) -> Vec<String> {
        self.urls.borrow().clone()
    }
}

/// The probe every NO-advert case runs with: the notice gate opening where it must not
/// fails the case then and there, naming the URL that was about to be asked — the "no
/// anonymous request" half of WI-1083, structural rather than asserted.
fn refused_probe() -> impl Fn(&str) -> Option<u16> {
    |url| panic!("an anonymous advert request was made where none is allowed: {url}")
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

/// kubectl's own stdout for a successful create of `name`.
fn created_stdout(name: &str) -> FakeReply {
    FakeReply::Out(format!("application.argoproj.io/{name} created"))
}

/// The create's 409 — the apiserver's definitive AlreadyExists, the exact stderr shape
/// `kubectl create` prints (Kubernetes 1.36) and the CLI's `is_already_exists` detects.
fn already_exists(name: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: format!(
            "Error from server (AlreadyExists): error when creating \"apprafter-app-.json\": \
             applications.argoproj.io \"{name}\" already exists"
        ),
    }
}

/// A forbidden write — the apiserver refusing the CREATE (not a read): the shape the
/// executor must pass through as the classified error it is, with a synthetic
/// secret-looking token in the server's sentence that must never leak into any detail.
fn forbidden_create() -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: "Error from server (Forbidden): applications.argoproj.io is forbidden: \
                 User \"operator\" cannot create resource \"applications\" \
                 (audit ref hush-hush-token-9f3a)"
            .to_string(),
    }
}

/// Run the execute with `kube` and the confirmed plan; the fake must be fully answered
/// afterwards — a case that passed on the fake's own error pins nothing. The probe is
/// [`refused_probe`]: any anonymous advert request fails the case (the cases where the
/// notice IS eligible use [`run_probed`]).
#[track_caller]
fn run(
    kube: &FakeKube,
    target: &TargetRef,
    proposal: &RegistrationProposal,
    gate: CoverageGate,
) -> RegistrationApplied {
    let cancel = CancellationToken::new();
    let plan = confirmed_plan(target, proposal, gate);
    let out = execute_registration(kube, target, plan, &cancel, &refused_probe())
        .expect("the execute errored");
    kube.assert_all_answered();
    out
}

/// The same run with a recording probe — the cases where the notice IS eligible and
/// the one anonymous request is expected.
#[track_caller]
fn run_probed(
    kube: &FakeKube,
    target: &TargetRef,
    proposal: &RegistrationProposal,
    gate: CoverageGate,
    spy: &ProbeSpy,
) -> RegistrationApplied {
    let cancel = CancellationToken::new();
    let plan = confirmed_plan(target, proposal, gate);
    let out = execute_registration(kube, target, plan, &cancel, &|url: &str| spy.call(url))
        .expect("the execute errored");
    kube.assert_all_answered();
    out
}

/// THE happy path, and the whole of AC1 in one run: the rechecks are the prepare's own
/// reads in the prepare's order (collision GET, then the confirmed coverage list), and
/// the fixture create receives EXACTLY ONE manifest — byte-for-byte the rendered
/// Application of the payload's proposal, by the derived name, in Argo CD's namespace.
/// The outcome is `Created`, with no notice (confirmed mode enforced coverage; the
/// CLI's present-only warn cannot fire).
#[test]
fn the_confirmed_plan_rechecks_then_creates_exactly_one_matching_application() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_list(
            &KubeList {
                resource: "sourcecredential",
                selector: "",
                scope: KubeScope::Namespace(crate::platform::NAMESPACE),
            },
            FakeReply::Out(
                json!({ "items": [credential("https://github.com/foo/", Some("True"))] })
                    .to_string(),
            ),
        )
        .on_create(created_stdout("web-prod"));
    let out = run(&kube, &target, &proposal, CoverageGate::Confirmed);
    // The reads, in the prepare's order, and the create between the rechecks and
    // whatever follows (confirmed mode reads nothing after the write).
    assert_eq!(
        kube.calls(),
        [
            collision_get_argv("web-prod"),
            creds_list_argv(),
            create_call(),
        ],
        "{:?}",
        kube.calls()
    );
    // Exactly one create, and its manifest is the payload proposal's own render —
    // never a lookalike, never another manifest.
    let creates = kube.creates();
    assert_eq!(creates.len(), 1, "{creates:?}");
    assert_eq!(creates[0], render_application_manifest(&proposal));
    assert_eq!(creates[0]["metadata"]["name"], json!("web-prod"));
    assert_eq!(creates[0]["metadata"]["namespace"], json!(ARGOCD_NAMESPACE));
    // The truthful outcome: created, noticeless.
    assert_eq!(
        out,
        RegistrationApplied::Created {
            name: "web-prod".to_string(),
            notice: None,
        }
    );
}

/// Present mode on ordinary state creates too — and the CLI's post-registration
/// coverage notice fires as the typed fact when no credential's prefix covers a PRIVATE
/// repo (the anonymous advert answered 401): the display fact only, never the raw URL,
/// and exactly one anonymous request, the CLI's exact advert endpoint.
#[test]
fn present_mode_creates_and_reports_the_coverage_notice_as_a_display_fact() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_list(
            &creds_list(),
            FakeReply::Out(json!({ "items": [] }).to_string()),
        )
        .on_create(created_stdout("web-prod"));
    let spy = ProbeSpy::answering(Some(401));
    let out = run_probed(&kube, &target, &proposal, CoverageGate::Present, &spy);
    // The full order: the collision GET is the only PRE-create read (present mode never
    // re-reads credentials before the write — the gate is not confirmed), then the one
    // create, and only THEN the notice's credential list and its anonymous probe.
    assert_eq!(
        kube.calls(),
        [
            collision_get_argv("web-prod"),
            create_call(),
            creds_list_argv(),
        ]
    );
    // The private repo was asked exactly once, at the exact endpoint the CLI asks.
    assert_eq!(
        spy.asked(),
        [probe::anonymous_advert_url("https://github.com/foo/bar").expect("a canonical form")]
    );
    assert_eq!(
        out,
        RegistrationApplied::Created {
            name: "web-prod".to_string(),
            notice: Some(RegistrationNotice::NoMatchingCreds {
                repo: super::display_repo_url("https://github.com/foo/bar"),
                setup: Some(github_foo_setup()),
            }),
        }
    );
    if let RegistrationApplied::Created {
        name: _,
        notice: Some(RegistrationNotice::NoMatchingCreds { repo, setup }),
    } = &out
    {
        assert_eq!(repo, "github.com/foo/bar");
        assert!(!repo.contains("://"));
        // WI-1165: the concrete remedy rides the notice — the provider-specific
        // setup derived from the same remote, org level only: the repo path past
        // the org appears nowhere in it.
        let setup = setup.as_ref().expect("a github remote yields the setup");
        assert_eq!(setup, &github_foo_setup());
        assert!(!format!("{setup:?}").contains("/foo/bar"));
    } else {
        panic!("expected the notice, got {out:?}");
    }
}

/// The exact provider-specific setup the notice carries for the tests' `github.com/foo`
/// remote (WI-1165): the org-level prefix, the kebab name, the provider's pre-filled
/// PAT page and the read scopes the token needs — the same derivation the CLI's
/// suggestion has always produced, now shared.
fn github_foo_setup() -> super::register::remedy::RegistrationCoverageSetup {
    super::register::remedy::coverage_setup("https://github.com/foo/bar")
        .expect("a github remote yields the setup")
}

/// A 200 from the anonymous advert — an anonymously public repo, cloneable by a
/// credential-less Argo CD repo-server — suppresses the coverage notice entirely: the
/// write stands, nothing else is asked, and the one probe was the CLI's exact advert
/// endpoint.
#[test]
fn an_anonymous_200_advert_suppresses_the_coverage_notice() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_list(
            &creds_list(),
            FakeReply::Out(json!({ "items": [] }).to_string()),
        )
        .on_create(created_stdout("web-prod"));
    let spy = ProbeSpy::answering(Some(200));
    let out = run_probed(&kube, &target, &proposal, CoverageGate::Present, &spy);
    assert_eq!(
        out,
        RegistrationApplied::Created {
            name: "web-prod".to_string(),
            notice: None,
        },
        "a public repo's notice did not suppress"
    );
    assert_eq!(kube.creates().len(), 1);
    // Bounded: exactly ONE anonymous request, at the exact advert endpoint — never a
    // retry, never a second URL.
    assert_eq!(
        spy.asked(),
        [probe::anonymous_advert_url("https://github.com/foo/bar").expect("a canonical form")]
    );
}

/// A probe that cannot answer — transport failure, `None` — is NOT proof of privacy:
/// the possible missing coverage is still named and the write still stands, exactly as
/// the CLI's conservative verdict keeps its notice. The failed probe is never retried,
/// and the raw URL never rides the outcome.
#[test]
fn an_unavailable_advert_keeps_the_notice_on_a_created_write() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_list(
            &creds_list(),
            FakeReply::Out(json!({ "items": [] }).to_string()),
        )
        .on_create(created_stdout("web-prod"));
    let spy = ProbeSpy::answering(None);
    let out = run_probed(&kube, &target, &proposal, CoverageGate::Present, &spy);
    assert_eq!(
        out,
        RegistrationApplied::Created {
            name: "web-prod".to_string(),
            notice: Some(RegistrationNotice::NoMatchingCreds {
                repo: "github.com/foo/bar".to_string(),
                // The unavailable probe is not proof of privacy — and it changes
                // nothing about the remedy: the setup rides as it would for a
                // private repo (WI-1165).
                setup: Some(github_foo_setup()),
            }),
        },
        "an unavailable repo was called private or dropped the notice"
    );
    assert_eq!(spy.asked().len(), 1, "a failed probe was retried");
    // Nothing raw leaked: the display fact names the repo without its scheme, and
    // the setup stops at the org level — the repo path past the org appears in
    // neither the setup's fields nor any URL-shaped value (the whole outcome's
    // exact shape is pinned by the assert above).
    let setup_debug = format!("{:?}", github_foo_setup());
    assert!(
        !setup_debug.contains("/bar"),
        "the setup carried the repo path: {setup_debug}"
    );
    assert!(
        !setup_debug.contains("hush-token") && !setup_debug.contains('@'),
        "a credential leaked into the setup: {setup_debug}"
    );
}

/// A credential-bearing repo form SKIPS the anonymous probe entirely (WI-1083 review):
/// no request is made — [`refused_probe`] fails the case if the seam is even reached —
/// nothing is rewritten into another repo, and the possible missing coverage is still
/// named on a `Created` write. The outcome carries the display fact only: no userinfo,
/// no scheme, no token-shaped substring anywhere in it.
#[test]
fn a_credential_bearing_repo_skips_the_probe_and_keeps_the_notice() {
    let target = target_ref("cluster-x");
    let mut proposal = proposal();
    proposal.repo_url = "https://operator:hush-token@github.com/foo/bar".to_string();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_list(
            &creds_list(),
            FakeReply::Out(json!({ "items": [] }).to_string()),
        )
        .on_create(created_stdout("web-prod"));
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::Created {
            name: "web-prod".to_string(),
            notice: Some(RegistrationNotice::NoMatchingCreds {
                repo: "github.com/foo/bar".to_string(),
                // No setup: the remedy is never derived FROM a credential-bearing
                // form, so no login can embed into the suggested name or prefix
                // (WI-1165). The notice still names the gap.
                setup: None,
            }),
        },
        "a skipped probe suppressed the notice or lost the write"
    );
    assert_eq!(kube.creates().len(), 1);
    let shown = format!("{out:?}");
    assert!(
        !shown.contains("hush-token"),
        "a credential leaked into {shown}"
    );
    assert!(!shown.contains('@'), "a userinfo leaked into {shown}");
}

/// A failed POST-create observation is never a failed write: the notice list is
/// denied, and the outcome stays `Created` with no notice — the CLI's own warn returns
/// silently on a failed fetch, and a successful write must never be turned into a
/// failure by what is observed after it.
#[test]
fn a_failed_post_create_notice_read_leaves_the_write_created() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_list(
            &KubeList {
                resource: "sourcecredential",
                selector: "",
                scope: KubeScope::Namespace(crate::platform::NAMESPACE),
            },
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): sourcecredentials.apprafter.io is \
                         forbidden: User \"operator\" cannot list resource \"sourcecredentials\""
                    .to_string(),
            },
        )
        .on_create(created_stdout("web-prod"));
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::Created {
            name: "web-prod".to_string(),
            notice: None,
        },
        "a denied notice read turned a created write into something else"
    );
    assert_eq!(kube.creates().len(), 1);
}

/// A registration added between the prepare and the write is refused before any write:
/// the re-checked collision GET answers, `NameTaken` is the typed why, and the fake
/// recorded NO create — nothing can be replaced.
#[test]
fn a_late_registration_is_refused_before_any_write() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new().on_get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some("web-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        FakeReply::Out(json!({
            "metadata": { "name": "web-prod", "labels": { "apprafter.io/managed-by": "someone-else" } }
        }).to_string()),
    );
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::Refused {
            why: NoRegistration::NameTaken {
                name: "web-prod".to_string(),
            }
        }
    );
    assert!(kube.creates().is_empty(), "a taken name was written anyway");
}

/// The apiserver's own `(AlreadyExists)` — a name that raced in between the recheck and
/// the create — is the typed outcome, with EXACTLY ONE create dispatched: reported,
/// never retried, never replaced.
#[test]
fn the_apiservers_already_exists_answer_is_reported_never_retried() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_create(already_exists("web-prod"));
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::AlreadyExists {
            name: "web-prod".to_string(),
        }
    );
    assert_eq!(kube.creates().len(), 1, "a 409 was retried");
}

/// A definitive PRE-COMMIT denial of the write (a 403 on the create) is the typed
/// error, worded HERE — a short sentence per kind. The server's own sentence, and the
/// synthetic secret-looking token inside it, must never reach the detail or any Debug.
#[test]
fn a_denied_write_is_the_classified_error_in_our_own_words() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_create(forbidden_create());
    let cancel = CancellationToken::new();
    let plan = confirmed_plan(&target, &proposal, CoverageGate::Present);
    let got = execute_registration(&kube, &target, plan, &cancel, &refused_probe());
    kube.assert_all_answered();
    match got {
        Err(e) => {
            assert_eq!(kube_error_kind(&e), Some(KubeErrorKind::Forbidden), "{e:?}");
            let CoreError::Kube { detail, .. } = &e else {
                panic!("expected Kube, got {e:?}")
            };
            assert_eq!(detail, "the cluster denied creating this application");
            // Nothing the server said — least of all the synthetic token — leaks.
            assert!(!detail.contains("Error from server"));
            assert!(!detail.contains("hush-hush-token-9f3a"));
            assert!(!format!("{e:?}").contains("hush-hush-token-9f3a"));
        }
        other => panic!("expected a denied write to error, got {other:?}"),
    }
    assert_eq!(kube.creates().len(), 1);
}

/// A child that exits nonzero WITHOUT any definitive server verdict — an empty stderr,
/// the shape of an EOF after the request was dispatched — is `Unknown`: kubectl exiting
/// nonzero does not prove no write, so the outcome claims neither created nor refused,
/// and nothing retried it.
#[test]
fn a_nonzero_end_with_no_server_verdict_is_unknown_never_claimed() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_create(FakeReply::Fail {
            exit: 1,
            stderr: String::new(),
        });
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::Unknown {
            name: "web-prod".to_string(),
        }
    );
    assert_eq!(kube.creates().len(), 1, "an ambiguous end was retried");
}

/// A synthetic 5xx-shaped refusal carrying a secret-looking token is NOT a verdict (a
/// 5xx may follow a commit): the outcome is `Unknown`, and neither the server's words
/// nor the token appear in the outcome or its Debug.
#[test]
fn a_server_error_after_dispatch_is_unknown_and_leaks_nothing() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_create(FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (InternalError): an internal error occurred \
                     (token sk-9f3a-hush-hush)"
                .to_string(),
        });
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::Unknown {
            name: "web-prod".to_string(),
        }
    );
    let shown = format!("{out:?}");
    assert!(!shown.contains("sk-9f3a-hush-hush"), "{shown}");
    assert!(!shown.contains("InternalError"), "{shown}");
    assert_eq!(kube.creates().len(), 1);
}

/// The ambiguous transport: dispatched, no definitive answer — the outcome is `Unknown`
/// with exactly one create dispatched. Whether the Application exists is NOT known, and
/// nothing retried it.
#[test]
fn an_ambiguous_write_is_unknown_and_never_retried() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_create(FakeReply::Silent);
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::Unknown {
            name: "web-prod".to_string(),
        }
    );
    assert_eq!(kube.creates().len(), 1, "an ambiguous write was retried");
}

/// A cancel that landed before the execute is the typed error: no read, no write —
/// the fake recorded neither.
#[test]
fn a_cancel_before_the_door_reads_and_writes_nothing() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let plan = confirmed_plan(&target, &proposal, CoverageGate::Present);
    let got = execute_registration(&kube, &target, plan, &cancel, &refused_probe());
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
    assert!(kube.calls().is_empty(), "{:?}", kube.calls());
    assert!(kube.creates().is_empty());
}

/// The original execution target, re-checked: a plan prepared on another access's
/// target is `WrongTarget` before any read — one access never writes on another
/// target's cluster.
#[test]
fn a_plan_from_another_target_is_refused_without_a_read() {
    let executed_on = target_ref("cluster-x");
    let prepared_on = target_ref("cluster-y");
    let proposal = proposal();
    let kube = FakeKube::new();
    let cancel = CancellationToken::new();
    let plan = confirmed_plan(&prepared_on, &proposal, CoverageGate::Present);
    let got = execute_registration(&kube, &executed_on, plan, &cancel, &refused_probe())
        .expect("refused, not errored");
    assert_eq!(
        got,
        RegistrationApplied::Refused {
            why: NoRegistration::WrongTarget {
                expected: "cluster-x".to_string(),
                carried: "cluster-y".to_string(),
            }
        }
    );
    assert!(kube.calls().is_empty());
    assert!(kube.creates().is_empty());
}

/// The current confirmed coverage, re-checked: credentials removed since the prepare
/// are the typed `CoverageUncovered` refusal before any write — the create is never
/// made on a gate that no longer admits.
#[test]
fn confirmed_coverage_is_rechecked_and_a_late_uncovered_repo_refuses() {
    let target = target_ref("cluster-x");
    let proposal = proposal();
    let kube = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "application.argoproj.io",
                name: Some("web-prod"),
                scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
            },
            not_found("web-prod"),
        )
        .on_list(
            &KubeList {
                resource: "sourcecredential",
                selector: "",
                scope: KubeScope::Namespace(crate::platform::NAMESPACE),
            },
            FakeReply::Out(json!({ "items": [] }).to_string()),
        );
    let out = run(&kube, &target, &proposal, CoverageGate::Confirmed);
    assert_eq!(
        out,
        RegistrationApplied::Refused {
            why: NoRegistration::CoverageUncovered {
                repo: "github.com/foo/bar".to_string(),
            }
        }
    );
    assert!(kube.creates().is_empty(), "an uncovered repo was written");
}

/// A hand-built payload that disagrees with its own identity gets no write and no
/// read: the same derivation prepare validated is re-checked at the write's door.
#[test]
fn a_self_disagreeing_payload_writes_nothing() {
    let target = target_ref("cluster-x");
    let mut proposal = proposal();
    proposal.argo_app_name = "web-staging".to_string(); // not what the derivation gives
    let kube = FakeKube::new();
    let out = run(&kube, &target, &proposal, CoverageGate::Present);
    assert_eq!(
        out,
        RegistrationApplied::Refused {
            why: NoRegistration::IdentityMismatch {
                name: "web-staging".to_string(),
                derived: "web-prod".to_string(),
            }
        }
    );
    assert!(kube.calls().is_empty());
    assert!(kube.creates().is_empty());
}

/// The notice gate (WI-1083), armed directly — the arms that must never reach the
/// anonymous request. A cancelled observation: the credential read itself is stopped by
/// the cancel, no advert URL is ever asked, and there is no notice — a cancelled
/// observation can neither suppress nor show.
#[test]
fn a_cancelled_observation_probes_nothing_and_notices_nothing() {
    let kube = FakeKube::new().on_list(
        &creds_list(),
        FakeReply::Out(json!({ "items": [] }).to_string()),
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let spy = ProbeSpy::answering(Some(200));
    let out = present_notice(
        &kube,
        &proposal(),
        CoverageGate::Present,
        &cancel,
        &|url: &str| spy.call(url),
    );
    assert_eq!(out, None);
    assert!(spy.asked().is_empty(), "{:?}", spy.asked());
    kube.assert_all_answered();
}

/// A non-https remote is neither read for nor probed: the CLI does not probe SSH's
/// credential shape, so the notice gate keeps BOTH the credential list and the advert
/// request from being made.
#[test]
fn a_non_https_remote_is_never_probed_or_even_read_for() {
    let mut ssh = proposal();
    ssh.repo_url = "git@github.com:foo/bar".to_string();
    let kube = FakeKube::new();
    let cancel = CancellationToken::new();
    let spy = ProbeSpy::answering(Some(200));
    let out = present_notice(&kube, &ssh, CoverageGate::Present, &cancel, &|url: &str| {
        spy.call(url)
    });
    assert_eq!(out, None);
    assert!(spy.asked().is_empty(), "{:?}", spy.asked());
    assert!(
        kube.calls().is_empty(),
        "a non-https repo was read for: {:?}",
        kube.calls()
    );
}

/// A confirmed gate never reaches the notice at all — its validated credential was
/// enforced before the write — so no read and no probe happen behind it either.
#[test]
fn a_confirmed_gate_probes_nothing() {
    let kube = FakeKube::new();
    let cancel = CancellationToken::new();
    let spy = ProbeSpy::answering(Some(200));
    let out = present_notice(
        &kube,
        &proposal(),
        CoverageGate::Confirmed,
        &cancel,
        &|url: &str| spy.call(url),
    );
    assert_eq!(out, None);
    assert!(spy.asked().is_empty(), "{:?}", spy.asked());
    assert!(
        kube.calls().is_empty(),
        "a confirmed gate read for the notice: {:?}",
        kube.calls()
    );
}

/// A credential whose declared prefix covers the repo suppresses the notice WITHOUT the
/// anonymous request: matched coverage is the cheap verdict, the advert is never asked.
#[test]
fn matched_coverage_suppresses_the_notice_without_a_probe() {
    let kube = FakeKube::new().on_list(
        &creds_list(),
        FakeReply::Out(
            json!({ "items": [credential("https://github.com/foo/", None)] }).to_string(),
        ),
    );
    let cancel = CancellationToken::new();
    let spy = ProbeSpy::answering(Some(200));
    let out = present_notice(
        &kube,
        &proposal(),
        CoverageGate::Present,
        &cancel,
        &|url: &str| spy.call(url),
    );
    assert_eq!(out, None);
    assert!(spy.asked().is_empty(), "{:?}", spy.asked());
    assert_eq!(kube.calls(), [creds_list_argv()]);
}

/// A DENIED credential read is no notice and no probe — the CLI's own warn returns
/// silently on a failed fetch, and a failed fetch can never open the advert request
/// either.
#[test]
fn a_denied_coverage_read_probes_nothing() {
    let kube = FakeKube::new().on_list(
        &creds_list(),
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (Forbidden): sourcecredentials.apprafter.io is \
                     forbidden: User \"operator\" cannot list resource \"sourcecredentials\""
                .to_string(),
        },
    );
    let cancel = CancellationToken::new();
    let spy = ProbeSpy::answering(Some(200));
    let out = present_notice(
        &kube,
        &proposal(),
        CoverageGate::Present,
        &cancel,
        &|url: &str| spy.call(url),
    );
    assert_eq!(out, None);
    assert!(spy.asked().is_empty(), "{:?}", spy.asked());
    assert_eq!(kube.calls(), [creds_list_argv()]);
}

/// The eligible case, armed directly: present gate, https repo, no covering
/// credential, a live observation — the probe is asked EXACTLY the CLI's advert URL,
/// once, and a 200 answer suppresses.
#[test]
fn an_eligible_notice_probes_the_exact_advert_url_once() {
    let kube = FakeKube::new().on_list(
        &creds_list(),
        FakeReply::Out(json!({ "items": [] }).to_string()),
    );
    let cancel = CancellationToken::new();
    let spy = ProbeSpy::answering(Some(200));
    let out = present_notice(
        &kube,
        &proposal(),
        CoverageGate::Present,
        &cancel,
        &|url: &str| spy.call(url),
    );
    assert_eq!(out, None, "an anonymously public repo kept the notice");
    assert_eq!(
        spy.asked(),
        [probe::anonymous_advert_url("https://github.com/foo/bar").expect("a canonical form")]
    );
    kube.assert_all_answered();
}
