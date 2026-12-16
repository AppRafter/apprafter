// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The private-source credential coverage policy (1.79c S5 / ADR 0039), moved here from
//! `platform-cli`'s `commands::repo_creds` (WI-1077) so the CLI's `app add` and the
//! desktop twin's registration prepare ([`super::prepare`]) read ONE copy of the prefix
//! and GitValid rules — never a second interpretation. Pure predicates over a
//! `SourceCredential`'s typed shape: no kubectl, no cluster, no spawn, no printing.
//!
//! What moved: the prefix normalisation, the prefix-coverage match and the GitValid
//! condition check, plus the two whole-fleet predicates built on them — unchanged in
//! meaning; the CLI's own tests (`commands::repo_creds::tests`) still run, over thin
//! delegates to these functions. What did NOT move: the CLI's words, its wizard and
//! everything that spawns — the roll-up's rule B5.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The namespace SourceCredentials and their sealed material live in — the same
/// `apprafter-system` the platform stack is deployed into (1.79c / ADR 0039). One
/// constant, borrowed from the platform stack's own namespace fact.
pub const SOURCECRED_NAMESPACE: &str = crate::platform::NAMESPACE;

/// Credential coverage gate for a registration (1.79c S5 / ADR 0039) — the CLI's
/// `--coverage-gate`, typed for the second client. Advisory by default, strict on
/// opt-in; the default is the CLI's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CoverageGate {
    /// Never blocks a registration on credentials. (The CLI's post-registration warn
    /// stays the CLI's own surface.)
    #[default]
    Present,
    /// Pre-flight block of a private (`https`) repo unless a `SourceCredential` whose
    /// status reports `GitValid=True` covers it — fail-fast for clusters whose operator
    /// has egress to validate.
    Confirmed,
}

/// Normalise a `spec.git.repoPrefixes` entry into the scheme-ful comparison form:
/// prefixes are stored scheme-less (`"github.com/myorg/"`), Argo CD's
/// `spec.source.repoURL` is not — the comparison adds `https://` and drops the trailing
/// slash so `starts_with` can match. A prefix that already carries a scheme keeps it
/// (self-hosted `http://` or `ssh://` remotes must not be rewritten to https).
pub fn normalize_repo_url(prefix: &str) -> String {
    let with_scheme = if prefix.contains("://") {
        prefix.to_string()
    } else {
        format!("https://{prefix}")
    };
    with_scheme.trim_end_matches('/').to_string()
}

/// A credential's declared git repo prefixes (`spec.git.repoPrefixes`), in stored
/// order. Non-string entries are ignored; a credential without the block has none.
pub fn repo_prefixes_of(cred: &Value) -> Vec<String> {
    cred.pointer("/spec/git/repoPrefixes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Shared prefix-coverage predicate for one credential: does any of its declared repo
/// prefixes cover `repo_url`?
pub fn credential_prefix_covers(cred: &Value, repo_url: &str) -> bool {
    repo_prefixes_of(cred)
        .iter()
        .any(|p| repo_url.starts_with(&normalize_repo_url(p)))
}

/// Is the credential's `status.conditions[type=GitValid].status` == "True"? Absent
/// conditions, an absent GitValid entry and any other status are all "not validated" —
/// the operator's unverified state, never guessed into `True`.
pub fn git_valid_is_true(cred: &Value) -> bool {
    cred.pointer("/status/conditions")
        .and_then(Value::as_array)
        .map(|conds| {
            conds.iter().any(|c| {
                c.get("type").and_then(Value::as_str) == Some("GitValid")
                    && c.get("status").and_then(Value::as_str) == Some("True")
            })
        })
        .unwrap_or(false)
}

/// Does any SourceCredential's declared repo prefix cover `repo_url`? The PRESENT
/// half of the coverage policy (used by the CLI's post-registration warn and by
/// [`super::prepare`]'s distinct unverified verdict). Pure — tested without a cluster.
pub fn any_credential_covers(creds: &[Value], repo_url: &str) -> bool {
    creds
        .iter()
        .any(|cred| credential_prefix_covers(cred, repo_url))
}

/// Does any SourceCredential cover `repo_url` **and** report `GitValid=True` in its
/// status? The CONFIRMED half of the coverage policy (1.79c S5): a validated
/// credential, not merely a declared prefix. Pure — tested without a cluster.
pub fn valid_credential_covers(creds: &[Value], repo_url: &str) -> bool {
    creds
        .iter()
        .any(|cred| credential_prefix_covers(cred, repo_url) && git_valid_is_true(cred))
}
