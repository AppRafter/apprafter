// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Linux tray monitor's bus adaptation (WI-914 continuation): the
//! subscription and stream-shaping half of [`super::monitor`], split so
//! the lifecycle and its terminal handoff stay readable. Every channel
//! the monitor watches is installed here, bounded by one deadline, and
//! shaped into the loop's [`Ticked`] vocabulary — with the end of each
//! channel announced exactly once, as an item, so the loop can say
//! which observation died. Nothing here builds a session, reads a
//! default bus, parses the watcher's item list, or claims any fact
//! about registration: fresh reads stay the probe's
//! ([`super::super::probe`]).
//!
//! The channels, in readiness order ([`setup`]):
//!
//! - the watcher's `NameOwnerChanged`, match-ruled to the watcher's
//!   name (the exact shape ksni itself subscribes), shaped by
//!   [`owner_shape`]/[`owner_feed`];
//! - the bus's `PropertiesChanged` for the watcher's interface, shaped
//!   by [`property_shape`]/[`property_feed`]: only the watcher's
//!   `IsStatusNotifierHostRegistered` is relevant — a changed `true`
//!   affirms, a changed anything-else (false or unparseable) and an
//!   invalidated entry both void the property's word — every other
//!   interface or property is ignored;
//! - the watcher's `StatusNotifierHostRegistered` /
//!   `StatusNotifierHostUnregistered` signals, kept alongside the
//!   property watch (a watcher may honour either, neither, or both);
//!
//! and the three merged by [`merge`], which keeps drawing from the
//! survivors until the monitor ends at the first channel end.
//! [`Channel`] is the generic end-announcing adapter every channel
//! goes through, so its "source end ⇒ one [`Ticked::Ended`]" translation
//! has one definition shared by production and tests.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use futures_lite::stream::{self, Stream};
use zbus::fdo::{
    DBusProxy, NameOwnerChanged, NameOwnerChangedStream, PropertiesChanged,
    PropertiesChangedStream, PropertiesProxy,
};
use zbus::proxy::CacheProperties;
use zbus::Connection;

use super::probe::{PROBE_TIMEOUT, WATCHER, WATCHER_PATH};

// One setup's whole bound: installing every subscription races this
// single deadline, so a silent bus holds the caller no longer than this
// in total — the probe's own bound, reused so one number governs both
// asks (probe.rs `PROBE_TIMEOUT`).
pub(crate) const SETUP_TIMEOUT: Duration = PROBE_TIMEOUT;

/// The watcher's property whose word the monitor follows (the SNI
/// watcher's registered-host flag).
pub(crate) const HOST_REGISTERED_PROP: &str = "IsStatusNotifierHostRegistered";

/// One observed bus fact, already shaped for the loop: an owner change
/// with both names as observed, a host signal, or the watcher's host
/// property changing or losing its cached word. Test doubles feed the
/// same shape, so the loop's semantics have one definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Feed {
    OwnerChanged {
        old: Option<zbus::names::OwnedUniqueName>,
        new: Option<zbus::names::OwnedUniqueName>,
    },
    HostSignal {
        registered: bool,
    },
    HostProperty {
        affirmed: bool,
    },
}

/// Which watch channel a tick came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamKind {
    Owner,
    Properties,
    Host,
}

/// One item of the loop's merged feed: a fact, or the end of one watch
/// channel. An end ends the monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ticked {
    Feed(Feed),
    Ended(StreamKind),
}

/// One setup's deadline: every subscription races the remaining share,
/// so the sum of all waits holds to the caller's one bound. The probe's
/// budget shape, kept private here too.
#[derive(Debug, Clone, Copy)]
struct SetupBudget {
    started: Instant,
    total: Duration,
}

impl SetupBudget {
    fn start(total: Duration) -> Self {
        Self {
            started: Instant::now(),
            total,
        }
    }

    fn remaining(&self) -> Duration {
        self.total.saturating_sub(self.started.elapsed())
    }
}

/// A bounded subscription: its result, or `None` when the remaining
/// setup share ran out.
async fn bounded<T>(budget: &SetupBudget, call: impl Future<Output = T>) -> Option<T> {
    let attempt = async { Some(call.await) };
    let deadline = async {
        async_io::Timer::after(budget.remaining()).await;
        None
    };
    futures_lite::future::or(attempt, deadline).await
}

/// The watcher's signals, subscribed for the monitor alone. No property
/// and no method of the watcher is read here — fresh reads stay the
/// probe's; this face exists only so the host registration signals can
/// be subscribed on the owned connection. The host *property* is
/// followed through the bus's own `PropertiesChanged` signal instead,
/// on the standard [`PropertiesProxy`].
#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
trait WatcherSignals {
    #[zbus(signal)]
    fn status_notifier_host_registered(&self) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_host_unregistered(&self) -> zbus::Result<()>;
}

/// One watched owner-change message, shaped into a [`Feed`]. A message
/// that cannot be parsed, or that does not name the watcher (the match
/// rule should have kept it out; the defence costs nothing), is no
/// information at all: ignored, not invented.
fn owner_feed(message: &NameOwnerChanged) -> Option<Feed> {
    let args = message.args().ok()?;
    match &args.name {
        zbus::names::BusName::WellKnown(name) if name.as_str() == WATCHER => {}
        _ => return None,
    }
    // The watcher's names arrive as `Optional<UniqueName>` (zvariant's
    // DBus-none-aware wrapper); convert each into its plain `Option`
    // explicitly, then carry owned unique names.
    let old: Option<zbus::names::UniqueName<'_>> = args.old_owner.clone().into();
    let new: Option<zbus::names::UniqueName<'_>> = args.new_owner.clone().into();
    Some(Feed::OwnerChanged {
        old: old.map(zbus::names::OwnedUniqueName::from),
        new: new.map(zbus::names::OwnedUniqueName::from),
    })
}

/// One watched `PropertiesChanged` message, shaped into a [`Feed`].
/// Only the watcher interface's `IsStatusNotifierHostRegistered`
/// matters: a change whose new value parses to `true` affirms the
/// host's word; a change to anything else — `false`, or a value this
/// adapter cannot honestly parse — and an invalidated entry both void
/// it. An unrelated interface (the match rule should have kept it out),
/// an unrelated property, or an unparseable message is no information:
/// ignored, not invented.
fn property_feed(message: &PropertiesChanged) -> Option<Feed> {
    let args = message.args().ok()?;
    if args.interface_name.as_str() != WATCHER {
        return None;
    }
    let changed = args.changed_properties.get(HOST_REGISTERED_PROP);
    match changed {
        // A fresh value: only an honest `true` affirms; anything else —
        // `false` or an unparseable word — voids it.
        Some(value) => Some(Feed::HostProperty {
            affirmed: value.downcast_ref::<bool>().ok() == Some(true),
        }),
        // No fresh value: the entry is relevant only when the watcher
        // invalidated the host property's cached word.
        None => {
            let invalidated = args
                .invalidated_properties
                .iter()
                .any(|property| *property == HOST_REGISTERED_PROP);
            invalidated.then_some(Feed::HostProperty { affirmed: false })
        }
    }
}

/// The production owner channel's shape: [`owner_feed`] wrapped as a
/// tick, shared by [`merge`] and the adapter's tests.
pub(crate) fn owner_shape(message: &NameOwnerChanged) -> Option<Ticked> {
    owner_feed(message).map(Ticked::Feed)
}

/// The production host-property channel's shape: [`property_feed`]
/// wrapped as a tick.
pub(crate) fn property_shape(message: &PropertiesChanged) -> Option<Ticked> {
    property_feed(message).map(Ticked::Feed)
}

/// The host-registered signal channel's shape: the signal carries no
/// arguments, so its arrival is the whole fact. Private: the generated
/// signal type is private, and only [`merge`] and this module's tests
/// consume the shape.
fn host_up_shape(_: &StatusNotifierHostRegistered) -> Option<Ticked> {
    Some(Ticked::Feed(Feed::HostSignal { registered: true }))
}

/// The host-unregistered signal channel's shape.
fn host_down_shape(_: &StatusNotifierHostUnregistered) -> Option<Ticked> {
    Some(Ticked::Feed(Feed::HostSignal { registered: false }))
}

/// One real watch channel, ending exactly once with its [`StreamKind`],
/// its items passing through `shape`. The end is an item, not a
/// terminated stream, so the loop can say which channel died.
pub(crate) struct Channel<S, F> {
    source: Option<Pin<Box<S>>>,
    shape: F,
    kind: StreamKind,
}

impl<S, T, F> Stream for Channel<S, F>
where
    S: Stream<Item = T>,
    F: FnMut(&T) -> Option<Ticked> + Unpin,
{
    type Item = Ticked;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Ticked>> {
        // The borrow keeps the source and the shaper both reachable; a
        // filtered item loops straight back into the same poll.
        let this = &mut *self;
        loop {
            let Some(source) = this.source.as_mut() else {
                return std::task::Poll::Ready(None);
            };
            match source.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(item)) => {
                    if let Some(tick) = (this.shape)(&item) {
                        return std::task::Poll::Ready(Some(tick));
                    }
                    // An uninformative item: keep watching.
                }
                std::task::Poll::Ready(None) => {
                    this.source = None;
                    return std::task::Poll::Ready(Some(Ticked::Ended(this.kind)));
                }
                std::task::Poll::Pending => return std::task::Poll::Pending,
            }
        }
    }
}

/// One real watch channel's constructor: wraps an owned source with its
/// shape, so production ([`merge`]) and the adapter's tests drive the
/// same end-announcing adapter.
pub(crate) fn channel<S, T, F>(kind: StreamKind, source: S, shape: F) -> Channel<S, F>
where
    S: Stream<Item = T>,
    F: FnMut(&T) -> Option<Ticked> + Unpin,
{
    Channel {
        source: Some(Box::pin(source)),
        shape,
        kind,
    }
}

/// The four live channels merged into one tick stream. `or` keeps
/// drawing from the survivors, so each dead channel's single `Ended`
/// tick is delivered while the rest keep feeding until the monitor ends
/// at the first end.
fn merge(
    owner: NameOwnerChangedStream,
    properties: PropertiesChangedStream,
    host_up: StatusNotifierHostRegisteredStream,
    host_down: StatusNotifierHostUnregisteredStream,
) -> Pin<Box<dyn Stream<Item = Ticked> + Send>> {
    let owner = channel(StreamKind::Owner, owner, owner_shape);
    let properties = channel(StreamKind::Properties, properties, property_shape);
    let host_up = channel(StreamKind::Host, host_up, host_up_shape);
    let host_down = channel(StreamKind::Host, host_down, host_down_shape);
    Box::pin(stream::or(
        owner,
        stream::or(properties, stream::or(host_up, host_down)),
    ))
}

/// Install every subscription on the caller's connection, bounded by one
/// deadline. Readiness is exactly this returning `Ok`: all four channels
/// exist before any event can be delivered and before any caller may
/// trust a proof taken after [`super::monitor::start`]. Nothing here
/// builds a session or touches a default bus — the connection is the
/// caller's, retained by the [`super::monitor::Monitor`].
pub(crate) async fn setup(
    connection: &Connection,
) -> Result<Pin<Box<dyn Stream<Item = Ticked> + Send>>, super::monitor::SetupFailure> {
    let budget = SetupBudget::start(SETUP_TIMEOUT);
    let dbus = bounded(&budget, DBusProxy::new(connection))
        .await
        .ok_or(super::monitor::SetupFailure::Timeout)?
        .map_err(|_| super::monitor::SetupFailure::BusError)?;
    let owner = bounded(
        &budget,
        dbus.receive_name_owner_changed_with_args(&[(0, WATCHER)]),
    )
    .await
    .ok_or(super::monitor::SetupFailure::Timeout)?
    .map_err(|_| super::monitor::SetupFailure::BusError)?;
    let properties = bounded(&budget, async {
        PropertiesProxy::builder(connection)
            .destination(WATCHER)?
            .path(WATCHER_PATH)?
            .cache_properties(CacheProperties::No)
            .build()
            .await
    })
    .await
    .ok_or(super::monitor::SetupFailure::Timeout)?
    .map_err(|_| super::monitor::SetupFailure::BusError)?;
    let property_changes = bounded(
        &budget,
        properties.receive_properties_changed_with_args(&[(0, WATCHER)]),
    )
    .await
    .ok_or(super::monitor::SetupFailure::Timeout)?
    .map_err(|_| super::monitor::SetupFailure::BusError)?;
    let watcher = bounded(
        &budget,
        WatcherSignalsProxy::builder(connection)
            .cache_properties(CacheProperties::No)
            .build(),
    )
    .await
    .ok_or(super::monitor::SetupFailure::Timeout)?
    .map_err(|_| super::monitor::SetupFailure::BusError)?;
    let host_up = bounded(&budget, watcher.receive_status_notifier_host_registered())
        .await
        .ok_or(super::monitor::SetupFailure::Timeout)?
        .map_err(|_| super::monitor::SetupFailure::BusError)?;
    let host_down = bounded(&budget, watcher.receive_status_notifier_host_unregistered())
        .await
        .ok_or(super::monitor::SetupFailure::Timeout)?
        .map_err(|_| super::monitor::SetupFailure::BusError)?;
    Ok(merge(owner, property_changes, host_up, host_down))
}

/// In-memory message doubles for the bus adaptation's fixtures: real
/// zbus message types built without a bus, so the production shapes and
/// the production loop are exercised on them. Test-only, and visible to
/// the loop/lifecycle fixtures in `monitor_tests.rs` too.
#[cfg(test)]
pub(crate) mod fixtures {
    use std::collections::HashMap;

    use zbus::fdo::{NameOwnerChanged, PropertiesChanged};
    use zbus::message::Message;
    use zbus::zvariant::{OwnedValue, Value};

    use super::HOST_REGISTERED_PROP;
    use crate::tray::probe::{WATCHER, WATCHER_PATH};

    /// A real `NameOwnerChanged` message naming the watcher's move, the
    /// way the bus delivers it: an absent owner arrives as the empty
    /// string, which the args' `Optional`/`NoneValue` pair turns back
    /// into `None` on the way out.
    pub(crate) fn owner_message(
        name: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) -> NameOwnerChanged {
        let message = Message::signal(WATCHER_PATH, "org.freedesktop.DBus", "NameOwnerChanged")
            .expect("the fixed test path/interface/member must build")
            .build(&(name, old.unwrap_or(""), new.unwrap_or("")))
            .expect("the fixed owner-change body must serialize");
        NameOwnerChanged::from_message(message).expect("a built owner-change message must be one")
    }

    /// A real `PropertiesChanged` message as the bus delivers it:
    /// optionally one changed property with its fresh value, plus the
    /// invalidated list. The value is a `Value` so the fixtures can also
    /// name words this adapter cannot honestly parse.
    pub(crate) fn properties_message(
        interface: &str,
        changed: Option<(&str, Value<'static>)>,
        invalidated: &[&str],
    ) -> PropertiesChanged {
        let mut map: HashMap<String, OwnedValue> = HashMap::new();
        if let Some((key, value)) = changed {
            map.insert(
                key.to_string(),
                OwnedValue::try_from(value).expect("the fixture's value must convert"),
            );
        }
        let message = Message::signal(
            WATCHER_PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
        )
        .expect("the fixed test path/interface/member must build")
        .build(&(interface, map, invalidated.to_vec()))
        .expect("the fixed properties-changed body must serialize");
        PropertiesChanged::from_message(message)
            .expect("a built properties-changed message must be one")
    }

    /// The watcher's host property, changed to `value`, on the watcher's
    /// interface.
    pub(crate) fn watcher_host_property_changed(value: Value<'static>) -> PropertiesChanged {
        properties_message(WATCHER, Some((HOST_REGISTERED_PROP, value)), &[])
    }

    /// The watcher's host property, invalidated with no fresh value, on
    /// the watcher's interface.
    pub(crate) fn watcher_host_property_invalidated() -> PropertiesChanged {
        properties_message(WATCHER, None, &[HOST_REGISTERED_PROP])
    }

    /// A real `StatusNotifierHostRegistered` message from the watcher.
    pub(crate) fn host_registered_message() -> super::StatusNotifierHostRegistered {
        let message = Message::signal(WATCHER_PATH, WATCHER, "StatusNotifierHostRegistered")
            .expect("the fixed test path/interface/member must build")
            .build(&())
            .expect("an argument-less signal body must serialize");
        super::StatusNotifierHostRegistered::from_message(message)
            .expect("a built host-registered message must be one")
    }

    /// A real `StatusNotifierHostUnregistered` message from the watcher.
    pub(crate) fn host_unregistered_message() -> super::StatusNotifierHostUnregistered {
        let message = Message::signal(WATCHER_PATH, WATCHER, "StatusNotifierHostUnregistered")
            .expect("the fixed test path/interface/member must build")
            .build(&())
            .expect("an argument-less signal body must serialize");
        super::StatusNotifierHostUnregistered::from_message(message)
            .expect("a built host-unregistered message must be one")
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;
    use futures_lite::stream::{self, StreamExt};
    use zbus::names::{OwnedUniqueName, UniqueName};
    use zbus::zvariant::Value;

    use super::fixtures;
    use super::{
        channel, host_down_shape, host_up_shape, owner_shape, property_shape, Feed, StreamKind,
        Ticked, HOST_REGISTERED_PROP,
    };
    use crate::tray::probe::WATCHER;

    /// A statically valid unique name, for pure event inputs.
    fn owner(text: &str) -> OwnedUniqueName {
        UniqueName::try_from(text)
            .unwrap_or_else(|_| panic!("test unique name {text:?} must be valid"))
            .into()
    }

    #[test]
    fn the_production_owner_channel_shapes_filters_and_ends_exactly_once() {
        let messages = vec![
            fixtures::owner_message(WATCHER, None, Some(":1.20")),
            fixtures::owner_message(WATCHER, Some(":1.20"), Some(":1.21")),
            // A message the match rule should have kept out: no
            // information, no tick, but no end either.
            fixtures::owner_message("org.example.Unrelated", None, Some(":1.99")),
        ];
        let ticks: Vec<Ticked> =
            block_on(channel(StreamKind::Owner, stream::iter(messages), owner_shape).collect());
        assert_eq!(
            ticks,
            vec![
                Ticked::Feed(Feed::OwnerChanged {
                    old: None,
                    new: Some(owner(":1.20")),
                }),
                Ticked::Feed(Feed::OwnerChanged {
                    old: Some(owner(":1.20")),
                    new: Some(owner(":1.21")),
                }),
                Ticked::Ended(StreamKind::Owner),
            ],
            "shaped delivery in order, filtered items skipped, exactly one end, then done"
        );
    }

    #[test]
    fn the_production_property_channel_shapes_and_ends_exactly_once() {
        let messages = vec![
            fixtures::watcher_host_property_changed(Value::Bool(true)),
            // An unrelated property is no information, not an end.
            fixtures::properties_message(
                WATCHER,
                Some(("ProtocolVersion", Value::Bool(true))),
                &[],
            ),
        ];
        let ticks: Vec<Ticked> = block_on(
            channel(
                StreamKind::Properties,
                stream::iter(messages),
                property_shape,
            )
            .collect(),
        );
        assert_eq!(
            ticks,
            vec![
                Ticked::Feed(Feed::HostProperty { affirmed: true }),
                Ticked::Ended(StreamKind::Properties),
            ],
        );
    }

    #[test]
    fn the_host_signal_channels_shape_their_one_fact_and_end() {
        let up: Vec<Ticked> = block_on(
            channel(
                StreamKind::Host,
                stream::iter(vec![fixtures::host_registered_message()]),
                host_up_shape,
            )
            .collect(),
        );
        assert_eq!(
            up,
            vec![
                Ticked::Feed(Feed::HostSignal { registered: true }),
                Ticked::Ended(StreamKind::Host)
            ]
        );
        let down: Vec<Ticked> = block_on(
            channel(
                StreamKind::Host,
                stream::iter(vec![fixtures::host_unregistered_message()]),
                host_down_shape,
            )
            .collect(),
        );
        assert_eq!(
            down,
            vec![
                Ticked::Feed(Feed::HostSignal { registered: false }),
                Ticked::Ended(StreamKind::Host)
            ]
        );
    }

    #[test]
    fn the_channel_stays_pending_without_fabricating_an_end() {
        // One real message, then silence forever: the channel must
        // deliver the shaped tick and then stay pending — no invented
        // end, which would kill the monitor half-blind. The race is
        // decided without timers: `or` polls the channel first and only
        // falls through to the ready side when the channel is pending.
        #[derive(Debug, PartialEq)]
        enum Step {
            Tick(Option<Ticked>),
            Silence,
        }
        let source = stream::iter(vec![fixtures::owner_message(WATCHER, None, Some(":1.30"))])
            .chain(stream::pending());
        let mut ticks = channel(StreamKind::Owner, source, owner_shape);
        block_on(async {
            let first = futures_lite::future::or(
                async { Step::Tick(ticks.next().await) },
                futures_lite::future::ready(Step::Silence),
            )
            .await;
            assert_eq!(
                first,
                Step::Tick(Some(Ticked::Feed(Feed::OwnerChanged {
                    old: None,
                    new: Some(owner(":1.30")),
                }))),
            );
            let second = futures_lite::future::or(
                async { Step::Tick(ticks.next().await) },
                futures_lite::future::ready(Step::Silence),
            )
            .await;
            assert_eq!(
                second,
                Step::Silence,
                "a silent source keeps the channel pending; it must not fabricate an end"
            );
        });
    }

    #[test]
    fn a_property_true_change_affirms_false_and_unparseable_void_invalidated_voids() {
        // A `true` change affirms.
        assert_eq!(
            property_shape(&fixtures::watcher_host_property_changed(Value::Bool(true))),
            Some(Ticked::Feed(Feed::HostProperty { affirmed: true })),
        );
        // A `false` change voids.
        assert_eq!(
            property_shape(&fixtures::watcher_host_property_changed(Value::Bool(false))),
            Some(Ticked::Feed(Feed::HostProperty { affirmed: false })),
        );
        // A value this adapter cannot honestly parse voids too: no
        // invention of a `true` from a word it cannot read.
        assert_eq!(
            property_shape(&fixtures::watcher_host_property_changed(Value::U64(7))),
            Some(Ticked::Feed(Feed::HostProperty { affirmed: false })),
        );
        // An invalidated entry with no fresh value voids.
        assert_eq!(
            property_shape(&fixtures::watcher_host_property_invalidated()),
            Some(Ticked::Feed(Feed::HostProperty { affirmed: false })),
        );
        // Both at once (a changed word plus the invalidation) is still
        // one fact, read from the fresh word.
        assert_eq!(
            property_shape(&fixtures::properties_message(
                WATCHER,
                Some((HOST_REGISTERED_PROP, Value::Bool(false))),
                &[HOST_REGISTERED_PROP],
            )),
            Some(Ticked::Feed(Feed::HostProperty { affirmed: false })),
        );
    }

    #[test]
    fn unrelated_interfaces_and_properties_are_ignored() {
        // An unrelated property on the watcher's interface.
        assert_eq!(
            property_shape(&fixtures::properties_message(
                WATCHER,
                Some(("ProtocolVersion", Value::Bool(false))),
                &[],
            )),
            None,
        );
        // An unrelated invalidated property.
        assert_eq!(
            property_shape(&fixtures::properties_message(
                WATCHER,
                None,
                &["ProtocolVersion"],
            )),
            None,
        );
        // The host property named on a foreign interface (the match rule
        // should have kept it out; the defence costs nothing).
        assert_eq!(
            property_shape(&fixtures::properties_message(
                "org.example.Other",
                Some((HOST_REGISTERED_PROP, Value::Bool(false))),
                &[],
            )),
            None,
        );
        // A host signal shape ignores its input entirely: the arrival is
        // the whole fact.
        assert_eq!(
            host_up_shape(&fixtures::host_registered_message()),
            Some(Ticked::Feed(Feed::HostSignal { registered: true })),
        );
        assert_eq!(
            host_down_shape(&fixtures::host_unregistered_message()),
            Some(Ticked::Feed(Feed::HostSignal { registered: false })),
        );
    }
}
