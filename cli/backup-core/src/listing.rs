// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Shared grouping of raw `restic snapshots --json` rows into logical backup runs.
//!
//! A `monolithic` run produces one snapshot carrying `manifest.json`. A
//! `sequential` run produces one snapshot per claim (`.../claim-<i>`) plus a
//! final commit-point snapshot (`.../commit`) carrying `crs/`, `secrets/`, and
//! `manifest.json` — all sharing the same first tag (`run_tag`).
//!
//! Both `apprafter-core` (Desktop) and `apprafter backup list` (CLI) call
//! [`group_backup_runs`] so they agree on run identity, completeness, part count,
//! and ordering with [`crate::prune`] and [`crate::restore`].

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::cluster::snapshot_tags;
use crate::prune::derive_manifest;
use crate::restic::snapshot_instant;
use crate::StagingMode;

/// One logical backup run derived from a repository's raw snapshot listing.
#[derive(Debug, Clone)]
pub struct GroupedBackupRun<'a> {
    /// Commit-point snapshot when [`Self::complete`], otherwise the newest part.
    pub representative: &'a Value,
    /// Shared first tag (`None` for untagged snapshots, which never collapse).
    pub run_tag: Option<String>,
    /// Whether this run was written as `monolithic` or `sequential`.
    pub staging_mode: StagingMode,
    /// Number of raw restic snapshots belonging to this run.
    pub part_count: usize,
    /// True iff a member satisfies [`derive_manifest`] (carries `manifest.json`).
    pub complete: bool,
    /// Non-empty snapshot IDs (preferring `id`, falling back to `short_id`) for all members.
    pub member_ids: Vec<String>,
}

/// Metadata for a single raw snapshot computed from the full repository listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawSnapshotMeta {
    pub staging_mode: StagingMode,
    pub complete: bool,
}

/// Return the staging path basenames of a raw snapshot JSON object.
fn snapshot_paths(s: &Value) -> Vec<String> {
    s.pointer("/paths")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn path_basename(p: &str) -> &str {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or(p)
}

fn is_sequential_path(paths: &[String]) -> bool {
    paths.iter().any(|p| {
        let base = path_basename(p);
        base == "commit"
            || base
                .strip_prefix("claim-")
                .is_some_and(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn snapshot_id_of(s: &Value) -> Option<String> {
    s.get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            s.get("short_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
        .map(str::to_string)
}

fn compare_newest_first(a: &Value, b: &Value) -> Ordering {
    let key = |s: &Value| {
        s.pointer("/time")
            .and_then(Value::as_str)
            .and_then(snapshot_instant)
    };
    match (key(a), key(b)) {
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// First tag used for run grouping (empty string when untagged).
pub fn first_run_tag(s: &Value) -> String {
    snapshot_tags(s).into_iter().next().unwrap_or_default()
}

/// Derive per-snapshot [`RawSnapshotMeta`] for raw/uncollapsed listings using
/// group sizes computed over the WHOLE snapshot array (before cluster filtering).
pub fn raw_snapshot_meta_map(snapshots: &[Value]) -> Vec<RawSnapshotMeta> {
    let mut group_sizes: BTreeMap<String, usize> = BTreeMap::new();
    for s in snapshots {
        let tag = first_run_tag(s);
        if !tag.is_empty() {
            *group_sizes.entry(tag).or_default() += 1;
        }
    }
    snapshots
        .iter()
        .map(|s| {
            let tag = first_run_tag(s);
            let paths = snapshot_paths(s);
            let group_len = if tag.is_empty() {
                1
            } else {
                group_sizes.get(&tag).copied().unwrap_or(1)
            };
            let complete = derive_manifest(&paths, group_len <= 1);
            let staging_mode = if group_len > 1 || !complete || is_sequential_path(&paths) {
                StagingMode::Sequential
            } else {
                StagingMode::Monolithic
            };
            RawSnapshotMeta {
                staging_mode,
                complete,
            }
        })
        .collect()
}

/// Group raw restic snapshots into logical backup runs, ordered newest-first by
/// each run representative's timestamp instant.
///
/// Call this over the FULL repository listing BEFORE narrowing by cluster UID so
/// group completeness is never distorted by partial filtering.
///
/// * Untagged snapshots never collapse together — each stands alone.
/// * Tagged snapshots sharing the exact same first tag form one run.
/// * Complete runs pick the newest member satisfying [`derive_manifest`];
///   incomplete runs (no commit snapshot) pick the newest member overall.
pub fn group_backup_runs<'a>(snapshots: &'a [Value]) -> Vec<GroupedBackupRun<'a>> {
    let mut tagged: BTreeMap<String, Vec<&'a Value>> = BTreeMap::new();
    let mut untagged: Vec<&'a Value> = Vec::new();

    for s in snapshots {
        let tag = first_run_tag(s);
        if tag.is_empty() {
            untagged.push(s);
        } else {
            tagged.entry(tag).or_default().push(s);
        }
    }

    let mut runs: Vec<GroupedBackupRun<'a>> = Vec::with_capacity(tagged.len() + untagged.len());

    for s in untagged {
        let paths = snapshot_paths(s);
        let complete = derive_manifest(&paths, true);
        let staging_mode = if !complete || is_sequential_path(&paths) {
            StagingMode::Sequential
        } else {
            StagingMode::Monolithic
        };
        let member_ids = snapshot_id_of(s).into_iter().collect();
        runs.push(GroupedBackupRun {
            representative: s,
            run_tag: None,
            staging_mode,
            part_count: 1,
            complete,
            member_ids,
        });
    }

    for (tag, mut members) in tagged {
        let part_count = members.len();
        let alone = part_count == 1;
        members.sort_by(|a, b| compare_newest_first(a, b));

        let mut complete_members: Vec<&'a Value> = Vec::new();
        let mut any_sequential_path = false;
        for &m in &members {
            let paths = snapshot_paths(m);
            if is_sequential_path(&paths) {
                any_sequential_path = true;
            }
            if derive_manifest(&paths, alone) {
                complete_members.push(m);
            }
        }

        let (representative, complete) = if let Some(&commit) = complete_members.first() {
            (commit, true)
        } else {
            (members[0], false)
        };
        let staging_mode = if part_count > 1 || !complete || any_sequential_path {
            StagingMode::Sequential
        } else {
            StagingMode::Monolithic
        };
        let member_ids: Vec<String> = members.iter().filter_map(|m| snapshot_id_of(m)).collect();

        runs.push(GroupedBackupRun {
            representative,
            run_tag: Some(tag),
            staging_mode,
            part_count,
            complete,
            member_ids,
        });
    }

    runs.sort_by(|a, b| compare_newest_first(a.representative, b.representative));
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snap(id: &str, time: &str, tag: Option<&str>, path: &str) -> Value {
        let tags = match tag {
            Some(t) => json!([t]),
            None => json!([]),
        };
        json!({
            "id": id,
            "short_id": id.chars().take(8).collect::<String>(),
            "time": time,
            "tags": tags,
            "paths": [path],
        })
    }

    #[test]
    fn monolithic_run_stays_single_complete_monolithic_row() {
        let snaps = vec![snap(
            "11111111aaaa",
            "2026-12-27T03:00:10Z",
            Some("uid-2026-12-27T03:00:00Z"),
            "/tmp/stage/data",
        )];
        let runs = group_backup_runs(&snaps);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].staging_mode, StagingMode::Monolithic);
        assert_eq!(runs[0].part_count, 1);
        assert!(runs[0].complete);
        assert_eq!(runs[0].member_ids, vec!["11111111aaaa"]);
        assert_eq!(runs[0].representative["id"], "11111111aaaa");
        assert_eq!(runs[0].run_tag.as_deref(), Some("uid-2026-12-27T03:00:00Z"));
    }

    #[test]
    fn complete_sequential_run_collapses_to_commit_representative() {
        let tag = "uid-2027-01-01T03:00:00Z";
        let snaps = vec![
            snap(
                "claim0id0000",
                "2027-01-01T03:05:00Z",
                Some(tag),
                "/stage/claim-0",
            ),
            snap(
                "claim1id0000",
                "2027-01-01T03:17:00Z",
                Some(tag),
                "/stage/claim-1",
            ),
            snap(
                "commitid0000",
                "2027-01-01T03:22:00Z",
                Some(tag),
                "/stage/commit",
            ),
        ];
        let runs = group_backup_runs(&snaps);
        assert_eq!(runs.len(), 1);
        let r = &runs[0];
        assert_eq!(r.staging_mode, StagingMode::Sequential);
        assert_eq!(r.part_count, 3);
        assert!(r.complete);
        assert_eq!(r.representative["id"], "commitid0000");
        assert_eq!(r.member_ids.len(), 3);
        assert!(r.member_ids.contains(&"claim0id0000".to_string()));
        assert!(r.member_ids.contains(&"claim1id0000".to_string()));
        assert!(r.member_ids.contains(&"commitid0000".to_string()));
    }

    #[test]
    fn incomplete_sequential_run_picks_newest_part_and_marks_incomplete() {
        let tag = "uid-2027-01-01T03:00:00Z";
        let snaps = vec![
            snap(
                "claim0id0000",
                "2027-01-01T03:05:00Z",
                Some(tag),
                "/stage/claim-0",
            ),
            snap(
                "claim1id0000",
                "2027-01-01T03:17:00Z",
                Some(tag),
                "/stage/claim-1",
            ),
        ];
        let runs = group_backup_runs(&snaps);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].staging_mode, StagingMode::Sequential);
        assert_eq!(runs[0].part_count, 2);
        assert!(!runs[0].complete);
        assert_eq!(runs[0].representative["id"], "claim1id0000");
    }

    #[test]
    fn lone_claim_snapshot_is_incomplete_sequential() {
        let snaps = vec![snap(
            "onlyclaim000",
            "2027-01-01T03:05:00Z",
            Some("uid-2027-01-01T03:00:00Z"),
            "/stage/claim-0",
        )];
        let runs = group_backup_runs(&snaps);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].staging_mode, StagingMode::Sequential);
        assert_eq!(runs[0].part_count, 1);
        assert!(!runs[0].complete);
    }

    #[test]
    fn zero_claim_sequential_commit_only_is_complete_sequential() {
        let snaps = vec![snap(
            "onlycommit00",
            "2027-01-01T03:01:00Z",
            Some("uid-2027-01-01T03:00:00Z"),
            "/stage/commit",
        )];
        let runs = group_backup_runs(&snaps);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].staging_mode, StagingMode::Sequential);
        assert_eq!(runs[0].part_count, 1);
        assert!(runs[0].complete);
    }

    #[test]
    fn untagged_snapshots_never_collapse_together() {
        let snaps = vec![
            snap("untag1000000", "2026-12-20T01:00:00Z", None, "/stage/data"),
            snap("untag2000000", "2026-12-21T01:00:00Z", None, "/stage/data"),
        ];
        let runs = group_backup_runs(&snaps);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].representative["id"], "untag2000000");
        assert_eq!(runs[1].representative["id"], "untag1000000");
        assert!(runs
            .iter()
            .all(|r| r.run_tag.is_none() && r.part_count == 1 && r.complete));
    }

    #[test]
    fn runs_sort_newest_first_by_instant_across_timezone_offsets() {
        let snaps = vec![
            snap(
                "earlier00000",
                "2026-12-30T03:00:00Z",
                Some("uid-a"),
                "/stage/data",
            ),
            snap(
                "later0000000",
                "2026-12-30T05:00:00+01:00", // 04:00Z > 03:00Z
                Some("uid-b"),
                "/stage/data",
            ),
            snap("badtime00000", "not-a-date", Some("uid-c"), "/stage/data"),
        ];
        let runs = group_backup_runs(&snaps);
        let ids: Vec<&str> = runs
            .iter()
            .map(|r| r.representative["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["later0000000", "earlier00000", "badtime00000"]);
    }

    #[test]
    fn raw_snapshot_meta_map_preserves_per_snapshot_mode_and_completeness() {
        let tag = "uid-seq";
        let snaps = vec![
            snap("c0", "2027-01-01T03:05:00Z", Some(tag), "/stage/claim-0"),
            snap("cm", "2027-01-01T03:10:00Z", Some(tag), "/stage/commit"),
            snap(
                "mn",
                "2026-12-27T03:00:00Z",
                Some("uid-mono"),
                "/stage/data",
            ),
        ];
        let meta = raw_snapshot_meta_map(&snaps);
        assert_eq!(
            meta,
            vec![
                RawSnapshotMeta {
                    staging_mode: StagingMode::Sequential,
                    complete: false,
                },
                RawSnapshotMeta {
                    staging_mode: StagingMode::Sequential,
                    complete: true,
                },
                RawSnapshotMeta {
                    staging_mode: StagingMode::Monolithic,
                    complete: true,
                },
            ]
        );
    }
}
