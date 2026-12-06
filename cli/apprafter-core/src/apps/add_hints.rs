// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Add flow's best-effort target hints (WI-1163): the two cluster facts the CLI's
//! `app add` wizard gathers beside its local manifest inspection (ADR 0044 / 2.9,
//! `commands/app.rs` `add_via_wizard`) — the PlatformStack's `spec.defaultEnvironment`
//! and the target's existing namespace names — as ONE typed read over the same [`Kube`]
//! seam, so Desktop's Add form can offer the same suggestions without a second
//! implementation of either read.
//!
//! The contract is BEST-EFFORT BY SHAPE, not by swallowed errors: the answer always
//! decodes, and each half independently says what it observed —
//!   * a read that ANSWERED carries its facts (a declared default; the namespace names,
//!     an empty list included — empty is the cluster's own answer, never a stand-in for
//!     unknown);
//!   * a read the cluster REFUSED (a 401/403's classified kind) says `denied` — the
//!     operator's credentials do not open that list, and nothing here implies a fact
//!     about what it would have listed;
//!   * a read that could not run at all (no cluster, no kubectl, a deadline) says
//!     `unknown` — no fact either way. An UNOBSERVED default is never reported as
//!     confirmed unset: absence of an answer is `unknown`, and only the stack's own
//!     answer (object present with the field unset, or the object honestly absent)
//!     reads as no declared default.
//!
//! Two independent reads, one open access, one cancel token: a cancellation is the
//! read's error (`Cancelled`), never folded into `unknown` — §4.12's cancelled run
//! answers the cancelled error, and the caller decides what a cancelled ask means.
//! Nothing here writes, registers or prepares: the hints ride BESIDE the Add form's
//! own prepare path and are never a prerequisite of it — a form with no hints (or
//! unknown ones) reviews and registers exactly as before.
//!
//! The namespace list reads the whole collection through the core's one `list` seam
//! (`KubeList` with an empty selector, the roll-up's own unfiltered shape) and carries
//! NAMES only — never raw objects, labels or statuses, so nothing secret-bearing
//! crosses an IPC. The default-environment read reuses the platform projection's own
//! `STACK` get (B11) and its typed `ClusterDefaults` fold — no second spelling of the
//! pointer, no duplicate full-stack read.
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{kube_error_kind, Kube, KubeErrorKind, KubeList, KubeScope};
use crate::platform;
use serde::Serialize;

/// The one unfiltered namespace list: `kubectl get namespaces -l "" -o json` — the
/// collection read the core's `list` seam already spells (`-l ""` stays its own
/// argument, as the roll-up lists today).
pub const NAMESPACES: KubeList<'static> = KubeList {
    resource: "namespaces",
    selector: "",
    scope: KubeScope::Default,
};

/// What the target says about `spec.defaultEnvironment` (ADR 0044): the four honest
/// arms, never folded. `unset` is an OBSERVED absence — the stack answered and names
/// no default (or holds no stack object at all, so nothing declares one); `unknown`
/// is no answer — an unobserved default is never dressed as unset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "defaultEnvironment", rename_all = "snake_case")]
pub enum DefaultEnvironmentHint {
    /// The PlatformStack answered and declares this default environment. A display
    /// hint only: a form shows it beside the operator's own choice and never commits
    /// an environment on its strength.
    Declared {
        /// `spec.defaultEnvironment`, as the stack wrote it.
        env: String,
    },
    /// The cluster answered its platform read: no default is declared (the field is
    /// unset, or the cluster holds no PlatformStack yet — bootstrap has not finished).
    Unset,
    /// The platform read was REFUSED by the cluster's own verdict (the classified
    /// 401/403 kind): whether a default is declared is not for these credentials to
    /// know.
    Denied {
        /// The classification kubectl's own stderr yielded.
        kind: KubeErrorKind,
    },
    /// The platform read could not run at all (no cluster, no kubectl, a deadline):
    /// no fact either way — never a claimed unset.
    Unknown,
}

/// What the target says about its existing namespaces: the three honest arms, never
/// folded. An answered EMPTY list is the cluster's own fact; a refusal and an
/// unrunnable read are their own arms — neither implies an empty or a full cluster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "namespaces", rename_all = "snake_case")]
pub enum NamespaceHint {
    /// The list answered: the names, sorted and deduplicated — an empty vec is the
    /// cluster's own empty answer.
    Listed {
        /// The names, sorted and deduplicated; empty is the cluster's own empty list.
        names: Vec<String>,
    },
    /// The list was REFUSED by the cluster's own verdict (the classified 401/403
    /// kind): the suggestions are not for these credentials to see. Type a namespace
    /// freely; nothing here needs the list.
    Denied {
        /// The classification kubectl's own stderr yielded.
        kind: KubeErrorKind,
    },
    /// The list could not run at all (no cluster, no kubectl, a deadline): no
    /// suggestions are known — and no emptiness is claimed either.
    Unknown,
}

/// The one typed answer both Add-form hints fold into: each half is read
/// independently, and each half carries its own honest arm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AddHints {
    /// The PlatformStack's default environment, as observed (or not).
    pub default_environment: DefaultEnvironmentHint,
    /// The target's existing namespace names, as observed (or not).
    pub namespaces: NamespaceHint,
}

/// How a read's error lands in its half's honest arms: the cluster's own 401/403
/// refusal is `denied` with the classified kind AS CLASSIFIED (a 401 stays
/// `unauthorized`, a 403 `forbidden` — the operator's credential is the fact);
/// everything else (no cluster, no kubectl, a deadline, an unserved kind) is no fact
/// at all — `None` maps to the half's `unknown`, never to a claimed unset or empty.
fn refused_or_unknown(e: &CoreError) -> Option<KubeErrorKind> {
    match kube_error_kind(e) {
        Some(kind @ (KubeErrorKind::Forbidden | KubeErrorKind::Unauthorized)) => Some(kind),
        _ => None,
    }
}

/// The two hints over an OPEN access (the borrowed-kube order `top` and `platform`
/// read with): one `get` of the stack through the platform projection's own constant,
/// one `list` of the namespaces — each half independent, each half its own honest
/// arm. `Err` is only a cancellation (or the access's own cancel-shaped end): the
/// hints themselves never fail the read.
pub fn read_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<AddHints> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    let default_environment = match kube.get(&platform::STACK, cancel) {
        // The stack answered. `None` is the cluster's own "no such object" — observed
        // absence: nothing on this target declares a default (bootstrap has not put a
        // PlatformStack there yet), which is an unset fact, never an unobserved one.
        Ok(stack) => match stack {
            Some(stack) => match platform::detail(&stack).defaults.default_environment {
                Some(env) => DefaultEnvironmentHint::Declared { env },
                None => DefaultEnvironmentHint::Unset,
            },
            None => DefaultEnvironmentHint::Unset,
        },
        Err(e) if matches!(e, CoreError::Cancelled) => return Err(CoreError::Cancelled),
        Err(e) => match refused_or_unknown(&e) {
            Some(kind) => DefaultEnvironmentHint::Denied { kind },
            None => DefaultEnvironmentHint::Unknown,
        },
    };
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    let namespaces = match kube.list(&NAMESPACES, cancel) {
        Ok(items) => {
            let mut names: Vec<String> = items
                .iter()
                .filter_map(|it| {
                    it.pointer("/metadata/name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .collect();
            names.sort();
            names.dedup();
            NamespaceHint::Listed { names }
        }
        Err(e) if matches!(e, CoreError::Cancelled) => return Err(CoreError::Cancelled),
        Err(e) => match refused_or_unknown(&e) {
            Some(kind) => NamespaceHint::Denied { kind },
            None => NamespaceHint::Unknown,
        },
    };
    Ok(AddHints {
        default_environment,
        namespaces,
    })
}
