// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Linux tray's honest registration probe (WI-904, ADR 0073): typed
//! verdicts about the StatusNotifierWatcher and this process's own item,
//! read on a caller-provided connection — never a KSNI start, a window, an
//! environment read, or a name this process did not observe on the bus.
//!
//! Two asks, typed apart on purpose. [`preflight`] observes the watcher's
//! unique owner and `IsStatusNotifierHostRegistered` before anything is
//! spawned — no item required. [`own_item_proof`] additionally demands
//! proof that the expected stable SNI `Id` is registered *by this process*:
//! the watcher's item list parsed with zbus's typed bus-name and
//! object-path parsers, every listed service resolved to its unique owner
//! first (an alias is never queried across generations), `Id` and the
//! owning connection's Unix process id read on that unique destination
//! against the caller's expected id and own pid, the surviving match's
//! service revalidated to still name that same connection, and the actual
//! unique connection identity plus the item's object path retained. A host
//! present alone answers [`Preflight::HostReady`] and can never become a
//! [`Registered::Proved`] — the types do not convert.
//!
//! Every bus read runs under one explicit whole-probe deadline
//! ([`PROBE_TIMEOUT`]) with `CacheProperties::No`, and the watcher's owner
//! is read again after the observations. A changed or vanished owner, an
//! ambiguous set of own-item matches, a malformed or unbounded list, and
//! any timeout or bus failure answer honestly — [`Uncertain`] or
//! [`NotProven`], never an optimistic claim, with fixed user-facing words
//! ([`Uncertain::reason`]) and no raw bus error text. The watcher is
//! bracketed by owner reads instead of any derivation from ksni's private
//! instance counter, and no per-run id is invented here. Tests of shapes
//! and verdicts live in `probe_tests.rs`; they are pure and drive no bus.

use std::future::Future;
use std::time::{Duration, Instant};

use zbus::fdo::DBusProxy;
use zbus::names::{BusName, OwnedBusName, OwnedUniqueName, UniqueName};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};
use zbus::Connection;

/// The watcher's well-known name: the freedesktop/KDE StatusNotifierWatcher.
pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// The watcher's object path, as ksni's own proxy declares it.
pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// The StatusNotifierItem interface whose `Id` a candidate must answer with.
pub const SNI_INTERFACE: &str = "org.kde.StatusNotifierItem";
/// The item path when a listed entry carries none of its own: the path the
/// StatusNotifierItem spec (and ksni) serve the item at.
pub const DEFAULT_ITEM_PATH: &str = "/StatusNotifierItem";
/// One probe's whole-future bound: every read races the remaining share of
/// this single deadline, so a silent bus holds the caller no longer than
/// this in total.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// A watcher listing more items than this is treated as malformed, not
/// scanned: no unbounded serial reads.
const MAX_REGISTERED_ITEMS: usize = 64;
/// A listed entry longer than this cannot be a bus name plus object path.
const MAX_ITEM_ENTRY_BYTES: usize = 512;

/// Why a probe cannot claim a truth in either direction. Carried as fixed
/// words ([`Uncertain::reason`]): no raw bus error text reaches a user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncertain {
    /// The watcher's owner changed between the reads that bracket the
    /// observations: the evidence may mix two watcher generations.
    OwnerChanged,
    /// A listed service stopped naming the unique connection it named when
    /// the probe read it: the evidence may mix two item generations.
    AliasChanged,
    /// More than one listed item proved to be this process's own.
    AmbiguousMatches,
    /// The watcher's item list is malformed or beyond the probe's bounds.
    MalformedItems,
    /// A read did not answer within the remaining probe deadline.
    Timeout,
    /// Any other bus failure. The error's own words are never surfaced.
    BusError,
}

impl Uncertain {
    /// The fixed user-facing words for a reason.
    pub fn reason(self) -> &'static str {
        match self {
            Self::OwnerChanged => "the tray watcher changed while the probe watched it",
            Self::AliasChanged => "the tray item's connection changed while the probe proved it",
            Self::AmbiguousMatches => "more than one tray item claims this app's id",
            Self::MalformedItems => "the tray watcher reported an unreadable item list",
            Self::Timeout => "the tray probe did not finish in its time",
            Self::BusError => "the session bus did not answer the tray probe",
        }
    }
}

/// The watcher and host, observed before anything is spawned: no item of
/// this process is required, and nothing here can speak about one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preflight {
    /// A watcher owns its name and reports a registered host.
    HostReady { watcher: OwnedUniqueName },
    /// The watcher's name has no owner right now: honestly absent.
    NoWatcher,
    /// A watcher owns its name but reports no registered host.
    NoHost { watcher: OwnedUniqueName },
    /// Neither absence nor availability may be claimed.
    Unknown { reason: Uncertain },
}

/// Why the watcher's own list proves no item of this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotProven {
    /// No listed item answered `Id` with the expected id.
    IdAbsent,
    /// Items with the expected id are listed, but none on a connection the
    /// bus says belongs to this process.
    ForeignProcess,
    /// An item matched, but the connection behind it stopped owning its
    /// name before the proof was revalidated: nothing live to prove.
    Vanished,
}

/// The registration proof, after a spawn: the watcher plus this process's
/// own item, or the honest reason there is none. A [`Preflight`] answer
/// cannot be turned into any variant of this enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registered {
    /// Exactly one listed item answered the expected `Id` on the unique
    /// connection the bus assigns to this process, its listed service
    /// still named that connection when revalidated, and the watcher's
    /// owner was unchanged around the observations. `connection` is the
    /// actual unique name owning the item, `path` its object path.
    Proved {
        watcher: OwnedUniqueName,
        connection: OwnedUniqueName,
        path: OwnedObjectPath,
    },
    /// The watcher's name has no owner: honestly absent.
    NoWatcher,
    /// A watcher owns its name but reports no registered host.
    NoHost { watcher: OwnedUniqueName },
    /// Watcher and host are there, but no listed item proved to be this
    /// process's own registration.
    ItemMissing {
        watcher: OwnedUniqueName,
        why: NotProven,
    },
    /// Neither proof nor absence may be claimed.
    Unknown { reason: Uncertain },
}

/// One entry of the watcher's `RegisteredStatusNotifierItems`, parsed with
/// zbus's typed parsers: the listed service name and the object path the
/// entry carries, or the spec's default item path when it carries none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedItem {
    pub service: OwnedBusName,
    pub path: OwnedObjectPath,
}

/// The watcher's `RegisteredStatusNotifierItems`, bounded and parsed.
/// Rejects the whole list on one malformed or oversized entry, or a list
/// beyond `MAX_REGISTERED_ITEMS`: conservative, never partially trusted.
pub fn parse_registered_items(raw: &[String]) -> Result<Vec<ListedItem>, Uncertain> {
    if raw.len() > MAX_REGISTERED_ITEMS {
        return Err(Uncertain::MalformedItems);
    }
    let mut items = Vec::with_capacity(raw.len());
    for entry in raw {
        if entry.is_empty() || entry.len() > MAX_ITEM_ENTRY_BYTES {
            return Err(Uncertain::MalformedItems);
        }
        // An entry is a bus name, optionally followed by `/` + the item's
        // object path (the path's own leading slash is the separator). A
        // bare trailing separator names the root path, which no
        // StatusNotifierItem serves: malformed, not scanned.
        let (name, path) = match entry.split_once('/') {
            None => (entry.as_str(), None),
            Some((_name, "")) => return Err(Uncertain::MalformedItems),
            Some((name, tail)) => (name, Some(format!("/{tail}"))),
        };
        let service =
            OwnedBusName::from(BusName::try_from(name).map_err(|_| Uncertain::MalformedItems)?);
        let path = match path {
            None => OwnedObjectPath::from(
                ObjectPath::try_from(DEFAULT_ITEM_PATH).map_err(|_| Uncertain::MalformedItems)?,
            ),
            Some(path) => OwnedObjectPath::from(
                ObjectPath::try_from(path).map_err(|_| Uncertain::MalformedItems)?,
            ),
        };
        items.push(ListedItem { service, path });
    }
    Ok(items)
}

/// One probe's deadline: every read races the remaining share, so the sum
/// of all waits holds to the caller's one bound.
#[derive(Debug, Clone, Copy)]
struct Budget {
    started: Instant,
    total: Duration,
}

impl Budget {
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

/// A bounded bus read: the call's reply, the deadline won, or the bus's
/// own typed error, kept as `fdo` so `NameHasNoOwner` stays distinguishable
/// from every failure this probe cannot interpret. The watcher proxy's own
/// futures resolve to `zbus::Error` and the bus daemon's to `fdo::Error`;
/// both fold into the one `Answer` here.
#[derive(Debug)]
enum Answer<T> {
    Reply(T),
    Timeout,
    Failure(zbus::fdo::Error),
}

async fn bounded<T, E>(budget: &Budget, call: impl Future<Output = Result<T, E>>) -> Answer<T>
where
    E: Into<zbus::fdo::Error>,
{
    let attempt = async {
        match call.await {
            Ok(reply) => Answer::Reply(reply),
            Err(error) => Answer::Failure(error.into()),
        }
    };
    let deadline = async {
        async_io::Timer::after(budget.remaining()).await;
        Answer::Timeout
    };
    futures_lite::future::or(attempt, deadline).await
}

#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
trait Watcher {
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> zbus::Result<Vec<String>>;
}

#[zbus::proxy(interface = "org.kde.StatusNotifierItem", assume_defaults = true)]
trait Item {
    #[zbus(property)]
    fn id(&self) -> zbus::Result<String>;
}

/// A name's unique owner, read fresh on the bus: `None` when the name
/// honestly has no owner, an [`Uncertain`] when the read cannot say.
async fn unique_owner(
    dbus: &DBusProxy<'_>,
    budget: &Budget,
    name: &BusName<'_>,
) -> Result<Option<OwnedUniqueName>, Uncertain> {
    match bounded(budget, dbus.get_name_owner(name.to_owned().into())).await {
        Answer::Reply(owner) => Ok(Some(owner)),
        Answer::Failure(zbus::fdo::Error::NameHasNoOwner(_)) => Ok(None),
        Answer::Failure(_) => Err(Uncertain::BusError),
        Answer::Timeout => Err(Uncertain::Timeout),
    }
}

/// The watcher's unique owner, read fresh.
async fn watcher_owner(
    dbus: &DBusProxy<'_>,
    budget: &Budget,
) -> Result<Option<OwnedUniqueName>, Uncertain> {
    let watcher = BusName::try_from(WATCHER).map_err(|_| Uncertain::BusError)?;
    unique_owner(dbus, budget, &watcher).await
}

/// The typed preflight verdict from the bracketing owner reads and the
/// host answer: pure, so the shapes stay testable without a bus.
fn preflight_verdict(
    owner_before: Option<&UniqueName<'_>>,
    host: Option<bool>,
    owner_after: Result<Option<&UniqueName<'_>>, Uncertain>,
) -> Preflight {
    let Some(before) = owner_before else {
        return Preflight::NoWatcher;
    };
    let Some(host) = host else {
        return Preflight::Unknown {
            reason: Uncertain::BusError,
        };
    };
    let after = match owner_after {
        Ok(Some(after)) => after,
        Ok(None) => return Preflight::NoWatcher,
        Err(reason) => return Preflight::Unknown { reason },
    };
    if before != after {
        return Preflight::Unknown {
            reason: Uncertain::OwnerChanged,
        };
    }
    if host {
        Preflight::HostReady {
            watcher: OwnedUniqueName::from(after.clone()),
        }
    } else {
        Preflight::NoHost {
            watcher: OwnedUniqueName::from(after.clone()),
        }
    }
}

/// The typed registration verdict from the bracketing owner reads, the
/// host answer and the own-item matches already filtered by `Id`, the
/// bus's process id and the alias revalidation: pure, so the verdicts stay
/// testable without a bus. `a_match_vanished` records that one filtered
/// match stopped owning its name before the verdict: it can only turn an
/// otherwise empty proof into [`NotProven::Vanished`].
fn registration_verdict(
    owner_before: Option<&UniqueName<'_>>,
    host: Option<bool>,
    owner_after: Result<Option<&UniqueName<'_>>, Uncertain>,
    matches: Vec<(OwnedUniqueName, OwnedObjectPath)>,
    any_id_match: bool,
    a_match_vanished: bool,
) -> Registered {
    let Some(before) = owner_before else {
        return Registered::NoWatcher;
    };
    let Some(host) = host else {
        return Registered::Unknown {
            reason: Uncertain::BusError,
        };
    };
    if !host {
        return Registered::NoHost {
            watcher: OwnedUniqueName::from(before.clone()),
        };
    }
    let after = match owner_after {
        Ok(Some(after)) => after,
        Ok(None) => return Registered::NoWatcher,
        Err(reason) => return Registered::Unknown { reason },
    };
    if before != after {
        return Registered::Unknown {
            reason: Uncertain::OwnerChanged,
        };
    }
    match matches.as_slice() {
        [] => Registered::ItemMissing {
            watcher: OwnedUniqueName::from(after.clone()),
            why: if a_match_vanished {
                NotProven::Vanished
            } else if any_id_match {
                NotProven::ForeignProcess
            } else {
                NotProven::IdAbsent
            },
        },
        [(connection, path)] => Registered::Proved {
            watcher: OwnedUniqueName::from(after.clone()),
            connection: connection.to_owned(),
            path: path.to_owned(),
        },
        [_, _, ..] => Registered::Unknown {
            reason: Uncertain::AmbiguousMatches,
        },
    }
}

/// Observe the watcher and the host on the caller's connection, before any
/// item is spawned. [`Preflight::NoWatcher`] and [`Preflight::NoHost`] are
/// observations of absence; only [`Preflight::HostReady`] may let a caller
/// proceed to a spawn.
pub async fn preflight(connection: &Connection, budget: Duration) -> Preflight {
    let budget = Budget::start(budget);
    let dbus = match DBusProxy::new(connection).await {
        Ok(dbus) => dbus,
        Err(_) => {
            return Preflight::Unknown {
                reason: Uncertain::BusError,
            }
        }
    };
    let owner_before = match watcher_owner(&dbus, &budget).await {
        Ok(Some(owner)) => owner,
        Ok(None) => return Preflight::NoWatcher,
        Err(reason) => return Preflight::Unknown { reason },
    };
    let watcher = match WatcherProxy::builder(connection)
        .cache_properties(CacheProperties::No)
        .build()
        .await
    {
        Ok(watcher) => watcher,
        Err(_) => {
            return Preflight::Unknown {
                reason: Uncertain::BusError,
            }
        }
    };
    let host = match bounded(&budget, watcher.is_status_notifier_host_registered()).await {
        Answer::Reply(host) => Some(host),
        Answer::Failure(_) | Answer::Timeout => None,
    };
    let owner_after = watcher_owner(&dbus, &budget).await;
    preflight_verdict(
        Some(&*owner_before),
        host,
        owner_after
            .as_ref()
            .map(|owner| owner.as_deref())
            .map_err(|reason| *reason),
    )
}

/// Prove this process's own item, after a spawn, on the caller's
/// connection: the expected stable SNI `Id` and this process's own pid come
/// from the caller, never from the environment. `own_item_proof` observes
/// the watcher bracketed by fresh owner reads, demands the host, parses the
/// watcher's item list, and retains the one listed item whose `Id` matches
/// and whose owning connection the bus assigns to `own_pid` — its actual
/// unique connection identity and object path. Anything else is honest
/// absence ([`Registered::NoWatcher`], [`Registered::NoHost`],
/// [`Registered::ItemMissing`]) or honest [`Registered::Unknown`].
pub async fn own_item_proof(
    connection: &Connection,
    budget: Duration,
    expected_id: &str,
    own_pid: u32,
) -> Registered {
    let budget = Budget::start(budget);
    let dbus = match DBusProxy::new(connection).await {
        Ok(dbus) => dbus,
        Err(_) => {
            return Registered::Unknown {
                reason: Uncertain::BusError,
            }
        }
    };
    let owner_before = match watcher_owner(&dbus, &budget).await {
        Ok(Some(owner)) => owner,
        Ok(None) => return Registered::NoWatcher,
        Err(reason) => return Registered::Unknown { reason },
    };
    let watcher = match WatcherProxy::builder(connection)
        .cache_properties(CacheProperties::No)
        .build()
        .await
    {
        Ok(watcher) => watcher,
        Err(_) => {
            return Registered::Unknown {
                reason: Uncertain::BusError,
            }
        }
    };
    let host = match bounded(&budget, watcher.is_status_notifier_host_registered()).await {
        Answer::Reply(host) => host,
        Answer::Failure(_) | Answer::Timeout => {
            return Registered::Unknown {
                reason: Uncertain::BusError,
            }
        }
    };
    let raw_items = match bounded(&budget, watcher.registered_status_notifier_items()).await {
        Answer::Reply(raw) => raw,
        Answer::Failure(_) | Answer::Timeout => {
            return Registered::Unknown {
                reason: Uncertain::BusError,
            }
        }
    };
    let items = match parse_registered_items(&raw_items) {
        Ok(items) => items,
        Err(reason) => return Registered::Unknown { reason },
    };
    let mut proven: Vec<(OwnedUniqueName, OwnedObjectPath)> = Vec::new();
    let mut any_id_match = false;
    let mut a_match_vanished = false;
    for item in &items {
        // Every listed service is resolved to its unique owner first, so
        // the Id and pid queries below always address one generation of one
        // connection: a well-known alias cannot change owners under the
        // probe, and a unique name is already its own identity.
        let unique: OwnedUniqueName = match &*item.service {
            BusName::Unique(name) => OwnedUniqueName::from(name.clone()),
            BusName::WellKnown(_) => {
                match unique_owner(&dbus, &budget, &*item.service).await {
                    Ok(Some(owner)) => owner,
                    // Nothing lives behind the alias right now: an unrelated
                    // empty shape to skip within the bounds, not a claim.
                    Ok(None) => continue,
                    Err(reason) => return Registered::Unknown { reason },
                }
            }
        };
        let unique_bus = BusName::from(unique.clone());
        let built = ItemProxy::builder(connection)
            .destination(unique_bus.as_ref())
            .and_then(|builder| builder.path(item.path.as_ref()))
            .map(|builder| builder.cache_properties(CacheProperties::No));
        let candidate = match built {
            Ok(builder) => builder.build().await,
            Err(_) => {
                return Registered::Unknown {
                    reason: Uncertain::BusError,
                }
            }
        };
        let candidate = match candidate {
            Ok(candidate) => candidate,
            Err(_) => {
                return Registered::Unknown {
                    reason: Uncertain::BusError,
                }
            }
        };
        let id = match bounded(&budget, candidate.id()).await {
            Answer::Reply(id) => id,
            // The shared deadline ran out mid-scan: an honest unknown, not
            // a quiet skip.
            Answer::Timeout => {
                return Registered::Unknown {
                    reason: Uncertain::Timeout,
                }
            }
            // An object that cannot answer its own Id (a stale listing)
            // proves nothing and cannot be this process's live item.
            Answer::Failure(_) => continue,
        };
        if id != expected_id {
            continue;
        }
        any_id_match = true;
        let pid = match bounded(
            &budget,
            dbus.get_connection_unix_process_id(unique_bus.as_ref()),
        )
        .await
        {
            Answer::Reply(pid) => pid,
            Answer::Timeout => {
                return Registered::Unknown {
                    reason: Uncertain::Timeout,
                }
            }
            // The connection is gone: that item can no longer prove us.
            Answer::Failure(_) => continue,
        };
        if pid != own_pid {
            continue;
        }
        // Before the proof is kept, the listed service must still name the
        // same unique connection the queries just addressed.
        match unique_owner(&dbus, &budget, &*item.service).await {
            Ok(Some(current)) if current.as_ref() == unique.as_ref() => {
                proven.push((unique, item.path.to_owned()))
            }
            // The connection behind the match is gone: no live proof.
            Ok(None) => a_match_vanished = true,
            // The alias switched generations mid-proof: mixed evidence.
            Ok(Some(_)) => {
                return Registered::Unknown {
                    reason: Uncertain::AliasChanged,
                }
            }
            Err(reason) => return Registered::Unknown { reason },
        }
    }
    let owner_after = watcher_owner(&dbus, &budget).await;
    registration_verdict(
        Some(&*owner_before),
        Some(host),
        owner_after
            .as_ref()
            .map(|owner| owner.as_deref())
            .map_err(|reason| *reason),
        proven,
        any_id_match,
        a_match_vanished,
    )
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
