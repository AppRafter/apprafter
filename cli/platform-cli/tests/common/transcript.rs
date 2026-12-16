// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A conversation at a pseudo-terminal as a golden (D.4b-e1a, G-LOCKON-D4A): its exit, what
//! the terminal showed and what reached stdout, normalised so two runs — a plain build's and
//! a test build's included — compare byte for byte. The body only, no command line, so one
//! golden can pin two invocations that must say the same (`lock on` and `lock on
//! --lock-password` before the default moved). Normalised: carriage returns (the terminal's
//! `\r\n`), a test build's one line (`vault_access::insecure_kdf_note`), the recovery key's
//! groups and its slot's id (random per run), the sandbox root, and a corrupt state file's
//! set-aside stamp (`state.json.corrupt-<epoch>`; the epoch is the run's clock). Nothing else:
//! every other byte is the CLI's.
//! Recorded and checked as every golden is (`common::golden::check`; record with
//! `APPRAFTER_GOLDEN_UPDATE=1`). Unix, as the pseudo-terminal is.

use super::golden::{check, section};
use super::spawn::Spawn;
use super::terminal::Ended;

/// The line a test build prints first; a plain build does not.
pub const TEST_BUILD_LINE: &str =
    "INSECURE-FAST-KDF: this test build derives keys with weak parameters\n";

/// The line a recovery key is shown under (`commands::lock::recovery_text`).
const KEY_PREFIX: &str = "APPRAFTER-RECOVERY-KEY-1";

/// `text` with what varies per run masked (module docs).
pub fn normalize(sp: &Spawn, text: &str) -> String {
    let text = text.replace('\r', "").replace(TEST_BUILD_LINE, "");
    let mut groups = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line == KEY_PREFIX {
            if let Some(next) = lines.find(|l| !l.is_empty()) {
                groups.push(next.to_string());
            }
        }
    }
    let mut out = text.clone();
    for g in groups {
        out = out.replace(&g, "<RECOVERY-KEY>");
    }
    sp.mask_root(&mask_slot_ids(&mask_set_aside_epochs(&out)))
}

/// "slot " and eight lowercase hex characters — a recovery key's slot id (D.4b B80), random
/// per run — as "slot <SLOT>"; a longer run of hex is left as it is.
fn mask_slot_ids(text: &str) -> String {
    const AT: &str = "slot ";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(AT) {
        out.push_str(&rest[..at + AT.len()]);
        let after = &rest[at + AT.len()..];
        let bytes = after.as_bytes();
        let id = bytes.len() >= 8
            && bytes[..8]
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            && !bytes.get(8).is_some_and(u8::is_ascii_hexdigit);
        if id {
            out.push_str("<SLOT>");
            rest = &after[8..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The slot id a `lock on` showed with its recovery key (D.4b B80).
pub fn shown_slot_id(terminal: &str) -> String {
    const AT: &str = "· slot ";
    let at = terminal.find(AT).expect("a slot id was shown") + AT.len();
    terminal[at..at + 8].to_string()
}

/// A corrupt `state.json`'s set-aside name, `state.json.corrupt-<epoch>` (B79;
/// `cli_state::set_aside` names it with the run's clock): the digits straight after
/// `corrupt-` become `<EPOCH>`, and nothing else is touched — the stamp is well-delimited
/// (`corrupt-` on one side, the name's end or a `-n` suffix on the other).
fn mask_set_aside_epochs(text: &str) -> String {
    const AT: &str = "/state.json.corrupt-";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(AT) {
        let after = &rest[at + AT.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        out.push_str(&rest[..at + AT.len()]);
        let tail = &after[digits..];
        let boundary = |s: &str| {
            s.is_empty()
                || s.starts_with(char::is_whitespace)
                || s.starts_with(['`', '\'', '"', ')'])
        };
        let collision = tail.strip_prefix('-').is_some_and(|s| {
            let n = s.bytes().take_while(u8::is_ascii_digit).count();
            n != 0 && boundary(&s[n..])
        });
        if digits > 0 && (boundary(tail) || collision) {
            out.push_str("<EPOCH>");
            rest = &after[digits..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The golden body of a conversation (module docs).
pub fn transcript(sp: &Spawn, end: &Ended) -> String {
    let mut doc = match end.status.code() {
        Some(code) => format!("[exit {code}]\n"),
        None => "[exit signal]\n".to_string(),
    };
    section(&mut doc, "terminal", &normalize(sp, &end.terminal));
    section(&mut doc, "stdout", &normalize(sp, &end.stdout));
    doc
}

/// `end`'s transcript against `tests/golden/<case>.golden`; the sandbox root must not survive.
pub fn check_transcript(case: &str, sp: &Spawn, end: &Ended) {
    let doc = transcript(sp, end);
    let name = sp.root().file_name().expect("the root's name");
    let name = name.to_string_lossy();
    assert!(
        !doc.contains(name.as_ref()),
        "golden `{case}`: the sandbox root survived normalisation:\n{doc}"
    );
    check(case, &doc);
}
