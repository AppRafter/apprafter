// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! B95's rename-seam proofs (WI-818): `plan_target_rename` over a real
//! core-owned local target store and ONE real owned [`NotifierService`]
//! retained through the existing `retain_service_for_test` seam — the very
//! access the started thread grants. Every durable claim is read back
//! through a fresh service reopen or the toggle file's own bytes, never a
//! mock call; every refused move still ends with the rename's exact
//! Completed outcome plus the one fixed warning, seen through the real
//! operation sink before the finish. No live cluster, provider, SSH,
//! network or host store: both roots are owned temp roots.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apprafter_core::{Context, Outcome, PathSource};
use apprafter_desktop_ipc::{OpEvent, PlanView};
use cli_core::target::{Target, TargetConfig, TargetCredentials};
use serde_json::{json, Value};

use crate::app::Shell;
use crate::auth::FakeAuthenticator;
use crate::env::ToolSearchPath;
use crate::notifier::inbox::StoreKey;
use crate::notifier::service::NotifierService;
use crate::notifier::target_toggles::ToggleAvailability;
use crate::ops::{EventSink, SystemClock};
use crate::settings::SettingsStore;

use super::{plan_target_rename, RENAME_PREFS_WARNING};

/// The validated per-store key this suite's notifier roots use (16 hex).
const SERVICE_KEY: [u8; 16] = *b"b95abcdef0000011";

/// A shell over a temp store holding `names` (hetzner-cloud, no token).
struct Store {
    _dir: tempfile::TempDir,
    shell: Arc<Shell>,
}

fn store(names: &[&str]) -> Store {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let ctx = Context::for_desktop(root.join("store"), "http://127.0.0.1:9");
    for name in names {
        let target = Target {
            name: name.to_string(),
            config: TargetConfig {
                provider: "hetzner-cloud".into(),
                ..Default::default()
            },
            credentials: TargetCredentials::default(),
        };
        cli_core::save_target(&ctx.store(), &target).unwrap();
    }
    Store {
        _dir: dir,
        shell: Shell::new(
            SettingsStore::load(&root, &SystemClock),
            Arc::new(FakeAuthenticator::new()),
            Arc::new(SystemClock),
            ctx,
            ToolSearchPath::known(OsString::new(), PathSource::Explicit),
            false,
            |_| {},
        ),
    }
}

/// A real exclusive service on an owned root, as the runtime's thread would
/// open it — the one writer of the suite's notifier state.
fn service_on(root: &Path) -> Arc<NotifierService> {
    let key = StoreKey::from_bytes(&SERVICE_KEY).unwrap();
    Arc::new(NotifierService::open(root, key).expect("the owned root's service"))
}

/// Hand the service to the shell's runtime as the started thread grants it,
/// and let the test's own handle go.
fn retain(service: Arc<NotifierService>, s: &Store) {
    s.shell.notifier.retain_service_for_test(service);
}

/// The one toggle file under the root's notifier child, if any bytes exist.
fn toggle_file(root: &Path) -> Option<PathBuf> {
    std::fs::read_dir(root.join("notifier"))
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("targets-") && name.ends_with(".json"))
        })
}

/// The durable rows as `(name, enabled, serverId)`, in file order — the
/// explicit readback of what a fresh service would decode.
fn rows_of(bytes: &str) -> Vec<(String, bool, Option<u64>)> {
    let frame: Value = serde_json::from_str(bytes).expect("the toggle frame decodes");
    frame["targets"]
        .as_array()
        .expect("the frame holds the rows")
        .iter()
        .map(|row| {
            let row: Value =
                serde_json::from_str(row.as_str().expect("a row's DTO text")).expect("decodes");
            (
                row["name"].as_str().expect("a name").to_string(),
                row["enabled"].as_bool().expect("a flag"),
                row["serverId"].as_u64(),
            )
        })
        .collect()
}

/// The real sink the shell forwards operation events to.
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

/// Execute the plan over the shell's real operation manager and return every
/// event it emitted (replay first), its last one the finish.
fn run_events(s: &Store, view: &PlanView) -> Vec<OpEvent> {
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    let sink: Arc<dyn EventSink> = recorder.clone();
    s.shell.execute(view.op_id, sink).expect("the op starts");
    let replay = s
        .shell
        .ops
        .subscribe(view.op_id, recorder.clone())
        .unwrap()
        .replay;
    recorder.0.lock().unwrap().splice(0..0, replay);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let events = recorder.0.lock().unwrap().clone();
        if let Some(OpEvent::Finished { .. } | OpEvent::Failed { .. }) = events.last() {
            return events;
        }
        assert!(
            Instant::now() < deadline,
            "operation {:?} did not end",
            view.op_id
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The completed rename's result, plus where the one fixed warning was
/// reported, if it was.
fn completed(events: &[OpEvent], what: &str) -> (Value, Option<usize>) {
    let result = match events.last() {
        Some(OpEvent::Finished {
            outcome: Outcome::Completed { result },
        }) => result.clone(),
        other => panic!("{what}: {other:?}"),
    };
    let warned = events
        .iter()
        .position(|event| matches!(event, OpEvent::Warning { .. }));
    (result, warned)
}

fn assert_warning(events: &[OpEvent], at: usize) {
    assert_eq!(
        events[at],
        OpEvent::Warning {
            message: RENAME_PREFS_WARNING.to_string()
        }
    );
    let done = events
        .iter()
        .rposition(|event| matches!(event, OpEvent::Finished { .. }))
        .unwrap();
    assert!(at < done, "the warning precedes the finish: {events:?}");
}

#[test]
fn b95_an_explicit_off_preference_moves_and_survives_a_fresh_service_reopen() {
    let s = store(&["prod"]);
    let root = cli_core::owner_only::temp_dir("b95-rename-off").unwrap();
    let service = service_on(root.path());
    service.toggle_set("prod", None, false).unwrap();
    retain(service, &s);
    let view = plan_target_rename(&s.shell, "prod", "prod-eu").unwrap();
    let events = run_events(&s, &view);
    let (result, warned) = completed(&events, "the rename completed");
    assert_eq!(result["to"], json!("prod-eu"));
    assert_eq!(warned, None, "a moved preference is quiet: {events:?}");
    // Durability: a fresh service over the same root sees the row moved —
    // flag kept, old name gone, exactly one row left.
    s.shell.notifier.release_service_for_test();
    let snapshot = service_on(root.path()).toggle_snapshot();
    assert!(!snapshot.enabled("prod-eu", None), "the explicit OFF moved");
    assert!(snapshot.enabled("prod", None), "no explicit row is left");
    let bytes = std::fs::read_to_string(toggle_file(root.path()).unwrap()).unwrap();
    assert_eq!(rows_of(&bytes), vec![("prod-eu".to_string(), false, None)]);
}

#[test]
fn b95_an_explicit_on_preference_moves_with_its_server_hint() {
    let s = store(&["prod"]);
    let root = cli_core::owner_only::temp_dir("b95-rename-on").unwrap();
    let service = service_on(root.path());
    service.toggle_set("prod", Some(4711), true).unwrap();
    retain(service, &s);
    let view = plan_target_rename(&s.shell, "prod", "prod-eu").unwrap();
    let events = run_events(&s, &view);
    let (_, warned) = completed(&events, "the rename completed");
    assert_eq!(warned, None, "a moved preference is quiet");
    // The known server hint moved with the row; the old name left no row.
    s.shell.notifier.release_service_for_test();
    assert!(service_on(root.path())
        .toggle_snapshot()
        .enabled("prod-eu", None));
    let bytes = std::fs::read_to_string(toggle_file(root.path()).unwrap()).unwrap();
    assert_eq!(
        rows_of(&bytes),
        vec![("prod-eu".to_string(), true, Some(4711))]
    );
}

#[test]
fn b95_a_failed_core_rename_leaves_the_preferences_byte_identical() {
    let s = store(&["prod"]);
    let root = cli_core::owner_only::temp_dir("b95-rename-fail").unwrap();
    let service = service_on(root.path());
    service.toggle_set("prod", None, false).unwrap();
    retain(service, &s);
    let file = toggle_file(root.path()).expect("the preference file exists");
    let bytes_before = std::fs::read_to_string(&file).unwrap();
    let view = plan_target_rename(&s.shell, "prod", "prod-eu").unwrap();
    // The destination appears only after the plan: the core refuses the run.
    let target_store = s.shell.context.store();
    cli_core::save_target(
        &target_store,
        &Target {
            name: "prod-eu".into(),
            config: TargetConfig {
                provider: "hetzner-cloud".into(),
                ..Default::default()
            },
            credentials: TargetCredentials::default(),
        },
    )
    .unwrap();
    let events = run_events(&s, &view);
    match events.last() {
        Some(OpEvent::Failed { error }) => assert_eq!(
            error.code.as_deref(),
            Some("apprafter::target::exists"),
            "{error:?}"
        ),
        other => panic!("the rename did not fail on the new destination: {other:?}"),
    }
    assert_eq!(
        events
            .iter()
            .position(|e| matches!(e, OpEvent::Warning { .. })),
        None,
        "no preference warning without a completed rename"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        bytes_before,
        "the bytes never moved"
    );
    assert!(target_store.target_dir("prod").exists(), "the source stays");
    assert!(
        !s.shell
            .notifier
            .service()
            .unwrap()
            .toggle_snapshot()
            .enabled("prod", None),
        "the old name still carries its explicit OFF"
    );
}

#[test]
fn b95_a_destination_conflict_keeps_the_bytes_and_still_completes_with_a_warning() {
    let s = store(&["prod"]);
    let root = cli_core::owner_only::temp_dir("b95-rename-conflict").unwrap();
    let service = service_on(root.path());
    service.toggle_set("prod", None, false).unwrap();
    service.toggle_set("prod-eu", None, true).unwrap();
    retain(service, &s);
    let bytes_before = std::fs::read_to_string(toggle_file(root.path()).unwrap()).unwrap();
    let view = plan_target_rename(&s.shell, "prod", "prod-eu").unwrap();
    let events = run_events(&s, &view);
    let (result, warned) = completed(&events, "the rename still completed");
    assert_eq!(result["to"], json!("prod-eu"));
    assert_warning(&events, warned.expect("the conflict warns"));
    // Both explicit rows stay exactly as they were: no overwrite of the
    // destination's own choice, no loss of the source's.
    assert_eq!(
        std::fs::read_to_string(toggle_file(root.path()).unwrap()).unwrap(),
        bytes_before
    );
    let snapshot = s.shell.notifier.service().unwrap().toggle_snapshot();
    assert!(!snapshot.enabled("prod", None), "the source row kept");
    assert!(
        snapshot.enabled("prod-eu", None),
        "the destination row kept"
    );
}

#[test]
fn b95_an_unreadable_toggle_file_still_renames_and_warns_without_touching_the_bytes() {
    let s = store(&["prod"]);
    let root = cli_core::owner_only::temp_dir("b95-rename-corrupt").unwrap();
    let service = service_on(root.path());
    service.toggle_set("prod", None, false).unwrap();
    retain(service, &s);
    let file = toggle_file(root.path()).expect("the preference file exists");
    std::fs::write(&file, b"{ this is not the toggles' json").unwrap();
    let bytes_before = std::fs::read_to_string(&file).unwrap();
    let view = plan_target_rename(&s.shell, "prod", "prod-eu").unwrap();
    let events = run_events(&s, &view);
    let (result, warned) = completed(&events, "the rename still completed");
    assert_eq!(result["to"], json!("prod-eu"));
    assert_warning(&events, warned.expect("an unreadable file warns"));
    // The rename itself committed: the new target exists, the old is gone —
    // and the unreadable user bytes were never repaired or moved.
    let target_store = s.shell.context.store();
    assert!(target_store.target_dir("prod-eu").exists());
    assert!(!target_store.target_dir("prod").exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), bytes_before);
    assert!(s
        .shell
        .notifier
        .service()
        .unwrap()
        .toggle_snapshot()
        .settings_unreadable());
}

#[test]
fn b95_a_rename_without_any_saved_preference_stays_quiet_and_creates_no_file() {
    let s = store(&["prod"]);
    let root = cli_core::owner_only::temp_dir("b95-rename-quiet").unwrap();
    retain(service_on(root.path()), &s);
    let view = plan_target_rename(&s.shell, "prod", "prod-eu").unwrap();
    let events = run_events(&s, &view);
    let (result, warned) = completed(&events, "the rename completed");
    assert_eq!(result["to"], json!("prod-eu"));
    assert_eq!(warned, None, "nothing to move is quiet");
    assert!(
        toggle_file(root.path()).is_none(),
        "no preference file was created"
    );
    // A fresh service answers the documented default-on Missing state.
    s.shell.notifier.release_service_for_test();
    let snapshot = service_on(root.path()).toggle_snapshot();
    assert_eq!(snapshot.availability(), ToggleAvailability::Missing);
    assert!(snapshot.enabled("prod-eu", None));
}
