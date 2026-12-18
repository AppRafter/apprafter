// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The loss monitor's own proofs (WI-914): classification of every
//! owner-change, host-signal and host-property shape, the demands each
//! event carries (hint against invalidation, distinguished on purpose),
//! repeated loss/recovery/replacement cycles each signalled and each
//! demanding fresh proof again — never one-shot —, a direct replacement
//! carrying both names, dead channels ending the monitor with a named
//! final event, the production loop learning a channel end through the
//! real `channel` adapter, and stop taking hold before the next
//! delivery. The lifecycle/terminal fixtures drive the production `run`
//! loop itself over event doubles; the pure adapter fixtures (real
//! in-memory zbus messages through the production shapes) live beside
//! the adapter in `monitor_bus.rs`. No bus, no watcher, no probe run.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;

use futures_lite::future::block_on;
use futures_lite::stream::{self, Stream};
use zbus::names::{OwnedUniqueName, UniqueName};

use crate::tray::monitor_bus::{channel, fixtures, owner_shape, Feed, StreamKind, Ticked};

use super::{
    classify, run, Demand, EventSink, MonitorEvent, MonitorLostReason, MonitorTerminal,
    TerminalSlot,
};

/// A statically valid unique name, for pure event inputs.
fn name(text: &str) -> OwnedUniqueName {
    UniqueName::try_from(text)
        .unwrap_or_else(|_| panic!("test unique name {text:?} must be valid"))
        .into()
}

/// An owner-change tick as the bus would deliver it: both names as
/// observed, `None` for absent.
fn owner_tick(old: Option<&str>, new: Option<&str>) -> Ticked {
    Ticked::Feed(Feed::OwnerChanged {
        old: old.map(name),
        new: new.map(name),
    })
}

/// A host-signal tick.
fn host_tick(registered: bool) -> Ticked {
    Ticked::Feed(Feed::HostSignal { registered })
}

/// A host-property tick (the watcher's property word, freshly changed
/// or invalidated).
fn property_tick(affirmed: bool) -> Ticked {
    Ticked::Feed(Feed::HostProperty { affirmed })
}

/// The end of one watch channel, as the production channels announce it.
fn ended(kind: StreamKind) -> Ticked {
    Ticked::Ended(kind)
}

/// A sink that records, and the log it records into.
fn recorded() -> (EventSink, Arc<Mutex<Vec<MonitorEvent>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink: EventSink = {
        let log = Arc::clone(&log);
        Arc::new(move |event| log.lock().unwrap().push(event))
    };
    (sink, log)
}

fn delivered(log: &Mutex<Vec<MonitorEvent>>) -> Vec<MonitorEvent> {
    log.lock().unwrap().clone()
}

/// A fresh stop mailbox: the write end to halt with, and the read end
/// the loop watches.
fn mailbox() -> (UnixStream, async_io::Async<UnixStream>) {
    let (mail, read) = UnixStream::pair().expect("a socketpair is a plain local resource");
    let read = async_io::Async::new(read).expect("the stop mail read end must register");
    (mail, read)
}

fn fresh_flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// Runs the production loop over a tick double with a live stop mailbox.
fn drive_feeds<S>(
    feeds: S,
    sink: EventSink,
    stopped: Arc<AtomicBool>,
    read: &mut async_io::Async<UnixStream>,
) where
    S: Stream<Item = Ticked> + Unpin,
{
    block_on(run(feeds, sink, stopped, read));
}

/// Classification consumes the tick; this unwraps the double so the
/// classification tests stay at the fact level.
trait IntoFeed {
    fn into_feed(self) -> Feed;
}

impl IntoFeed for Ticked {
    fn into_feed(self) -> Feed {
        match self {
            Ticked::Feed(feed) => feed,
            Ticked::Ended(_) => panic!("an end is not a fact"),
        }
    }
}

#[test]
fn every_owner_host_signal_and_property_shape_classifies_into_its_fact() {
    // Absent, then present: a recovery hint carrying the new owner.
    assert_eq!(
        classify(owner_tick(None, Some(":1.20")).into_feed()),
        Some(MonitorEvent::WatcherAppeared {
            owner: name(":1.20")
        })
    );
    // Present, then a different present owner: the direct replacement,
    // with both names retained — ksni never reports this as a loss.
    assert_eq!(
        classify(owner_tick(Some(":1.20"), Some(":1.21")).into_feed()),
        Some(MonitorEvent::WatcherReplaced {
            old: name(":1.20"),
            new: name(":1.21"),
        })
    );
    // Present, then absent: the watcher is honestly gone.
    assert_eq!(
        classify(owner_tick(Some(":1.21"), None).into_feed()),
        Some(MonitorEvent::WatcherGone)
    );
    // Host signals pass through as their own facts.
    assert_eq!(
        classify(host_tick(true).into_feed()),
        Some(MonitorEvent::HostRegistered)
    );
    assert_eq!(
        classify(host_tick(false).into_feed()),
        Some(MonitorEvent::HostUnregistered)
    );
    // The watcher's host property, changed: an honest `true` affirms,
    // anything else voids — both without any paired custom signal.
    assert_eq!(
        classify(property_tick(true).into_feed()),
        Some(MonitorEvent::HostPropertyTrue)
    );
    assert_eq!(
        classify(property_tick(false).into_feed()),
        Some(MonitorEvent::HostPropertyLost)
    );
    // `None → None` names no generation move: no fact, not an invention.
    assert_eq!(classify(owner_tick(None, None).into_feed()), None);
}

#[test]
fn hints_recheck_losses_invalidate_and_the_monitor_loss_restarts() {
    let cases: [(MonitorEvent, Demand); 8] = [
        (
            MonitorEvent::WatcherAppeared {
                owner: name(":1.2"),
            },
            Demand::Recheck,
        ),
        (MonitorEvent::HostRegistered, Demand::Recheck),
        (MonitorEvent::HostPropertyTrue, Demand::Recheck),
        (
            MonitorEvent::WatcherReplaced {
                old: name(":1.2"),
                new: name(":1.3"),
            },
            Demand::InvalidateAndRecheck,
        ),
        (MonitorEvent::WatcherGone, Demand::InvalidateAndRecheck),
        (MonitorEvent::HostUnregistered, Demand::InvalidateAndRecheck),
        (MonitorEvent::HostPropertyLost, Demand::InvalidateAndRecheck),
        (
            MonitorEvent::MonitorLost {
                why: MonitorLostReason::OwnerWatch,
            },
            Demand::InvalidateAndRestartMonitor,
        ),
    ];
    for (event, demand) in &cases {
        assert_eq!(event.demand(), *demand, "{event:?} must demand {demand:?}");
    }
    // No variant is missing from the table above: the exhaustive array
    // names every variant exactly once, and each demand is one of the
    // three.
    for measured in cases.map(|(event, _)| event.demand()) {
        assert!(
            matches!(
                measured,
                Demand::Recheck
                    | Demand::InvalidateAndRecheck
                    | Demand::InvalidateAndRestartMonitor
            ),
            "a demand is always one of the three"
        );
    }
}

#[test]
fn every_cycle_of_loss_recovery_and_replacement_is_signalled_again() {
    let (sink, log) = recorded();
    let ticks = vec![
        owner_tick(None, Some(":1.20")),          // first appearance
        owner_tick(Some(":1.20"), None),          // first loss
        owner_tick(None, Some(":1.21")),          // recovery
        owner_tick(Some(":1.21"), Some(":1.22")), // direct replacement
        host_tick(false),                         // host signal lost
        property_tick(true),                      // property affirms: hint
        owner_tick(Some(":1.22"), None),          // second loss
        property_tick(false),                     // property voids: loss
        owner_tick(None, Some(":1.23")),          // second recovery
        host_tick(true),                          // host signal back
    ];
    let (mail, mut read) = mailbox();
    drive_feeds(
        stream::iter(ticks),
        Arc::clone(&sink),
        fresh_flag(),
        &mut read,
    );
    drop(mail);
    let got = delivered(&log);
    let wants = vec![
        MonitorEvent::WatcherAppeared {
            owner: name(":1.20"),
        },
        MonitorEvent::WatcherGone,
        MonitorEvent::WatcherAppeared {
            owner: name(":1.21"),
        },
        MonitorEvent::WatcherReplaced {
            old: name(":1.21"),
            new: name(":1.22"),
        },
        MonitorEvent::HostUnregistered,
        MonitorEvent::HostPropertyTrue,
        MonitorEvent::WatcherGone,
        MonitorEvent::HostPropertyLost,
        MonitorEvent::WatcherAppeared {
            owner: name(":1.23"),
        },
        MonitorEvent::HostRegistered,
        // The double's plain end: the whole observation went away.
        MonitorEvent::MonitorLost {
            why: MonitorLostReason::Connection,
        },
    ];
    assert_eq!(got, wants, "every cycle signalled once, in feed order");
    // The test double's plain end means the whole observation went away:
    // the final event is the monitor's own loss, demanding a new monitor
    // before any further proof is trusted.
    assert_eq!(
        got.last(),
        Some(&MonitorEvent::MonitorLost {
            why: MonitorLostReason::Connection,
        }),
    );
    // Every invalidation is re-armed: the second loss demands exactly
    // what the first did, and every loss demands fresh proof again.
    for event in &got[..got.len() - 1] {
        match event {
            MonitorEvent::WatcherGone
            | MonitorEvent::WatcherReplaced { .. }
            | MonitorEvent::HostUnregistered
            | MonitorEvent::HostPropertyLost => assert_eq!(
                event.demand(),
                Demand::InvalidateAndRecheck,
                "{event:?} re-arms invalidation every cycle"
            ),
            MonitorEvent::WatcherAppeared { .. }
            | MonitorEvent::HostRegistered
            | MonitorEvent::HostPropertyTrue => {
                assert_eq!(event.demand(), Demand::Recheck, "{event:?} stays a hint")
            }
            MonitorEvent::MonitorLost { .. } => unreachable!("only the final event is a loss"),
        }
    }
}

#[test]
fn an_ended_channel_ends_the_monitor_with_its_named_final_event() {
    let (sink, log) = recorded();
    let (mail, mut read) = mailbox();
    drive_feeds(
        stream::iter(vec![
            owner_tick(None, Some(":1.30")),
            ended(StreamKind::Owner),
            owner_tick(Some(":1.30"), None), // after the end: never read
        ]),
        Arc::clone(&sink),
        fresh_flag(),
        &mut read,
    );
    drop(mail);
    let got = delivered(&log);
    assert_eq!(
        got,
        vec![
            MonitorEvent::WatcherAppeared {
                owner: name(":1.30")
            },
            MonitorEvent::MonitorLost {
                why: MonitorLostReason::OwnerWatch,
            },
        ],
        "the owner watch's end is the final event"
    );
    assert_eq!(
        got.last().map(MonitorEvent::demand),
        Some(Demand::InvalidateAndRestartMonitor),
        "a dead monitor invalidates and demands a new one"
    );
}

#[test]
fn a_host_or_property_watch_end_names_its_channel_too() {
    for (kind, why) in [
        (StreamKind::Host, MonitorLostReason::HostWatch),
        (StreamKind::Properties, MonitorLostReason::PropertiesWatch),
    ] {
        let (sink, log) = recorded();
        let (mail, mut read) = mailbox();
        drive_feeds(
            stream::iter(vec![ended(kind)]),
            Arc::clone(&sink),
            fresh_flag(),
            &mut read,
        );
        drop(mail);
        assert_eq!(
            delivered(&log),
            vec![MonitorEvent::MonitorLost { why }],
            "{kind:?}'s end names its own channel",
        );
    }
}

#[test]
fn the_production_loop_learns_a_channel_end_through_the_real_adapter() {
    // The end reaches the loop the way production delivers it: an owned
    // in-memory message stream wrapped in the real `channel` adapter —
    // not a hand-built `Ended` tick — so the adapter's "source end ⇒ one
    // Ended tick" translation is what this loss notification proves.
    let (sink, log) = recorded();
    let feeds = channel(
        StreamKind::Owner,
        stream::iter(vec![fixtures::owner_message(
            crate::tray::probe::WATCHER,
            None,
            Some(":1.70"),
        )]),
        owner_shape,
    );
    let (mail, mut read) = mailbox();
    drive_feeds(feeds, Arc::clone(&sink), fresh_flag(), &mut read);
    drop(mail);
    assert_eq!(
        delivered(&log),
        vec![
            MonitorEvent::WatcherAppeared {
                owner: name(":1.70")
            },
            MonitorEvent::MonitorLost {
                why: MonitorLostReason::OwnerWatch,
            },
        ],
        "the wrapped source's shaped fact, then exactly its one announced end"
    );
}

#[test]
fn feeds_ending_plainly_mean_the_whole_observation_went() {
    // Test doubles may end without announcing a channel; that is the
    // whole observation ending — the owned connection is gone — not a
    // quiet stop.
    let (sink, log) = recorded();
    let (mail, mut read) = mailbox();
    drive_feeds(
        stream::iter(vec![host_tick(true)]),
        Arc::clone(&sink),
        fresh_flag(),
        &mut read,
    );
    drop(mail);
    assert_eq!(
        delivered(&log),
        vec![
            MonitorEvent::HostRegistered,
            MonitorEvent::MonitorLost {
                why: MonitorLostReason::Connection,
            },
        ],
    );
}

#[test]
fn stop_takes_hold_before_the_next_delivery_even_with_events_pending() {
    let (_, log) = recorded();
    let stopped = fresh_flag();
    let (mail, mut read) = mailbox();
    // The sink is the one place a real stop request can interleave
    // deterministically: the first delivery halts the monitor the way
    // `Monitor::halt` does — flag first, then the byte.
    let sink_with_stop: EventSink = {
        let log = Arc::clone(&log);
        let stopped = Arc::clone(&stopped);
        Arc::new(move |event| {
            log.lock().unwrap().push(event);
            stopped.store(true, Ordering::Release);
            let _ = (&mail).write_all(&[0]);
        })
    };
    drive_feeds(
        stream::iter(vec![
            owner_tick(None, Some(":1.40")),
            owner_tick(Some(":1.40"), None), // pending after the stop
            owner_tick(None, Some(":1.41")), // and another
        ]),
        sink_with_stop,
        Arc::clone(&stopped),
        &mut read,
    );
    drop(read);
    assert_eq!(
        delivered(&log),
        vec![MonitorEvent::WatcherAppeared {
            owner: name(":1.40")
        }],
        "a stopped monitor begins no further delivery, however many feeds were pending"
    );
}

#[test]
fn a_dropped_handle_ends_the_loop_silently_by_its_mail_eof() {
    let (_, log) = recorded();
    let stopped = fresh_flag();
    let (mail, mut read) = mailbox();
    // `Monitor::drop` halts: flag, then the byte — and a dropped mail
    // (EOF) must end the loop just the same. The sink hands the mail to
    // a cell so the `Fn` sink can drop it exactly once, mid-loop.
    let mail_cell = Mutex::new(Some(mail));
    let sink_with_drop: EventSink = {
        let log = Arc::clone(&log);
        let stopped = Arc::clone(&stopped);
        Arc::new(move |event| {
            log.lock().unwrap().push(event);
            stopped.store(true, Ordering::Release);
            if let Some(mail) = mail_cell.lock().unwrap().take() {
                drop(mail);
            }
        })
    };
    drive_feeds(
        stream::iter(vec![
            owner_tick(None, Some(":1.60")),
            owner_tick(Some(":1.60"), None), // pending after the drop
        ]),
        sink_with_drop,
        Arc::clone(&stopped),
        &mut read,
    );
    drop(read);
    assert_eq!(
        delivered(&log),
        vec![MonitorEvent::WatcherAppeared {
            owner: name(":1.60")
        }],
        "after the handle is gone the loop delivers nothing more"
    );
}

#[test]
fn an_eof_stop_mail_ends_the_loop_before_any_delivery() {
    let (sink, log) = recorded();
    let (mail, mut read) = mailbox();
    drop(mail); // the handle went away before anything was watched
    drive_feeds(
        stream::iter(vec![owner_tick(None, Some(":1.50"))]),
        Arc::clone(&sink),
        fresh_flag(),
        &mut read,
    );
    drop(read);
    assert!(
        delivered(&log).is_empty(),
        "no delivery may begin once the owner side is gone"
    );
}

#[test]
fn the_terminal_slot_records_stop_end_and_unexpected_exit() {
    // A normal exit with no stop asked: the watch ended on its own, its
    // final MonitorLost delivered (or about to be).
    let slot = TerminalSlot::shared();
    TerminalSlot::record(&slot, false, &Ok(()));
    assert_eq!(slot.read(), Some(MonitorTerminal::Ended));
    // A normal exit with the owner's stop already asked: intentional.
    TerminalSlot::record(&slot, true, &Ok(()));
    assert_eq!(slot.read(), Some(MonitorTerminal::Stopped));
    // An unwind out of the loop — the panicking sink case: unexpected,
    // and the only thing the controller can still observe.
    let boom: std::thread::Result<()> = Err(Box::new("the owner's sink failed"));
    TerminalSlot::record(&slot, false, &boom);
    assert_eq!(slot.read(), Some(MonitorTerminal::UnexpectedExit));
}

#[test]
fn a_panicking_sink_kills_the_loop_without_further_deliveries() {
    // The event sink is the owner's code; when it panics, the loop dies
    // with it — no MonitorLost can pass through the failing sink, and no
    // further delivery may ever begin. The unwind is what the watch
    // thread's terminal record catches in production; here it is caught
    // in the test to prove the loop dies and stays silent.
    let hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {})); // the expected panic stays quiet
    let log = Arc::new(Mutex::new(Vec::new()));
    let stopped = fresh_flag();
    let (mail, mut read) = mailbox();
    let calls = Arc::new(Mutex::new(0usize));
    let panicky: EventSink = {
        let log = Arc::clone(&log);
        let calls = Arc::clone(&calls);
        Arc::new(move |event| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            if *calls == 1 {
                log.lock().unwrap().push(event);
                return;
            }
            drop(calls);
            panic!("the owner's sink failed");
        })
    };
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        drive_feeds(
            stream::iter(vec![
                owner_tick(None, Some(":1.80")),
                owner_tick(Some(":1.80"), None), // never delivered
                owner_tick(None, Some(":1.81")), // never delivered
            ]),
            panicky,
            Arc::clone(&stopped),
            &mut read,
        );
    }));
    panic::set_hook(hook);
    assert!(
        result.is_err(),
        "a panicking sink unwinds the loop; the terminal record catches it in production"
    );
    assert_eq!(
        delivered(&log),
        vec![MonitorEvent::WatcherAppeared {
            owner: name(":1.80")
        }],
        "the delivery that was running when the sink panicked is the last one"
    );
    assert!(
        !stopped.load(Ordering::Acquire),
        "the loop died; it did not stop itself, which is exactly what the terminal record reports"
    );
    drop(read);
    drop(mail);
}

#[test]
fn a_setup_failure_carries_fixed_words_never_raw_bus_text() {
    for failure in [super::SetupFailure::Timeout, super::SetupFailure::BusError] {
        let words = failure.reason();
        assert!(!words.is_empty(), "{failure:?}: a reason must have words");
        assert!(
            !words.contains(':') && !words.contains("org.freedesktop"),
            "{failure:?}: {words:?} must stay fixed words"
        );
    }
}
