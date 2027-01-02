// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The commands the webview invokes (`apprafter_desktop_ipc::COMMANDS`; JS argument names are
//! camelCase). Each one is `async` and does its work on the runtime's blocking pool: a
//! synchronous command would run on the main thread, and the work here takes locks, writes
//! files and, for `unlock`, `unlock_with_password` and `op_execute`, waits for an OS prompt or
//! a password check. Every error reaches the webview as a `UiError`; a command that panicked is
//! `apprafter::desktop::internal`.
//!
//! None of them checks the lock: the invoke handler's gate ([`crate::app::builder`]) did,
//! before the command was even parsed.
//!
//! A password from the page is moved into a [`Zeroizing`] string on the command's first line,
//! wiped when dropped, and never logged, printed or kept; so is a Hetzner token
//! (`op_start_verify_token`, `op_plan_target_renew`), moved into a [`SecretString`] there. No
//! command here is traced with its arguments.
//!
//! The D.3 commands (targets, doctor, whoami) are thin wrappers over [`target_ops`], which
//! holds their bodies and their tests.

use std::sync::Arc;

use apprafter_core::apps::add_hints::AddHints;
use apprafter_core::apps::validate::SelectedValidation;
use apprafter_core::apps::{AppListRow, AppListScope, NamedRegistration, UnhealthyAck};
use apprafter_core::backup::BackupStatusReport;
use apprafter_core::data::db::{NamedSharedDatabase, SharedDatabaseRow};
use apprafter_core::data::repo_creds::{NamedSourceCredential, SourceCredentialRow};
use apprafter_core::data::secret::SealedSecretRow;
use apprafter_core::data::volume::{NamedSharedVolume, SharedVolumeRow};
use apprafter_core::lifecycle::ClusterAccessStatus;
use apprafter_core::lock::{PasswordAdvice, RotateKind};
use apprafter_core::migration::{MigrationPlanRow, NamedPlan};
use apprafter_core::networking::{EgressStatus, NetworkingDomainsReport, TargetPublicIpReport};
use apprafter_core::platform::PlatformReport;
use apprafter_core::secrets::LockSlotKind;
use apprafter_core::session::WhoamiReport;
use apprafter_core::ssh::{SshKeyCandidate, SshKeyInfo};
use apprafter_core::status::StatusReport;
use apprafter_core::target::{TargetListReport, TargetReport};
use apprafter_core::tools::ToolchainReport;
use apprafter_core::top::TopRead;
use apprafter_core::{SecretString, UiError};
use apprafter_desktop_ipc::{
    AddSourceRead, AppAddForm, AppInfo, AppRemoveForm, AppRestartForm, AppRollbackForm,
    AppRotateCredentialsForm, AppUnpinForm, BackupCheckForm, BackupCreateForm, BackupCredsInput,
    BackupDisableForm, BackupEnableForm, BackupExportForm, BackupListForm, BackupPruneForm,
    BackupRestoreForm, BackupRunForm, BackupSetForm, BackupShowForm, BackupUnlockForm,
    CatalogueSourceArg, CertImportForm, DbCreateForm, DbRemoveForm, DomainAddForm,
    DomainRemoveForm, DraftId, EgressSetForm, FirewallToggleForm, InboxId, InboxItem,
    LifecycleApplyForm, LifecycleArgocdCredsForm, LifecycleBootstrapForm, LifecycleDestroyForm,
    LifecycleImportForm, LifecycleKubeconfigForm, LifecycleOpenArgocdForm, LifecycleUpForm,
    LiveRead, LocalScaffoldArgs, LocalScaffoldPlanned, LocalScaffoldSuggestions, LockOffPlan,
    LockOnPlan, LockOnWayArg, LockOnWays, LockSectionInfo, LockState, MigrationApproveForm,
    MigrationRejectForm, NodePrepForm, NoticePermission, NoticePermissionIntroduction,
    NoticePermissionOutcome, NotifierInfo, OpEvent, OpId, OpSummary, PlanView,
    PlatformAutoscaleSetForm, PlatformEnvSetForm, PlatformFreezeForm, PlatformRecheckArgs,
    PlatformRescueForm, PlatformUnfreezeForm, PlatformUpgradeForm, ReadId, RepoCredsAddForm,
    RepoCredsRemoveForm, RepoCredsRotateForm, RotateAnswered, RotatePlan, RotateQuestionView,
    SecretRemoveForm, SecretSealForm, Settings, SlotAddPlan, StandaloneScaffoldArgs,
    StandaloneScaffoldPlanned, Subscribed, SubscriptionId, TargetAccessForm, TargetAddArgs, Theme,
    TrayInfo, TrayNoticeChoice, TrayNoticeRegistration, VolumeCreateForm, VolumeRemoveForm,
};
use tauri::ipc::Channel;
use tauri::{AppHandle, Runtime, State, Webview, WebviewWindow};
use zeroize::Zeroizing;

use crate::app::{self, Shell};
use crate::errors::{DesktopError, Refusal};
use crate::ops::{panic_message, EventSink};
use crate::{lock_ops, read_commands, target_ops, tray_commands, window};

type ShellState<'a> = State<'a, Arc<Shell>>;

/// Run `work` on the async runtime's blocking pool. Its error is a [`DesktopError`], or a
/// [`Refusal`] carrying what the OS said.
async fn blocking<T: Send + 'static, E: Into<Refusal> + Send + 'static>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, UiError> {
    match tauri::async_runtime::spawn_blocking(work).await {
        Ok(result) => result.map_err(|e| e.into().to_ui()),
        Err(e) => Err(join_error(e).to_ui()),
    }
}

/// [`blocking`], with the shell.
async fn on_shell<T: Send + 'static, E: Into<Refusal> + Send + 'static>(
    shell: &Arc<Shell>,
    work: impl FnOnce(&Arc<Shell>) -> Result<T, E> + Send + 'static,
) -> Result<T, UiError> {
    let shell = Arc::clone(shell);
    blocking(move || work(&shell)).await
}

/// [`on_shell`], its error already a `UiError`: for bodies that must carry an
/// error whole — a live read's exact fence refusal or cancellation (§4.12) —
/// rather than through a [`DesktopError`] variant.
async fn on_shell_ui<T: Send + 'static>(
    shell: &Arc<Shell>,
    work: impl FnOnce(&Arc<Shell>) -> Result<T, UiError> + Send + 'static,
) -> Result<T, UiError> {
    let shell = Arc::clone(shell);
    match tauri::async_runtime::spawn_blocking(move || work(&shell)).await {
        Ok(result) => result,
        Err(e) => Err(join_error(e).to_ui()),
    }
}

/// [`on_shell`] for work that cannot fail.
async fn on_shell_ok<T: Send + 'static>(
    shell: &Arc<Shell>,
    work: impl FnOnce(&Arc<Shell>) -> T + Send + 'static,
) -> Result<T, UiError> {
    on_shell(shell, move |shell| Ok::<_, DesktopError>(work(shell))).await
}

/// A blocking task that never returned: it panicked (the message says how) or was cancelled.
fn join_error(e: tauri::Error) -> DesktopError {
    match e {
        tauri::Error::JoinError(join) if join.is_panic() => DesktopError::Internal(format!(
            "the command panicked: {}",
            panic_message(&*join.into_panic())
        )),
        other => DesktopError::Internal(format!("the command did not finish: {other}")),
    }
}

/// An operation's events to one page, through the channel the page passed.
struct ChannelSink {
    channel: Channel<OpEvent>,
    webview: String,
}

impl ChannelSink {
    fn new<R: Runtime>(channel: Channel<OpEvent>, webview: &Webview<R>) -> Arc<Self> {
        Arc::new(Self {
            channel,
            webview: webview.label().to_string(),
        })
    }
}

impl EventSink for ChannelSink {
    /// `false` once the page cannot be reached.
    fn send(&self, event: &OpEvent) -> bool {
        self.channel.send(event.clone()).is_ok()
    }

    fn webview(&self) -> &str {
        &self.webview
    }
}

#[tauri::command]
pub async fn app_info(shell: ShellState<'_>) -> Result<AppInfo, UiError> {
    on_shell_ok(&shell, |shell| shell.app_info()).await
}

#[tauri::command]
pub async fn settings_get(shell: ShellState<'_>) -> Result<Settings, UiError> {
    on_shell_ok(&shell, |shell| shell.settings.get()).await
}

/// Save and apply; the settings now in use. Switching the lock on with nothing to verify
/// the owner is `apprafter::desktop::auth_unavailable`.
#[tauri::command]
pub async fn settings_set(shell: ShellState<'_>, settings: Settings) -> Result<Settings, UiError> {
    on_shell(&shell, move |shell| shell.set_settings(settings)).await
}

#[tauri::command]
pub async fn lock_status(shell: ShellState<'_>) -> Result<LockState, UiError> {
    on_shell_ok(&shell, |shell| shell.lock.state()).await
}

/// Lock now; the resulting state, which is unlocked when the lock is not in effect.
#[tauri::command]
pub async fn lock_now(shell: ShellState<'_>) -> Result<LockState, UiError> {
    on_shell_ok(&shell, |shell| shell.lock_now()).await
}

/// Ask the OS for the owner (the prompt may stay open for minutes) and unlock; the resulting
/// state.
#[tauri::command]
pub async fn unlock(shell: ShellState<'_>) -> Result<LockState, UiError> {
    on_shell(&shell, |shell| shell.unlock()).await
}

/// Unlock with the password from the lock screen's own field, which the page shows where the
/// OS cannot prompt (`AuthInfo.passwordField`, Linux's PAM path; where the OS prompts itself the
/// answer is `auth_unavailable` with `use_system_prompt`); the resulting state. As `unlock`: one
/// check at a time (`auth_busy`), and a lock while it runs refuses its yes. A refusal may carry
/// what the OS said as `fields.messages`.
#[tauri::command]
pub async fn unlock_with_password(
    shell: ShellState<'_>,
    password: String,
) -> Result<LockState, UiError> {
    let password = Zeroizing::new(password);
    on_shell(&shell, move |shell| shell.unlock_with_password(password)).await
}

/// The owner did something: the idle time starts again.
#[tauri::command]
pub async fn activity(shell: ShellState<'_>) -> Result<(), UiError> {
    on_shell_ok(&shell, |shell| {
        shell.lock.activity();
    })
    .await
}

/// Quit: answers once nothing new can start; the app exits when the running operations have
/// stopped (or after `app::STOP_BOUND`).
#[tauri::command]
pub async fn quit<R: Runtime>(app: AppHandle<R>, shell: ShellState<'_>) -> Result<(), UiError> {
    on_shell_ok(&shell, move |shell| {
        app::quit(&app, shell);
    })
    .await
}

/// The running and recently ended operations, the latest started first.
#[tauri::command]
pub async fn op_list(shell: ShellState<'_>) -> Result<Vec<OpSummary>, UiError> {
    on_shell_ok(&shell, |shell| shell.ops.list()).await
}

/// Follow an operation (or a plan): the events so far, and every later one on `on_event`.
#[tauri::command]
pub async fn op_subscribe<R: Runtime>(
    webview: Webview<R>,
    shell: ShellState<'_>,
    op_id: OpId,
    on_event: Channel<OpEvent>,
) -> Result<Subscribed, UiError> {
    let sink = ChannelSink::new(on_event, &webview);
    on_shell(&shell, move |shell| shell.ops.subscribe(op_id, sink)).await
}

/// End one subscription; an operation that has ended or gone is no error.
#[tauri::command]
pub async fn op_unsubscribe(
    shell: ShellState<'_>,
    op_id: OpId,
    subscription: SubscriptionId,
) -> Result<(), UiError> {
    on_shell_ok(&shell, move |shell| {
        shell.ops.unsubscribe(op_id, subscription);
    })
    .await
}

/// Stop an operation, or refuse its open prompt, or drop its plan.
#[tauri::command]
pub async fn op_cancel(shell: ShellState<'_>, op_id: OpId) -> Result<(), UiError> {
    on_shell(&shell, move |shell| shell.ops.cancel(op_id)).await
}

/// Forget an ended operation or a plan.
#[tauri::command]
pub async fn op_discard(shell: ShellState<'_>, op_id: OpId) -> Result<(), UiError> {
    on_shell_ok(&shell, move |shell| {
        shell.ops.discard(op_id);
    })
    .await
}

/// Run a plan, once, `on_event` following it from before the OS prompt (when the plan needs
/// one); the subscription that channel holds, for `op_unsubscribe`.
///
/// A plan that does not run says so twice, and the page shows it once. The command's
/// rejection is authoritative: it is the answer to this call, and it alone says the call
/// failed. The `Failed` event it may also send on `on_event` — the channel this call has just
/// subscribed — carries the same error: it is meant for the pages that subscribed to the plan
/// earlier (through `op_subscribe`), which have no other way to hear it. A page that handles
/// the rejection ignores that event on its own channel. Some refusals are not the plan's end,
/// and send nothing: a busy prompt (`apprafter::desktop::auth_busy`), a failed gesture
/// (`apprafter::desktop::auth_failed`: a wrong password, a finger not recognised, or the
/// back-off, which says how long it still refuses as `fields.retryInMs`), a gesture asked the
/// way that is not there while the other is (`apprafter::desktop::auth_unavailable` with
/// `no_agent`, `use_password_field` or `use_system_prompt`), and an expired password (`password_expired`, which the
/// owner changes first). The plan then waits for the owner to try again with the same `op_id`,
/// and the channel's subscription has already ended.
///
/// `password`, when the page sends one, is the confirm dialog's own field (shown where the OS
/// cannot prompt, `AuthInfo.passwordField`): a plan that needs the gesture checks it in place of
/// the OS's prompt, and a refusal may carry what the OS said as `fields.messages`. Without it
/// the gesture is the OS's prompt.
#[tauri::command]
pub async fn op_execute<R: Runtime>(
    webview: Webview<R>,
    shell: ShellState<'_>,
    op_id: OpId,
    on_event: Channel<OpEvent>,
    password: Option<String>,
) -> Result<SubscriptionId, UiError> {
    let password = password.map(Zeroizing::new);
    let sink = ChannelSink::new(on_event, &webview);
    on_shell(&shell, move |shell| {
        shell.execute_with(op_id, sink, password)
    })
    .await
}

/// The page has painted: the window, created hidden so it never flashes white, shows. The one
/// command with no blocking work: showing the window is a message to the event loop.
#[tauri::command]
pub async fn window_ready<R: Runtime>(window: WebviewWindow<R>) -> Result<(), UiError> {
    window::reveal(&window)
        .map_err(|e| DesktopError::Internal(format!("the window could not be shown: {e}")).to_ui())
}

/// Give the native window the theme the setting `theme` names ([`crate::theme`]): Light and
/// Dark as they are; System left to the OS on macOS and Windows, and on Linux resolved from the
/// desktop's colour scheme and followed while it stays System. Answered while locked, so the
/// lock screen has its theme too. No blocking work: the theme is a message to the event loop.
#[tauri::command]
pub async fn theme_apply<R: Runtime>(
    window: WebviewWindow<R>,
    shell: ShellState<'_>,
    theme: Theme,
) -> Result<(), UiError> {
    shell
        .appearance
        .apply(theme, |native| window.set_theme(native))
        .map_err(|e| {
            DesktopError::Internal(format!("the window theme was not applied: {e}")).to_ui()
        })
}

// D.3: targets, doctor, whoami (overview §3.12.1). Each runs on the blocking pool; a read
// answers with the id of the operation the page follows, a plan with its view.

/// Every target in the store, the unreadable ones listed apart.
#[tauri::command]
pub async fn target_list(shell: ShellState<'_>) -> Result<TargetListReport, UiError> {
    on_shell(&shell, |shell| target_ops::target_list(shell)).await
}

/// One target in full; an unknown name is `apprafter::target::not_found`.
#[tauri::command]
pub async fn target_show(shell: ShellState<'_>, name: String) -> Result<TargetReport, UiError> {
    on_shell(&shell, move |shell| target_ops::target_show(shell, &name)).await
}

/// The public keys under `~/.ssh` the key picker offers.
#[tauri::command]
pub async fn ssh_key_candidates(shell: ShellState<'_>) -> Result<Vec<SshKeyCandidate>, UiError> {
    on_shell(&shell, |shell| target_ops::ssh_key_candidates(shell)).await
}

/// A public key file as the clients show it.
#[tauri::command]
pub async fn ssh_key_inspect(shell: ShellState<'_>, path: String) -> Result<SshKeyInfo, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::ssh_key_inspect(shell, &path)
    })
    .await
}

/// Every tool the app runs and where it was looked for (the probes bounded by the core).
#[tauri::command]
pub async fn toolchain_status(shell: ShellState<'_>) -> Result<ToolchainReport, UiError> {
    on_shell(&shell, |shell| target_ops::toolchain_status(shell)).await
}

/// Who the app acts as and the CLI's default target, without a ping (`op_start_whoami` pings).
#[tauri::command]
pub async fn whoami(shell: ShellState<'_>) -> Result<WhoamiReport, UiError> {
    on_shell(&shell, |shell| target_ops::whoami(shell)).await
}

/// Verify a provider token (a read the page follows): the result names a draft, never the
/// token, which crosses IPC this once and is wiped when its draft goes.
#[tauri::command]
pub async fn op_start_verify_token(
    shell: ShellState<'_>,
    provider: String,
    token: String,
) -> Result<OpId, UiError> {
    let token = SecretString::from(Zeroizing::new(token));
    on_shell(&shell, move |shell| {
        target_ops::start_verify_token(shell, provider, token)
    })
    .await
}

/// Read the regions and machines a picker offers, with a draft's token or a stored target's.
#[tauri::command]
pub async fn op_start_machine_catalogue(
    shell: ShellState<'_>,
    source: CatalogueSourceArg,
) -> Result<OpId, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::start_machine_catalogue(shell, source)
    })
    .await
}

/// Measure how far each region is from this computer.
#[tauri::command]
pub async fn op_start_region_latencies(
    shell: ShellState<'_>,
    regions: Vec<String>,
) -> Result<OpId, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::start_region_latencies(shell, regions)
    })
    .await
}

/// Run doctor on the target called `target`.
#[tauri::command]
pub async fn op_start_doctor(
    shell: ShellState<'_>,
    target: String,
    no_ping: Option<bool>,
) -> Result<OpId, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::start_doctor(shell, target, no_ping.unwrap_or(false))
    })
    .await
}

/// whoami with a ping of the CLI default's stored token.
#[tauri::command]
pub async fn op_start_whoami(shell: ShellState<'_>) -> Result<OpId, UiError> {
    on_shell(&shell, |shell| target_ops::start_whoami(shell)).await
}

/// Plan adding a target with a verified token's draft (Bounded); the plan takes the draft.
#[tauri::command]
pub async fn op_plan_target_add(
    shell: ShellState<'_>,
    args: TargetAddArgs,
) -> Result<PlanView, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::plan_target_add(shell, args)
    })
    .await
}

/// Plan renewing `name` (Bounded): a new token, a new SSH key path, or both. With no token the
/// key alone changes and the credentials are kept; a new token is checked with the provider
/// when the plan runs, and only then saved.
#[tauri::command]
pub async fn op_plan_target_renew(
    shell: ShellState<'_>,
    name: String,
    token: Option<String>,
    ssh_key: Option<String>,
) -> Result<PlanView, UiError> {
    let token = token.map(|t| SecretString::from(Zeroizing::new(t)));
    on_shell(&shell, move |shell| {
        target_ops::plan_target_renew(shell, &name, token, ssh_key)
    })
    .await
}

/// Plan making `name` the CLI's default (Reversible: the page runs it at once).
#[tauri::command]
pub async fn op_plan_target_use(shell: ShellState<'_>, name: String) -> Result<PlanView, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::plan_target_use(shell, &name)
    })
    .await
}

/// Plan renaming `from` to `to` (Bounded).
#[tauri::command]
pub async fn op_plan_target_rename(
    shell: ShellState<'_>,
    from: String,
    to: String,
) -> Result<PlanView, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::plan_target_rename(shell, &from, &to)
    })
    .await
}

/// Plan removing `name` from this computer (Destructive: the gesture runs inside `op_execute`).
#[tauri::command]
pub async fn op_plan_target_remove(
    shell: ShellState<'_>,
    name: String,
) -> Result<PlanView, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::plan_target_remove(shell, &name)
    })
    .await
}

/// Plan changing the machine of `name` (Bounded); a provisioned target is refused.
#[tauri::command]
pub async fn op_plan_target_machine(
    shell: ShellState<'_>,
    name: String,
    sku: String,
    region: Option<String>,
) -> Result<PlanView, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::plan_target_machine(shell, &name, sku, region)
    })
    .await
}

/// The add wizard closed: its draft goes. An unknown draft is no error.
#[tauri::command]
pub async fn target_draft_discard(shell: ShellState<'_>, draft_id: DraftId) -> Result<(), UiError> {
    on_shell_ok(&shell, move |shell| {
        target_ops::draft_discard(shell, draft_id)
    })
    .await
}

// D.4a: the Security page (overview §3.14). Each on the blocking pool: a key derivation (about
// 0.7 s, 256 MiB) and the limit rows' 2 s agent ask never run on the main thread. Every secret
// is moved into a `SecretString` on the command's first line.

/// Where the store keeps its secrets, its slots and this computer's limits, and the app's own
/// protections; the store is re-read first.
#[tauri::command]
pub async fn lock_info(shell: ShellState<'_>) -> Result<LockSectionInfo, UiError> {
    on_shell(&shell, |shell| lock_ops::lock_info(shell)).await
}

/// Plan Protect (Bounded): what `How it opens` offers before anything is asked (D.4b §7.2).
#[tauri::command]
pub async fn lock_on_ways(shell: ShellState<'_>) -> Result<LockOnWays, UiError> {
    on_shell(&shell, |shell| lock_ops::lock_on_ways(shell)).await
}

/// Plan Protect (Bounded): the chosen way's secret checked (O2 / B55–B56), a new recovery key
/// made; both stay in Rust, the key shown once.
#[tauri::command]
pub async fn op_plan_lock_on(
    shell: ShellState<'_>,
    way: LockOnWayArg,
    secret: String,
    timeout_minutes: Option<u32>,
) -> Result<LockOnPlan, UiError> {
    let secret = SecretString::from(Zeroizing::new(secret));
    on_shell(&shell, move |shell| {
        lock_ops::plan_lock_on(shell, way, secret, timeout_minutes)
    })
    .await
}

/// The recovery key typed back in full for plan `op_id` (T25): compared in Rust.
#[tauri::command]
pub async fn op_confirm_recovery_key(
    shell: ShellState<'_>,
    op_id: OpId,
    typed: String,
) -> Result<(), UiError> {
    let typed = SecretString::from(Zeroizing::new(typed));
    on_shell(&shell, move |shell| {
        lock_ops::confirm_recovery_key(shell, op_id, typed)
    })
    .await
}

/// Copy plan `op_id`'s recovery key from Rust (O12), marked to stay out of clipboard history;
/// cleared after 60 s and on every lock and the quit. Refused once the key is saved.
#[tauri::command]
pub async fn copy_recovery_key(shell: ShellState<'_>, op_id: OpId) -> Result<(), UiError> {
    on_shell(&shell, move |shell| {
        lock_ops::copy_recovery_key(shell, op_id)
    })
    .await
}

/// "I saved it" for plan `op_id` (O12): Rust takes its copy of the recovery key off the
/// clipboard, if it is still there, and copies the key no more.
#[tauri::command]
pub async fn op_recovery_key_saved(shell: ShellState<'_>, op_id: OpId) -> Result<(), UiError> {
    on_shell(&shell, move |shell| {
        lock_ops::recovery_key_saved(shell, op_id)
    })
    .await
}

/// Plan finishing an interrupted Protect (Bounded): the lock password and the recovery key each
/// open their own slot first (rule 4).
#[tauri::command]
pub async fn op_plan_lock_finish(
    shell: ShellState<'_>,
    password: String,
    recovery: String,
) -> Result<PlanView, UiError> {
    let password = SecretString::from(Zeroizing::new(password));
    let recovery = SecretString::from(Zeroizing::new(recovery));
    on_shell(&shell, move |shell| {
        lock_ops::plan_lock_finish(shell, password, recovery)
    })
    .await
}

/// Plan Stop protecting (Destructive): its gesture is the store's secret when a vault must
/// open (O11), given to `op_execute` as `password`.
#[tauri::command]
pub async fn op_plan_lock_off(shell: ShellState<'_>) -> Result<LockOffPlan, UiError> {
    on_shell(&shell, lock_ops::plan_lock_off).await
}

/// Plan removing one way to open the store (Destructive; D.4b-g1b): its gesture is a fresh
/// secret of the store (`StoreSecret`), given to `op_execute` as `password`.
#[tauri::command]
pub async fn op_plan_slot_remove(
    shell: ShellState<'_>,
    given: String,
) -> Result<PlanView, UiError> {
    on_shell(&shell, move |shell| {
        lock_ops::plan_slot_remove(shell, given)
    })
    .await
}

/// Plan adding a way to open the locked store (`password` or `os_password`; Bounded + `StoreSecret`).
#[tauri::command]
pub async fn op_plan_slot_add(shell: ShellState<'_>, kind: String) -> Result<SlotAddPlan, UiError> {
    let kind = match kind.as_str() {
        "password" => LockSlotKind::Password,
        "os_password" => LockSlotKind::OsPassword,
        "recovery_key" => LockSlotKind::RecoveryKey,
        "windows_hello" => LockSlotKind::WindowsHello,
        "touch_id" => LockSlotKind::TouchId,
        _ => LockSlotKind::Unknown,
    };
    on_shell(&shell, move |shell| lock_ops::plan_slot_add(shell, kind)).await
}

/// Supply and check the new way's secret for a pending `op_plan_slot_add` plan.
#[tauri::command]
pub async fn op_slot_material(
    shell: ShellState<'_>,
    op_id: OpId,
    secret: String,
) -> Result<Option<PasswordAdvice>, UiError> {
    let secret = SecretString::from(Zeroizing::new(secret));
    on_shell(&shell, move |shell| {
        lock_ops::slot_material(shell, op_id, secret)
    })
    .await
}

/// Plan `lock rekey` (or finishing an unfinished key change on a `rotating` store).
#[tauri::command]
pub async fn op_plan_rekey(shell: ShellState<'_>) -> Result<RotatePlan, UiError> {
    on_shell(&shell, |shell| {
        lock_ops::plan_key_change(shell, RotateKind::Rekey)
    })
    .await
}

/// Plan `lock recovery` (new recovery key, or finishing an unfinished key change).
#[tauri::command]
pub async fn op_plan_recovery(shell: ShellState<'_>) -> Result<RotatePlan, UiError> {
    on_shell(&shell, |shell| {
        lock_ops::plan_key_change(shell, RotateKind::Recovery)
    })
    .await
}

/// Open a pending key-change plan with a fresh secret of the store (`B60`).
#[tauri::command]
pub async fn op_key_change_open(
    shell: ShellState<'_>,
    op_id: OpId,
    typed: String,
) -> Result<Option<RotateQuestionView>, UiError> {
    let typed = SecretString::from(Zeroizing::new(typed));
    on_shell(&shell, move |shell| {
        lock_ops::key_change_open(shell, op_id, typed)
    })
    .await
}

/// Answer the current question of a pending key-change plan.
#[tauri::command]
pub async fn op_key_change_answer(
    shell: ShellState<'_>,
    op_id: OpId,
    typed: String,
) -> Result<RotateAnswered, UiError> {
    let typed = SecretString::from(Zeroizing::new(typed));
    on_shell(&shell, move |shell| {
        lock_ops::key_change_answer(shell, op_id, typed)
    })
    .await
}

// D.5 live reads (overview §4.12). The page's ownership was reserved at dispatch
// (app.rs, before the async command could be polled); each read claims it, joins the
// shell's ONE registry as the page's foreground interest, and waits on the blocking
// pool. A read that failed to run or was cancelled is the command's error — never a
// fabricated answer (§4.12).

/// One target's whole status read, owned by the page's `readId`.
#[tauri::command]
pub async fn cluster_status(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<StatusReport>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::cluster_status(shell, target, read_id)
    })
    .await
}

/// One target's whole `top` read, owned by the page's `readId`.
#[tauri::command]
pub async fn cluster_top(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<TopRead>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::cluster_top(shell, target, read_id)
    })
    .await
}

/// One target's platform stack read, owned by the page's `readId`.
#[tauri::command]
pub async fn platform_show(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<PlatformReport>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::platform_show(shell, target, read_id)
    })
    .await
}

/// One target's whole `app list` read (D.6, WI-1053; WI-1158), owned by the page's
/// `readId`: the registration rows the named READ scope answers — the AppProject
/// allow-list (`project`, the CLI's `apps` default when omitted), the all-projects
/// drop (`allProjects`) and the managed-label drop (`allManaged`) — whole and in
/// cluster list order, an empty list `[]` never null; a failed read is its
/// Core-classified reach with no report, never an empty table; a cancel is the
/// cancelled error. The selectors are canonicalised Rust-side
/// ([`AppListScope::new`]) and ride the read identity: only an identical scope
/// coalesces, a different scope is a different run. Every selector is optional with
/// the old default — a caller omitting them reads exactly what it always did.
#[tauri::command]
pub async fn app_list(
    shell: ShellState<'_>,
    target: String,
    project: Option<String>,
    all_projects: Option<bool>,
    all_managed: Option<bool>,
    read_id: ReadId,
) -> Result<LiveRead<Vec<AppListRow>>, UiError> {
    let scope = AppListScope::new(
        &project.unwrap_or_default(),
        all_projects.unwrap_or(false),
        all_managed.unwrap_or(false),
    );
    on_shell_ui(&shell, move |shell| {
        read_commands::app_list(shell, target, scope, read_id)
    })
    .await
}

/// One target's status read of one exact named registration (D.6, WI-1057; WI-1158),
/// owned by the page's `readId`: the registration and its optional workload pick
/// select the read under the SAME visibility the row's list was read under — the
/// optional scope selectors (`project`/`allProjects`/`allManaged`, Rust's defaults
/// when omitted, canonicalised Rust-side) ride the identity, the whole typed answer
/// moves back (`Missing` is a reached answer carried as the report); a failed read is
/// its Core-classified reach with no report; a cancel is the cancelled error. A wider
/// read scope never widens a write: the operations keep their own exact checks.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn app_status(
    shell: ShellState<'_>,
    target: String,
    registration: String,
    workload: Option<String>,
    project: Option<String>,
    all_projects: Option<bool>,
    all_managed: Option<bool>,
    read_id: ReadId,
) -> Result<LiveRead<NamedRegistration>, UiError> {
    let scope = AppListScope::new(
        &project.unwrap_or_default(),
        all_projects.unwrap_or(false),
        all_managed.unwrap_or(false),
    );
    on_shell_ui(&shell, move |shell| {
        read_commands::app_status(shell, target, registration, workload, scope, read_id)
    })
    .await
}

/// One target's whole MigrationPlans list read (D.7, WI-1180), owned by the page's
/// `readId`: EVERY plan in EVERY namespace, every phase, in cluster order — the same
/// read `apprafter migration list` prints. An empty list is `[]`, never null; a
/// failed read is its Core-classified reach with no report, never an empty table; a
/// cancel is the cancelled error. Read-only: no decision command exists here.
#[tauri::command]
pub async fn migration_plans(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<Vec<MigrationPlanRow>>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::migration_plans(shell, target, read_id)
    })
    .await
}

/// One target's read-only detail read of ONE exact MigrationPlan (D.7, WI-1180),
/// owned by the page's `readId`: the exact `namespace`+`name` the list row carried
/// ARE the read's identity — a point GET at that address, never a bare-name search.
/// `missing` is a reached answer (the exact get answered and found nothing — a plan
/// pruned between the list and the drill-in), and a found plan's absent fields stay
/// absent; a failed read is its Core-classified reach with no report; a cancel is
/// the cancelled error. Read-only: approve/reject stay CLI-only in this slice.
#[tauri::command]
pub async fn migration_plan(
    shell: ShellState<'_>,
    target: String,
    namespace: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedPlan>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::migration_plan(shell, target, namespace, name, read_id)
    })
    .await
}

/// SharedDatabases on the named target (across every namespace unless `namespace` is provided).
#[tauri::command]
pub async fn data_db_list(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
    namespace: Option<String>,
) -> Result<LiveRead<Vec<SharedDatabaseRow>>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::data_db_list(shell, target, read_id, namespace)
    })
    .await
}

/// One exact SharedDatabase status by namespace + name (D.8a, WI-1194).
#[tauri::command]
pub async fn data_db_status(
    shell: ShellState<'_>,
    target: String,
    namespace: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedSharedDatabase>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::data_db_status(shell, target, namespace, name, read_id)
    })
    .await
}

/// SharedVolumes on the named target (across every namespace unless `namespace` is provided).
#[tauri::command]
pub async fn data_volume_list(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
    namespace: Option<String>,
) -> Result<LiveRead<Vec<SharedVolumeRow>>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::data_volume_list(shell, target, read_id, namespace)
    })
    .await
}

/// One exact SharedVolume status by namespace + name (D.8b, WI-1195).
#[tauri::command]
pub async fn data_volume_status(
    shell: ShellState<'_>,
    target: String,
    namespace: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedSharedVolume>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::data_volume_status(shell, target, namespace, name, read_id)
    })
    .await
}

/// SealedSecrets visible on the named target (across every namespace unless `namespace` is set).
#[tauri::command]
pub async fn data_secret_list(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
    namespace: Option<String>,
) -> Result<LiveRead<Vec<SealedSecretRow>>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::data_secret_list(shell, target, read_id, namespace)
    })
    .await
}

/// All SourceCredentials in `apprafter-system` (D.8d, WI-1197).
#[tauri::command]
pub async fn data_repo_creds_list(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<Vec<SourceCredentialRow>>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::data_repo_creds_list(shell, target, read_id)
    })
    .await
}

/// One exact SourceCredential status detail in `apprafter-system` (D.8d, WI-1197).
#[tauri::command]
pub async fn data_repo_creds_show(
    shell: ShellState<'_>,
    target: String,
    name: String,
    read_id: ReadId,
) -> Result<LiveRead<NamedSourceCredential>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::data_repo_creds_show(shell, target, name, read_id)
    })
    .await
}

/// Target public IPv4/IPv6 + local Cloudflare-origin posture (`target ip`, D.9 / WI-1200).
#[tauri::command]
pub async fn network_ip(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<TargetPublicIpReport, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::network_ip(shell, target, read_id)
    })
    .await
}

/// Allowed domains, imported certificates, and firewall posture (`target domain list`, D.9 / WI-1200).
#[tauri::command]
pub async fn network_domains_list(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<NetworkingDomainsReport>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::network_domains_list(shell, target, read_id)
    })
    .await
}

/// Platform egress profile + Git-ownership detection (`platform egress show`, D.9 / WI-1200).
#[tauri::command]
pub async fn network_egress_show(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<EgressStatus>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::network_egress_show(shell, target, read_id)
    })
    .await
}

/// Backup status, schedule, jobs, runner stats, and conditions (`backup status`, D.11 / WI-1207).
#[tauri::command]
pub async fn backup_status(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<LiveRead<BackupStatusReport>, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::backup_status(shell, target, read_id)
    })
    .await
}

/// The Add wizard's one local source inspection (D.6, WI-1081), owned by the
/// page's `readId`: the chosen folder and its optional remote select the read,
/// the two halves move back separately (Git beside manifest; an unrunnable
/// half beside a run one). A cancelled or closed read is the command's error —
/// never half an answer; no cluster is asked and no reach is reported.
#[tauri::command]
pub async fn add_source_inspect(
    shell: ShellState<'_>,
    path: String,
    remote: Option<String>,
    read_id: ReadId,
) -> Result<AddSourceRead, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::add_source_inspect(shell, path, remote, read_id)
    })
    .await
}

/// The Validate door's one local read (D.6, WI-1131), owned by the page's
/// `readId`: the explicitly selected folder or `.cue` file selects the read,
/// the typed verdict moves back whole (scope and roster beside the exact
/// findings). A cancelled or closed read is the command's error — never a
/// verdict; a missing `cue` is the established UiError with its install
/// hint; no cluster is asked and nothing is written outside the shell's own
/// scratch.
#[tauri::command]
pub async fn app_validate(
    shell: ShellState<'_>,
    path: String,
    read_id: ReadId,
) -> Result<SelectedValidation, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::app_validate(shell, path, read_id)
    })
    .await
}

/// The Add form's one target-hints read (D.6, WI-1163), owned by the page's
/// `readId`: the named target selects the read, the typed answer moves back
/// whole — each half its own honest arm (declared/unset/denied/unknown), an
/// unavailable half part of the answer and never the command's error. The
/// hints ride beside the Add prepare — the form edits freely with no hints
/// at all, and nothing here is a prerequisite of registering.
#[tauri::command]
pub async fn app_add_hints(
    shell: ShellState<'_>,
    target: String,
    read_id: ReadId,
) -> Result<AddHints, UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::app_add_hints(shell, target, read_id)
    })
    .await
}

/// Cancel one of the page's own reads by its id; an ended or unknown id is no error.
#[tauri::command]
pub async fn read_cancel(shell: ShellState<'_>, read_id: ReadId) -> Result<(), UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::read_cancel(shell, read_id)
    })
    .await
}

// D.5 node, notifier and inbox (overview §4.12, §4.6). The node read is the existing
// operation lifecycle (op_subscribe/op_cancel); its admission ticket was captured
// before the operation existed and is rechecked by its executor. The notifier's and
// inbox's answers come from the one exclusive service the runtime opened; each real
// mutation tells the page through its payloadless hint, outside every guard.

/// `node status` on one named target; the page follows the answer's OpId. The
/// wrapper is SYNCHRONOUS (WI-813 correction pass): the admission ticket is
/// captured and the operation registered in this one synchronous call — no async
/// gap between capture and registration — while the executor keeps the async
/// operation lifecycle and the existing OpId/Outcome API.
#[tauri::command]
pub fn op_start_node_status(shell: ShellState<'_>, target: String) -> Result<OpId, UiError> {
    target_ops::start_node_status(&shell, target)
}

/// Stream one exact named registration's logs on one named target (D.6,
/// WI-1065); the page follows the answer's OpId (`op_subscribe`) and stops it
/// (`op_cancel` — the stop ends the operation cancelled). SYNCHRONOUS, the same
/// one-step capture-and-registration as [`op_start_node_status`]: the foreground
/// admission ticket is captured here and rechecked by the executor, which then
/// resolves the named target and runs Core's own `ClusterAccess::app_logs` —
/// the streamed child's bytes relayed per stream through the operation's one
/// reporter, its typed end whole in the finished outcome (a refused start is a
/// typed answer, a nonzero exit stays that value and is warned once, and Core's
/// kubeconfig copy dies with the operation). Unlocked main window only: the gate
/// refuses it locked, and the capability (`main.json5`) authorizes exactly the
/// MAIN window.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn op_start_app_logs(
    shell: ShellState<'_>,
    target: String,
    registration: String,
    workload: Option<String>,
    pod: Option<String>,
    follow: bool,
    tail: i64,
    container: Option<String>,
) -> Result<OpId, UiError> {
    target_ops::start_app_logs(
        &shell,
        target,
        registration,
        workload,
        pod,
        follow,
        tail,
        container,
    )
}

/// Open (forward) one exact named registration on one named target (D.6,
/// WI-1070); the page follows the answer's OpId (`op_subscribe`) and stops it
/// (`op_cancel` — the stop kills the child's whole tree and ends the operation
/// cancelled). SYNCHRONOUS, the same one-step capture-and-registration as
/// [`op_start_app_logs`]: the foreground admission ticket is captured here and
/// rechecked by the executor, which then resolves the named target and runs
/// Core's own `ClusterAccess::app_open` — the child's pipes relayed per stream
/// through the operation's one reporter, its ONE readiness fact crossing typed
/// (`OpEvent::Ready`, the numeric loopback port Core actually bound) only
/// while this operation's ticket stands and its cancel has not tripped, and
/// its typed end whole in the terminal event. `containerPort` and `localPort`
/// are the page's overrides, `ack` the unhealthy facts a screen showed (Core
/// re-checks them against its own fresh read).
///
/// `openBrowser` is the browser-on-ready choice (WI-1070): omitted or `false`
/// is forward only — the typed ready fact crosses and nothing is ever
/// opened; an explicit `true` has the ONE admitted ready fact open exactly
/// `http://localhost:<its validated numeric port>` once, through the native
/// opener plugin called from Rust (no webview URL argument — the capability's
/// `opener` scope stays exactly as pinned — and no URL crosses IPC in either
/// direction). A failed launch is one controlled warning; the forward stays
/// alive and ready. A suppressed fact (a second callback, a lock, a stop)
/// never opens anything.
///
/// Unlocked main window only: the gate refuses it locked, and the capability
/// (`main.json5`) authorizes exactly the MAIN window.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn op_start_app_open<R: Runtime>(
    app: AppHandle<R>,
    shell: ShellState<'_>,
    target: String,
    registration: String,
    workload: Option<String>,
    container_port: Option<u16>,
    local_port: Option<u16>,
    ack: Option<UnhealthyAck>,
    open_browser: Option<bool>,
) -> Result<OpId, UiError> {
    // The browser decision lives here, at the IPC boundary: only an explicit
    // `true` builds a launcher, and the launcher is the native opener's own —
    // never a URL the page handed over.
    #[allow(clippy::type_complexity)]
    let launch: Option<std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>> =
        if open_browser == Some(true) {
            Some(std::sync::Arc::new(move |url: &str| {
                crate::app::open_local_url(&app, url)
            }))
        } else {
            None
        };
    target_ops::start_app_open(
        &shell,
        target,
        registration,
        workload,
        container_port,
        local_port,
        ack,
        launch,
    )
}

/// Prepare the Add wizard's registration on one exact named target (D.6,
/// WI-1085); the page follows the answer's OpId (`op_subscribe`) and the typed
/// `AppAddPrepared` it completes with — a held bounded review (`Ready`) the
/// page confirms ONCE by its own `op_execute`, or a typed refusal. The
/// arguments are exactly the form the page fills ([`AppAddForm`]): the selected
/// target, the repository (canonicalised and gated), the revision, the source
/// directory, the logical name, the AppProject, the destination namespace, the
/// optional environment, the coverage gate and the reachability choice
/// (`skipGitCheck`, default false). Nothing else is accepted — no manifest, no
/// plan, no provenance, no Argo name crosses in; the gate refuses a malformed
/// or unsupported form before any Git or cluster action, a skipped
/// reachability check included. SYNCHRONOUS, the same one-step
/// capture-and-registration as [`op_start_app_logs`]: the foreground admission
/// ticket is captured here and rechecked by the executor on both sides of the
/// plan's hold, so a lock or a cancel that lands mid-prepare holds nothing and
/// no late orphan PlanView is ever answered. Unlocked main window only: the
/// gate refuses it locked, and the capability (`main.json5`) authorizes
/// exactly the MAIN window.
#[tauri::command]
pub fn op_start_app_add_prepare(shell: ShellState<'_>, args: AppAddForm) -> Result<OpId, UiError> {
    target_ops::start_app_add_prepare(&shell, args)
}

/// Prepare the Remove confirmation's reviewed removal on one exact named
/// target (D.6, WI-1099); the page follows the answer's OpId (`op_subscribe`)
/// and the typed `AppRemovePrepared` it completes with — a held DESTRUCTIVE
/// review (`Ready`) the page confirms ONCE by its own `op_execute` (the OS —
/// or the store's secret — asked inside it, before anything writes), or the
/// core's typed refusal. The arguments are exactly the four user-facing
/// choices ([`AppRemoveForm`]): the explicitly selected target, the selected
/// row's exact `metadata.name`, the single-vs-group scope and the retention
/// choice (`keepData`, required even for a plain remove). Nothing else is
/// accepted — no group member array, no UID, no resourceVersion, no
/// finalizers, no patch or path, and no finished plan crosses in; the
/// logical group is derived by Core from the row's own label, and the whole
/// validated payload stays in Rust under the held plan's one OpId. The
/// executor runs only the accepted WI-1097 core door over the access the
/// prepare opened; its typed per-member receipts cross whole. SYNCHRONOUS,
/// the same one-step capture-and-registration as [`op_start_app_add_prepare`]:
/// the foreground admission ticket is captured here and rechecked by the
/// executor on both sides of the plan's hold, so a lock or a cancel that
/// lands mid-prepare holds nothing. Unlocked main window only: the gate
/// refuses it locked, and the capability (`main.json5`) authorizes exactly
/// the MAIN window.
#[tauri::command]
pub fn op_start_app_remove_prepare(
    shell: ShellState<'_>,
    args: AppRemoveForm,
) -> Result<OpId, UiError> {
    target_ops::start_app_remove_prepare(&shell, args)
}

/// Prepare the Restart confirmation's bounded review on one exact named
/// target (D.6, WI-1106); the page follows the answer's OpId (`op_subscribe`)
/// and the typed `AppRestartPrepared` it completes with — a held BOUNDED
/// review (`Ready`) the page confirms ONCE by its own `op_execute` (no
/// destructive owner gesture: a restart replaces pods and loses nothing), or
/// the core's typed refusal. The arguments are exactly the three user-facing
/// choices ([`AppRestartForm`]): the explicitly selected target, the selected
/// row's exact `metadata.name`, and the REQUIRED every-vs-one workload choice
/// (`scope`, its closed `{scope:"every"}` / `{scope:"one",workload}` shape).
/// Nothing else is accepted — no namespace, no manifest, no timestamp, no
/// workload identity array, no replica count, and no finished plan crosses
/// in; the workload set is derived by Core from the registration's own
/// `status.resources[]`, and the whole validated payload stays in Rust under
/// the held plan's one OpId. The executor runs only the accepted WI-1105
/// core door over the access the prepare opened; its typed per-workload
/// receipts cross whole, a requested roll beside a refused record and every
/// not-attempted tail visible as the partial change they are. SYNCHRONOUS,
/// the same one-step capture-and-registration as [`op_start_app_add_prepare`]:
/// the foreground admission ticket is captured here and rechecked by the
/// executor on both sides of the plan's hold, so a lock or a cancel that
/// lands mid-prepare holds nothing. Unlocked main window only: the gate
/// refuses it locked, and the capability (`main.json5`) authorizes exactly
/// the MAIN window.
#[tauri::command]
pub fn op_start_app_restart_prepare(
    shell: ShellState<'_>,
    args: AppRestartForm,
) -> Result<OpId, UiError> {
    target_ops::start_app_restart_prepare(&shell, args)
}

#[tauri::command]
pub fn op_start_app_rotate_credentials_prepare(
    shell: ShellState<'_>,
    args: AppRotateCredentialsForm,
) -> Result<OpId, UiError> {
    target_ops::start_app_rotate_credentials_prepare(&shell, args)
}

/// Prepare the Rollback confirmation's bounded review on one exact named
/// target (D.6, WI-1115); the page follows the answer's OpId (`op_subscribe`)
/// and the typed `AppRollbackPrepared` it completes with — a held BOUNDED
/// review (`Ready`) the page confirms ONCE by its own `op_execute` (no
/// destructive owner gesture: a rollback is one conditional patch or one pin
/// apply), or the core's typed refusal. The arguments are exactly the four
/// user-facing choices ([`AppRollbackForm`]): the explicitly selected target,
/// the selected row's exact `metadata.name`, and the two REQUIRED closed
/// choices — what it covers (`scope`, its closed `{scope:"registration"}` /
/// `{scope:"workload",workload}` shape) and where to (`destination`, its
/// closed `{destination:{to:"previous"}}` /
/// `{destination:{to:"explicit",value}}` shape). Nothing else is accepted — no namespace, no manager, no manifest,
/// no UID, no resourceVersion, no pin reference, no resolved mode, and no
/// finished plan crosses in; the destination is judged by the ONE shared
/// classifier and the workload resolved by Core from the registration's own
/// `status.resources[]`, and the whole validated payload stays in Rust under
/// the held plan's one OpId. The executor runs only the accepted WI-1114
/// core door over the access the prepare opened; its typed Git-or-pin
/// receipt crosses whole — a lost reply is the truthful `Unknown`, never a
/// claimed sync. SYNCHRONOUS, the same one-step capture-and-registration as
/// [`op_start_app_add_prepare`]: the foreground admission ticket is captured
/// here and rechecked by the executor on both sides of the plan's hold, so a
/// lock or a cancel that lands mid-prepare holds nothing. Unlocked main
/// window only: the gate refuses it locked, and the capability
/// (`main.json5`) authorizes exactly the MAIN window.
#[tauri::command]
pub fn op_start_app_rollback_prepare(
    shell: ShellState<'_>,
    args: AppRollbackForm,
) -> Result<OpId, UiError> {
    target_ops::start_app_rollback_prepare(&shell, args)
}

/// Prepare the Unpin confirmation's bounded release review on one exact
/// named target (D.6, WI-1123); the page follows the answer's OpId
/// (`op_subscribe`) and the typed `AppUnpinPrepared` it completes with — a
/// held BOUNDED review (`ready`) the page confirms ONCE by its own
/// `op_execute` (no destructive owner gesture: a release is ONE
/// identity-guarded sparse apply), the measured `already_unpinned` no-op, or
/// the core's typed refusal — and only a `ready` answer holds anything
/// runnable. The arguments are exactly the three user-facing choices
/// ([`AppUnpinForm`]): the explicitly selected target, the selected row's
/// exact `metadata.name`, and the REQUIRED workload the row's drill-in named
/// (a placed sole choice included). Nothing else is accepted — no namespace,
/// no manager, no old pin, no annotations, no UID or resourceVersion, and no
/// resolved mode crosses in; an omitted or null workload is a refused
/// argument, a blank one is the core prepare's own typed refusal, and the
/// whole validated payload stays in Rust under the held plan's one OpId.
/// The executor runs only the accepted WI-1121 core door over the access the
/// prepare opened; its typed receipt crosses whole — the release REQUESTED
/// (a lost reply the truthful `unknown`, never claimed pruned or
/// reconciled), the fresh read's measured no-pin, or the stale-review
/// refusal. SYNCHRONOUS, the same one-step capture-and-registration as
/// [`op_start_app_rollback_prepare`]: the foreground admission ticket is
/// captured here and rechecked by the executor on both sides of the plan's
/// hold, so a lock or a cancel that lands mid-prepare holds nothing.
/// Unlocked main window only: the gate refuses it locked, and the
/// capability (`main.json5`) authorizes exactly the MAIN window.
#[tauri::command]
pub fn op_start_app_unpin_prepare(
    shell: ShellState<'_>,
    args: AppUnpinForm,
) -> Result<OpId, UiError> {
    target_ops::start_app_unpin_prepare(&shell, args)
}

/// Prepare the MigrationPlan approval's reviewed content on one exact named
/// target (D.7, WI-1185); the page follows the answer's OpId
/// (`op_subscribe`) and the typed `MigrationApprovePrepared` it completes
/// with — a held BOUNDED review (`ready`, the plan's whole typed detail
/// beside the plan view, whose `gesture` is `os`: THE approval asks the
/// OS, kept even when the store's secret is offered) the page confirms
/// ONCE by its own `op_execute`, or the core's typed refusal (a vanished
/// plan, a phase that is not the literal pending one, an unholdable
/// identity) — and only a `ready` answer holds anything runnable. The
/// arguments are exactly the three user-facing choices
/// ([`MigrationApproveForm`]): the explicitly selected target and the
/// selected row's exact `namespace` + `name`. Nothing else is accepted —
/// no spec, no phase, no approvedSpecHash, no UID or resourceVersion, no
/// patch or subresource crosses in, and the whole validated payload stays
/// in Rust under the held plan's one OpId. The executor runs only the
/// accepted WI-1185 core door over the access the prepare opened; its
/// typed receipt crosses whole — the approval RECORDED (a lost reply the
/// truthful `unknown` with its one readback's observed phase, never
/// claimed executed), or the stale-review refusal. SYNCHRONOUS, the same
/// one-step capture-and-registration as [`op_start_app_unpin_prepare`]:
/// the foreground admission ticket is captured here and rechecked by the
/// executor on both sides of the plan's hold, so a lock or a cancel that
/// lands mid-prepare holds nothing. Unlocked main window only: the gate
/// refuses it locked, and the capability (`main.json5`) authorizes exactly
/// the MAIN window.
#[tauri::command]
pub fn op_start_migration_approve_prepare(
    shell: ShellState<'_>,
    args: MigrationApproveForm,
) -> Result<OpId, UiError> {
    target_ops::start_migration_approve_prepare(&shell, args)
}

/// Prepare a platform-scope MigrationPlan rejection review on the named target
/// (D.7, WI-1182); requires `spec.scope.type == "platform"` and `status.phase ==
/// "pending-approval"`, holds a bounded plan with OS gesture confirmation, and
/// refuses non-platform scopes (`UnsupportedScope`) with nothing held runnable.
#[tauri::command]
pub fn op_start_migration_reject_prepare(
    shell: ShellState<'_>,
    args: MigrationRejectForm,
) -> Result<OpId, UiError> {
    target_ops::start_migration_reject_prepare(&shell, args)
}

/// Prepare a SharedDatabase creation on the named target (D.8a, WI-1194).
#[tauri::command]
pub fn op_start_db_create_prepare(
    shell: ShellState<'_>,
    args: DbCreateForm,
) -> Result<OpId, UiError> {
    target_ops::start_db_create_prepare(&shell, args)
}

/// Prepare a SharedDatabase removal on the named target (D.8a, WI-1194).
#[tauri::command]
pub fn op_start_db_remove_prepare(
    shell: ShellState<'_>,
    args: DbRemoveForm,
) -> Result<OpId, UiError> {
    target_ops::start_db_remove_prepare(&shell, args)
}

/// Prepare a SharedVolume creation on the named target (D.8b, WI-1195).
#[tauri::command]
pub fn op_start_volume_create_prepare(
    shell: ShellState<'_>,
    args: VolumeCreateForm,
) -> Result<OpId, UiError> {
    target_ops::start_volume_create_prepare(&shell, args)
}

/// Prepare a SharedVolume removal on the named target (D.8b, WI-1195).
#[tauri::command]
pub fn op_start_volume_remove_prepare(
    shell: ShellState<'_>,
    args: VolumeRemoveForm,
) -> Result<OpId, UiError> {
    target_ops::start_volume_remove_prepare(&shell, args)
}

/// Prepare client-side SealedSecret encryption on the named target (D.8c, WI-1196).
#[tauri::command]
pub fn op_start_secret_seal_prepare(
    shell: ShellState<'_>,
    args: SecretSealForm,
) -> Result<OpId, UiError> {
    let input = target_ops::ZeroizedSecretSealInput::from(args);
    target_ops::start_secret_seal_prepare(&shell, input)
}

/// Prepare SealedSecret + Secret removal on the named target (D.8c, WI-1196).
#[tauri::command]
pub fn op_start_secret_remove_prepare(
    shell: ShellState<'_>,
    args: SecretRemoveForm,
) -> Result<OpId, UiError> {
    target_ops::start_secret_remove_prepare(&shell, args)
}

/// Prepare SourceCredential + client-side sealed material add on the named target (D.8d, WI-1197).
#[tauri::command]
pub fn op_start_repo_creds_add_prepare(
    shell: ShellState<'_>,
    args: RepoCredsAddForm,
    token: String,
) -> Result<OpId, UiError> {
    let token = Zeroizing::new(token);
    let input = target_ops::ZeroizedRepoCredsAddInput::from((args, token));
    target_ops::start_repo_creds_add_prepare(&shell, input)
}

/// Prepare SourceCredential material in-place rotation on the named target (D.8d, WI-1197).
#[tauri::command]
pub fn op_start_repo_creds_rotate_prepare(
    shell: ShellState<'_>,
    args: RepoCredsRotateForm,
    token: String,
) -> Result<OpId, UiError> {
    let token = Zeroizing::new(token);
    let input = target_ops::ZeroizedRepoCredsRotateInput::from((args, token));
    target_ops::start_repo_creds_rotate_prepare(&shell, input)
}

/// Prepare SourceCredential + sealed material removal on the named target (D.8d, WI-1197).
#[tauri::command]
pub fn op_start_repo_creds_remove_prepare(
    shell: ShellState<'_>,
    args: RepoCredsRemoveForm,
) -> Result<OpId, UiError> {
    target_ops::start_repo_creds_remove_prepare(&shell, args)
}

/// Prepare apex domain registration in PlatformStack (`target domain add`, D.9 / WI-1200).
#[tauri::command]
pub fn op_start_domain_add_prepare(
    shell: ShellState<'_>,
    args: DomainAddForm,
) -> Result<OpId, UiError> {
    target_ops::start_domain_add_prepare(&shell, args)
}

/// Prepare apex domain removal in PlatformStack (`target domain remove`, D.9 / WI-1200).
#[tauri::command]
pub fn op_start_domain_remove_prepare(
    shell: ShellState<'_>,
    args: DomainRemoveForm,
) -> Result<OpId, UiError> {
    target_ops::start_domain_remove_prepare(&shell, args)
}

/// Prepare TLS certificate import (`target cert import`, D.9 / WI-1200) with zeroized key handling.
#[tauri::command]
pub fn op_start_cert_import_prepare(
    shell: ShellState<'_>,
    args: CertImportForm,
    cert_pem: String,
    key_pem: String,
) -> Result<OpId, UiError> {
    let cert_pem = Zeroizing::new(cert_pem);
    let key_pem = Zeroizing::new(key_pem);
    let input = target_ops::ZeroizedCertImportInput::from((args, cert_pem, key_pem));
    target_ops::start_cert_import_prepare(&shell, input)
}

/// Prepare Cloudflare origin firewall toggle (`target firewall cloudflare-origin`, D.9 / WI-1200).
#[tauri::command]
pub fn op_start_firewall_toggle_prepare(
    shell: ShellState<'_>,
    args: FirewallToggleForm,
) -> Result<OpId, UiError> {
    target_ops::start_firewall_toggle_prepare(&shell, args)
}

/// Prepare platform egress profile update (`platform egress set`, D.9 / WI-1200).
#[tauri::command]
pub fn op_start_egress_set_prepare(
    shell: ShellState<'_>,
    args: EgressSetForm,
) -> Result<OpId, UiError> {
    target_ops::start_egress_set_prepare(&shell, args)
}

/// Start an upstream chart index recheck on `PlatformStack/default` (D.10 / WI-1203).
#[tauri::command]
pub fn op_start_platform_recheck(
    shell: ShellState<'_>,
    args: PlatformRecheckArgs,
) -> Result<OpId, UiError> {
    target_ops::start_platform_recheck(&shell, args)
}

/// Prepare `platform upgrade` (`spec.pin` or `autoUpgrade: true`) (D.10 / WI-1203).
#[tauri::command]
pub fn op_start_platform_upgrade_prepare(
    shell: ShellState<'_>,
    args: PlatformUpgradeForm,
) -> Result<OpId, UiError> {
    target_ops::start_platform_upgrade_prepare(&shell, args)
}

/// Prepare `platform freeze` (`spec.overrides.<component>.pin`) (D.10 / WI-1203).
#[tauri::command]
pub fn op_start_platform_freeze_prepare(
    shell: ShellState<'_>,
    args: PlatformFreezeForm,
) -> Result<OpId, UiError> {
    target_ops::start_platform_freeze_prepare(&shell, args)
}

/// Prepare `platform unfreeze` (`spec.overrides.<component>: null`) (D.10 / WI-1203).
#[tauri::command]
pub fn op_start_platform_unfreeze_prepare(
    shell: ShellState<'_>,
    args: PlatformUnfreezeForm,
) -> Result<OpId, UiError> {
    target_ops::start_platform_unfreeze_prepare(&shell, args)
}

/// Prepare destructive `platform rescue` (re-bootstrap Cilium, Argo CD, and PlatformStack) (D.10 / WI-1203).
#[tauri::command]
pub fn op_start_platform_rescue_prepare(
    shell: ShellState<'_>,
    args: PlatformRescueForm,
) -> Result<OpId, UiError> {
    target_ops::start_platform_rescue_prepare(&shell, args)
}

/// Prepare `platform autoscale set` (`spec.resources.autoscale.mode`) (D.10 / WI-1203).
#[tauri::command]
pub fn op_start_platform_autoscale_set_prepare(
    shell: ShellState<'_>,
    args: PlatformAutoscaleSetForm,
) -> Result<OpId, UiError> {
    target_ops::start_platform_autoscale_set_prepare(&shell, args)
}

/// Prepare `platform env set` (`spec.defaultEnvironment`) (D.10 / WI-1203).
#[tauri::command]
pub fn op_start_platform_env_set_prepare(
    shell: ShellState<'_>,
    args: PlatformEnvSetForm,
) -> Result<OpId, UiError> {
    target_ops::start_platform_env_set_prepare(&shell, args)
}

/// Start listing restic backup snapshots (`backup list`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_list(
    shell: ShellState<'_>,
    args: BackupListForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_list(&shell, args, creds)
}

/// Start inspecting a single backup snapshot (`backup show`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_show(
    shell: ShellState<'_>,
    args: BackupShowForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_show(&shell, args, creds)
}

/// Prepare enabling scheduled backups (`backup enable`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_enable_prepare(
    shell: ShellState<'_>,
    args: BackupEnableForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_enable_prepare(&shell, args, creds)
}

/// Prepare disabling scheduled backups (`backup disable`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_disable_prepare(
    shell: ShellState<'_>,
    args: BackupDisableForm,
) -> Result<OpId, UiError> {
    target_ops::start_backup_disable_prepare(&shell, args)
}

/// Prepare updating a backup schedule/retention key (`backup set`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_set_prepare(
    shell: ShellState<'_>,
    args: BackupSetForm,
) -> Result<OpId, UiError> {
    target_ops::start_backup_set_prepare(&shell, args)
}

/// Prepare triggering an immediate CronJob backup run (`backup run`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_run_prepare(
    shell: ShellState<'_>,
    args: BackupRunForm,
) -> Result<OpId, UiError> {
    target_ops::start_backup_run_prepare(&shell, args)
}

/// Prepare creating a local/custom on-demand restic snapshot (`backup create`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_create_prepare(
    shell: ShellState<'_>,
    args: BackupCreateForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_create_prepare(&shell, args, creds)
}

/// Prepare exporting unencrypted manifests & native dumps (`export`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_export_prepare(
    shell: ShellState<'_>,
    args: BackupExportForm,
) -> Result<OpId, UiError> {
    target_ops::start_backup_export_prepare(&shell, args)
}

/// Prepare restic repository verification (`backup check`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_check_prepare(
    shell: ShellState<'_>,
    args: BackupCheckForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_check_prepare(&shell, args, creds)
}

/// Prepare removing stale restic locks (`backup unlock`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_unlock_prepare(
    shell: ShellState<'_>,
    args: BackupUnlockForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_unlock_prepare(&shell, args, creds)
}

/// Prepare destructive repository pruning (`backup prune`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_prune_prepare(
    shell: ShellState<'_>,
    args: BackupPruneForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_prune_prepare(&shell, args, creds)
}

/// Prepare destructive cluster/data restore (`restore`, D.11 / WI-1207).
#[tauri::command]
pub fn op_start_backup_restore_prepare(
    shell: ShellState<'_>,
    args: BackupRestoreForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    target_ops::start_backup_restore_prepare(&shell, args, creds)
}

/// Read-only metadata summary for a target's provisioning and cached-access state (D.12 / WI-440).
#[tauri::command]
pub async fn target_access_status(
    shell: ShellState<'_>,
    args: TargetAccessForm,
) -> Result<ClusterAccessStatus, UiError> {
    on_shell(&shell, move |shell| {
        target_ops::target_access_status(shell, args)
    })
    .await
}

/// Prepare 3-phase provisioning & bootstrap (`up`, D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_up_prepare(
    shell: ShellState<'_>,
    args: LifecycleUpForm,
) -> Result<OpId, UiError> {
    target_ops::start_lifecycle_up_prepare(&shell, args)
}

/// Prepare Hetzner Cloud infrastructure reconciliation (`apply`, D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_apply_prepare(
    shell: ShellState<'_>,
    args: LifecycleApplyForm,
) -> Result<OpId, UiError> {
    target_ops::start_lifecycle_apply_prepare(&shell, args)
}

/// Prepare project-wide destructive Hetzner Cloud teardown (`destroy`, D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_destroy_prepare(
    shell: ShellState<'_>,
    args: LifecycleDestroyForm,
) -> Result<OpId, UiError> {
    target_ops::start_lifecycle_destroy_prepare(&shell, args)
}

/// Prepare rebuilding local state from live `apprafter=true` Hetzner resources (`import`, D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_import_prepare(
    shell: ShellState<'_>,
    args: LifecycleImportForm,
) -> Result<OpId, UiError> {
    target_ops::start_lifecycle_import_prepare(&shell, args)
}

/// Prepare 6-stage GitOps control-plane bootstrap (`cluster-bootstrap`, D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_bootstrap_prepare(
    shell: ShellState<'_>,
    args: LifecycleBootstrapForm,
) -> Result<OpId, UiError> {
    target_ops::start_lifecycle_bootstrap_prepare(&shell, args)
}

/// Fetch or read cached kubeconfig and copy directly into concealed clipboard (D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_kubeconfig(
    shell: ShellState<'_>,
    args: LifecycleKubeconfigForm,
) -> Result<OpId, UiError> {
    target_ops::start_lifecycle_kubeconfig(&shell, args)
}

/// Fetch or read cached Argo CD admin password and copy directly into concealed clipboard (D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_argocd_creds(
    shell: ShellState<'_>,
    args: LifecycleArgocdCredsForm,
) -> Result<OpId, UiError> {
    target_ops::start_lifecycle_argocd_creds(&shell, args)
}

/// Open (port-forward) Argo CD server UI on a loopback port (D.12 / WI-440).
#[tauri::command]
pub fn op_start_lifecycle_open_argocd<R: Runtime>(
    app: AppHandle<R>,
    shell: ShellState<'_>,
    args: LifecycleOpenArgocdForm,
) -> Result<OpId, UiError> {
    #[allow(clippy::type_complexity)]
    let launch: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>> = if args.open_browser {
        Some(Arc::new(move |url: &str| {
            crate::app::open_local_url(&app, url)
        }))
    } else {
        None
    };
    target_ops::start_lifecycle_open_argocd(&shell, args, launch)
}

/// Prepare node reservation + conditional NoSwap host-swap retrofit (`node prep`, D.12 / WI-440).
#[tauri::command]
pub fn op_start_node_prep_prepare(
    shell: ShellState<'_>,
    args: NodePrepForm,
) -> Result<OpId, UiError> {
    target_ops::start_node_prep_prepare(&shell, args)
}

/// Immediately clear any secret copied to the concealed clipboard (D.12 / WI-440).
#[tauri::command]
pub async fn clear_secret_clipboard(shell: ShellState<'_>) -> Result<(), UiError> {
    on_shell_ok(&shell, |shell| target_ops::clear_secret_clipboard(shell)).await
}

// D.6 (WI-1089): the Add wizard's LOCAL Generate surface. Both are ASYNC and
// do their work on the runtime's blocking pool — the prepare's bounded
// checkout-source read spawns real `git` children, and a synchronous body
// would run them on the main thread. The consent fence is captured HERE, in
// the dispatch boundary's synchronous prologue, before the blocking work is
// scheduled: the body hands that epoch to the adapter, whose post-read and
// post-registration checks answer `locked` the moment it has moved, whose
// insert-window check cancels a just-registered held plan it can no longer
// stand behind, and whose executor rechecks the same epoch at entry — a
// stale consent ends cancelled, never a write. Both answer about a folder,
// never a cluster, and are separate from `op_start_app_add_prepare`'s
// registration: a cancelled registration step leaves the generated file
// exactly as this step's outcome reported it. Unlocked main window only:
// the gate refuses them locked, and the capability (`main.json5`)
// authorizes exactly the MAIN window.

/// The ONE shared runtime detection of the chosen folder beside the shared
/// registry's closed choices: every preset's slug and display wording (the
/// picker's stable order) and the closed `--needs` set, so the page's choices
/// and the detection come from one answer. Read-only filesystem reads; a
/// folder that holds nothing detects the blank fallback — planning it is
/// [`add_scaffold_prepare`]'s typed refusal by name, and a nonexistent or
/// unreadable folder is refused by name (the core's own `apprafter::io::error`),
/// never the blank fallback standing in for it. `read_id` is the page's owner
/// id: the dispatch reserved it synchronously before this body was polled, and
/// the body re-proves that original admission — a `read_cancel`, a quit, a
/// lock transition or a reload that retired it, or a lock since the dispatch,
/// refuses the answer whole.
#[tauri::command]
pub async fn add_scaffold_suggest(
    shell: ShellState<'_>,
    folder: String,
    read_id: ReadId,
) -> Result<LocalScaffoldSuggestions, UiError> {
    let fence = shell.drafts.epoch();
    on_shell(&shell, move |shell| {
        target_ops::local_scaffold_suggestions(shell, fence, read_id, &folder)
    })
    .await
}

/// Prepare the local Generate against ONE selected folder and HOLD it: the
/// typed answer is `ready` (the held [`PlanView`] whose `opId` the page
/// confirms ONCE through the existing `op_execute`, beside the reviewed
/// facts — the exact destination, the exact bytes, the reviewed `.gitignore`
/// effect) or a typed refusal — `unknown_runtime` (a slug the suggestions do
/// not carry) or Core's own `NoLocalManifest` (`project_missing`,
/// `manifest_exists`, `vendored_module`, …), each decided before any plan
/// exists and nothing touched. Nothing is written here: the held plan's
/// executor is Core's `generate`, bound to the reviewed folder, run once by
/// `op_execute`, and a lock or a cancel after the review drops the held plan
/// whole. `read_id` is the page's owner id, reserved synchronously at the
/// dispatch and re-proven at the entry, after the git and filesystem work and
/// after the plan's insertion — a request retired in any of those windows
/// holds nothing (a just-inserted plan is cancelled, never delivered), while a
/// DELIVERED plan is bound to the consent fence alone and stays confirmable
/// once by `op_execute` however its reservation later ends.
#[tauri::command]
pub async fn add_scaffold_prepare(
    shell: ShellState<'_>,
    args: LocalScaffoldArgs,
    read_id: ReadId,
) -> Result<LocalScaffoldPlanned, UiError> {
    let fence = shell.drafts.epoch();
    on_shell(&shell, move |shell| {
        target_ops::plan_local_scaffold(shell, fence, read_id, args)
    })
    .await
}

// D.6 (WI-1134): the STANDALONE scaffold's prepare. ASYNC on the runtime's
// blocking pool for the same reason as `add_scaffold_prepare` beside it — the
// bounded checkout-source read spawns real `git` children — with the consent
// fence captured HERE, in the dispatch boundary's synchronous prologue,
// before the blocking work is scheduled. Unlocked main window only: the gate
// refuses it locked, and the capability (`main.json5`) authorizes exactly the
// MAIN window.

/// Prepare the STANDALONE scaffold — the desktop twin of `apprafter app
/// scaffold` — against ONE explicitly chosen folder and HOLD it: the typed
/// answer is `ready` (the held [`PlanView`] whose `opId` the page confirms
/// ONCE through the existing `op_execute`, beside the reviewed facts — the
/// exact new bytes, the reviewed replacement, the reviewed legacy module's
/// paths, the reviewed `.gitignore` effect) or a typed refusal —
/// `unknown_runtime` (a slug the suggestions do not carry) or Core's own
/// `NoStandaloneScaffold` (`project_missing`, `manifest_exists` against a
/// Create, `nothing_to_replace` against a Replace, `legacy_module_symlink`,
/// …), each decided before any plan exists and nothing touched. The caller's
/// closed Create/Replace intent rides the arguments and is never widened.
/// Nothing is written, removed or cleaned here: the held plan's executor is
/// Core's `generate_standalone`, bound to the reviewed folder and the
/// reviewed intent, run once by `op_execute`, and its typed outcome — the
/// verified receipt, the truthful partial, or the stale-review refusal that
/// preserves what it found — crosses whole as the operation's result. A lock
/// or a cancel after the review drops the held plan whole. `read_id` is the
/// page's owner id, reserved synchronously at the dispatch and re-proven at
/// the entry, after the git and filesystem work and after the plan's
/// insertion — a request retired in any of those windows holds nothing (a
/// just-inserted plan is cancelled, never delivered), while a DELIVERED plan
/// is bound to the consent fence alone and stays confirmable once by
/// `op_execute` however its reservation later ends. Never on the locked
/// allowlist: local consent belongs to the unlocked main window, like every
/// command beside it.
#[tauri::command]
pub async fn scaffold_prepare(
    shell: ShellState<'_>,
    args: StandaloneScaffoldArgs,
    read_id: ReadId,
) -> Result<StandaloneScaffoldPlanned, UiError> {
    let fence = shell.drafts.epoch();
    on_shell(&shell, move |shell| {
        target_ops::plan_standalone_scaffold(shell, fence, read_id, args)
    })
    .await
}

/// The notifier's own state and one pulse per target it knows about.
#[tauri::command]
pub async fn notifier_info(shell: ShellState<'_>) -> Result<NotifierInfo, UiError> {
    on_shell_ui(&shell, |shell| read_commands::notifier_info(shell)).await
}

/// Enable or disable one notifier target (WI-819): the handler acknowledges
/// the durable write through the runtime's own publication — the merged
/// verdict and the pulse hint go once, through the start's sink, and the
/// scheduler wakes for its catch-up. No duplicate wake or hint here.
#[tauri::command]
pub async fn notifier_set_target(
    shell: ShellState<'_>,
    target: String,
    enabled: bool,
) -> Result<(), UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::notifier_set_target(shell, target, enabled)
    })
    .await
}

/// The whole inbox, read entries included.
#[tauri::command]
pub async fn inbox_list(shell: ShellState<'_>) -> Result<Vec<InboxItem>, UiError> {
    on_shell_ui(&shell, |shell| read_commands::inbox_list(shell)).await
}

/// Mark the named entries read or unread; `inbox-changed` on a real mark's success.
#[tauri::command]
pub async fn inbox_mark<R: Runtime>(
    app: AppHandle<R>,
    shell: ShellState<'_>,
    ids: Vec<InboxId>,
    read: bool,
) -> Result<(), UiError> {
    on_shell_ui(&shell, move |shell| {
        read_commands::inbox_mark(shell, ids, read)
    })
    .await
    .inspect(|_| app::emit_inbox_changed(&app))
}

/// Mark every retained entry read; `inbox-changed` on a real mark's success.
#[tauri::command]
pub async fn inbox_mark_all_read<R: Runtime>(
    app: AppHandle<R>,
    shell: ShellState<'_>,
) -> Result<(), UiError> {
    on_shell_ui(&shell, |shell| read_commands::inbox_mark_all_read(shell))
        .await
        .inspect(|_| app::emit_inbox_changed(&app))
}

// The tray (overview §4.13; WI-951). The read answers the cache only; the
// reply answers once the one admitted write actually settled, on the
// blocking pool, with Cancel and Quit reachable the whole time. Both are
// answered while locked — the first-close notice belongs to the window, not
// to the unlock — and every other command's gate answer is unchanged.

/// The tray's cached answer: whether this desktop can show its icon (and
/// why not when it cannot), plus the pending first-close request while one
/// exists. Cache only — it never probes, and it answers in every state,
/// locked or not.
#[tauri::command]
pub async fn tray_info(shell: ShellState<'_>) -> Result<TrayInfo, UiError> {
    on_shell_ok(&shell, |shell| tray_commands::tray_info(shell)).await
}

/// The user's answer to a first-close notice: `continue` asks
/// close-to-tray (the engine re-probes before hiding), `cancel` takes the
/// close back. The command answers only once the acknowledged write
/// actually settled — a failed save is the retryable `settings_io` error,
/// and a request that is no longer pending is refused safely; a cancelled
/// but already-admitted write is never claimed as rolled back. Answered
/// while locked too: the answer is the flow's own truth, not the page's.
#[tauri::command]
pub async fn tray_notice_reply<R: Runtime>(
    app: AppHandle<R>,
    shell: ShellState<'_>,
    request_id: u32,
    choice: TrayNoticeChoice,
) -> Result<(), UiError> {
    on_shell_ui(&shell, move |shell| {
        tray_commands::reply(&app, shell, request_id, choice)
    })
    .await
}

/// The mounted Notice consumer asks for its readiness registration
/// (WI-953): the shell's ONE close leaf mints the fresh, never-reused
/// opaque id, replacing any earlier registration atomically — the old
/// close authority retires before the new unready id is installed.
/// MAIN-only: answered for the main webview, codeless-safe refused for
/// any other; answered while locked (the consumer lives outside the
/// lock gate); terminal leaves refuse fail-closed. No wait and no IO.
#[tauri::command]
pub async fn tray_notice_prepare<R: Runtime>(
    webview: Webview<R>,
    app: AppHandle<R>,
    shell: ShellState<'_>,
) -> Result<TrayNoticeRegistration, UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(tray_commands::main_only());
    }
    on_shell_ui(&shell, move |shell| tray_commands::prepare(&app, shell)).await
}

/// The mounted consumer announces readiness for its registration
/// (WI-953): only the one current registration of the current page
/// generation can become ready — a stale or foreign id is refused
/// without mutation and never alters a successor. MAIN-only and
/// answered while locked, exactly like the prepare.
#[tauri::command]
pub async fn tray_notice_ready<R: Runtime>(
    webview: Webview<R>,
    shell: ShellState<'_>,
    registration: TrayNoticeRegistration,
) -> Result<(), UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(tray_commands::main_only());
    }
    on_shell_ui(&shell, move |shell| {
        tray_commands::ready(shell, registration.0)
    })
    .await
}

/// Retires a readiness registration's episode (WI-953): the current id
/// is removed and the outstanding close pipeline is invalidated under
/// the same leaf guard; any other id is a truthful no-op that cannot
/// harm a successor. Idempotently answered, MAIN-only, answered while
/// locked.
#[tauri::command]
pub async fn tray_notice_revoke<R: Runtime>(
    webview: Webview<R>,
    app: AppHandle<R>,
    shell: ShellState<'_>,
    registration: TrayNoticeRegistration,
) -> Result<(), UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(tray_commands::main_only());
    }
    on_shell_ui(&shell, move |shell| {
        tray_commands::revoke(&app, shell, registration.0);
        Ok::<_, UiError>(())
    })
    .await
}

// The foreground notification-authorization pair (WI-993). Both are
// MAIN-only and belong to the unlocked window: the gate refuses them
// while locked, and each body re-checks the lock so a transition between
// the gate and the body answers the same locked refusal. The guards, the
// single flight and the platform wiring live in
// [`crate::notice_permission`]; the read never asks, and only the
// explicit ask may prompt the OS — under its own guards.

/// What the OS records about this app's notification permission (WI-993):
/// the honest, non-prompting read — it never asks. MAIN-only; answered
/// to the unlocked window only.
#[tauri::command]
pub async fn notice_permission_read<R: Runtime>(
    webview: Webview<R>,
    app: AppHandle<R>,
    shell: ShellState<'_>,
) -> Result<NoticePermission, UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(crate::notice_permission::main_only());
    }
    on_shell(&shell, move |shell| {
        crate::notice_permission::read_foreground(&app, shell)
    })
    .await
}

/// One explicit in-app ask for notification permission (WI-993): whether
/// the OS prompt actually went out (`asked`), and the honest state the OS
/// records now. The ask runs only under the bridge's guards at this
/// call's initiation — unlocked, visible MAIN window, the current
/// `osNotify` preference on, the route eligible, the state actually
/// undetermined, no ask in flight — and every refusal answers
/// `asked: false` with the actual state read instead. MAIN-only; the
/// dialog may stay open for minutes, and no lock is held across it.
#[tauri::command]
pub async fn notice_permission_request<R: Runtime>(
    webview: Webview<R>,
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    shell: ShellState<'_>,
) -> Result<NoticePermissionOutcome, UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(crate::notice_permission::main_only());
    }
    on_shell(&shell, move |shell| {
        crate::notice_permission::request_foreground(&app, &window, shell)
    })
    .await
}

/// The first-unlock introduction's once-per-installation offer (WI-997),
/// decided NATIVELY: `showIntroduction` is `true` only when this call
/// durably claimed the offer — this installation had never been
/// introduced and every native fact held — and `false` for every
/// refusal: an unsupported route or bundle, a hidden or locked MAIN
/// window, the `osNotify` preference off (re-read inside the store's
/// writer lock), an OS state that is already answered, or an offer
/// already claimed. MAIN-only, answered to the UNLOCKED window only,
/// like the pair above. The marker is the app's own native,
/// per-installation record beside its settings — never a permission,
/// never a preference; the honest authorization stays
/// [`notice_permission_read`]'s answer alone. A claim that errors stays
/// the error it is; either way nothing is shown on anything but a
/// positive, durably claimed answer.
#[tauri::command]
pub async fn notice_permission_introduction_take<R: Runtime>(
    webview: Webview<R>,
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    shell: ShellState<'_>,
) -> Result<NoticePermissionIntroduction, UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(crate::notice_permission::main_only());
    }
    on_shell(&shell, move |shell| {
        crate::notice_permission::take_introduction(&app, &window, shell)
    })
    .await
}

/// Check the published GitHub Releases updater feed for a newer Desktop version.
/// MAIN-only and lock-gated via `app::admit_command`.
#[tauri::command]
pub async fn update_check<R: Runtime>(
    webview: Webview<R>,
    app: AppHandle<R>,
) -> Result<apprafter_desktop_ipc::UpdateCheck, UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(crate::notice_permission::main_only());
    }
    if let Some(state) = tauri::Manager::try_state::<crate::updater::UpdaterState>(&app) {
        crate::updater::check(&app, &state).await
    } else {
        Ok(crate::updater::disabled_check(env!("CARGO_PKG_VERSION")))
    }
}

/// Download, signature-verify, and install the confirmed Desktop update.
/// MAIN-only and lock-gated via `app::admit_command`.
#[tauri::command]
pub async fn update_install<R: Runtime>(
    webview: Webview<R>,
    app: AppHandle<R>,
    shell: ShellState<'_>,
    args: apprafter_desktop_ipc::UpdateInstallArgs,
) -> Result<apprafter_desktop_ipc::UpdateInstallResult, UiError> {
    if webview.label() != crate::window::MAIN {
        return Err(crate::notice_permission::main_only());
    }
    let Some(state) = tauri::Manager::try_state::<crate::updater::UpdaterState>(&app) else {
        return Err(crate::updater::disabled_install_error());
    };
    crate::updater::install(&app, Arc::clone(&shell), &state, args).await
}

#[cfg(test)]
mod tests {
    use apprafter_desktop_ipc::errors;

    use super::blocking;
    use crate::errors::{DesktopError, Refusal};

    #[test]
    fn a_command_that_panics_is_an_internal_error_with_the_message() {
        let result: Result<(), _> =
            tauri::async_runtime::block_on(blocking(|| -> Result<(), DesktopError> {
                panic!("the core broke")
            }));
        let ui = result.unwrap_err();
        assert_eq!(ui.code.as_deref(), Some(errors::INTERNAL));
        assert!(ui.message.contains("the core broke"), "{}", ui.message);
    }

    #[test]
    fn a_command_error_reaches_the_webview_as_its_ui_error() {
        let result: Result<(), _> =
            tauri::async_runtime::block_on(blocking(|| Err(DesktopError::Closing)));
        assert_eq!(result.unwrap_err().code.as_deref(), Some(errors::CLOSING));
        let ok = tauri::async_runtime::block_on(blocking(|| Ok::<_, DesktopError>(7)));
        assert_eq!(ok.unwrap(), 7);
    }

    #[test]
    fn a_refusal_reaches_the_webview_with_what_the_os_said() {
        let result: Result<(), _> = tauri::async_runtime::block_on(blocking(|| {
            Err(Refusal::new(
                DesktopError::AuthFailed {
                    exhausted: false,
                    retry_in_ms: None,
                },
                vec!["Password expired".into()],
            ))
        }));
        let ui = result.unwrap_err();
        assert_eq!(ui.code.as_deref(), Some(errors::AUTH_FAILED));
        assert_eq!(
            ui.fields["messages"],
            serde_json::json!(["Password expired"])
        );
    }
}
