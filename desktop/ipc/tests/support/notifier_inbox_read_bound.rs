// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The private read-bound byte mechanism's own tests (WI-791 round 1),
//! included by `inbox_io.rs` as a `cfg(test)` child via `#[path]`, so the
//! private helper stays private and these tests name it through `super::`
//! — no public test getter, no IO trait framework, no new runtime
//! configuration. The injected limit here is the byte mechanism's own
//! test context: the production caller passes the constant 64 MiB
//! ceiling, and the real file path is proven by the Linux owned-file
//! oversize controls in `notifier_inbox_store.rs` — this child proves
//! only the bound arithmetic on plain readers.

use std::io::{self, Read};

use super::read_bounded;
use super::InboxError;

/// A reader that would serve `u64::MAX` bytes: consumption must stop at
/// the bound instead of allocating forever.
struct Endless {
    served: u64,
}

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        for byte in buf.iter_mut() {
            *byte = 0xAB;
        }
        let n = buf.len();
        self.served += n as u64;
        Ok(n)
    }
}

/// A reader that answers exactly its declared prefix, then ends.
struct Exact {
    bytes: Vec<u8>,
    served: u64,
}

impl Read for Exact {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.bytes.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(self.bytes.len());
        buf[..n].copy_from_slice(&self.bytes[..n]);
        self.bytes.drain(..n);
        self.served += n as u64;
        Ok(n)
    }
}

/// A reader whose read fails with a portable typed error: the kind rides and
/// no raw message is echoed.
struct Failing;

impl Read for Failing {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "synthetic-reader-error-payload",
        ))
    }
}

/// An endless reader consumes at most `limit + 1` bytes and refuses
/// `TooLarge` — the bound holds before any unbounded allocation.
#[test]
fn read_bound_stops_at_limit_plus_one_and_refuses_too_large() {
    let mut endless = Endless { served: 0 };
    let err = read_bounded(&mut endless, 8).expect_err("an over-limit stream refuses");
    assert_eq!(err, InboxError::TooLarge, "the coded ceiling");
    assert!(
        endless.served <= 9,
        "at most limit+1 bytes were consumed: {}",
        endless.served
    );
}

/// A stream ending exactly at the limit reads back whole; a stream one
/// byte over refuses — the exact boundary is the limit itself.
#[test]
fn read_bound_accepts_eof_at_the_exact_limit_and_refuses_one_more() {
    let mut exact = Exact {
        bytes: vec![7u8; 8],
        served: 0,
    };
    let bytes = read_bounded(&mut exact, 8).expect("EOF exactly at the limit reads back");
    assert_eq!(bytes.len(), 8, "the whole bounded payload");
    assert_eq!(exact.served, 8, "exactly the limit was served");
    let mut over = Exact {
        bytes: vec![7u8; 9],
        served: 0,
    };
    let err = read_bounded(&mut over, 8).expect_err("one byte over the limit refuses");
    assert_eq!(err, InboxError::TooLarge, "the coded ceiling");
}

/// A failing reader keeps its original typed error kind — the bound's
/// coded units never swallow or echo the underlying message.
#[test]
fn read_bound_preserves_the_typed_reader_error_without_an_echo() {
    let err = read_bounded(Failing, 8).expect_err("the reader's error rides");
    assert!(
        matches!(err, InboxError::Io(io::ErrorKind::PermissionDenied)),
        "the typed kind rides unchanged: {err:?}"
    );
    let spelled = format!("{err:?}");
    assert!(
        spelled.contains("PermissionDenied") && !spelled.contains("synthetic-reader-error-payload"),
        "the typed kind rides with no raw OS message echo: {spelled}"
    );
}
