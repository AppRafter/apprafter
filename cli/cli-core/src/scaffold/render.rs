// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The ONE copy of the scaffold's pure rendering engine (moved from
//! `platform-cli`'s `commands::app_scaffold` in D.6, WI-1080): the
//! per-runtime defaults registry, the straight `{{name}}` template
//! substitution, the CUE binding-name derivation, the image-reference
//! derivation and the `spec.base.needs` block — plus the two
//! templates, embedded from [`super::templates`].
//!
//! Two templates live beside this module and embed in the binary via
//! `include_str!`:
//!
//!   * `templates/default.cue.hbs` — used for every runtime that the
//!     detector could pin (Bun, Node-{pnpm,yarn,npm},
//!     Python-{poetry,uv,pipenv,pip}, Rust, Go, Docker).
//!     Runtime-specific bits (primary port, display name, slug) come
//!     from [`defaults_for`]'s registry.
//!   * `templates/blank.cue.hbs` — used when the detector returned
//!     `Blank/Fallback`. Every field carries a TODO; no runtime-hint
//!     comments.
//!
//! Template engine is a straight `{{name}}` substitution pass — no
//! conditionals, no loops, no escaping. The vars set is fixed AND
//! known by template-content review, so the "no `{{` remains after
//! substitution" sanity check at the end of [`render_template`]
//! reliably catches typo-in-template bugs without false positives.
//!
//! No IO anywhere: every function here is pure and string-testable;
//! the IO-bearing callers (the CLI's `app scaffold`, the core's
//! Add-wizard local scaffold) render through this module and then
//! write under their own consent rules.

use std::collections::BTreeMap;

use crate::{CliError, Result};

use super::detect::Runtime;

const DEFAULT_TEMPLATE: &str = include_str!("templates/default.cue.hbs");
const BLANK_TEMPLATE: &str = include_str!("templates/blank.cue.hbs");

/// Default destination namespace for scaffolded manifests.
/// Mirrors `apprafter app add`'s `--namespace` default (walk-
/// fix #12 post-B.1.79a) so the scaffolded manifest and the
/// Argo CD parent CR agree out of the box.
pub const DEFAULT_NAMESPACE: &str = "apprafter";

/// Per-runtime defaults baked into the template. The `slug`
/// must match the `Runtime::slug()` value (load-bearing for
/// the `--runtime <slug>` flag round-trip).
pub struct RuntimeDefaults {
    pub primary_port: u16,
    pub display: &'static str,
    pub slug: &'static str,
}

/// Per-runtime defaults. Plan.md §1.79b "Runtime detection"
/// table: bun/node = 3000, python = 8000, rust/go = 8080,
/// docker = 8080, blank = 8080 (placeholder).
pub fn defaults_for(runtime: Runtime) -> RuntimeDefaults {
    match runtime {
        Runtime::Bun => RuntimeDefaults {
            primary_port: 3000,
            display: "Bun",
            slug: "bun",
        },
        Runtime::NodePnpm => RuntimeDefaults {
            primary_port: 3000,
            display: "Node.js (pnpm)",
            slug: "node-pnpm",
        },
        Runtime::NodeYarn => RuntimeDefaults {
            primary_port: 3000,
            display: "Node.js (yarn)",
            slug: "node-yarn",
        },
        Runtime::NodeNpm => RuntimeDefaults {
            primary_port: 3000,
            display: "Node.js (npm)",
            slug: "node-npm",
        },
        Runtime::PythonPoetry => RuntimeDefaults {
            primary_port: 8000,
            display: "Python (poetry)",
            slug: "python-poetry",
        },
        Runtime::PythonUv => RuntimeDefaults {
            primary_port: 8000,
            display: "Python (uv)",
            slug: "python-uv",
        },
        Runtime::PythonPipenv => RuntimeDefaults {
            primary_port: 8000,
            display: "Python (pipenv)",
            slug: "python-pipenv",
        },
        Runtime::PythonPip => RuntimeDefaults {
            primary_port: 8000,
            display: "Python (pip)",
            slug: "python-pip",
        },
        Runtime::Rust => RuntimeDefaults {
            primary_port: 8080,
            display: "Rust",
            slug: "rust",
        },
        Runtime::Go => RuntimeDefaults {
            primary_port: 8080,
            display: "Go",
            slug: "go",
        },
        Runtime::Docker => RuntimeDefaults {
            primary_port: 8080,
            display: "Docker",
            slug: "docker",
        },
        Runtime::Blank => RuntimeDefaults {
            primary_port: 8080,
            display: "blank",
            slug: "blank",
        },
    }
}

/// Match `--runtime <slug>` to [`Runtime`]. Returns `None` for
/// unknown slugs; callers turn that into their own surface error
/// before reaching a render.
pub fn parse_runtime_slug(slug: &str) -> Option<Runtime> {
    match slug {
        "bun" => Some(Runtime::Bun),
        "node-pnpm" => Some(Runtime::NodePnpm),
        "node-yarn" => Some(Runtime::NodeYarn),
        "node-npm" => Some(Runtime::NodeNpm),
        "python-poetry" => Some(Runtime::PythonPoetry),
        "python-uv" => Some(Runtime::PythonUv),
        "python-pipenv" => Some(Runtime::PythonPipenv),
        "python-pip" => Some(Runtime::PythonPip),
        "rust" => Some(Runtime::Rust),
        "go" => Some(Runtime::Go),
        "docker" => Some(Runtime::Docker),
        "blank" => Some(Runtime::Blank),
        _ => None,
    }
}

/// Pure template engine — substitutes `{{key}}` → value for
/// every entry in `vars`. Refuses to return when any `{{...}}`
/// remains after substitution (caught typo in a template's
/// placeholder name OR forgotten variable). String-based
/// `replace` is sufficient for our tiny templates — no
/// conditionals, no nesting, no escaping.
pub fn render_template(template: &str, vars: &BTreeMap<&str, String>) -> Result<String> {
    let mut out = template.to_string();
    for (key, value) in vars {
        let placeholder = format!("{{{{{key}}}}}");
        out = out.replace(&placeholder, value);
    }
    if let Some(idx) = out.find("{{") {
        let end = (idx + 30).min(out.len());
        return Err(CliError::Other(format!(
            "template renderer left an unsubstituted placeholder near `{}` \
             — likely a typo in a template `{{{{key}}}}` or a variable \
             missing from the scaffold callsite.",
            &out[idx..end]
        )));
    }
    Ok(out)
}

/// Pure helper — `my-app-name` → `myAppName`. Used to derive
/// the CUE binding identifier from the app's DNS-1123 name.
/// CUE identifiers must start with a letter; we lower-case-
/// first character to keep idiomatic CUE style (`appName:`
/// not `AppName:`).
pub fn kebab_to_camel(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut capitalise_next = false;
    for (idx, c) in name.chars().enumerate() {
        if c == '-' || c == '_' {
            capitalise_next = true;
        } else if capitalise_next {
            out.extend(c.to_uppercase());
            capitalise_next = false;
        } else if idx == 0 {
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    if out.is_empty() {
        "app".to_string()
    } else {
        out
    }
}

/// Outcome of image-reference derivation. The caller picks the
/// scaffold's image comment from the variant: a [`ImageRef::Derived`]
/// ref gets a "verify it matches your CI" note; a
/// [`ImageRef::Placeholder`] gets the "replace REPLACE-ME" TODO.
/// Walk-fix post-Part-3b: derive the registry image ref from the
/// repo's git origin where the host is recognised, otherwise fall
/// back to the obvious placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageRef {
    /// Confidently derived from the git origin — full ref incl.
    /// `:latest` tag.
    Derived(String),
    /// Could not derive — placeholder the operator must fill.
    Placeholder(String),
}

impl ImageRef {
    pub fn value(&self) -> &str {
        match self {
            ImageRef::Derived(s) | ImageRef::Placeholder(s) => s,
        }
    }
    pub fn is_derived(&self) -> bool {
        matches!(self, ImageRef::Derived(_))
    }
}

/// Pure — resolve the image reference for the scaffold from an
/// optional git origin URL. `None` origin (not a git repo / no
/// remote) → placeholder. `app_name` is used only for the
/// placeholder fallback path.
pub fn derive_image_ref(git_origin: Option<&str>, app_name: &str) -> ImageRef {
    let placeholder = || ImageRef::Placeholder(format!("ghcr.io/REPLACE-ME/{app_name}:latest"));
    match git_origin.and_then(derive_image_from_url) {
        Some(s) => ImageRef::Derived(s),
        None => placeholder(),
    }
}

/// Pure workhorse — map an HTTPS git URL to a registry image
/// reference. Returns `None` for any URL we cannot confidently
/// map (caller keeps the REPLACE-ME placeholder).
///
/// Rules (verified against OCI distribution-spec + GitHub /
/// GitLab docs, walk research 2026-05-29):
///
///   * `github.com` (exact) → `ghcr.io/<owner>/<repo>:latest`.
///     GitHub repos are flat owner/repo; extra URL segments
///     (`/tree/main`) are ignored.
///   * `gitlab.com` (exact) → `registry.gitlab.com/<full-
///     path>:latest`. The registry path mirrors the FULL
///     project path including every subgroup level.
///   * host containing `gitlab` (self-managed GitLab) →
///     `registry.<host>/<full-path>:latest`. The registry
///     host is admin-configured (subdomain vs `:5050`); we
///     guess the GitLab-documented subdomain default and flag
///     it in the scaffold comment.
///   * host containing `gitea` / `forgejo` → `<host>/<owner>/
///     <repo>:latest`. Gitea/Forgejo serve the OCI registry
///     on the identical host; repos are flat owner/repo.
///   * anything else (Bitbucket, GitHub Enterprise, unknown)
///     → `None`.
///
/// Host match for the SaaS specials is EXACT (so
/// `github.com.attacker.net` does NOT map to ghcr.io). The
/// entire image path is ASCII-lowercased (OCI grammar mandates
/// lowercase repository names); the registry host literal and
/// the `:latest` tag are left as-is.
pub fn derive_image_from_url(repo_url: &str) -> Option<String> {
    let rest = repo_url.trim().strip_prefix("https://")?;
    let (authority, path) = rest.split_once('/')?;

    // Authority → bare host: drop userinfo (after last '@'),
    // then port (before first ':').
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host);
    let host_lc = host.to_ascii_lowercase();
    if host_lc.is_empty() {
        return None;
    }

    // Path → clean segments: cut query/fragment, split on '/',
    // strip trailing `.git` on the last segment, drop empties.
    let path_clean = path.split(['?', '#']).next().unwrap_or(path);
    let mut segs: Vec<&str> = path_clean.split('/').filter(|s| !s.is_empty()).collect();
    if let Some(last) = segs.last_mut() {
        *last = last.strip_suffix(".git").unwrap_or(last);
    }
    segs.retain(|s| !s.is_empty());
    if segs.len() < 2 {
        return None;
    }

    let image_path = if host_lc == "github.com" {
        // Flat owner/repo; ignore any trailing /tree/main etc.
        format!("{}/{}", segs[0], segs[1])
    } else if host_lc == "gitlab.com" || host_lc.contains("gitlab") {
        // Full project path incl. subgroups.
        segs.join("/")
    } else if host_lc.contains("gitea") || host_lc.contains("forgejo") {
        // Same-host registry, flat owner/repo.
        format!("{}/{}", segs[0], segs[1])
    } else {
        return None;
    };

    let image_path = image_path.to_ascii_lowercase();
    // Guard: every segment must be an OCI-legal lowercase atom.
    // GitHub/GitLab names already qualify after lowercasing;
    // this rejects pathological inputs rather than emitting an
    // invalid ref.
    if !image_path.split('/').all(is_oci_safe_segment) {
        return None;
    }

    let registry = if host_lc == "github.com" {
        "ghcr.io".to_string()
    } else if host_lc == "gitlab.com" {
        "registry.gitlab.com".to_string()
    } else if host_lc.contains("gitlab") {
        // Self-managed GitLab — GitLab-documented subdomain
        // default. Operator edits if their registry is on
        // `<host>:5050` instead (scaffold comment flags this).
        format!("registry.{host_lc}")
    } else {
        // Gitea / Forgejo — registry on the same host.
        host_lc.clone()
    };

    Some(format!("{registry}/{image_path}:latest"))
}

/// True iff `s` is a valid lowercase OCI repository-name path
/// component: non-empty, only `[a-z0-9._-]`, not starting or
/// ending with a separator.
fn is_oci_safe_segment(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return false;
    }
    let first = s.chars().next().unwrap();
    let last = s.chars().next_back().unwrap();
    !matches!(first, '.' | '_' | '-') && !matches!(last, '.' | '_' | '-')
}

/// Build the multi-line image comment for the scaffold. The
/// `Derived` variant warns the operator to verify (host + name
/// may differ from what their CI publishes); the `Placeholder`
/// variant is the "fill in REPLACE-ME" TODO. Lines are joined
/// with `\n\t\t` so they align under `spec: base:` (two tabs);
/// the template supplies the leading `\t\t` for the first line.
fn image_comment(derived: bool) -> String {
    let lines: &[&str] = if derived {
        &[
            "// Derived from your git origin — VERIFY before relying on it.",
            "// The registry host AND image name may differ from what your CI",
            "// actually publishes (monorepo subpath, -web / -api suffix, a",
            "// self-managed registry on a different host or :5050 port). The",
            "// CMP plugin doesn't pull the image — kubelet does; the tag must",
            "// exist in the registry by sync time, or pods ImagePullBackOff.",
        ]
    } else {
        &[
            "// TODO: replace `REPLACE-ME` with your registry owner / org and",
            "// pin a concrete tag. The CMP plugin doesn't pull the image —",
            "// that's kubelet's job; the tag must already exist in the",
            "// registry by the time Argo CD syncs, or pods land in",
            "// `ImagePullBackOff`.",
        ]
    };
    lines.join("\n\t\t")
}

/// The closed launch set of `--needs <type>` kinds. `pg` (Postgres via
/// `needs.pg`, 2.4), `redis` (Redis-compatible via `needs.redis`, 2.6),
/// and `disk` (persistent block storage via `needs.disk`, 2.6b) are wired;
/// the set widens as further ServiceProviders / claim types land. Keep in
/// step with the `needs_block` match arms below.
pub const KNOWN_NEEDS: &[&str] = &["pg", "redis", "disk"];

/// Build the `spec.base.needs` CUE block for the scaffolded
/// Application from the requested service types. Returns an
/// empty string when no needs are requested (the template
/// placeholder then collapses to nothing). Errors on an
/// unknown type — the closed launch set is just the
/// [`KNOWN_NEEDS`] kinds.
///
/// The emitted block carries its own leading blank line and
/// two-tab indentation so it drops in directly after the
/// `expose { … }` block under `spec: base:` (the template
/// places `{{needs_block}}` flush against `expose`'s closing
/// brace, so the empty case leaves no stray line). Verified
/// idempotent under `cue fmt`.
pub fn needs_block(needs: &[String]) -> Result<String> {
    if needs.is_empty() {
        return Ok(String::new());
    }

    // De-dup while preserving first-seen order, validating
    // each entry against the closed launch set.
    let mut seen: Vec<&str> = Vec::new();
    for n in needs {
        let n = n.as_str();
        if !KNOWN_NEEDS.contains(&n) {
            return Err(CliError::Other(format!(
                "unknown --needs type '{n}'. Supported service types: {}.",
                KNOWN_NEEDS.join(", ")
            )));
        }
        if !seen.contains(&n) {
            seen.push(n);
        }
    }

    // One entry line per requested type, three-tab indented to
    // sit under `needs: {` (which is itself two-tab indented).
    let mut entries = String::new();
    for n in &seen {
        match *n {
            "pg" => entries
                .push_str("\t\t\tpg: { selector: { tier: \"integrated\" }, size: \"small\" }\n"),
            "redis" => entries.push_str("\t\t\tredis: { selector: { tier: \"integrated\" } }\n"),
            // A disk need carries no selector/tier — it is sized + mounted.
            // Emit launch defaults (1Gi at /data, class local); the author
            // edits `size` / `mountPath` before committing.
            "disk" => entries.push_str("\t\t\tdisk: { size: \"1Gi\", mountPath: \"/data\" }\n"),
            // Unreachable — validated against KNOWN_NEEDS above.
            other => {
                return Err(CliError::Other(format!(
                    "unknown --needs type '{other}'. Supported service types: {}.",
                    KNOWN_NEEDS.join(", ")
                )))
            }
        }
    }

    // Leading "\n\n" separates the block from `expose`'s closing
    // brace (the template plants the placeholder flush against
    // it); the closing "\t\t}" aligns `}` under `needs:`.
    Ok(format!("\n\n\t\tneeds: {{\n{entries}\t\t}}"))
}

/// Pure helper — render a complete Application.cue body for
/// the given `runtime`/`app_name`/`namespace`/`git_origin`.
/// `git_origin` is the detected `remote.origin.url` (or `None`
/// when undetectable) used to derive the image reference; the
/// detection itself lives in the IO-bearing callers so this fn
/// stays pure and string-testable. `needs` is the validated
/// `--needs <type>` list rendered into the `spec.base.needs`
/// block.
pub fn render_application(
    runtime: Runtime,
    app_name: &str,
    namespace: &str,
    git_origin: Option<&str>,
    needs: &[String],
) -> Result<String> {
    let defaults = defaults_for(runtime);
    let camel = kebab_to_camel(app_name);
    let image = derive_image_ref(git_origin, app_name);
    let port = defaults.primary_port.to_string();
    let needs_cue = needs_block(needs)?;

    let mut vars: BTreeMap<&str, String> = BTreeMap::new();
    vars.insert("app_name", app_name.to_string());
    vars.insert("app_name_camel", camel);
    vars.insert("namespace", namespace.to_string());
    vars.insert("primary_port", port);
    vars.insert("runtime_display", defaults.display.to_string());
    vars.insert("runtime_slug", defaults.slug.to_string());
    vars.insert("image_placeholder", image.value().to_string());
    vars.insert("image_comment", image_comment(image.is_derived()));
    vars.insert("needs_block", needs_cue);

    let template = if runtime == Runtime::Blank {
        BLANK_TEMPLATE
    } else {
        DEFAULT_TEMPLATE
    };
    render_template(template, &vars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scaffold::detect::Runtime;

    #[test]
    fn render_template_substitutes_known_keys() {
        let tpl = "name: {{name}}, port: {{port}}";
        let mut vars = BTreeMap::new();
        vars.insert("name", "myapp".to_string());
        vars.insert("port", "3000".to_string());
        let out = render_template(tpl, &vars).unwrap();
        assert_eq!(out, "name: myapp, port: 3000");
    }

    #[test]
    fn render_template_handles_repeated_placeholder() {
        let tpl = "{{name}}-{{name}}";
        let mut vars = BTreeMap::new();
        vars.insert("name", "x".to_string());
        assert_eq!(render_template(tpl, &vars).unwrap(), "x-x");
    }

    #[test]
    fn render_template_errors_on_unsubstituted_placeholder() {
        // Catches typo-in-template bugs at render time
        // instead of leaking literal `{{foo}}` into the
        // operator's filesystem.
        let tpl = "name: {{name}}, missing: {{forgot_to_add}}";
        let mut vars = BTreeMap::new();
        vars.insert("name", "ok".to_string());
        let err = render_template(tpl, &vars).unwrap_err();
        assert!(
            err.to_string().contains("unsubstituted placeholder"),
            "error must explicitly call out the unsubstituted placeholder; got: {err}"
        );
    }

    #[test]
    fn kebab_to_camel_basic() {
        assert_eq!(kebab_to_camel("my-app"), "myApp");
        assert_eq!(kebab_to_camel("landing-web"), "landingWeb");
        assert_eq!(kebab_to_camel("a-b-c-d"), "aBCD");
    }

    #[test]
    fn kebab_to_camel_single_segment() {
        assert_eq!(kebab_to_camel("app"), "app");
        assert_eq!(kebab_to_camel("payments"), "payments");
    }

    #[test]
    fn kebab_to_camel_treats_underscore_same_as_dash() {
        // Defensive: operators occasionally type snake_case
        // for app names. DNS-1123 rejects underscores at
        // validation time, but if the helper is called with
        // pre-validation input it shouldn't panic.
        assert_eq!(kebab_to_camel("my_app"), "myApp");
    }

    #[test]
    fn kebab_to_camel_empty_input_returns_app() {
        assert_eq!(kebab_to_camel(""), "app");
    }

    #[test]
    fn defaults_for_every_runtime_has_unique_slug() {
        let runtimes = [
            Runtime::Bun,
            Runtime::NodePnpm,
            Runtime::NodeYarn,
            Runtime::NodeNpm,
            Runtime::PythonPoetry,
            Runtime::PythonUv,
            Runtime::PythonPipenv,
            Runtime::PythonPip,
            Runtime::Rust,
            Runtime::Go,
            Runtime::Docker,
            Runtime::Blank,
        ];
        let mut slugs: Vec<&'static str> = runtimes.iter().map(|r| defaults_for(*r).slug).collect();
        slugs.sort_unstable();
        let pre_dedup_len = slugs.len();
        slugs.dedup();
        assert_eq!(
            pre_dedup_len,
            slugs.len(),
            "defaults_for slugs must be unique; got duplicates"
        );

        // AND each defaults.slug must round-trip via
        // parse_runtime_slug — load-bearing for `--runtime
        // <slug>` flag.
        for r in runtimes {
            let slug = defaults_for(r).slug;
            assert_eq!(
                parse_runtime_slug(slug),
                Some(r),
                "slug `{slug}` must round-trip to its Runtime variant"
            );
        }
    }

    #[test]
    fn render_application_renders_every_runtime_cleanly() {
        // Every runtime must produce non-empty output, must
        // contain the app name + namespace + primary port,
        // and must NOT leak unsubstituted placeholders.
        let runtimes = [
            Runtime::Bun,
            Runtime::NodePnpm,
            Runtime::NodeYarn,
            Runtime::NodeNpm,
            Runtime::PythonPoetry,
            Runtime::PythonUv,
            Runtime::PythonPipenv,
            Runtime::PythonPip,
            Runtime::Rust,
            Runtime::Go,
            Runtime::Docker,
            Runtime::Blank,
        ];
        for r in runtimes {
            let out = render_application(r, "my-app", "apprafter", None, &[])
                .unwrap_or_else(|e| panic!("render failed for {r:?}: {e}"));
            assert!(out.contains("\"my-app\""), "{r:?}: missing app name");
            assert!(
                out.contains("namespace: \"apprafter\""),
                "{r:?}: missing namespace"
            );
            assert!(out.contains("myApp"), "{r:?}: missing CUE binding ident");
            assert!(
                !out.contains("{{"),
                "{r:?}: unsubstituted placeholder leaked"
            );

            let port = defaults_for(r).primary_port.to_string();
            assert!(
                out.contains(&format!("port: {port}")),
                "{r:?}: rendered output missing port {port}"
            );
        }
    }

    #[test]
    fn render_application_blank_uses_blank_template() {
        let out = render_application(Runtime::Blank, "x", "apprafter", None, &[]).unwrap();
        assert!(
            out.contains("blank template"),
            "Blank runtime should pick BLANK_TEMPLATE which mentions 'blank template'"
        );
    }

    #[test]
    fn render_application_default_template_has_runtime_display() {
        let out = render_application(Runtime::Bun, "x", "apprafter", None, &[]).unwrap();
        assert!(
            out.contains("Bun"),
            "default template should carry runtime display name; got:\n{out}"
        );
    }

    #[test]
    fn placeholder_image_comment_stays_a_pure_comment_block() {
        // Golden-replay regression: one dropped `// ` prefix turned
        // the fallback comment's last line into a bare
        // `ImagePullBackOff` token — invalid CUE in every
        // scaffolded manifest. The exact HEAD literal is pinned,
        // and the block the template substitutes (`{{image_comment}}`
        // under `spec: base:`) must be comment-lines only, ending
        // flush at the `image:` field — so the generated file stays
        // syntactically valid CUE without needing `cue` here.
        for r in [Runtime::Rust, Runtime::Blank] {
            let out = render_application(r, "my-app", "apprafter", None, &[]).unwrap();
            assert!(
                out.contains(
                    "// registry by the time Argo CD syncs, or pods land in\n\t\t// `ImagePullBackOff`.\n\t\timage:",
                ),
                "{r:?}: the fallback comment's last line must be a `// ` \
                 comment directly before the image field; got:\n{out}"
            );
            let start = out.find("spec: base: {").expect("spec block present");
            let end = out[start..].find("image:").expect("image field present") + start;
            for (idx, line) in out[start..end].lines().enumerate() {
                if idx == 0 || line.trim().is_empty() {
                    // The `spec: base: {` opening itself, and the
                    // sliced image line's own leading whitespace.
                    continue;
                }
                assert!(
                    line.trim_start().starts_with("//"),
                    "{r:?}: placeholder comment block line {idx} is not a \
                     CUE comment: {line:?}"
                );
            }
        }
    }

    #[test]
    fn derived_image_comment_stays_a_pure_comment_block() {
        // Same seam, derived path: the six verify-comment lines all
        // stay CUE comments, flush at the `image:` field.
        let out = render_application(
            Runtime::Rust,
            "my-app",
            "apprafter",
            Some("https://github.com/Acme/Web"),
            &[],
        )
        .unwrap();
        assert!(
            out.contains(
                "// exist in the registry by sync time, or pods ImagePullBackOff.\n\t\timage:",
            ),
            "the derived comment must end flush at the image field; got:\n{out}"
        );
        let start = out.find("spec: base: {").expect("spec block present");
        let end = out[start..].find("image:").expect("image field present") + start;
        for (idx, line) in out[start..end].lines().enumerate() {
            if idx == 0 || line.trim().is_empty() {
                // The `spec: base: {` opening itself, and the
                // sliced image line's own leading whitespace.
                continue;
            }
            assert!(
                line.trim_start().starts_with("//"),
                "derived comment block line {idx} is not a CUE comment: {line:?}"
            );
        }
    }

    #[test]
    fn render_application_without_origin_emits_placeholder_image_and_todo() {
        // No git origin → REPLACE-ME placeholder + the "replace
        // REPLACE-ME" TODO comment, not the "verify derived" one.
        let out = render_application(Runtime::Rust, "my-app", "apprafter", None, &[]).unwrap();
        assert!(out.contains("ghcr.io/REPLACE-ME/my-app:latest"));
        assert!(
            out.contains("replace `REPLACE-ME`"),
            "placeholder image must carry the REPLACE-ME TODO; got:\n{out}"
        );
        assert!(
            !out.contains("Derived from your git origin"),
            "placeholder path must NOT claim the image was derived"
        );
    }

    #[test]
    fn render_application_with_github_origin_derives_image_and_verify_comment() {
        // GitHub origin → ghcr.io/<owner-lower>/<repo-lower> +
        // the "verify derived" comment (host/name may differ).
        let out = render_application(
            Runtime::Docker,
            "landing",
            "procvue",
            Some("https://github.com/ProcVue/landing"),
            &[],
        )
        .unwrap();
        assert!(
            out.contains("ghcr.io/procvue/landing:latest"),
            "github origin must derive lowercased ghcr ref; got:\n{out}"
        );
        assert!(
            out.contains("Derived from your git origin"),
            "derived image must carry the verify comment"
        );
        assert!(
            !out.contains("REPLACE-ME"),
            "derived path must not leave the REPLACE-ME placeholder"
        );
    }

    // ── derive_image_from_url — pure derivation rules ──────────

    #[test]
    fn derive_github_lowercases_owner_and_repo() {
        assert_eq!(
            derive_image_from_url("https://github.com/ProcVue/landing").as_deref(),
            Some("ghcr.io/procvue/landing:latest")
        );
    }

    #[test]
    fn derive_github_strips_dotgit_and_extra_segments() {
        // `.git` suffix dropped; `/tree/main` ignored — flat
        // owner/repo only.
        assert_eq!(
            derive_image_from_url("https://github.com/acme/web.git").as_deref(),
            Some("ghcr.io/acme/web:latest")
        );
        assert_eq!(
            derive_image_from_url("https://github.com/acme/web/tree/main").as_deref(),
            Some("ghcr.io/acme/web:latest")
        );
    }

    #[test]
    fn derive_gitlab_saas_flat_and_subgroups() {
        assert_eq!(
            derive_image_from_url("https://gitlab.com/acme/app").as_deref(),
            Some("registry.gitlab.com/acme/app:latest")
        );
        // Full project path incl. subgroups — NOT just org/repo.
        assert_eq!(
            derive_image_from_url("https://gitlab.com/acme/team/app").as_deref(),
            Some("registry.gitlab.com/acme/team/app:latest")
        );
        assert_eq!(
            derive_image_from_url("https://gitlab.com/a/b/c/d").as_deref(),
            Some("registry.gitlab.com/a/b/c/d:latest")
        );
    }

    #[test]
    fn derive_self_managed_gitlab_guesses_registry_subdomain() {
        // host contains "gitlab" but ≠ gitlab.com → guess the
        // GitLab-documented registry.<host> subdomain, full path.
        assert_eq!(
            derive_image_from_url("https://gitlab.example.com/mygroup/myproject").as_deref(),
            Some("registry.gitlab.example.com/mygroup/myproject:latest")
        );
        assert_eq!(
            derive_image_from_url("https://gitlab.example.com/acme/team/app").as_deref(),
            Some("registry.gitlab.example.com/acme/team/app:latest")
        );
    }

    #[test]
    fn derive_gitea_forgejo_same_host_flat() {
        assert_eq!(
            derive_image_from_url("https://gitea.example.com/testuser/myrepo").as_deref(),
            Some("gitea.example.com/testuser/myrepo:latest")
        );
        assert_eq!(
            derive_image_from_url("https://forgejo.example.org/team/svc").as_deref(),
            Some("forgejo.example.org/team/svc:latest")
        );
    }

    #[test]
    fn derive_returns_none_for_unmappable_hosts() {
        // Bitbucket (non-derivable image name), GitHub Enterprise
        // (own GHES registry conventions), totally unknown host.
        assert_eq!(
            derive_image_from_url("https://bitbucket.org/workspace/repo"),
            None
        );
        assert_eq!(
            derive_image_from_url("https://github.company.com/org/repo"),
            None
        );
        assert_eq!(
            derive_image_from_url("https://code.example.com/org/repo"),
            None
        );
    }

    #[test]
    fn derive_returns_none_for_non_https_and_ssh() {
        // HTTPS-only in v1. SSH shorthand, ssh://, git://, http://
        // all fall back to the placeholder.
        assert_eq!(
            derive_image_from_url("git@github.com:ProcVue/landing.git"),
            None
        );
        assert_eq!(
            derive_image_from_url("ssh://git@github.com/ProcVue/landing"),
            None
        );
        assert_eq!(derive_image_from_url("http://github.com/acme/web"), None);
    }

    #[test]
    fn derive_returns_none_for_host_suffix_spoof() {
        // SECURITY: github.com must match EXACTLY — a spoof host
        // like github.com.attacker.net must NOT map to ghcr.io.
        // It contains neither "gitlab" nor "gitea"/"forgejo", so
        // it falls through to None.
        assert_eq!(
            derive_image_from_url("https://github.com.attacker.net/a/b"),
            None
        );
    }

    #[test]
    fn derive_returns_none_for_too_few_path_segments() {
        assert_eq!(derive_image_from_url("https://github.com/onlyowner"), None);
        assert_eq!(derive_image_from_url("https://gitlab.com/solo"), None);
        assert_eq!(derive_image_from_url("https://github.com/"), None);
        assert_eq!(derive_image_from_url("https://github.com"), None);
    }

    #[test]
    fn derive_image_ref_wraps_placeholder_and_derived() {
        // None origin → Placeholder; recognised origin → Derived.
        assert_eq!(
            derive_image_ref(None, "my-app"),
            ImageRef::Placeholder("ghcr.io/REPLACE-ME/my-app:latest".to_string())
        );
        assert_eq!(
            derive_image_ref(Some("https://github.com/Acme/Web"), "web"),
            ImageRef::Derived("ghcr.io/acme/web:latest".to_string())
        );
        // Unmappable origin → Placeholder (falls back, doesn't error).
        assert_eq!(
            derive_image_ref(Some("https://bitbucket.org/ws/repo"), "repo"),
            ImageRef::Placeholder("ghcr.io/REPLACE-ME/repo:latest".to_string())
        );
    }

    #[test]
    fn is_oci_safe_segment_accepts_legal_rejects_illegal() {
        assert!(is_oci_safe_segment("landing"));
        assert!(is_oci_safe_segment("my-app"));
        assert!(is_oci_safe_segment("app.v2"));
        assert!(is_oci_safe_segment("a1_b2"));
        assert!(!is_oci_safe_segment("")); // empty
        assert!(!is_oci_safe_segment("Upper")); // uppercase
        assert!(!is_oci_safe_segment("-lead")); // leading sep
        assert!(!is_oci_safe_segment("trail-")); // trailing sep
        assert!(!is_oci_safe_segment("has space")); // space
    }

    #[test]
    fn parse_runtime_slug_round_trip() {
        assert_eq!(parse_runtime_slug("bun"), Some(Runtime::Bun));
        assert_eq!(
            parse_runtime_slug("python-poetry"),
            Some(Runtime::PythonPoetry)
        );
        assert_eq!(parse_runtime_slug("rust"), Some(Runtime::Rust));
        assert_eq!(parse_runtime_slug("blank"), Some(Runtime::Blank));
        assert_eq!(parse_runtime_slug("BUN"), None);
        assert_eq!(parse_runtime_slug("unknown"), None);
    }

    // ── --needs scaffold block (2.4g) ─────────────────────────

    #[test]
    fn render_application_with_needs_pg_emits_block() {
        let out =
            render_application(Runtime::Bun, "parser", "demo", None, &["pg".to_string()]).unwrap();
        assert!(out.contains("needs: {"), "missing needs block; got:\n{out}");
        assert!(out.contains("pg:"), "missing pg entry; got:\n{out}");
        assert!(
            out.contains("tier: \"integrated\""),
            "missing tier selector; got:\n{out}"
        );
        assert!(out.contains("size: \"small\""), "missing size; got:\n{out}");
        assert!(!out.contains("{{"), "unsubstituted placeholder leaked");
    }

    #[test]
    fn render_application_without_needs_omits_block() {
        let out = render_application(Runtime::Bun, "parser", "demo", None, &[]).unwrap();
        assert!(
            !out.contains("needs:"),
            "empty needs must not emit a needs block; got:\n{out}"
        );
        assert!(!out.contains("{{"), "unsubstituted placeholder leaked");
    }

    #[test]
    fn needs_block_rejects_unknown_type() {
        let err = needs_block(&["mysql".to_string()]).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("mysql"),
            "error must name the bad value; got: {msg}"
        );
        assert!(
            msg.contains("pg"),
            "error must list the allowed set; got: {msg}"
        );
    }

    #[test]
    fn needs_block_dedups_and_accepts_pg() {
        let out = needs_block(&["pg".to_string(), "pg".to_string()]).unwrap();
        assert_eq!(
            out.matches("pg:").count(),
            1,
            "repeated `pg` must de-dup to a single entry; got:\n{out}"
        );
    }

    #[test]
    fn needs_block_empty_is_empty_string() {
        assert_eq!(needs_block(&[]).unwrap(), String::new());
    }

    #[test]
    fn needs_block_emits_redis_selector() {
        let out = needs_block(&["redis".to_string()]).unwrap();
        assert!(out.contains("redis: {"), "missing redis entry; got:\n{out}");
        assert!(
            out.contains("tier: \"integrated\""),
            "redis must carry the integrated-tier selector; got:\n{out}"
        );
        // redis claims are unsized (no t-shirt size, unlike pg).
        assert!(
            !out.contains("size:"),
            "redis must not emit a size; got:\n{out}"
        );
    }

    #[test]
    fn needs_block_emits_disk_size_and_mountpath() {
        let out = needs_block(&["disk".to_string()]).unwrap();
        assert!(out.contains("disk: {"), "missing disk entry; got:\n{out}");
        assert!(
            out.contains("size: \"1Gi\""),
            "disk must emit a default size; got:\n{out}"
        );
        assert!(
            out.contains("mountPath: \"/data\""),
            "disk must emit a default mountPath; got:\n{out}"
        );
        // a disk need has no tier selector (it is sized + mounted, not matched).
        assert!(
            !out.contains("selector:"),
            "disk must not emit a selector; got:\n{out}"
        );
    }

    #[test]
    fn needs_block_accepts_all_three_kinds_one_entry_each() {
        let out =
            needs_block(&["pg".to_string(), "redis".to_string(), "disk".to_string()]).unwrap();
        assert_eq!(out.matches("pg: {").count(), 1, "got:\n{out}");
        assert_eq!(out.matches("redis: {").count(), 1, "got:\n{out}");
        assert_eq!(out.matches("disk: {").count(), 1, "got:\n{out}");
    }
}
