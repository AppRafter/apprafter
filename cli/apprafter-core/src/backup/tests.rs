// SPDX-License-Identifier: FSL-1.1-Apache-2.0
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::json;

use super::creds::{
    construct_repo_url, default_local_repo_path, normalize_s3_creds, parse_credential_dotenv,
    to_restic_env, BackupCredentials, BackupRepoSource,
};
use super::ops::{
    check_execute, check_prepare, create_prepare, export_execute, export_prepare, prune_execute,
    prune_prepare, unlock_execute, unlock_prepare, BackupCreateRequest, BackupExportRequest,
    BackupPruneExecuted, BackupPrunePrepared, BackupPruneRequest, BackupStagingMode, NoBackupPrune,
};
use super::restore::{
    restore_execute, restore_prepare, restore_prepare_with_context, BackupRestorePrepared,
    BackupRestoreRequest, NoBackupRestore, RestoreSchedulePolicy,
};
use super::runner::{
    ensure_local_repo_parent, is_remote_repo, local_repo_parent, redact_secrets, CoreResticRunner,
};
use super::schedule::{
    backup_set_patch, disable_prepare, enable_prepare, run_prepare, set_prepare,
    BackupDisablePrepared, BackupEnablePrepared, BackupEnableRequest, BackupRunRequest,
    NoBackupDisable, NoBackupEnable, NoBackupRun, NoBackupSet, BACKUP_SET_KEYS,
};
use super::snapshots::{list_snapshots, show_snapshot, BackupListRequest, SnapshotOriginKind};
use super::status::{build_status_report, status_with, BackupJobKind, BackupJobOutcomeKind};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::{Context, PathSource, SecretString};
use crate::error::CoreError;
use crate::kube::{FakeKube, FakeReply, KubeGet, KubeList, KubeScope};
use crate::op::PlanClass;
use crate::report::{CollectReporter, NullReporter};
use crate::target_ref::TargetRef;
use cli_core::target::{Target, TargetConfig, TargetCredentials};
use cli_state::{HetznerCloudState, State, StatePaths};

const TEST_UID: &str = "11111111-2222-3333-4444-555555555555";
const OTHER_UID: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

fn setup_cluster(timeout: Duration) -> (tempfile::TempDir, std::path::PathBuf, Context, TargetRef) {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let ctx = Context::for_desktop(dir.path().join("config"), "http://127.0.0.1:1")
        .with_home_dir(Some(dir.path().to_path_buf()))
        .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
        .with_request_timeout(timeout);
    let t = Target {
        name: "prod".into(),
        config: TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    let hetzner: HetznerCloudState = serde_json::from_value(json!({
        "server_id": 7,
        "server_name": "n",
        "kubeconfig_yaml": "apiVersion: v1\nkind: Config\n"
    }))
    .unwrap();
    State {
        hetzner_cloud: Some(hetzner),
        ..Default::default()
    }
    .save(&StatePaths::for_active_target(&ctx.store(), "prod"))
    .unwrap();
    let target = TargetRef::named(&ctx, "prod").unwrap();
    (dir, bin, ctx, target)
}

#[cfg(unix)]
fn write_tool_script(bin: &Path, name: &str, body: &str) {
    let path = bin.join(name);
    cli_core::fsutil::testing::executable_script(&path, body);
}

#[cfg(unix)]
fn stub_kubectl(bin: &Path, body: &str) {
    write_tool_script(bin, "kubectl", body);
}

#[test]
fn creds_dotenv_normalization_and_redaction() {
    let dotenv = "
# comment
AWS_ACCESS_KEY_ID=AKIA_ALIAS
S3_ACCESS_KEY_ID=AKIA_PRIMARY
AWS_SECRET_ACCESS_KEY=super-secret-key
AWS_DEFAULT_REGION=eu-central-1
RESTIC_PASSWORD=correct-horse-battery
";
    let parsed = parse_credential_dotenv(dotenv);
    let canonical = normalize_s3_creds(parsed);
    assert_eq!(canonical["S3_ACCESS_KEY_ID"].expose(), "AKIA_PRIMARY");
    assert_eq!(
        canonical["S3_SECRET_ACCESS_KEY"].expose(),
        "super-secret-key"
    );
    assert_eq!(canonical["S3_REGION"].expose(), "eu-central-1");
    assert_eq!(
        canonical["RESTIC_PASSWORD"].expose(),
        "correct-horse-battery"
    );

    let env = to_restic_env(&canonical);
    assert_eq!(env["AWS_ACCESS_KEY_ID"].expose(), "AKIA_PRIMARY");
    assert_eq!(env["AWS_SECRET_ACCESS_KEY"].expose(), "super-secret-key");
    assert_eq!(env["AWS_DEFAULT_REGION"].expose(), "eu-central-1");
    assert_eq!(env["RESTIC_PASSWORD"].expose(), "correct-horse-battery");

    let bc = BackupCredentials {
        passphrase: Some(SecretString::new("my-passphrase")),
        s3_access_key_id: Some(SecretString::new("my-access")),
        s3_secret_access_key: Some(SecretString::new("my-secret")),
        s3_region: None,
        credential_file: None,
    };
    let dbg = format!("{bc:?}");
    assert!(!dbg.contains("my-passphrase"));
    assert!(!dbg.contains("my-access"));
    assert!(!dbg.contains("my-secret"));

    let redacted = redact_secrets(
        "failed with my-passphrase and https://h.example?X-Amz-Signature=deadbeef",
        &["my-passphrase"],
    );
    assert!(!redacted.contains("my-passphrase"));
    assert!(!redacted.contains("deadbeef"));
}

#[test]
fn construct_repo_url_and_local_repo_parent_cases() {
    assert_eq!(
        construct_repo_url(
            "my-bucket",
            Some("nbg1.your-objectstorage.com"),
            Some("clusters/prod")
        )
        .unwrap(),
        "s3:https://nbg1.your-objectstorage.com/my-bucket/clusters/prod"
    );
    assert_eq!(
        construct_repo_url("my-bucket", Some("http://127.0.0.1:9000/"), None).unwrap(),
        "s3:http://127.0.0.1:9000/my-bucket"
    );
    assert_eq!(
        construct_repo_url("s3:https://h.example/b", None, None).unwrap(),
        "s3:https://h.example/b"
    );
    assert!(construct_repo_url("bare-bucket", None, None).is_err());

    assert_eq!(
        local_repo_parent("/var/lib/backups/prod"),
        Some(Path::new("/var/lib/backups"))
    );
    assert!(local_repo_parent("s3:https://example.com/bucket").is_none());
    // Windows drive paths (GOTCHA-68) are never mistaken for remote backends.
    assert!(!is_remote_repo(r"D:\backups\repo"));
    assert_eq!(
        local_repo_parent("D:/backups/repo"),
        Some(Path::new("D:/backups"))
    );
    #[cfg(windows)]
    assert_eq!(
        local_repo_parent(r"D:\backups\repo"),
        Some(Path::new(r"D:\backups"))
    );

    let (_dir, _bin, ctx, _target) = setup_cluster(Duration::from_secs(5));
    let local = default_local_repo_path(&ctx, "prod");
    assert!(local.ends_with("backups/prod"));
    ensure_local_repo_parent(&local.to_string_lossy()).unwrap();
    assert!(local.parent().unwrap().exists());
}

#[test]
fn status_report_covers_disabled_enabled_jobs_pods_stats_and_retention_warning() {
    let disabled_ps = json!({
        "spec": { "backup": { "enabled": false, "bucket": "s3:https://s3.example/b" } }
    });
    let r = build_status_report(Some(&disabled_ps), &[], &[], None, Some(TEST_UID.into()));
    assert!(r.configured);
    assert!(!r.enabled);
    assert_eq!(
        r.config.as_ref().and_then(|c| c.bucket.as_deref()),
        Some("s3:https://s3.example/b")
    );

    let enabled_ps = json!({
        "metadata": { "annotations": { "apprafter.io/last-prune": "2026-12-08T10:00:00Z" } },
        "spec": {
            "backup": {
                "enabled": true,
                "bucket": "s3:https://s3.example/b",
                "clusterName": "prod-eu",
                "schedule": "0 3 * * *",
                "checkSchedule": "0 6 * * 0",
                "timeZone": "Europe/Berlin",
                "stagingMode": "sequential",
                "credentialRef": { "name": "apprafter-backup-s3" },
                "retention": { "keepDaily": 7, "keepWeekly": 4, "keepMonthly": 6, "enforce": "check" }
            }
        },
        "status": {
            "currentVersion": "0.2.85",
            "conditions": [
                { "type": "BackupHealthy", "status": "True", "reason": "Succeeded" },
                { "type": "BackupRetention", "status": "False", "reason": "PruneNotPermitted", "message": "key cannot delete", "lastTransitionTime": "2026-12-08T06:00:00Z" }
            ]
        }
    });
    let active_job = json!({
        "metadata": {
            "name": "apprafter-backup-123",
            "ownerReferences": [{ "kind": "CronJob", "name": "apprafter-backup" }]
        },
        "status": { "active": 1, "startTime": "2026-12-09T03:00:00Z" }
    });
    let unschedulable_pod = json!({
        "metadata": { "name": "apprafter-backup-123-abc", "labels": { "job-name": "apprafter-backup-123" } },
        "status": {
            "conditions": [{
                "type": "PodScheduled",
                "status": "False",
                "reason": "Unschedulable",
                "message": "0/1 nodes are available: 1 Insufficient memory."
            }]
        }
    });
    let cm = json!({
        "data": {
            "lastSuccess": "2026-12-08T03:10:00Z",
            "lastCheck": "2026-12-07T06:05:00Z",
            "lastCheckResult": "passed",
            "repoStatsAt": "2026-12-07T06:06:00Z",
            "repoBytes": "1048576",
            "repoSnapshots": "12",
            "repoBlobs": "400"
        }
    });

    let fake = FakeKube::new()
        .on_get(
            &KubeGet {
                resource: "platformstack",
                name: Some("default"),
                scope: KubeScope::Namespace("apprafter-system"),
            },
            FakeReply::Out(enabled_ps.to_string()),
        )
        .on_list(
            &KubeList {
                resource: "jobs",
                selector: "",
                scope: KubeScope::Namespace("apprafter-system"),
            },
            FakeReply::Out(json!({ "items": [active_job] }).to_string()),
        )
        .on_list(
            &KubeList {
                resource: "pods",
                selector: "",
                scope: KubeScope::Namespace("apprafter-system"),
            },
            FakeReply::Out(json!({ "items": [unschedulable_pod] }).to_string()),
        )
        .on_get(
            &KubeGet {
                resource: "configmap",
                name: Some("apprafter-backup-status"),
                scope: KubeScope::Namespace("apprafter-system"),
            },
            FakeReply::Out(cm.to_string()),
        )
        .on_get(
            &KubeGet {
                resource: "namespace",
                name: Some("kube-system"),
                scope: KubeScope::Default,
            },
            FakeReply::Out(json!({ "metadata": { "uid": TEST_UID } }).to_string()),
        );

    let report = status_with(&fake, &CancellationToken::new()).unwrap();
    assert!(report.enabled);
    assert_eq!(
        report.active_job_name.as_deref(),
        Some("apprafter-backup-123")
    );
    let job = report.last_backup_job.as_ref().unwrap();
    assert_eq!(job.kind, BackupJobKind::Backup);
    assert_eq!(job.outcome, BackupJobOutcomeKind::PendingUnschedulable);
    assert!(job
        .pod_hint
        .as_deref()
        .is_some_and(|h| h.contains("Insufficient memory")));
    assert_eq!(
        report.last_external_prune.as_deref(),
        Some("2026-12-08T10:00:00Z")
    );
    assert_eq!(
        report.runner_status.as_ref().and_then(|s| s.repo_bytes),
        Some(1048576)
    );
    assert!(report
        .retention_condition
        .as_ref()
        .is_some_and(|c| c.not_enforced_warning));
}

#[test]
fn backup_set_validates_all_15_keys_and_rejects_invalid_values() {
    assert_eq!(BACKUP_SET_KEYS.len(), 15);
    for (k, v) in [
        ("enabled", "true"),
        ("at", "04:30"),
        ("check", "07:00"),
        ("check", "off"),
        ("cluster-name", "prod-eu"),
        ("check-depth", "10%"),
        ("check-depth", "full"),
        ("timezone", "Europe/Berlin"),
        ("keep-daily", "14"),
        ("keep-weekly", "8"),
        ("keep-monthly", "12"),
        ("enforce", "operator"),
        ("staging-mode", "sequential"),
        ("staging-size-limit", "64Mi"),
        ("staging-size-limit", "512Mi"),
        ("staging-size-limit", "10Gi"),
        ("staging-size-limit", "20Gi"),
        ("staging-size-limit", "1.5Gi"),
        ("staging-size-limit", "20G"),
        ("failure-webhook", "https://hooks.example/fail"),
        ("deadline", "2h"),
        ("check-deadline", "30m"),
    ] {
        assert!(backup_set_patch(k, v).is_ok(), "expected {k}={v} ok");
    }
    assert_eq!(
        backup_set_patch("staging-size-limit", "20Gi").unwrap(),
        json!({ "spec": { "backup": { "stagingSizeLimit": "20Gi" } } })
    );
    for bad in ["", "0", "-1Gi", "20", "32Mi", "20GB", "garbage"] {
        assert!(
            backup_set_patch("staging-size-limit", bad).is_err(),
            "expected staging-size-limit={bad:?} rejected"
        );
    }
    assert!(backup_set_patch("unknown-key", "x").is_err());
    assert!(backup_set_patch("keep-daily", "0").is_err());
    assert!(backup_set_patch("timezone", "EST5EDT").is_err());
    assert!(backup_set_patch("deadline", "30s").is_err());
}

#[cfg(unix)]
#[test]
fn enable_prepare_requires_dr_confirm_and_never_leaks_secrets_in_plan_view() {
    let (_dir, bin, ctx, target) = setup_cluster(Duration::from_secs(5));
    stub_kubectl(
        &bin,
        r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
if [ "$1" = "get" ] && [ "$2" = "platformstack" ]; then
  printf '%s' '{"apiVersion":"apprafter.io/v1alpha1","kind":"PlatformStack","metadata":{"name":"default","namespace":"apprafter-system"}}'
  exit 0
fi
exit 0"#,
    );
    write_tool_script(
        &bin,
        "restic",
        r#"if [ "$1" = "version" ]; then echo "restic 0.17.1"; exit 0; fi
exit 0"#,
    );

    let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
    let creds = BackupCredentials {
        passphrase: Some(SecretString::new("TOP_SECRET_PASSPHRASE_999")),
        s3_access_key_id: Some(SecretString::new("AKIA_SECRET_KEY_ID_999")),
        s3_secret_access_key: Some(SecretString::new("SUPER_SECRET_ACCESS_KEY_999")),
        s3_region: Some(SecretString::new("eu-central-1")),
        credential_file: None,
    };
    let mut req = BackupEnableRequest {
        bucket: "my-bucket".into(),
        endpoint: Some("nbg1.your-objectstorage.com".into()),
        prefix: Some("clusters/prod".into()),
        credential_name: None,
        cluster_name: Some("prod-eu".into()),
        at: Some("03:00".into()),
        check: Some("06:00".into()),
        timezone: "Europe/Berlin".into(),
        keep_daily: Some(7),
        keep_weekly: Some(4),
        keep_monthly: Some(6),
        enforce: Some("check".into()),
        staging_mode: Some("sequential".into()),
        failure_webhook: None,
        i_have_saved_credentials: false,
        run_initial_backup: false,
    };

    let refused = enable_prepare(&access, &req, Some(&creds), &CancellationToken::new()).unwrap();
    assert!(matches!(
        refused,
        BackupEnablePrepared::Refused {
            why: NoBackupEnable::DrConfirmationRequired
        }
    ));

    req.i_have_saved_credentials = true;
    let ready = enable_prepare(&access, &req, Some(&creds), &CancellationToken::new()).unwrap();
    match ready {
        BackupEnablePrepared::Ready { plan, .. } => {
            let plan_json = serde_json::to_string(&*plan).unwrap();
            let plan_dbg = format!("{plan:?}");
            for secret in [
                "TOP_SECRET_PASSPHRASE_999",
                "AKIA_SECRET_KEY_ID_999",
                "SUPER_SECRET_ACCESS_KEY_999",
            ] {
                assert!(!plan_json.contains(secret), "secret leaked in JSON");
                assert!(!plan_dbg.contains(secret), "secret leaked in Debug");
            }
        }
        other => panic!("expected Ready, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn disable_set_and_run_prepare_enforce_cluster_preconditions() {
    let (_dir, bin, ctx, target) = setup_cluster(Duration::from_secs(5));
    stub_kubectl(
        &bin,
        r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
if [ "$1" = "get" ] && [ "$2" = "platformstack" ]; then
  printf '%s' '{"metadata":{"name":"default","namespace":"apprafter-system"},"spec":{"backup":{"enabled":false,"bucket":"s3:https://e/b"}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "cronjob" ]; then
  printf 'Error from server (NotFound): cronjobs.batch "apprafter-backup" not found\n' >&2
  exit 1
fi
exit 0"#,
    );

    let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
    let d = disable_prepare(&access, &CancellationToken::new()).unwrap();
    assert!(matches!(
        d,
        BackupDisablePrepared::Refused {
            why: NoBackupDisable::AlreadyDisabled
        }
    ));

    let bad_set = set_prepare(&access, "nope", "1", &CancellationToken::new()).unwrap();
    assert!(matches!(
        bad_set,
        super::schedule::BackupSetPrepared::Refused {
            why: NoBackupSet::InvalidInput { .. }
        }
    ));

    let run_missing = run_prepare(
        &access,
        &BackupRunRequest {
            wait: false,
            timeout_minutes: None,
        },
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        run_missing,
        super::schedule::BackupRunPrepared::Refused {
            why: NoBackupRun::CronJobMissing
        }
    ));

    // Active job refusal test
    stub_kubectl(
        &bin,
        r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
if [ "$1" = "get" ] && [ "$2" = "cronjob" ]; then
  printf '%s' '{"metadata":{"name":"apprafter-backup","namespace":"apprafter-system"},"spec":{"jobTemplate":{"spec":{}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "jobs" ]; then
  printf '%s' '{"items":[{"metadata":{"name":"apprafter-backup-running","ownerReferences":[{"kind":"CronJob","name":"apprafter-backup"}]},"status":{"active":1}}]}'
  exit 0
fi
exit 0"#,
    );
    let run_busy = run_prepare(
        &access,
        &BackupRunRequest {
            wait: true,
            timeout_minutes: Some(30),
        },
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        run_busy,
        super::schedule::BackupRunPrepared::Refused {
            why: NoBackupRun::JobAlreadyActive { ref job }
        } if job == "apprafter-backup-running"
    ));
}

#[cfg(unix)]
#[test]
fn restic_runner_maps_exit_130_and_cancellation_and_injects_creds_only_via_env() {
    let (_dir, bin, ctx, _target) = setup_cluster(Duration::from_secs(5));
    let seen_args = bin.join("restic.argv");
    let seen_env = bin.join("restic.env");
    write_tool_script(
        &bin,
        "restic",
        &format!(
            r#"for a in "$@"; do printf '%s\n' "$a" >> '{}'; done
printf 'PASS=%s\nAWS=%s\n' "$RESTIC_PASSWORD" "$AWS_SECRET_ACCESS_KEY" > '{}'
exit 130"#,
            seen_args.display(),
            seen_env.display(),
        ),
    );
    let mut env = BTreeMap::new();
    env.insert(
        "AWS_SECRET_ACCESS_KEY".to_string(),
        SecretString::new("env-secret-123"),
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let runner = CoreResticRunner::new(&ctx, env.clone(), &cancel);
    let pre_err = runner.run_core(&["snapshots".into()], "pass-123", Duration::from_secs(5));
    assert!(matches!(pre_err, Err(CoreError::Cancelled)));

    // Simulate cancellation occurring right as child exits 130
    let cancel_during = CancellationToken::new();
    let runner2 = CoreResticRunner::new(&ctx, env, &cancel_during);
    // Cancel after probe by checking script invocation via normal run first (exits 130 without cancel -> Restic error)
    let non_cancelled = runner2.run_core(&["snapshots".into()], "pass-123", Duration::from_secs(5));
    assert!(non_cancelled.is_err());
    let argv_text = fs::read_to_string(&seen_args).unwrap();
    assert!(!argv_text.contains("pass-123"));
    assert!(!argv_text.contains("env-secret-123"));
    let env_text = fs::read_to_string(&seen_env).unwrap();
    assert!(env_text.contains("PASS=pass-123"));
    assert!(env_text.contains("AWS=env-secret-123"));
}

#[cfg(unix)]
#[test]
fn list_show_export_check_unlock_and_prune_work_against_fake_restic() {
    let (dir, bin, ctx, target) = setup_cluster(Duration::from_secs(5));
    let out_dir = dir.path().join("export-out");
    let patch_log = bin.join("patch.log");

    stub_kubectl(
        &bin,
        &format!(
            r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
if [ "$1" = "get" ] && [ "$2" = "platformstack" ]; then
  printf '%s' '{{"metadata":{{"name":"default","namespace":"apprafter-system"}},"spec":{{"backup":{{"enabled":true,"bucket":"s3:https://s3.example/b","timeZone":"UTC","retention":{{"keepDaily":1,"keepWeekly":1,"keepMonthly":1}}}}}},"status":{{"currentVersion":"0.2.85"}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "namespace" ] && [ "$3" = "kube-system" ]; then
  printf '%s' '{{"metadata":{{"name":"kube-system","uid":"{TEST_UID}"}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "secret" ]; then
  printf '%s' '{{"data":{{"S3_ACCESS_KEY_ID":"QUs=","S3_SECRET_ACCESS_KEY":"U0s=","RESTIC_PASSWORD":"UEFTUw=="}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "applications.apprafter.io" ]; then
  printf '%s' '{{"items":[{{"metadata":{{"name":"api","namespace":"demo"}}}}]}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "resourceclaims.apprafter.io" ]; then
  printf '%s' '{{"items":[{{"metadata":{{"name":"cache","namespace":"demo"}},"spec":{{"type":"redis"}}}}]}}'
  exit 0
fi
if [ "$1" = "patch" ]; then
  printf 'patched\n' >> '{}'
  exit 0
fi
exit 0"#,
            patch_log.display(),
        ),
    );

    let snapshots_json = json!([
        {
            "id": "1111111111111111",
            "short_id": "11111111",
            "time": "2026-12-08T03:00:00Z",
            "hostname": "prod-eu",
            "tags": [format!("{TEST_UID}-2026-12-08T03:00:00Z"), "cluster:prod"]
        },
        {
            "id": "2222222222222222",
            "short_id": "22222222",
            "time": "2026-12-09T03:00:00Z",
            "hostname": "prod-eu",
            "tags": [format!("{TEST_UID}-2026-12-09T03:00:00Z"), "cluster:prod"]
        },
        {
            "id": "3333333333333333",
            "short_id": "33333333",
            "time": "2026-12-09T04:00:00Z",
            "hostname": "other",
            "tags": [format!("{OTHER_UID}-2026-12-09T04:00:00Z")]
        },
        {
            "id": "4444444444444444",
            "short_id": "44444444",
            "time": "2026-12-01T03:00:00Z",
            "hostname": "apprafter-backup",
            "tags": ["legacy-run"]
        }
    ]);
    let manifest_json = json!({
        "manifestVersion": 2,
        "clusterId": "prod",
        "createdAt": "2026-12-09T03:00:00Z",
        "platformVersion": "0.2.85",
        "namespaces": ["demo"],
        "secretNamespaces": ["demo"],
        "resources": [
            { "namespace": "demo", "kind": "Application", "name": "api" },
            { "namespace": "demo", "kind": "ResourceClaim", "name": "ephemeral", "claim_type": "redis", "no_data": true }
        ]
    });

    write_tool_script(
        &bin,
        "restic",
        &format!(
            r#"cmd=""
for a in "$@"; do
  case "$a" in
    snapshots|ls|dump|stats|check|unlock|forget|prune) cmd="$a"; break;;
  esac
done
case "$cmd" in
  snapshots)
    if [ -f "{}/forgotten" ]; then
      printf '[%s]' '{}'
    else
      printf '%s' '{}'
    fi
    ;;
  ls)
    printf '%s\n%s\n%s\n' \
      '{{"struct_type":"snapshot","id":"2222222222222222"}}' \
      '{{"struct_type":"node","type":"file","path":"/tmp/staging/data/manifest.json"}}' \
      '{{"struct_type":"node","type":"file","path":"/tmp/staging/data/secrets/demo/api.json"}}'
    ;;
  dump)
    printf '%s' '{}'
    ;;
  stats)
    printf '%s' '{{"total_size":2048,"snapshots_count":3}}'
    ;;
  forget)
    : > "{}/forgotten"
    ;;
  check|unlock|prune)
    exit 0
    ;;
esac"#,
            bin.display(),
            snapshots_json[1],
            snapshots_json,
            manifest_json,
            bin.display(),
        ),
    );

    let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
    let list_rep = list_snapshots(
        &access,
        &BackupListRequest {
            source: BackupRepoSource::Cluster,
            details: false,
            all_clusters: false,
            raw: false,
        },
        None,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(list_rep.snapshots.len(), 3);
    assert_eq!(list_rep.hidden_other_cluster_count, 1);
    assert!(list_rep.contains_legacy);
    assert!(list_rep
        .snapshots
        .iter()
        .any(|s| s.origin == SnapshotOriginKind::ThisCluster));

    let detail = show_snapshot(
        &access,
        &BackupRepoSource::Cluster,
        Some("22222222"),
        None,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(detail.secret_file_count, 1);
    assert_eq!(detail.size_bytes, Some(2048));
    assert!(detail.resources.iter().any(|r| r.no_data));

    // check & unlock
    let check_p = check_prepare(
        &access,
        &BackupRepoSource::Cluster,
        false,
        None,
        &CancellationToken::new(),
    )
    .unwrap();
    let super::ops::BackupCheckPrepared::Ready { plan, .. } = check_p else {
        panic!("expected Ready");
    };
    assert_eq!(plan.class, PlanClass::Bounded);
    let checked = check_execute(&access, *plan, &NullReporter, &CancellationToken::new()).unwrap();
    assert!(matches!(
        checked,
        super::ops::BackupCheckExecuted::Passed {
            snapshots_count: Some(3),
            ..
        }
    ));

    let unlock_p = unlock_prepare(
        &access,
        &BackupRepoSource::Cluster,
        None,
        &CancellationToken::new(),
    )
    .unwrap();
    let super::ops::BackupUnlockPrepared::Ready { plan, .. } = unlock_p else {
        panic!("expected Ready");
    };
    unlock_execute(&access, *plan, &CancellationToken::new()).unwrap();

    // export
    let exp_p = export_prepare(
        &access,
        &BackupExportRequest {
            namespaces: vec![],
            select: false,
            out_dir: Some(out_dir.to_string_lossy().into_owned()),
        },
        &CancellationToken::new(),
    )
    .unwrap();
    let super::ops::BackupExportPrepared::Ready { plan, .. } = exp_p else {
        panic!("expected Ready");
    };
    let exported =
        export_execute(&access, *plan, &NullReporter, &CancellationToken::new()).unwrap();
    assert!(out_dir.join("manifest.json").exists());
    assert!(matches!(
        exported,
        super::ops::BackupExportExecuted::Exported { claim_count: 1, .. }
    ));

    // destructive prune
    let prune_p = prune_prepare(
        &access,
        &BackupPruneRequest {
            source: BackupRepoSource::Cluster,
            keep_daily: None,
            keep_weekly: None,
            keep_monthly: None,
            timezone: None,
            cluster_uid_override: None,
        },
        None,
        &CancellationToken::new(),
    )
    .unwrap();
    let BackupPrunePrepared::Ready {
        plan,
        forget_snapshots,
        ..
    } = prune_p
    else {
        panic!("expected prune Ready");
    };
    assert_eq!(plan.class, PlanClass::Destructive);
    assert!(forget_snapshots >= 1);
    let pruned = prune_execute(&access, *plan, &NullReporter, &CancellationToken::new()).unwrap();
    assert!(matches!(
        pruned,
        BackupPruneExecuted::Pruned {
            last_prune_stamped: Some(_),
            ..
        }
    ));
    assert!(fs::read_to_string(&patch_log).unwrap().contains("patched"));

    // create prepare validation
    let create_p = create_prepare(
        &access,
        &BackupCreateRequest {
            namespaces: vec![],
            select: false,
            repo: None,
            staging_mode: BackupStagingMode::Sequential,
        },
        Some(&BackupCredentials {
            passphrase: Some(SecretString::new("local-pass")),
            ..Default::default()
        }),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        create_p,
        super::ops::BackupCreatePrepared::Ready { .. }
    ));

    // Offline UID mismatch refusal in prune_prepare
    let bad_prune = prune_prepare(
        &access,
        &BackupPruneRequest {
            source: BackupRepoSource::Cluster,
            keep_daily: None,
            keep_weekly: None,
            keep_monthly: None,
            timezone: None,
            cluster_uid_override: Some("99999999-9999-9999-9999-999999999999".into()),
        },
        None,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        bad_prune,
        BackupPrunePrepared::Refused {
            why: NoBackupPrune::OfflineClusterUidMismatch { .. }
        }
    ));
}

#[cfg(unix)]
#[test]
fn restore_prepare_and_execute_enforce_guards_and_stream_steps() {
    let (dir, bin, ctx, target) = setup_cluster(Duration::from_secs(5));
    stub_kubectl(
        &bin,
        &format!(
            r#"while [ $# -gt 0 ]; do
  case "$1" in
    --kubeconfig|--cache-dir) shift 2;;
    --request-timeout=*|--cache-dir=*) shift;;
    *) break;;
  esac
done
if [ "$1" = "get" ] && [ "$2" = "namespace" ] && [ "$3" = "kube-system" ]; then
  printf '%s' '{{"metadata":{{"name":"kube-system","uid":"{TEST_UID}"}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "platformstack" ]; then
  printf '%s' '{{"metadata":{{"name":"default","namespace":"apprafter-system"}},"spec":{{}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "resourceclaims.apprafter.io" ]; then
  printf '%s' '{{"status":{{"ready":true}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "applications.argoproj.io" ]; then
  printf '%s' '{{"items":[]}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "applications.apprafter.io" ]; then
  printf '%s' '{{"items":[{{"metadata":{{"name":"api","namespace":"demo"}},"spec":{{"base":{{"replicas":2}}}}}}]}}'
  exit 0
fi
exit 0"#
        ),
    );
    write_tool_script(
        &bin,
        "restic",
        &format!(
            r#"cmd=""
target=""
prev=""
for a in "$@"; do
  if [ "$prev" = "--target" ]; then target="$a"; fi
  prev="$a"
  case "$a" in
    snapshots|restore) cmd="$a";;
  esac
done
if [ "$cmd" = "snapshots" ]; then
  printf '%s' '[{{"id":"aaaaaaaa11111111","short_id":"aaaaaaaa","time":"2026-12-09T03:00:00Z","hostname":"prod","tags":["{TEST_UID}-2026-12-09T03:00:00Z"]}}]'
  exit 0
fi
if [ "$cmd" = "restore" ]; then
  printf '%s' '{{"manifestVersion":2,"clusterId":"prod","createdAt":"2026-12-09T03:00:00Z","platformVersion":"0.2.85","namespaces":["demo"],"secretNamespaces":["demo"],"resources":[{{"namespace":"demo","kind":"ResourceClaim","name":"db","noData":false}}]}}' > "$target/manifest.json"
  exit 0
fi"#
        ),
    );

    let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
    let creds = BackupCredentials {
        passphrase: Some(SecretString::new("restore-pass-secret")),
        s3_access_key_id: Some(SecretString::new("AKIA")),
        s3_secret_access_key: Some(SecretString::new("SECRET")),
        s3_region: None,
        credential_file: None,
    };

    write_tool_script(&bin, "helm", "exit 0");
    write_tool_script(&bin, "ssh", "exit 0");

    // Conflicting modes: reprovision + data_only refused
    let conflict = restore_prepare(
        &access,
        &BackupRestoreRequest {
            source: BackupRepoSource::Custom {
                repo: "s3:https://s3.example/b".into(),
            },
            snapshot: None,
            data_only: true,
            reprovision: true,
            schedule_policy: None,
            server_type: None,
        },
        Some(&creds),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        conflict,
        BackupRestorePrepared::Refused {
            why: NoBackupRestore::ConflictingModes
        }
    ));

    // Reprovision without Hetzner credentials returns typed ReprovisionRefused
    let reprov_refused = restore_prepare(
        &access,
        &BackupRestoreRequest {
            source: BackupRepoSource::Custom {
                repo: "s3:https://s3.example/b".into(),
            },
            snapshot: None,
            data_only: false,
            reprovision: true,
            schedule_policy: Some(RestoreSchedulePolicy::Discard),
            server_type: None,
        },
        Some(&creds),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        reprov_refused,
        BackupRestorePrepared::Refused {
            why: NoBackupRestore::ReprovisionRefused { .. }
        }
    ));

    // Cross-target reprovision with explicit server_type + unreachable/unprovisioned dest target
    let ssh_pub = dir.path().join("id_ed25519.pub");
    fs::write(
        &ssh_pub,
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey test@local\n",
    )
    .unwrap();
    let dest = Target {
        name: "recovery-eu".into(),
        config: TargetConfig {
            provider: "hetzner-cloud".into(),
            region: Some("nbg1".into()),
            ssh_key_path: Some(ssh_pub),
            ..Default::default()
        },
        credentials: TargetCredentials {
            hetzner_token: Some("hcloud_test_token".into()),
        },
    };
    cli_core::save_target(&ctx.store(), &dest).unwrap();
    let dest_ref = TargetRef::named(&ctx, "recovery-eu").unwrap();
    let reprov_ready = restore_prepare_with_context(
        &ctx,
        &target,
        &dest_ref,
        &BackupRestoreRequest {
            source: BackupRepoSource::Local,
            snapshot: None,
            data_only: false,
            reprovision: true,
            schedule_policy: Some(RestoreSchedulePolicy::Discard),
            server_type: Some("cx32".into()),
        },
        Some(&creds),
        &CancellationToken::new(),
    )
    .unwrap();
    let BackupRestorePrepared::Ready { steps, plan, .. } = reprov_ready else {
        panic!("expected reprovision Ready");
    };
    assert_eq!(
        steps.first().map(String::as_str),
        Some("Reprovision target")
    );
    let up_plan = plan
        .payload
        .reprovision_up
        .as_ref()
        .expect("reprovision_up");
    assert_eq!(up_plan.payload.target.name(), "recovery-eu");
    assert_eq!(up_plan.payload.server_type.as_deref(), Some("cx32"));

    // Missing schedule choice on full restore
    let missing_sched = restore_prepare(
        &access,
        &BackupRestoreRequest {
            source: BackupRepoSource::Custom {
                repo: "s3:https://s3.example/b".into(),
            },
            snapshot: None,
            data_only: false,
            reprovision: false,
            schedule_policy: None,
            server_type: None,
        },
        Some(&creds),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        missing_sched,
        BackupRestorePrepared::Refused {
            why: NoBackupRestore::ScheduleChoiceRequired
        }
    ));

    // Ready data-only restore execution
    let ready = restore_prepare(
        &access,
        &BackupRestoreRequest {
            source: BackupRepoSource::Custom {
                repo: "s3:https://s3.example/b".into(),
            },
            snapshot: None,
            data_only: true,
            reprovision: false,
            schedule_policy: None,
            server_type: None,
        },
        Some(&creds),
        &CancellationToken::new(),
    )
    .unwrap();
    let BackupRestorePrepared::Ready { plan, steps, .. } = ready else {
        panic!("expected Ready");
    };
    assert_eq!(plan.class, PlanClass::Destructive);
    assert!(steps.len() >= 4);
    assert!(!serde_json::to_string(&*plan)
        .unwrap()
        .contains("restore-pass-secret"));

    let reporter = CollectReporter::new();
    let executed = restore_execute(&access, *plan, &reporter, &CancellationToken::new()).unwrap();
    assert!(matches!(
        executed,
        super::restore::BackupRestoreExecuted::Restored {
            data_only: true,
            apps_resumed: 1,
            ..
        }
    ));
    let events = reporter.take();
    assert!(events
        .iter()
        .any(|e| matches!(e, crate::report::Event::Stage { index: 1, .. })));
}

#[cfg(unix)]
#[test]
fn list_snapshots_groups_sequential_runs_skips_parts_and_reports_progress() {
    let (_dir, bin, ctx, target) = setup_cluster(Duration::from_secs(5));
    let calls_log = bin.join("restic-calls.log");

    stub_kubectl(
        &bin,
        &format!(
            r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
if [ "$1" = "get" ] && [ "$2" = "platformstack" ]; then
  printf '%s' '{{"metadata":{{"name":"default","namespace":"apprafter-system"}},"spec":{{"backup":{{"enabled":true,"bucket":"s3:https://s3.example/b","timeZone":"UTC","retention":{{"keepDaily":1,"keepWeekly":1,"keepMonthly":1}}}}}},"status":{{"currentVersion":"0.2.93"}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "namespace" ] && [ "$3" = "kube-system" ]; then
  printf '%s' '{{"metadata":{{"name":"kube-system","uid":"{TEST_UID}"}}}}'
  exit 0
fi
if [ "$1" = "get" ] && [ "$2" = "secret" ]; then
  printf '%s' '{{"data":{{"S3_ACCESS_KEY_ID":"QUs=","S3_SECRET_ACCESS_KEY":"U0s=","RESTIC_PASSWORD":"UEFTUw=="}}}}'
  exit 0
fi
exit 0"#
        ),
    );

    let seq_tag = format!("{TEST_UID}-2027-01-01T03:00:00Z");
    let inc_tag = format!("{TEST_UID}-2027-01-02T03:00:00Z");
    let mono_tag = format!("{TEST_UID}-2026-12-27T03:00:00Z");
    let snapshots_json = json!([
        {
            "id": "claim0aaaaaaaaaa",
            "short_id": "claim0aa",
            "time": "2027-01-01T03:05:00Z",
            "hostname": "prod-eu",
            "tags": [seq_tag],
            "paths": ["/stage/claim-0"]
        },
        {
            "id": "claim1bbbbbbbbbb",
            "short_id": "claim1bb",
            "time": "2027-01-01T03:17:00Z",
            "hostname": "prod-eu",
            "tags": [seq_tag],
            "paths": ["/stage/claim-1"]
        },
        {
            "id": "commitcccccccccc",
            "short_id": "commitcc",
            "time": "2027-01-01T03:22:00Z",
            "hostname": "prod-eu",
            "tags": [seq_tag],
            "paths": ["/stage/commit"]
        },
        {
            "id": "inc0dddddddddddd",
            "short_id": "inc0dddd",
            "time": "2027-01-02T03:05:00Z",
            "hostname": "prod-eu",
            "tags": [inc_tag],
            "paths": ["/stage/claim-0"]
        },
        {
            "id": "inc1eeeeeeeeeeee",
            "short_id": "inc1eeee",
            "time": "2027-01-02T03:10:00Z",
            "hostname": "prod-eu",
            "tags": [inc_tag],
            "paths": ["/stage/claim-1"]
        },
        {
            "id": "monoffffffffffff",
            "short_id": "monoffff",
            "time": "2026-12-27T03:00:00Z",
            "hostname": "prod-eu",
            "tags": [mono_tag],
            "paths": ["/stage/data"]
        }
    ]);
    let manifest_json = json!({
        "manifestVersion": 2,
        "clusterId": "prod",
        "createdAt": "2027-01-01T03:22:00Z",
        "platformVersion": "0.2.93",
        "namespaces": ["demo"],
        "secretNamespaces": ["demo"],
        "resources": [
            { "namespace": "demo", "kind": "Application", "name": "api" }
        ]
    });

    write_tool_script(
        &bin,
        "restic",
        &format!(
            r#"printf '%s\n' "$*" >> "{}"
cmd="$1"
case "$cmd" in
  snapshots)
    printf '%s' '{}'
    ;;
  ls)
    printf '%s\n%s\n' \
      '{{"struct_type":"snapshot"}}' \
      '{{"struct_type":"node","type":"file","path":"/stage/commit/manifest.json"}}'
    ;;
  dump)
    printf '%s' '{}'
    ;;
esac"#,
            calls_log.display(),
            snapshots_json,
            manifest_json,
        ),
    );

    let access = ClusterAccess::open(&ctx, &target, &CancellationToken::new()).unwrap();
    let reporter = CollectReporter::new();
    let grouped = list_snapshots(
        &access,
        &BackupListRequest {
            source: BackupRepoSource::Cluster,
            details: true,
            all_clusters: false,
            raw: false,
        },
        None,
        &reporter,
        &CancellationToken::new(),
    )
    .unwrap();

    assert_eq!(grouped.snapshots.len(), 3);
    // Newest first: incomplete Jan 2, complete sequential Jan 1, monolithic Dec 27.
    assert_eq!(grouped.snapshots[0].short_id, "inc1eeee");
    assert_eq!(
        grouped.snapshots[0].staging_mode,
        BackupStagingMode::Sequential
    );
    assert_eq!(grouped.snapshots[0].part_count, 2);
    assert!(!grouped.snapshots[0].complete);
    assert!(grouped.snapshots[0].details.is_none());

    assert_eq!(grouped.snapshots[1].short_id, "commitcc");
    assert_eq!(
        grouped.snapshots[1].staging_mode,
        BackupStagingMode::Sequential
    );
    assert_eq!(grouped.snapshots[1].part_count, 3);
    assert!(grouped.snapshots[1].complete);
    assert_eq!(grouped.snapshots[1].details.as_ref().unwrap().app_count, 1);

    assert_eq!(grouped.snapshots[2].short_id, "monoffff");
    assert_eq!(
        grouped.snapshots[2].staging_mode,
        BackupStagingMode::Monolithic
    );
    assert_eq!(grouped.snapshots[2].part_count, 1);
    assert!(grouped.snapshots[2].complete);

    let logged = std::fs::read_to_string(&calls_log).unwrap();
    assert!(logged.contains("snapshots --no-lock"), "{logged}");
    assert!(logged.contains("ls --no-lock"), "{logged}");
    assert!(logged.contains("dump --no-lock"), "{logged}");
    assert!(!logged.contains("claim0aaaaaaaaaa"), "{logged}");
    assert!(!logged.contains("claim1bbbbbbbbbb"), "{logged}");
    assert!(!logged.contains("inc0dddddddddddd"), "{logged}");
    assert!(!logged.contains("inc1eeeeeeeeeeee"), "{logged}");

    let events = reporter.take();
    assert!(events.iter().any(|e| matches!(
        e,
        crate::report::Event::Stage {
            index: 1,
            total: 2,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        crate::report::Event::Stage {
            index: 2,
            total: 2,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        crate::report::Event::Progress {
            done: 2,
            total: Some(2),
            ..
        }
    )));

    // raw: true returns all 6 individual restic snapshots.
    let raw = list_snapshots(
        &access,
        &BackupListRequest {
            source: BackupRepoSource::Cluster,
            details: false,
            all_clusters: false,
            raw: true,
        },
        None,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(raw.snapshots.len(), 6);
}
