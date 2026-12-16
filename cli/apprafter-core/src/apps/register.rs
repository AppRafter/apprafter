// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The concrete registration proposal (D.6, WI-1072): the one typed input a client
//! builds when it is about to run `apprafter app add`'s registration, from which BOTH
//! surfaces are derived and can never drift:
//!
//! * [`render_application_manifest`] — the exact Argo CD `Application` object the CLI
//!   hands `kubectl apply`. This is where the object's shape lives now; the CLI's
//!   builder renders from here instead of copying the JSON (the second implementation a
//!   Desktop twin would get wrong independently — the module-2 rule this crate's
//!   `apps` list projection already follows).
//! * [`registration_review`] — the bounded review of the SAME input: what an operator
//!   (or a Desktop confirmation sheet) sees before the apply. It reuses the core's
//!   [`Plan`]/[`PlannedChange`] shapes (ADR 0067 §2) with [`PlanClass::Bounded`] — a
//!   registration creates something that matters and loses nothing.
//!
//! The credentials boundary this module keeps, in both directions:
//!
//! * The review names the repository through [`display_repo_url`](super::display_repo_url)
//!   — the same display fact the `app list` REPO cell shows — so no userinfo, query or
//!   fragment of the repo URL, and no raw implementation payload, can reach the wire
//!   (the plan serialises its `changes`; its `payload` is `#[serde(skip)]` and here is
//!   `()`, so there is nothing on it to leak).
//! * The rendered manifest necessarily carries the raw `repoURL` — Argo CD's
//!   repo-server clones through it — but a manifest never crosses IPC: it goes from
//!   [`render_application_manifest`] straight to the applying client's kubectl tempfile,
//!   exactly as the CLI has always applied it.
//!
//! Like the rest of `apps`, the facts are typed and closed: a
//! [`RegistrationProposal`] carries the eight registration inputs and nothing else —
//! no credentials, no cluster reads, no subprocess. Naming (`argo_application_name`)
//! and the source-path convention (`normalise_argocd_source_path`) live beside it so a
//! second client derives the SAME registration the CLI would have.
//!
//! Beside it (WI-1077): [`coverage`] — the CLI's credential-coverage policy as the one
//! shared copy of the prefix + GitValid rules — and [`prepare`], the prepare-only
//! check (the collision GET, the confirmed-mode credential list) that turns a proposal
//! into the bounded plan with the payload bound, before any client confirms it.

use serde_json::{json, Value};

use std::fmt;

use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::rollup::ARGOCD_NAMESPACE;

/// The credential-coverage policy (WI-1077): the CLI's prefix + GitValid rules, moved
/// here as the ONE copy both the CLI and the desktop's prepare read.
pub mod coverage;

/// The prepare-only check (WI-1077): the collision GET and the confirmed-mode
/// credential list over the [`crate::kube::Kube`] seam, and the ready plan with the
/// payload bound.
pub mod prepare;

/// The confirmed execute (WI-1078): the rechecks at the write's door and the ONE
/// create-only Application request over the [`crate::kube::KubeCreate`] seam, with the
/// typed outcomes — Created, AlreadyExists, Unknown, Refused — and the CLI's
/// present-mode coverage notice as a best-effort observation that can never fail the
/// write.
pub mod execute;

/// The anonymous publicness probe (WI-1083): the CLI's post-registration smart-HTTP
/// advert check as the ONE policy both surfaces read — the exact endpoint, the
/// credentials-never-attached transport, the bounded request and the 200-means-public
/// verdict ([`probe::anonymous_advert_is_public`]).
pub mod probe;

/// The concrete remedy for missing coverage (WI-1165): the provider-specific
/// credential setup — the safe PAT-creation location, the read access it needs, the
/// suggested name and org-level prefix, the pointed docs and the supported command —
/// derived once from the repo URL, so the CLI's refusal and notice and the desktop's
/// notice cannot drift. Never derives from a credential-bearing form; never carries
/// a token.
pub mod remedy;

/// Argo CD's cascade-deletion finalizer (background variant). EXACT string per the
/// Argo CD docs — note `resources-finalizer` (NOT `resources-finalization`); a typo
/// makes Argo ignore it and the Application hangs in `Terminating` forever.
/// `/background` deletes the managed resources without blocking the delete call on
/// child cleanup.
pub const ARGOCD_CASCADE_FINALIZER: &str = "resources-finalizer.argocd.argoproj.io/background";

/// The Kubernetes object-name rule — the ONE copy lives in
/// [`crate::apps::is_dns_subdomain`] (private there; `apps.rs` owns it), and this
/// pass-through makes it reachable as the registration surface's name gate WITHOUT a
/// second validator: an AppProject IS such an object name (`spec.project` names an
/// AppProject CR), so a client gates its custom projects with exactly the predicate
/// the drill-in reads hold every identifier to — never a re-spelling that could drift
/// into allowing a name the apiserver would refuse.
#[must_use]
pub fn is_dns_subdomain(name: &str) -> bool {
    crate::apps::is_dns_subdomain(name)
}

/// The annotation stamped with [`RegistrationProposal::origin`] — which client
/// proposed the registration (`cli` today; a Desktop twin would stamp its own).
pub const SOURCE_ANNOTATION: &str = "apprafter.io/source";

/// The env var the cue-cmp sidecar reads to stamp `spec.environment` onto the rendered
/// CR, unifying the chosen `spec.environments.<env>` override onto base.
pub const APP_ENV_VAR: &str = "APPRAFTER_APP_ENV";

/// The in-cluster address Argo CD deploys to — the same cluster the Application CR
/// itself lives on.
const DESTINATION_SERVER: &str = "https://kubernetes.default.svc";

/// The concrete registration a client is about to create: the single input to the
/// Argo CD `Application` manifest ([`render_application_manifest`]) and to its bounded
/// review ([`registration_review`]). Plain data — Rust-side only, never `Serialize`:
/// it is the caller's working state, and the only shapes that cross a wire are the
/// rendered manifest (to kubectl, never IPC) and the serialised review `Plan` (where
/// the repository appears only through the display URL). Each field names the exact
/// slot of the resulting object, so a client fills the proposal once and both surfaces
/// stay one registration.
///
/// `Debug` is hand-written (NOTE-3109): the raw `repo_url` never formats — not
/// through `{:?}` and not through `{:#?}` — it appears only as the same display fact
/// the review and the `app list` cell show ([`display_repo_url`]: host and protocol,
/// never a login, query or fragment). The crate's convention for typed private inputs
/// (`SecretString`, `LockOnInput`): what a log may show is decided here, not at the
/// print site.
#[derive(Clone, PartialEq, Eq)]
pub struct RegistrationProposal {
    /// The user-facing app name (cwd basename / `--name`). Stamped as the
    /// `apprafter.io/application` label so every per-environment deployment of one app
    /// shares a common selector.
    pub logical_name: String,
    /// The Argo CD `Application`'s `metadata.name` — [`argo_application_name`]'s
    /// `<logical_name>-<env>` for an env deploy, `<logical_name>` for a base-only one
    /// (ADR 0044 / 2.9).
    pub argo_app_name: String,
    /// The git repository Argo CD clones (`spec.source.repoURL`), verbatim — the raw
    /// URL this field carries never reaches the review (see [`display_repo_url`]).
    pub repo_url: String,
    /// `spec.source.targetRevision` — the branch or tag the registration tracks.
    pub target_revision: String,
    /// The source path as the operator typed it (`/`, empty, leading `/` all mean the
    /// repository root). Rendered through [`normalise_argocd_source_path`], so the
    /// stored `spec.source.path` is always Argo CD's relative shape.
    pub path: String,
    /// The Argo CD AppProject the registration lands in (`spec.project`).
    pub project: String,
    /// `spec.destination.namespace` — the namespace Argo CD creates
    /// (`CreateNamespace=true`) and applies every namespaced child into; the exact
    /// caller value, never derived from the name.
    pub destination_namespace: String,
    /// Which deployment environment this registration targets (ADR 0044): stamped as
    /// the `apprafter.io/environment` label and handed to the CMP through
    /// [`APP_ENV_VAR`]. `None` is a base-only deploy — both are omitted, leaving the
    /// CMP at its prod-base default.
    pub env: Option<String>,
    /// The value stamped under [`SOURCE_ANNOTATION`] — which client proposed the
    /// registration. The CLI stamps `cli`.
    pub origin: String,
}

/// The one `Debug` a proposal ever gets: every field formats except `repo_url`,
/// which reduces to [`display_repo_url`]'s display fact — the same reduction the
/// review and the list cell take, so a proposal that reaches a log shows WHICH
/// remote a registration names and never a login, query or fragment it may have
/// carried. `debug_struct` drives both the normal and the pretty formatter, so
/// `{:?}` and `{:#?}` are redacted by the same code.
impl fmt::Debug for RegistrationProposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegistrationProposal")
            .field("logical_name", &self.logical_name)
            .field("argo_app_name", &self.argo_app_name)
            .field("repo_url", &super::display_repo_url(&self.repo_url))
            .field("target_revision", &self.target_revision)
            .field("path", &self.path)
            .field("project", &self.project)
            .field("destination_namespace", &self.destination_namespace)
            .field("env", &self.env)
            .field("origin", &self.origin)
            .finish()
    }
}

/// The Argo CD `Application` object name for a registration (ADR 0044 / 2.9):
/// `<logical>-<env>` when an environment is targeted, the logical name alone for a
/// base-only deploy. One derivation, shared, so a per-env and a base registration of
/// one logical app can never collide and no client derives a second spelling.
pub fn argo_application_name(logical_name: &str, env: Option<&str>) -> String {
    match env {
        Some(e) => format!("{logical_name}-{e}"),
        None => logical_name.to_string(),
    }
}

/// Pure helper — translate AppRafter-side path conventions (`/`, empty, leading `/`)
/// to Argo CD's `spec.source.path` shape (relative-to-repo-root). Argo CD's apiserver
/// validates `spec.source.path` as a relative path and rejects absolute values with
/// `app path is absolute`; mapping at the render keeps the operator's familiar
/// "whole repo" `/` idiom out of the stored CR.
pub fn normalise_argocd_source_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return ".".to_string();
    }
    let stripped = trimmed.trim_start_matches('/');
    if stripped.is_empty() {
        ".".to_string()
    } else {
        stripped.to_string()
    }
}

/// The exact Argo CD `Application` object this proposal registers — the single
/// rendering both CLI and Desktop derive their `kubectl apply` body from. The shape is
/// closed: managed-by label (`app list` filters on it), the logical-app label, the
/// origin annotation, the cascade finalizer, project, source (raw `repoURL`,
/// normalised relative path, revision), in-cluster destination at the exact caller
/// namespace, automated prune + self-heal sync with `CreateNamespace=true` and
/// `ServerSideApply=true`; an env proposal adds the environment label and the CMP env
/// entry, a base proposal omits both.
pub fn render_application_manifest(p: &RegistrationProposal) -> Value {
    let normalised_path = normalise_argocd_source_path(&p.path);
    let mut manifest = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": p.argo_app_name,
            "namespace": ARGOCD_NAMESPACE,
            "labels": {
                "apprafter.io/managed-by": "apprafter",
                "apprafter.io/application": p.logical_name,
            },
            "annotations": {
                SOURCE_ANNOTATION: p.origin,
            },
            // Argo CD owns cascade deletion of the resources it syncs (the
            // AppRafter Application CR), whose ownerReference then GC's the
            // operator's Deployment. Without this finalizer, deleting the
            // Argo Application orphans the synced CR + workload.
            "finalizers": [ARGOCD_CASCADE_FINALIZER],
        },
        "spec": {
            "project": p.project,
            "source": {
                "repoURL": p.repo_url,
                "path": normalised_path,
                "targetRevision": p.target_revision,
            },
            "destination": {
                "server": DESTINATION_SERVER,
                "namespace": p.destination_namespace,
            },
            "syncPolicy": {
                "automated": {
                    "prune": true,
                    "selfHeal": true,
                },
                "syncOptions": [
                    "CreateNamespace=true",
                    "ServerSideApply=true",
                ],
            },
        },
    });

    // Per-environment deploy (ADR 0044): label the env + hand the CMP
    // the env name via a config-management-plugin env var. The cue-cmp
    // sidecar reads `APPRAFTER_APP_ENV` and stamps `spec.environment`
    // onto the rendered CR so the operator unifies the matching
    // `spec.environments.<env>` override onto base.
    if let Some(e) = &p.env {
        manifest["metadata"]["labels"]["apprafter.io/environment"] = json!(e);
        manifest["spec"]["source"]["plugin"] = json!({
            "env": [
                { "name": APP_ENV_VAR, "value": e },
            ],
        });
    }

    manifest
}

/// The bounded review of this exact proposal (ADR 0067 §2): a [`PlanClass::Bounded`]
/// plan whose rows name the registration being created and every fact an operator
/// confirms it with — the logical application, the repository AS DISPLAYED (never the
/// raw URL: no userinfo, query or fragment can ride along), the source revision and
/// path, the project, the destination namespace and the environment. The payload is
/// `()` — there is no execute behind this plan, and serialising it puts the rows and
/// nothing else on the wire.
pub fn registration_review(p: &RegistrationProposal) -> Plan<()> {
    let row = |action, detail: Option<String>| PlannedChange {
        kind: "ArgoApplication".to_string(),
        object: p.argo_app_name.clone(),
        action,
        detail,
    };
    Plan {
        class: PlanClass::Bounded,
        title: format!("Register Argo CD Application '{}'", p.argo_app_name),
        changes: vec![
            row(ChangeAction::Create, None),
            row(
                ChangeAction::Keep,
                Some(format!("application: {}", p.logical_name)),
            ),
            row(
                ChangeAction::Keep,
                Some(format!(
                    "repository: {}",
                    super::display_repo_url(&p.repo_url)
                )),
            ),
            row(
                ChangeAction::Keep,
                Some(format!("revision: {}", p.target_revision)),
            ),
            row(
                ChangeAction::Keep,
                Some(format!("path: {}", normalise_argocd_source_path(&p.path))),
            ),
            row(ChangeAction::Keep, Some(format!("project: {}", p.project))),
            row(
                ChangeAction::Keep,
                Some(format!(
                    "destination namespace: {}",
                    p.destination_namespace
                )),
            ),
            row(
                ChangeAction::Keep,
                Some(match &p.env {
                    Some(e) => format!("environment: {e}"),
                    None => "environment: none (base deploy)".to_string(),
                }),
            ),
        ],
        payload: (),
    }
}
