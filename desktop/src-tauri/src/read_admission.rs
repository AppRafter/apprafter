// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Admission under the registry's lock (WI-806). Whole-registry closes advance
//! the shared run epoch; class closes advance only that class's acceptance stamp.
//! Quit is terminal. Registry owns invalidation and reopen ordering.

use crate::read_interest::InterestClass;

/// The two classes' admission state and the registry's shared run generation.
pub(crate) struct Admission {
    fg_open: bool,
    nt_open: bool,
    /// Class stamps used at interest acceptance.
    fg_epoch: u64,
    nt_epoch: u64,
    /// Shared coalescing-key epoch; never changed by a files lock.
    epoch: u64,
    /// Set for good by a quit: no reopen passes it.
    terminal: bool,
}

impl Admission {
    /// Both classes admitted, everything at zero.
    pub(crate) fn fresh() -> Self {
        Admission {
            fg_open: true,
            nt_open: true,
            fg_epoch: 0,
            nt_epoch: 0,
            epoch: 0,
            terminal: false,
        }
    }

    /// Whether `class`'s admission is open.
    pub(crate) fn open(&self, class: InterestClass) -> bool {
        match class {
            InterestClass::Foreground => self.fg_open,
            InterestClass::Notifier => self.nt_open,
        }
    }

    /// The admission stamp `class` joins and is accepted under.
    pub(crate) fn stamp(&self, class: InterestClass) -> u64 {
        match class {
            InterestClass::Foreground => self.fg_epoch,
            InterestClass::Notifier => self.nt_epoch,
        }
    }

    /// The shared run generation a coalescing key names.
    pub(crate) fn run_epoch(&self) -> u64 {
        self.epoch
    }

    /// Close one class and fence its old interests. Return whether it was open.
    pub(crate) fn close(&mut self, class: InterestClass) -> bool {
        if !self.open(class) {
            return false;
        }
        match class {
            InterestClass::Foreground => {
                self.fg_open = false;
                self.fg_epoch += 1;
            }
            InterestClass::Notifier => {
                self.nt_open = false;
                self.nt_epoch += 1;
            }
        }
        true
    }

    /// Close both classes; return whether either was open. Registry separately
    /// clears pending reopens even when this reports no change.
    pub(crate) fn close_both(&mut self, terminal: bool) -> bool {
        self.terminal |= terminal;
        let foreground = self.close(InterestClass::Foreground);
        let notifier = self.close(InterestClass::Notifier);
        let closed = foreground || notifier;
        if closed {
            self.epoch += 1;
        }
        closed
    }

    /// Reopen a class unless quit was terminal. Return whether it was closed.
    pub(crate) fn reopen(&mut self, class: InterestClass) -> bool {
        if self.terminal || self.open(class) {
            return false;
        }
        match class {
            InterestClass::Foreground => self.fg_open = true,
            InterestClass::Notifier => self.nt_open = true,
        }
        true
    }

    /// Whether a quit has closed the registry for good.
    pub(crate) fn terminal(&self) -> bool {
        self.terminal
    }
}
