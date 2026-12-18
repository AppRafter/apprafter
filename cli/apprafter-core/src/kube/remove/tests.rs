// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1095's focused cases for the identity-conditional Remove transport, on the shell
//! fake (Unix) and on pure rules (every OS): the exact argv and the exact body bytes
//! both writes hand the pinned child; the door's refusals — blank identities, unsafe
//! object names, an empty reviewed finalizer list — BEFORE anything spawns; the
//! apiserver's verdicts the transport can prove (a 404, a 409, a 403, a 401); the
//! patched answer's OWN next identity; and every ambiguous end as Unknown — never a
//! claimed non-write, never a retry, never a leaked server sentence. No test measures
//! time (GOTCHA-332): a hung fake blocks on a FIFO nobody writes, and a test waits for
//! the fake's own markers.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::context::{Context, PathSource};
#[cfg(unix)]
use crate::kube::tests::{fake_kubectl, fifo, wait_for};
use crate::runtime::{materialise, MaterialisedKubeconfig};

const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

/// The reviewed identity the cases write against: a well-formed object name in Argo CD's
/// namespace, and the nonempty uid/resourceVersion a reviewed read answered.
const NAME: &str = "web-prod";
const UID: &str = "11111111-2222-3333-4444-555555555555";
const OTHER_UID: &str = "99999999-8888-7777-6666-555555555555";
const RV: &str = "124";
const FINALIZER: &str = "resources-finalizer.argoproj.argoproj.io";
const URL: &str = "/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/web-prod";

/// The fake's argv dump and the two owner-only tempfile copies it can make: `$8` is the
/// DELETE's body file (after `--kubeconfig <p> --request-timeout=<n>s delete --raw <url>
/// -f`), `$11` the patch file (after `… patch application.argoproj.io <name> -n argocd
/// --type=json --patch-file`). The builtin-only fake copies line by line, so a copy
/// carries one trailing newline the original lacks — the bytes in between are asserted
/// exact.
const DUMP_ARGV: &str = "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n";
const DUMP_KUBECONFIG: &str = "printf '%s' \"$KUBECONFIG\" > \"${0%/*}/kubeconfig-env\"\n";
const COPY_BODY: &str = concat!(
    ": > \"${0%/*}/body\"\n",
    "while IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\" >> \"${0%/*}/body\"; done < \"$8\"\n",
);
const COPY_PATCH: &str = concat!(
    ": > \"${0%/*}/patch\"\n",
    "while IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\" >> \"${0%/*}/patch\"; done < \"${11}\"\n",
);

/// A context whose only tool directory is `bin`, and a kubeconfig materialised in its
/// runtime dir; `kube()` once a kubectl is in `bin`.
struct Rig {
    #[allow(dead_code)]
    dir: tempfile::TempDir,
    bin: PathBuf,
    ctx: Context,
    file: MaterialisedKubeconfig,
}

fn rig(timeout: Duration) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let ctx = Context::for_desktop(dir.path().join("config"), "http://127.0.0.1:1")
        .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
        .with_request_timeout(timeout);
    let file = materialise(&ctx, YAML).unwrap();
    Rig {
        dir,
        bin,
        ctx,
        file,
    }
}

impl Rig {
    fn kube(&self) -> KubectlKube {
        KubectlKube::new(&self.ctx, &self.file).unwrap()
    }

    fn marker(&self) -> String {
        self.ctx
            .marker_location()
            .unwrap()
            .path()
            .display()
            .to_string()
    }

    fn kubeconfig(&self) -> String {
        self.file.path().display().to_string()
    }
}

/// A finished child's shape, for the pure classifiers.
fn finished(success: bool, stdout: &[u8], stderr: &str) -> Finished {
    Finished {
        success,
        exit: Some(if success { 0 } else { 1 }),
        stdout: stdout.to_vec(),
        stderr: stderr.to_string(),
    }
}

// -------------------------------------------------------------------------------------------
// The pure rules (every OS): the fixed endpoint, the two bodies, the two argvs, the
// verdict classifications.
// -------------------------------------------------------------------------------------------

/// The one endpoint: the fixed Argo Application path in Argo CD's namespace — the
/// object name its only variable part.
#[test]
fn the_only_endpoint_is_the_fixed_argo_applications_path() {
    assert_eq!(applications_url(NAME), URL);
}

/// The DeleteOptions carry BOTH preconditions: the reviewed uid AND the reviewed
/// resourceVersion — the server-side identity check the whole delete rests on.
#[test]
fn the_delete_options_carry_both_preconditions() {
    assert_eq!(
        delete_options(UID, RV),
        json!({
            "apiVersion": "v1",
            "kind": "DeleteOptions",
            "preconditions": { "uid": UID, "resourceVersion": RV },
        })
    );
}

/// The patch tests the reviewed uid, the reviewed resourceVersion and the EXACT reviewed
/// finalizers BEFORE the one replace clears them — and tests nothing else.
#[test]
fn the_finalizers_patch_tests_identity_before_it_changes_anything() {
    let finalizers = [FINALIZER.to_string(), "legacy.example/foo".to_string()];
    assert_eq!(
        finalizers_patch(UID, RV, &finalizers),
        json!([
            { "op": "test", "path": "/metadata/uid", "value": UID },
            { "op": "test", "path": "/metadata/resourceVersion", "value": RV },
            { "op": "test", "path": "/metadata/finalizers", "value": [FINALIZER, "legacy.example/foo"] },
            { "op": "replace", "path": "/metadata/finalizers", "value": [] },
        ])
    );
}

/// The two argvs, after the client's flags: the body by file path, never the identity
/// values in an argument beyond the fixed URL and the object name, and the caller adds
/// the marker pair LAST later.
#[test]
fn the_two_argvs_are_pinned() {
    assert_eq!(
        delete_args(URL, std::path::Path::new("/tmp/owner-only.json")),
        ["delete", "--raw", URL, "-f", "/tmp/owner-only.json"]
    );
    assert_eq!(
        patch_args(NAME, std::path::Path::new("/tmp/owner-only.json")),
        [
            "patch",
            "application.argoproj.io",
            NAME,
            "-n",
            "argocd",
            "--type=json",
            "--patch-file",
            "/tmp/owner-only.json",
            "-o",
            "json"
        ]
    );
}

/// The delete's classification, one rule: exit 0 is the acceptance; the Status
/// reasons kubectl ITSELF names are what the transport proves — `NotFound` even where
/// the message carries no English "not found", `Conflict`, and the standard 401/403
/// shapes; EVERY OTHER end — free-form text, a generic 422 or 5xx reason, an empty
/// stderr — is Unknown, because a delete may already have happened.
#[test]
fn a_finished_delete_is_classified_by_the_servers_verdict() {
    assert_eq!(deleted_of(&finished(true, b"", "")), KubeDeleted::Deleted);
    // The wire's wordless 404: the explicit reason names it without a "not found".
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "Error from server (NotFound): the server could not find the requested resource",
        )),
        KubeDeleted::AlreadyGone
    );
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "Error from server (Conflict): Operation cannot be fulfilled on \
             applications.argoproj.io \"web-prod\": the UID in the precondition does not \
             match the UID in the request",
        )),
        KubeDeleted::Conflict
    );
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "Error from server (Forbidden): applications.argoproj.io \"web-prod\" is forbidden",
        )),
        KubeDeleted::Refused {
            kind: KubeErrorKind::Forbidden
        }
    );
    // Both standard 401 shapes: the server Status reason and the client's own line.
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "Error from server (Unauthorized): the server has asked for credentials",
        )),
        KubeDeleted::Refused {
            kind: KubeErrorKind::Unauthorized
        }
    );
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "error: You must be logged in to the server (Unauthorized)",
        )),
        KubeDeleted::Refused {
            kind: KubeErrorKind::Unauthorized
        }
    );
    // Free-form not-found text outside a Status reason proves nothing.
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "something answered: the object was not found anywhere in the response",
        )),
        KubeDeleted::Unknown
    );
    // A 5xx or unrecognised reason that merely CONTAINS misleading words is no verdict.
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "Error from server (ServiceUnavailable): the server was unable to respond; \
             the object may be not found or the conflict unresolved",
        )),
        KubeDeleted::Unknown
    );
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "Error from server (InternalError): an internal error occurred \
             (unauthorized-looking text)",
        )),
        KubeDeleted::Unknown
    );
    assert_eq!(deleted_of(&finished(false, b"", "")), KubeDeleted::Unknown);
    assert_eq!(
        deleted_of(&finished(
            false,
            b"",
            "error: something nobody has seen before"
        )),
        KubeDeleted::Unknown
    );
}

/// A confirmed patch carries the response's OWN identity — and only when the answer
/// IS the reviewed object: an argoproj.io/v1alpha1 Application with the exact reviewed
/// name, Argo CD's namespace and uid, a NEW nonblank opaque resourceVersion distinct
/// from the reviewed one, and finalizers absent or genuinely empty. Every other
/// answer — retained or reintroduced or malformed finalizers, foreign or partial
/// metadata, the reviewed resourceVersion again, a lookalike document — is the
/// truthful IdentityUnknown, never a guessed follow-up.
#[test]
fn a_finished_patch_needs_the_responses_own_identity() {
    let patched = |stdout: &[u8]| finalizers_patched_of(&finished(true, stdout, ""), NAME, UID, RV);
    let answer = |metadata: Value| -> Vec<u8> {
        serde_json::to_vec(&json!({
            "apiVersion": "argoproj.io/v1alpha1",
            "kind": "Application",
            "metadata": metadata,
        }))
        .unwrap()
    };
    let want = |rv: &str| KubeFinalizersPatched::Patched {
        uid: UID.to_string(),
        resource_version: rv.to_string(),
    };
    // True positives: the cleared array — and an absent one — with the server's own
    // NEW resourceVersion (125 after the reviewed 124).
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID,
            "resourceVersion": "125", "finalizers": [],
        }))),
        want("125")
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID, "resourceVersion": "125",
        }))),
        want("125")
    );
    // kubectl's default (non-json) success output proves a patch but no identity.
    assert_eq!(
        patched(b"application.argoproj.io/web-prod patched\n"),
        KubeFinalizersPatched::IdentityUnknown
    );
    // A retained or reintroduced finalizer proves no cleared array.
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID,
            "resourceVersion": "125", "finalizers": [FINALIZER],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    // Malformed finalizer shapes are no cleared array either.
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID,
            "resourceVersion": "125", "finalizers": "[]",
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID,
            "resourceVersion": "125", "finalizers": null,
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    // Foreign metadata: another name, another namespace, another uid.
    assert_eq!(
        patched(&answer(json!({
            "name": "other-app", "namespace": "argocd", "uid": UID,
            "resourceVersion": "125", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "other-ns", "uid": UID,
            "resourceVersion": "125", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": OTHER_UID,
            "resourceVersion": "125", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    // Partial metadata: a missing name, namespace or uid proves nothing.
    assert_eq!(
        patched(&answer(json!({
            "namespace": "argocd", "uid": UID,
            "resourceVersion": "125", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "uid": UID,
            "resourceVersion": "125", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd",
            "resourceVersion": "125", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    // The reviewed resourceVersion again is NO new identity; a blank or whitespace
    // resourceVersion proves none either.
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID,
            "resourceVersion": RV, "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID,
            "resourceVersion": "", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(&answer(json!({
            "name": NAME, "namespace": "argocd", "uid": UID,
            "resourceVersion": " 125", "finalizers": [],
        }))),
        KubeFinalizersPatched::IdentityUnknown
    );
    // A lookalike document — wrong kind or wrong group-version — is no proof.
    assert_eq!(
        patched(
            &serde_json::to_vec(&json!({
                "apiVersion": "argoproj.io/v1beta1",
                "kind": "Application",
                "metadata": {
                    "name": NAME, "namespace": "argocd", "uid": UID,
                    "resourceVersion": "125", "finalizers": [],
                },
            }))
            .unwrap()
        ),
        KubeFinalizersPatched::IdentityUnknown
    );
    assert_eq!(
        patched(
            &serde_json::to_vec(&json!({
                "apiVersion": "v1",
                "kind": "Deployment",
                "metadata": {
                    "name": NAME, "namespace": "argocd", "uid": UID,
                    "resourceVersion": "125", "finalizers": [],
                },
            }))
            .unwrap()
        ),
        KubeFinalizersPatched::IdentityUnknown
    );
}

/// The patch's proven refusals: ONLY the Status reasons kubectl ITSELF names are
/// definitive — the explicit `Conflict` reason is the whole-patch-refused
/// nothing-changed verdict, the explicit `NotFound` reason is AlreadyGone, and the
/// standard 401/403 shapes are the classified kinds. A generic 422 carrying
/// test-failure words, or free-form text of any shape — including not-found, conflict
/// or auth phrases inside a 5xx — is NOT a verdict and stays Unknown.
#[test]
fn a_finished_patch_classifies_only_what_the_transport_proves() {
    let classified =
        |stderr: &str| finalizers_patched_of(&finished(false, b"", stderr), NAME, UID, RV);
    assert_eq!(
        classified(
            "Error from server (Conflict): Operation cannot be fulfilled on \
             applications.argoproj.io \"web-prod\"",
        ),
        KubeFinalizersPatched::Conflict
    );
    // A generic 422 with test-failure words: not a verdict — the transport cannot
    // prove from this text that nothing changed.
    assert_eq!(
        classified(
            "Error from server (Invalid): the server rejected our request due to an \
             error in our request: testing value /metadata/uid failed",
        ),
        KubeFinalizersPatched::Unknown
    );
    // Free-form test-failure words without any Status reason: not a verdict either.
    assert_eq!(
        classified("error: patch: test operation failed for /metadata/uid"),
        KubeFinalizersPatched::Unknown
    );
    // Wordless 404, and both 401 shapes.
    assert_eq!(
        classified(
            "Error from server (NotFound): the server could not find the requested resource",
        ),
        KubeFinalizersPatched::AlreadyGone
    );
    assert_eq!(
        classified(
            "Error from server (Forbidden): applications.argoproj.io \"web-prod\" is forbidden"
        ),
        KubeFinalizersPatched::Refused {
            kind: KubeErrorKind::Forbidden
        }
    );
    assert_eq!(
        classified("Error from server (Unauthorized): the server has asked for credentials"),
        KubeFinalizersPatched::Refused {
            kind: KubeErrorKind::Unauthorized
        }
    );
    assert_eq!(
        classified("error: You must be logged in to the server (Unauthorized)"),
        KubeFinalizersPatched::Refused {
            kind: KubeErrorKind::Unauthorized
        }
    );
    // A 5xx reason carrying not-found/auth words is not a verdict, and neither is an
    // unrecognised reason or no reason at all.
    assert_eq!(
        classified("Error from server (ServiceUnavailable): upstream not found; unauthorized hop",),
        KubeFinalizersPatched::Unknown
    );
    assert_eq!(classified(""), KubeFinalizersPatched::Unknown);
}

// -------------------------------------------------------------------------------------------
// The pinned child (Unix shell fake): the argv, the body bytes, the privacy, the door,
// the verdicts.
// -------------------------------------------------------------------------------------------

/// The WI-1095 argv/body/privacy pin for the conditional delete: the full configured
/// argv with the marker pair LAST, the fixed URL as the only address, `KUBECONFIG`
/// naming only the materialised copy, the DeleteOptions handed by owner-only tempfile
/// in the exact bytes the transport built, and the tempfile gone when the call returns.
/// The fake exits 0, so the answer is `Deleted`.
#[cfg(unix)]
#[test]
fn a_delete_sends_the_options_by_owner_only_tempfile_through_the_pinned_argv() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(&r.bin, &format!("{DUMP_ARGV}{DUMP_KUBECONFIG}{COPY_BODY}"));
    let verdict = r
        .kube()
        .delete_application(NAME, UID, RV, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeDeleted::Deleted);
    let argv = std::fs::read_to_string(r.bin.join("argv")).unwrap();
    let lines: Vec<&str> = argv.lines().collect();
    let kubeconfig = r.kubeconfig();
    let marker = r.marker();
    assert_eq!(lines[0], "--kubeconfig");
    assert_eq!(lines[1], kubeconfig);
    assert_eq!(lines[2], "--request-timeout=1s");
    assert_eq!(lines[3..6], ["delete", "--raw", URL]);
    assert_eq!(lines[6], "-f");
    let handed = lines[7];
    assert_eq!(lines[8..], ["--cache-dir", marker.as_str()]);
    // The child saw the DeleteOptions' exact bytes, by tempfile: the name appears only
    // in the fixed URL, and the uid/resourceVersion never reach the argv.
    let body = std::fs::read(r.bin.join("body")).unwrap();
    let mut want = serde_json::to_vec_pretty(&delete_options(UID, RV)).unwrap();
    want.push(b'\n');
    assert_eq!(body, want);
    assert!(!handed.contains(NAME), "{lines:?}");
    assert!(!handed.contains(UID), "{lines:?}");
    // Never the ambient kubeconfig, and the tempfile did not outlive the call.
    assert_eq!(
        std::fs::read_to_string(r.bin.join("kubeconfig-env")).unwrap(),
        kubeconfig
    );
    assert!(
        !std::path::Path::new(handed).exists(),
        "{handed} outlived the delete"
    );
}

/// The door: a blank or unsafe identity — name, uid or resourceVersion — is refused as
/// a typed Err BEFORE anything is built or spawned. The fake would dump its argv on any
/// run; the dump never appears.
#[cfg(unix)]
#[test]
fn blank_or_unsafe_identities_are_refused_before_anything_spawns() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(&r.bin, DUMP_ARGV);
    for (name, uid, rv) in [
        ("", UID, RV),
        ("   ", UID, RV),
        ("../escalate", UID, RV),
        ("web/prod", UID, RV),
        ("web prod", UID, RV),
        ("Web-Prod", UID, RV),
        ("-web-prod", UID, RV),
        ("web-prod-", UID, RV),
        ("web..prod", UID, RV),
        ("web-prod ", UID, RV),
        (&"a".repeat(254), UID, RV),
        (NAME, "", RV),
        (NAME, "  ", RV),
        (NAME, " 11111111-2222-3333-4444-555555555555", RV),
        (NAME, "11111111-2222-3333-4444-555555555555 ", RV),
        (NAME, UID, ""),
        (NAME, UID, "  "),
        (NAME, UID, " 124"),
        (NAME, UID, "124\n"),
    ] {
        match r
            .kube()
            .delete_application(name, uid, rv, &CancellationToken::new())
        {
            Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail,
            }) => assert!(
                detail.starts_with("remove refused before dispatch"),
                "{name:?}: {detail}"
            ),
            other => panic!("{name:?}/{uid:?}/{rv:?}: expected a refusal, got {other:?}"),
        }
    }
    assert!(
        !r.bin.join("argv").exists(),
        "a refused identity spawned kubectl"
    );
}

/// The door, patch side: an empty reviewed finalizer list (or one with a blank
/// finalizer) gives the patch nothing to test and nothing to remove — refused before
/// anything spawns.
#[cfg(unix)]
#[test]
fn an_empty_or_blank_finalizer_list_is_refused_before_anything_spawns() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(&r.bin, DUMP_ARGV);
    for finalizers in [
        Vec::new(),
        vec![String::new()],
        vec!["  ".to_string()],
        vec![FINALIZER.to_string(), String::new()],
        vec![format!("{FINALIZER} ")],
    ] {
        match r
            .kube()
            .remove_finalizers(NAME, UID, RV, &finalizers, &CancellationToken::new())
        {
            Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail,
            }) => assert!(
                detail.starts_with("remove refused before dispatch"),
                "{finalizers:?}: {detail}"
            ),
            other => panic!("{finalizers:?}: expected a refusal, got {other:?}"),
        }
    }
    assert!(
        !r.bin.join("argv").exists(),
        "a refused finalizer list spawned kubectl"
    );
}

/// The apiserver's definitive 404 is a confirmed disappearance — distinct from a
/// requested-but-unproven delete. The wire's real shape carries no English "not
/// found": the explicit `(NotFound)` Status reason is what names it.
#[cfg(unix)]
#[test]
fn a_not_found_delete_is_a_confirmed_disappearance() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        "printf '%s\\n' 'Error from server (NotFound): the server could not find the \
         requested resource' >&2\nexit 1\n",
    );
    let verdict = r
        .kube()
        .delete_application(NAME, UID, RV, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeDeleted::AlreadyGone);
}

/// The apiserver's definitive 409 — the preconditions refused — is the typed Conflict:
/// the object under that name no longer carries the reviewed identity, nothing was
/// deleted, and no server sentence rides on the verdict.
#[cfg(unix)]
#[test]
fn a_conflict_delete_is_the_precondition_refusal() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        "printf '%s\\n' 'Error from server (Conflict): Operation cannot be fulfilled on \
         applications.argoproj.io \"web-prod\": the UID in the precondition (uid \
         hush-hustle-9f3a) does not match the UID in the request' >&2\nexit 1\n",
    );
    let verdict = r
        .kube()
        .delete_application(NAME, UID, RV, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeDeleted::Conflict);
    let shown = format!("{verdict:?}");
    assert!(!shown.contains("hush-hustle-9f3a"), "{shown}");
}

/// A definitive pre-commit refusal — a 403 among them — is the classified kind ALONE:
/// the synthetic secret-looking token in the fixture's stderr must never appear in the
/// verdict or its Debug.
#[cfg(unix)]
#[test]
fn a_definitively_refused_delete_is_classified_and_leaks_nothing() {
    let r = rig(Duration::from_secs(1));
    let stderr = "Error from server (Forbidden): applications.argoproj.io \"web-prod\" is \
                  forbidden: User \"operator\" cannot delete resource \"applications\" \
                  (audit ref hush-hush-token-9f3a)";
    fake_kubectl(&r.bin, &format!("printf '%s\\n' '{stderr}' >&2\nexit 1\n"));
    let verdict = r
        .kube()
        .delete_application(NAME, UID, RV, &CancellationToken::new())
        .unwrap();
    assert_eq!(
        verdict,
        KubeDeleted::Refused {
            kind: KubeErrorKind::Forbidden
        }
    );
    let shown = format!("{verdict:?}");
    assert!(!shown.contains("hush-hush-token-9f3a"), "{shown}");
    assert!(!shown.contains("forbidden"), "{shown}");
}

/// A 401 is a definitive pre-commit refusal too — the classified kind alone.
#[cfg(unix)]
#[test]
fn an_unauthorized_delete_is_a_refused_kind() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        concat!(
            "printf '%s\\n' 'error: You must be logged in to the server (Unauthorized)' >&2\n",
            "exit 1\n",
        ),
    );
    let verdict = r
        .kube()
        .delete_application(NAME, UID, RV, &CancellationToken::new())
        .unwrap();
    assert_eq!(
        verdict,
        KubeDeleted::Refused {
            kind: KubeErrorKind::Unauthorized
        }
    );
}

/// A child that exits nonzero with an EMPTY stderr — the shape of an EOF after the
/// request was dispatched — is `Unknown`: a nonzero exit does NOT prove no delete.
/// The argv dump proves the child ran — dispatched, then gone without a verdict.
#[cfg(unix)]
#[test]
fn a_nonzero_end_with_no_verdict_delete_is_unknown() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(&r.bin, &format!("{DUMP_ARGV}exit 1\n"));
    let verdict = r
        .kube()
        .delete_application(NAME, UID, RV, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeDeleted::Unknown);
    assert!(r.bin.join("argv").exists());
}

/// A child killed at our deadline AFTER it was dispatched is `Unknown` — the request
/// may have been delivered — and the tempfile is still cleaned up. The hang is a FIFO
/// nobody writes (GOTCHA-332): the outcome is asserted, never the time it took.
#[cfg(unix)]
#[test]
fn a_delete_killed_at_the_deadline_is_unknown() {
    let r = rig(Duration::from_secs(1));
    fifo(&r.bin);
    fake_kubectl(
        &r.bin,
        &format!("{DUMP_ARGV}read line < \"${{0%/*}}/fifo\"\n"),
    );
    let verdict = r
        .kube()
        .delete_application(NAME, UID, RV, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeDeleted::Unknown);
    let argv = std::fs::read_to_string(r.bin.join("argv")).unwrap();
    let handed = argv.lines().nth(7).unwrap();
    assert!(
        !std::path::Path::new(handed).exists(),
        "{handed} outlived the delete"
    );
}

/// A cancel that lands while the child RUNS is `Unknown`, not `Cancelled`: the request
/// may have been delivered by then. The wait is for the fake's own `sent` marker —
/// dispatched, then hung, then stopped.
#[cfg(unix)]
#[test]
fn a_cancel_mid_flight_delete_is_unknown() {
    let r = rig(Duration::from_secs(60));
    fifo(&r.bin);
    fake_kubectl(
        &r.bin,
        &format!("{DUMP_ARGV}: > \"${{0%/*}}/sent\"\nread line < \"${{0%/*}}/fifo\"\n",),
    );
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let sent = r.bin.join("sent");
    let t = std::thread::spawn(move || {
        wait_for(&sent);
        trip.cancel();
    });
    let verdict = r.kube().delete_application(NAME, UID, RV, &cancel).unwrap();
    t.join().unwrap();
    assert_eq!(verdict, KubeDeleted::Unknown);
}

/// A cancel that landed BEFORE the delete is the typed error, and nothing was ever
/// dispatched: the fake never even wrote its argv dump — nothing was written.
#[cfg(unix)]
#[test]
fn a_cancel_before_the_delete_dispatches_nothing() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(&r.bin, DUMP_ARGV);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let got = r.kube().delete_application(NAME, UID, RV, &cancel);
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
    assert!(
        !r.bin.join("argv").exists(),
        "a pre-dispatch cancel spawned kubectl"
    );
}

/// The WI-1095 argv/body/privacy pin for the conditional finalizer removal: the full
/// configured argv with the marker pair LAST, the JSON Patch by owner-only tempfile in
/// the exact bytes the transport built, and the answer's OWN identity read from the
/// server's response — the fake answers resourceVersion 125 for the reviewed 124, and
/// the verdict carries 125, never 124.
#[cfg(unix)]
#[test]
fn a_patch_sends_the_json_patch_by_owner_only_tempfile_through_the_pinned_argv() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        &format!(
            "{DUMP_ARGV}{DUMP_KUBECONFIG}{COPY_PATCH}\
             printf '%s' '{{\"apiVersion\":\"argoproj.io/v1alpha1\",\"kind\":\"Application\",\
             \"metadata\":{{\"name\":\"web-prod\",\"namespace\":\"argocd\",\"uid\":\"{UID}\",\
             \"resourceVersion\":\"125\",\"finalizers\":[]}}}}'\n"
        ),
    );
    let finalizers = vec![FINALIZER.to_string()];
    let verdict = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &CancellationToken::new())
        .unwrap();
    assert_eq!(
        verdict,
        KubeFinalizersPatched::Patched {
            uid: UID.to_string(),
            resource_version: "125".to_string(),
        }
    );
    let argv = std::fs::read_to_string(r.bin.join("argv")).unwrap();
    let lines: Vec<&str> = argv.lines().collect();
    let kubeconfig = r.kubeconfig();
    let marker = r.marker();
    assert_eq!(lines[0], "--kubeconfig");
    assert_eq!(lines[1], kubeconfig);
    assert_eq!(lines[2], "--request-timeout=1s");
    assert_eq!(
        lines[3..10],
        [
            "patch",
            "application.argoproj.io",
            NAME,
            "-n",
            "argocd",
            "--type=json",
            "--patch-file"
        ]
    );
    let handed = lines[10];
    assert_eq!(lines[11..13], ["-o", "json"]);
    assert_eq!(lines[13..], ["--cache-dir", marker.as_str()]);
    // The child saw the JSON Patch's exact bytes, by tempfile: the identity values
    // never reach the argv.
    let patch = std::fs::read(r.bin.join("patch")).unwrap();
    let mut want = serde_json::to_vec_pretty(&finalizers_patch(UID, RV, &finalizers)).unwrap();
    want.push(b'\n');
    assert_eq!(patch, want);
    assert!(!handed.contains(UID), "{lines:?}");
    assert_eq!(
        std::fs::read_to_string(r.bin.join("kubeconfig-env")).unwrap(),
        kubeconfig
    );
    assert!(
        !std::path::Path::new(handed).exists(),
        "{handed} outlived the patch"
    );
}

/// Exit 0 without a provable next identity — kubectl's default success line — is the
/// truthful IdentityUnknown: the patch may have landed, and no follow-up delete gets a
/// guessed resourceVersion.
#[cfg(unix)]
#[test]
fn a_patched_answer_without_a_provable_identity_is_identity_unknown() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        "printf '%s\\n' 'application.argoproj.io/web-prod patched'\n",
    );
    let finalizers = vec![FINALIZER.to_string()];
    let verdict = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeFinalizersPatched::IdentityUnknown);
}

/// The apiserver's definitive 404 on the patch is AlreadyGone — the object is already
/// gone, nothing was patched. The wire's real shape carries no English "not found".
#[cfg(unix)]
#[test]
fn a_not_found_patch_is_already_gone() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        "printf '%s\\n' 'Error from server (NotFound): the server could not find the \
         requested resource' >&2\nexit 1\n",
    );
    let finalizers = vec![FINALIZER.to_string()];
    let verdict = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeFinalizersPatched::AlreadyGone);
}

/// The patch's proven nothing-changed refusal is the explicit `(Conflict)` Status
/// reason — the whole patch refused on a failed `test` op, whatever the sentence after
/// it says.
#[cfg(unix)]
#[test]
fn a_patch_conflict_reason_is_a_conflict() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        "printf '%s\\n' 'Error from server (Conflict): Operation cannot be fulfilled on \
         applications.argoproj.io \"web-prod\": the finalizers test failed' >&2\nexit 1\n",
    );
    let finalizers = vec![FINALIZER.to_string()];
    let verdict = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeFinalizersPatched::Conflict);
}

/// The misleading shape the real wire also produces: a generic 422 reason whose
/// message carries test-failure words. It proves nothing — the transport stays on
/// `Unknown` (the patch may or may not have landed), never a claimed
/// nothing-changed Conflict, and never a retry.
#[cfg(unix)]
#[test]
fn a_generic_invalid_patch_answer_is_unknown() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(
        &r.bin,
        &format!(
            "{DUMP_ARGV}printf '%s\\n' 'Error from server (Invalid): the server rejected \
             our request due to an error in our request: testing value /metadata/uid \
             failed' >&2\nexit 1\n"
        ),
    );
    let finalizers = vec![FINALIZER.to_string()];
    let verdict = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeFinalizersPatched::Unknown);
    // The patch was dispatched — the fake's argv dump proves it ran.
    assert!(r.bin.join("argv").exists());
}

/// A child that exits nonzero with an EMPTY stderr after the patch was dispatched is
/// `Unknown` — a nonzero exit does NOT prove no patch.
#[cfg(unix)]
#[test]
fn a_nonzero_end_with_no_verdict_patch_is_unknown() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(&r.bin, &format!("{DUMP_ARGV}exit 1\n"));
    let finalizers = vec![FINALIZER.to_string()];
    let verdict = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &CancellationToken::new())
        .unwrap();
    assert_eq!(verdict, KubeFinalizersPatched::Unknown);
    assert!(r.bin.join("argv").exists());
}

/// A cancel that landed BEFORE the patch is the typed error, and nothing was ever
/// dispatched: the fake never even wrote its argv dump — nothing was written.
#[cfg(unix)]
#[test]
fn a_cancel_before_the_patch_dispatches_nothing() {
    let r = rig(Duration::from_secs(1));
    fake_kubectl(&r.bin, DUMP_ARGV);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let finalizers = vec![FINALIZER.to_string()];
    let got = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &cancel);
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
    assert!(
        !r.bin.join("argv").exists(),
        "a pre-dispatch cancel spawned kubectl"
    );
}

/// A cancel that lands while the patch child RUNS is `Unknown`, not `Cancelled`: the
/// request may have been delivered by then, and nothing may retry it.
#[cfg(unix)]
#[test]
fn a_cancel_mid_flight_patch_is_unknown() {
    let r = rig(Duration::from_secs(60));
    fifo(&r.bin);
    fake_kubectl(
        &r.bin,
        &format!("{DUMP_ARGV}: > \"${{0%/*}}/sent\"\nread line < \"${{0%/*}}/fifo\"\n",),
    );
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let sent = r.bin.join("sent");
    let t = std::thread::spawn(move || {
        wait_for(&sent);
        trip.cancel();
    });
    let finalizers = vec![FINALIZER.to_string()];
    let verdict = r
        .kube()
        .remove_finalizers(NAME, UID, RV, &finalizers, &cancel)
        .unwrap();
    t.join().unwrap();
    assert_eq!(verdict, KubeFinalizersPatched::Unknown);
}
