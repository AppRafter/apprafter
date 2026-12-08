// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `FakeKube`: a cluster as a table of what `kubectl` would answer (D.5 overview §3.1, B60),
//! for the reports' tests on every OS. An answer is kubectl's own — stdout, an exit with its
//! stderr, or silence — and goes through the reading rules `KubectlKube` uses (the 404 and
//! selector rules, `raw`'s words, our own deadline), so a report tested here meets the errors
//! the real client makes and no other. Behind `test-support` and `cfg(test)`: never in a
//! shipped binary.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;

use super::networking::{
    platformstack_managed_fields_args, KubeNetworkingRead, PLATFORMSTACK_RESOURCE,
};
use super::rollback::{workload_cr_managed_fields_args, WORKLOAD_CR_RESOURCE};
use super::{
    create_of, get_of, list_of, no_answer, raw_args, raw_of, version_of, Finished, Kube,
    KubeCreate, KubeCreated, KubeErrorKind, KubeGet, KubeList, KubeRollback, KubeVersion,
    KUBECTL_GRACE,
};
use crate::cancel::CancellationToken;
use crate::context::DEFAULT_REQUEST_TIMEOUT;
use crate::error::{CoreError, CoreResult};

/// Our own deadline under a default context: the request timeout and the grace.
const DEADLINE: Duration =
    Duration::from_secs(DEFAULT_REQUEST_TIMEOUT.as_secs() + KUBECTL_GRACE.as_secs());

/// What kubectl does for one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeReply {
    /// Exits 0 with this on stdout.
    Out(String),
    /// Exits `exit` (non-zero) with this on stderr — a 401 is
    /// `"error: You must be logged in to the server (Unauthorized)\n"`, a 404 a `NotFound`
    /// line.
    Fail { exit: i32, stderr: String },
    /// Never answers: our own deadline passes (`unreachable`, "no answer within 12 s").
    Silent,
}

/// The calls a [`FakeKube`] got.
#[derive(Debug, Default)]
struct Seen {
    calls: Vec<Vec<String>>,
    unanswered: Vec<Vec<String>>,
}

/// A [`Kube`] that answers each call — keyed by its argv after the client's flags
/// ([`KubeGet::args`], [`KubeList::args`], [`raw_args`]) — from a table, and records every
/// call. A later answer for the same call replaces the earlier, so a case starts from a whole
/// cluster and changes one read. A call nothing answers is an `other` error and is recorded:
/// [`FakeKube::assert_all_answered`] then fails the case.
#[derive(Debug, Default)]
pub struct FakeKube {
    replies: BTreeMap<Vec<String>, FakeReply>,
    otherwise: Option<FakeReply>,
    seen: Mutex<Seen>,
    /// The one answer any create-only write gets (WI-1078): a run creates at most once,
    /// so one slot keys it — the tempfile path a real run would carry is dynamic, and
    /// the manifest itself is what a case asserts against.
    create_reply: Option<FakeReply>,
    /// Every manifest the create seam was handed, in order — the evidence exactly one
    /// matching Application was dispatched (and that a refusal or a cancel dispatched
    /// none).
    creates: Mutex<Vec<Value>>,
}

impl FakeKube {
    pub fn new() -> Self {
        Self::default()
    }

    /// `reply` for the call whose argv after the client's flags is `argv`.
    pub fn on(mut self, argv: Vec<String>, reply: FakeReply) -> Self {
        self.replies.insert(argv, reply);
        self
    }

    pub fn on_get(self, q: &KubeGet<'_>, reply: FakeReply) -> Self {
        self.on(q.args(), reply)
    }

    pub fn on_list(self, q: &KubeList<'_>, reply: FakeReply) -> Self {
        self.on(q.args(), reply)
    }

    pub fn on_raw(self, path: &str, reply: FakeReply) -> Self {
        self.on(raw_args(path), reply)
    }

    /// `reply` for every call no other answer names (a 401 on every read, say).
    pub fn otherwise(mut self, reply: FakeReply) -> Self {
        self.otherwise = Some(reply);
        self
    }

    /// `reply` for the create-only write (WI-1078), whatever tempfile path a real run
    /// would have named. `Silent` is the deadline shape: the write was dispatched and no
    /// definitive answer arrived — the ambiguity the executor must survive.
    pub fn on_create(mut self, reply: FakeReply) -> Self {
        self.create_reply = Some(reply);
        self
    }

    /// Every manifest the create seam was handed, in order. A case that expects one
    /// write asserts `len() == 1` and equality with the rendered Application.
    pub fn creates(&self) -> Vec<Value> {
        self.creates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every call it got, in order.
    pub fn calls(&self) -> Vec<Vec<String>> {
        self.seen().calls.clone()
    }

    /// The calls nothing answered, in order.
    pub fn unanswered(&self) -> Vec<Vec<String>> {
        self.seen().unanswered.clone()
    }

    /// Fails the case when a call went unanswered: a case that passed on the fake's own error
    /// would pin nothing real.
    #[track_caller]
    pub fn assert_all_answered(&self) {
        let unanswered = self.unanswered();
        assert!(
            unanswered.is_empty(),
            "FakeKube had no answer for: {}",
            unanswered
                .iter()
                .map(|argv| format!("`kubectl {}`", argv.join(" ")))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One call: the cancel first (as `KubectlKube` checks it before it spawns), then the
    /// table.
    fn answer(&self, argv: Vec<String>, cancel: &CancellationToken) -> CoreResult<Finished> {
        cancel.check()?;
        let reply = {
            let mut seen = self.seen();
            seen.calls.push(argv.clone());
            match self.replies.get(&argv).or(self.otherwise.as_ref()) {
                Some(reply) => reply.clone(),
                None => {
                    let shown = argv.join(" ");
                    seen.unanswered.push(argv);
                    return Err(CoreError::Kube {
                        kind: KubeErrorKind::Other,
                        detail: format!("FakeKube has no answer for `kubectl {shown}`"),
                    });
                }
            }
        };
        match reply {
            FakeReply::Out(stdout) => Ok(Finished {
                success: true,
                exit: Some(0),
                stdout: stdout.into_bytes(),
                stderr: String::new(),
            }),
            FakeReply::Fail { exit, stderr } => Ok(Finished {
                success: false,
                exit: Some(exit),
                stdout: Vec::new(),
                stderr,
            }),
            FakeReply::Silent => Err(no_answer(DEADLINE)),
        }
    }
}

impl Kube for FakeKube {
    /// The rollback prepare's managed-fields read is carried too (WI-1112):
    /// the same hook the real seam answers, so the prepare's FakeKube tests
    /// exercise the exact transport the access would use.
    fn rollback_reads(&self) -> Option<&dyn KubeRollback> {
        Some(self)
    }

    fn networking_reads(&self) -> Option<&dyn KubeNetworkingRead> {
        Some(self)
    }

    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        version_of(&self.answer(raw_args("/version"), cancel)?, 0)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        get_of(q.resource, &self.answer(q.args(), cancel)?)
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        list_of(q.resource, q.selector, &self.answer(q.args(), cancel)?)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        Ok(raw_of(path, &self.answer(raw_args(path), cancel)?))
    }
}

/// The rollback prepare's managed-fields CR read (WI-1112), over the same
/// answer vocabulary as the reads: keyed by the PINNED argv —
/// `get application.apprafter.io --show-managed-fields <name> -n <ns> -o
/// json` — and read back through the same B1 404 rule, so `Ok(None)` is only
/// ever the apiserver's own NotFound and a denied read stays the classified
/// `Err` it is. GET only: the fake has no write for this path to make.
impl KubeRollback for FakeKube {
    fn get_workload_cr_with_managed_fields(
        &self,
        name: &str,
        namespace: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>> {
        get_of(
            WORKLOAD_CR_RESOURCE,
            &self.answer(workload_cr_managed_fields_args(name, namespace), cancel)?,
        )
    }
}

impl KubeNetworkingRead for FakeKube {
    fn get_platformstack_with_managed_fields(
        &self,
        cancel: &CancellationToken,
    ) -> CoreResult<Option<Value>> {
        get_of(
            PLATFORMSTACK_RESOURCE,
            &self.answer(platformstack_managed_fields_args(), cancel)?,
        )
    }
}

/// The create-only write, over the same answer vocabulary as the reads (WI-1078). The
/// order mirrors the real seam: the cancel is checked BEFORE anything is dispatched —
/// a `Cancelled` here never even records a manifest — then the manifest is recorded
/// (dispatched) and the slot answers.
impl KubeCreate for FakeKube {
    fn create(&self, manifest: &Value, cancel: &CancellationToken) -> CoreResult<KubeCreated> {
        cancel.check()?;
        self.creates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(manifest.clone());
        // The synthetic key in the shared call order too (the real argv's tempfile path
        // is dynamic): a case can then pin the create's ORDER among the reads — the
        // rechecks before it, the post-create notice after it.
        self.seen().calls.push(vec![
            "create".to_string(),
            "--save-config".to_string(),
            "-f".to_string(),
            "-".to_string(),
        ]);
        let reply = self.create_reply.clone().ok_or_else(|| {
            // Same hygiene as an unanswered read: recorded, and
            // `assert_all_answered` fails the case unless the test names a
            // create reply.
            let mut seen = self.seen();
            seen.unanswered.push(vec![
                "create".to_string(),
                "--save-config".to_string(),
                "-f".to_string(),
                "-".to_string(),
            ]);
            CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: "FakeKube has no create reply".to_string(),
            }
        })?;
        Ok(match reply {
            FakeReply::Out(stdout) => create_of(&Finished {
                success: true,
                exit: Some(0),
                stdout: stdout.into_bytes(),
                stderr: String::new(),
            }),
            FakeReply::Fail { exit, stderr } => create_of(&Finished {
                success: false,
                exit: Some(exit),
                stdout: Vec::new(),
                stderr,
            }),
            // The real seam's deadline shape: the child ran and was stopped with no
            // definitive answer — exactly the ambiguity `Unknown` carries.
            FakeReply::Silent => KubeCreated::Unknown,
        })
    }
}
