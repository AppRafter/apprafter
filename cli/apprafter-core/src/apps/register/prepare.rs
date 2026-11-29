// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1077 — the prepare-only check a registration runs before its review is shown:
//! given an already-resolved, selected-target [`RegistrationProposal`] (WI-1072) and the
//! caller's coverage gate, run exactly the checks `apprafter app add` runs before it
//! applies — the name-collision GET and, in confirmed mode for an `https` repo, the
//! SourceCredential coverage list — and hand back the bounded plan with the payload
//! bound. NOTHING is written: the [`Kube`] seam has no write to make, the outcome's only
//! mutation-shaped thing is the plan itself, and the caller confirms it in its own way.
//!
//! The read order is the CLI's and is load-bearing:
//!
//! 1. A cancel that landed before the prepare is the typed error, before anything is
//!    asked; the identity is validated BEFORE the cluster is asked — the CLI's own
//!    DNS-1123 rules for the logical name and the env, and the EXACT shared derivation
//!    ([`argo_application_name`]) for the Argo CD Application name. An empty, invalid
//!    or disagreeing identity ([`NoRegistration::InvalidName`],
//!    [`NoRegistration::IdentityMismatch`]) issues NO read at all.
//! 2. The EXACT GET of `application.argoproj.io <argo_app_name> -n argocd`. ANY object
//!    by that name collides, whatever its AppProject or management labels — Argo CD's
//!    apiserver would 409 the apply anyway, and the check exists to fail BEFORE a review
//!    is confirmed ([`NoRegistration::NameTaken`]). No list, no unfiltered fallback.
//! 3. ONLY when the gate is [`CoverageGate::Confirmed`] AND the repo is `https://`: one
//!    SourceCredential list in apprafter-system, then the shared coverage predicates
//!    ([`super::coverage`]). Present mode never reads credentials; a non-https repo is
//!    never gated even in confirmed mode (the CLI does not probe SSH's credential shape).
//! 4. A cancel that landed while the last read ran gets no ready plan even when the
//!    read SUCCEEDED — the cancel is checked once more before [`RegistrationPrepared::
//!    Ready`] is built.
//!
//! What is DISTINCT, and stays distinct ([`NoRegistration`]): covered-but-unverified
//! versus uncovered are two different refusals (the remedies differ — validate the
//! credential, or register one); a collision is its own arm; and a DENIED or
//! UNREACHABLE read is never a made-up refusal — it is the read's own error, classified
//! by [`kube_error_kind`] for the caller exactly as every other read's error is, and a
//! cancellation propagates. None of them yields a ready plan.
//!
//! The ready plan ([`RegistrationPrepared::Ready`]) IS the WI-1072 bounded review —
//! [`registration_review`]'s title, class and rows, one derivation, never re-worded —
//! with [`RegistrationPlanPayload`] bound on its `#[serde(skip)]` payload: the exact
//! target, the original validated proposal and the gate. Nothing deserialises: a `Plan`
//! has no `Deserialize`, so nothing outside Rust can hand a plan back, and the payload
//! never crosses IPC — the wire shows the review and nothing else, the repository only
//! through the display fact, and no raw SourceCredential object anywhere.

use serde::Serialize;
use serde_json::Value;

use crate::apps::{display_repo_url, is_dns_label};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::{Kube, KubeGet, KubeList, KubeScope};
use crate::op::Plan;
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

use super::argo_application_name;
use super::coverage::{self, CoverageGate};
use super::{registration_review, RegistrationProposal};

/// The EXACT collision GET every prepare makes: the CLI's pre-flight, by the derived
/// Argo CD Application name in Argo CD's namespace. Shared with the execute recheck
/// (WI-1078) so the prepare's check and the write's recheck are literally one request.
pub(super) fn collision_get<'a>(name: &'a str) -> KubeGet<'a> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some(name),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
}

/// The EXACT credential list the confirmed gate makes: every SourceCredential of
/// apprafter-system, unfiltered — the CLI's own fetch. Shared with the execute recheck
/// and the post-create present-mode notice (WI-1078): one request shape everywhere the
/// policy asks.
pub(super) fn creds_list() -> KubeList<'static> {
    KubeList {
        resource: "sourcecredential",
        selector: "",
        scope: KubeScope::Namespace(coverage::SOURCECRED_NAMESPACE),
    }
}

/// What the confirmed-mode credential list answered for this repo — the three verdicts
/// the CLI distinguishes, kept distinct: covered AND validated admits; covered but not
/// validated, and not covered at all, are DIFFERENT refusals (the remedies differ).
#[derive(Debug, Clone, PartialEq, Eq)]
enum CoverageVerdict {
    /// A credential covers the URL and reports GitValid=True.
    Validated,
    /// A credential covers the URL, but none reports GitValid=True.
    Unverified,
    /// No credential's declared prefix covers the URL.
    Uncovered,
}

fn coverage_verdict(creds: &[Value], repo_url: &str) -> CoverageVerdict {
    if coverage::valid_credential_covers(creds, repo_url) {
        CoverageVerdict::Validated
    } else if coverage::any_credential_covers(creds, repo_url) {
        CoverageVerdict::Unverified
    } else {
        CoverageVerdict::Uncovered
    }
}

/// Why no registration plan was prepared (WI-1077). Every arm is a typed `Ok` answer
/// the caller words its own way; a cancelled, denied or unreachable read is the read's
/// own `Err` (classified kind), never an arm here. `repo` is always the display fact —
/// the same reduction the review and the `app list` cell take — and no raw
/// SourceCredential object ever rides along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoRegistration {
    /// The derived Argo CD Application name is empty or cannot be a Kubernetes object
    /// name — refused BEFORE the cluster is asked; no read is issued for it.
    InvalidName {
        /// The name that failed the check.
        name: String,
    },
    /// An Application named `name` already exists in Argo CD's namespace — whatever its
    /// AppProject or management labels, the apply would collide. The prepare stops
    /// here: no credential read follows a collision.
    NameTaken {
        /// The colliding Argo CD Application name (the derived identity).
        name: String,
    },
    /// Confirmed gate, `https` repo: a SourceCredential covers the URL but none reports
    /// `GitValid=True` — the credential is there but unverified or invalid. Distinct
    /// from [`NoRegistration::CoverageUncovered`] on purpose: the remedy is validating
    /// the credential, not registering a second one.
    CoverageUnverified {
        /// The repo URL as displayed (host and protocol, never a login, query or
        /// fragment).
        repo: String,
    },
    /// Confirmed gate, `https` repo: no SourceCredential's declared prefix covers the
    /// URL. Distinct from [`NoRegistration::CoverageUnverified`]: the remedy is
    /// registering a credential.
    CoverageUncovered {
        /// The repo URL as displayed (host and protocol, never a login, query or
        /// fragment).
        repo: String,
    },
    /// The proposal disagrees with its own pieces: `argo_app_name` is not what the
    /// shared derivation ([`argo_application_name`]) gives for its logical name and
    /// env — the exact name the manifest render and the review stamp. Refused before
    /// any read: preparing one identity and applying another is the drift the shared
    /// input exists to end.
    IdentityMismatch {
        /// The Argo CD Application name the proposal carried.
        name: String,
        /// The name the shared derivation derives from the same logical name and env.
        derived: String,
    },
    /// The plan was prepared for a DIFFERENT target than the access executing it —
    /// the caller mixed two connections. The execute door's arm alone (WI-1078):
    /// refused before any read or write, because one access never executes another
    /// target's plan and a write on the wrong cluster is unrecoverable.
    WrongTarget {
        /// The target the executing access was opened for.
        expected: String,
        /// The target the plan was prepared on.
        carried: String,
    },
}

/// The native payload a READY registration plan carries — Rust-side only. `Plan`'s
/// `payload` is `#[serde(skip)]`, so none of this crosses IPC: the wire shows the
/// review and nothing else. Binding the exact target, the original validated proposal
/// and the gate means the later apply can only execute the registration these checks
/// ran on — never a re-read of an arbitrary manifest, never a lookalike proposal, and
/// (with `Plan`'s missing `Deserialize`) never a plan the wire produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationPlanPayload {
    /// The exact selected target the checks ran against.
    pub target: TargetRef,
    /// The original validated proposal — byte-for-byte the input the collision GET and
    /// the coverage verdict answered for, and the input the review was rendered from.
    pub proposal: RegistrationProposal,
    /// The coverage gate the caller chose.
    pub gate: CoverageGate,
}

/// The prepare outcome (WI-1077): a ready plan whose payload is bound, or a typed
/// refusal. Serialisation shows the review and never the payload (there is no
/// `Deserialize` on a `Plan`, and the payload is `#[serde(skip)]`); cancellation,
/// denial and unavailability are the read's own `Err`, never arms here.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RegistrationPrepared {
    /// Every check the gate demands passed and the bounded plan is ready to confirm.
    /// No mutation happened and none is planned beyond the review's single Create.
    Ready {
        /// The WI-1072 bounded review with [`RegistrationPlanPayload`] bound. Boxed:
        /// beside `Refused`'s nothing, the plan's review rows are clippy's
        /// `large_enum_variant` (serde sees through, as [`crate::apps::
        /// NamedRegistration`] does).
        plan: Box<Plan<RegistrationPlanPayload>>,
    },
    /// Refused before any plan existed ([`NoRegistration`]).
    Refused {
        /// The typed why.
        why: NoRegistration,
    },
}

/// The prepare read (WI-1077): the collision GET, then — confirmed mode, `https` repo
/// only — the SourceCredential coverage list, in that order and nothing else. The
/// caller supplies the already-validated proposal (WI-1072) and the gate; the target is
/// the caller's own resolved [`TargetRef`] — for the real door that is always the
/// target its [`crate::cluster::ClusterAccess`] was opened with, never a second
/// arbitrary one. The [`Kube`] seam stays crate-internal: this function is the test
/// seam ([`crate::kube::FakeKube`]), the public door is [`crate::cluster::
/// ClusterAccess::app_register_prepare`]. A refused or cancelled read propagates as
/// the read's own error; every other refusal is typed ([`NoRegistration`]).
pub(crate) fn prepare_registration(
    kube: &dyn Kube,
    target: &TargetRef,
    proposal: RegistrationProposal,
    gate: CoverageGate,
    cancel: &CancellationToken,
) -> CoreResult<RegistrationPrepared> {
    // (0) A cancel that landed before the prepare is the typed error, before anything
    // is asked (B84's shape at this read's door).
    cancel.check()?;
    // (1) The identity, validated BEFORE the cluster is asked — the CLI's own rules
    // (`validate_dns_1123`): the logical name and, when set, the env are DNS-1123
    // labels ([`is_dns_label`]), and the Argo CD Application name is EXACTLY what the
    // shared derivation ([`argo_application_name`]) gives for those two pieces — the
    // very derivation the manifest render and the review stamp. Empty, invalid or
    // disagreeing identities are refused with NO read at all: never queried, never
    // prepared under one name and applied under another.
    if !is_dns_label(&proposal.logical_name) {
        return Ok(RegistrationPrepared::Refused {
            why: NoRegistration::InvalidName {
                name: proposal.logical_name,
            },
        });
    }
    if let Some(env) = &proposal.env {
        if !is_dns_label(env) {
            return Ok(RegistrationPrepared::Refused {
                why: NoRegistration::InvalidName { name: env.clone() },
            });
        }
    }
    let derived = argo_application_name(&proposal.logical_name, proposal.env.as_deref());
    if derived != proposal.argo_app_name {
        return Ok(RegistrationPrepared::Refused {
            why: NoRegistration::IdentityMismatch {
                name: proposal.argo_app_name,
                derived,
            },
        });
    }
    // (2) The exact collision GET. Any object by this name in Argo CD's namespace —
    // any project, any management label — collides; nothing else is read once it does.
    let existing = kube.get(&collision_get(&proposal.argo_app_name), cancel)?;
    if existing.is_some() {
        return Ok(RegistrationPrepared::Refused {
            why: NoRegistration::NameTaken {
                name: proposal.argo_app_name,
            },
        });
    }
    // (3) The coverage list: ONLY confirmed mode AND an https repo — the CLI's two
    // gates, exactly. Present mode never reads credentials; a non-https remote never
    // does either. The shared predicates judge; the refusals carry the display fact.
    let verdict = if gate == CoverageGate::Confirmed && proposal.repo_url.starts_with("https://") {
        let creds = kube.list(&creds_list(), cancel)?;
        Some(coverage_verdict(&creds, &proposal.repo_url))
    } else {
        None
    };
    match verdict {
        Some(CoverageVerdict::Unverified) => {
            return Ok(RegistrationPrepared::Refused {
                why: NoRegistration::CoverageUnverified {
                    repo: display_repo_url(&proposal.repo_url),
                },
            })
        }
        Some(CoverageVerdict::Uncovered) => {
            return Ok(RegistrationPrepared::Refused {
                why: NoRegistration::CoverageUncovered {
                    repo: display_repo_url(&proposal.repo_url),
                },
            })
        }
        // Validated, or the gate never asked: the plan is ready.
        _ => {}
    }
    // (4) A cancel that landed while — or after — the last read ran gets no ready
    // plan, even when the read itself SUCCEEDED: the confirm is never asked for a
    // prepare the caller already stopped (B84).
    cancel.check()?;
    // The ready plan IS the WI-1072 bounded review — one derivation, never re-worded —
    // with the payload bound on the serde-skipped slot.
    let review = registration_review(&proposal);
    Ok(RegistrationPrepared::Ready {
        plan: Box::new(Plan {
            class: review.class,
            title: review.title,
            changes: review.changes,
            payload: RegistrationPlanPayload {
                target: target.clone(),
                proposal,
                gate,
            },
        }),
    })
}
