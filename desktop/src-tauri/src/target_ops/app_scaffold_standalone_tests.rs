// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1134's scoped proofs for the desktop's STANDALONE scaffold adapter: a real
//! Shell and its REAL operation manager over owned temp folders — the closed
//! Create/Replace intents each hold exactly their own review, `op_execute`'s id
//! generates exactly once and reports every effect (the verified manifest, the
//! legacy cleanup's receipt, the actual gitignore effect), a decline, a lock, a
//! stale replacement or a stale legacy tree never writes or removes anything,
//! and every refusal is typed with nothing registered. The Add surface beside it
//! keeps its own file (`app_scaffold_tests.rs`) — nothing here touches its
//! flags, and no cluster, no store touch beyond the lock harness's own
//! protected root, no network.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apprafter_core::apps::scaffold::StandaloneScaffoldGenerated;
use apprafter_core::secrets::testing::locked_store;
use apprafter_core::{Context, Outcome, PathSource, PlanClass};
use apprafter_desktop_ipc::{
    Gesture, OpEvent, OpId, OpState, PlanView, ReadId, Settings, StandaloneScaffoldIntent,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{
    consent_stale, plan_standalone_scaffold, StandaloneScaffoldArgs, StandaloneScaffoldPlanned,
    StandaloneScaffoldRefusal,
};
use crate::app::{Shell, ShellExtras};
use crate::auth::{FakeAuthenticator, NoAuthenticator};
use crate::env::ToolSearchPath;
use crate::errors::DesktopError;
use crate::ops::{EventSink, SystemClock};
use crate::settings::SettingsStore;

/// The dispatch's own reservation, as `admit_command` makes it: `id` owned
/// under the shell's current foreground stamp, so the adapter's admission
/// checks have the dispatch's facts to re-prove. The guard's RAII removes the
/// entry when the call returns, so the same id can be reserved again.
fn reserve(shell: &Shell, id: u64) -> ReadId {
    let stamp = shell
        .reads
        .foreground_ticket()
        .expect("an unlocked shell admits");
    shell
        .page_reads
        .reserve(ReadId(id), stamp)
        .expect("the id is free");
    ReadId(id)
}

struct Store {
    _dir: tempfile::TempDir,
    shell: Arc<Shell>,
}

fn fixture_extras(dir: &Path) -> ShellExtras {
    let store = dir.join("store");
    std::fs::create_dir_all(&store).unwrap();
    ShellExtras {
        live_read_permission: Some(crate::env::native_fence::gate(
            true,
            &store,
            Some(dir.as_os_str()),
        )),
        ..Default::default()
    }
}

fn store() -> Store {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9");
    // The dispatch's reservation (the admission checks' facts) needs an open
    // foreground admission, so these shells start UNLOCKED — the startup lock
    // is off, as the rig's lock_off is; the lock test builds its own shell.
    let settings = SettingsStore::load(dir.path(), &SystemClock);
    settings
        .set(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .unwrap();
    let shell = Shell::new_with(
        settings,
        Arc::new(FakeAuthenticator::new()),
        Arc::new(SystemClock),
        ctx,
        ToolSearchPath::known(OsString::new(), PathSource::Explicit),
        false,
        fixture_extras(dir.path()),
        |_| {},
    );
    Store { _dir: dir, shell }
}

/// The standalone door's request: the selected folder, the Create intent, and
/// the bun preset.
fn args(folder: &Path) -> StandaloneScaffoldArgs {
    StandaloneScaffoldArgs {
        folder: folder.display().to_string(),
        intent: StandaloneScaffoldIntent::Create,
        runtime_slug: "bun".into(),
        name: "demo".into(),
        namespace: "demo-ns".into(),
        needs: vec!["pg".into()],
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<OpEvent>>);

impl EventSink for Recorder {
    fn send(&self, event: &OpEvent) -> bool {
        self.0.lock().unwrap().push(event.clone());
        true
    }
    fn webview(&self) -> &str {
        "main"
    }
}

/// Every event of the operation, its last one the final (replay first, then live).
fn followed(shell: &Shell, id: OpId) -> Vec<OpEvent> {
    let sink = Arc::new(Recorder::default());
    let replay = shell.ops.subscribe(id, sink.clone()).unwrap().replay;
    sink.0.lock().unwrap().splice(0..0, replay);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let events = sink.0.lock().unwrap().clone();
        if let Some(OpEvent::Finished { .. } | OpEvent::Failed { .. }) = events.last() {
            return events;
        }
        assert!(Instant::now() < deadline, "operation {id:?} did not end");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn result_of(events: Vec<OpEvent>) -> Value {
    match events.last() {
        Some(OpEvent::Finished {
            outcome: Outcome::Completed { result },
        }) => result.clone(),
        other => panic!("not completed: {other:?}"),
    }
}

/// Plan the standalone scaffold over `folder` and return the held view plus
/// the review as the wire shows it.
fn ready(s: &Store, folder: &Path) -> (PlanView, Value) {
    ready_with(s, args(folder))
}

fn ready_with(s: &Store, ask: StandaloneScaffoldArgs) -> (PlanView, Value) {
    let read_id = reserve(&s.shell, 1);
    match plan_standalone_scaffold(&s.shell, s.shell.drafts.epoch(), read_id, ask).unwrap() {
        StandaloneScaffoldPlanned::Ready { plan } => {
            let review = serde_json::to_value(&plan.review).unwrap();
            (plan.view, review)
        }
        other => panic!("not ready: {other:?}"),
    }
}

/// Execute the held plan over the shell's real manager, wait for its end, and
/// return the completed result.
fn run(s: &Store, view: &PlanView) -> Value {
    s.shell
        .execute(view.op_id, Arc::new(Recorder::default()))
        .expect("the op starts");
    result_of(followed(&s.shell, view.op_id))
}

/// The typed refusal as the wire shows it.
fn refused(s: &Store, ask: StandaloneScaffoldArgs) -> Value {
    let read_id = reserve(&s.shell, 2);
    match plan_standalone_scaffold(&s.shell, s.shell.drafts.epoch(), read_id, ask).unwrap() {
        StandaloneScaffoldPlanned::Refused { why } => serde_json::to_value(&why).unwrap(),
        other => panic!("not refused: {other:?}"),
    }
}

/// A fresh empty project folder inside the store's own temp dir, named `name`
/// so one store can hold several independent checkouts.
fn project(s: &Store, name: &str) -> PathBuf {
    let folder = s._dir.path().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// The destination every arm of this door writes.
fn destination(folder: &Path) -> PathBuf {
    folder.join("apprafter").join("Application.cue")
}

/// A pre-2.12 vendored module tree at `apprafter/cue.mod`, as the review's
/// legacy cleanup names it: the root module file and one nested entry.
fn legacy_tree(folder: &Path) -> (PathBuf, PathBuf) {
    let root = folder.join("apprafter").join("cue.mod");
    let nested = root.join("pkg.cue");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&nested, "package apprafter\n").unwrap();
    (root, nested)
}

/// A CREATE prepare previews the exact write — project, destination, runtime
/// facts, the reviewed gitignore effect, and NEITHER optional fact (no
/// replacement, no legacy module) — as a Bounded plan with no target and no
/// gesture, and the folder is untouched until its op id runs.
#[test]
fn the_standalone_create_previews_the_exact_write_and_touches_nothing() {
    let s = store();
    let folder = project(&s, "project");
    let (view, review) = ready(&s, &folder);

    assert!(!folder.join("apprafter").exists(), "nothing written yet");
    assert_eq!(review["project"], json!(folder.display().to_string()));
    assert_eq!(
        review["apprafterDir"],
        json!(folder.join("apprafter").display().to_string())
    );
    assert_eq!(
        review["destination"],
        json!(destination(&folder).display().to_string())
    );
    assert_eq!(review["runtimeSlug"], json!("bun"));
    assert_eq!(review["runtimeDisplay"], json!("Bun"));
    assert_eq!(review["port"], json!(3000));
    assert_eq!(review["name"], json!("demo"));
    assert_eq!(review["namespace"], json!("demo-ns"));
    assert_eq!(review["needs"], json!(["pg"]));
    assert_eq!(review["gitignore"], json!({ "gitignore": "absent" }));
    // A create's review carries no replacement and no legacy module: the
    // optional facts are absent keys, not nulls standing in for them.
    assert!(review.get("replaces").is_none(), "{review}");
    assert!(review.get("legacyModule").is_none(), "{review}");
    // The exact bytes: Core's render of these choices.
    let content = review["content"].as_str().unwrap();
    assert!(
        content.contains("demo") && content.contains("demo-ns"),
        "{content}"
    );
    assert!(
        content.contains("3000") && content.contains("pg"),
        "{content}"
    );

    assert_eq!(view.class, PlanClass::Bounded);
    assert_eq!(view.target, None, "no cluster anywhere");
    assert_eq!(view.gesture, Gesture::None);
    assert_eq!(view.title, "Generate the standalone manifest of demo");
    // A create's rows: the manifest and the gitignore — no legacy row.
    assert_eq!(view.changes.len(), 2, "{:?}", view.changes);
    let manifest = &view.changes[0];
    assert_eq!(manifest.kind, "LocalManifest");
    assert_eq!(manifest.object, destination(&folder).display().to_string());
    let detail = manifest.detail.as_deref().unwrap();
    assert!(
        detail.contains("Bun") && detail.contains("demo") && detail.contains("demo-ns"),
        "{detail}"
    );
    let gitignore = &view.changes[1];
    assert_eq!(gitignore.kind, "Gitignore");
    assert_eq!(
        gitignore.object,
        folder.join(".gitignore").display().to_string()
    );
    // A plan is held, not started: no operation runs until its id is executed.
    assert!(s.shell.ops.list().is_empty());
}

/// A REPLACE prepare reviews the standing manifest — its exact path and size
/// cross, its bytes never do — and the plan's row names the replacement; the
/// reviewed file stands untouched until the op id runs.
#[test]
fn the_standalone_replace_review_names_the_standing_manifest_and_touches_nothing() {
    let s = store();
    let folder = project(&s, "project");
    let existing = destination(&folder);
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, "the reviewed bytes\n").unwrap();

    let mut ask = args(&folder);
    ask.intent = StandaloneScaffoldIntent::Replace;
    let (view, review) = ready_with(&s, ask);

    assert_eq!(
        review["replaces"],
        json!({
            "path": existing.display().to_string(),
            "sizeBytes": 19,
        }),
        "the reviewed file's facts, never its bytes: {review}"
    );
    let content = review["content"].as_str().unwrap();
    assert!(!content.contains("the reviewed bytes"), "{content}");
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        "the reviewed bytes\n",
        "the review is a preview, not a write"
    );

    let manifest = &view.changes[0];
    assert_eq!(manifest.kind, "LocalManifest");
    let detail = manifest.detail.as_deref().unwrap();
    assert!(
        detail.contains("replaces a 19-byte manifest"),
        "the row names the closed intent and the reviewed size: {detail}"
    );
    // The gitignore row still closes the plan.
    assert_eq!(view.changes.last().unwrap().kind, "Gitignore");
    assert!(s.shell.ops.list().is_empty());
}

/// The confirmed generate runs exactly once through the held op id and
/// reports every effect: the verified manifest, the legacy cleanup's exact
/// receipt and the actual gitignore effect. The spent id can never write
/// again, and a reviewed legacy vendored module is removed by its exact
/// reviewed paths — the full receipt, children and root.
#[test]
fn the_standalone_generate_runs_once_with_the_legacy_receipt_and_reports_the_effects() {
    let s = store();
    let folder = project(&s, "project");
    std::fs::write(folder.join(".gitignore"), "node_modules\n").unwrap();
    let (root, nested) = legacy_tree(&folder);
    let (view, review) = ready(&s, &folder);

    // The review named the exact relative paths, parents before children.
    assert_eq!(
        review["legacyModule"],
        json!({ "paths": ["apprafter/cue.mod", "apprafter/cue.mod/pkg.cue"] }),
        "{review}"
    );
    let legacy_row = &view.changes[1];
    assert_eq!(legacy_row.kind, "LegacyModule");
    assert_eq!(
        legacy_row.object,
        root.display().to_string(),
        "the row names the module root; the review names every path"
    );

    let result = run(&s, &view);
    assert_eq!(result["generate"], "done", "{result}");
    assert_eq!(
        result["outcome"]["manifest"],
        json!({
            "manifest": "created",
            "path": destination(&folder).display().to_string(),
            "content": review["content"],
        }),
        "{result}"
    );
    assert_eq!(
        result["outcome"]["cleanup"],
        json!({
            "cleanup": "removed",
            "removed": ["apprafter/cue.mod/pkg.cue", "apprafter/cue.mod"],
        }),
        "the receipt is the truth, deepest first: {result}"
    );
    assert_eq!(
        result["outcome"]["gitignore"],
        json!({ "gitignore": "appended" })
    );

    // The disk: the manifest byte-for-byte the review showed, the legacy
    // module gone whole, the gitignore append-only.
    let written = std::fs::read_to_string(destination(&folder)).unwrap();
    assert_eq!(written, review["content"].as_str().unwrap());
    assert!(!root.exists(), "the reviewed legacy module is gone");
    let ignored = std::fs::read_to_string(folder.join(".gitignore")).unwrap();
    assert_eq!(ignored, "node_modules\n.apprafter/local/\n", "{ignored}");

    // Once: the id is spent, and no second run can write again.
    let again = s
        .shell
        .execute(view.op_id, Arc::new(Recorder::default()))
        .unwrap_err();
    assert!(
        matches!(again, DesktopError::PlanNotFound { .. }),
        "{again:?}"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join(".gitignore")).unwrap(),
        "node_modules\n.apprafter/local/\n",
        "no second append"
    );
    let listed = s.shell.ops.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, OpState::Finished);
    assert_eq!(listed[0].title, "Generate the standalone manifest of demo");
    assert_eq!(listed[0].target, None);
}

/// A REPLACE that lands verified swaps the reviewed file: the receipt names
/// the replacement, the disk holds the new bytes, and the spent id never
/// rewrites.
#[test]
fn the_standalone_replace_lands_verified_once_and_the_spent_id_never_rewrites() {
    let s = store();
    let folder = project(&s, "project");
    let existing = destination(&folder);
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, "old bytes\n").unwrap();

    let mut ask = args(&folder);
    ask.intent = StandaloneScaffoldIntent::Replace;
    let (view, review) = ready_with(&s, ask);

    let result = run(&s, &view);
    assert_eq!(result["generate"], "done", "{result}");
    assert_eq!(
        result["outcome"]["manifest"],
        json!({
            "manifest": "replaced",
            "path": existing.display().to_string(),
            "content": review["content"],
        }),
        "{result}"
    );
    assert_eq!(result["outcome"]["cleanup"], json!({ "cleanup": "absent" }));
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        review["content"].as_str().unwrap(),
        "the disk holds the reviewed new bytes"
    );

    let again = s
        .shell
        .execute(view.op_id, Arc::new(Recorder::default()))
        .unwrap_err();
    assert!(matches!(again, DesktopError::PlanNotFound { .. }), "{again:?}");
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        review["content"].as_str().unwrap(),
        "the second dispatch wrote nothing"
    );
}

/// A decline (cancel) makes the held plan unrunnable: no write, no removal,
/// and the id refuses.
#[test]
fn a_declined_standalone_generate_writes_nothing_and_cannot_run_afterwards() {
    let s = store();
    let folder = project(&s, "project");
    let (root, nested) = legacy_tree(&folder);
    let (view, _) = ready(&s, &folder);

    s.shell.ops.cancel(view.op_id).unwrap();
    assert!(
        !destination(&folder).exists(),
        "a decline writes nothing"
    );
    assert!(root.exists() && nested.exists(), "a decline removes nothing");
    let spent = s
        .shell
        .execute(view.op_id, Arc::new(Recorder::default()))
        .unwrap_err();
    assert!(
        matches!(spent, DesktopError::PlanNotFound { .. }),
        "{spent:?}"
    );
    assert!(s.shell.ops.list().is_empty());
}

/// A replacement whose reviewed file changed after the review is a typed
/// refusal, not a blind overwrite: whatever stands there now is preserved
/// exactly, and nothing else about the project moved.
#[test]
fn a_stale_replacement_is_refused_and_the_changed_file_is_preserved() {
    let s = store();
    let folder = project(&s, "project");
    let existing = destination(&folder);
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, "reviewed bytes\n").unwrap();

    let mut ask = args(&folder);
    ask.intent = StandaloneScaffoldIntent::Replace;
    let (view, _) = ready_with(&s, ask);

    // The reviewed file is edited in place after the review — same name,
    // different bytes the execute never reviewed.
    std::fs::write(&existing, "edited in place after the review\n").unwrap();

    let result = run(&s, &view);
    assert_eq!(result["generate"], "refused", "{result}");
    assert_eq!(result["why"]["why"], "replacement_changed", "{result}");
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        "edited in place after the review\n",
        "a replacement the review never saw never happens"
    );
    assert!(
        !folder.join(".gitignore").exists(),
        "the refused generate touches nothing else"
    );
}

/// A legacy tree that changed after the review is a typed refusal before any
/// effect: nothing is written and no reviewed entry is removed.
#[test]
fn a_stale_legacy_tree_refuses_before_any_effect_and_removes_nothing() {
    let s = store();
    let folder = project(&s, "project");
    let (root, nested) = legacy_tree(&folder);
    let (view, _) = ready(&s, &folder);

    // One reviewed entry is edited after the review: the tree is no longer
    // the reviewed tree.
    std::fs::write(&nested, "edited after the review\n").unwrap();

    let result = run(&s, &view);
    assert_eq!(result["generate"], "refused", "{result}");
    assert_eq!(result["why"]["why"], "legacy_module_changed", "{result}");
    assert!(root.exists() && nested.exists(), "nothing was removed");
    assert!(
        !destination(&folder).exists(),
        "nothing was written either"
    );
}

/// The typed refusals, each decided before any plan exists and nothing
/// touched: an unknown slug; an existing manifest against the CREATE intent;
/// a missing manifest against the REPLACE intent; a missing folder.
#[test]
fn the_standalone_prepare_refuses_typed_and_touches_nothing() {
    let s = store();
    let root_dir = s._dir.path().to_path_buf();

    // The slug is not one the suggestions carry.
    let folder = project(&s, "slug");
    let mut ask = args(&folder);
    ask.runtime_slug = "makefiles".into();
    let why = refused(&s, ask);
    assert_eq!(why["why"], "unknown_runtime", "{why}");
    assert_eq!(why["slug"], json!("makefiles"));
    assert!(
        why["supported"].as_array().unwrap().contains(&json!("bun")),
        "{why}"
    );
    assert!(!folder.join("apprafter").exists());

    // The manifest is already there: the CREATE intent refuses it by name,
    // byte-identical — the intent never silently becomes a replace.
    let folder = project(&s, "existing");
    let existing = destination(&folder);
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, "keep me\n").unwrap();
    let why = refused(&s, args(&folder));
    assert_eq!(why["why"], "manifest_exists", "{why}");
    assert_eq!(why["path"], json!(existing.display().to_string()));
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        "keep me\n",
        "nothing replaced"
    );

    // Nothing stands at the destination: the REPLACE intent refuses too —
    // it never silently becomes a create.
    let folder = project(&s, "nothing-there");
    let mut ask = args(&folder);
    ask.intent = StandaloneScaffoldIntent::Replace;
    let why = refused(&s, ask);
    assert_eq!(why["why"], "nothing_to_replace", "{why}");
    assert_eq!(why["path"], json!(destination(&folder).display().to_string()));
    assert!(!folder.join("apprafter").exists());

    // The folder is missing: a typed refusal by name, never a success.
    let ghost = root_dir.join("ghost");
    let why = refused(&s, args(&ghost));
    assert_eq!(why["why"], "project_missing", "{why}");
    assert_eq!(why["path"], json!(ghost.display().to_string()));

    // The whole time, no plan was registered for any refusal.
    assert!(
        s.shell.ops.list().is_empty(),
        "a refusal registers nothing"
    );
}

/// A relative folder is refused by name, before anything is read — never
/// resolved against the app's working directory (where `Cargo.toml` exists,
/// on purpose).
#[test]
fn a_standalone_relative_folder_is_refused_by_name_never_resolved_against_the_apps_folder() {
    let s = store();
    let mut ask = args(Path::new("project"));
    ask.folder = "Cargo.toml".into();

    let e = plan_standalone_scaffold(
        &s.shell,
        s.shell.drafts.epoch(),
        reserve(&s.shell, 1),
        ask,
    )
    .unwrap_err();
    let ui = e.to_ui();
    assert_eq!(ui.code.as_deref(), Some(apprafter_desktop_ipc::errors::RELATIVE_PATH), "{ui:?}");
    assert_eq!(ui.fields["path"], json!("Cargo.toml"));
    assert!(ui.message.contains("Cargo.toml"), "{}", ui.message);
    assert!(s.shell.ops.list().is_empty());
}

/// A lock drops the held standalone plan before any write: a plan made while
/// unlocked cannot run after the app locked (protected store, the real lock
/// machine's transition) — the consent fence's whole story, at the boundary.
#[test]
fn a_lock_drops_the_held_standalone_plan_before_any_write() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    std::fs::create_dir_all(&root).unwrap();
    let vault = locked_store(&root, &[]);
    let settings = SettingsStore::load(dir.path(), &SystemClock);
    settings
        .set(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .unwrap();
    let shell = Shell::new_with(
        settings,
        Arc::new(NoAuthenticator),
        Arc::new(SystemClock),
        Context::for_desktop(root.clone(), "http://127.0.0.1:9"),
        ToolSearchPath::known(OsString::new(), PathSource::Explicit),
        false,
        fixture_extras(dir.path()),
        |_| {},
    );
    shell
        .unlock_with_password(Zeroizing::new(vault.recovery_key().expose().into()))
        .unwrap();

    let folder = dir.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let fence = shell.drafts.epoch();
    let read_id = reserve(&shell, 1);
    let (view, _) = match plan_standalone_scaffold(&shell, fence, read_id, args(&folder)).unwrap()
    {
        StandaloneScaffoldPlanned::Ready { plan } => (plan.view, ()),
        other => panic!("not ready: {other:?}"),
    };

    assert!(shell.lock_now().locked, "Lock now locks the app");
    let dropped = shell
        .execute(view.op_id, Arc::new(Recorder::default()))
        .unwrap_err();
    assert!(
        matches!(dropped, DesktopError::PlanNotFound { .. }),
        "{dropped:?}"
    );
    assert!(
        !destination(&folder).exists(),
        "a locked-away plan writes nothing"
    );
}

/// A consent fence that moved between the review and the execute ends the
/// operation cancelled, never a write: the executor's entry check compares
/// against the ORIGINAL admitted epoch.
#[test]
fn a_stale_consent_ends_the_standalone_generate_cancelled_never_a_write() {
    let s = store();
    let folder = project(&s, "project");
    let fence = s.shell.drafts.epoch();
    let read_id = reserve(&s.shell, 1);
    let ask = args(&folder);
    let view = match plan_standalone_scaffold(&s.shell, fence, read_id, ask).unwrap() {
        StandaloneScaffoldPlanned::Ready { plan } => plan.view,
        other => panic!("not ready: {other:?}"),
    };
    assert!(
        !consent_stale(&s.shell.drafts, fence),
        "the fence has not moved yet"
    );

    // The lock machine's transition moves the epoch: exactly what the lock
    // transition does ([`crate::drafts`]'s epoch moves on).
    s.shell.drafts.drop_all();

    let _ = s
        .shell
        .execute(view.op_id, Arc::new(Recorder::default()))
        .expect("the op starts");
    let last = followed(&s.shell, view.op_id).pop().unwrap();
    assert_eq!(
        last,
        OpEvent::Finished {
            outcome: Outcome::Cancelled {
                cleaned: Vec::new(),
                left: Vec::new(),
            }
        },
        "a stale consent ends cancelled"
    );
    assert!(
        !destination(&folder).exists(),
        "a stale consent writes nothing"
    );
}

/// The wire keeps the outcome's truthful partial on the replay: a generated
/// `writtenButUnverified` ending is a COMPLETED typed result the page reads,
/// never folded into a blanket failure. Proven here by executing a plan
/// whose generate refuses (a stale replacement) — the refused arm — and by
/// the type-level fact that the partial is a completed outcome's payload.
#[test]
fn the_standalone_outcome_crosses_whole_as_the_operation_s_result() {
    let s = store();
    let folder = project(&s, "project");
    let existing = destination(&folder);
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, "reviewed\n").unwrap();
    let mut ask = args(&folder);
    ask.intent = StandaloneScaffoldIntent::Replace;
    let (view, _) = ready_with(&s, ask);
    std::fs::write(&existing, "changed\n").unwrap();

    // The refused arm crosses completed, typed, whole.
    let result = run(&s, &view);
    assert_eq!(result["generate"], "refused", "{result}");

    // The same wire type answers a partial: the type is Serialize-whole,
    // with every arm carried (the payload the executor hands the replay is
    // `StandaloneScaffoldGenerated`'s own serialisation, byte for byte).
    let partial = StandaloneScaffoldGenerated::WrittenButUnverified {
        path: "/proj/apprafter/Application.cue".into(),
        detail: "the written file could not be reread".into(),
        cleanup: apprafter_core::apps::scaffold::LegacyCleanupDone::NotAttempted {
            detail: "not attempted — the manifest could not be verified".into(),
        },
        gitignore: apprafter_core::apps::scaffold::GitignoreDone::Failed {
            detail: "not attempted — the manifest could not be verified".into(),
        },
    };
    let wire = serde_json::to_value(&partial).unwrap();
    assert_eq!(wire["generate"], "written_but_unverified", "{wire}");
    assert_eq!(wire["cleanup"]["cleanup"], "not_attempted", "{wire}");
    assert_eq!(wire["gitignore"]["gitignore"], "failed", "{wire}");
    assert_eq!(
        serde_json::to_value(&StandaloneScaffoldRefusal::Core(
            apprafter_core::apps::scaffold::NoStandaloneScaffold::ReplacementChanged {
                path: "/p".into(),
                detail: "d".into(),
            }
        ))
        .unwrap()["why"],
        json!("replacement_changed"),
    );
}
