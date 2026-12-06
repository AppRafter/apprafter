// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1078 — the confirmed execute: the one write a registration ever makes, and the
//! small, typed vocabulary it answers with. The input is NOT a manifest, NOT a plan off
//! the wire, and not even a fresh read of the caller's choosing: it is the ready plan
//! [`super::prepare`] returned — a `Plan` has no `Deserialize`, its
//! [`RegistrationPlanPayload`] is `#[serde(skip)]`, so the only plans in existence are
//! the ones a prepare built in Rust, and the caller hands one over only after it was
//! confirmed. Every fact the write needs comes from that payload; nothing else is
//! accepted.
//!
//! The order is the prepare's, repeated at the write's door, because between the review
//! and the confirm the world moved:
//!
//! 1. A cancel that landed before anything runs is the typed error — nothing was read,
//!    nothing dispatched (B84's shape here).
//! 2. The plan is executed on the access it was prepared for: the payload's target must
//!    be THIS target. A plan carried across two connections is [`NoRegistration::
//!    WrongTarget`] before any read — one access never writes on another target's
//!    cluster.
//! 3. The identity is re-derived and re-validated exactly as prepare validated it (no
//!    read): the same DNS-1123 labels and the same shared
//!    [`argo_application_name`] derivation the manifest render stamps. A hand-built
//!    payload that disagrees with itself gets no write.
//! 4. The collision GET is RE-CHECKED: a registration added between the prepare and the
//!    confirm (or between the confirm and here) is [`NoRegistration::NameTaken`] —
//!    it can never be replaced, because what follows is a create-only request that the
//!    apiserver itself would 409.
//! 5. The coverage gate is RE-CHECKED when it is [`CoverageGate::Confirmed`] and the
//!    repo is `https`: the credentials may have been removed or invalidated since the
//!    prepare. Unverified and uncovered stay distinct refusals; a denied or
//!    unreachable read is the read's own error, never a made-up refusal.
//! 6. A cancel that landed during the rechecks gets no write, even when they SUCCEEDED
//!    (B84, as prepare's last check does).
//! 7. The manifest is rendered from the payload's proposal — the byte-exact input the
//!    collision GET and the coverage verdict answered for and the review was rendered
//!    from — and handed to the [`KubeCreate`] seam ONCE:
//!    `create --save-config -f <owner-only tempfile>`. No patch, no apply, no replace,
//!    and no second try. The tempfile is owner-only from its first byte and lives only
//!    for the child; the manifest never crosses IPC and never appears on an argv.
//!
//! The answers are the honest minimum ([`RegistrationApplied`]), and only the
//! APISERVER'S own verdict decides: `Created` when the request was accepted (kubectl's
//! exit 0); `AlreadyExists` when its definitive 409 answers a name that raced in after
//! the recheck; `Unknown` whenever there is NO definitive verdict — a nonzero child end
//! with an unrecognised or empty stderr, a reset or EOF after dispatch, a 5xx, the
//! deadline, or the cancel — because a commit may already have happened, and it is
//! NEVER retried here; `Refused` for every pre-write gate that said no. A definitive
//! PRE-COMMIT refusal of the write itself (a 401 or a 403) is a classified error whose
//! words are this module's own short sentence — no raw child stderr, no response body
//! and no manifest value is ever quoted. Cancellation BEFORE dispatch stays
//! `Err(Cancelled)` — that one provably wrote nothing.
//!
//! After a `Created`, ONE best-effort observation remains: the CLI's present-mode
//! coverage notice (present gate, `https` repo, no SourceCredential prefix covering the
//! URL). Its reads are advisory — a denied, unreachable or cancelled observation leaves
//! the notice absent and the write `Created`, exactly as the CLI's post-registration
//! warn returns silently when its fetch fails. A successful write is never turned into
//! a failure by what is observed after it. When the notice IS eligible — the one case
//! where the write already succeeded and no credential covers an `https` repo — the
//! CLI's anonymous smart-HTTP probe ([`super::probe`]) runs ONCE, credentials never
//! attached, and ONLY for a repo URL whose form is safely anonymous: a
//! credential-bearing or ambiguous URL (userinfo, query, fragment, a lookalike
//! authority) skips the request entirely rather than forward a login or ask another
//! repo. A 200 (an anonymously public repo, cloneable by a credential-less Argo CD
//! repo-server) suppresses the notice; any other answer — including a redirect, which
//! is never followed — and a failed, skipped or cancelled probe is NOT proof of
//! privacy: the notice stays, erring toward showing it. No raw repo URL and no raw
//! object ever rides along: the notice carries the display fact, as every arm of this
//! module does.

use serde::Serialize;

use crate::apps::{display_repo_url, is_dns_label};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::KubeCreate;
use crate::op::Plan;
use crate::target_ref::TargetRef;

use super::argo_application_name;
use super::coverage::{self, CoverageGate};
use super::prepare::{collision_get, creds_list, NoRegistration, RegistrationPlanPayload};
use super::probe;
use super::remedy::{self, RegistrationCoverageSetup};
use super::{render_application_manifest, RegistrationProposal};

/// The one anonymous request the notice may make (WI-1083): GET the given ADVERT
/// REQUEST URL — exactly what [`probe::anonymous_advert_url`] returns for the repo —
/// with no credentials, and answer the HTTP status; `None` when the transport itself
/// failed. The CLI's `is_git_repo_anonymously_public` shape, as the single seam the
/// notice's publicness check goes through: the real one is
/// [`probe::anonymous_advert_status`], a test's one a canned answer or a loopback
/// fixture. The SAFE-FORM policy is NOT this seam's job: the caller applies it first
/// ([`probe::anonymous_advert_url`] — a credential-bearing or ambiguous repo form skips
/// the request entirely) so a fake and the real transport cannot disagree about which
/// inputs may be asked. Nothing else about the wire is configurable — the endpoint is
/// the policy's one construction, the verdict [`probe::anonymous_advert_is_public`],
/// the bound [`probe::ADVERT_TIMEOUT`] — so there is no second probe policy to drift.
pub(crate) type AdvertProbe<'a> = dyn Fn(&str) -> Option<u16> + 'a;

/// The one advisory fact the CLI's present-mode registration prints after a successful
/// write, typed for the desktop twin. The repo is the display fact — host and protocol,
/// never a login, query or fragment — exactly as [`NoRegistration`]'s coverage arms
/// carry it. The setup is the concrete, provider-specific remedy (WI-1165) derived from
/// the SAME remote by the shared [`remedy::coverage_setup`]: where to create the read
/// token, what it must read, and the name and org-level prefix to register it under —
/// never a token, never the raw URL, and `None` when the remote's form yields no setup
/// (the remedy still stands: the surface points at the docs and the supported command
/// shape). Absent on any failed or cancelled observation: a notice can never turn a
/// successful write into a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "notice",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RegistrationNotice {
    /// Present gate, `https` repo: no SourceCredential's declared prefix covers the URL
    /// AND the anonymous advert did not answer 200 (WI-1083) — a private repo, or an
    /// unavailable one: unavailability is not proof of privacy, so the possible missing
    /// coverage is still named, exactly as the CLI's warn does. The probe is
    /// [`super::probe`], the one copy both surfaces read; a 200 suppresses this notice.
    NoMatchingCreds {
        /// The repo URL as displayed.
        repo: String,
        /// The concrete provider-specific setup (WI-1165), or `None` when the remote's
        /// form yields none — the remedy still names the docs and the command shape.
        setup: Option<RegistrationCoverageSetup>,
    },
}

/// How a confirmed execution ended (WI-1078): short, user-meaningful, and truthful
/// about the one question that matters — is the registration known to exist?
/// `Created`, `AlreadyExists` and `Refused` are the apiserver's own verdicts;
/// [`RegistrationApplied::Unknown`] covers every end without one (a dead connection
/// after dispatch, a 5xx, an unrecognised failure, the deadline, the cancel) and no arm
/// of this outcome may be derived from a retry (there is no retry). `Err` carries only
/// what provably happened before dispatch (a cancel, a missing kubectl) or a definitive
/// pre-commit refusal of the write itself, worded here — never in the server's words.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "applied",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RegistrationApplied {
    /// The create request exited 0: the Application exists. The present-mode coverage
    /// notice, when it fired, rides along — `None` whenever its best-effort reads did
    /// not answer.
    Created {
        /// The Argo CD Application name that was created.
        name: String,
        /// The advisory notice, when the CLI's present-mode rule fires.
        notice: Option<RegistrationNotice>,
    },
    /// The apiserver answered `(AlreadyExists)` — a definitive 409 on a name that
    /// raced in after the recheck. Nothing was created and nothing was replaced; the
    /// registration that is there was made by someone else.
    AlreadyExists {
        /// The name the apiserver refused.
        name: String,
    },
    /// The request was dispatched and NO definitive answer arrived — the child was
    /// stopped mid-flight by the deadline or the cancel. Whether the Application was
    /// created is NOT known. It is never retried here and must not be retried blindly;
    /// the caller checks the cluster (or the user does) before any second attempt.
    Unknown {
        /// The name the request was about.
        name: String,
    },
    /// A gate refused before any write — prepare's own vocabulary, re-checked at the
    /// write's door: a taken name, a since-invalidated coverage verdict, a self-
    /// disagreeing identity, or a plan carried from another target.
    Refused {
        /// The typed why.
        why: NoRegistration,
    },
}

/// The confirmed execute (WI-1078): the rechecks, then the ONE create-only request.
/// Crate-internal over the [`KubeCreate`] seam — the test seam is [`crate::kube::
/// FakeKube`], the public door is [`crate::cluster::ClusterAccess::app_register_execute`],
/// which supplies its own target so the plan can only ever be executed on the access it
/// was prepared for, and its own anonymous advert probe
/// ([`probe::anonymous_advert_status`]) so the post-create notice's one network call is
/// injectable ([`AdvertProbe`]) and a test can prove no request where none is allowed.
/// A cancelled or ambiguous request is never silently retried; no raw URL or manifest
/// body ever reaches an outcome.
pub(crate) fn execute_registration(
    kube: &dyn KubeCreate,
    target: &TargetRef,
    plan: Plan<RegistrationPlanPayload>,
    cancel: &CancellationToken,
    advert: &AdvertProbe<'_>,
) -> CoreResult<RegistrationApplied> {
    // (0) A cancel that landed before the execute is the typed error, before anything
    // is asked or dispatched (B84's shape at this door).
    cancel.check()?;
    let payload = plan.payload;
    let proposal: RegistrationProposal = payload.proposal;
    let name = proposal.argo_app_name.clone();
    // (1) The original execution target, re-checked: the payload's target must be the
    // access this runs on. A plan carried across two connections is refused before any
    // read — one access never writes on another target's cluster.
    if payload.target != *target {
        return Ok(RegistrationApplied::Refused {
            why: NoRegistration::WrongTarget {
                expected: target.name().to_string(),
                carried: payload.target.name().to_string(),
            },
        });
    }
    // (2) The identity, re-validated exactly as prepare validated it — no read: the
    // DNS-1123 labels and the shared derivation the manifest render stamps. A payload
    // that disagrees with itself gets no write, ever.
    if !is_dns_label(&proposal.logical_name) {
        return Ok(RegistrationApplied::Refused {
            why: NoRegistration::InvalidName {
                name: proposal.logical_name,
            },
        });
    }
    if let Some(env) = &proposal.env {
        if !is_dns_label(env) {
            return Ok(RegistrationApplied::Refused {
                why: NoRegistration::InvalidName { name: env.clone() },
            });
        }
    }
    let derived = argo_application_name(&proposal.logical_name, proposal.env.as_deref());
    if derived != proposal.argo_app_name {
        return Ok(RegistrationApplied::Refused {
            why: NoRegistration::IdentityMismatch {
                name: proposal.argo_app_name,
                derived,
            },
        });
    }
    // (3) The collision GET, re-checked: a registration added between the prepare and
    // here is NameTaken — it can never be replaced, because the write this door makes
    // is a create-only request the apiserver itself would 409.
    let existing = kube.get(&collision_get(&name), cancel)?;
    if existing.is_some() {
        return Ok(RegistrationApplied::Refused {
            why: NoRegistration::NameTaken { name },
        });
    }
    // (4) The coverage gate, re-checked when it is confirmed AND the repo is https —
    // the credentials may have changed since the prepare. Same predicates, same
    // distinct refusals, the display fact on each.
    if payload.gate == CoverageGate::Confirmed && proposal.repo_url.starts_with("https://") {
        let creds = kube.list(&creds_list(), cancel)?;
        if !coverage::valid_credential_covers(&creds, &proposal.repo_url) {
            let why = if coverage::any_credential_covers(&creds, &proposal.repo_url) {
                NoRegistration::CoverageUnverified {
                    repo: display_repo_url(&proposal.repo_url),
                }
            } else {
                NoRegistration::CoverageUncovered {
                    repo: display_repo_url(&proposal.repo_url),
                }
            };
            return Ok(RegistrationApplied::Refused { why });
        }
    }
    // (5) A cancel that landed during the rechecks gets no write even when they
    // SUCCEEDED (B84, as prepare's last check does).
    cancel.check()?;
    // (6) The manifest is a pure function of the payload's proposal — the byte-exact
    // input the checks above answered for — and nothing else is accepted: not a
    // manifest argument, not a plan row, not a lookalike.
    let manifest = render_application_manifest(&proposal);
    // (7) The ONE create-only request. No patch, no apply, no replace, no retry — an
    // error here is either provably pre-dispatch (a cancel, a missing kubectl) or the
    // write's own definitive pre-commit refusal, and `Unknown` means exactly what it
    // says. The refusal's words are OURS — a short sentence per classified kind; no raw
    // child stderr, response body or manifest value is ever quoted.
    match kube.create(&manifest, cancel)? {
        crate::kube::KubeCreated::Created => {
            let notice = present_notice(kube, &proposal, payload.gate, cancel, advert);
            Ok(RegistrationApplied::Created { name, notice })
        }
        crate::kube::KubeCreated::AlreadyExists => Ok(RegistrationApplied::AlreadyExists { name }),
        crate::kube::KubeCreated::Unknown => Ok(RegistrationApplied::Unknown { name }),
        crate::kube::KubeCreated::Refused { kind } => Err(CoreError::Kube {
            kind,
            detail: refused_words(kind),
        }),
    }
}

/// The short, user-meaningful sentence for a definitive pre-commit refusal (a 401 or a
/// 403): ours alone — never the server's stderr, never a response body, never anything
/// the child printed. The kind is the only fact the apiserver's verdict needs to carry.
fn refused_words(kind: crate::kube::KubeErrorKind) -> String {
    match kind {
        crate::kube::KubeErrorKind::Unauthorized => {
            "the cluster refused the credentials for this create".to_string()
        }
        _ => "the cluster denied creating this application".to_string(),
    }
}

/// The CLI's present-mode post-registration notice, best-effort: present gate and an
/// `https` repo only — confirmed mode enforced a validated credential before the write,
/// so the notice can only fire here, and a non-https remote never gates (the CLI does
/// not probe SSH's credential shape). A denied, unreachable or cancelled credential
/// read is NO notice and NO probe — never a failed write (the CLI's own warn returns
/// silently when its fetch fails). When the notice IS eligible, the anonymous advert
/// probe (WI-1083) runs ONCE — never earlier: matched coverage, a non-https repo, a
/// confirmed gate, a denied read and a cancelled observation all keep the request from
/// ever being made — and a 200 suppresses the notice (the repo is cloneable without
/// credentials, so the credential guidance would be noise); anything else, including a
/// failed probe, keeps it: that is not proof of privacy, only the absence of proof of
/// publicness. One SourceCredential list, judged by the shared prefix predicate; one
/// probe, judged by the shared verdict; no retry of either.
pub(crate) fn present_notice(
    kube: &dyn KubeCreate,
    proposal: &RegistrationProposal,
    gate: CoverageGate,
    cancel: &CancellationToken,
    advert: &AdvertProbe<'_>,
) -> Option<RegistrationNotice> {
    if gate != CoverageGate::Present || !proposal.repo_url.starts_with("https://") {
        return None;
    }
    let creds = kube.list(&creds_list(), cancel).ok()?;
    if coverage::any_credential_covers(&creds, &proposal.repo_url) {
        return None;
    }
    // Notice-ELIGIBLE — and only now may the anonymous request go out, and only for a
    // repo URL whose form is SAFELY anonymous (WI-1083 review): a credential-bearing or
    // ambiguous form — userinfo, a query or fragment, a lookalike or backslash
    // authority, controls, a non-https scheme — is SKIPPED ENTIRELY, no request is
    // made, and nothing is rewritten into another repo; the notice stays, because the
    // absence of a safe probe is never proof of publicness. A cancel that landed
    // between the list and here gets no probe either (B84's shape: a cancel after a
    // successful read still stops what follows).
    let advert_url = match probe::anonymous_advert_url(&proposal.repo_url) {
        Some(url) => url,
        None => {
            return Some(RegistrationNotice::NoMatchingCreds {
                repo: display_repo_url(&proposal.repo_url),
                setup: remedy::coverage_setup(&proposal.repo_url),
            });
        }
    };
    if cancel.check().is_err() {
        return None;
    }
    let status = advert(&advert_url);
    if probe::anonymous_advert_is_public(status) {
        return None;
    }
    // The concrete remedy rides the notice (WI-1165): the provider-specific setup
    // derived from the same remote. A credential-bearing or otherwise unsafe form
    // yields no setup — the notice still names the gap, and the surface points at
    // the docs and the supported command shape.
    Some(RegistrationNotice::NoMatchingCreds {
        repo: display_repo_url(&proposal.repo_url),
        setup: remedy::coverage_setup(&proposal.repo_url),
    })
}
