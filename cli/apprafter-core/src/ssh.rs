// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SSH public keys (D.3 overview §3.7.4): the shapes a target's key and the key picker show,
//! [`public_key_candidates`] (what the picker offers), [`inspect_key`] (what a stored key path
//! holds) and [`check_readable`] (the check before a key path is saved). The key body is never
//! stored, only its path. A key is an OpenSSH public key line or nothing
//! (`cli_core::ssh_key`, GOTCHA-149): the provider is sent whatever the file holds, so a
//! private key is refused by name and never shown as a key.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use cli_core::ssh_key::{parse_public_key, KeySource, NotAPublicKey};

use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::lock::limits::{b64_decode, public_key_text, ssh_key_self_facts};

/// A target's SSH public key as the clients show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SshKeyInfo {
    pub path: String,
    /// The path with the home directory shown as `~/`.
    pub display: String,
    pub exists: bool,
    /// The key type, e.g. `ssh-ed25519`, when the file reads as an OpenSSH public key; never
    /// otherwise.
    pub algo: Option<String>,
    /// Why the file cannot be the target's key; `None` when it is a public key.
    pub problem: Option<SshKeyProblem>,
}

/// A public key found under `~/.ssh`, offered by the key picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SshKeyCandidate {
    pub path: String,
    pub display: String,
    pub algo: Option<String>,
    pub comment: Option<String>,
}

/// Why an SSH key path cannot be used. [`CoreError::SshKeyUnreadable`] carries the first two
/// (a key file `check_readable` cannot read); a file it reads that is not a public key is
/// `CliError::SshKeyNotPublic`. [`inspect_key`] reports any of the four.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SshKeyProblem {
    Missing,
    Unreadable,
    /// A private key: its public half is the `.pub` file next to it.
    PrivateKey,
    /// Readable, and not one OpenSSH public key line.
    NotPublicKey,
}

impl SshKeyProblem {
    /// The snake_case name the desktop's error fields carry.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Unreadable => "unreadable",
            Self::PrivateKey => "private_key",
            Self::NotPublicKey => "not_public_key",
        }
    }

    /// The CLI's `verify_ssh_key_readable` texts, and `CliError::SshKeyNotPublic`'s.
    pub fn message(self, path: &str, error: Option<&str>) -> String {
        match self {
            Self::Missing => format!("SSH key path `{path}` does not exist"),
            Self::Unreadable => format!(
                "SSH key `{path}` is not readable: {}",
                error.unwrap_or("unknown error")
            ),
            // The message names no source (only the help differs by it).
            Self::PrivateKey | Self::NotPublicKey => {
                not_public(self, Path::new(path), KeySource::TargetFile).to_string()
            }
        }
    }
}

/// The refusal of a readable key file at `path` that is not a public key, given for a new or an
/// existing target (`source`).
fn not_public(problem: SshKeyProblem, path: &Path, source: KeySource) -> cli_core::CliError {
    let why = if problem == SshKeyProblem::PrivateKey {
        NotAPublicKey::PrivateKey
    } else {
        NotAPublicKey::Other
    };
    why.refusal(cli_core::ssh_key::file_origin(path), source)
}

impl From<NotAPublicKey> for SshKeyProblem {
    fn from(why: NotAPublicKey) -> Self {
        match why {
            NotAPublicKey::PrivateKey => Self::PrivateKey,
            NotAPublicKey::Other => Self::NotPublicKey,
        }
    }
}

/// A typed key path with a leading `~/` (and on Windows `~\`, PowerShell's spelling) expanded
/// into `home` (the context's home directory), as a shell would before the CLI saw it: the CLI
/// wizard's typed path and the desktop's (whose field suggests `~/.ssh/id_ed25519.pub`) both pass
/// through here before a key is inspected or saved, so the stored path is the absolute one.
/// Other tilde forms (`~user/`) are left as typed, so the path stays predictable; with no home,
/// the input is returned as typed. A separator is what [`std::path::is_separator`] says: `/`, and
/// on Windows `\` too — on Unix a `\` is a filename character.
pub fn expand_tilde(input: &str, home: Option<&Path>) -> PathBuf {
    let rest = input
        .strip_prefix('~')
        .filter(|rest| rest.starts_with(std::path::is_separator));
    if let (Some(rest), Some(home)) = (rest, home) {
        // One component per `join`, so the platform's separator sits between each of them: the
        // saved path reads `C:\Users\a\.ssh\id.pub` on Windows, not `…\.ssh/id.pub`.
        return rest
            .split(std::path::is_separator)
            .filter(|part| !part.is_empty())
            .fold(home.to_path_buf(), |path, part| path.join(part));
    }
    PathBuf::from(input)
}

/// An OpenSSH public key's algo and comment; neither for anything else.
fn parse_key(body: &str) -> (Option<String>, Option<String>) {
    match parse_public_key(body) {
        Ok(line) => (Some(line.algo), line.comment),
        Err(_) => (None, None),
    }
}

/// `<home>/.ssh/*.pub` (files only, no recursion), sorted by path. No home, no directory, or a
/// directory that cannot be listed is an empty list (the wizard then offers a typed path).
pub fn public_key_candidates(ctx: &Context) -> CoreResult<Vec<SshKeyCandidate>> {
    let Some(dir) = ctx.home_dir().map(|h| h.join(".ssh")) else {
        return Ok(Vec::new());
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("pub"))
        .collect();
    paths.sort();
    Ok(paths
        .into_iter()
        .map(|p| {
            let (algo, comment) = std::fs::read_to_string(&p)
                .map(|b| parse_key(&b))
                .unwrap_or((None, None));
            SshKeyCandidate {
                path: p.display().to_string(),
                display: cli_core::paths::abbreviate_home(&p, ctx.home_dir()),
                algo,
                comment,
            }
        })
        .collect())
}

/// What the key file at `path` holds. Never fails on a missing, unreadable or wrong file:
/// `exists`, `algo` and `problem` say what was found — `algo` only for a public key.
pub fn inspect_key(ctx: &Context, path: &Path) -> CoreResult<SshKeyInfo> {
    let (algo, problem) = match std::fs::read_to_string(path) {
        Ok(body) => match parse_public_key(&body) {
            Ok(line) => (Some(line.algo), None),
            Err(why) => (None, Some(why.into())),
        },
        Err(_) if !path.exists() => (None, Some(SshKeyProblem::Missing)),
        Err(_) => (None, Some(SshKeyProblem::Unreadable)),
    };
    Ok(SshKeyInfo {
        path: path.display().to_string(),
        display: cli_core::paths::abbreviate_home(path, ctx.home_dir()),
        exists: path.exists(),
        algo,
        problem,
    })
}

/// The check `target add` and renew make before saving a key path (the body is never stored):
/// [`CoreError::SshKeyUnreadable`] when the file is missing or cannot be read, and
/// `CliError::SshKeyNotPublic` when it is a private key or anything but one OpenSSH public key
/// line — that file would be sent to the provider as is (GOTCHA-149). `source` says whether the
/// key is for a new target or an existing one, which decides the refusal's help.
pub fn check_readable(path: &Path, source: KeySource) -> CoreResult<()> {
    if !path.exists() {
        return Err(CoreError::SshKeyUnreadable {
            path: path.display().to_string(),
            problem: SshKeyProblem::Missing,
            error: None,
        });
    }
    let body = std::fs::read_to_string(path).map_err(|e| CoreError::SshKeyUnreadable {
        path: path.display().to_string(),
        problem: SshKeyProblem::Unreadable,
        error: Some(e.to_string()),
    })?;
    parse_public_key(&body)
        .map(|_| ())
        .map_err(|why| CoreError::Cli(not_public(why.into(), path, source)))
}

// ---------------------------------------------------------------------------
// The target's own key pair, for the desktop's node inspection (WI-974)
// ---------------------------------------------------------------------------

/// Why the target's configured public key (`config.ssh_key_path`, the one
/// `target show` displays) gives the desktop's node inspection no private identity.
/// Every reason is read from the pair's two files before any ssh runs, and none of
/// them leads to another key of the person's being tried: no scan of `~/.ssh`, no
/// agent, no fallback (B68, WI-974).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivateIdentityRefusal {
    /// The configured path is not a conventional `*.pub` name, so there is no
    /// conventional private half to resolve.
    NoConventionalPair { path: PathBuf },
    /// The configured file is missing, unreadable, or no longer one OpenSSH public
    /// key line: the stored path's pair cannot be resolved from facts.
    PublicKeyUnreadable { path: PathBuf },
    /// No file at the conventional private half's path.
    PrivateMissing { path: PathBuf },
    /// The file at the private half's path is no private key this core reads — never
    /// a `.pub` file standing in for one.
    PrivateUnreadable { path: PathBuf },
    /// The private half is encrypted, and the desktop never asks for a passphrase
    /// (B68, owner answer O-d3).
    PrivateEncrypted { path: PathBuf },
    /// The private half's public key is not the configured one: this is not the
    /// target's pair.
    PairMismatch { path: PathBuf },
    /// The private half embeds no public key of its own (a legacy PEM form), so the
    /// pair cannot be proven from independent facts.
    PairUnprovable { path: PathBuf },
}

impl PrivateIdentityRefusal {
    /// The refusal in words, for the desktop's SSH-group reason. Paths only: no key
    /// material is ever quoted.
    pub fn message(&self) -> String {
        match self {
            Self::NoConventionalPair { path } => format!(
                "the target's SSH key `{}` is not a conventional `*.pub` public key \
                 file, so its private half cannot be resolved",
                path.display()
            ),
            Self::PublicKeyUnreadable { path } => format!(
                "the target's SSH key `{}` cannot be read as one OpenSSH public key, \
                 so its private half cannot be resolved",
                path.display()
            ),
            Self::PrivateMissing { path } => format!(
                "the private half of the target's SSH key is missing: no file at `{}`",
                path.display()
            ),
            Self::PrivateUnreadable { path } => format!(
                "the file at `{}` is not a private key OpenSSH reads, so the \
                 target's key pair cannot be resolved",
                path.display()
            ),
            Self::PrivateEncrypted { path } => format!(
                "the private half of the target's SSH key at `{}` is encrypted, and \
                 Desktop never asks for a passphrase",
                path.display()
            ),
            Self::PairMismatch { path } => format!(
                "the private key at `{}` is not the private half of the target's \
                 configured public key",
                path.display()
            ),
            Self::PairUnprovable { path } => format!(
                "the private key at `{}` carries no public key of its own, so Desktop \
                 cannot prove it is the private half of the target's configured public key",
                path.display()
            ),
        }
    }
}

/// The private identity for a target whose config stores the public key at `pub_path`
/// (WI-974): the conventional OpenSSH pair's private half — the same name without
/// `.pub`, in the same directory — checked readable, unencrypted, and proven of this
/// pair from the blob the private file itself embeds. The `.pub` file is never used as
/// a signing key, and the mapping is one conventional name to one file, so it is never
/// ambiguous. Both files are read through bounded reads; no key bytes ever leave these
/// checks.
pub fn private_identity_for_configured(pub_path: &Path) -> Result<PathBuf, PrivateIdentityRefusal> {
    if pub_path.extension().and_then(|e| e.to_str()) != Some("pub") {
        return Err(PrivateIdentityRefusal::NoConventionalPair {
            path: pub_path.to_path_buf(),
        });
    }
    // The stored file must still be one public key line (`check_readable`'s rule at
    // save time), read bounded like the private half (WI-974 correction); its wire blob
    // is what the private half has to carry.
    let body = public_key_text(pub_path)
        .map_err(|_| PrivateIdentityRefusal::PublicKeyUnreadable {
            path: pub_path.to_path_buf(),
        })?
        .ok_or(PrivateIdentityRefusal::PublicKeyUnreadable {
            path: pub_path.to_path_buf(),
        })?;
    parse_public_key(&body).map_err(|_| PrivateIdentityRefusal::PublicKeyUnreadable {
        path: pub_path.to_path_buf(),
    })?;
    let Some(expected) = configured_blob(&body) else {
        return Err(PrivateIdentityRefusal::PublicKeyUnreadable {
            path: pub_path.to_path_buf(),
        });
    };
    let mut private = pub_path.to_path_buf();
    private.set_extension("");
    // Absent and unreadable stay distinct, as `SshUnread::key_refusal` reads them.
    if matches!(
        std::fs::symlink_metadata(&private),
        Err(e) if e.kind() == io::ErrorKind::NotFound
    ) {
        return Err(PrivateIdentityRefusal::PrivateMissing { path: private });
    }
    let facts = match ssh_key_self_facts(&private) {
        Ok(Some(facts)) => facts,
        // Not one private key format the core reads — a `.pub` body included: the
        // public half is never a signing key.
        _ => return Err(PrivateIdentityRefusal::PrivateUnreadable { path: private }),
    };
    if !facts.unencrypted {
        return Err(PrivateIdentityRefusal::PrivateEncrypted { path: private });
    }
    // The pair's proof is independent (WI-974 correction): only the blob the private
    // file itself embeds counts. A legacy PEM form embeds none and proves nothing —
    // nothing in this codebase derives a public key from a private one — so it refuses
    // rather than compare the configured `.pub` to itself.
    let Some(blob) = facts.public_blob else {
        return Err(PrivateIdentityRefusal::PairUnprovable { path: private });
    };
    if blob != expected {
        return Err(PrivateIdentityRefusal::PairMismatch { path: private });
    }
    Ok(private)
}

/// The configured public key line's wire blob: its base64 key field.
fn configured_blob(body: &str) -> Option<Vec<u8>> {
    body.split_whitespace().nth(1).and_then(b64_decode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_readable_types_missing_and_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope.pub");
        match check_readable(&missing, KeySource::TargetFile).unwrap_err() {
            CoreError::SshKeyUnreadable {
                problem: SshKeyProblem::Missing,
                error: None,
                ..
            } => {}
            other => panic!("{other:?}"),
        }
        // a directory cannot be read as a key
        match check_readable(dir.path(), KeySource::TargetFile).unwrap_err() {
            CoreError::SshKeyUnreadable {
                problem: SshKeyProblem::Unreadable,
                error: Some(_),
                ..
            } => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn candidates_are_the_pub_files_under_home_ssh_sorted_with_algo_and_comment() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::write(ssh.join("work.pub"), "ssh-ed25519 AAAA me@work\n").unwrap();
        std::fs::write(ssh.join("bare.pub"), "ssh-rsa AAAA\n").unwrap();
        std::fs::write(ssh.join("junk.pub"), "garbage\n").unwrap();
        std::fs::write(ssh.join("id_ed25519"), "PRIVATE").unwrap();
        // no recursion, and a directory is no key even when its name ends in `.pub`
        std::fs::create_dir_all(ssh.join("old.pub")).unwrap();
        std::fs::create_dir_all(ssh.join("sub")).unwrap();
        std::fs::write(ssh.join("sub").join("nested.pub"), "ssh-rsa AAAA x").unwrap();
        let ctx = Context::for_desktop("/unused".into(), "http://unused")
            .with_home_dir(Some(home.path().into()));
        let c = public_key_candidates(&ctx).unwrap();
        // `~/.ssh\bare.pub` on CI's windows-latest leg (read_dir joins with the OS separator)
        let shown = |f: &str| format!("~/{}", std::path::Path::new(".ssh").join(f).display());
        let got: Vec<_> = c
            .iter()
            .map(|k| (k.display.clone(), k.algo.as_deref(), k.comment.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                (shown("bare.pub"), Some("ssh-rsa"), None),
                (shown("junk.pub"), None, None),
                (shown("work.pub"), Some("ssh-ed25519"), Some("me@work"))
            ]
        );
        assert_eq!(c[0].path, ssh.join("bare.pub").display().to_string());
    }

    #[test]
    fn no_home_or_no_ssh_dir_is_no_candidates() {
        let ctx = Context::for_desktop("/unused".into(), "http://unused").with_home_dir(None);
        assert!(public_key_candidates(&ctx).unwrap().is_empty());
        let empty = tempfile::tempdir().unwrap();
        let ctx = ctx.with_home_dir(Some(empty.path().into()));
        assert!(public_key_candidates(&ctx).unwrap().is_empty());
    }

    /// `~/` expands against the context's home and nothing else: no home leaves the input as
    /// typed, and `~user/` is never expanded.
    #[test]
    fn tilde_expands_against_the_contexts_home_only() {
        let home = Path::new("/home/op");
        assert_eq!(
            expand_tilde("~/.ssh/k.pub", Some(home)),
            PathBuf::from("/home/op/.ssh/k.pub")
        );
        assert_eq!(
            expand_tilde("~/.ssh/k.pub", None),
            PathBuf::from("~/.ssh/k.pub")
        );
        assert_eq!(expand_tilde("~bob/k", Some(home)), PathBuf::from("~bob/k"));
        assert_eq!(
            expand_tilde("/etc/ssh/host_key.pub", Some(home)),
            PathBuf::from("/etc/ssh/host_key.pub")
        );
        // Written with the platform's separator throughout (the display a GUI shows and a
        // config file keeps), whatever separator the input used after `~`.
        assert_eq!(
            expand_tilde("~/.ssh//k.pub", Some(home))
                .display()
                .to_string(),
            home.join(".ssh").join("k.pub").display().to_string()
        );
    }

    /// D.3d follow-up: `~\` is how a path under the home is typed on Windows (PowerShell's
    /// spelling); there it expands as `~/` does, every component joined with the platform's
    /// separator, whichever separator the input used.
    #[cfg(windows)]
    #[test]
    fn a_backslash_after_the_tilde_expands_on_windows() {
        let home = Path::new(r"C:\Users\op");
        let expected = home.join(".ssh").join("k.pub").display().to_string();
        for typed in [
            r"~\.ssh\k.pub",
            r"~\.ssh/k.pub",
            r"~/.ssh\k.pub",
            r"~\.ssh\\k.pub",
        ] {
            assert_eq!(
                expand_tilde(typed, Some(home)).display().to_string(),
                expected,
                "{typed}"
            );
        }
        assert_eq!(
            expand_tilde(r"~\.ssh\k.pub", None),
            PathBuf::from(r"~\.ssh\k.pub")
        );
    }

    /// On Unix a `\` is a filename character, never a separator: `~\…` is left as typed.
    #[cfg(not(windows))]
    #[test]
    fn a_backslash_after_the_tilde_stays_literal_off_windows() {
        let home = Path::new("/home/op");
        assert_eq!(
            expand_tilde(r"~\.ssh\k.pub", Some(home)),
            PathBuf::from(r"~\.ssh\k.pub")
        );
        assert_eq!(
            expand_tilde(r"~/.ssh\k.pub", Some(home)),
            home.join(r".ssh\k.pub")
        );
    }

    #[test]
    fn inspect_key_reports_a_missing_file_without_failing() {
        let ctx = Context::for_desktop("/unused".into(), "http://unused")
            .with_home_dir(Some("/home/op".into()));
        let k = inspect_key(&ctx, std::path::Path::new("/home/op/.ssh/gone.pub")).unwrap();
        assert_eq!(
            (k.display.as_str(), k.exists, k.algo, k.problem),
            ("~/.ssh/gone.pub", false, None, Some(SshKeyProblem::Missing))
        );
    }

    const PRIVATE: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjE=\n-----END OPENSSH PRIVATE KEY-----\n";

    /// GOTCHA-149: a private key's first line split into fields read as the type
    /// `-----BEGIN`, and the desktop showed it as a key. Only a public key has a type now, and
    /// the problem says why any other file is not one.
    #[test]
    fn inspect_key_names_a_type_only_for_a_public_key_and_says_why_not() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::for_desktop("/unused".into(), "http://unused")
            .with_home_dir(Some(dir.path().into()));
        let file = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            p
        };
        let seen = |p: &std::path::Path| {
            let k = inspect_key(&ctx, p).unwrap();
            (k.exists, k.algo, k.problem)
        };
        assert_eq!(
            seen(&file("id_ed25519", PRIVATE)),
            (true, None, Some(SshKeyProblem::PrivateKey))
        );
        assert_eq!(
            seen(&file("notes.pub", "not-a-key\n")),
            (true, None, Some(SshKeyProblem::NotPublicKey))
        );
        assert_eq!(
            seen(&file("id_ed25519.pub", "ssh-ed25519 AAAA me@host\n")),
            (true, Some("ssh-ed25519".into()), None)
        );
        assert_eq!(
            seen(dir.path()),
            (true, None, Some(SshKeyProblem::Unreadable)),
            "a directory cannot be read as a key"
        );
    }

    /// GOTCHA-149: add and renew refuse to save a path whose file is a private key (by name,
    /// pointing at the public half) or not a public key at all; the file is never quoted.
    #[test]
    fn check_readable_refuses_a_private_key_and_anything_but_a_public_key() {
        let dir = tempfile::tempdir().unwrap();
        for (body, private) in [(PRIVATE, true), ("ssh-dss AAAA old\n", false)] {
            let p = dir.path().join("key");
            std::fs::write(&p, body).unwrap();
            let err = check_readable(&p, KeySource::NewTargetFile).unwrap_err();
            let ui = crate::error::UiError::from(&err);
            assert_eq!(
                ui.code.as_deref(),
                Some("apprafter::target::ssh_key_not_public")
            );
            assert_eq!(
                ui.fields["privateKey"],
                serde_json::json!(private),
                "{body}"
            );
            assert!(!ui.message.contains(body.lines().nth(1).unwrap_or("AAAA")));
            assert!(
                ui.message
                    .starts_with(&format!("SSH key `{}` is ", p.display())),
                "{}",
                ui.message
            );
        }
        let p = dir.path().join("key.pub");
        std::fs::write(&p, "ssh-ed25519 AAAA me@host\n").unwrap();
        check_readable(&p, KeySource::NewTargetFile).unwrap();
    }

    // ---- WI-974: the target's configured pair → the desktop's private identity ----

    use crate::lock::limits::key_fixtures::{
        ALPHA_PRIVATE, ALPHA_PUBLIC, BETA_PRIVATE, BETA_PUBLIC, ENCRYPTED_PRIVATE,
        PKCS8_PLAIN_PRIVATE,
    };

    /// Writes `body` to `<dir>/<name>` and returns the path.
    fn key_file(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    /// The happy pair: the configured `.pub` resolves to the private half of the same
    /// stem — checked unencrypted and of this pair — and never to the `.pub` itself.
    #[test]
    fn a_configured_pub_resolves_its_own_private_half() {
        let dir = tempfile::tempdir().unwrap();
        let pub_path = key_file(dir.path(), "node-alpha.pub", ALPHA_PUBLIC);
        let private = key_file(dir.path(), "node-alpha", ALPHA_PRIVATE);
        assert_eq!(private_identity_for_configured(&pub_path).unwrap(), private);
    }

    /// A configured path that is not a conventional `*.pub` name gives no pair.
    #[test]
    fn a_configured_path_without_pub_extension_names_no_pair() {
        let dir = tempfile::tempdir().unwrap();
        let odd = key_file(dir.path(), "node-alpha", ALPHA_PUBLIC);
        match private_identity_for_configured(&odd).unwrap_err() {
            PrivateIdentityRefusal::NoConventionalPair { path } => assert_eq!(path, odd),
            other => panic!("{other:?}"),
        }
    }

    /// A configured file that is gone, or no longer one public key line, resolves no
    /// pair.
    #[test]
    fn an_unreadable_configured_key_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone.pub");
        match private_identity_for_configured(&missing).unwrap_err() {
            PrivateIdentityRefusal::PublicKeyUnreadable { path } => assert_eq!(path, missing),
            other => panic!("{other:?}"),
        }
        let junk = key_file(dir.path(), "junk.pub", "not a key line\n");
        assert_eq!(
            private_identity_for_configured(&junk).unwrap_err(),
            PrivateIdentityRefusal::PublicKeyUnreadable { path: junk }
        );
    }

    /// No file at the private half's path: missing, distinctly.
    #[test]
    fn a_missing_private_half_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let pub_path = key_file(dir.path(), "node-alpha.pub", ALPHA_PUBLIC);
        match private_identity_for_configured(&pub_path).unwrap_err() {
            PrivateIdentityRefusal::PrivateMissing { path } => {
                assert_eq!(path, dir.path().join("node-alpha"))
            }
            other => panic!("{other:?}"),
        }
    }

    /// An encrypted private half refuses: the desktop never asks for a passphrase.
    #[test]
    fn an_encrypted_private_half_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let pub_path = key_file(dir.path(), "node-alpha.pub", ALPHA_PUBLIC);
        key_file(dir.path(), "node-alpha", ENCRYPTED_PRIVATE);
        match private_identity_for_configured(&pub_path).unwrap_err() {
            PrivateIdentityRefusal::PrivateEncrypted { path } => {
                assert_eq!(path, dir.path().join("node-alpha"))
            }
            other => panic!("{other:?}"),
        }
    }

    /// A private half this core cannot read — garbage, or the `.pub` file's body
    /// sitting at the private name — refuses: a `.pub` file is never a signing key.
    #[test]
    fn an_unknown_private_file_refuses_never_the_pub_body() {
        let dir = tempfile::tempdir().unwrap();
        let pub_path = key_file(dir.path(), "node-alpha.pub", ALPHA_PUBLIC);
        key_file(dir.path(), "node-alpha", "not a private key\n");
        assert_eq!(
            private_identity_for_configured(&pub_path).unwrap_err(),
            PrivateIdentityRefusal::PrivateUnreadable {
                path: dir.path().join("node-alpha")
            }
        );
        // A second `.pub` at the private name (`node.pub.pub` → `node.pub`) is a
        // public key body at the private path: refused, never used as a signing key.
        let nested = key_file(dir.path(), "node.pub.pub", BETA_PUBLIC);
        key_file(dir.path(), "node.pub", BETA_PUBLIC);
        assert_eq!(
            private_identity_for_configured(&nested).unwrap_err(),
            PrivateIdentityRefusal::PrivateUnreadable {
                path: dir.path().join("node.pub")
            }
        );
    }

    /// A private half whose public key is not the configured one is a mismatched
    /// pair: refused, never tried against the node.
    #[test]
    fn a_mismatched_private_half_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let pub_path = key_file(dir.path(), "node-alpha.pub", ALPHA_PUBLIC);
        key_file(dir.path(), "node-alpha", BETA_PRIVATE);
        match private_identity_for_configured(&pub_path).unwrap_err() {
            PrivateIdentityRefusal::PairMismatch { path } => {
                assert_eq!(path, dir.path().join("node-alpha"))
            }
            other => panic!("{other:?}"),
        }
    }

    /// WI-974 correction: a private half that embeds no public key of its own — a plain
    /// PKCS#8 PEM form, even with the matching `.pub` right beside it — proves no pair:
    /// refused, never accepted by comparing the configured `.pub` to itself.
    #[test]
    fn a_private_half_without_its_own_public_key_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let pub_path = key_file(dir.path(), "node-alpha.pub", ALPHA_PUBLIC);
        key_file(dir.path(), "node-alpha", PKCS8_PLAIN_PRIVATE);
        match private_identity_for_configured(&pub_path).unwrap_err() {
            PrivateIdentityRefusal::PairUnprovable { path } => {
                assert_eq!(path, dir.path().join("node-alpha"))
            }
            other => panic!("{other:?}"),
        }
    }

    /// WI-974 correction: the configured key is read bounded — a file past the bound is
    /// not a usable public key file and is never read whole.
    #[test]
    fn an_oversized_configured_key_is_refused_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let mut body = String::from("ssh-ed25519 AQIDBA== node-alpha@apprafter\n");
        body.push_str(&"x".repeat(8 << 10));
        let pub_path = key_file(dir.path(), "node-alpha.pub", &body);
        key_file(dir.path(), "node-alpha", ALPHA_PRIVATE);
        assert_eq!(
            private_identity_for_configured(&pub_path).unwrap_err(),
            PrivateIdentityRefusal::PublicKeyUnreadable { path: pub_path }
        );
    }

    /// WI-974 review: an ordinary symlink to a regular key file is a usable pair — only
    /// a nonregular final target is refused, before any read.
    #[cfg(unix)]
    #[test]
    fn an_ordinary_symlink_to_a_regular_pair_resolves() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("real.pub"), ALPHA_PUBLIC).unwrap();
        std::fs::write(dir.path().join("real"), ALPHA_PRIVATE).unwrap();
        let pub_path = dir.path().join("node-alpha.pub");
        std::os::unix::fs::symlink(dir.path().join("real.pub"), &pub_path).unwrap();
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("node-alpha")).unwrap();
        assert_eq!(
            private_identity_for_configured(&pub_path).unwrap(),
            dir.path().join("node-alpha")
        );
    }

    /// Every refusal's words name the file and say what is wrong — never key bytes.
    #[test]
    fn refusals_word_the_pair_problem_with_paths_only() {
        let dir = tempfile::tempdir().unwrap();
        let pub_path = key_file(dir.path(), "odd", ALPHA_PUBLIC);
        let refusals = [
            PrivateIdentityRefusal::NoConventionalPair {
                path: pub_path.clone(),
            },
            PrivateIdentityRefusal::PublicKeyUnreadable {
                path: pub_path.clone(),
            },
            PrivateIdentityRefusal::PrivateMissing {
                path: dir.path().join("node-alpha"),
            },
            PrivateIdentityRefusal::PrivateUnreadable {
                path: dir.path().join("node-alpha"),
            },
            PrivateIdentityRefusal::PrivateEncrypted {
                path: dir.path().join("node-alpha"),
            },
            PrivateIdentityRefusal::PairMismatch {
                path: dir.path().join("node-alpha"),
            },
            PrivateIdentityRefusal::PairUnprovable {
                path: dir.path().join("node-alpha"),
            },
        ];
        for refusal in &refusals {
            let words = refusal.message();
            assert!(
                words.contains("target's SSH key")
                    || words.contains("target's key pair")
                    || words.contains("target's configured public key"),
                "{words}"
            );
            assert!(
                !words.contains("AQIDBA") && !words.contains("B3BlbnNz"),
                "no key material: {words}"
            );
        }
    }
}
