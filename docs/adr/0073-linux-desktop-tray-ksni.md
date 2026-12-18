# ADR 0073: Linux desktop tray through KSNI

## Status

`Accepted` (2026-11-10).

Date: 2026-11-10. ADR for `plan.md` Phase D (sub-phase D.5, the desktop tray). A follow-up of
[ADR 0067](0067-desktop-app-and-apprafter-core.md)'s tray badge and the notifier authority of
[ADR 0071](0071-atomic-desktop-notifier-state.md). The owner ratified the decision on
2026-11-10 after reviewing a read-only KSNI panel example. It decides the Linux tray backend
only, and it supersedes, on Linux only, the Tauri/AppIndicator tray construction and its
host-library `dlopen` prerequisite assumed by the earlier D.5 tray planning. Implementation
and acceptance remain in progress; nothing here describes shipped behavior, and the platform gates of
the tray and notification spike stay open.

## Context

The approved desktop design carries a tray badge, close-to-tray, and a menu over the shared
notifier (ADR 0067). The tray's semantics are already decided and are not re-decided here:
the badge counts pending approvals of known, fresh, enabled targets per the notifier
authority; the count caps at `9+`; an unknown component appends `?`; the tooltip carries the
unknown targets' names and reasons plus the unchecked count; the paused mark belongs only to
a locked protected store; Open, Lock and Quit go through the existing shell paths; close
hides to the tray only when a tray exists; and a second instance never shows a tray. This
record only picks the Linux backend that renders those contracts.

The backend planned earlier for Linux was Tauri's `tray-icon` feature. Its pinned Linux
AppIndicator backend does not implement the hover tooltip required to name unknown targets,
their reasons, and unchecked targets. Moving those details into the menu would change the
approved UX; KSNI provides the StatusNotifierItem `ToolTip` property directly.

The AppIndicator backend also
constructs its icon through `libappindicator-sys`, which in a process-global lazy static
`dlopen`s `libayatana-appindicator3.so.1` (then `libappindicator3.so.1`) and panics when
neither library is present — the failure is a process panic, never a typed error, and the
library is a host dependency outside our dependency tree. The earlier design guarded that
construction with a library probe. KSNI removes this additional prerequisite while retaining
the distinction between "tray available" and "tray unavailable" and quitting when unavailable.

The Linux desktop tray standard is the StatusNotifierItem protocol spoken over DBus with a
StatusNotifierWatcher host (KDE Plasma ships one; GNOME does not by default). A pure-Rust
client can speak that protocol directly, with no C library in between.

## Decision

Use **`ksni` `~0.3.6` with `default-features = false` and `features = ["async-io"]`, on
Linux only**, behind a pure tray view and an injected Tray seam.

- **Linux-only replacement.** KSNI replaces Linux tray construction through
  Tauri/AppIndicator and removes the AppIndicator host-library `dlopen` prerequisite
  entirely; there is no new AppIndicator runtime dependency. The `async-io` feature preserves
  the desktop's existing zbus feature configuration; it does not enable zbus's Tokio backend.
  No Tauri/tao DBus support is enabled for the tray. The planned Tauri tray-icon backend for
  macOS and Windows is outside this Linux-only decision; it is not claimed delivered here.
- **Pure view, injected seam.** The view model — counts, caps, unknown marks, pause marks,
  tooltip text — is pure and testable without KSNI, UI or IO. The KSNI lifecycle (service,
  registration, watcher tracking) lives behind an injected Tray seam that the shell wires,
  so the menu actions reuse the existing shell paths.
- **Every existing contract is retained unchanged.** Cap `9+` (ten pending render `9+`);
  an unknown component appends `?` (one known plus an unknown renders `1?`, never a bare
  `1`; ten plus an unknown renders `9+?`); a count never appears for a paused protected
  store, while a store kept in files shows count and tooltip while locked, and that lock
  never suppresses polling; `tray_badge` off keeps the truth in the tooltip; Open, Lock and
  Quit go through the existing shell paths; a second instance shows no tray at all.
  Closing to the tray preserves the current lock, held key and auto-lock behavior.
- **Honest close semantics on Linux.** When the watcher host is unavailable, registration
  fails, or the capability is unknown, there is no tray and closing the window quits the
  application. Bounded availability probes run at startup and every close. Availability
  requires successful registration, including after a watcher restart; a callback reporting
  the watcher's return alone is insufficient. Watcher loss invalidates availability and
  reveals a hidden window so the application remains reachable. Unknown capability is not
  a claim of unsupported capability, and disabled settings retain their saved values.

## Consequences

- A Linux desktop no longer needs AppIndicator libraries for the tray; the tray is plain
  Rust speaking the platform's own tray protocol over DBus.
- The pure view model plus the injected Tray seam becomes the contract that the Linux KSNI
  backend and the other platforms' backends both hang off.
- Close-to-tray on Linux becomes availability-dependent and honest: without a usable tray it
  quits instead of pretending to minimize.
- **Decision is not delivery.** The Phase D.5 slice that implements this remains in progress and
  is not done. This record claims no desktop rendering, no Linux session walk, and no
  macOS/Windows validation; the tray and notification spike's remaining platform gates —
  real Plasma, GNOME, macOS and Windows sessions — stay open and keep their dependency.

## Alternatives considered

- **Keep Tauri tray-icon + AppIndicator on Linux.** Rejected: its missing hover tooltip
  cannot meet the approved UX. Its host-library prerequisite would also retain the separate
  pre-construction probe needed to avoid a panic when no AppIndicator library is installed.
- **Bundle libayatana-appindicator with the app.** Rejected: it adds a C library and its
  stack to the app for one platform and still routes the icon through the same lazy load.
- **Decide the backend only after the platform gates close.** Rejected: the backend choice
  is a source-level contract that unblocks the delivery slice, while the platform gates
  verify behavior on real sessions and remain independent and open.

## Risks

- **Watcher availability varies across sessions.** GNOME has no StatusNotifierWatcher by
  default; on such sessions there is no tray and close quits, per the contract above.
  Accepted.
- **Small dependency.** `ksni` is a small community crate, pinned `~0.3.6`; upgrades must be
  re-examined before adoption. Accepted.
- **Rendering is unverified.** Panel behavior and icon rendering on real desktops are
  exactly what the remaining platform gates cover; this record claims none of it.
- **Wayland activation is limited.** KSNI 0.3.6 supplies no activation token. On KWin an
  already-open, obscured window may receive taskbar attention rather than be raised;
  successful action dispatch alone does not prove focus behavior.

## Re-evaluation

Revisit if the `ksni` 0.3.x line stops maintaining the StatusNotifierItem contract, if the
desktop adopts a different async runtime, or if the remaining platform gates fail on a real
session in a way this backend cannot honor. Otherwise no scheduled re-evaluation.

## Owner

Project maintainers (AppRafter core), on the owner's approval of 2026-11-10. Later amendments
go through a follow-up record.

## References

- [ADR 0067](0067-desktop-app-and-apprafter-core.md) — the desktop app; the tray badge, the
  inbox and close-to-tray come from its approved design.
- [ADR 0071](0071-atomic-desktop-notifier-state.md) — the notifier state; the badge reads the
  notifier's authority, not the Inbox.
- [ADR 0068](0068-target-store-lock.md) — the store lock; the paused mark is the protected
  store's locked state.
