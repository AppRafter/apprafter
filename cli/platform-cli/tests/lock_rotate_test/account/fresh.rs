// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Both key changes must ask again even when a terminal already has an unlock window.
//! Each test owns its terminal and a store with all three opening methods.

use super::{
    add_lock_password_slot, checks, enrolled, is_locked, one_at_a_time, opens_with, scripted,
    type_key, ACCOUNT, CONFIRM, MACHINE_A_HEX, NEW_PASSWORD, NEW_PROMPT, PASSWORD, REPEAT,
};
use crate::common::terminal::{converse_in_session, line, shown_recovery_key, Step};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Opener {
    Account,
    Password,
    Key,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Rekey,
    Recovery,
}

fn walk(change: Change, opener: Opener) {
    let _one = one_at_a_time();
    let (sp, backend) = scripted(MACHINE_A_HEX);
    let old_key = enrolled(&sp);
    add_lock_password_slot(&sp, &old_key);
    let (input, slot_label) = match opener {
        Opener::Account => (ACCOUNT, "account password of walker on box-a"),
        Opener::Password => (PASSWORD, "lock password"),
        Opener::Key => (old_key.as_str(), "recovery key"),
    };
    let verb = if change == Change::Rekey {
        "rekey"
    } else {
        "recovery"
    };
    // Status must inherit the controlling terminal's stdin. Send just its report to the
    // terminal so the conversation can observe it; keep the change's result on stdout.
    let script = format!(
        "set -e\n\"$1\" unlock\n\"$1\" lock status >&2\n\"$1\" lock {verb}\n\"$1\" lock status >&2"
    );
    let mut steps = vec![
        Step::Expect("Account password, lock password or recovery key: "),
        line(input),
        Step::Expect("This terminal:  unlocked,"),
        Step::Expect(", to start: "),
        line(input),
    ];
    if change == Change::Rekey {
        steps.extend([
            Step::Expect(NEW_PROMPT),
            line(NEW_PASSWORD),
            Step::Expect(REPEAT),
            line(NEW_PASSWORD),
        ]);
    }
    // The fresh opener already proved its own slot. Only the other kept slots ask again.
    if opener != Opener::Account {
        steps.extend([
            Step::Expect("Type it to keep it"),
            Step::Expect("account password of walker on box-a (slot "),
            Step::Expect(": "),
            line(ACCOUNT),
        ]);
    }
    if change == Change::Recovery && opener != Opener::Password {
        steps.extend([
            Step::Expect("Type it to keep it"),
            Step::Expect("lock password (slot "),
            Step::Expect(": "),
            line(PASSWORD),
        ]);
    }
    if change == Change::Recovery {
        steps.extend([Step::Expect(CONFIRM), Step::TypeFrom(type_key)]);
    } else if opener != Opener::Key {
        steps.extend([
            Step::Expect("or press Enter to have a new one made: "),
            line(&old_key),
        ]);
    }
    steps.extend([
        Step::Expect("Rotating..."),
        Step::Expect("This terminal:  no unlock window"),
    ]);
    let end = converse_in_session(&sp, &script, &steps);
    assert!(
        end.status.success() && end.restored,
        "session exited {} or left the terminal raw",
        end.status
    );
    let heading = if change == Change::Rekey {
        "Rekeyed:"
    } else {
        "Recovered:"
    };
    assert!(end.stdout.lines().any(|l| l.starts_with(heading)));
    assert!(
        end.stdout
            .contains(&format!("opened with {slot_label} (slot ")),
        "fresh opener did not open its slot"
    );
    let old_groups = old_key.split_once(' ').expect("fixture key groups").1;
    for secret in [PASSWORD, NEW_PASSWORD, ACCOUNT, old_groups] {
        assert!(
            !end.terminal.contains(secret) && !end.stdout.contains(secret),
            "a typed secret was echoed"
        );
    }
    if change == Change::Recovery {
        let new_key = shown_recovery_key(&end.terminal);
        let groups = new_key.split_once(' ').expect("new key groups").1;
        assert_eq!(
            end.terminal.matches(groups).count(),
            1,
            "the newly shown key was echoed"
        );
        assert!(!end.stdout.contains(groups));
        assert!(opens_with(&sp, &new_key) && !opens_with(&sp, &old_key));
    } else {
        assert!(opens_with(&sp, NEW_PASSWORD) && !opens_with(&sp, PASSWORD));
        assert!(opens_with(&sp, &old_key));
    }
    assert!(is_locked(&sp));
    assert_eq!(
        checks(&backend),
        1,
        "only the original enrollment needs the system check"
    );
}

#[test]
fn rekey_requires_fresh_account_password() {
    walk(Change::Rekey, Opener::Account);
}
#[test]
fn rekey_requires_fresh_lock_password() {
    walk(Change::Rekey, Opener::Password);
}
#[test]
fn rekey_requires_fresh_recovery_key() {
    walk(Change::Rekey, Opener::Key);
}
#[test]
fn recovery_requires_fresh_account_password() {
    walk(Change::Recovery, Opener::Account);
}
#[test]
fn recovery_requires_fresh_lock_password() {
    walk(Change::Recovery, Opener::Password);
}
#[test]
fn recovery_requires_fresh_recovery_key() {
    walk(Change::Recovery, Opener::Key);
}
