// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1165 — the concrete remedy for missing repository coverage, as the ONE shared
//! copy of the provider-specific setup facts. When a private `https` repo has no
//! confirmed or matching [`super::coverage`] credential, both surfaces must do more
//! than name the gap: the CLI's confirmed-gate refusal and post-registration notice,
//! and the desktop twin's notice, all carry WHAT to do — the provider's own
//! safe PAT-creation location, the read access the token needs, the suggested
//! credential name and org-level URL prefix, or the pointed documentation and the
//! supported command shape for a provider this table does not know.
//!
//! The facts are typed and derived here, from the repo URL alone — no cluster read,
//! no spawn, no network, no words (the roll-up's rule B5: what a surface SAYS stays
//! with the surface). The derivation never echoes the remote back: a credential-
//! bearing, query-carrying or fragment-carrying URL yields NO setup rather than a
//! prefix that embeds a login — the same conservative shape the advert probe's
//! safe-form policy ([`super::probe`]) holds. What survives is the operator's own
//! host/org fact: a DNS name they typed, an org level they own, and a provider page's
//! public address. No token is ever asked for or carried — the setup tells the
//! operator what to create and where, and the supported command takes the token in
//! the operator's own terminal.

use serde::{Deserialize, Serialize};

/// The stable operator guide the remedy points at when the provider is unknown (and
/// beside every concrete setup): the private-repos page holds the per-provider token
/// scopes, the classic-PAT rule for GHCR and the verify/rotate walkthrough. One
/// constant, so the CLI's words and the docs never drift apart.
pub const PRIVATE_REPO_DOCS: &str =
    "https://docs.apprafter.dev/dev-guide/private-repos-and-registries/";

/// The concrete, provider-specific credential setup a missing-coverage remedy names
/// (WI-1165): what to create, where to create it, what it must be able to read, and
/// the exact prefix to register it under. Plain serialisable facts — the only shapes
/// that cross a wire — never a token, never the raw repo URL (a credential-bearing or
/// query/fragment-carrying remote yields no setup at all, see [`coverage_setup`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RegistrationCoverageSetup {
    /// The suggested `SourceCredential` name (DNS-1123): `<provider>-<org>`, e.g.
    /// `github-procvue` — the name the supported command is pre-filled with.
    pub suggested_name: String,
    /// The org-level URL prefix to register (`https://github.com/ProcVue`): one
    /// credential covers every repo in the org, so one PAT serves the whole org's
    /// registrations. The prefix is the operator's own host/org fact — never the
    /// repo path, never a login.
    pub url_prefix: String,
    /// The provider's own PAT-creation page, pre-filled where the provider allows it
    /// (GitHub and GitLab.com today). `None` for a provider this table does not know:
    /// the remedy then names the supported command and points at
    /// [`PRIVATE_REPO_DOCS`] instead of guessing a page.
    pub pat_creation_url: Option<String>,
    /// The read access the token needs, in the provider's own scope names —
    /// `repo` + `read:packages` on GitHub (code read; image pull when the CI
    /// publishes to the same provider), `read_repository` + `read_registry` on
    /// GitLab. Empty for an unknown provider: nothing is guessed.
    pub read_scopes: Vec<String>,
}

/// The provider-specific setup for a repo URL, or `None` when no setup can be named:
/// a non-`https` remote (SSH keys are a different credential shape this crate never
/// guesses), a URL without a host/org pair, or a form that could carry a credential
/// (userinfo, query, fragment) — no setup is derived FROM a login, so none can embed
/// one. Pure; the same derivation the CLI has run since walk-fix #2, moved here so
/// the CLI's refusal/notice and the desktop's notice cannot drift.
pub fn coverage_setup(repo_url: &str) -> Option<RegistrationCoverageSetup> {
    // Only an https remote gets a PAT setup — a git@/ssh:// shape uses SSH keys,
    // and this table does not guess their credential entry.
    let rest = repo_url.strip_prefix("https://")?;
    // A query or fragment would trail into nothing usable and marks a form the
    // probe policy already treats as unsafe; refuse rather than carve around it.
    if rest.contains(['?', '#']) {
        return None;
    }
    let mut iter = rest.split('/');
    let host = iter.next()?;
    let org = iter.next()?;
    if host.is_empty() || org.is_empty() {
        return None;
    }
    // Userinfo in the authority is a credential: the prefix built from it would
    // embed the login into the operator's suggested command and the GUI. No setup
    // is derived from a credential-bearing form.
    if host.contains('@') {
        return None;
    }

    let url_prefix = format!("https://{host}/{org}");
    let host_slug = host.split('.').next().unwrap_or(host).to_ascii_lowercase();
    let org_slug = org.to_ascii_lowercase();
    let suggested_name = format!("{host_slug}-{org_slug}");

    let (pat_creation_url, read_scopes) = match host {
        "github.com" => (
            Some(format!(
                "https://github.com/settings/tokens/new\
                 ?scopes=repo,read:packages\
                 &description=AppRafter%20{org_slug}",
            )),
            vec!["repo".to_string(), "read:packages".to_string()],
        ),
        "gitlab.com" => (
            Some(format!(
                "https://gitlab.com/-/user_settings/personal_access_tokens\
                 ?name=AppRafter+{org_slug}\
                 &scopes=read_repository,read_registry",
            )),
            vec!["read_repository".to_string(), "read_registry".to_string()],
        ),
        // Self-hosted Gitea / Forgejo / anything else: the name and prefix are
        // still the operator's own facts; the PAT page and the scopes are not
        // known, so none is invented — the remedy points at the docs.
        _ => (None, Vec::new()),
    };

    Some(RegistrationCoverageSetup {
        suggested_name,
        url_prefix,
        pat_creation_url,
        read_scopes,
    })
}

#[cfg(test)]
mod tests {
    use super::{coverage_setup, PRIVATE_REPO_DOCS};

    /// The exact byte shapes the CLI has pinned since walk-fix #2, now derived once:
    /// org-level prefix, kebab name, the provider's pre-filled PAT page and the read
    /// scopes the token needs.
    #[test]
    fn a_github_repo_yields_the_prefilled_pat_page_and_read_scopes() {
        let s = coverage_setup("https://github.com/ProcVue/landing").expect("github setup");
        assert_eq!(s.suggested_name, "github-procvue");
        assert_eq!(s.url_prefix, "https://github.com/ProcVue");
        let pat = s.pat_creation_url.expect("github PAT page");
        assert_eq!(
            pat,
            "https://github.com/settings/tokens/new?scopes=repo,read:packages&description=AppRafter%20procvue"
        );
        assert_eq!(s.read_scopes, ["repo", "read:packages"]);
    }

    #[test]
    fn a_gitlab_repo_yields_its_own_pat_page_and_read_scopes() {
        let s = coverage_setup("https://gitlab.com/acme/app").expect("gitlab setup");
        assert_eq!(s.suggested_name, "gitlab-acme");
        assert_eq!(s.url_prefix, "https://gitlab.com/acme");
        let pat = s.pat_creation_url.expect("gitlab PAT page");
        assert_eq!(
            pat,
            "https://gitlab.com/-/user_settings/personal_access_tokens?name=AppRafter+acme&scopes=read_repository,read_registry"
        );
        assert_eq!(s.read_scopes, ["read_repository", "read_registry"]);
    }

    /// An unknown provider keeps the operator's own name and prefix — and invents
    /// neither a PAT page nor scopes; the remedy points at [`PRIVATE_REPO_DOCS`].
    #[test]
    fn an_unknown_provider_keeps_name_and_prefix_and_invents_nothing() {
        let s = coverage_setup("https://gitea.example.com/team/app").expect("gitea setup");
        assert_eq!(s.suggested_name, "gitea-team");
        assert_eq!(s.url_prefix, "https://gitea.example.com/team");
        assert_eq!(s.pat_creation_url, None);
        assert!(s.read_scopes.is_empty(), "{:?}", s.read_scopes);
        assert!(PRIVATE_REPO_DOCS.starts_with("https://docs.apprafter.dev/"));
    }

    /// The forms that yield NO setup: non-https (SSH's credential shape is never
    /// guessed), no host/org pair, and every shape that could carry a credential —
    /// a login in the authority, a query or a fragment. None of these can embed a
    /// login, a token or transport text into a suggested prefix, because none of
    /// them yields a prefix at all.
    #[test]
    fn credential_bearing_and_unusable_forms_yield_no_setup() {
        for url in [
            "git@github.com:foo/bar",
            "ssh://git@github.com/foo/bar",
            "https://github.com",
            "https://github.com/",
            "https://",
            // Userinfo: deriving a prefix would embed the login into the command.
            "https://operator:hush-token@github.com/foo/bar",
            "https://git@github.com/foo/bar",
            // Query or fragment: the same unsafe family the probe refuses.
            "https://github.com/foo/bar?ref=main",
            "https://github.com/foo/bar#readme",
        ] {
            assert_eq!(coverage_setup(url), None, "{url} yielded a setup");
        }
    }
}
