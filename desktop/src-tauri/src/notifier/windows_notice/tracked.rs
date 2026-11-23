// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-988's Windows route rides the ONE shared bounded click table
//! (WI-990's extraction to `notice_routes` — identical type, its tests ride
//! there). This child keeps the Windows route's own public path to it —
//! `windows_notice::tracked::Tracked` — unchanged for the route and its
//! tests; a route-specific copy would drift from the shared one.
pub use crate::notifier::notice_routes::Tracked;
