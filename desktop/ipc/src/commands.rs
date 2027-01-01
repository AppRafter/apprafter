// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One list, three uses: src-tauri/build.rs (the app ACL manifest), the invoke handler's
// registration (checked by src-tauri/tests/ipc_mock.rs) and src/ipc/generated/commands.ts.
// build.rs `include!`s this file at module level (in a function body `include!` takes an
// expression, not items): plain items only — no `//!`, no `use`, no `crate::`/`super::`
// paths. lib.rs's tests include it the same way.

/// Every command the shell registers.
pub const COMMANDS: &[&str] = &[
    "app_info",
    "settings_get",
    "settings_set",
    "lock_status",
    "lock_now",
    "unlock",
    "unlock_with_password",
    "activity",
    "quit",
    "op_list",
    "op_subscribe",
    "op_unsubscribe",
    "op_cancel",
    "op_discard",
    "op_execute",
    "window_ready",
    "theme_apply",
    // D.3: targets, doctor, whoami (overview §3.12.1).
    "target_list",
    "target_show",
    "ssh_key_candidates",
    "ssh_key_inspect",
    "toolchain_status",
    "whoami",
    "op_start_verify_token",
    "op_start_machine_catalogue",
    "op_start_region_latencies",
    "op_start_doctor",
    "op_start_whoami",
    "op_plan_target_add",
    "op_plan_target_renew",
    "op_plan_target_use",
    "op_plan_target_rename",
    "op_plan_target_remove",
    "op_plan_target_machine",
    "target_draft_discard",
    // D.4a: the Security page (overview §3.14; WI-476).
    "lock_info",
    "op_plan_lock_on",
    "op_confirm_recovery_key",
    "copy_recovery_key",
    "op_recovery_key_saved",
    "op_plan_lock_finish",
    "op_plan_lock_off",
    // D.4b-g1b (WI-509): remove a way to open secrets.
    "op_plan_slot_remove",
    // D.4b-g2b (WI-511): Protect ways in and adding a way to open secrets.
    "lock_on_ways",
    "op_plan_slot_add",
    "op_slot_material",
    // D.4b-g3b (WI-513): key change (rekey, new recovery key, and finishing interrupted changes).
    "op_plan_rekey",
    "op_plan_recovery",
    "op_key_change_open",
    "op_key_change_answer",
    // D.5: live reads, node status, notifier and inbox (overview §4.12; WI-813).
    "cluster_status",
    "cluster_top",
    "platform_show",
    // D.6 (WI-1053): the Applications tab's read-only list, over the same
    // live-read path — named target, page-owned id, reservation at dispatch.
    "app_list",
    // D.6 (WI-1057): one exact named registration's status (an optional
    // workload pick beside it), over the same live-read path — the
    // selectors ride the arguments and are reserved with the id.
    "app_status",
    // D.6 (WI-1081): the Add wizard's one local source inspection — the
    // chosen folder (and its optional remote) over the same live-read
    // path: page-owned id, reservation at dispatch, Git and manifest
    // answers side by side, never a cluster question.
    "add_source_inspect",
    // D.6 (WI-1163): the Add form's two best-effort TARGET hints — the
    // PlatformStack's default environment and the existing namespace
    // names — one named-target read over the same live-read path:
    // page-owned id, reservation at dispatch. Each half answers its own
    // honest arm (declared/unset/denied/unknown), and an unavailable half
    // never blocks the form: the hints ride beside the prepare, never as
    // its prerequisite.
    "app_add_hints",
    // D.7 (WI-1180): the Approvals tab's read-only MigrationPlans list —
    // EVERY plan in EVERY namespace, every phase, as `migration list`
    // prints them — over the same live-read path: named target, page-owned
    // id, reservation at dispatch. No decision command exists here.
    "migration_plans",
    // D.7 (WI-1180): one exact plan's read-only detail — the exact
    // namespace+name the list row carried, a point GET, never a bare-name
    // search — over the same live-read path. No decision command exists
    // here; approve/reject stay CLI-only in this slice.
    "migration_plan",
    // D.6 (WI-1085): the Add wizard's registration prepare — the exact
    // user-editable form rides the arguments, the native gate refuses a
    // malformed or unsupported one before any Git or cluster action, and
    // the typed answer holds the bounded review the page confirms once by
    // its own op_execute. Never on the locked allowlist: a registration
    // belongs to the unlocked main window, like the reads beside it.
    "op_start_app_add_prepare",
    // D.6 (WI-1099): the Remove confirmation's prepare — the explicitly
    // selected target, the selected row's exact metadata.name, the user's
    // single-vs-group choice and the retention choice ride the arguments, and
    // NOTHING else is accepted (no member array, no UID, no resourceVersion,
    // no finalizers, no patch or path, no finished plan). The typed answer
    // holds the destructive review the page confirms once by its own
    // op_execute — whose gesture asks the OS (or the store's secret) before
    // anything writes. Never on the locked allowlist: a destructive
    // confirmation belongs to the unlocked main window, like the reads
    // beside it.
    "op_start_app_remove_prepare",
    // D.6 (WI-1106): the Restart confirmation's prepare — the explicitly
    // selected target, the selected row's exact metadata.name and the
    // REQUIRED every-vs-one workload choice ride the arguments, and NOTHING
    // else is accepted (no namespace, no manifest, no timestamp, no
    // identities or replica counts; unknown fields refused at the form and
    // at the scope variant, so omitted or foreign data cannot widen a
    // restart). The typed answer holds the BOUNDED review the page confirms
    // once by its own op_execute — a bounded restart replaces pods and
    // loses nothing, so it asks no destructive owner gesture. Never on the
    // locked allowlist: a restart confirmation belongs to the unlocked
    // main window, like the reads beside it.
    "op_start_app_restart_prepare",
    // D.6 / WI-1253: trigger immediate zero-downtime credential rotation.
    "op_start_app_rotate_credentials_prepare",
    // D.6 (WI-1115): the Rollback confirmation's prepare — the explicitly
    // selected target, the selected row's exact metadata.name and the two
    // REQUIRED closed choices (what it covers: registration-vs-one workload;
    // where to: previous-vs-explicit revision/digest) ride the arguments,
    // and NOTHING else is accepted (no namespace, no manager, no manifest,
    // no UID or resourceVersion, no pin reference, no resolved mode; unknown
    // fields refused at the form and at each choice's variant, so omitted or
    // foreign data cannot widen or steer a rollback). The typed answer holds
    // the BOUNDED review the page confirms once by its own op_execute — one
    // conditional patch or one pin apply, so it asks no destructive owner
    // gesture. Never on the locked allowlist: a rollback confirmation
    // belongs to the unlocked main window, like the reads beside it.
    "op_start_app_rollback_prepare",
    // D.6 (WI-1123): the Unpin confirmation's prepare — the explicitly
    // selected target, the selected row's exact metadata.name and the
    // REQUIRED workload the row's drill-in named ride the arguments (a
    // placed sole choice included), and NOTHING else is accepted (no
    // namespace, no manager, no old pin, no annotations, no UID or
    // resourceVersion, no resolved mode; unknown fields refused at the
    // form, an omitted or null child refused, a blank child never a
    // default selection). The typed answer holds the BOUNDED release
    // review the page confirms once by its own op_execute — ONE guarded
    // sparse apply, so it asks no destructive owner gesture — while the
    // measured already-unpinned answer and every typed refusal complete
    // the read holding NOTHING runnable. Never on the locked allowlist: a
    // release confirmation belongs to the unlocked main window, like the
    // reads beside it.
    "op_start_app_unpin_prepare",
    // D.7 (WI-1185): the MigrationPlan approval's prepare — the explicitly
    // selected target and the exact list row's namespace+name ride the
    // arguments (the row's identity whole, never a bare-name search), and
    // NOTHING else is accepted (no spec, no phase, no approvedSpecHash, no
    // UID or resourceVersion, no patch or subresource; unknown fields
    // refused at the form). The typed answer holds the reviewed content —
    // the plan's whole typed detail, the literal-pending phase gate and
    // the holdable identity answered natively — and the held review the
    // page confirms once by its own op_execute: an APPROVAL, so the OS's
    // gesture is asked even when the store's secret is offered. A refusal
    // (a vanished plan, a phase that is not the literal pending one, an
    // unholdable identity) completes the read holding NOTHING runnable.
    // Never on the locked allowlist: an approval belongs to the unlocked
    // main window, like the reads beside it.
    "op_start_migration_approve_prepare",
    // D.7 (WI-1182): platform-scope MigrationPlan rejection prepare — refuses
    // any non-platform `spec.scope.type` (even inside `apprafter-system`),
    // holds no runnable plan on refusal, and asks OS confirmation before writing.
    "op_start_migration_reject_prepare",
    // D.8a (WI-1194): SharedDatabase reads and bounded create / destructive rm prepares.
    "data_db_list",
    "data_db_status",
    "op_start_db_create_prepare",
    "op_start_db_remove_prepare",
    "data_volume_list",
    "data_volume_status",
    "op_start_volume_create_prepare",
    "op_start_volume_remove_prepare",
    "data_secret_list",
    "op_start_secret_seal_prepare",
    "op_start_secret_remove_prepare",
    "data_repo_creds_list",
    "data_repo_creds_show",
    "op_start_repo_creds_add_prepare",
    "op_start_repo_creds_rotate_prepare",
    "op_start_repo_creds_remove_prepare",
    // D.9 (WI-1200): Networking reads and mutation prepares (target ip / domain / cert /
    // firewall cloudflare-origin, platform egress show/set).
    "network_ip",
    "network_domains_list",
    "network_egress_show",
    "op_start_domain_add_prepare",
    "op_start_domain_remove_prepare",
    "op_start_cert_import_prepare",
    "op_start_firewall_toggle_prepare",
    "op_start_egress_set_prepare",
    // D.10 (WI-1203): Platform control-plane mutations & upstream recheck.
    "op_start_platform_recheck",
    "op_start_platform_upgrade_prepare",
    "op_start_platform_freeze_prepare",
    "op_start_platform_unfreeze_prepare",
    "op_start_platform_rescue_prepare",
    "op_start_platform_autoscale_set_prepare",
    "op_start_platform_env_set_prepare",
    // D.6 (WI-1131): the Validate door's one local read — the explicitly
    // selected folder or `.cue` file over the same live-read path as the
    // Add-source inspection beside it: page-owned id, reservation at
    // dispatch, the selection's typed verdict whole (scope and roster beside
    // the exact findings), never a target, a kubeconfig, a runner flag or a
    // cluster question, and nothing written outside the shell's own scratch.
    // Never on the locked allowlist: a validation belongs to the unlocked
    // main window, like the reads beside it.
    "app_validate",
    // D.6 (WI-1089): the Add wizard's LOCAL Generate surface — the ONE shared
    // runtime detection of the chosen folder beside the shared registry's
    // closed choices (`add_scaffold_suggest`), and the local manifest
    // preparation that holds the reviewed Generate plan (`add_scaffold_prepare`,
    // its `plan.view.opId` the only way anything is written, through the
    // existing op_execute). Both answer about a folder, never a cluster, and
    // are separate from the application's registration prepare above. Never
    // on the locked allowlist: local consent belongs to the unlocked main
    // window, like every command beside it.
    "add_scaffold_suggest",
    "add_scaffold_prepare",
    // D.6 (WI-1134): the STANDALONE scaffold's one prepare — the explicitly
    // chosen folder, the closed Create/Replace intent and the runtime/name/
    // namespace/needs choices ride the arguments, and the typed answer holds
    // the BOUNDED review the page confirms once by its own op_execute (the
    // standalone result or partial outcome is preserved there) — the desktop
    // twin of `apprafter app scaffold`, independent of any registration and
    // of the Add wizard's own LOCAL Generate surface above, which gains
    // nothing from it. Never on the locked allowlist: local consent belongs
    // to the unlocked main window, like every command beside it.
    "scaffold_prepare",
    "read_cancel",
    "op_start_node_status",
    // D.6 (WI-1065): the application-logs operation over the existing
    // operation lifecycle (op_subscribe/op_cancel on the answer's OpId) —
    // the named target and the exact registration ride the arguments.
    // Never on the locked allowlist: a log stream belongs to the unlocked
    // window, like the node read beside it.
    "op_start_app_logs",
    // D.6 (WI-1070): the application-open operation — a real `kubectl
    // port-forward` over the same existing operation lifecycle, fence and
    // cancel rules as the logs operation beside it, its typed readiness
    // fact (`OpenReady`) crossing as an operation event. The named target,
    // the exact registration and the port overrides ride the arguments;
    // the optional unhealthy acknowledgment carries the facts a previous
    // screen showed, which Core re-checks against its own fresh read.
    // Never on the locked allowlist: a forward belongs to the unlocked
    // window, and no URL crosses IPC in either direction.
    "op_start_app_open",
    "notifier_info",
    "notifier_set_target",
    "inbox_list",
    "inbox_mark",
    "inbox_mark_all_read",
    // The tray (WI-951): the cached read and the first-close notice's
    // reply (handlers in src-tauri/src/tray_commands.rs). Both answer
    // while locked: the read is cache-only and the reply reports the
    // flow's own truth; the gate still refuses every other command it
    // refused before.
    "tray_info",
    "tray_notice_reply",
    // The mounted Notice consumer's readiness handshake (WI-953): the
    // native shell mints the ONE current registration, ready announces
    // the mounted/listening/renderable consumer, revoke retires the
    // episode. All three are MAIN-only, answered while locked (the host
    // lives outside the lock gate) and refuse stale or foreign ids
    // fail-closed with codeless safe words.
    "tray_notice_prepare",
    "tray_notice_ready",
    "tray_notice_revoke",
    // The foreground notification-authorization pair (WI-993): the honest
    // non-prompting read and the one explicit in-app ask, both MAIN-only
    // and answered to the UNLOCKED window only — never on the locked
    // allowlist: the ask belongs to an unlocked, visible main window with
    // the current `osNotify` preference on, and the read serves that same
    // mounted UI.
    "notice_permission_read",
    "notice_permission_request",
    // The first-unlock introduction's once-per-installation offer
    // (WI-997): whether the introduction is still due, marking it when it
    // was not — the native, per-installation record that keeps the
    // first-unlock introduction one-time across restarts. MAIN-only,
    // unlocked-only like the pair above (the offer belongs to the same
    // mounted, unlocked window), never on the locked allowlist.
    "notice_permission_introduction_take",
    // D.11 (WI-1207): Backups, export, and restore — all unlocked-only.
    "backup_status",
    "op_start_backup_list",
    "op_start_backup_show",
    "op_start_backup_enable_prepare",
    "op_start_backup_disable_prepare",
    "op_start_backup_set_prepare",
    "op_start_backup_run_prepare",
    "op_start_backup_create_prepare",
    "op_start_backup_export_prepare",
    "op_start_backup_check_prepare",
    "op_start_backup_unlock_prepare",
    "op_start_backup_prune_prepare",
    "op_start_backup_restore_prepare",
    // D.12 (WI-440): Cluster & node lifecycle — all unlocked-only.
    "target_access_status",
    "op_start_lifecycle_up_prepare",
    "op_start_lifecycle_apply_prepare",
    "op_start_lifecycle_destroy_prepare",
    "op_start_lifecycle_import_prepare",
    "op_start_lifecycle_bootstrap_prepare",
    "op_start_lifecycle_kubeconfig",
    "op_start_lifecycle_argocd_creds",
    "op_start_lifecycle_open_argocd",
    "op_start_node_prep_prepare",
    "clear_secret_clipboard",
    "update_check",
    "update_install",
];

/// What a locked app still answers; everything else is `apprafter::desktop::locked`.
/// `settings_get` stays readable and `theme_apply` applies, so the lock screen renders in the
/// chosen theme, `unlock_with_password` is the lock screen's own password field (where the OS
/// cannot prompt, `AuthInfo.passwordField`), and `window_ready` shows the window, created
/// hidden, once the lock screen has painted. The tray's read answers the cache only and the
/// notice reply answers truthfully whatever the flow's state is, so both answer locked too:
/// the first-close notice belongs to the window, not to the unlock. The readiness handshake
/// (WI-953) answers locked as well: the TrayHost that owns it lives outside the lock gate.
pub const ALLOWED_WHILE_LOCKED: &[&str] = &[
    "app_info",
    "settings_get",
    "lock_status",
    "unlock",
    "unlock_with_password",
    "quit",
    "window_ready",
    "theme_apply",
    "tray_info",
    "tray_notice_reply",
    "tray_notice_prepare",
    "tray_notice_ready",
    "tray_notice_revoke",
];
