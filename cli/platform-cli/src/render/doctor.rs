// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter doctor`'s text from the core's report: one header per group, a line per check
//! (`✓` `⚠` `✗`, `–` for a check that did not run, and `ℹ` for a fact, D.4a T71), the CLI's hint
//! per fix, and the summary, whose totals leave skipped checks and facts out (R8, T71). The words
//! of every hint that existed before the core are kept exactly; the desktop turns the same fixes
//! into actions.

use std::fmt::Write as _;

use apprafter_core::doctor::{
    Check, CheckFix, CheckId, CheckStatus, DoctorReport, GroupId, RenewWhy,
};
use apprafter_core::kube::KubeErrorKind;
use apprafter_core::secrets::{CacheKeyView, SecretsMode};
use cli_core::diagnose::KubectlFailure;
use cli_core::style;

/// The whole report as `apprafter doctor` prints it.
pub(crate) fn render(report: &DoctorReport) -> String {
    let mut out = String::new();
    // D.4a T66: every row a locked store skipped carries the same fix: its hint, once.
    let mut unlock_said = false;
    for group in &report.groups {
        match (&group.id, &report.target) {
            (GroupId::Target, Some(name)) => writeln!(out, "Checking target `{name}`..."),
            (GroupId::Target, None) => writeln!(out, "Checking target..."),
            (GroupId::Cluster, _) => writeln!(out, "Checking cluster..."),
            (GroupId::ThisComputer, _) => writeln!(out, "Checking environment..."),
        }
        .expect("writing to a String cannot fail");
        for check in &group.checks {
            line(&mut out, check, &mut unlock_said);
        }
        out.push('\n');
    }
    out.push_str(&summary(report));
    out
}

/// `  <glyph> <title> (<detail>)`, then the hint on its own indented line. `owo-colors`
/// colours the glyph only on a TTY, so piped output and the goldens are plain.
fn line(out: &mut String, c: &Check, unlock_said: &mut bool) {
    let glyph = match c.status {
        CheckStatus::Pass => style::ok("✓"),
        CheckStatus::Warn => style::warn("⚠"),
        CheckStatus::Fail => style::fail("✗"),
        CheckStatus::Skipped => style::dim("–"),
        CheckStatus::Info => style::info("ℹ"),
    };
    // `writeln!` into a String cannot fail.
    let _ = match &c.detail {
        Some(d) => writeln!(out, "  {glyph} {} ({d})", c.title),
        None => writeln!(out, "  {glyph} {}", c.title),
    };
    let repeat = c.fix == Some(CheckFix::UnlockFirst) && std::mem::replace(unlock_said, true);
    if let Some(h) = hint(c).filter(|_| !repeat) {
        let _ = writeln!(out, "      hint: {h}");
    }
}

/// The last line: skipped checks are in no total (R8).
fn summary(report: &DoctorReport) -> String {
    let (p, w, f) = (report.passed(), report.warned(), report.failed());
    let total = p + w + f;
    let blurb = report
        .target
        .as_ref()
        .map(|n| format!(" for target `{n}`"))
        .unwrap_or_default();
    if f > 0 {
        format!(
            "{total} checks{blurb}: {p} passed, {w} warning(s), {f} FAIL — fix the FAILs and \
             rerun `apprafter doctor`.\n"
        )
    } else if w > 0 {
        format!(
            "{total} checks{blurb}: {p} passed, {w} warning(s). Ready to go; review warnings if \
             they apply to your use case.\n"
        )
    } else {
        format!(
            "{total} checks{blurb}: {p} passed. All good — ready for `apprafter init` / \
             `apprafter apply`.\n"
        )
    }
}

/// How a token fix asks for the token (d4a-d Task 13b): never on the command line at a
/// terminal, where other processes can read it and the shell's history keeps it.
const ASKS: &str =
    "(at a terminal it asks for the new token without showing it; in a script, `--token`)";

/// The CLI's words for a check's fix.
pub(crate) fn hint(c: &Check) -> Option<String> {
    Some(match c.fix.as_ref()? {
        CheckFix::AddTarget { name: None, .. } => {
            "none configured. Run `apprafter target add <name>` to set one up, then re-run \
             `apprafter doctor` for the target-side checks."
                .to_string()
        }
        CheckFix::AddTarget {
            name: Some(n),
            available,
        } => format!(
            "available targets: {}. Run `apprafter target add {n}` to create.",
            available.join(", ")
        ),
        CheckFix::RenewToken { target, why } => match why {
            RenewWhy::CredentialsFileMissing => format!(
                "run `apprafter target add {target} --renew` to create credentials.yaml {ASKS}"
            ),
            RenewWhy::TokenMissing => {
                format!("run `apprafter target add {target} --renew` to add credentials {ASKS}")
            }
            RenewWhy::TokenMalformed => {
                format!("run `apprafter target add {target} --renew` with a fresh token {ASKS}")
            }
            RenewWhy::TokenRejected => format!(
                "token rejected; run `apprafter target add {target} --renew` with a new token \
                 from {}",
                cli_core::target::HETZNER_API_TOKENS_PAGE
            ),
            RenewWhy::TokenOutsideVault => format!(
                "the token in credentials.yaml is in clear on a locked store and is not used: \
                     run `apprafter target add {target} --renew` to store a token in the vault \
                     {ASKS}"
            ),
            RenewWhy::TokenInAnotherVault => format!(
                "credentials.yaml points at another target store's vault: run `apprafter \
                     target add {target} --renew` to store the token here {ASKS}"
            ),
        },
        // Every secret file's row (WI-473): the token's, the vault's, a state file's, the age
        // key's.
        CheckFix::Chmod { path, mode } => {
            format!("fix with `chmod {mode:o} {path}` so other local users can't read it")
        }
        CheckFix::UnsupportedProvider { supported, .. } => format!(
            "supported in this build: {}. Future plugins may add more.",
            supported.join(", ")
        ),
        CheckFix::ProviderError { .. } => {
            "provider API returned an unexpected error — retry, then check Hetzner status page"
                .to_string()
        }
        CheckFix::ProviderRateLimited => {
            "the provider API is rate-limiting requests (HTTP 429) — wait, then rerun".to_string()
        }
        CheckFix::ProviderUnreachable => {
            "could not reach the provider API — check DNS / network / proxy, or rerun with \
             `--no-ping` to skip this check"
                .to_string()
        }
        CheckFix::ProviderRequestFailed => {
            "the provider API answered with something this version cannot read, or the request \
             could not be sent (a malformed URL or proxy setting) — the detail says which"
                .to_string()
        }
        // `--renew --ssh-key` changes the key and keeps everything else, the token included;
        // `--force` would replace the token and need every field it is not to keep (WI-452).
        CheckFix::ConfigureSshKey { target } => format!(
            "no SSH key in target config — `apprafter init` / `apply` will refuse until you set \
             one with `apprafter target add {target} --renew --ssh-key <path>` (it keeps \
             everything else)"
        ),
        CheckFix::SshKeyMissing { target, .. } => format!(
            "file does not exist; the path stored in target config may be stale — point it at \
             an existing key with `apprafter target add {target} --renew --ssh-key <path>`"
        ),
        // GOTCHA-149: `apply` sends the key file to the provider as is, so it refuses this one.
        CheckFix::SshKeyNotPublic {
            target,
            private_key: true,
            ..
        } => format!(
            "this is a private key, which `apply` never sends to the provider — point the \
             target at its public half, the `.pub` file next to it, with `apprafter target add \
             {target} --renew --ssh-key <path>`"
        ),
        CheckFix::SshKeyNotPublic { target, .. } => format!(
            "not an OpenSSH public key (one line: `<type> <base64> [comment]`), so `apply` \
             refuses to send it — point the target at a public key with `apprafter target add \
             {target} --renew --ssh-key <path>`"
        ),
        // The tool's own row: what it is needed for and how to install it. A detail means the
        // resolver found something it cannot run (a `.cmd` shim on Windows).
        CheckFix::InstallTool { tool } if c.id == CheckId::Tool => {
            let spec = tool.spec();
            let lead = if c.detail.is_none() {
                "not found"
            } else {
                "not runnable"
            };
            format!("{lead} — needed for {}.\n{}", spec.purpose, spec.install)
        }
        // Another row that needs a tool points at that tool's row for the install lines.
        CheckFix::InstallTool { tool } => format!(
            "`{0}` is needed to reach the cluster; the `{0}` row under `Checking environment` \
             says how to install it",
            tool.name()
        ),
        CheckFix::FetchKubeconfig { target } if c.status == CheckStatus::Fail => format!(
            "run `apprafter kubeconfig --target {target}` to fetch it from the node and cache it \
             encrypted"
        ),
        CheckFix::FetchKubeconfig { target } => format!(
            "run `apprafter kubeconfig --refresh --target {target}` to replace the unencrypted \
             copy with an encrypted one"
        ),
        // F13: sealed to a target store vault that is no longer here, never to the key at
        // `path`: no key put there opens it.
        CheckFix::AgeKeyMissing {
            target,
            path,
            sealed_to_lost_vault: true,
        } => format!(
            "the cached kubeconfig was encrypted to the key of a target store vault that is no \
             longer here, not to the age key at `{path}`: no key put there opens it. If you \
             still have that vault and its `store.yaml`, put them back and unlock instead; \
             otherwise `apprafter kubeconfig --refresh --target {target}` fetches the kubeconfig \
             again under a new key, after listing what the new key cannot read and asking"
        ),
        // `--refresh` never decrypts the cached copy on its way to a refetch (WI-457).
        CheckFix::AgeKeyMissing { target, path, .. } => format!(
            "no age key at `{path}`, so the cached kubeconfig cannot be decrypted: restore the \
             key it was cached with, or point `APPRAFTER_AGE_KEY` at it. If it is lost, \
             `apprafter kubeconfig --refresh --target {target}` fetches the kubeconfig again \
             under a new key, after listing what the new key cannot read and asking"
        ),
        // The record identifies an old key, not who wrote or restored this copy.
        CheckFix::CacheUndecryptable {
            target,
            key: CacheKeyView::StoreVault,
            retired_key: true,
            ..
        } => format!(
            "the cache record names a store key retired by an earlier key change: run \
             `apprafter kubeconfig --refresh --target {target}` to \
             fetch it from the node again under the store's key"
        ),
        // A locked store's own key: the node is the authentic source (D.4a T38).
        CheckFix::CacheUndecryptable {
            target,
            key: CacheKeyView::StoreVault,
            ..
        } => format!(
            "the cached kubeconfig does not open with this store's key. The copy may be damaged \
             or encrypted with a different key. Run `apprafter kubeconfig --refresh --target {target}` to \
             fetch it from the node again under the store's key"
        ),
        // A lost key replaced by a new one leaves every other target's cache like this.
        CheckFix::CacheUndecryptable {
            target,
            path,
            key: CacheKeyView::SharedFile,
            ..
        } => format!(
            "the cached kubeconfig does not decrypt with the age key at `{path}`: it was cached \
             under another key, or the copy is damaged. Point `APPRAFTER_AGE_KEY` at the key it \
             was cached with, or run `apprafter kubeconfig --refresh --target {target}` to fetch \
             it from the node again under this key"
        ),
        CheckFix::ClusterUnreachable { reason } => cluster_hint(*reason),
        CheckFix::NodeUnreachable { address } => format!(
            "nothing accepted a connection on port 22 at {address}: check that the server is \
             running (`apprafter target ip`) and that no firewall between you and it blocks \
             port 22"
        ),
        CheckFix::Dns { host } => format!(
            "the resolver could not answer for `{host}`: check your DNS settings, VPN or proxy"
        ),
        CheckFix::Explain { text } => text.clone(),
        // WI-1043: every method the shipped lock can open a store with, as `lock on` itself
        // offers it — the account password where this computer can check it (Linux, macOS),
        // the separate lock password, the recovery key.
        CheckFix::ProtectSecrets => "`apprafter lock on` encrypts them with your account password \
             on this computer (Linux, macOS) or a separate lock password, plus a recovery key"
            .to_string(),
        CheckFix::FinishLock {
            phase: SecretsMode::Unlocking,
        } => "run `apprafter lock off` again to finish it".to_string(),
        CheckFix::FinishLock {
            phase: SecretsMode::Rotating,
        } => "run `apprafter lock rekey` or `apprafter lock recovery` again to finish it, or \
              `apprafter lock off` to return the secrets to files"
            .to_string(),
        // `locking`; a store in files or locked has nothing to finish, and no row names it.
        CheckFix::FinishLock { .. } => "run `apprafter lock on` again to finish it, or \
             `apprafter lock off` to back out of it"
            .to_string(),
        CheckFix::UnlockFirst => "run `apprafter unlock`, then `apprafter doctor` again for the \
             token and cluster checks"
            .to_string(),
        CheckFix::ProtectSshKey { path } => format!(
            "`{path}` reaches your nodes and stays outside the lock: give it a passphrase \
             (`ssh-keygen -p -f {path}`) and keep it out of any ssh-agent an AI agent can reach"
        ),
    })
}

/// The Kube API row's hint, from how kubectl's failure was classified.
fn cluster_hint(reason: KubeErrorKind) -> String {
    match reason {
        KubeErrorKind::Unreachable => KubectlFailure::Unreachable
            .hint()
            .unwrap_or("the cluster's API server did not answer")
            .to_string(),
        // D.5 B70 tells a 401 apart from a 403; doctor words both as before (no golden moves).
        KubeErrorKind::Forbidden | KubeErrorKind::Unauthorized => {
            "the API server answered and refused the cached credential — a re-provisioned \
             cluster leaves the old kubeconfig behind; run `apprafter kubeconfig --refresh \
             --target <name>`"
                .to_string()
        }
        KubeErrorKind::KindNotServed | KubeErrorKind::ObjectNotFound | KubeErrorKind::Other => {
            "kubectl could not read the API server's version; its own message is in the detail \
             above"
                .to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apprafter_core::doctor::CheckGroup;
    use apprafter_core::tools::ToolId;

    /// owo-colors colours only a TTY; strip ESC sequences so the test holds either way.
    fn plain(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    fn check(
        id: CheckId,
        status: CheckStatus,
        title: &str,
        detail: Option<&str>,
        fix: Option<CheckFix>,
    ) -> Check {
        Check {
            id,
            tool: None,
            status,
            title: title.into(),
            detail: detail.map(str::to_string),
            fix,
        }
    }

    #[test]
    fn renders_groups_rows_hints_and_the_summary() {
        let kubectl = ToolId::Kubectl.spec();
        let report = DoctorReport {
            target: Some("prod".into()),
            groups: vec![
                CheckGroup {
                    id: GroupId::Target,
                    checks: vec![
                        check(
                            CheckId::ConfigReadable,
                            CheckStatus::Pass,
                            "Config file readable",
                            Some("/c/config.yaml"),
                            None,
                        ),
                        check(
                            CheckId::TokenVerified,
                            CheckStatus::Skipped,
                            "Token verified against provider API",
                            Some("not requested"),
                            None,
                        ),
                        check(
                            CheckId::SshKey,
                            CheckStatus::Fail,
                            "SSH key readable",
                            Some("/k.pub"),
                            Some(CheckFix::SshKeyMissing {
                                target: "prod".into(),
                                path: "/k.pub".into(),
                            }),
                        ),
                    ],
                },
                CheckGroup {
                    id: GroupId::ThisComputer,
                    checks: vec![Check {
                        tool: Some(ToolId::Kubectl),
                        ..check(
                            CheckId::Tool,
                            CheckStatus::Fail,
                            "`kubectl` on PATH",
                            None,
                            Some(CheckFix::InstallTool {
                                tool: ToolId::Kubectl,
                            }),
                        )
                    }],
                },
            ],
        };
        let want = format!(
            "Checking target `prod`...\n\
             \x20 ✓ Config file readable (/c/config.yaml)\n\
             \x20 – Token verified against provider API (not requested)\n\
             \x20 ✗ SSH key readable (/k.pub)\n\
             \x20     hint: file does not exist; the path stored in target config may be stale — \
             point it at an existing key with `apprafter target add prod --renew --ssh-key \
             <path>`\n\
             \n\
             Checking environment...\n\
             \x20 ✗ `kubectl` on PATH\n\
             \x20     hint: not found — needed for {}.\n{}\n\
             \n\
             3 checks for target `prod`: 1 passed, 0 warning(s), 2 FAIL — fix the FAILs and rerun `apprafter doctor`.\n",
            kubectl.purpose, kubectl.install
        );
        assert_eq!(plain(&render(&report)), want);
    }

    #[test]
    fn the_cluster_group_has_its_own_header() {
        let report = DoctorReport {
            target: Some("prod".into()),
            groups: vec![CheckGroup {
                id: GroupId::Cluster,
                checks: vec![],
            }],
        };
        assert!(plain(&render(&report)).starts_with("Checking cluster...\n"));
    }

    #[test]
    fn no_target_has_the_bare_header_and_no_blurb() {
        let report = DoctorReport {
            target: None,
            groups: vec![CheckGroup {
                id: GroupId::Target,
                checks: vec![check(
                    CheckId::ActiveTarget,
                    CheckStatus::Warn,
                    "active target",
                    None,
                    Some(CheckFix::AddTarget {
                        name: None,
                        available: vec![],
                    }),
                )],
            }],
        };
        let out = plain(&render(&report));
        assert!(
            out.starts_with("Checking target...\n  ⚠ active target\n      hint: none configured."),
            "{out}"
        );
        assert!(
            out.ends_with(
                "1 checks: 0 passed, 1 warning(s). Ready to go; review warnings if they apply to your use case.\n"
            ),
            "{out}"
        );
    }

    #[test]
    fn a_clean_run_is_all_good() {
        let report = DoctorReport {
            target: Some("prod".into()),
            groups: vec![CheckGroup {
                id: GroupId::ThisComputer,
                checks: vec![
                    check(
                        CheckId::Dns,
                        CheckStatus::Pass,
                        "DNS",
                        Some("443/tcp"),
                        None,
                    ),
                    check(
                        CheckId::Dns,
                        CheckStatus::Skipped,
                        "x",
                        Some("not requested"),
                        None,
                    ),
                ],
            }],
        };
        assert!(plain(&render(&report)).ends_with(
            "1 checks for target `prod`: 1 passed. All good — ready for `apprafter init` / `apprafter apply`.\n"
        ));
    }

    #[test]
    fn todays_hints_keep_todays_words() {
        // WI-454: where a new token comes from, in the one shared wording.
        let rejected = format!(
            "token rejected; run `apprafter target add p --renew` with a new token from {}",
            cli_core::target::HETZNER_API_TOKENS_PAGE
        );
        let cases: Vec<(CheckFix, &str)> = vec![
            (
                CheckFix::AddTarget {
                    name: Some("ghost".into()),
                    available: vec!["a".into(), "b".into()],
                },
                "available targets: a, b. Run `apprafter target add ghost` to create.",
            ),
            (
                CheckFix::AddTarget {
                    name: None,
                    available: vec![],
                },
                "none configured. Run `apprafter target add <name>` to set one up, then re-run \
                 `apprafter doctor` for the target-side checks.",
            ),
            (
                CheckFix::RenewToken {
                    target: "p".into(),
                    why: RenewWhy::CredentialsFileMissing,
                },
                "run `apprafter target add p --renew` to create credentials.yaml (at a terminal it \
                 asks for the new token without showing it; in a script, `--token`)",
            ),
            (
                CheckFix::RenewToken {
                    target: "p".into(),
                    why: RenewWhy::TokenMissing,
                },
                "run `apprafter target add p --renew` to add credentials (at a terminal it asks \
                 for the new token without showing it; in a script, `--token`)",
            ),
            (
                CheckFix::RenewToken {
                    target: "p".into(),
                    why: RenewWhy::TokenMalformed,
                },
                "run `apprafter target add p --renew` with a fresh token (at a terminal it asks \
                 for the new token without showing it; in a script, `--token`)",
            ),
            (
                CheckFix::RenewToken {
                    target: "p".into(),
                    why: RenewWhy::TokenRejected,
                },
                rejected.as_str(),
            ),
            (
                CheckFix::Chmod {
                    path: "/c".into(),
                    mode: 0o600,
                },
                "fix with `chmod 600 /c` so other local users can't read it",
            ),
            (
                CheckFix::UnsupportedProvider {
                    provider: "x".into(),
                    supported: vec!["hetzner-cloud".into()],
                },
                "supported in this build: hetzner-cloud. Future plugins may add more.",
            ),
            (
                CheckFix::ProviderError { status: 500 },
                "provider API returned an unexpected error — retry, then check Hetzner status page",
            ),
            (
                CheckFix::ProviderUnreachable,
                "could not reach the provider API — check DNS / network / proxy, or rerun with \
                 `--no-ping` to skip this check",
            ),
            (
                CheckFix::ProviderRateLimited,
                "the provider API is rate-limiting requests (HTTP 429) — wait, then rerun",
            ),
            (
                CheckFix::ProviderRequestFailed,
                "the provider API answered with something this version cannot read, or the \
                 request could not be sent (a malformed URL or proxy setting) — the detail says \
                 which",
            ),
            (
                CheckFix::ConfigureSshKey { target: "p".into() },
                "no SSH key in target config — `apprafter init` / `apply` will refuse until you \
                 set one with `apprafter target add p --renew --ssh-key <path>` (it keeps \
                 everything else)",
            ),
            (
                CheckFix::SshKeyMissing {
                    target: "p".into(),
                    path: "/k".into(),
                },
                "file does not exist; the path stored in target config may be stale — point it \
                 at an existing key with `apprafter target add p --renew --ssh-key <path>`",
            ),
            (
                CheckFix::SshKeyNotPublic {
                    target: "p".into(),
                    path: "/k".into(),
                    private_key: true,
                },
                "this is a private key, which `apply` never sends to the provider — point the \
                 target at its public half, the `.pub` file next to it, with `apprafter target \
                 add p --renew --ssh-key <path>`",
            ),
            (
                CheckFix::SshKeyNotPublic {
                    target: "p".into(),
                    path: "/k".into(),
                    private_key: false,
                },
                "not an OpenSSH public key (one line: `<type> <base64> [comment]`), so `apply` \
                 refuses to send it — point the target at a public key with `apprafter target \
                 add p --renew --ssh-key <path>`",
            ),
            (CheckFix::Explain { text: "as is".into() }, "as is"),
        ];
        for (fix, want) in cases {
            let c = check(
                CheckId::ConfigReadable,
                CheckStatus::Fail,
                "t",
                None,
                Some(fix.clone()),
            );
            assert_eq!(hint(&c).as_deref(), Some(want), "{fix:?}");
            assert!(!want.contains("file an issue"));
        }
    }

    /// WI-452: both SSH key rows send the reader to `--renew --ssh-key` on the target the
    /// row is about, which changes only the key, never to `--force`, which replaces the token;
    /// and the command parses.
    #[test]
    fn the_ssh_key_hints_point_at_the_key_only_renewal() {
        for fix in [
            CheckFix::ConfigureSshKey {
                target: "prod".into(),
            },
            CheckFix::SshKeyMissing {
                target: "prod".into(),
                path: "/k".into(),
            },
            CheckFix::SshKeyNotPublic {
                target: "prod".into(),
                path: "/k".into(),
                private_key: true,
            },
            CheckFix::SshKeyNotPublic {
                target: "prod".into(),
                path: "/k".into(),
                private_key: false,
            },
        ] {
            let c = check(CheckId::SshKey, CheckStatus::Warn, "t", None, Some(fix));
            let h = hint(&c).unwrap();
            assert!(
                h.contains("`apprafter target add prod --renew --ssh-key <path>`"),
                "{h}"
            );
            assert!(!h.contains("--force"), "{h}");
            let span = h
                .split('`')
                .find(|s| s.starts_with("apprafter target add"))
                .unwrap_or_else(|| panic!("{h}"));
            assert_eq!(
                crate::commands::target::assert_commands_parse(&format!("`{span}`")),
                1
            );
        }
    }

    #[test]
    fn a_tool_that_cannot_be_run_directly_says_so() {
        let helm = ToolId::Helm.spec();
        let c = Check {
            tool: Some(ToolId::Helm),
            ..check(
                CheckId::Tool,
                CheckStatus::Warn,
                "`helm` on PATH",
                Some("C:\\bin\\helm.cmd cannot be run directly"),
                Some(CheckFix::InstallTool { tool: ToolId::Helm }),
            )
        };
        assert_eq!(
            hint(&c).unwrap(),
            format!(
                "not runnable — needed for {}.\n{}",
                helm.purpose, helm.install
            )
        );
    }

    #[test]
    fn cluster_hints_name_the_remedy() {
        let fail = |id, fix| check(id, CheckStatus::Fail, "t", None, Some(fix));
        let warn = |id, fix| check(id, CheckStatus::Warn, "t", None, Some(fix));
        assert_eq!(
            hint(&fail(
                CheckId::KubeconfigCached,
                CheckFix::FetchKubeconfig { target: "p".into() }
            ))
            .unwrap(),
            "run `apprafter kubeconfig --target p` to fetch it from the node and cache it encrypted"
        );
        assert_eq!(
            hint(&warn(
                CheckId::KubeconfigCached,
                CheckFix::FetchKubeconfig { target: "p".into() }
            ))
            .unwrap(),
            "run `apprafter kubeconfig --refresh --target p` to replace the unencrypted copy \
             with an encrypted one"
        );
        let age = hint(&fail(
            CheckId::KubeApiReachable,
            CheckFix::AgeKeyMissing {
                target: "p".into(),
                path: "/k/age.key".into(),
                sealed_to_lost_vault: false,
            },
        ))
        .unwrap();
        assert!(
            age.contains("/k/age.key") && age.contains("APPRAFTER_AGE_KEY"),
            "{age}"
        );
        // F13: a cache sealed to a vault no longer here sends nobody after the shared key.
        let lost = hint(&fail(
            CheckId::KubeApiReachable,
            CheckFix::AgeKeyMissing {
                target: "p".into(),
                path: "/k/age.key".into(),
                sealed_to_lost_vault: true,
            },
        ))
        .unwrap();
        for part in [
            "target store vault that is no longer here",
            "not to the age key at `/k/age.key`",
            "put them back and unlock",
            "`apprafter kubeconfig --refresh --target p`",
        ] {
            assert!(lost.contains(part), "{part:?} missing: {lost}");
        }
        assert!(
            !lost.contains("restore the key it was cached with")
                && !lost.contains("APPRAFTER_AGE_KEY"),
            "{lost}"
        );
        // Review #9: the target's own name, never a `<name>` a shell reads as a redirection.
        assert!(
            age.contains("`apprafter kubeconfig --refresh --target p`") && !age.contains('<'),
            "refresh recovers a lost key (WI-457): {age}"
        );
        // Review #8: a cache under another key names the refetch under the key there is.
        let other = hint(&fail(
            CheckId::KubeApiReachable,
            CheckFix::CacheUndecryptable {
                target: "p".into(),
                path: "/k/age.key".into(),
                key: CacheKeyView::SharedFile,
                retired_key: false,
            },
        ))
        .unwrap();
        for part in [
            "/k/age.key",
            "another key",
            "APPRAFTER_AGE_KEY",
            "`apprafter kubeconfig --refresh --target p`",
        ] {
            assert!(other.contains(part), "{part:?} missing: {other}");
        }
        let unreachable = hint(&fail(
            CheckId::KubeApiReachable,
            CheckFix::ClusterUnreachable {
                reason: KubeErrorKind::Unreachable,
            },
        ))
        .unwrap();
        assert_eq!(unreachable, KubectlFailure::Unreachable.hint().unwrap());
        let forbidden = hint(&fail(
            CheckId::KubeApiReachable,
            CheckFix::ClusterUnreachable {
                reason: KubeErrorKind::Forbidden,
            },
        ))
        .unwrap();
        assert!(
            forbidden.contains("--refresh --target <name>"),
            "{forbidden}"
        );
        let unauthorized = hint(&fail(
            CheckId::KubeApiReachable,
            CheckFix::ClusterUnreachable {
                reason: KubeErrorKind::Unauthorized,
            },
        ))
        .unwrap();
        assert_eq!(
            unauthorized, forbidden,
            "doctor words a 401 as it did before 401 and 403 were told apart (B70)"
        );
        let skipped = check(
            CheckId::KubeApiReachable,
            CheckStatus::Skipped,
            "t",
            Some("`kubectl` not found"),
            Some(CheckFix::InstallTool {
                tool: ToolId::Kubectl,
            }),
        );
        assert!(hint(&skipped).unwrap().contains("Checking environment"));
        assert!(hint(&fail(
            CheckId::NodeSshReachable,
            CheckFix::NodeUnreachable {
                address: "1.2.3.4".into()
            }
        ))
        .unwrap()
        .contains("1.2.3.4"));
        assert!(
            hint(&fail(CheckId::Dns, CheckFix::Dns { host: "h".into() }))
                .unwrap()
                .contains("`h`")
        );
    }

    /// D.4a T71: an Info row is a fact — `ℹ`, and in no total.
    #[test]
    fn an_info_row_is_a_fact_in_no_total() {
        let report = DoctorReport {
            target: None,
            groups: vec![CheckGroup {
                id: GroupId::ThisComputer,
                checks: vec![
                    check(
                        CheckId::Secrets,
                        CheckStatus::Info,
                        "Secrets in files (readable by any program running as you)",
                        None,
                        Some(CheckFix::ProtectSecrets),
                    ),
                    check(
                        CheckId::Tool,
                        CheckStatus::Pass,
                        "`kubectl` on PATH",
                        None,
                        None,
                    ),
                ],
            }],
        };
        let shown = plain(&render(&report));
        assert!(
            shown.contains(
                "  ℹ Secrets in files (readable by any program running as you)\n      hint: \
                 `apprafter lock on` encrypts them with your account password on this computer \
                 (Linux, macOS) or a separate lock password, plus a recovery key\n"
            ),
            "{shown}"
        );
        assert!(
            shown.ends_with(
                "1 checks: 1 passed. All good — ready for `apprafter init` / `apprafter apply`.\n"
            ),
            "{shown}"
        );
    }

    /// D.4a §3.13: each lock fix names the command that applies it.
    #[test]
    fn the_lock_fixes_name_their_commands() {
        let fail = |id, fix| check(id, CheckStatus::Fail, "t", None, Some(fix));
        assert_eq!(
            hint(&fail(
                CheckId::Secrets,
                CheckFix::FinishLock {
                    phase: SecretsMode::Locking
                }
            ))
            .unwrap(),
            "run `apprafter lock on` again to finish it, or `apprafter lock off` to back out of it"
        );
        assert_eq!(
            hint(&fail(
                CheckId::Secrets,
                CheckFix::FinishLock {
                    phase: SecretsMode::Unlocking
                }
            ))
            .unwrap(),
            "run `apprafter lock off` again to finish it"
        );
        assert_eq!(
            hint(&fail(
                CheckId::Secrets,
                CheckFix::FinishLock {
                    phase: SecretsMode::Rotating
                }
            ))
            .unwrap(),
            "run `apprafter lock rekey` or `apprafter lock recovery` again to finish it, or \
             `apprafter lock off` to return the secrets to files"
        );
        assert_eq!(
            hint(&fail(CheckId::TokenPresent, CheckFix::UnlockFirst)).unwrap(),
            "run `apprafter unlock`, then `apprafter doctor` again for the token and cluster checks"
        );
        let key = hint(&fail(
            CheckId::SshKeyExposure,
            CheckFix::ProtectSshKey {
                path: "/home/a/.ssh/id_ed25519".into(),
            },
        ))
        .unwrap();
        assert!(
            key.contains("`ssh-keygen -p -f /home/a/.ssh/id_ed25519`") && key.contains("ssh-agent"),
            "{key}"
        );
        for (why, part) in [
            (RenewWhy::TokenOutsideVault, "in clear on a locked store"),
            (
                RenewWhy::TokenInAnotherVault,
                "another target store's vault",
            ),
        ] {
            let h = hint(&fail(
                CheckId::TokenPresent,
                CheckFix::RenewToken {
                    target: "p".into(),
                    why,
                },
            ))
            .unwrap();
            assert!(
                h.contains(part)
                    && h.contains("`apprafter target add p --renew`")
                    && h.contains(
                        "(at a terminal it asks for the new token without showing it; in a \
                         script, `--token`)"
                    )
                    && !h.contains("--renew --token"),
                "{h}"
            );
        }
        let vault = hint(&fail(
            CheckId::KubeApiReachable,
            CheckFix::CacheUndecryptable {
                target: "p".into(),
                path: "/s/vault".into(),
                key: CacheKeyView::StoreVault,
                retired_key: false,
            },
        ))
        .unwrap();
        assert!(
            vault.contains("`apprafter kubeconfig --refresh --target p`")
                && !vault.contains("APPRAFTER_AGE_KEY"),
            "{vault}"
        );
    }

    /// WI-1042: a store record naming a retired key is worded as what the record says, with
    /// the same refetch — no APPRAFTER_AGE_KEY, no "another program" — while the ambiguous
    /// store-vault row does not attribute the mismatch to a particular cause.
    #[test]
    fn a_retired_store_key_is_said_as_the_record_says_it() {
        let fail = |fix| {
            check(
                CheckId::KubeApiReachable,
                CheckStatus::Fail,
                "t",
                None,
                Some(fix),
            )
        };
        let retired = hint(&fail(CheckFix::CacheUndecryptable {
            target: "p".into(),
            path: "/s/vault".into(),
            key: CacheKeyView::StoreVault,
            retired_key: true,
        }))
        .unwrap();
        assert!(retired.contains("the cache record names"), "{retired}");
        assert!(
            retired.contains("retired by an earlier key change"),
            "{retired}"
        );
        assert!(
            retired.contains("`apprafter kubeconfig --refresh --target p`"),
            "{retired}"
        );
        for not in ["APPRAFTER_AGE_KEY", "another program", "older AppRafter"] {
            assert!(!retired.contains(not), "{not:?} in {retired}");
        }
        // Without that evidence, neither a rotation nor a different writer is established.
        let ambiguous = hint(&fail(CheckFix::CacheUndecryptable {
            target: "p".into(),
            path: "/s/vault".into(),
            key: CacheKeyView::StoreVault,
            retired_key: false,
        }))
        .unwrap();
        assert_eq!(
            ambiguous,
            "the cached kubeconfig does not open with this store's key. The copy may be damaged \
             or encrypted with a different key. Run `apprafter kubeconfig --refresh --target p` to \
             fetch it from the node again under the store's key"
        );
    }

    /// D.4a T66 (d4a-f): every row a locked store skipped carries the unlock as its fix; its
    /// hint is printed once per report.
    #[test]
    fn the_unlock_hint_is_said_once() {
        let skipped = |id| {
            check(
                id,
                CheckStatus::Skipped,
                "t",
                Some("the target store is locked"),
                Some(CheckFix::UnlockFirst),
            )
        };
        let report = DoctorReport {
            target: Some("prod".into()),
            groups: vec![
                CheckGroup {
                    id: GroupId::Target,
                    checks: vec![skipped(CheckId::TokenFormat)],
                },
                CheckGroup {
                    id: GroupId::Cluster,
                    checks: vec![
                        skipped(CheckId::KubeApiReachable),
                        skipped(CheckId::NodeSshReachable),
                    ],
                },
            ],
        };
        let shown = plain(&render(&report));
        assert_eq!(
            shown.matches("hint: run `apprafter unlock`").count(),
            1,
            "{shown}"
        );
        assert_eq!(
            shown.matches("(the target store is locked)").count(),
            3,
            "{shown}"
        );
    }
}
