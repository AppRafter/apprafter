// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application-add prepare/execute (D.6, WI-1084): the Add wizard's
//! reviewed registration HELD over the exact selected target and RUN once —
//! the native planner/executor adapter over the shipped core, with no second
//! plan system and no page-side registration input.
//!
//! The page names only the user-editable fields ([`AppAddForm`]): the
//! explicit selected target, the Git URL (canonicalisable), the revision,
//! the in-repo source directory, the logical name, the AppProject, the
//! destination namespace, the optional environment and the coverage choice.
//! Everything that must not drift is derived in Rust from the shared core
//! helpers, never accepted from the wire: the remote's registration form
//! ([`normalise_git_url`]), the source path's stored shape
//! ([`normalise_argocd_source_path`], applied at the render), the Argo CD
//! Application name ([`argo_application_name`]) and the provenance stamped
//! under `apprafter.io/source` ([`APPS_ORIGIN`] — this surface's own mark,
//! as the CLI's proposals carry `cli`). The raw manifest, the WI-1077
//! ready plan's payload and the kubeconfig never cross IPC: the wire shows
//! the bounded review ([`AppAddPrepared::Ready`]'s [`PlanView`]) and the
//! typed answers, nothing else.
//!
//! Preparing is a READ the page follows (`op_subscribe`) and can dismiss
//! (`op_cancel`), over this operation's own foreground admission (the
//! logs/open pattern): the ticket is captured synchronously at start, the
//! executor rechecks it before anything runs — and AGAIN after Core and
//! before the plan is held, so a lock (or a cancel) that retired the ticket
//! while the prepare reads ran holds nothing. No mutation happens on the
//! way: the prepare is WI-1077's read-only check, its exact typed refusals
//! ([`NoRegistration`]) cross verbatim as [`AppAddPrepared::Refused`], and
//! the form's own clearly-invalid inputs are refused typed
//! ([`AppAddPrepared::Invalid`]) before the target is even resolved — no
//! read, no access, no substitution of another destination, ever.
//!
//! Only the normal `op_execute`, given the held [`OpId`], can dispatch the
//! registration: the plan sits in the existing operation manager (the one
//! plan system), consumed by one dispatch — a second is `plan_not_found` —
//! invalidated by dismiss, cancel, a lock or the quit exactly like every
//! plan. The dispatch confirms no new payload and no source URL: its
//! executor closure holds the [`ClusterAccess`] the prepare opened (the
//! wire never sees it) and hands WI-1078's execute door the very plan that
//! prepare returned — the door re-checks the target, the identity and the
//! mutable gates, then makes the ONE create-only request. Its typed answer
//! crosses whole as the operation's result: `Created` (with the advisory
//! present-mode notice when it fires), `AlreadyExists`, `Unknown` (no
//! definitive verdict — the cancel or deadline landed after dispatch; a
//! commit may exist, nothing retries) or `Refused`; a cancel that lands
//! BEFORE dispatch is the operation cancelled, provably writeless. Repo
//! reachability is the user's own choice: nothing here probes it, and no
//! `verified` fact is ever invented.

use std::sync::Arc;

use apprafter_core::apps::register::{
    argo_application_name, is_dns_subdomain, normalise_argocd_source_path, RegistrationProposal,
};
use apprafter_core::apps::source::{
    self, normalise_git_url, presentable_repo_url, probe_reachable, GitProbe,
};
use apprafter_core::apps::{display_repo_url, RegistrationPlanPayload, RegistrationPrepared};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{AppAddForm, AppAddFormRefusal, AppAddPrepared};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

// The wire types — the form the page fills, the typed form refusal, the
// prepare answer — are owned by desktop-ipc (WI-1085), where the TypeScript
// export generates them; this module holds the GATE and the readers.

/// The provenance stamped under `apprafter.io/source` for every registration
/// this surface proposes — this client's own mark, as the CLI's carry `cli`
/// (WI-1072's [`RegistrationProposal::origin`] slot). Derived here, never
/// asked of the page.
pub const APPS_ORIGIN: &str = "desktop";

/// What confirming the held plan says it does (`AuthPurpose::Confirm`'s
/// verb). A bounded registration asks no gesture today; the verb names the
/// change should that ever change, as `target add`'s "add" does.
const CONFIRM_VERB: &str = "add";

/// The file extensions that mark a manifest file rather than a source
/// directory — the CLI's `ARGOCD_SOURCE_PATH_FILE_SUFFIXES` table (ADR 0063
/// §Decision 4). Only a KNOWN manifest extension refuses; anything else is
/// allowed through to the review, erring toward the recoverable failure.
const MANIFEST_FILE_SUFFIXES: [&str; 4] = ["cue", "yaml", "yml", "json"];

/// A DNS-1123 label — the rule the core's `apps::is_dns_label` (itself the
/// CLI's `validate_dns_1123`) holds registration identities and namespaces
/// to. Mirrored byte-for-byte here because the core keeps it crate-internal
/// (`pub(crate)`, no public re-export is possible) and the logical name and
/// env are re-judged by WI-1077's prepare (`InvalidName`) regardless, so this
/// gate can only ever refuse earlier what the core refuses too. The object
/// NAME rule beside it needs NO mirror: [`is_dns_subdomain`] is the core's
/// own predicate, re-exported through the register module.
fn is_dns_1123_label(name: &str) -> bool {
    !name.contains('.')
        && !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-')
        && name.starts_with(|b: char| b.is_ascii_alphanumeric())
        && name.ends_with(|b: char| b.is_ascii_alphanumeric())
}

/// One field's trimmed text, refused when it is empty or option-shaped.
fn field_text(field: &'static str, raw: &str) -> Result<String, AppAddFormRefusal> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppAddFormRefusal::Empty { field });
    }
    if trimmed.starts_with('-') {
        return Err(AppAddFormRefusal::OptionShaped { field });
    }
    Ok(trimmed.to_string())
}

/// An identity field: [`field_text`] plus the DNS-1123 label shape.
fn identity_field(field: &'static str, raw: &str) -> Result<String, AppAddFormRefusal> {
    let value = field_text(field, raw)?;
    if !is_dns_1123_label(&value) {
        return Err(AppAddFormRefusal::InvalidIdentity { field, name: value });
    }
    Ok(value)
}

/// An object-name field: [`field_text`] plus the Kubernetes object-name shape
/// ([`is_dns_subdomain`], the core's own rule) — the AppProject's rule
/// (`spec.project` names an AppProject CR, so the shape is the object name's,
/// not the label's).
fn object_name_field(field: &'static str, raw: &str) -> Result<String, AppAddFormRefusal> {
    let value = field_text(field, raw)?;
    if !is_dns_subdomain(&value) {
        return Err(AppAddFormRefusal::InvalidIdentity { field, name: value });
    }
    Ok(value)
}

/// True when a canonicalised remote still carries a place a credential
/// hides: a userinfo in a scheme'd authority, or a query or fragment
/// anywhere. The shared display helper cuts these for SHOWING; a
/// registration must not CARRY them into the cluster object at all.
fn remote_carries_credentials(url: &str) -> bool {
    if url.contains(['?', '#']) {
        return true;
    }
    match url.split_once("://") {
        // Scheme'd: the authority ends at the first path slash; a login is
        // everything before its last `@` in that authority.
        Some((_, rest)) => {
            let authority_end = rest.find('/').unwrap_or(rest.len());
            rest[..authority_end].contains('@')
        }
        // Scheme-less: a plain scp form's `@` is a login name (`bob@host:
        // org/repo`, as git itself spells remotes), not hidden credential
        // material — the ambiguous shape below is the unsafe one.
        None => false,
    }
}

/// True for a scheme-less remote whose first path-free segment carries a
/// colon BEFORE its `@` — the exact shape the core's suggestion path
/// (`apps::source::ambiguous_origin`, crate-internal) refuses rather than
/// guess a destination from half of it. Mirrored so a typed form value is
/// judged by the same rule a suggested value already was.
fn remote_is_ambiguous(url: &str) -> bool {
    if url.split_once("://").is_some() {
        return false;
    }
    let head = match url.split_once('/') {
        Some((head, _)) => head,
        None => url,
    };
    match (head.find(':'), head.find('@')) {
        (Some(colon), Some(at)) => colon < at,
        _ => false,
    }
}

/// True for a canonicalised remote the registration actually supports: the
/// normalised `https://` remote — a non-empty host, no whitespace, the shape the
/// probe speaks and the coverage prefixes compare — or git's own scp/ssh alias of
/// it. The alias forms the shared canonicalisation rewrites (`git@host:path`,
/// `ssh://[git@]host/path`) have already become `https://` by the time this runs;
/// what remains besides them is the scheme-less scp spelling git itself accepts
/// (`[user@]host:path`, both halves non-empty, a one-letter "host" refused as the
/// Windows drive it is). Everything else — another scheme (`file://`, `git://`),
/// git's remote-helper syntax (`ext::…`), a local, bare or backslash path — is not
/// a repository any cluster Application may carry.
fn remote_is_supported(url: &str) -> bool {
    if let Some(rest) = url.strip_prefix("https://") {
        // The normalised HTTPS form: a non-empty host and no whitespace (a
        // space is not a URL character; the core probe refuses the same shape).
        let authority_end = rest.find('/').unwrap_or(rest.len());
        return authority_end > 0 && !rest.contains([' ', '\n', '\r', '\t']);
    }
    // No other scheme — real (`file://`, `git://`) or helper-shaped — is ever
    // a supported registration remote.
    if url.contains("://") || url.contains("::") {
        return false;
    }
    // A backslash is a local Windows path, never a remote; whitespace is
    // neither a URL's nor an scp remote's character.
    if url.contains('\\') || url.contains([' ', '\n', '\r', '\t']) {
        return false;
    }
    // git's scp-like alias: `[user@]host:path`, both halves non-empty. A
    // one-letter host is a drive letter (`C:\repo` written with a slash), not
    // a machine.
    let Some((head, path)) = url.split_once(':') else {
        return false;
    };
    let host = head.rsplit_once('@').map(|(_, host)| host).unwrap_or(head);
    !(host.is_empty() || path.is_empty() || host.len() == 1)
}

/// The repository, canonicalised by the shared helper and gated: never empty,
/// never option-shaped, never a remote that pastes a credential into the
/// cluster object, never the ambiguous half-URL nobody can register knowingly,
/// and never an unsupported or unsafe form — the gate is the FORM gate, so a
/// refused remote never reaches the probe, the target resolution or the
/// cluster, whatever [`AppAddForm::skip_git_check`] says. The canonical form is
/// what the proposal carries — the page's text is never registered verbatim.
fn repository_field(field: &'static str, raw: &str) -> Result<String, AppAddFormRefusal> {
    let repo = normalise_git_url(&field_text(field, raw)?);
    if repo.is_empty() {
        return Err(AppAddFormRefusal::Empty { field });
    }
    if remote_is_ambiguous(&repo) {
        return Err(AppAddFormRefusal::AmbiguousRemote);
    }
    if remote_carries_credentials(&repo) {
        return Err(AppAddFormRefusal::UnsafeRemote {
            repo: presentable_repo_url(&repo),
        });
    }
    if !remote_is_supported(&repo) {
        return Err(AppAddFormRefusal::UnsupportedRemote);
    }
    Ok(repo)
}

/// The in-repo source directory: option-shape gate only for the empty case
/// (empty IS the repository root, per the shared normalisation), then the
/// manifest-file refusal on the path as the render would store it — the
/// CLI's remote-only arm, ADR 0063 §Decision 4.
fn directory_field(field: &'static str, raw: &str) -> Result<String, AppAddFormRefusal> {
    let trimmed = raw.trim();
    if trimmed.starts_with('-') {
        return Err(AppAddFormRefusal::OptionShaped { field });
    }
    let path = normalise_argocd_source_path(trimmed);
    let last = path.rsplit('/').next().unwrap_or(&path);
    if let Some((stem, ext)) = last.rsplit_once('.') {
        if !stem.is_empty()
            && MANIFEST_FILE_SUFFIXES
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        {
            return Err(AppAddFormRefusal::ManifestFile { path });
        }
    }
    Ok(trimmed.to_string())
}

/// The registration proposal, derived ENTIRELY in Rust from the form: the
/// shared canonicalisation, normalisation and name derivation, and this
/// surface's own provenance mark. Every field is gated first; nothing is
/// substituted — a field the form did not usefully name refuses the form.
fn build_proposal(form: &AppAddForm) -> Result<RegistrationProposal, AppAddFormRefusal> {
    let repo_url = repository_field("repository", &form.repo_url)?;
    let revision = field_text("revision", &form.revision)?;
    let directory = directory_field("directory", &form.directory)?;
    let logical_name = identity_field("name", &form.logical_name)?;
    let project = object_name_field("project", &form.project)?;
    let namespace = identity_field("namespace", &form.namespace)?;
    let env = match &form.env {
        Some(raw) => Some(identity_field("environment", raw)?),
        None => None,
    };
    Ok(RegistrationProposal {
        argo_app_name: argo_application_name(&logical_name, env.as_deref()),
        logical_name,
        repo_url,
        target_revision: revision,
        path: directory,
        project,
        destination_namespace: namespace,
        env,
        origin: APPS_ORIGIN.to_string(),
    })
}

/// The insert→re-check window's seam (WI-1084): what runs once between the
/// held plan's insertion and its admission re-check. Production passes a
/// no-op; the narrow deterministic coverage injects the admission
/// retirement into exactly that window.
pub(crate) type WindowHook = Arc<dyn Fn() + Send + Sync>;

/// The reachability probe runs only when the operator did not opt out
/// (the CLI's `--no-ping`, typed) and only for the SAFE VALIDATED form:
/// the canonicalised `https://` URL. A non-https remote (`file://`,
/// `git://`, an scp login form) is never the argument of a child, and a
/// remote-helper or command-looking URL can never become one — whatever
/// the form, the core probe's own gate refuses to spawn for it too. A
/// REQUESTED check on a supported non-https alias is not silently
/// skipped here: the executor answers it typed
/// ([`AppAddPrepared::ProbeUnavailable`]) before any read.
fn probe_needed(form: &AppAddForm, canonical_url: &str) -> bool {
    !form.skip_git_check && canonical_url.starts_with("https://")
}

/// Hold the ready plan in the ONE operation manager: the bounded review is
/// what the page sees; what runs once, exactly once, is WI-1078's execute
/// door over the access the prepare opened — no new payload, no source URL,
/// no second operation system. The ORIGINAL admission is re-validated
/// around the insertion on both sides (see [`start_app_add_prepare_with`]):
/// a retirement that lands inside the insert window makes the just-held id
/// discarded at once, so the caller is answered cancelled and no id that no
/// longer exists is ever answered. Dismissed, cancelled, locked and quit
/// plans go the way every plan goes.
fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<RegistrationPlanPayload>,
    access: ClusterAccess,
    between_insert_and_check: &WindowHook,
) -> CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), CONFIRM_VERB)
    };
    // The held execution re-proves the ORIGINAL admission at its own entry:
    // the one id that could survive its world's close (an insert that
    // landed after the lock's hook had already run) cannot then be executed
    // — its entry finds the stamp retired and refuses, so a stale id cannot
    // be dispatched after lock→unlock however it came to still exist.
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        // The one dispatch: the plan's own payload (target, proposal, gate)
        // is the only input the door accepts, the access is the one the
        // prepare opened for exactly that target, and the typed outcome is
        // all the wire ever learns of it.
        let applied = access.app_register_execute(plan, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&applied),
        })
    });
    let view = ops.register_plan(parts, exec);
    between_insert_and_check();
    // The original admission, re-validated AFTER the insertion too: a
    // retirement (or a cancel) that landed inside the insert window means
    // the plan is held past its world — it is DISCARDED at once, and this
    // prepare ends cancelled with the wire never learning an id.
    if !reads.foreground_ticket_valid(stamp) || cancel.check().is_err() {
        ops.discard(view.op_id);
        return Err(CoreError::Cancelled);
    }
    Ok(view)
}

/// Prepare the Add wizard's registration on the named target (D.6,
/// WI-1084). Called from the SYNCHRONOUS command wrapper (as
/// [`start_app_logs`](super::start_app_logs) is): the foreground admission
/// ticket is captured here, before any operation exists, and the executor
/// — on the operation's own thread — rechecks it before anything runs and
/// again after the core's prepare, on both sides of the plan's insertion
/// (a retirement inside the insert window discards the just-held id at
/// once), and once more at the held execution's own entry, so a stale id
/// cannot be executed after lock→unlock. A lock (or quit) that retired the
/// ticket between capture and execution ends the read cancelled and holds
/// nothing; a cancel that lands mid-prepare does the same. Before ANY
/// cluster read, the user's reachability choice runs: unless
/// [`AppAddForm::skip_git_check`] is set, ONE bounded, cancellable,
/// noninteractive `git ls-remote --exit-code … HEAD` probe
/// ([`probe_reachable`]) asks the validated canonical HTTPS remote — its
/// typed refusal or unavailable answer ends the read with no cluster read
/// and no invented fact; nothing else probes, ever. The exact selected
/// target is resolved against the store as it is then
/// ([`TargetRef::named`]; a vanished one is the core's own
/// `TargetNotFound`) and [`ClusterAccess::open`] materialises its
/// kubeconfig copy, which lives exactly as long as the access — for the
/// held plan, until it is executed, dropped by dismiss/cancel/lock/quit,
/// or swept.
pub fn start_app_add_prepare(shell: &Shell, form: AppAddForm) -> Result<OpId, UiError> {
    start_app_add_prepare_with(shell, form, Arc::new(|| {}))
}

/// [`start_app_add_prepare`], the insert→re-check window's hook injected —
/// WI-1084's narrow deterministic coverage fires the admission retirement
/// inside exactly that window; production passes the no-op.
fn start_app_add_prepare_with(
    shell: &Shell,
    form: AppAddForm,
    between_insert_and_check: WindowHook,
) -> Result<OpId, UiError> {
    // The foreground admission ticket, captured synchronously (WI-813's
    // correction pass): a lock that closed — and, if it reopened, reopened —
    // between capture and execution rejects its own ticket in the executor;
    // the startup fence's exact refusal answers here.
    let stamp = shell.reads.foreground_ticket().map_err(|why| match why {
        crate::read_registry::JoinError::Refused(refused) => refused,
        crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale => {
            crate::read_commands::closed(shell)
        }
    })?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let listed = op_target.clone();
    let title = format!("Add application · {}", form.logical_name.trim());
    let executor: Executor = Box::new(move |_reporter, cancel| {
        // The captured ticket, rechecked BEFORE anything runs (the logs
        // operation's order), then the operation's own cancellation.
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        // The form's own gate FIRST: a clearly unusable field is a typed,
        // completed refusal that resolved no target, opened no access and
        // probed nothing.
        let proposal = match build_proposal(&form) {
            Ok(proposal) => proposal,
            Err(why) => {
                return completed(AppAddPrepared::Invalid { why });
            }
        };
        let ctx = context();
        cancel.check()?;
        // The user's reachability choice, BEFORE any cluster read. Unless
        // opted out, the check is REQUESTED — and a requested check is never
        // silently skipped: a supported remote the probe cannot safely take
        // (a genuine scp alias that stays non-HTTPS — the shared
        // canonicalisation already flipped `git@host:…` and `ssh://…` to
        // HTTPS, so what remains here is the scheme-less scp spelling git
        // itself accepts) answers the typed `probe_unavailable`/`unsafe_form`
        // before any Git child and before any cluster read — the same typed
        // impossibility the core probe itself answers for an unsafe form.
        // Only an explicit `skipGitCheck` bypasses the check, and even then
        // the form gate has already refused every unsupported helper, local
        // or ambiguous form: no remote-helper URL is ever probed or
        // registered either way.
        if !form.skip_git_check && !proposal.repo_url.starts_with("https://") {
            return completed(AppAddPrepared::ProbeUnavailable {
                why: source::ProbeUnavailable::UnsafeForm,
                repo: display_repo_url(&proposal.repo_url),
            });
        }
        if probe_needed(&form, &proposal.repo_url) {
            match probe_reachable(&ctx, &proposal.repo_url, source::GIT_REACH_TIMEOUT, cancel)? {
                GitProbe::Reachable => {}
                GitProbe::Unreachable => {
                    return completed(AppAddPrepared::Unreachable {
                        repo: display_repo_url(&proposal.repo_url),
                    });
                }
                GitProbe::Unavailable { why } => {
                    return completed(AppAddPrepared::ProbeUnavailable {
                        why,
                        repo: display_repo_url(&proposal.repo_url),
                    });
                }
            }
        }
        // The exact named target, against the store as it is now — never
        // the CLI's default, never substituted.
        let named = TargetRef::named(&ctx, &op_target)?;
        // Core's own open, B63's order, over an owned cleartext kubeconfig
        // copy that lives exactly as long as this access.
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        // WI-1077's prepare, verbatim: the collision GET, the confirmed-gate
        // credential list, its exact typed refusals, and the ready plan with
        // the payload bound in Rust. A cancelled, denied or unreachable read
        // is the read's own error.
        let prepared = access.app_register_prepare(proposal, form.gate, cancel)?;
        let plan = match prepared {
            RegistrationPrepared::Refused { why } => {
                return completed(AppAddPrepared::Refused { why });
            }
            RegistrationPrepared::Ready { plan } => *plan,
        };
        // Admission re-proven AFTER Core and BEFORE the plan is held (the
        // node operation's B24 shape): a lock that retired the ticket, or a
        // cancel that tripped, while the prepare reads ran holds nothing —
        // a late ready plan cannot outlive the world it was read in.
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        // Held between the SAME two admission re-checks the insertion sits
        // between: a retirement that lands inside the insert window makes
        // the just-held id discarded at once and this read cancelled.
        let view = hold_plan(
            &ops,
            &reads,
            stamp,
            cancel,
            plan,
            access,
            &between_insert_and_check,
        )?;
        completed(AppAddPrepared::Ready { plan: view })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

/// The prepared answer as the operation's terminal state: a completed typed
/// answer the page words — every arm, including every refusal, is a truth
/// about the preparation, and none of them is an error.
fn completed(prepared: AppAddPrepared) -> CoreResult<Outcome<serde_json::Value>> {
    Ok(Outcome::Completed {
        result: super::to_json(&prepared),
    })
}

#[cfg(test)]
mod form_gates {
    use apprafter_core::apps::CoverageGate;

    use super::{build_proposal, probe_needed, AppAddForm, AppAddFormRefusal};

    /// The form every happy-path assertion starts from.
    fn good() -> AppAddForm {
        AppAddForm {
            target: "prod".into(),
            repo_url: "git@git.example.com:org/web.git".into(),
            revision: " main ".into(),
            directory: "/apps/web".into(),
            logical_name: " web ".into(),
            project: "apps".into(),
            namespace: "web-prod-ns".into(),
            env: Some("prod".into()),
            gate: CoverageGate::Present,
            skip_git_check: false,
        }
    }

    #[test]
    fn the_form_is_derived_not_carried() {
        let proposal = build_proposal(&good()).unwrap();
        // The remote in its registration form (shared canonicalisation: the
        // scp form flipped, `.git` stripped), the revision and name as the
        // trimmed values, the Argo name derived from name + env, and this
        // surface's own provenance mark.
        assert_eq!(proposal.repo_url, "https://git.example.com/org/web");
        assert_eq!(proposal.target_revision, "main");
        assert_eq!(proposal.logical_name, "web");
        assert_eq!(proposal.argo_app_name, "web-prod");
        assert_eq!(proposal.destination_namespace, "web-prod-ns");
        assert_eq!(proposal.origin, super::APPS_ORIGIN);
    }

    #[test]
    fn empty_and_option_shaped_fields_are_refused_by_field() {
        let mut form = good();
        form.repo_url = "  ".into();
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::Empty {
                field: "repository"
            })
        );
        let mut form = good();
        form.revision = "-force main".into();
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::OptionShaped { field: "revision" })
        );
        let mut form = good();
        form.env = Some("-e prod".into());
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::OptionShaped {
                field: "environment"
            })
        );
    }

    #[test]
    fn a_remote_a_credential_can_hide_in_is_refused_with_the_display_fact() {
        for raw in [
            "https://user:secret@git.example.com/org/web",
            "https://git.example.com/org/web?token=abc",
            "https://git.example.com/org/web#frag",
        ] {
            let mut form = good();
            form.repo_url = raw.into();
            match build_proposal(&form) {
                Err(AppAddFormRefusal::UnsafeRemote { repo }) => {
                    assert_eq!(repo, "https://git.example.com/org/web", "{raw}");
                }
                other => panic!("{raw}: {other:?}"),
            }
        }
    }

    #[test]
    fn an_ambiguous_scheme_less_remote_is_refused_not_guessed() {
        let mut form = good();
        form.repo_url = "user:secret@host/org/repo".into();
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::AmbiguousRemote),
            "refused without echoing the credential-shaped text"
        );
        // A plain scp login form stays legitimate (git's own spelling) —
        // canonicalised by the shared helper like every other form.
        let mut form = good();
        form.repo_url = "bob@git.example.com:org/web.git".into();
        let proposal = build_proposal(&form).unwrap();
        assert_eq!(proposal.repo_url, "bob@git.example.com:org/web");
    }

    /// A remote that is not a repository this surface can register — another
    /// scheme, git's remote-helper syntax, a local or bare path, a Windows
    /// drive, a host-less https URL — is refused typed, with nothing of the
    /// rejected text echoed back; the documented valid forms (the normalised
    /// HTTPS remote and its scp/ssh input aliases) stay accepted.
    #[test]
    fn an_unsupported_form_is_refused_without_echoing_the_text() {
        for raw in [
            "file:///srv/repo",
            "git://host/org/repo",
            "ext::sh -c touch /tmp/form-pwn",
            "/srv/repo",
            "../repo",
            "not a remote at all",
            "C:/repo",
            "https://",
            "https:///org/repo",
            "https://git.example.com/org web",
        ] {
            let mut form = good();
            form.repo_url = raw.into();
            assert_eq!(
                build_proposal(&form),
                Err(AppAddFormRefusal::UnsupportedRemote),
                "{raw}"
            );
        }
        // The supported forms: the normalised HTTPS remote, the scp and ssh
        // aliases that canonicalise into it, and git's own scheme-less scp
        // spelling beside them.
        for (raw, canonical) in [
            (
                "https://git.example.com/org/web.git",
                "https://git.example.com/org/web",
            ),
            (
                "git@git.example.com:org/web.git",
                "https://git.example.com/org/web",
            ),
            (
                "ssh://git@git.example.com/org/web.git",
                "https://git.example.com/org/web",
            ),
            (
                "bob@git.example.com:org/web.git",
                "bob@git.example.com:org/web",
            ),
            ("git.example.com:org/web.git", "git.example.com:org/web"),
        ] {
            let mut form = good();
            form.repo_url = raw.into();
            match build_proposal(&form) {
                Ok(proposal) => assert_eq!(proposal.repo_url, canonical, "{raw}"),
                other => panic!("{raw}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_source_path_that_names_a_manifest_file_is_refused() {
        let mut form = good();
        form.directory = "/apps/web/Application.cue".into();
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::ManifestFile {
                path: "apps/web/Application.cue".into()
            })
        );
        // The known-table rule errs toward the recoverable failure: a path
        // whose last segment carries an unknown extension is nobody's
        // manifest — allowed through.
        let mut form = good();
        form.directory = "releases/v1.0.notes".into();
        assert!(build_proposal(&form).is_ok());
        // Empty (and `/`) are the repository root by the shared rule.
        let mut form = good();
        form.directory = "".into();
        assert!(build_proposal(&form).is_ok());
    }

    #[test]
    fn the_probe_gates_only_the_safe_form_and_the_user_choice() {
        // Omitted/false: the CLI's normal pre-flight.
        assert!(probe_needed(
            &AppAddForm {
                skip_git_check: false,
                ..good()
            },
            "https://git.example.com/org/web"
        ));
        // True: --no-ping, no git child ever.
        assert!(!probe_needed(
            &AppAddForm {
                skip_git_check: true,
                ..good()
            },
            "https://git.example.com/org/web"
        ));
        // Only the safe validated form is gated: a remote-helper URL (a
        // command in git's eyes) and every other form is never probed —
        // the canonicaliser keeps them verbatim, so the gate is what keeps
        // them off a child's argv.
        for unsafe_form in [
            "ext::sh -c touch /tmp/reach-pwn",
            "git@host:org/repo",
            "file:///srv/repo",
            "git://host/org/repo",
        ] {
            assert!(
                !probe_needed(
                    &AppAddForm {
                        skip_git_check: false,
                        ..good()
                    },
                    unsafe_form
                ),
                "{unsafe_form}"
            );
        }
    }

    #[test]
    fn a_clearly_impossible_identity_is_refused_before_anything_is_read() {
        let mut form = good();
        form.namespace = "Web_Prod".into();
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::InvalidIdentity {
                field: "namespace",
                name: "Web_Prod".into(),
            })
        );
        let mut form = good();
        form.logical_name = "web.prod".into();
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::InvalidIdentity {
                field: "name",
                name: "web.prod".into(),
            })
        );
        let mut form = good();
        form.env = Some("-prod".into());
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::OptionShaped {
                field: "environment"
            })
        );
    }

    /// The AppProject is a Kubernetes OBJECT name (an RFC 1123 subdomain — the
    /// core's own object-name rule), not a label: dotted projects are exactly as
    /// legal as hyphenated ones, and the gate refuses only what no apiserver
    /// could have given an object. Nothing beyond the actual shape — no extra
    /// restriction the CLI's `--project` and Argo CD would not have.
    #[test]
    fn the_app_project_is_an_object_name_whose_actual_shape_passes() {
        // The presets, a hyphenated custom project, and a dotted one all ride whole.
        for project in [
            "apps",
            "platform-providers",
            "checkout-dev",
            "team.checkout",
            "a",
        ] {
            let mut form = good();
            form.project = format!(" {project} ");
            assert_eq!(build_proposal(&form).unwrap().project, project, "{project}");
        }
        // The object-name boundary itself passes: 63-char segments (the label bound
        // per segment), dots between them, 253 characters in all.
        let long = format!(
            "{}.{}.{}.{}",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(61),
        );
        assert_eq!(long.len(), 253);
        let mut form = good();
        form.project = long;
        assert!(build_proposal(&form).is_ok());
        // A 64-char segment is over the label bound — refused whatever the total.
        let mut form = good();
        form.project = format!("{}.web", "a".repeat(64));
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::InvalidIdentity {
                field: "project",
                name: format!("{}.web", "a".repeat(64)),
            })
        );
        // What Kubernetes could never have named an object: refused typed, naming
        // the field, echoing the rejected value it holds. (`-proj` never gets that
        // far — the option-shape gate refuses it first.)
        let mut form = good();
        form.project = "-proj".into();
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::OptionShaped { field: "project" })
        );
        for bad in [
            "Prod",
            "checkout_dev",
            "proj-",
            ".apps",
            "apps.",
            "team..checkout",
            "team.Checkout",
        ] {
            let mut form = good();
            form.project = bad.into();
            assert_eq!(
                build_proposal(&form),
                Err(AppAddFormRefusal::InvalidIdentity {
                    field: "project",
                    name: bad.to_string(),
                }),
                "{bad}"
            );
        }
        let mut form = good();
        form.project = "a".repeat(254);
        assert_eq!(
            build_proposal(&form),
            Err(AppAddFormRefusal::InvalidIdentity {
                field: "project",
                name: "a".repeat(254),
            })
        );
    }
}

#[cfg(all(test, unix))]
mod native_tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use apprafter_core::apps::CoverageGate;
    use apprafter_core::{Context, Outcome};
    use apprafter_desktop_ipc::{OpEvent, OpId};
    use serde_json::Value;

    use super::super::start_app_add_prepare;
    use super::{AppAddForm, WindowHook};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::ops::{EventSink, SystemClock};
    use crate::settings::SettingsStore;

    /// How long a test waits for anything that must happen.
    const LONG: Duration = Duration::from_secs(20);

    /// The Add form for `web` (`web-prod`), https remote, present gate,
    /// the normal pre-flight on.
    fn form(gate: CoverageGate) -> AppAddForm {
        AppAddForm {
            target: "prod".into(),
            repo_url: "https://git.example.com/org/web.git".into(),
            revision: "main".into(),
            directory: "apps/web".into(),
            logical_name: "web".into(),
            project: "apps".into(),
            namespace: "web-prod-ns".into(),
            env: Some("prod".into()),
            gate,
            skip_git_check: false,
        }
    }

    /// The Add form with the pre-flight OFF (--no-ping's desktop word).
    fn form_without_probe(gate: CoverageGate) -> AppAddForm {
        let mut form = form(gate);
        form.skip_git_check = true;
        form
    }

    /// An event sink a test reads after the fact.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<OpEvent>>);

    impl EventSink for Recorder {
        fn send(&self, event: &OpEvent) -> bool {
            self.0.lock().unwrap().push(event.clone());
            true
        }
        fn webview(&self) -> &str {
            "test"
        }
    }

    /// Bounded readiness — a wait that outlives `LONG` is the test's failure.
    fn await_bounded(what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + LONG;
        while !ready() {
            assert!(Instant::now() < deadline, "{what} never happened");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The op's terminal event (Finished/Failed), via a subscription that
    /// replays the whole buffer and then follows it live.
    fn terminal(shell: &Shell, id: OpId, sink: &Arc<Recorder>) -> OpEvent {
        let replay = shell.ops.subscribe(id, sink.clone()).unwrap().replay;
        sink.0.lock().unwrap().splice(0..0, replay);
        await_bounded("the operation ends", || {
            let events = sink.0.lock().unwrap();
            events
                .iter()
                .any(|e| matches!(e, OpEvent::Finished { .. } | OpEvent::Failed { .. }))
        });
        sink.0
            .lock()
            .unwrap()
            .iter()
            .find(|e| matches!(e, OpEvent::Finished { .. } | OpEvent::Failed { .. }))
            .unwrap()
            .clone()
    }

    /// The completed result of a terminal `Finished` event.
    fn result_of(event: OpEvent) -> Value {
        match event {
            OpEvent::Finished {
                outcome: Outcome::Completed { result },
            } => result,
            other => panic!("not a completed end: {other:?}"),
        }
    }

    /// The held plan's OpId, read off the ready answer (`plan.opId`, a bare
    /// number — the plan holds the NEXT id after the prepare read's own).
    /// No `Deserialize` on `PlanView` — the tests read the wire shape as
    /// JSON, the same thing the page reads.
    fn op_id_of(view: &Value) -> OpId {
        OpId(view["plan"]["opId"].as_u64().expect("plan opId"))
    }

    /// An owned fixture: a temp store with the target `prod` provisioned and
    /// a kubeconfig cached in clear, an owned fake `kubectl` whose answers
    /// are `script`'s, and an unlocked shell whose tool search path is that
    /// bin dir. The script's `{run_log}` receives one line per kubectl
    /// invocation; `{counter}` is a persistent counter file; `{extra}` is
    /// where a script may leave facts (e.g. the manifest it was handed).
    struct Fixture {
        _root: cli_core::owner_only::TempDir,
        shell: Arc<Shell>,
        run_log: PathBuf,
        #[allow(dead_code)]
        counter: PathBuf,
        extra: PathBuf,
    }

    impl Fixture {
        /// [`with_script`], the kubectl script alone (a trivial fake git is
        /// on the search path for the default pre-flight).
        fn with_script(script: &str) -> Self {
            Self::with_fixture(script, Some("exit 0"))
        }

        /// An owned fixture: a temp store with the target `prod` provisioned
        /// and a kubeconfig cached in clear, an owned fake `kubectl` whose
        /// answers are `kubectl_script`'s and — when `git_behavior` is
        /// `Some` — an owned fake `git` whose preflight behaves so (`None`
        /// leaves NO git on the search path: the missing-tool case). Both
        /// append to one run log, argv verbatim, in run order. The scripts'
        /// `{run_log}` receives one line per invocation; `{counter}` is a
        /// persistent counter file; `{extra}` is where a script may leave
        /// facts (e.g. the manifest it was handed).
        fn with_fixture(kubectl_script: &str, git_behavior: Option<&str>) -> Self {
            use std::os::unix::ffi::OsStrExt;

            let root = cli_core::owner_only::temp_dir("d6-app-add-").unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let hold = bin.join("hold");
            let hold_c = std::ffi::CString::new(hold.as_os_str().as_bytes()).unwrap();
            // SAFETY: live NUL-terminated path in this test's owned directory.
            assert_eq!(unsafe { libc::mkfifo(hold_c.as_ptr(), 0o600) }, 0);
            let run_log = root.path().join("kubectl-runs.log");
            let counter = root.path().join("get-count");
            let extra = root.path().join("kubectl-seen.txt");
            let kubectl = bin.join("kubectl");
            let body = kubectl_script
                .replace("{run_log}", &run_log.display().to_string())
                .replace("{counter}", &counter.display().to_string())
                .replace("{extra}", &extra.display().to_string())
                .replace("{hold}", &hold.display().to_string());
            let body = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{run_log}'\n{body}\n",
                run_log = run_log.display()
            );
            cli_core::fsutil::testing::executable_with(&kubectl, body.as_bytes());
            // The fake `git` the pre-flight probe resolves: one log line per
            // invocation (marked `git`, so the two binaries' runs read in
            // order), then the behavior. `None` writes no git at all.
            if let Some(behavior) = git_behavior {
                let git_body = behavior
                    .replace("{run_log}", &run_log.display().to_string())
                    .replace("{counter}", &counter.display().to_string())
                    .replace("{extra}", &extra.display().to_string())
                    .replace("{hold}", &hold.display().to_string());
                let git_body = format!(
                    "#!/bin/sh\nprintf 'git %s\\n' \"$*\" >> '{run_log}'\n{git_body}\n",
                    run_log = run_log.display()
                );
                let git = bin.join("git");
                cli_core::fsutil::testing::executable_with(&git, git_body.as_bytes());
            }
            // The kubectl child runs with the tool search path as its PATH —
            // exactly this bin dir — so the scripts' few utilities are linked
            // in beside the fake kubectl itself, resolved from THIS test
            // process's own PATH (every core tool child sees only the fixture
            // PATH, never the ambient one). Best-effort: a script that needs
            // an unresolvable utility fails loudly in its own test.
            // Resolve the utilities without reading process env via AllowListEnv (core_guard G3).
            for name in ["sleep", "cat", "grep", "tr", "head"] {
                if let Ok(out) = std::process::Command::new("/bin/sh")
                    .args(["-c", r#"command -v "$1""#, "sh", name])
                    .output()
                {
                    let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let found = std::path::Path::new(&resolved);
                    if !resolved.is_empty() && found.is_file() {
                        let _ = std::os::unix::fs::symlink(found, bin.join(name));
                    }
                }
            }

            let context = Context::for_desktop(root.path().join("store"), "http://127.0.0.1:9")
                .with_home_dir(Some(root.path().join("home")))
                .with_request_timeout(Duration::from_secs(60));
            cli_core::save_target(
                &context.store(),
                &cli_core::Target {
                    name: "prod".into(),
                    config: cli_core::TargetConfig {
                        provider: "hetzner-cloud".into(),
                        ..Default::default()
                    },
                    credentials: cli_core::TargetCredentials::default(),
                },
            )
            .unwrap();
            // The target's provisioned state, its kubeconfig cached IN CLEAR:
            // the files store opens it with no key, and the kube half answers
            // through the owned kubectl. Nothing here touches a host store or
            // a host credential.
            let state = root.path().join("store/state/prod/.apprafter");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(
                state.join("state.json"),
                r#"{"hetzner_cloud":{"server_id":42,"server_name":"prod-node","kubeconfig_yaml":"apiVersion: v1\nkind: Config\nclusters:\n- name: c\n  cluster:\n    server: http://127.0.0.1:9\nusers:\n- name: u\n  user:\n    token: t\ncontexts:\n- name: c\n  context:\n    cluster: c\n    user: u\ncurrent-context: c\n"}}"#,
            )
            .unwrap();
            let settings = SettingsStore::load(root.path(), &SystemClock);
            settings
                .set(apprafter_desktop_ipc::Settings {
                    lock_on_start: false,
                    ..apprafter_desktop_ipc::Settings::default()
                })
                .unwrap();
            let shell = Shell::new_with(
                settings,
                Arc::new(FakeAuthenticator::new()),
                Arc::new(SystemClock),
                context,
                ToolSearchPath::known(bin.into_os_string(), apprafter_core::PathSource::Explicit),
                false,
                // The live-read fence's test seam (as the node-contact
                // fixture uses): this owned sandbox store passes, so the
                // foreground admission opens without APPRAFTER_SANDBOX.
                ShellExtras {
                    live_read_permission: Some(Ok(())),
                    ..ShellExtras::default()
                },
                |_| {},
            );
            Fixture {
                _root: root,
                shell,
                run_log,
                counter,
                extra,
            }
        }

        /// Every kubectl invocation so far, one line each.
        fn runs(&self) -> Vec<String> {
            std::fs::read_to_string(&self.run_log)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        /// Wait until the fixture's kubectl has run at least `n` times.
        fn await_runs(&self, n: usize) {
            await_bounded("kubectl runs", || self.runs().len() >= n);
        }

        /// Whether any kubectl call carried `needle` in its argv.
        fn ran(&self, needle: &str) -> bool {
            self.runs().iter().any(|line| line.contains(needle))
        }
    }

    /// The collision GET answers NotFound and the credential list (when the
    /// gate asks) answers EMPTY — nothing covers the repo, so a confirmed
    /// gate refuses `coverage_uncovered`. No default arm: a script that
    /// adds its own create arm is never swallowed by a catch-all exit.
    const NO_COLLISION: &str = r#"case "$*" in
      *get\ application.argoproj.io*)
        echo "Error from server (NotFound): applications.argoproj.io \"web-prod\" not found" >&2
        exit 1 ;;
      *get\ sourcecredential*) echo '{"items": []}' ;;
    esac"#;

    /// [`NO_COLLISION`], but the cluster holds a VALIDATED credential whose
    /// prefix covers this repo — the confirmed gate admits.
    const COVERED: &str = r#"case "$*" in
      *get\ application.argoproj.io*)
        echo "Error from server (NotFound): applications.argoproj.io \"web-prod\" not found" >&2
        exit 1 ;;
      *get\ sourcecredential*)
        echo '{"items":[{"metadata":{"name":"cred"},"spec":{"git":{"repoPrefixes":["git.example.com/org/"]}},"status":{"conditions":[{"type":"GitValid","status":"True"}]}}]}' ;;
    esac"#;

    /// The ready answer, asserted to be the BOUNDED review of the derived
    /// registration over the exact target — the wire shape the page reads,
    /// as JSON. `PlanView` has no `Deserialize` and gains none for a test.
    fn prepared_view(fx: &Fixture, id: OpId, sink: &Arc<Recorder>) -> Value {
        let view = result_of(terminal(&fx.shell, id, sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let plan = &view["plan"];
        assert_eq!(plan["class"], "bounded", "{view}");
        assert_eq!(plan["title"], "Register Argo CD Application 'web-prod'");
        assert_eq!(plan["target"], "prod", "{view}");
        assert_eq!(plan["gesture"], "none", "{view}");
        assert!(plan["opId"].as_u64().unwrap() > 0, "{view}");
        let rows: Vec<&str> = plan["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["detail"].as_str())
            .collect();
        assert!(
            rows.contains(&"repository: git.example.com/org/web"),
            "{rows:?}"
        );
        assert!(rows.contains(&"path: apps/web"), "{rows:?}");
        assert!(rows.contains(&"environment: prod"), "{rows:?}");
        assert!(plan["expiresAtMs"].as_u64().unwrap() > 0, "{view}");
        view
    }

    /// Preparing over actual Core holds the BOUNDED review of the exact
    /// target's plan: the typed ready answer, the review's own rows, the
    /// two reads the confirmed gate names — and no create before any
    /// confirmation (AC 1).
    #[test]
    fn preparing_holds_the_bounded_review_over_the_exact_target() {
        let fx = Fixture::with_script(COVERED);
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Confirmed)).unwrap();
        let view = prepared_view(&fx, id, &sink);
        // The held plan answers with its OWN id — the next one the manager
        // gave it, never the prepare read's id.
        assert!(op_id_of(&view).0 != id.0, "the plan holds its own id");
        // The default pre-flight ran first: ONE git child, then exactly the
        // two reads the gate names, in order — git before any cluster read.
        let runs = fx.runs();
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert_eq!(
            runs.iter().filter(|line| line.starts_with("git ")).count(),
            1,
            "{runs:?}"
        );
        let git_at = runs
            .iter()
            .position(|line| line.starts_with("git "))
            .unwrap();
        let kube_at = runs
            .iter()
            .position(|line| line.contains("get application.argoproj.io"))
            .unwrap();
        assert!(git_at < kube_at, "{runs:?}");
        assert!(fx.ran("get sourcecredential"), "{runs:?}");
        assert!(!fx.ran("create"), "{runs:?}");
    }

    /// Only the normal op_execute, given the held OpId, dispatches; ONE
    /// dispatch answers the typed `created` with the manifest's derived
    /// provenance and Argo name; a second dispatch is `plan_not_found`
    /// (AC 2).
    #[test]
    fn op_execute_dispatches_once_and_answers_created() {
        let fx = Fixture::with_script(&format!(
            "{NO_COLLISION}\ncase \"$*\" in\n  *create*)\n    f=$(printf '%s' \"$*\" | tr ' ' '\\n' | grep -- '^/.*\\.json$' | head -n1)\n    {{\n      grep -o '\"apprafter.io/source\": \"desktop\"' \"$f\"\n      grep -o '\"name\": \"web-prod\"' \"$f\" | head -n1\n    }} > \"{{extra}}\"\n    exit 0 ;;\nesac"
        ));
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["applied"], "created", "{result}");
        assert_eq!(result["name"], "web-prod", "{result}");
        // The registration was derived, not carried: the manifest the write
        // handed kubectl named THIS client as its provenance and the derived
        // Argo name — facts that never crossed the wire.
        let seen = std::fs::read_to_string(&fx.extra).unwrap();
        assert_eq!(seen.lines().count(), 2, "{seen}");
        assert!(
            seen.contains("\"apprafter.io/source\": \"desktop\""),
            "{seen}"
        );
        assert!(seen.contains("\"name\": \"web-prod\""), "{seen}");
        // One dispatch: the plan was spent; a second execute is refused.
        let again = fx.shell.execute(op_id, Arc::new(Recorder::default()));
        assert!(
            matches!(&again,
                Err(crate::errors::DesktopError::PlanNotFound { op_id: again_id }) if again_id.0 == op_id.0),
            "{again:?}"
        );
    }

    /// A name that raced in after the prepare is refused at the write's
    /// door (the typed `refused` outcome), and no create is ever dispatched
    /// (AC 2). The GET answer flips between the prepare and the recheck.
    #[test]
    fn a_name_taken_at_the_write_s_door_is_refused_without_creating() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *create*)
                echo "UNREACHABLE" > "{extra}"
                exit 0 ;;
              *get\ application.argoproj.io*)
                n=$(cat "{counter}" 2>/dev/null || echo 0)
                n=$((n+1))
                echo "$n" > "{counter}"
                if [ "$n" -ge 2 ]; then
                  echo '{"kind":"Application","metadata":{"name":"web-prod","namespace":"argocd"}}'
                else
                  echo "Error from server (NotFound): applications.argoproj.io \"web-prod\" not found" >&2
                  exit 1
                fi ;;
              *get\ sourcecredential*)
                echo '{"items":[{"metadata":{"name":"cred"},"spec":{"git":{"repoPrefixes":["git.example.com/org/"]}},"status":{"conditions":[{"type":"GitValid","status":"True"}]}}]}' ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Confirmed)).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["applied"], "refused", "{result}");
        assert_eq!(result["why"]["why"], "name_taken", "{result}");
        assert_eq!(result["why"]["name"], "web-prod", "{result}");
        assert!(!fx.extra.exists(), "no create was dispatched");
    }

    /// An already-registered name refuses at the PREPARE — the exact typed
    /// WI-1077 refusal, no credential read after the collision, no create,
    /// no plan held (AC 1).
    #[test]
    fn an_already_registered_name_refuses_the_prepare_typedly() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io*)
                echo '{"kind":"Application","metadata":{"name":"web-prod","namespace":"argocd"}}' ;;
              *get\ sourcecredential*) echo '{"items": []}' ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Confirmed)).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(result["why"]["why"], "name_taken", "{result}");
        assert_eq!(result["why"]["name"], "web-prod", "{result}");
        // The pre-flight ran first; no credential read follows a collision;
        // no create either.
        let runs = fx.runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(!fx.ran("sourcecredential"), "{runs:?}");
    }

    /// The confirmed gate's exact typed refusal for an uncovered private
    /// repo, with the display fact on it (WI-1077 verbatim; AC 1).
    #[test]
    fn the_confirmed_gate_refuses_an_uncovered_repo_typedly() {
        let fx = Fixture::with_script(NO_COLLISION);
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Confirmed)).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(result["why"]["why"], "coverage_uncovered", "{result}");
        assert_eq!(result["why"]["repo"], "git.example.com/org/web");
    }

    /// Dismiss (`discard`) and cancel invalidate the held execution, and a
    /// locked start is refused before any operation exists (AC 1).
    #[test]
    fn dismiss_cancel_and_a_locked_start_invalidate_the_held_execution() {
        let fx = Fixture::with_script(NO_COLLISION);
        // Dismissed: the sheet closed without confirming.
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default())));
        fx.shell.ops.discard(op_id);
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        // Cancelled: the owner said no. (A fresh sink per phase: the reads'
        // replays must not mix, or the first phase's ready answer would be
        // read again.)
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default())));
        fx.shell.ops.cancel(op_id).unwrap();
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        // A locked app starts no prepare at all.
        fx.shell.lock_now();
        let refused = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap_err();
        assert_eq!(
            refused.code.as_deref(),
            Some("apprafter::desktop::locked"),
            "{refused:?}"
        );
    }

    /// A lock while the prepare runs ends the read cancelled and holds no
    /// plan: a late ready answer cannot outlive the lock, because the plan
    /// is only held while the prepare's own admission still stands (AC 1).
    #[test]
    fn a_lock_while_preparing_holds_no_plan() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io*) read _ < '{hold}' ;;
              *get\ sourcecredential*) echo '{"items": []}' ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Confirmed)).unwrap();
        fx.await_runs(1);
        fx.shell.lock_now();
        let event = terminal(&fx.shell, id, &sink);
        assert!(
            matches!(
                &event,
                OpEvent::Finished {
                    outcome: Outcome::Cancelled { .. }
                }
            ),
            "{event:?}"
        );
        // The read stopped at (or just after) the pre-flight: no credential
        // read ran, no create ever could. The cancel may land before the
        // collision GET spawns, so only the ceiling is pinned.
        let runs = fx.runs();
        assert!(runs.len() <= 2, "{runs:?}");
        assert!(!fx.ran("sourcecredential"), "{runs:?}");
    }

    /// A cancel that lands AFTER the write was dispatched answers the
    /// truthful `unknown` — dispatched, no verdict, no retry — and the
    /// operation ends COMPLETED with it, never falsely cancelled: a child
    /// that already answered keeps its answer (AC 2, the uncertain arm; the
    /// known arms are the `created` and `refused` tests above).
    #[test]
    fn a_cancel_after_dispatch_answers_unknown_and_never_retries() {
        let fx = Fixture::with_script(&format!(
            "{NO_COLLISION}\ncase \"$*\" in\n  *create*) read _ < '{{hold}}'; exit 0 ;;\nesac"
        ));
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &sink));
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        fx.await_runs(4); // the preflight, prepare GET, the write-door recheck GET, the create
        fx.shell.ops.cancel(op_id).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["applied"], "unknown", "{result}");
        assert_eq!(result["name"], "web-prod", "{result}");
        // No retry: the write ran once, and that is all it will ever do.
        let runs = fx.runs();
        assert_eq!(runs.len(), 4, "{runs:?}");
        assert_eq!(
            runs.iter().filter(|line| line.contains("create")).count(),
            1,
            "{runs:?}"
        );
    }

    /// Privacy: the wire never learns the kubeconfig, the store path or the
    /// state body — the events carry only the typed review, the typed
    /// outcomes and the target's NAME (AC 1/2, scoped secrets).
    #[test]
    fn the_wire_shows_no_kubeconfig_and_no_store_path() {
        let fx = Fixture::with_script(NO_COLLISION);
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let _ = terminal(&fx.shell, op_id, &run_sink);
        let mut text = String::new();
        for event in sink
            .0
            .lock()
            .unwrap()
            .iter()
            .chain(run_sink.0.lock().unwrap().iter())
        {
            text.push_str(&format!("{event:?}\n"));
        }
        assert!(!text.contains("kubeconfig"), "{text}");
        assert!(!text.contains("state.json"), "{text}");
        assert!(!text.contains("server_id"), "{text}");
        assert!(!text.contains("prod-node"), "{text}");
    }

    /// The default pre-flight pins: exactly ONE git child, and it runs
    /// BEFORE any cluster read; the prepare then proceeds normally.
    #[test]
    fn the_default_preflight_runs_one_git_child_before_any_cluster_read() {
        let fx = Fixture::with_script(NO_COLLISION);
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let view = prepared_view(&fx, id, &sink);
        assert_eq!(view["prepare"], "ready");
        let runs = fx.runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        let git_at = runs
            .iter()
            .position(|line| line.starts_with("git "))
            .unwrap();
        let kube_at = runs
            .iter()
            .position(|line| line.contains("get application.argoproj.io"))
            .unwrap();
        assert!(git_at < kube_at, "{runs:?}");
    }

    /// The pre-flight's typed refusal: the remote did not answer, NO
    /// cluster read follows, and nothing the child printed crosses the
    /// wire — the repo appears only as the display fact.
    #[test]
    fn an_unreachable_remote_refuses_before_any_cluster_read() {
        let fx = Fixture::with_fixture(
            NO_COLLISION,
            Some("echo 'fatal: REACH-STDERR-MARKER' >&2\nexit 128"),
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "unreachable", "{result}");
        assert_eq!(result["repo"], "git.example.com/org/web", "{result}");
        // Refused at the pre-flight: zero cluster reads.
        assert!(!fx.ran("get application.argoproj.io"), "{:?}", fx.runs());
        assert!(!fx.ran("sourcecredential"), "{:?}", fx.runs());
        // And the child's own words never crossed.
        let mut text = String::new();
        for event in sink.0.lock().unwrap().iter() {
            text.push_str(&format!("{event:?}\n"));
        }
        assert!(!text.contains("REACH-STDERR-MARKER"), "{text}");
    }

    /// The user's opt-out (--no-ping's desktop word): zero git children,
    /// even with a remote that would have refused; the prepare proceeds.
    #[test]
    fn skip_git_check_runs_zero_git_children() {
        let fx = Fixture::with_fixture(NO_COLLISION, Some("exit 3"));
        let sink = Arc::new(Recorder::default());
        let id =
            start_app_add_prepare(&fx.shell, form_without_probe(CoverageGate::Present)).unwrap();
        let view = prepared_view(&fx, id, &sink);
        assert_eq!(view["prepare"], "ready");
        let runs = fx.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(!fx.ran("ls-remote"), "{runs:?}");
        assert!(fx.ran("get application.argoproj.io"), "{runs:?}");
    }

    /// A REQUESTED reachability check is never silently skipped for a
    /// supported remote the probe cannot safely take: a genuine scp alias
    /// that stays non-HTTPS (`bob@host:org/web` — the canonicaliser already
    /// flipped the `git@` and `ssh://` aliases to HTTPS) answers the typed
    /// `probe_unavailable`/`unsafe_form` before any Git child and before
    /// any cluster read — the runs log holds NOTHING — and nothing is held.
    /// Only an explicit skip may bypass the check; the form's words appear
    /// nowhere on the wire.
    #[test]
    fn a_requested_check_on_a_non_https_scp_alias_answers_probe_unavailable_before_any_cluster_read(
    ) {
        let fx = Fixture::with_fixture(NO_COLLISION, Some("exit 0"));
        let sink = Arc::new(Recorder::default());
        // The DEFAULT form: skip_git_check stays false — the check is asked for.
        let mut form = form(CoverageGate::Present);
        form.repo_url = "bob@git.example.com:org/web.git".into();
        let id = start_app_add_prepare(&fx.shell, form).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "probe_unavailable", "{result}");
        assert_eq!(result["why"], "unsafe_form", "{result}");
        // The display fact: the login cut, the remote still named.
        assert_eq!(result["repo"], "git.example.com:org/web", "{result}");
        // Zero children of either kind: no git probe, no kubectl — the typed
        // answer landed before the target was even resolved, and no plan
        // exists behind it.
        assert_eq!(fx.runs(), Vec::<String>::new(), "{:?}", fx.runs());
        let text = format!("{result}");
        assert!(
            !text.contains("bob@"),
            "the login never crosses the wire: {text}"
        );
    }

    /// The FORM gate is the source-side gate the bridge exposure requires:
    /// a remote no cluster Application may carry (`file://`, a remote helper,
    /// a bare path) is refused typed BEFORE any Git or cluster action — zero
    /// children of either kind — even with the reachability choice set to
    /// skip, and even before the target is resolved. The refusal names its
    /// shape and never echoes the rejected text.
    #[test]
    fn an_unsupported_remote_is_refused_before_any_git_or_cluster_action_even_skipped() {
        for raw in [
            "file:///srv/repo",
            "ext::sh -c touch /tmp/reach-pwn",
            "/srv/repo",
        ] {
            let fx = Fixture::with_fixture(NO_COLLISION, Some("exit 0"));
            let sink = Arc::new(Recorder::default());
            let mut form = form_without_probe(CoverageGate::Present);
            form.repo_url = raw.into();
            let id = start_app_add_prepare(&fx.shell, form).unwrap();
            let result = result_of(terminal(&fx.shell, id, &sink));
            assert_eq!(result["prepare"], "invalid", "{raw}: {result}");
            assert_eq!(result["why"]["why"], "unsupported_remote", "{result}");
            // Reflected back: nothing but the typed shape. The raw text, its
            // scheme and its command body appear nowhere on the wire.
            let text = format!("{result}");
            assert!(!text.contains(raw), "{text}");
            // Zero children: no git probe, no kubectl — the gate ran before
            // the target was even resolved.
            assert_eq!(fx.runs(), Vec::<String>::new(), "{raw}");
        }
    }

    /// No git on the tool search path: the probe's typed unavailable
    /// answer, zero cluster reads — a different truth from a refusal.
    #[test]
    fn a_missing_git_answers_unavailable_before_any_cluster_read() {
        let fx = Fixture::with_fixture(NO_COLLISION, None);
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "probe_unavailable", "{result}");
        assert_eq!(result["why"], "no_git", "{result}");
        assert_eq!(result["repo"], "git.example.com/org/web", "{result}");
        assert!(!fx.ran("get application.argoproj.io"), "{:?}", fx.runs());
    }

    /// The insert→re-check window, closed deterministically: the
    /// admission retirement is injected INSIDE the window (between the
    /// plan's insertion and its post-insert re-check), and the just-held id
    /// is discarded — the read ends cancelled, the wire never learns an id,
    /// and no cluster write could ever follow.
    #[test]
    fn a_retirement_inside_the_insert_window_discards_the_held_id() {
        let fx = Fixture::with_script(NO_COLLISION);
        let reads = Arc::clone(&fx.shell.reads);
        let hook: WindowHook = Arc::new(move || reads.close_foreground());
        let id = super::start_app_add_prepare_with(&fx.shell, form(CoverageGate::Present), hook)
            .unwrap();
        let event = terminal(&fx.shell, id, &Arc::new(Recorder::default()));
        assert!(
            matches!(
                &event,
                OpEvent::Finished {
                    outcome: Outcome::Cancelled { .. }
                }
            ),
            "{event:?}"
        );
        // Held and discarded inside the window: nothing ran beyond the
        // pre-flight and the collision GET, so no write was ever possible.
        let runs = fx.runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(!fx.ran("create"), "{runs:?}");
    }

    /// The held execution's own entry re-proves the ORIGINAL admission: an
    /// id that survived its world's close (the registry half of a lock,
    /// fired after the insert) cannot be dispatched after lock→unlock —
    /// its entry finds the stamp retired and ends the operation cancelled
    /// before the write door is ever reached.
    #[test]
    fn a_stale_held_plan_cannot_be_executed_after_its_world_closed() {
        let fx = Fixture::with_script(NO_COLLISION);
        let sink = Arc::new(Recorder::default());
        let id = start_app_add_prepare(&fx.shell, form(CoverageGate::Present)).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &sink));
        // The registry half of a lock — the stamp retires, the manager's
        // plan survives (no lock hook fired): the orphan-insert shape.
        fx.shell.reads.close_foreground();
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let event = terminal(&fx.shell, op_id, &run_sink);
        assert!(
            matches!(
                &event,
                OpEvent::Finished {
                    outcome: Outcome::Cancelled { .. }
                }
            ),
            "{event:?}"
        );
        // The entry recheck refused BEFORE the write door: nothing beyond
        // the pre-flight and the collision GET ever ran.
        let runs = fx.runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(!fx.ran("create"), "{runs:?}");
    }
}
