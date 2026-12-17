// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The node operation's contact route over the REAL Core path (WI-817, B24):
//! the same owned-executable + mockito-provider fixture the resolved-SSH
//! test uses, extended with an owned fake `kubectl` and a kubeconfig cached
//! in clear so the kube half ANSWERS (`NoNode` — an empty list is the API
//! speaking), against the SSH-only shape (`NotReached` — no kubeconfig, no
//! kubectl) that must never stamp anything. ONE genuinely started notifier
//! runtime — the shell's own handle, over its owned root, with the shell's
//! clock so the record stamps with it — whose target preference is DISABLED
//! first, so only the node operation itself can write contact. Also the
//! post-wait/pre-persistence cancellation proof: a test-clock barrier sits
//! exactly at the receipt's `now_ms`, AFTER the Made answer, and the
//! cancel/admission retirement lands while the command is held there — the
//! genuine result still returns and nothing durable is written.

#[cfg(unix)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
#[cfg(unix)]
use std::time::Duration;

use apprafter_core::Context;
#[cfg(unix)]
use apprafter_core::{CancellationToken, CoreError};
#[cfg(unix)]
use apprafter_desktop_ipc::OpEvent;
use apprafter_desktop_ipc::ReadId;
#[cfg(unix)]
use serde_json::json;

#[cfg(unix)]
use super::OpState;
use super::{run, LONG, SERVICE_KEY, T0};
use super::{FakeAuthenticator, PathSource, Scripted, Settings, ShellExtras, ToolSearchPath};
use crate::app::Shell;
#[cfg(unix)]
use crate::notifier::runtime::{RuntimeStart, SinkEvent};
use crate::ops::test_clock::ManualClock;
use crate::ops::Clock;
#[cfg(unix)]
use crate::ops::EventSink;
#[cfg(unix)]
use crate::read_registry::Registry;
use crate::reads::Dispatcher;
#[cfg(unix)]
use crate::reads::{ReadAnswer, ReadKind};

/// A dispatcher the notifier's own cycles must never reach: the target is
/// disabled, so no read is ever joined through it.
#[cfg(unix)]
struct NoCycles;

#[cfg(unix)]
impl Dispatcher for NoCycles {
    fn read(
        &self,
        _target: &str,
        _kind: ReadKind,
        _cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        Err(Arc::new(CoreError::Cancelled))
    }
}

/// Bounded, strike-free readiness — a timeout is the test's failure.
fn await_bounded(what: &str, ready: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + LONG;
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} never happened"
        );
        std::thread::yield_now();
    }
}

#[cfg(unix)]
#[derive(Default)]
struct Recorder(Mutex<Vec<OpEvent>>);

#[cfg(unix)]
impl EventSink for Recorder {
    fn send(&self, event: &OpEvent) -> bool {
        self.0.lock().unwrap().push(event.clone());
        true
    }
    fn webview(&self) -> &str {
        "test"
    }
}

#[cfg(unix)]
#[test]
fn d5_command_b24_a_real_node_operation_records_only_answered_api_contact() {
    for api in [true, false] {
        use std::os::unix::fs::PermissionsExt;
        let root = cli_core::owner_only::temp_dir("d5-node-contact-").unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let ssh = bin.join("ssh");
        std::fs::write(
            &ssh,
            "#!/bin/sh\ncase \"$1\" in __probe) exit 0;; esac\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
        if api {
            // The owned fake kubectl: the kube half answers through it — an
            // empty node list is the API speaking (`NoNode`, B66).
            let kubectl = bin.join("kubectl");
            std::fs::write(
                &kubectl,
                "#!/bin/sh\ncase \"$*\" in *configz*) echo '{}' ;; *) printf '%s' '{\"items\": []}' ;; esac\n",
            )
            .unwrap();
            std::fs::set_permissions(&kubectl, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut server = mockito::Server::new();
        let route = server
            .mock("GET", "/v1/servers/42")
            .match_header("authorization", "Bearer fixture-token")
            .with_status(200)
            .with_body(json!({"server": {"id":42,"name":"prod-node","status":"running","labels":{},"public_net":{"ipv4":{"ip":"203.0.113.10"},"ipv6":{"ip":"2001:db8:1::/64"}}}}).to_string())
            .expect(1)
            .create();
        let config = root.path().join("store");
        let config_root = config.clone();
        let context = Context::for_desktop(config.clone(), server.url())
            .with_home_dir(Some(root.path().join("home")))
            .with_request_timeout(Duration::from_secs(60));
        cli_core::save_target(
            &context.store(),
            &cli_core::Target {
                name: "prod".into(),
                config: cli_core::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    ..Default::default()
                },
                credentials: cli_core::TargetCredentials {
                    hetzner_token: Some("fixture-token".into()),
                },
            },
        )
        .unwrap();
        let state = config.join("state/prod/.apprafter");
        std::fs::create_dir_all(&state).unwrap();
        let state_body = if api {
            // The kubeconfig cached IN CLEAR: the files store opens it with
            // no key, and the kube half answers through the owned kubectl.
            r#"{"hetzner_cloud":{"server_id":42,"server_name":"prod-node","kubeconfig_yaml":"apiVersion: v1\nkind: Config\nclusters:\n- name: c\n  cluster:\n    server: http://127.0.0.1:9\nusers:\n- name: u\n  user:\n    token: t\ncontexts:\n- name: c\n  context:\n    cluster: c\n    user: u\ncurrent-context: c\n"}}"#.to_string()
        } else {
            r#"{"hetzner_cloud":{"server_id":42,"server_name":"prod-node"}}"#.to_string()
        };
        std::fs::write(state.join("state.json"), state_body).unwrap();
        let clock: Arc<dyn Clock> = Arc::new(ManualClock::at(T0));
        let settings = crate::settings::SettingsStore::load(root.path(), &*clock);
        settings
            .set(Settings {
                lock_on_start: false,
                ..Settings::default()
            })
            .unwrap();
        let shell = Shell::new_with(
            settings,
            Arc::new(FakeAuthenticator::new()),
            Arc::clone(&clock),
            context,
            ToolSearchPath::known(bin.clone().into_os_string(), PathSource::LoginShell),
            false,
            ShellExtras {
                live_read_permission: Some(Ok(())),
                ..ShellExtras::default()
            },
            |_| {},
        );
        assert!(shell.auth.settled(LONG));
        // ONE genuinely started notifier runtime: the shell's OWN handle,
        // over its owned root, with the shell's clock — a record stamps with
        // it. The target's notifier preference is DISABLED before the
        // operation, so only the node operation itself can write contact.
        let notifier_root = cli_core::owner_only::temp_dir("d5-node-contact-notifier-").unwrap();
        // The genuinely started runtime is the shell's OWN handle: the
        // operation's record path goes through exactly this one.
        let runtime = Arc::clone(&shell.notifier);
        let hints = Arc::new(AtomicUsize::new(0));
        let hints_sink = Arc::clone(&hints);
        let sink = Box::new(move |event| {
            if matches!(event, SinkEvent::Pulse) {
                hints_sink.fetch_add(1, Ordering::SeqCst);
            }
        });
        let registry = Registry::new(Arc::new(NoCycles) as Arc<dyn Dispatcher>);
        runtime
            .start(RuntimeStart {
                context: Context::for_desktop(config_root, server.url())
                    .with_home_dir(Some(root.path().join("home"))),
                registry,
                app_data_root: notifier_root.path().to_path_buf(),
                clock: Arc::clone(&clock) as Arc<dyn Clock>,
                sink,
            })
            .expect("the notifier runtime starts");
        await_bounded("the runtime's exclusive service", || {
            runtime.service().is_ok()
        });
        let service = runtime.service().expect("the exclusive service");
        service
            .toggle_set("prod", None, false)
            .expect("the target disabled");
        runtime.wake();
        await_bounded("the publication carrying the DISABLED row", || {
            runtime.info().is_ok_and(|info| {
                info.targets
                    .iter()
                    .any(|row| row.target == "prod" && !row.enabled)
            })
        });
        let hints_before = hints.load(Ordering::SeqCst);
        // The REAL node operation: provider address (mockito), the kube half
        // (owned kubectl, or nothing without a cached kubeconfig), the SSH
        // half (owned executable).
        let recorder = Arc::new(Recorder::default());
        let op =
            crate::target_ops::start_node_status(&shell, "prod".into()).expect("the op started");
        let replay = shell
            .ops
            .subscribe(op, {
                let sink: Arc<dyn EventSink> = recorder.clone();
                sink
            })
            .expect("subscribed")
            .replay;
        recorder.0.lock().unwrap().splice(0..0, replay);
        await_bounded("the real node op ends", || {
            shell
                .ops
                .list()
                .iter()
                .any(|row| row.op_id == op && row.state != OpState::Running)
        });
        let events = recorder.0.lock().unwrap().clone();
        let finished = events
            .iter()
            .rev()
            .find_map(|event| match event {
                OpEvent::Finished { outcome, .. } => Some(outcome.clone()),
                _ => None,
            })
            .expect("the op finished with its report");
        let report_json = match &finished {
            apprafter_core::Outcome::Completed { result } => result,
            other => panic!("the op's outcome is not a completion: {other:?}"),
        };
        let kind = report_json["report"]["apiUnread"]["kind"]
            .as_str()
            .expect("the api verdict");
        if api {
            assert_eq!(kind, "no_node", "the kube half answered: an empty list");
        } else {
            assert_eq!(
                kind, "not_reached",
                "no cached kubeconfig: the API never answered"
            );
        }
        // Durable: ONLY the answered-API run stamps contact, with the
        // runtime's own clock; the published pulse hints once.
        if api {
            await_bounded("the durable contact", || {
                service
                    .observation("prod", 60_000)
                    .expect("readable")
                    .is_some_and(|saved| saved.last_contact == Some(T0))
            });
            assert!(
                hints.load(Ordering::SeqCst) > hints_before,
                "one payloadless pulse hint for the record"
            );
        } else {
            assert!(
                service
                    .observation("prod", 60_000)
                    .expect("readable")
                    .is_none(),
                "an SSH-only shape records nothing"
            );
            assert_eq!(
                hints.load(Ordering::SeqCst),
                hints_before,
                "no hint without a record"
            );
        }
        route.assert();
        runtime.quit();
    }
}

/// A test clock whose `now_ms` can HOLD at a barrier: the receipt instant is
/// the one spot the command touches after the Made answer, so the test can
/// land its cancel/admission retirement exactly between the two.
struct BarrierClock {
    inner: ManualClock,
    holding: AtomicBool,
    at_barrier: AtomicBool,
    gate: (Mutex<bool>, Condvar),
}

impl Clock for BarrierClock {
    fn now_ms(&self) -> u64 {
        if self.holding.load(Ordering::SeqCst) {
            self.at_barrier.store(true, Ordering::SeqCst);
            let (lock, wake) = &self.gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
        }
        self.inner.now_ms()
    }
    fn monotonic_ms(&self) -> u64 {
        self.inner.monotonic_ms()
    }
    fn with_sleep_ms(&self) -> u64 {
        self.inner.with_sleep_ms()
    }
    fn awake_ms(&self) -> u64 {
        self.inner.awake_ms()
    }
}

#[test]
fn d5_command_b24_a_cancel_between_the_answer_and_the_record_stamps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let barrier: Arc<BarrierClock> = Arc::new(BarrierClock {
        inner: ManualClock::at(T0),
        holding: AtomicBool::new(false),
        at_barrier: AtomicBool::new(false),
        gate: (Mutex::new(false), Condvar::new()),
    });
    let clock: Arc<dyn Clock> = barrier.clone();
    let scripted = Arc::new(Scripted::new(1_000));
    let settings = crate::settings::SettingsStore::load(dir.path(), &*clock);
    settings
        .set(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .unwrap();
    let shell = Shell::new_with(
        settings,
        Arc::new(FakeAuthenticator::new()),
        Arc::clone(&clock),
        Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9"),
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras {
            live_read_permission: Some(Ok(())),
            dispatcher: Some(Arc::clone(&scripted) as Arc<dyn Dispatcher>),
            ..ShellExtras::default()
        },
        |_| {},
    );
    assert!(shell.auth.settled(LONG));
    let root = cli_core::owner_only::temp_dir("d5-node-postwait-").unwrap();
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(
            root.path(),
            crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
        )
        .expect("the owned root's service"),
    );
    shell.notifier.retain_service_for_test(Arc::clone(&service));
    let read_id = ReadId(49);
    let stamp = shell.reads.foreground_ticket().expect("admitted");
    shell
        .page_reads
        .reserve(read_id, stamp)
        .expect("the id is free");
    let page = run({
        let shell = Arc::clone(&shell);
        move || crate::read_commands::cluster_status(&shell, "prod".into(), read_id)
    });
    await_bounded("the dispatcher entered the read", || {
        scripted.reads.load(Ordering::SeqCst) != 0
    });
    // Hold the receipt: the command is now exactly BETWEEN the Made answer
    // and the persistence decision.
    barrier.holding.store(true, Ordering::SeqCst);
    scripted.release();
    await_bounded("the command reached the receipt barrier", || {
        barrier.at_barrier.load(Ordering::SeqCst)
    });
    // The cancel and the admission retirement land while it is held there.
    shell.page_reads.cancel(read_id);
    shell.reads.close_foreground();
    let (lock, wake) = &barrier.gate;
    *lock.lock().unwrap() = true;
    wake.notify_all();
    // The genuine Core result still returns whole; nothing durable is
    // written — the post-wait recheck refused the record.
    let answer = page.recv_timeout(LONG).expect("the read finished");
    let Ok(envelope) = answer else {
        panic!("the made answer was lost to the late cancel: {answer:?}");
    };
    let _ = envelope;
    assert!(
        service
            .observation("prod", 60_000)
            .expect("readable")
            .is_none(),
        "a cancel between the answer and the record stamps nothing"
    );
}
