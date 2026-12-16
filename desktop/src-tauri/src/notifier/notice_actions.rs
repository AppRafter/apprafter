// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approval-notice activation bridge (WI-983): the one consumer of a
//! VALIDATED activation. The app-owned adapter (`notifier::native_notice`)
//! hands this module nothing but a target name that its own bounded
//! association mapped from an id the adapter itself issued at show time —
//! never the OS notice's free text, never a target a callback chose — and
//! this module turns it into the two acts the click means: the window comes
//! forward (the existing reveal path, `crate::window::show_and_focus`, the
//! very one the tray's Open drives), and then — and only when the shell is
//! UNLOCKED — the frozen `navigate` event (`apprafter_desktop_ipc::
//! NAVIGATE`, payload `Navigate`) carries the target and the section to the
//! page, where WI-986's Shell subscription will run the Inbox's own
//! `openEntry`. A locked app gets the reveal and nothing else: what the
//! revealed window shows is the lock screen, and no privileged target ever
//! reaches a locked UI from here. The section is the frozen section map's
//! own answer for approval entries (`items.rs`: `Approval` → `Approvals`),
//! spelled once here as the notice's section.
//!
//! Nothing here names the notification plugin (`tests/plugin_guard.rs`):
//! the adapter alone owns it, and this module only receives the validated
//! target. Nothing writes the lock, reads settings or the Inbox. The sink
//! dispatches over the native UI root's main-thread dispatch — the same
//! guarded commit shape as the tray's actions (`native_ui`'s action sinks:
//! guards at dispatch — a gone or terminal root no-ops — and guards at
//! commit — terminal, shell liveness, the lock of NOW), so a stale click
//! from the plugin's background thread cannot act on a half-dead app and
//! no window call ever waits on the event loop.

use std::sync::{Arc, Weak};

use apprafter_desktop_ipc::{Navigate, NavigationSection, NAVIGATE};
use tauri::{Emitter, Runtime};

use crate::native_ui::{self, MainThreadDispatch, NativeUiRoot};

/// The validated activation sink: the adapter calls it with the target its
/// own association mapped, once per consumed identity.
pub type NoticeActivationSink = Arc<dyn Fn(&str) + Send + Sync>;

/// The production activation bridge over the native UI root: the sink the
/// adapter's action handler calls, dispatched through the root's own
/// main-thread dispatch. The root is upgraded only for the bounded
/// dispatch; a root already gone or terminal drops the click honestly,
/// with a log line and no half action.
pub fn activator<R: Runtime>(root: Weak<NativeUiRoot<R>>) -> NoticeActivationSink {
    notice_sink(root.clone(), native_ui::main_thread_dispatch(root))
}

/// The bridge over an injected dispatcher — the tray action sink's shape:
/// production passes the root's main-thread dispatch, the owned fixtures a
/// recording one. One validated activation is one queued job; running the
/// job is [`commit`].
pub(crate) fn notice_sink<R: Runtime>(
    root: Weak<NativeUiRoot<R>>,
    dispatch: MainThreadDispatch,
) -> NoticeActivationSink {
    Arc::new(move |target| {
        let Some(root) = root.upgrade() else {
            tracing::warn!("an approval notice's click arrived after the native root went");
            return;
        };
        if root.is_terminal() {
            return;
        }
        let job_root = Arc::downgrade(&root);
        let target = target.to_owned();
        let job = Box::new(move || {
            let Some(root) = job_root.upgrade() else {
                return;
            };
            if root.is_terminal() {
                return;
            }
            commit(&root, &target);
        });
        drop(root);
        if let Err(refusal) = dispatch(job) {
            tracing::warn!("an approval notice's click was not dispatched: {refusal:?}");
        }
    })
}

/// The main-thread commit: the reveal FIRST — locked or not, the window
/// comes forward, and what a locked window shows is the lock screen — then
/// the gate of NOW, then the frozen `navigate` event. A locked app is the
/// honest stop: no privileged target leaves this function for a locked UI.
pub(crate) fn commit<R: Runtime>(root: &NativeUiRoot<R>, target: &str) {
    if root.is_terminal() {
        return;
    }
    crate::window::show_and_focus(root.app_handle());
    let Some(shell) = root.shell() else {
        return;
    };
    if shell.quitting() {
        return;
    }
    if shell.lock.is_locked() {
        tracing::info!("the app was locked at the click; no target reached the locked UI");
        return;
    }
    let navigation = Navigate {
        target: target.to_owned(),
        section: NavigationSection::Approvals,
    };
    if let Err(e) = root.app_handle().emit(NAVIGATE, navigation) {
        tracing::warn!("{NAVIGATE} was not delivered: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use apprafter_core::{Context, PathSource};
    use apprafter_desktop_ipc::{Navigate, Settings, NAVIGATE, WINDOW_VISIBILITY};
    use serde_json::json;
    use tauri::{Listener, WebviewUrl};

    use super::{commit, notice_sink};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::native_ui::{MainDispatchRefused, MainThreadDispatch, MainThreadJob, NativeUiRoot};
    use crate::ops::test_clock::ManualClock;
    use crate::settings::SettingsStore;
    use crate::tray::close_core::CloseCore;
    use crate::window::MAIN;

    const T0: u64 = 1_700_000_000_000;

    /// The rig's shell: lock on (so a manual lock really locks), none at
    /// start, the OS's answer faked available.
    fn shell_rig() -> (tempfile::TempDir, Arc<Shell>) {
        let dir = tempfile::tempdir().expect("the rig dir");
        let clock = Arc::new(ManualClock::at(T0));
        let store = SettingsStore::load(dir.path(), &*clock);
        store
            .set(Settings {
                lock_enabled: true,
                lock_on_start: false,
                ..Settings::default()
            })
            .expect("the rig's settings save");
        let shell = Shell::new_with(
            store,
            Arc::new(FakeAuthenticator::new()),
            clock.clone(),
            Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9"),
            ToolSearchPath::known(Default::default(), PathSource::Explicit),
            false,
            ShellExtras::default(),
            |_| {},
        );
        (dir, shell)
    }

    /// The mock app with a hidden `main` window (the app's own label) and
    /// the events it was told of, in wire order: `navigate` payloads and
    /// the reveal's own receipt — `show_and_focus` publishes the
    /// window-visibility facts as its last step, so a recorded publication
    /// is the reveal path's proof, never a visibility claim (the mock
    /// runtime's visibility ask answers fixed `true`).
    #[allow(clippy::type_complexity)]
    fn window_rig() -> (
        tauri::App<tauri::test::MockRuntime>,
        tauri::WebviewWindow<tauri::test::MockRuntime>,
        Arc<Mutex<Vec<String>>>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let app = tauri::test::mock_builder()
            .build(tauri::generate_context!(test = true))
            .expect("the mock app builds");
        let window = tauri::WebviewWindowBuilder::new(&app, MAIN, WebviewUrl::default())
            .visible(false)
            .build()
            .expect("the fixture window builds");
        let navigations = Arc::new(Mutex::new(Vec::new()));
        let reveals = Arc::new(Mutex::new(Vec::new()));
        {
            let navigations = Arc::clone(&navigations);
            app.listen(NAVIGATE, move |event| {
                navigations
                    .lock()
                    .expect("the navigate record")
                    .push(event.payload().to_owned());
            });
        }
        {
            let reveals = Arc::clone(&reveals);
            app.listen(WINDOW_VISIBILITY, move |event| {
                reveals
                    .lock()
                    .expect("the reveal record")
                    .push(event.payload().to_owned());
            });
        }
        (app, window, navigations, reveals)
    }

    /// The published root over the mock app, with the shell bound (C3's
    /// once-only bind — the shape `run` uses).
    fn bound_root(
        app: &tauri::App<tauri::test::MockRuntime>,
        shell: &Arc<Shell>,
    ) -> Arc<NativeUiRoot<tauri::test::MockRuntime>> {
        let root = NativeUiRoot::new(app.handle().clone(), CloseCore::new());
        root.bind_shell(shell)
            .expect("the shell binds to the root once");
        root
    }

    #[test]
    fn an_unlocked_click_reveals_the_window_and_emits_the_frozen_navigate() {
        let (_dir, shell) = shell_rig();
        let (app, _window, navigations, reveals) = window_rig();
        let root = bound_root(&app, &shell);
        assert!(navigations.lock().unwrap().is_empty() && reveals.lock().unwrap().is_empty());

        commit(&root, "prod-eu");

        assert_eq!(
            reveals.lock().unwrap().len(),
            1,
            "the reveal ran: the window-visibility publication is its receipt"
        );
        assert_eq!(
            *navigations.lock().unwrap(),
            vec![r#"{"target":"prod-eu","section":"approvals"}"#],
            "exactly the frozen navigate event, exact payload"
        );
    }

    #[test]
    fn a_locked_click_reveals_first_and_emits_no_target() {
        let (_dir, shell) = shell_rig();
        let (app, _window, navigations, reveals) = window_rig();
        let root = bound_root(&app, &shell);
        let state = shell.lock_now();
        assert!(state.locked, "the rig locks");
        assert!(navigations.lock().unwrap().is_empty() && reveals.lock().unwrap().is_empty());

        commit(&root, "prod-eu");

        assert_eq!(
            reveals.lock().unwrap().len(),
            1,
            "the reveal ran even locked — first: the lock screen is what it shows"
        );
        assert!(
            navigations.lock().unwrap().is_empty(),
            "no privileged target reached the locked UI"
        );
    }

    #[test]
    fn a_terminal_root_commits_nothing() {
        let (_dir, shell) = shell_rig();
        let (app, _window, navigations, reveals) = window_rig();
        let root = bound_root(&app, &shell);
        root.mark_terminal();

        commit(&root, "prod-eu");

        assert!(reveals.lock().unwrap().is_empty());
        assert!(navigations.lock().unwrap().is_empty());
    }

    /// The recording dispatch: jobs queue and run only when the fixture
    /// runs them; the count says what was dispatched at all.
    #[derive(Clone, Default)]
    struct RecordedDispatch {
        jobs: Arc<Mutex<Vec<MainThreadJob>>>,
        dispatched: Arc<AtomicUsize>,
        refused: Arc<AtomicBool>,
    }

    impl RecordedDispatch {
        fn new() -> (Self, MainThreadDispatch) {
            let recorded = Self::default();
            let dispatcher = {
                let recorded = recorded.clone();
                Arc::new(move |job: MainThreadJob| {
                    if recorded.refused.load(Ordering::SeqCst) {
                        return Err(MainDispatchRefused);
                    }
                    recorded.dispatched.fetch_add(1, Ordering::SeqCst);
                    recorded.jobs.lock().unwrap().push(job);
                    Ok(())
                }) as MainThreadDispatch
            };
            (recorded, dispatcher)
        }

        /// Run everything queued so far, FIFO.
        fn run(&self) {
            for job in self.jobs.lock().unwrap().drain(..) {
                job();
            }
        }
    }

    /// The bridge over the injected dispatch, the real code path: one
    /// validated activation per queued job, and the guards of
    /// [`super::notice_sink`] at dispatch.
    #[test]
    fn the_bridge_dispatches_one_job_per_click_and_guards_the_root() {
        let (_dir, shell) = shell_rig();
        let (app, _window, navigations, reveals) = window_rig();
        let root = bound_root(&app, &shell);
        let (recorded, dispatcher) = RecordedDispatch::new();
        let bridge = notice_sink(Arc::downgrade(&root), dispatcher);

        bridge("prod-eu");
        assert_eq!(recorded.dispatched.load(Ordering::SeqCst), 1, "one job");
        assert!(navigations.lock().unwrap().is_empty(), "not yet committed");
        recorded.run();
        assert_eq!(
            reveals.lock().unwrap().len(),
            1,
            "the job ran the commit: the reveal"
        );
        assert_eq!(
            *navigations.lock().unwrap(),
            vec![r#"{"target":"prod-eu","section":"approvals"}"#],
            "the commit emitted the frozen event"
        );

        // A terminal root: the guard at dispatch drops the click — no job,
        // nothing queued, nothing committed.
        root.mark_terminal();
        bridge("prod-eu");
        assert_eq!(recorded.dispatched.load(Ordering::SeqCst), 1);
        recorded.run();
        assert_eq!(navigations.lock().unwrap().len(), 1);
    }

    /// A gone root: the weak upgrade misses and the whole act is one log
    /// line — nothing dispatched, nothing committed.
    #[test]
    fn a_gone_root_activates_nothing() {
        let (recorded, dispatcher) = RecordedDispatch::new();
        let gone = {
            let app = tauri::test::mock_builder()
                .build(tauri::generate_context!(test = true))
                .expect("the disposable app builds");
            let root = NativeUiRoot::new(app.handle().clone(), CloseCore::new());
            let weak = Arc::downgrade(&root);
            drop(root);
            drop(app);
            weak
        };
        let bridge = notice_sink(gone, dispatcher);
        bridge("prod-eu");
        assert_eq!(recorded.dispatched.load(Ordering::SeqCst), 0);
    }

    /// A refused dispatch loses the one-shot click honestly: the sink's
    /// own word is the log line, never an invented retry.
    #[test]
    fn a_refused_dispatch_loses_the_click_and_says_so() {
        let (_dir, shell) = shell_rig();
        let (app, _window, navigations, _reveals) = window_rig();
        let root = bound_root(&app, &shell);
        let (recorded, dispatcher) = RecordedDispatch::new();
        recorded.refused.store(true, Ordering::SeqCst);
        let bridge = notice_sink(Arc::downgrade(&root), dispatcher);

        bridge("prod-eu");

        assert_eq!(recorded.dispatched.load(Ordering::SeqCst), 0);
        assert!(navigations.lock().unwrap().is_empty());
    }

    /// The wire type the commit emits stays the frozen one: exact fields,
    /// exact section, camelCase on the wire.
    #[test]
    fn the_navigation_payload_is_the_frozen_wire_shape() {
        let wire = serde_json::to_value(Navigate {
            target: "prod-eu".to_owned(),
            section: apprafter_desktop_ipc::NavigationSection::Approvals,
        })
        .expect("the frozen wire shape serializes");
        assert_eq!(
            wire,
            json!({"target": "prod-eu", "section": "approvals"}),
            "camelCase target and section, no other field"
        );
    }
}
