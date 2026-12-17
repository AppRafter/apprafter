// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1087's scoped proofs for the desktop's local-scaffold adapter: a real Shell
//! and its REAL operation manager over owned temp folders — the held review plans
//! without touching a file, `op_execute`'s id generates exactly once and reports
//! every effect, and a decline, a lock, a changed project, an existing manifest or
//! a vendored `cue.mod` never writes or removes anything. No cluster, no store
//! touch beyond the lock harness's own protected root, no network.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apprafter_core::apps::scaffold::{GitignoreDone, LocalScaffoldGenerated};
use apprafter_core::secrets::testing::locked_store;
use apprafter_core::{Context, CoreError, Outcome, PathSource, PlanClass};
use apprafter_desktop_ipc::{errors, Gesture, OpEvent, OpId, OpState, PlanView, ReadId, Settings};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::{
    consent_stale, finish, plan_local_scaffold, scaffold_runtime_suggestions, LocalScaffoldArgs,
};
use crate::app::{Shell, ShellExtras};
use crate::auth::{FakeAuthenticator, NoAuthenticator};
use crate::env::ToolSearchPath;
use crate::errors::DesktopError;
use crate::ops::{EventSink, SystemClock};
use crate::settings::SettingsStore;

/// The dispatch's own reservation, as `admit_command` makes it: `id` owned
/// under the shell's current foreground stamp, so the adapters' admission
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
    // is off, as the rig's lock_off is; the lock tests build their own shells.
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

/// The request the wizard's choices make: the selected folder plus the bun preset.
fn args(folder: &Path) -> LocalScaffoldArgs {
    LocalScaffoldArgs {
        folder: folder.display().to_string(),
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

/// Plan the scaffold over `folder` and return the held view plus the review as the
/// wire shows it.
fn ready(s: &Store, folder: &Path) -> (PlanView, Value) {
    let read_id = reserve(&s.shell, 1);
    match plan_local_scaffold(&s.shell, s.shell.drafts.epoch(), read_id, args(folder)).unwrap() {
        super::LocalScaffoldPlanned::Ready { plan } => {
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
fn refused(s: &Store, args: LocalScaffoldArgs) -> Value {
    let read_id = reserve(&s.shell, 2);
    match plan_local_scaffold(&s.shell, s.shell.drafts.epoch(), read_id, args).unwrap() {
        super::LocalScaffoldPlanned::Refused { why } => serde_json::to_value(&why).unwrap(),
        other => panic!("not refused: {other:?}"),
    }
}

/// A fresh empty project folder inside the store's own temp dir, named `name` so
/// one store can hold several independent checkouts.
fn project(s: &Store, name: &str) -> PathBuf {
    let folder = s._dir.path().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// The ready plan previews the exact write — project, destination, runtime facts,
/// the reviewed gitignore effect — as a Bounded plan with no target, and the folder
/// is untouched until its op id runs.
#[test]
fn the_ready_plan_previews_the_exact_write_and_touches_nothing() {
    let s = store();
    let folder = project(&s, "project");
    let (view, review) = ready(&s, &folder);

    assert!(!folder.join("apprafter").exists(), "nothing written yet");
    let destination = folder.join("apprafter").join("Application.cue");
    assert_eq!(review["project"], json!(folder.display().to_string()));
    assert_eq!(
        review["apprafterDir"],
        json!(folder.join("apprafter").display().to_string())
    );
    assert_eq!(
        review["destination"],
        json!(destination.display().to_string())
    );
    assert_eq!(review["runtimeSlug"], json!("bun"));
    assert_eq!(review["runtimeDisplay"], json!("Bun"));
    assert_eq!(review["port"], json!(3000));
    assert_eq!(review["name"], json!("demo"));
    assert_eq!(review["namespace"], json!("demo-ns"));
    assert_eq!(review["needs"], json!(["pg"]));
    assert_eq!(review["gitignore"], json!({ "gitignore": "absent" }));
    // The exact bytes: Core's render of these choices — the name, the namespace,
    // the port and the need are all in it, and nothing else ever will be.
    let content = review["content"].as_str().unwrap();
    assert!(
        content.contains("demo") && content.contains("demo-ns"),
        "{content}"
    );
    assert!(
        content.contains("3000") && content.contains("pg"),
        "{content}"
    );
    assert!(
        content.contains("REPLACE-ME"),
        "this store has no git on its search path: the origin is genuinely absent,\n\
         so the image ref is the placeholder, never a guess\n{content}"
    );

    assert_eq!(view.class, PlanClass::Bounded);
    assert_eq!(view.target, None, "no cluster anywhere");
    assert_eq!(view.gesture, Gesture::None);
    assert_eq!(view.title, "Generate the local manifest of demo");
    assert_eq!(view.changes.len(), 2);
    let manifest = &view.changes[0];
    assert_eq!(manifest.kind, "LocalManifest");
    assert_eq!(manifest.object, destination.display().to_string());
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

/// Generation happens exactly once, through the held op id, and the operation's
/// answer reports the written manifest (verified bytes) and the actual gitignore
/// effect; the spent id can never write again.
#[test]
fn generation_runs_once_through_the_held_op_id_and_reports_the_effects() {
    let s = store();
    let folder = project(&s, "project");
    std::fs::write(folder.join(".gitignore"), "node_modules\n").unwrap();
    let (view, review) = ready(&s, &folder);

    let result = run(&s, &view);
    assert_eq!(result["generate"], "done", "{result}");
    let destination = folder.join("apprafter").join("Application.cue");
    assert_eq!(
        result["outcome"]["manifestPath"],
        json!(destination.display().to_string())
    );
    assert_eq!(
        result["outcome"]["manifestContent"], review["content"],
        "the verified reread is the reviewed content"
    );
    assert_eq!(
        result["outcome"]["gitignore"],
        json!({ "gitignore": "appended" })
    );

    // The disk: the manifest byte-for-byte the review showed, the gitignore
    // append-only — the one line added to the end, the existing content intact.
    let written = std::fs::read_to_string(&destination).unwrap();
    assert_eq!(written, review["content"].as_str().unwrap());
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
    let ignored = std::fs::read_to_string(folder.join(".gitignore")).unwrap();
    assert_eq!(
        ignored.matches(".apprafter/local/").count(),
        1,
        "no second append"
    );
    let listed = s.shell.ops.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, OpState::Finished);
    assert_eq!(listed[0].title, "Generate the local manifest of demo");
    assert_eq!(listed[0].target, None);
}

/// An existing manifest is a typed refusal: no plan is registered and the file is
/// left byte-identical.
#[test]
fn an_existing_manifest_is_refused_and_left_byte_identical() {
    let s = store();
    let folder = project(&s, "project");
    let existing = folder.join("apprafter");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("Application.cue"), "keep me\n").unwrap();

    let why = refused(&s, args(&folder));
    assert_eq!(why["why"], "manifest_exists", "{why}");
    assert_eq!(
        why["path"],
        json!(existing.join("Application.cue").display().to_string())
    );
    assert!(s.shell.ops.list().is_empty(), "no plan registered");
    assert_eq!(
        std::fs::read_to_string(existing.join("Application.cue")).unwrap(),
        "keep me\n",
        "nothing replaced"
    );
}

/// A vendored pre-2.12 `apprafter/cue.mod` is a typed refusal, never a silent
/// erase: the operator keeps the legacy module and decides.
#[test]
fn a_vendored_cue_mod_is_refused_and_kept() {
    let s = store();
    let folder = project(&s, "project");
    let cue_mod = folder.join("apprafter").join("cue.mod");
    std::fs::create_dir_all(cue_mod.parent().unwrap()).unwrap();
    std::fs::write(&cue_mod, "legacy\n").unwrap();

    let why = refused(&s, args(&folder));
    assert_eq!(why["why"], "vendored_module", "{why}");
    assert_eq!(why["path"], json!(cue_mod.display().to_string()));
    assert!(s.shell.ops.list().is_empty());
    assert_eq!(std::fs::read_to_string(&cue_mod).unwrap(), "legacy\n");
}

/// A decline (cancel) makes the held plan unrunnable: no write, and the id refuses.
#[test]
fn a_declined_plan_writes_nothing_and_cannot_run_afterwards() {
    let s = store();
    let folder = project(&s, "project");
    let (view, _) = ready(&s, &folder);

    s.shell.ops.cancel(view.op_id).unwrap();
    assert!(
        !folder.join("apprafter").exists(),
        "a decline writes nothing"
    );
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

/// A lock drops the held plan before any write: a plan made while unlocked cannot
/// run after the app locked (protected store, the real lock machine's transition).
#[test]
fn a_lock_drops_the_held_plan_before_any_write() {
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
    let (view, _) = match plan_local_scaffold(&shell, fence, read_id, args(&folder)).unwrap() {
        super::LocalScaffoldPlanned::Ready { plan } => (plan.view, ()),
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
        !folder.join("apprafter").exists(),
        "a locked-away plan writes nothing"
    );
}

/// A project replaced between the review and the execute is a typed refusal, not a
/// write target: the reviewed folder binding names the changed world.
#[cfg(unix)]
#[test]
fn a_project_replaced_between_plan_and_execute_is_refused_not_written() {
    let s = store();
    let folder = project(&s, "project");
    let (view, _) = ready(&s, &folder);

    // The same path, a DIFFERENT directory: move the old folder aside instead of deleting it
    // so ext4 cannot immediately reuse its freed inode for the replacement directory.
    let displaced = folder.with_extension("replaced");
    std::fs::rename(&folder, &displaced).unwrap();
    std::fs::create_dir_all(&folder).unwrap();

    let result = run(&s, &view);
    assert_eq!(result["generate"], "refused", "{result}");
    assert_eq!(result["why"]["why"], "project_changed", "{result}");
    assert_eq!(result["why"]["path"], json!(folder.display().to_string()));
    assert!(
        !folder.join("apprafter").exists(),
        "the replacement is not written into"
    );
}

/// A runtime slug the shared registry does not know is refused before anything is
/// read, naming the slugs the registry knows.
#[test]
fn an_unknown_runtime_slug_is_refused_before_anything_is_read() {
    let s = store();
    let folder = project(&s, "project");
    let mut ask = args(&folder);
    ask.runtime_slug = "makefiles".into();

    let why = refused(&s, ask);
    assert_eq!(why["why"], "unknown_runtime", "{why}");
    assert_eq!(why["slug"], json!("makefiles"));
    let supported = why["supported"].as_array().unwrap();
    assert!(supported.contains(&json!("bun")) && supported.contains(&json!("blank")));
    assert!(s.shell.ops.list().is_empty());
}

/// A `needs` kind outside the closed launch set is Core's own typed refusal.
#[test]
fn a_need_outside_the_closed_set_is_refused_by_the_shared_registry() {
    let s = store();
    let folder = project(&s, "project");
    let mut ask = args(&folder);
    ask.needs = vec!["vodka".into()];

    let why = refused(&s, ask);
    assert_eq!(why["why"], "unknown_need", "{why}");
    assert_eq!(why["value"], json!("vodka"));
    let supported = why["supported"].as_array().unwrap();
    assert_eq!(
        supported.as_slice(),
        &[json!("pg"), json!("redis"), json!("disk")]
    );
    assert!(s.shell.ops.list().is_empty());
    assert!(!folder.join("apprafter").exists());
}

/// A relative folder is refused by name, before anything is read — never resolved
/// against the app's working directory (where `Cargo.toml` exists, on purpose).
#[test]
fn a_relative_folder_is_refused_by_name_never_resolved_against_the_apps_folder() {
    let s = store();
    let mut ask = args(Path::new("project"));
    ask.folder = "Cargo.toml".into();

    let e = plan_local_scaffold(&s.shell, s.shell.drafts.epoch(), reserve(&s.shell, 1), ask)
        .unwrap_err();
    let ui = e.to_ui();
    assert_eq!(ui.code.as_deref(), Some(errors::RELATIVE_PATH), "{ui:?}");
    assert_eq!(ui.fields["path"], json!("Cargo.toml"));
    assert!(ui.message.contains("Cargo.toml"), "{}", ui.message);
    assert!(s.shell.ops.list().is_empty());
}

/// The suggestions are the ONE shared detection of the selected folder: the same
/// markers, slugs and confidence the CLI's wizard suggests from; the node-like
/// chain stops at the first lockfile; a bare `package.json` is node-npm, medium;
/// an empty folder answers the blank fallback; a relative one is refused by name.
#[test]
fn suggestions_are_the_shared_detection_of_the_selected_folder() {
    let s = store();
    // bun.lock alone: the one node-like match — the chain stops at the first
    // lockfile it sees, whatever other node files stand beside it.
    let bun_dir = project(&s, "bun-checkout");
    std::fs::write(bun_dir.join("bun.lock"), "{}\n").unwrap();
    std::fs::write(bun_dir.join("package.json"), "{}\n").unwrap();
    let wire = detected(&s, &bun_dir);
    let bun = wire.iter().find(|d| d["runtime"] == "bun").unwrap();
    assert_eq!(bun["confidence"], "high", "{wire:?}");
    assert_eq!(bun["marker"], json!("bun.lock"));
    assert!(
        wire.iter().all(|d| d["runtime"] != "node-npm"),
        "the chain stopped at the first lockfile: {wire:?}"
    );

    // A bare package.json: the manager is not pinned — node-npm, medium, named.
    let pkg_dir = project(&s, "pkg-checkout");
    std::fs::write(pkg_dir.join("package.json"), "{}\n").unwrap();
    let wire = detected(&s, &pkg_dir);
    let npm = wire.iter().find(|d| d["runtime"] == "node-npm").unwrap();
    assert_eq!(npm["confidence"], "medium", "{wire:?}");
    assert_eq!(npm["marker"], json!("package.json"));

    let empty = tempfile::tempdir().unwrap();
    let fallback = detected(&s, empty.path());
    assert_eq!(fallback.len(), 1, "{fallback:?}");
    assert_eq!(fallback[0]["runtime"], "blank");
    assert_eq!(fallback[0]["confidence"], "fallback");

    let refused = scaffold_runtime_suggestions(
        &s.shell,
        s.shell.drafts.epoch(),
        reserve(&s.shell, 1),
        "Cargo.toml",
    )
    .unwrap_err();
    let ui = refused.to_ui();
    assert_eq!(ui.code.as_deref(), Some(errors::RELATIVE_PATH), "{ui:?}");
}

/// The suggestions of one folder as the wire shows them.
fn detected(s: &Store, folder: &Path) -> Vec<Value> {
    scaffold_runtime_suggestions(
        &s.shell,
        s.shell.drafts.epoch(),
        reserve(&s.shell, 1),
        &folder.display().to_string(),
    )
    .unwrap()
    .iter()
    .map(|d| serde_json::to_value(d).unwrap())
    .collect()
}

/// A store whose tool search path holds `git` built from `script` (a `/bin/sh`
/// stand-in on the search path, as the doctor's kubectl stand-in is: real
/// children, real argv, no network).
#[cfg(unix)]
fn store_with_git_script(bin: &Path, script: &str) -> Store {
    use std::os::unix::fs::PermissionsExt;
    let git = bin.join("git");
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A sibling test's fork may hold the file open for writing until it execs
    // (ETXTBSY): run it until it starts, as the doctor's stand-in does.
    for _ in 0..200 {
        match std::process::Command::new(&git).arg("version").status() {
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9");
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
        ToolSearchPath::known(bin.as_os_str().to_owned(), PathSource::LoginShell),
        false,
        fixture_extras(dir.path()),
        |_| {},
    );
    Store { _dir: dir, shell }
}

/// [`store_with_git_script`], the plain answers: one origin in the checkout named
/// `remote-checkout`, nothing elsewhere.
#[cfg(unix)]
fn store_with_git(bin: &Path) -> Store {
    store_with_git_script(
        bin,
        "#!/bin/sh\ncase \"$*\" in\n  'remote get-url origin')\n    case \"$PWD\" in\n      */remote-checkout) echo 'git@github.com:acme/demo-repo.git' ;;\n      *) exit 1 ;;\n    esac ;;\n  'symbolic-ref --short HEAD') echo 'main' ;;\n  'rev-parse --show-toplevel') pwd ;;\n  *) exit 1 ;;\nesac\n",
    )
}

/// The selected checkout's own origin drives the image ref exactly as the CLI's
/// scaffold derives it — read by the shipped bounded checkout-source read (local,
/// timeout-bounded git children, no network), never a webview input. The scp form
/// with its login never crosses; the review carries the derived registry image.
#[cfg(unix)]
#[test]
fn the_selected_checkout_s_origin_derives_the_image_without_a_network() {
    let bin = tempfile::tempdir().unwrap();
    let s = store_with_git(bin.path());
    let folder = project(&s, "remote-checkout");
    let (_, review) = ready(&s, &folder);

    let content = review["content"].as_str().unwrap();
    assert!(
        content.contains("ghcr.io/acme/demo-repo:latest"),
        "the origin github.com/acme/demo-repo derives the registry image\n{content}"
    );
    assert!(
        !content.contains("REPLACE-ME"),
        "a known origin is not the placeholder\n{content}"
    );
    assert!(
        !content.contains("git@") && !content.contains("acme/demo-repo.git"),
        "the scp form with its login never crosses\n{content}"
    );

    // And a checkout whose git answers nothing about a remote: the origin is the
    // absent fact — the placeholder, never a guess.
    let empty = project(&s, "silent");
    let (_, review) = ready(&s, &empty);
    let content = review["content"].as_str().unwrap();
    assert!(content.contains("REPLACE-ME"), "{content}");
}

/// Stale consent cannot run the held plan: the lock's own epoch bump (what the
/// lock transition does to the drafts) between the review and the execute ends the
/// operation cancelled — the executor's entry check closes the race where the plan
/// was registered while the transition was still in flight — and nothing is
/// written.
#[test]
fn stale_consent_cannot_run_the_held_plan() {
    let s = store();
    let folder = project(&s, "project");
    let (view, _) = ready(&s, &folder);

    // Exactly what the lock transition does ([`crate::drafts`]'s epoch moves on).
    s.shell.drafts.drop_all();

    // The plan is still held (the race window), but its consent is stale.
    s.shell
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
        !folder.join("apprafter").exists(),
        "a stale consent writes nothing"
    );
    assert_eq!(s.shell.ops.list()[0].state, OpState::Cancelled);
}

/// The admission check itself: an epoch that moved under a read is stale, the
/// admitted one is not.
#[test]
fn the_consent_check_rejects_an_epoch_that_moved_under_a_read() {
    let s = store();
    let fence = s.shell.drafts.epoch();
    assert!(!consent_stale(&s.shell.drafts, fence));
    // Exactly what the lock transition does: the epoch moves on.
    s.shell.drafts.drop_all();
    assert!(consent_stale(&s.shell.drafts, fence));
}

/// A lock that lands ACROSS the pending prepare — deterministically inside the
/// origin read, via the stand-in git's file barrier — leaves no held executable
/// id and no write: the reads answered in a lock period the caller has left, the
/// stale answer is refused by name, and no plan is registered for anyone to
/// execute. This is the lock→unlock adoption bug's regression: the fence is
/// captured at the door, so the moved epoch can never be adopted as a fresh one.
#[cfg(unix)]
#[test]
fn a_lock_across_the_pending_prepare_leaves_no_held_id_and_no_write() {
    let bin = tempfile::tempdir().unwrap();
    let arrived = bin.path().join("arrived");
    let release = bin.path().join("release");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n  'remote get-url origin')\n    case \"$PWD\" in\n      */remote-checkout)\n        : > '{arrived}'\n        n=0\n        until [ -f '{release}' ] || [ \"$n\" -ge 2000000 ]; do n=$((n+1)); done\n        echo 'git@github.com:acme/demo-repo.git' ;;\n      *) exit 1 ;;\n    esac ;;\n  'symbolic-ref --short HEAD') echo 'main' ;;\n  'rev-parse --show-toplevel') pwd ;;\n  *) exit 1 ;;\nesac\n",
        arrived = arrived.display(),
        release = release.display(),
    );
    let s = store_with_git_script(bin.path(), &script);
    let folder = project(&s, "remote-checkout");

    let shell = Arc::clone(&s.shell);
    let fence = s.shell.drafts.epoch();
    let read_id = reserve(&s.shell, 1);
    let ask = args(&folder);
    let prepared = std::thread::spawn(move || plan_local_scaffold(&shell, fence, read_id, ask));
    wait_for_file(&arrived, "the prepare's origin read");

    // The lock, exactly as the lock transition performs it: the epoch moves on
    // while the prepare's reads are still in flight.
    s.shell.drafts.drop_all();
    std::fs::write(&release, b"").unwrap();

    let ui = prepared.join().unwrap().unwrap_err().to_ui();
    assert_eq!(ui.code.as_deref(), Some(errors::LOCKED), "{ui:?}");
    // No held executable id anywhere, and nothing written.
    assert!(s.shell.ops.list().is_empty());
    assert!(!folder.join("apprafter").exists());
}

/// Waiting for what a test waits for, never for a time.
#[cfg(unix)]
fn wait_for_file(path: &Path, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !path.exists() {
        assert!(Instant::now() < deadline, "{what} never appeared");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The execute's answer stays typed for every ending the core can hand over: the
/// truthful partial (written but unverified) and the refused generate are completed
/// answers the page reads from the replay, never silent successes.
#[test]
fn the_generate_answer_stays_typed_for_the_partial_and_the_refusal() {
    let partial = finish(LocalScaffoldGenerated::WrittenButUnverified {
        path: "/tmp/demo/apprafter/Application.cue".into(),
        detail: "the written file could not be reread: boom".into(),
        gitignore: GitignoreDone::Failed {
            detail: "not attempted — the manifest could not be verified".into(),
        },
    })
    .unwrap();
    let Outcome::Completed { result } = partial else {
        panic!("a partial is a completed answer")
    };
    assert_eq!(result["generate"], "written_but_unverified", "{result}");
    assert_eq!(result["path"], json!("/tmp/demo/apprafter/Application.cue"));
    assert_eq!(
        result["gitignore"],
        json!({ "gitignore": "failed", "detail": "not attempted — the manifest could not be verified" })
    );

    let refused = finish(LocalScaffoldGenerated::Refused {
        why: apprafter_core::apps::scaffold::NoLocalManifest::ManifestExists {
            path: "/tmp/demo/apprafter/Application.cue".into(),
        },
    })
    .unwrap();
    let Outcome::Completed { result } = refused else {
        panic!("a refused generate is a completed answer")
    };
    assert_eq!(result["generate"], "refused", "{result}");
    assert_eq!(result["why"]["why"], "manifest_exists", "{result}");
}

/// A request retired while it queued — the reservation made, then tripped by
/// the page's own `read_cancel` before the body claims it — is the cancelled
/// end, and holds nothing: no plan is registered, no file is written.
#[test]
fn a_request_cancelled_while_queued_is_the_cancelled_end_and_holds_nothing() {
    let s = store();
    let folder = s._dir.path().join("queued-cancel");
    std::fs::create_dir_all(&folder).unwrap();

    let read_id = reserve(&s.shell, 1);
    s.shell.page_reads.cancel(read_id);

    let e =
        plan_local_scaffold(&s.shell, s.shell.drafts.epoch(), read_id, args(&folder)).unwrap_err();
    assert!(
        matches!(e, DesktopError::Core(CoreError::Cancelled)),
        "a tripped reservation is the cancelled end: {e:?}"
    );
    assert!(
        s.shell.ops.list().is_empty(),
        "a retired request registered no plan"
    );
    assert!(
        !folder.join("apprafter").exists(),
        "a retired request wrote nothing"
    );
}

/// The first poll AFTER a lock and an unlock, under the NEW consent epoch a
/// fresh dispatch would capture: the ORIGINAL reservation still refuses — the
/// lock transition tripped it and retired its pre-lock stamp — so no usable
/// plan is held and no file is written. A DELIVERED plan is the different
/// story the executor tells: it is bound to the consent fence alone.
#[test]
fn the_first_poll_after_a_lock_and_unlock_still_refuses_the_original_reservation() {
    let s = store();
    let folder = s._dir.path().join("lock-unlock");
    std::fs::create_dir_all(&folder).unwrap();

    let read_id = reserve(&s.shell, 1);
    assert!(s.shell.lock_now().locked, "the rig's lock locks");
    s.shell.unlock().expect("the stand-in OS verifies");
    // The NEW epoch: exactly what a fresh dispatch would capture now.
    let fence_new = s.shell.drafts.epoch();

    let e = plan_local_scaffold(&s.shell, fence_new, read_id, args(&folder)).unwrap_err();
    assert!(
        matches!(
            e,
            DesktopError::Core(CoreError::Cancelled) | DesktopError::Locked
        ),
        "the original reservation still refuses after lock+unlock: {e:?}"
    );
    assert!(
        s.shell.ops.list().is_empty(),
        "no usable plan survives the original reservation"
    );
    assert!(
        !folder.join("apprafter").exists(),
        "the refused poll wrote nothing"
    );
}
