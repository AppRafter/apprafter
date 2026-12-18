// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The registration probe's own proofs (WI-904): the item-list parser's
//! shapes and bounds, the bracketed preflight verdicts, the registration
//! verdicts' honesty (changed or vanished owner, ambiguous or foreign
//! matches never claim proof), and that a host present alone — a preflight
//! fact — can never become an own-item proof. Every test here is pure:
//! typed bus names and paths built in memory, no bus, no spawn, no
//! executor, no real RPC claim.

use zbus::names::{OwnedUniqueName, UniqueName};
use zbus::zvariant::OwnedObjectPath;

use super::{
    parse_registered_items, preflight_verdict, registration_verdict, ListedItem, NotProven,
    Preflight, Registered, Uncertain, DEFAULT_ITEM_PATH, MAX_ITEM_ENTRY_BYTES,
};

/// A statically valid unique name, for pure verdict inputs.
fn owner(name: &str) -> OwnedUniqueName {
    UniqueName::try_from(name)
        .unwrap_or_else(|_| panic!("test unique name {name:?} must be valid"))
        .into()
}

/// A statically valid object path, for pure parser expectations.
fn path(path: &str) -> OwnedObjectPath {
    zbus::zvariant::ObjectPath::try_from(path)
        .unwrap_or_else(|_| panic!("test object path {path:?} must be valid"))
        .into()
}

/// A listed item with its parsed service and path.
fn item(service: &str, item_path: &str) -> ListedItem {
    ListedItem {
        service: zbus::names::BusName::try_from(service)
            .unwrap_or_else(|_| panic!("test bus name {service:?} must be valid"))
            .into(),
        path: path(item_path),
    }
}

/// The one match the verdict tests prove, on a connection this "process"
/// owns: an arbitrary but fixed unique name and the default item path.
fn one_match() -> Vec<(OwnedUniqueName, OwnedObjectPath)> {
    vec![(owner(":1.24"), path(DEFAULT_ITEM_PATH))]
}

/// `registration_verdict` with no revalidation losses: the common shape
/// every other verdict test builds on.
fn proved_when(
    owner_before: Option<&UniqueName<'_>>,
    host: Option<bool>,
    owner_after: Result<Option<&UniqueName<'_>>, Uncertain>,
    matches: Vec<(OwnedUniqueName, OwnedObjectPath)>,
    any_id_match: bool,
) -> Registered {
    registration_verdict(
        owner_before,
        host,
        owner_after,
        matches,
        any_id_match,
        false,
    )
}

#[test]
fn ksni_style_entries_parse_with_their_paths() {
    let items = parse_registered_items(&[":1.42/StatusNotifierItem".to_owned()])
        .unwrap_or_else(|why| panic!("ksni's own entry shape must parse: {why:?}"));
    assert_eq!(items, vec![item(":1.42", "/StatusNotifierItem")]);

    // The path may be anything the item serves; a deeper KDE-style path is
    // as valid as ksni's flat one.
    let items = parse_registered_items(&[":1.7/org/kde/statusnotifier/item".to_owned()])
        .unwrap_or_else(|why| panic!("a deep path must parse: {why:?}"));
    assert_eq!(items, vec![item(":1.7", "/org/kde/statusnotifier/item")]);
}

#[test]
fn a_name_only_entry_takes_the_default_item_path() {
    let items = parse_registered_items(&[":1.9".to_owned()])
        .unwrap_or_else(|why| panic!("a bare unique name must parse: {why:?}"));
    assert_eq!(items, vec![item(":1.9", DEFAULT_ITEM_PATH)]);
}

#[test]
fn well_known_services_parse_too() {
    let items = parse_registered_items(&["org.example.Agent/org/example/agent/item".to_owned()])
        .unwrap_or_else(|why| panic!("a well-known service with a path must parse: {why:?}"));
    assert_eq!(
        items,
        vec![item("org.example.Agent", "/org/example/agent/item")]
    );
}

#[test]
fn one_malformed_entry_rejects_the_whole_list() {
    // Conservative: no partially trusted list. Each of these is a shape the
    // watcher must never produce: empty, not a bus name, no name, a bus
    // name with no path part, and a name whose "path" is no object path.
    for raw in [
        "",
        "1.42",
        "/StatusNotifierItem",
        ":1.42/",
        ":1.42/not a path",
        "a b c",
    ] {
        let parsed = parse_registered_items(&[raw.to_owned()]);
        assert_eq!(parsed, Err(Uncertain::MalformedItems), "entry {raw:?}");
    }
    // One good entry never rescues one malformed entry.
    let mixed = [":1.42/StatusNotifierItem".to_owned(), "1.42".to_owned()];
    assert_eq!(
        parse_registered_items(&mixed),
        Err(Uncertain::MalformedItems)
    );
}

#[test]
fn oversized_entries_and_unbounded_lists_reject() {
    let long = format!(":1.42/{}", "a".repeat(MAX_ITEM_ENTRY_BYTES));
    assert_eq!(
        parse_registered_items(&[long]),
        Err(Uncertain::MalformedItems),
        "an entry beyond the byte bound is malformed, not scanned"
    );

    // The count bound exists so the probe never makes unbounded serial
    // reads; one entry past it rejects the list whole.
    let too_many: Vec<String> = (0..65).map(|n| format!(":1.{n}")).collect();
    assert_eq!(
        parse_registered_items(&too_many),
        Err(Uncertain::MalformedItems)
    );
}

#[test]
fn preflight_verdicts_name_the_honest_states() {
    let before = owner(":1.10");
    let after = owner(":1.10");

    // Watcher and host present: the only proceed-to-spawn answer.
    assert_eq!(
        preflight_verdict(Some(&before), Some(true), Ok(Some(&after))),
        Preflight::HostReady {
            watcher: before.clone()
        }
    );
    // Watcher present, host absent: honest, and not an availability claim.
    assert_eq!(
        preflight_verdict(Some(&before), Some(false), Ok(Some(&after))),
        Preflight::NoHost {
            watcher: before.clone()
        }
    );
    // The watcher's name honestly has no owner, before or after.
    assert_eq!(
        preflight_verdict(None, Some(true), Ok(Some(&after))),
        Preflight::NoWatcher
    );
    assert_eq!(
        preflight_verdict(Some(&before), Some(true), Ok(None)),
        Preflight::NoWatcher
    );
    // A read that cannot say is never an absence claim.
    assert_eq!(
        preflight_verdict(Some(&before), Some(true), Err(Uncertain::Timeout)),
        Preflight::Unknown {
            reason: Uncertain::Timeout
        }
    );
    assert_eq!(
        preflight_verdict(Some(&before), None, Ok(Some(&after))),
        Preflight::Unknown {
            reason: Uncertain::BusError
        }
    );
}

#[test]
fn a_changed_owner_is_unknown_never_available() {
    let before = owner(":1.10");
    let successor = owner(":1.11");
    assert_eq!(
        preflight_verdict(Some(&before), Some(true), Ok(Some(&successor))),
        Preflight::Unknown {
            reason: Uncertain::OwnerChanged
        }
    );
    assert_eq!(
        proved_when(
            Some(&before),
            Some(true),
            Ok(Some(&successor)),
            one_match(),
            true
        ),
        Registered::Unknown {
            reason: Uncertain::OwnerChanged
        }
    );
}

#[test]
fn one_own_item_with_a_stable_owner_is_proved() {
    let watcher = owner(":1.10");
    let connection = owner(":1.24");
    assert_eq!(
        proved_when(
            Some(&watcher),
            Some(true),
            Ok(Some(&watcher)),
            vec![(connection.clone(), path(DEFAULT_ITEM_PATH))],
            true,
        ),
        Registered::Proved {
            watcher: watcher.clone(),
            connection: connection.clone(),
            path: path(DEFAULT_ITEM_PATH),
        }
    );
}

#[test]
fn ambiguous_own_item_matches_are_unknown_never_proved() {
    let watcher = owner(":1.10");
    let first = owner(":1.24");
    let second = owner(":1.25");
    assert_eq!(
        proved_when(
            Some(&watcher),
            Some(true),
            Ok(Some(&watcher)),
            vec![
                (first, path(DEFAULT_ITEM_PATH)),
                (second, path(DEFAULT_ITEM_PATH)),
            ],
            true,
        ),
        Registered::Unknown {
            reason: Uncertain::AmbiguousMatches
        }
    );
}

#[test]
fn absent_items_and_foreign_processes_are_honest_unavailable() {
    let watcher = owner(":1.10");
    // The watcher lists nothing with the expected id.
    assert_eq!(
        proved_when(
            Some(&watcher),
            Some(true),
            Ok(Some(&watcher)),
            vec![],
            false
        ),
        Registered::ItemMissing {
            watcher: watcher.clone(),
            why: NotProven::IdAbsent,
        }
    );
    // Something with the expected id is listed, but no pid says it is ours.
    assert_eq!(
        proved_when(Some(&watcher), Some(true), Ok(Some(&watcher)), vec![], true),
        Registered::ItemMissing {
            watcher: watcher.clone(),
            why: NotProven::ForeignProcess,
        }
    );
    // A match existed, but its connection stopped owning its name before
    // the proof was revalidated: nothing live proves us, honestly.
    assert_eq!(
        registration_verdict(
            Some(&watcher),
            Some(true),
            Ok(Some(&watcher)),
            vec![],
            true,
            true
        ),
        Registered::ItemMissing {
            watcher,
            why: NotProven::Vanished,
        }
    );
}

#[test]
fn registration_keeps_absence_and_uncertainty_honest() {
    let watcher = owner(":1.10");
    // Even a proved match cannot outlive the host's absence or the
    // watcher's honest absence.
    assert_eq!(
        proved_when(
            Some(&watcher),
            Some(false),
            Ok(Some(&watcher)),
            one_match(),
            true,
        ),
        Registered::NoHost {
            watcher: watcher.clone()
        }
    );
    assert_eq!(
        proved_when(Some(&watcher), Some(true), Ok(None), one_match(), true),
        Registered::NoWatcher
    );
    assert_eq!(
        proved_when(None, Some(true), Ok(Some(&watcher)), one_match(), true),
        Registered::NoWatcher
    );
    assert_eq!(
        proved_when(Some(&watcher), None, Ok(Some(&watcher)), one_match(), true,),
        Registered::Unknown {
            reason: Uncertain::BusError
        }
    );
}

#[test]
fn host_presence_alone_is_never_a_registration_proof() {
    // The whole slice's point, stated as a verdict: feed a preflight-shaped
    // host-present observation into the registration verdict with no
    // own-item match — the only possible answer is ItemMissing, and no
    // conversion from `Preflight` to `Registered` exists to fake the rest.
    let watcher = owner(":1.10");
    let host_ready = Preflight::HostReady {
        watcher: watcher.clone(),
    };
    assert!(matches!(host_ready, Preflight::HostReady { .. }));
    assert_eq!(
        proved_when(
            Some(&watcher),
            Some(true),
            Ok(Some(&watcher)),
            vec![],
            false
        ),
        Registered::ItemMissing {
            watcher,
            why: NotProven::IdAbsent,
        }
    );
}

#[test]
fn every_uncertain_reason_is_fixed_words() {
    for reason in [
        Uncertain::OwnerChanged,
        Uncertain::AliasChanged,
        Uncertain::AmbiguousMatches,
        Uncertain::MalformedItems,
        Uncertain::Timeout,
        Uncertain::BusError,
    ] {
        let words = reason.reason();
        assert!(!words.is_empty(), "{reason:?}: a reason must have words");
        // No raw bus text: a fixed sentence, not an error's own words.
        assert!(
            !words.contains(':') && !words.contains("org.freedesktop"),
            "{reason:?}: {words:?} must stay fixed words"
        );
    }
}

/// The two verdict enums share no variant and no `From` conversion: a
/// preflight's only proceed-to-spawn answer formats as a `HostReady`
/// preflight, while the registration type's best possible state is a
/// `Proved` with a retained connection and path. The compiler enforces the
/// rest; this test names both so the distinctness never silently rots.
#[test]
fn preflight_and_registered_stay_distinct_types() {
    let ready = Preflight::HostReady {
        watcher: owner(":1.10"),
    };
    let proved = Registered::Proved {
        watcher: owner(":1.10"),
        connection: owner(":1.24"),
        path: path(DEFAULT_ITEM_PATH),
    };
    assert!(format!("{ready:?}").starts_with("HostReady"));
    assert!(format!("{proved:?}").starts_with("Proved"));
}
