// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { ApiCommand } from '../ipc/api';

/**
 * Every GUI action that runs a CLI leaf command, and the command it runs. `desktop/coverage.toml`
 * maps each visible leaf of `docs/reference/cli/commands.json` to one of these ids or to a status
 * (design spec §2, §5.3); coverage.test.ts fails on a leaf with neither, on an id whose command
 * the shell does not register, and on a planned leaf in a closed slice. A slice adds its ids
 * with the surface that uses them.
 */
export const ACTION_IDS = [
  'target.add',
  'target.list',
  'target.show',
  'target.use',
  'target.rename',
  'target.remove',
  'target.machine',
  'target.renew',
  'doctor.run',
  'whoami.show',
  // D.4a: the Security page, Settings › Lock and the lock screen.
  'lock.protect',
  'lock.unprotect',
  'lock.status',
  'lock.now',
  'lock.unlock',
  // D.4b: slots, everyday ways, key rotation, and recovery key.
  'lock.slot.list',
  'lock.slot.add',
  'lock.slot.remove',
  'lock.rekey',
  'lock.recovery',
  // D.5: the read screens the Shell mounts (WI-816). `platform status`,
  // `platform autoscale show` and `platform env show` are one platform read on the wire.
  'cluster.status',
  'cluster.top',
  'node.status',
  'platform.status',
  'platform.autoscale.show',
  'platform.env.show',
  // D.6: the Applications tab's read-only list (WI-1053/1054), one registration's own
  // status drill-in (WI-1057/1058), the detail's own log streams (WI-1063), and the
  // detail's own managed forward (WI-1068), registration from the list, removal, restart, rollback and unpin.
  'app.list',
  'app.status',
  'app.logs',
  'app.open',
  'app.add',
  'app.remove',
  'app.restart',
  'app.rotate_credentials',
  'app.rollback',
  'app.unpin',
  'app.validate',
  'app.scaffold',
  // D.7: the Approvals tab's MigrationPlans list (WI-1180), reviewed native approval
  // (WI-1186, OS gesture required), and platform-scope native rejection (WI-1182, OS gesture).
  'migration.list',
  'migration.show',
  'migration.approve',
  'migration.reject',
  // D.8a: SharedDatabase reads, creation, and removal (WI-1194).
  'db.list',
  'db.status',
  'db.create',
  'db.remove',
  // D.8b: SharedVolume reads, creation, and removal (WI-1195).
  'volume.list',
  'volume.status',
  'volume.create',
  'volume.remove',
  // D.8c: SealedSecret reads, sealing, and removal (WI-1196).
  'secret.list',
  'secret.seal',
  'secret.remove',
  // D.8d: SourceCredential reads and lifecycle (WI-1197).
  'repo.creds.list',
  'repo.creds.show',
  'repo.creds.add',
  'repo.creds.rotate',
  'repo.creds.remove',
  // D.9: Networking screen (target ip, domain, cert, firewall, platform egress).
  'target.ip',
  'target.domain.list',
  'target.domain.add',
  'target.domain.remove',
  'target.cert.import',
  'target.firewall.cloudflare_origin',
  'platform.egress.show',
  'platform.egress.set',
  // D.10: Platform screen controls (upgrade, freeze, unfreeze, rescue, autoscale, env).
  'platform.autoscale.set',
  'platform.env.set',
  'platform.freeze',
  'platform.rescue',
  'platform.unfreeze',
  'platform.upgrade',
  // Backups, export, and restore (D.11, WI-1207).
  'backup.status',
  'backup.list',
  'backup.show',
  'backup.enable',
  'backup.disable',
  'backup.set',
  'backup.run',
  'backup.create',
  'backup.prune',
  'backup.check',
  'backup.unlock',
  'backup.export',
  'backup.restore',
  // Cluster & node lifecycle (D.12, WI-440).
  'lifecycle.up',
  'lifecycle.apply',
  'lifecycle.destroy',
  'lifecycle.import',
  'lifecycle.cluster_bootstrap',
  'lifecycle.kubeconfig',
  'lifecycle.argocd_password',
  'lifecycle.open_argocd',
  'node.prep',
] as const;

export type ActionId = (typeof ACTION_IDS)[number];

export const ACTION_COMMANDS: { readonly [K in ActionId]: ApiCommand } = {
  // The add-target wizard's Save target.
  'target.add': 'op_plan_target_add',
  'target.list': 'target_list',
  'target.show': 'target_show',
  'target.use': 'op_plan_target_use',
  'target.rename': 'op_plan_target_rename',
  'target.remove': 'op_plan_target_remove',
  // Target › Machine › Change: Apply machine.
  'target.machine': 'op_plan_target_machine',
  'target.renew': 'op_plan_target_renew',
  // The Doctor overlay (the sidebar's stethoscope, the Target screen's Run doctor).
  'doctor.run': 'op_start_doctor',
  // Settings › About › This computer.
  'whoami.show': 'whoami',
  // The Security page: Protect…, its run.
  'lock.protect': 'op_plan_lock_on',
  // The Security page: Stop protecting…
  'lock.unprotect': 'op_plan_lock_off',
  // The Security page's report (where the secrets are, the slots, the limits).
  'lock.status': 'lock_info',
  // Lock now (Mod+L, the sidebar's Lock, Settings › Lock's row).
  'lock.now': 'lock_now',
  // The lock screen's field, which opens a protected store's vault.
  'lock.unlock': 'unlock_with_password',
  // D.4b: slots, key rotation, and recovery key on Security.
  'lock.slot.list': 'lock_info',
  'lock.slot.add': 'op_plan_slot_add',
  'lock.slot.remove': 'op_plan_slot_remove',
  'lock.rekey': 'op_plan_rekey',
  'lock.recovery': 'op_plan_recovery',
  // The Overview screen's own status read (WI-816).
  'cluster.status': 'cluster_status',
  // The Overview's and Nodes' shared node-and-resource read.
  'cluster.top': 'cluster_top',
  // The Nodes screen's node inspection (one explicit ask per lifetime, never a poll).
  'node.status': 'op_start_node_status',
  // The Platform screen's stack read; the autoscale and env rows are its sections.
  'platform.status': 'platform_show',
  'platform.autoscale.show': 'platform_show',
  'platform.env.show': 'platform_show',
  // The Applications tab's registration list read (D.6, WI-1054).
  'app.list': 'app_list',
  // The Applications drill-in's per-registration status read (D.6, WI-1057/1058).
  'app.status': 'app_status',
  // The application detail's own log streams (D.6, WI-1063): one operation per ask,
  // followed through the existing operations store.
  'app.logs': 'op_start_app_logs',
  // The application detail's own managed forward (D.6, WI-1068): one operation per ask,
  // followed through the existing operations store; the browser-on-ready choice opens
  // natively in the command, never from the page.
  'app.open': 'op_start_app_open',
  // Register: review a change on the selected target; local Generate has its own consent.
  'app.add': 'op_start_app_add_prepare',
  // Registration detail: the reviewed set is held natively until destructive confirmation.
  'app.remove': 'op_start_app_remove_prepare',
  // One workload or all workloads of the selected registration; confirmation starts the roll.
  'app.restart': 'op_start_app_restart_prepare',
  'app.rotate_credentials': 'op_start_app_rotate_credentials_prepare',
  // The review names either the registration's Git revision or one workload's pinned image.
  'app.rollback': 'op_start_app_rollback_prepare',
  // Review the selected workload's pin before releasing it.
  'app.unpin': 'op_start_app_unpin_prepare',
  // Validate manifest… from Targets or Applications checks a local folder or file.
  'app.validate': 'app_validate',
  // Scaffold project… holds a local Create or Replace plan for separate confirmation.
  'app.scaffold': 'scaffold_prepare',
  // The Approvals tab's MigrationPlans list read (D.7, WI-1180) and guarded native approval
  // prepare (D.7, WI-1185/WI-1186, confirmed via OS gesture).
  'migration.list': 'migration_plans',
  'migration.show': 'migration_plan',
  'migration.approve': 'op_start_migration_approve_prepare',
  'migration.reject': 'op_start_migration_reject_prepare',
  // Data › Shared databases (D.8a, WI-1194).
  'db.list': 'data_db_list',
  'db.status': 'data_db_status',
  'db.create': 'op_start_db_create_prepare',
  'db.remove': 'op_start_db_remove_prepare',
  // Data › Shared volumes (D.8b, WI-1195).
  'volume.list': 'data_volume_list',
  'volume.status': 'data_volume_status',
  'volume.create': 'op_start_volume_create_prepare',
  'volume.remove': 'op_start_volume_remove_prepare',
  // Data › Sealed secrets (D.8c, WI-1196).
  'secret.list': 'data_secret_list',
  'secret.seal': 'op_start_secret_seal_prepare',
  'secret.remove': 'op_start_secret_remove_prepare',
  // Data › Source credentials (D.8d, WI-1197).
  'repo.creds.list': 'data_repo_creds_list',
  'repo.creds.show': 'data_repo_creds_show',
  'repo.creds.add': 'op_start_repo_creds_add_prepare',
  'repo.creds.rotate': 'op_start_repo_creds_rotate_prepare',
  'repo.creds.remove': 'op_start_repo_creds_remove_prepare',
  // Networking (D.9, WI-1200).
  'target.ip': 'network_ip',
  'target.domain.list': 'network_domains_list',
  'target.domain.add': 'op_start_domain_add_prepare',
  'target.domain.remove': 'op_start_domain_remove_prepare',
  'target.cert.import': 'op_start_cert_import_prepare',
  'target.firewall.cloudflare_origin': 'op_start_firewall_toggle_prepare',
  'platform.egress.show': 'network_egress_show',
  'platform.egress.set': 'op_start_egress_set_prepare',
  'platform.autoscale.set': 'op_start_platform_autoscale_set_prepare',
  'platform.env.set': 'op_start_platform_env_set_prepare',
  'platform.freeze': 'op_start_platform_freeze_prepare',
  'platform.rescue': 'op_start_platform_rescue_prepare',
  'platform.unfreeze': 'op_start_platform_unfreeze_prepare',
  'platform.upgrade': 'op_start_platform_upgrade_prepare',
  // Backups, export, and restore (D.11, WI-1207).
  'backup.status': 'backup_status',
  'backup.list': 'op_start_backup_list',
  'backup.show': 'op_start_backup_show',
  'backup.enable': 'op_start_backup_enable_prepare',
  'backup.disable': 'op_start_backup_disable_prepare',
  'backup.set': 'op_start_backup_set_prepare',
  'backup.run': 'op_start_backup_run_prepare',
  'backup.create': 'op_start_backup_create_prepare',
  'backup.prune': 'op_start_backup_prune_prepare',
  'backup.check': 'op_start_backup_check_prepare',
  'backup.unlock': 'op_start_backup_unlock_prepare',
  'backup.export': 'op_start_backup_export_prepare',
  'backup.restore': 'op_start_backup_restore_prepare',
  // Cluster & node lifecycle (D.12, WI-440).
  'lifecycle.up': 'op_start_lifecycle_up_prepare',
  'lifecycle.apply': 'op_start_lifecycle_apply_prepare',
  'lifecycle.destroy': 'op_start_lifecycle_destroy_prepare',
  'lifecycle.import': 'op_start_lifecycle_import_prepare',
  'lifecycle.cluster_bootstrap': 'op_start_lifecycle_bootstrap_prepare',
  'lifecycle.kubeconfig': 'op_start_lifecycle_kubeconfig',
  'lifecycle.argocd_password': 'op_start_lifecycle_argocd_creds',
  'lifecycle.open_argocd': 'op_start_lifecycle_open_argocd',
  'node.prep': 'op_start_node_prep_prepare',
};

/**
 * Slices whose every leaf is covered: coverage.test.ts fails on a leaf still planned in one.
 * D.3: the target commands, doctor and whoami.
 * D.4a: the target-store lock (the Security page, Settings › Lock, the lock screen's field).
 * D.7: the approvals slice (migration list, reviewed OS-confirmed approve, platform-scope reject).
 * D.8: the data slice (db, volume, secret, repo creds).
 * D.9: the networking slice (ip, domain, cert, firewall, egress).
 * D.10: the platform slice (upgrade, recheck, freeze, unfreeze, rescue, autoscale, env).
 * D.11: the backups slice (backup status/list/show/enable/disable/set/run/create/prune/check/unlock, export, restore).
 * D.12: the lifecycle slice (up, apply, destroy, import, cluster-bootstrap, kubeconfig, argocd-password, open argocd, node prep).
 */
export const CLOSED_SLICES: readonly string[] = [
  'D.3',
  'D.4a',
  'D.4b',
  'D.7',
  'D.8',
  'D.9',
  'D.10',
  'D.11',
  'D.12',
];
