// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's words (WI-782): render-time title/body pairs built from the
//! ACCEPTED typed facts of the diff leaves, ready for the later typed
//! inbox/store — nothing else. Every function borrows an immutable fact and
//! returns a fresh [`Words`] value: no fact is mutated, no string is kept,
//! nothing serializes, persists or sends ([`Words`] and [`ApprovalNotice`]
//! deliberately have no `Serialize` impl — words are never a wire or stored
//! type). In the approved templates `<t>` is the TARGET NAME, so every title
//! names its fact's target; the event time is the future inbox entry's `at`,
//! never a title slot, and the only rendered times are the gap template's
//! span bounds, kept explicit and dateless for unrepresentable epochs.
//! External free-text fragments (cause reason/message, condition
//! reason/message, plan classification, the runner stamp, the update
//! candidate) pass through the existing `redact::message_head` before
//! assembly, so every head is redacted over the FULL input and capped at
//! 160 Unicode scalars; identity fields (target, namespace/name, condition
//! type, registration labels) ride verbatim per the approved patterns.
//! Gap span bounds render through the existing `time::utc_at` — no clamp,
//! no fabricated clock. The pure B100 approval notice lives in the private
//! `words_notice` child, mounted and re-exported here. Unwired like the
//! other notifier leaves: the approved `#[path]` harness compiles it, and a
//! later leaf owns admission, storage, section navigation and OS delivery —
//! none claimed here.

use apprafter_core::rollup::AppRegistration;
use apprafter_desktop_ipc::{CheckGap, GapReason, InboxKind};

use super::applications::{DegradedFact, RecoveredFact, RecoveryReason};
use super::approvals::ApprovalFound;
use super::backup_completion::CompletionFact;
use super::backup_health::{BackupFailedFact, WarnFact};
use super::backup_integrity::IntegrityFailedFact;
use super::gaps::GapFact;
use super::inputs::ReachKind;
use super::platform::{ConditionFact, UpdateFact};
use super::reach::{BackOnlineFact, OfflineFact};
use super::redact::message_head;
use super::time::utc_at;

/// The pure B100 approval notice, this module's one private child: mounted
/// here and re-exported, so the harness compiles one words entry point.
#[path = "words_notice.rs"]
mod words_notice;

pub use words_notice::{approval_notice, carried_approval_notice, ApprovalNotice};

/// One notice's words, fully rendered: render-time output, never a wire or
/// stored type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    /// The entry's title.
    pub title: String,
    /// The entry's body; empty where the approved pattern names none.
    pub body: String,
}

/// The instant `epoch_ms` names, rendered as UTC; an unrepresentable epoch
/// stays an explicit number with an unknown date — never clamped or faked.
fn event_time(epoch_ms: u64) -> String {
    match utc_at(epoch_ms) {
        Some(at) => at.strftime("%Y-%m-%d %H:%M UTC").to_string(),
        None => format!("epoch {epoch_ms} ms (date unknown)"),
    }
}

/// The application's display name (B90): the real matching registration's
/// application plus its optional environment, else the CR's own
/// namespace/name. Nothing is invented: no logical name, no join or health
/// judgment — a naming failure just falls back to the identity.
fn app_display(registration: Option<&AppRegistration>, namespace: &str, name: &str) -> String {
    let app = registration.and_then(|reg| reg.application.as_deref());
    let env = registration.and_then(|reg| reg.environment.as_deref());
    match (app, env) {
        (Some(app), Some(env)) => format!("{app} ({env})"),
        (Some(app), None) => app.to_string(),
        _ => format!("{namespace}/{name}"),
    }
}

/// The body for a redacted free-text fragment: the accepted redactor's
/// message head, labeled `reason:`; an empty fragment says nothing.
fn reason_body(fragment: &str) -> String {
    let head = message_head(fragment);
    if head.is_empty() {
        String::new()
    } else {
        format!("reason: {head}")
    }
}

/// The degraded cause's words as ONE fragment: the fact's own reason code
/// and its message joined, so a single full-input redaction covers both and
/// neither part is dropped from the body.
pub(super) fn degraded_fragment(reason: &str, message: &str) -> String {
    let mut fragment = String::new();
    if !reason.is_empty() {
        fragment.push_str(reason);
    }
    if !message.is_empty() {
        if !fragment.is_empty() {
            fragment.push_str(": ");
        }
        fragment.push_str(message);
    }
    fragment
}

/// The captured gap reason's words (B92), the four answers, no more; the
/// target's name rides only where the reason names it. The words come from
/// the captured fact alone — no current store or lock mode is consulted or
/// accepted, so a historical span keeps the cause of its own moment.
fn gap_reason_words(reason: GapReason, target: &str) -> String {
    match reason {
        GapReason::Locked => "AppRafter was locked".to_string(),
        GapReason::NotRunning => "AppRafter was not running".to_string(),
        GapReason::StoreRefused => "the target store could not be used".to_string(),
        GapReason::TargetOff => format!("notifications were off for {target}"),
    }
}

/// The approval entry's words: `Approval needed on <target>` over
/// `ns/name · classification`, with the first-snapshot marker on an initial
/// fact (B93). The classification is external free text and is redacted like
/// every fragment; the OS notice is [`approval_notice`]'s separate answer.
pub fn approval_words(fact: &ApprovalFound) -> Words {
    let mut body = format!("{}/{}", fact.namespace, fact.name);
    let class = message_head(fact.classification.as_deref().unwrap_or_default());
    if !class.is_empty() {
        body.push_str(&format!(" · {class}"));
    }
    if fact.initial {
        body.push_str(" — already the case when AppRafter started checking");
    }
    Words {
        title: format!("Approval needed on {}", fact.target),
        body,
    }
}

/// The degraded entry's words: `<display> reports a problem on <target>`
/// over the cause's reason and message as one redacted head. The display
/// joins the fact's own registration when it carries one, else the CR
/// namespace/name; the raw occurrence mark never rides the words.
pub fn degraded_words(fact: &DegradedFact) -> Words {
    let display = app_display(fact.registration.as_ref(), &fact.namespace, &fact.name);
    Words {
        title: format!("{display} reports a problem on {}", fact.target),
        body: reason_body(&degraded_fragment(&fact.reason, &fact.message)),
    }
}

/// The recovered entry's words. [`RecoveredFact`] carries no registration,
/// so the caller hands the render-only context: the EXISTING matched
/// registration from the same reading, or `None` to fall back to the CR
/// namespace/name — nothing is invented here. The body names the honest
/// removal reason; a `HorizonElapsed` recovery says `<display>: no problem
/// reported for 24 h`. `remaining_problem` is never a whole-application
/// health claim: the title scopes the entry to the retired occurrence and
/// the body says another reported problem remains.
pub fn recovered_words(fact: &RecoveredFact, registration: Option<&AppRegistration>) -> Words {
    let display = app_display(registration, &fact.namespace, &fact.name);
    let mut body = match fact.reason {
        RecoveryReason::HeldCleared => "the operator's hold was cleared".to_string(),
        RecoveryReason::NoLongerReported => "the source no longer lists this problem".to_string(),
        RecoveryReason::HorizonElapsed => format!("{display}: no problem reported for 24 h"),
    };
    if fact.remaining_problem {
        body.push_str(" — another reported problem remains");
        return Words {
            title: format!(
                "{display}: a problem occurrence was retired on {}",
                fact.target
            ),
            body,
        };
    }
    Words {
        title: format!("{display} recovered on {}", fact.target),
        body,
    }
}

/// A platform condition's words, by the producer's own kind: `Platform`
/// reads `<target>: <Type> is not healthy` over the redacted reason,
/// `Pressure` reads `Disk pressure on <target>` over the redacted message
/// head. The kind is the producer's decision — no health test runs on the
/// raw condition here.
pub fn condition_words(fact: &ConditionFact) -> Words {
    match fact.kind {
        InboxKind::Platform => Words {
            title: format!("{}: {} is not healthy", fact.target, fact.condition_type),
            body: reason_body(&fact.reason),
        },
        InboxKind::Pressure => Words {
            title: format!("Disk pressure on {}", fact.target),
            body: reason_body(&fact.message),
        },
        // platform.rs pins the kind; any other kind is a producer regression, not wording to fake.
        other => unreachable!("a ConditionFact kind the producer never mints: {other:?}"),
    }
}

/// The update entry's words: Core's already-computed candidate rides the
/// mandated title, redacted like any external fragment (a clean release
/// string passes unchanged); no semver is parsed, compared or invented, and
/// the approved pattern names no body.
pub fn update_words(fact: &UpdateFact) -> Words {
    let candidate = message_head(&fact.candidate);
    Words {
        title: format!("Platform {candidate} is available on {}", fact.target),
        body: String::new(),
    }
}

/// The backup-completed entry's words: the raw last-success stamp as the
/// body, redacted — an honest RFC 3339 stamp passes unchanged and is never
/// re-spelled, and the title is the mandated template.
pub fn completion_words(fact: &CompletionFact) -> Words {
    Words {
        title: format!("Backup completed on {}", fact.target),
        body: message_head(&fact.last_success),
    }
}

/// The backups-failing entry's words: the already-produced reason as the
/// body's authorized neutral copy, redacted — no new diagnosis is added.
pub fn backup_failed_words(fact: &BackupFailedFact) -> Words {
    Words {
        title: format!("Backups are failing on {}", fact.target),
        body: reason_body(&fact.reason),
    }
}

/// The integrity entry's words; the approved pattern names the title only.
pub fn integrity_failed_words(fact: &IntegrityFailedFact) -> Words {
    Words {
        title: format!("A backup check failed on {}", fact.target),
        body: String::new(),
    }
}

/// The warning entry's words; the approved pattern names the title only.
pub fn warn_words(fact: &WarnFact) -> Words {
    Words {
        title: format!("{} has no scheduled backup", fact.target),
        body: String::new(),
    }
}

/// The offline entry's words: `<target> became unreachable` over reach-kind
/// words only — the payload-free [`ReachKind`], never a diagnostic, address
/// or stderr. Exhaustive by design: a new reach class must decide its words.
pub fn offline_words(fact: &OfflineFact) -> Words {
    let body = match fact.source {
        ReachKind::Reached => "the target is reachable".to_string(),
        ReachKind::NoCluster { .. } => "no cluster is configured".to_string(),
        ReachKind::StoreRefused => "the target store could not be used".to_string(),
        ReachKind::ToolMissing => "a required cluster tool is missing".to_string(),
        ReachKind::Unreachable => "the cluster API could not be reached".to_string(),
        ReachKind::Unauthorized => "the cluster API refused access".to_string(),
        ReachKind::NotBootstrapped => "the cluster is not bootstrapped".to_string(),
        ReachKind::Failed => "the check failed".to_string(),
    };
    Words {
        title: format!("{} became unreachable", fact.target),
        body,
    }
}

/// The return entry's words; the approved pattern names the title only.
pub fn back_online_words(fact: &BackOnlineFact) -> Words {
    Words {
        title: format!("{} is reachable again", fact.target),
        body: String::new(),
    }
}

/// The gap entry's words: `Not checked from <a> to <b> — <captured reason
/// words>`, from the fact's frozen span and captured cause alone, with
/// undateable bounds explicit and no current-mode reinterpretation. The
/// span bounds are the template's only rendered times.
pub fn gap_words(fact: &GapFact) -> Words {
    let gap = fact.gap();
    let words = gap_reason_words(gap.reason, fact.target());
    let (from, to) = (event_time(gap.from), event_time(gap.to));
    Words {
        title: format!("Not checked from {from} to {to} — {words}"),
        body: String::new(),
    }
}

/// The `found after` wording for an entry that closes a captured gap: the
/// same captured reason words, never a reinterpretation from any current
/// mode, and never a threshold or capture computation of its own.
pub fn after_gap_words(target: &str, gap: &CheckGap) -> String {
    format!("found after {}", gap_reason_words(gap.reason, target))
}
