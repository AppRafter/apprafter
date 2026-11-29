// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Rollback read transport (WI-1112), beside [`Kube`]'s plain reads — and
//! deliberately NOT a wider `get`: exactly ONE entry point, ONE wire shape, no
//! caller-supplied resource, and no write anywhere on the path. The one read
//! the rollback pin needs that a plain [`Kube::get`] cannot serve:
//!
//! * [`KubectlKube::get_workload_cr_with_managed_fields`] GETs ONE named
//!   workload's `apprafter.io/Application` CR in ONE named namespace WITH its
//!   actual `metadata.managedFields` — the CLI's own
//!   `kubectl get <resource> --show-managed-fields <name> -n <ns> -o json`
//!   argv ([`workload_cr_managed_fields_args`]). kubectl STRIPS
//!   `metadata.managedFields` from a plain `get -o json`, and a guard built
//!   on that stripped answer sees an empty owner list, concludes nobody owns
//!   the pin annotation, and can never fire — the shipped dead-guard defect
//!   the CLI fixed with exactly this flag (WI-1112: the Desktop twin must
//!   inherit the fix, not the defect).
//!
//! The read rides the SAME managed child as every read — the Tools-resolved
//! kubectl, `--kubeconfig <the materialised copy>` (never the ambient one),
//! the request timeout, the mandatory no-cache marker as the LAST argv
//! mutation (ADR 0072) — through [`KubectlKube::run`], and its answer is read
//! back through the SAME B1 404 rule ([`super::get_of`]): `Ok(None)` is only
//! ever the apiserver's own `NotFound` (an absent CR is a fact), while every
//! other failure — a 403 among them — is the read's own classified `Err`,
//! never folded into a fact and never read as absence. GET only: nothing
//! here patches, applies or deletes; the pin's write stays the CLI's for
//! now, and a later execute slice doors through its own transport.
//!
//! The path is crate-internal behind the [`KubeRollback`] seam (the test
//! seam is [`FakeKube`](super::FakeKube) answering the same pinned argv);
//! the shipping implementation is [`KubectlKube`], which answers
//! [`Kube::rollback_reads`](super::Kube::rollback_reads) so the prepare door
//! — which lives beside its siblings in `apps::rollback::prepare`, outside
//! the access's own module — can reach it through the access's one existing
//! read accessor without a second kubectl transport or an edit to
//! `cluster.rs`.

use serde_json::Value;

use super::{get_of, io_error, Kube, KubeGet, KubeScope, KubectlKube};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;

/// The ONE resource this transport reads — the workload's AppRafter
/// `Application` CR, pinned here: no caller argument can aim the read at
/// another kind.
pub const WORKLOAD_CR_RESOURCE: &str = "application.apprafter.io";

/// The EXACT argv of the pin's ownership-preserving CR read, after the
/// client's flags: `get application.apprafter.io --show-managed-fields <name>
/// -n <namespace> -o json`. The flag sits BEFORE the object name (the CLI's
/// own `kubectl_get_args` rule), so kubectl parses it as a flag rather than a
/// second positional resource.
pub fn workload_cr_managed_fields_args(name: &str, namespace: &str) -> Vec<String> {
    let mut argv = KubeGet {
        resource: WORKLOAD_CR_RESOURCE,
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
    .args();
    argv.insert(2, "--show-managed-fields".to_string());
    argv
}

/// The rollback prepare's one managed-fields read (WI-1112), beside
/// [`Kube`]'s plain reads: GET ONE named workload's AppRafter CR WITH its
/// actual `metadata.managedFields`, so the pin's ownership question is
/// answered from the apiserver's own answer and never from output a client
/// silently stripped. The pin's contract, kept narrow by construction:
///
/// * `Ok(Some)` is the CR as the apiserver holds it — managedFields
///   included;
/// * `Ok(None)` is the apiserver's own `NotFound` — an absent CR, a fact the
///   caller words its own way (a pin cannot create it);
/// * `Err` is every other end, classified (a 403 stays `Forbidden`): a
///   DENIED ownership answer is an error, never an ownerless one.
///
/// Only ever a GET: the trait carries no write, no retry and no second
/// resource.
pub trait KubeRollback: Kube {
    /// The workload CR named `name` in `namespace`, with managedFields.
    fn get_workload_cr_with_managed_fields(
        &self,
        name: &str,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>>;
}

impl KubeRollback for KubectlKube {
    fn get_workload_cr_with_managed_fields(
        &self,
        name: &str,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>> {
        let out = self
            .run(&workload_cr_managed_fields_args(name, namespace), cancel)?
            .map_err(io_error)?;
        get_of(WORKLOAD_CR_RESOURCE, &out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{kube_error_kind, FakeKube, FakeReply, KubeErrorKind};

    /// The argv is the CLI's own managed-fields getter: the flag BEFORE the
    /// object name, over the same `KubeGet` argv rule every read builds on.
    #[test]
    fn the_managed_fields_flag_sits_before_the_object_name() {
        assert_eq!(
            workload_cr_managed_fields_args("web", "shop"),
            [
                "get",
                "application.apprafter.io",
                "--show-managed-fields",
                "web",
                "-n",
                "shop",
                "-o",
                "json"
            ]
        );
    }

    /// The fake answers the PINNED argv through the same B1 404 rule the
    /// real seam reads back: a NotFound is `Ok(None)` (an absent CR is a
    /// fact), a 403 is the classified `Err` (a denied ownership answer is
    /// never an ownerless one), and a wrong-argv call is recorded and
    /// unanswered.
    #[test]
    fn the_fake_answers_the_pinned_argv_through_the_b1_rule() {
        let argv = workload_cr_managed_fields_args("web", "shop");
        let kube = FakeKube::new().on(
            argv.clone(),
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): applications.apprafter.io \
                         \"web\" not found"
                    .to_string(),
            },
        );
        assert_eq!(
            kube.get_workload_cr_with_managed_fields("web", "shop", &CancellationToken::new())
                .unwrap(),
            None
        );
        let kube = FakeKube::new().on(
            argv,
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (Forbidden): applications.apprafter.io \"web\" \
                         is forbidden"
                    .to_string(),
            },
        );
        match kube.get_workload_cr_with_managed_fields("web", "shop", &CancellationToken::new()) {
            Err(err) if kube_error_kind(&err) == Some(KubeErrorKind::Forbidden) => {}
            other => panic!("expected a classified Forbidden, got {other:?}"),
        }
        // The Forbidden call was ANSWERED (its classification is the fact),
        // and no other call went without one.
        assert!(kube.unanswered().is_empty(), "{:?}", kube.unanswered());
        assert_eq!(kube.calls().len(), 1);
    }
}
