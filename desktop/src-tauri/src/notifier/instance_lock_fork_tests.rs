// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-823's deterministic fork-inheritance fixture, at the actual
//! [`WriterLock`] and the actual kernel lock: an unexec'd `fork` child
//! keeps a duplicate reference to the owner's OPEN FILE DESCRIPTION, and a
//! close-only release leaves that description — and with it the advisory
//! lock — held past both known owners. The child speaks an explicit byte
//! handshake (READY → RELEASE → DONE) over a `UnixStream::pair` whose 10s
//! timeouts are FAILURE bounds; the final DONE proves the child stayed
//! alive through every assertion. Honesty: this pins the mechanism, not
//! the historical child — that fork was never observed; a green run never
//! closes that attribution.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Duration;

use cli_core::owner_only;

use super::{LockError, WriterLock};

// The fork protocol's syscalls, declared HERE instead of from the `libc`
// crate: this fixture mounts — and RUNS — inside every harness crate that
// mounts the leaf, and the ipc harness has no `libc` edge (none may be
// added); std already links the C runtime on unix. All stay async-signal-safe.
extern "C" {
    fn fork() -> i32;
    fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn _exit(code: i32) -> !;
}

/// `EINTR` (the reaper's one retry) and `SIGKILL` (the reaper's bound).
const EINTR: i32 = 4;
const SIGKILL: i32 = 9;

/// The protocol bytes: the child's READY (test two's READY doubles as the
/// identity byte, expected 1), the parent's RELEASE, the child's DONE.
const READY: u8 = 1;
const RELEASE: u8 = 2;
const DONE: u8 = 3;
/// Socket timeouts bound protocol failures, never a success criterion.
const BOUND: Duration = Duration::from_secs(10);

/// An owned fixture root, made through the existing owner-only helper.
fn owned_root() -> owner_only::TempDir {
    owner_only::temp_dir("apprafter-wi823-").expect("an owned fixture root")
}

/// The lock file's exact path for the root (the documented layout).
fn lock_path(root: &Path) -> PathBuf {
    root.join("notifier").join("lock")
}

/// The lock file's mode: owner-only from before its first byte.
fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("the lock file stands")
        .permissions()
        .mode()
        & 0o777
}

/// The endpoints: a `UnixStream::pair` with read/write timeouts on BOTH
/// sockets (socket properties, inherited through the fork), the child's
/// side as its raw fd before the fork, both raw numbers precomputed.
fn paired_endpoints() -> (UnixStream, i32, i32) {
    let (parent_end, child_end) = UnixStream::pair().expect("the protocol socketpair");
    for end in [&parent_end, &child_end] {
        end.set_read_timeout(Some(BOUND)).expect("the read bound");
        end.set_write_timeout(Some(BOUND)).expect("the write bound");
    }
    let child_fd = child_end.into_raw_fd();
    let parent_fd = parent_end.as_raw_fd();
    (parent_end, child_fd, parent_fd)
}

/// The forked child's RAII reaper: SIGKILLs its own child FIRST (ESRCH
/// means it had already exited), then waits, retried only on `EINTR` — a
/// timeout or a failed assertion can never block on a stuck child. The
/// status is not asserted here: the byte assertions are the failure
/// detectors, and cleanup must never panic inside another panic's unwind.
struct ForkChild {
    pid: i32,
}

impl Drop for ForkChild {
    fn drop(&mut self) {
        unsafe {
            kill(self.pid, SIGKILL);
            let mut status = 0;
            loop {
                if waitpid(self.pid, &mut status, 0) == self.pid {
                    break;
                }
                if std::io::Error::last_os_error().raw_os_error() != Some(EINTR) {
                    break;
                }
            }
        }
    }
}

/// One bounded byte from the child, its VALUE asserted — not just a count.
fn expect_byte(stream: &mut UnixStream, want: u8, what: &str) {
    let mut byte = [0u8; 1];
    stream.read_exact(&mut byte).expect(what);
    assert_eq!(byte[0], want, "{what}: wrong byte");
}

/// The parent's explicit RELEASE.
fn release(stream: &mut UnixStream) {
    stream.write_all(&[RELEASE]).expect("the RELEASE byte");
}

/// The child's one raw byte send: true only on a full 1-byte write.
unsafe fn send(fd: i32, byte: u8) -> bool {
    write(fd, [byte].as_ptr() as *const c_void, 1) == 1
}

/// The child's one raw byte receive: true only on a full 1-byte read of
/// the expected value — an interrupted, timed-out or wrong step is never
/// silently accepted.
unsafe fn recv_is(fd: i32, want: u8) -> bool {
    let mut byte = [0u8; 1];
    read(fd, byte.as_mut_ptr() as *mut c_void, 1) == 1 && byte[0] == want
}

/// The mechanism regression: the child answers READY and holds the
/// inherited description until the explicit RELEASE — provably alive (final
/// DONE) across every assertion. While the owner lives, a competing open is
/// Busy; the owner drops; the release must be complete anyway. The old
/// close-only release answered Busy here deterministically.
#[test]
fn lock_release_is_complete_even_while_an_inherited_fork_descriptor_holds() {
    let dir = owned_root();
    let owner = WriterLock::acquire(dir.path()).expect("the first writer takes the lock");
    let second = WriterLock::acquire(dir.path()).expect_err("the alive owner keeps it busy");
    assert_eq!(second, LockError::Busy, "the typed busy, not a refusal");
    let _ = second;

    let (mut parent_end, child_fd, parent_fd) = paired_endpoints();
    let pid = unsafe { fork() };
    if pid == 0 {
        unsafe {
            // The child: raw protocol only, its one unused endpoint closed;
            // any short, wrong or interrupted step exits nonzero. It holds
            // the inherited locked description from READY through RELEASE.
            close(parent_fd);
            if !(send(child_fd, READY) && recv_is(child_fd, RELEASE) && send(child_fd, DONE)) {
                _exit(3);
            }
            _exit(0);
        }
    }
    if pid == -1 {
        unsafe { close(child_fd) };
        panic!("fork: {}", std::io::Error::last_os_error());
    }
    // The parent drops its endpoint copy.
    let _ = unsafe { close(child_fd) };
    let child = ForkChild { pid };

    expect_byte(&mut parent_end, READY, "the child's READY byte");
    // THE REGRESSION: the real owner drops while the inherited descriptor
    // is held; under the old close-only release the fresh open was Busy.
    drop(owner);
    let reacquired = WriterLock::acquire(dir.path())
        .expect("the dropped owner's release is complete even with the inherited descriptor held");
    drop(reacquired);
    release(&mut parent_end);
    expect_byte(&mut parent_end, DONE, "the child's DONE byte");
    drop(child);
    assert!(
        lock_path(dir.path()).is_file(),
        "the lock file is never unlinked by any of this"
    );
    assert_eq!(mode_of(&lock_path(dir.path())), 0o600);
}

/// The correction's own guard: a fork child's DROP of a STACK guard copy
/// must not send the explicit unlock — that would release the LIVE
/// PARENT's lock through the shared description. The child destroys its
/// copy with `ptr::drop_in_place`, then sends READY as its IDENTITY byte
/// (value 1: its process really differs; a stale identity source would
/// have failed OPEN through the copy's drop and this byte would be 0).
#[test]
fn fork_child_copy_drop_cannot_unlock_a_live_parents_lock() {
    let dir = owned_root();
    let parent_pid = std::process::id();
    let owner = WriterLock::acquire(dir.path()).expect("the writer takes the lock");

    let (mut parent_end, child_fd, parent_fd) = paired_endpoints();
    let owner_fd = owner._file.as_raw_fd();
    let pid = unsafe { fork() };
    if pid == 0 {
        unsafe {
            // The child: its unused endpoint closed, then the STACK guard
            // copy over the inherited locked description, destroyed through
            // the guard's own drop (close-only for a different process);
            // READY doubles as the identity byte.
            close(parent_fd);
            let mut copy = WriterLock {
                _file: File::from_raw_fd(owner_fd),
                acquired_by_pid: parent_pid,
            };
            ptr::drop_in_place(&mut copy);
            let identity = (std::process::id() != parent_pid) as u8;
            if !(send(child_fd, identity) && recv_is(child_fd, RELEASE) && send(child_fd, DONE)) {
                _exit(3);
            }
            _exit(0);
        }
    }
    if pid == -1 {
        unsafe { close(child_fd) };
        panic!("fork: {}", std::io::Error::last_os_error());
    }
    let _ = unsafe { close(child_fd) }; // the parent drops its endpoint copy
    let child = ForkChild { pid };

    // The copy's drop happened before READY; the VALUE is the proof.
    expect_byte(&mut parent_end, 1, "the child's identity byte");
    // The child copy's drop released NOTHING: the parent's lock stands.
    let second = WriterLock::acquire(dir.path())
        .expect_err("a fork child's copy must not unlock a live parent's lock");
    assert_eq!(second, LockError::Busy, "still the typed busy");
    let _ = second;
    // The parent's own drop releases; DONE proves the child stayed alive.
    drop(owner);
    let third =
        WriterLock::acquire(dir.path()).expect("the parent's own release admits a new writer");
    drop(third);
    release(&mut parent_end);
    expect_byte(&mut parent_end, DONE, "the child's DONE byte");
    drop(child);
    assert!(
        lock_path(dir.path()).is_file(),
        "the lock file is never unlinked by any of this"
    );
    assert_eq!(mode_of(&lock_path(dir.path())), 0o600);
}
