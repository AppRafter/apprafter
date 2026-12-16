// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The target-toggle snapshot and its pure resolution policy (B95): the
//! per-store rows keyed by EXACT target name — no trim, no case-fold, no
//! path use — each carrying the explicit flag and the optional last-known
//! Core `ProvisionedServer.server_id` as a rename hint (LOCAL provisioned
//! metadata, never a provider lookup). The read answers total: `Missing`
//! under a validated confidential root defaults every target ON, while
//! ANY existing unreadable shape answers `Unreadable` with the coded
//! cause and every target OFF — a later-invalid row never keeps a valid
//! prefix ON. Resolution never flips an explicit preference because the
//! provisioned id changed: the exact name wins, and only an unmatched
//! current name falls back conservatively to a saved OFF hint. Nothing
//! here touches a file, a clock or a provider.

use std::collections::BTreeMap;

use super::InboxError;

/// One saved row: the explicit flag and the optional last-known server id
/// (`None` is no known id, never an erased hint).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ToggleRow {
    pub(super) enabled: bool,
    pub(super) server_id: Option<u64>,
}

/// What a rename did, as typed units — never an error for the choices a
/// caller must distinguish: moved and written, a no-op, or a refused
/// overwrite of a destination that already carries a choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameOutcome {
    /// The row moved: flag and known hint preserved, old name removed.
    Renamed,
    /// Nothing to do (self-rename or absent source); no bytes written.
    Unchanged,
    /// The destination already carries an explicit preference: the
    /// rename never overwrites an unknown choice.
    RenameConflict,
}

/// The toggle file's availability under a validated trusted root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleAvailability {
    /// No notifier child or no file under a valid confidential root: the
    /// documented default-on state (a user deletion is not distinguishable
    /// from a fresh install, and both reset to ON).
    Missing,
    /// The file decoded wholly.
    Loaded,
    /// The file or an existing parent refused: every target is OFF. The
    /// cause is the coded unit, never a message or a payload echo.
    Unreadable(InboxError),
}

/// The whole read answer: the availability plus the rows when loaded. The
/// future Rust caller maps [`TargetTogglesSnapshot::settings_unreadable`]
/// onto the frozen `NotifierState::SettingsUnreadable` and the existing
/// UI copy — this type neither renders text nor touches the UI or tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetTogglesSnapshot {
    availability: ToggleAvailability,
    prefs: Option<Prefs>,
}

impl TargetTogglesSnapshot {
    pub(super) fn missing() -> Self {
        Self {
            availability: ToggleAvailability::Missing,
            prefs: None,
        }
    }

    pub(super) fn loaded(prefs: Prefs) -> Self {
        Self {
            availability: ToggleAvailability::Loaded,
            prefs: Some(prefs),
        }
    }

    pub(super) fn unreadable(cause: InboxError) -> Self {
        Self {
            availability: ToggleAvailability::Unreadable(cause),
            prefs: None,
        }
    }

    /// The exact availability, coded cause included.
    pub fn availability(&self) -> ToggleAvailability {
        self.availability
    }

    /// True only when every target must answer off, whatever is asked.
    pub fn settings_unreadable(&self) -> bool {
        matches!(self.availability, ToggleAvailability::Unreadable(_))
    }

    /// The pure resolution: `Unreadable` answers off for ANY name or id;
    /// `Missing` answers on; a loaded exact-name row wins regardless of
    /// the current hint; without one, a current `Some(id)` matching any
    /// saved OFF hint answers off and everything else stays on.
    pub fn enabled(&self, name: &str, server_id: Option<u64>) -> bool {
        match self.availability {
            ToggleAvailability::Missing => true,
            ToggleAvailability::Loaded => self
                .prefs
                .as_ref()
                .is_some_and(|prefs| prefs.enabled(name, server_id)),
            ToggleAvailability::Unreadable(_) => false,
        }
    }
}

/// The loaded per-store preferences: exact-name keyed, kept in the raw
/// name order the canonical encoding uses. Duplicate ids are legitimate
/// aliases and history; only duplicate NAMES are corrupt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Prefs(BTreeMap<String, ToggleRow>);

impl Prefs {
    pub(super) fn empty() -> Self {
        Self(BTreeMap::new())
    }

    /// Hydrates the decoded rows: an empty saved name or a duplicate one
    /// is state no store could produce — the coded refusal, never a
    /// partial map.
    pub(super) fn hydrate(rows: Vec<(String, ToggleRow)>) -> Result<Self, InboxError> {
        let mut map = BTreeMap::new();
        for (name, row) in rows {
            if name.is_empty() || map.insert(name, row).is_some() {
                return Err(InboxError::InvalidState);
            }
        }
        Ok(Self(map))
    }

    /// The loaded resolution: the exact name wins whether the current
    /// hint changed or is unknown; only an unmatched name falls back to
    /// any saved OFF row whose hint is the current id (saved ON aliases
    /// never cancel that conservative fallback).
    pub(super) fn enabled(&self, name: &str, server_id: Option<u64>) -> bool {
        if let Some(row) = self.0.get(name) {
            return row.enabled;
        }
        match server_id {
            Some(id) => !self
                .0
                .values()
                .any(|row| !row.enabled && row.server_id == Some(id)),
            None => true,
        }
    }

    /// Records one explicit set: a newly supplied id replaces the hint,
    /// `None` is no new evidence and keeps the saved one. Answers whether
    /// anything changed — the exact saved name/flag/hint is a no-op.
    pub(super) fn set(&mut self, name: &str, server_id: Option<u64>, enabled: bool) -> bool {
        match self.0.get_mut(name) {
            Some(row) => {
                let hint = server_id.or(row.server_id);
                if row.enabled == enabled && row.server_id == hint {
                    return false;
                }
                row.enabled = enabled;
                row.server_id = hint;
                true
            }
            None => {
                self.0
                    .insert(name.to_string(), ToggleRow { enabled, server_id });
                true
            }
        }
    }

    /// The APP's logical rename over this file's rows only: flag and
    /// known hint preserved, old name removed; self-renames and absent
    /// sources are no-ops; a destination that already carries a row
    /// conflicts without being overwritten.
    pub(super) fn rename(&mut self, from: &str, to: &str) -> RenameOutcome {
        if from == to {
            return RenameOutcome::Unchanged;
        }
        let Some(row) = self.0.remove(from) else {
            return RenameOutcome::Unchanged;
        };
        if self.0.contains_key(to) {
            self.0.insert(from.to_string(), row);
            return RenameOutcome::RenameConflict;
        }
        self.0.insert(to.to_string(), row);
        RenameOutcome::Renamed
    }

    /// The rows in raw-name order: the canonical encoding's order.
    pub(super) fn rows(&self) -> impl Iterator<Item = (&String, &ToggleRow)> {
        self.0.iter()
    }
}
