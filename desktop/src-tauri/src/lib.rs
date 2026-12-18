// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! AppRafter Desktop (ADR 0067): the GUI twin of the apprafter CLI over `apprafter-core`.

pub mod access_cell;
pub mod access_pool;
pub mod app;
pub mod auth;
pub mod auth_cache;
pub mod commands;
pub mod display;
pub mod drafts;
pub mod env;
pub mod errors;
pub mod harden;
pub mod lock;
pub mod lock_ops;
pub mod menu;
pub mod native_close;
pub mod native_kube_cache_retirement;
pub mod native_runtime_paths;
pub mod native_runtime_privacy;
pub mod native_ui;
pub mod notice_permission;
pub mod notifier;
pub mod ops;
pub mod os_slots;
pub mod protection;
pub mod read_admission;
pub mod read_commands;
pub mod read_interest;
pub mod read_registry;
pub mod read_requests;
pub mod read_runtime;
pub mod reads;
pub mod runtime;
pub mod secret_clip;
pub mod settings;
pub mod shared_access;
pub mod shared_access_worker;
pub mod signals;
pub mod single_instance;
pub mod target_ops;
pub mod theme;
pub mod tray;
pub mod tray_commands;
pub mod updater;
pub mod vault_access;
pub mod window;
pub mod window_visibility;

/// The product's name as people see it: the window title and the macOS app menu. Not Tauri's
/// `productName`, which tauri.linux.conf.json5 sets to the binary's name so the Linux packages
/// are called `apprafter-desktop`; tauri.conf.json5 keeps it equal to this everywhere else.
pub const PRODUCT_NAME: &str = "AppRafter";

use std::error::Error;
use std::sync::Arc;

use tauri::utils::config::AppDirectoriesOverride;
use tauri::{Manager, RunEvent};

use crate::env::AllowListEnv;
use crate::ops::{Clock, SystemClock};
use crate::settings::SettingsStore;
use crate::single_instance::SingleInstance;

/// Build and run the app. Returns only when it could not start; once running, the process
/// exits from the event loop.
///
/// In order: on Linux, WebKitGTK's DMA-BUF renderer turned off under Wayland on NVIDIA's driver
/// ([`env::turn_off_dmabuf_renderer_on_nvidia_wayland`]: the process restarts with it off,
/// before anything else starts; logged once the log starts), the process hardened
/// ([`harden::harden_process`], D.4a T77: before anything of the app's, so before any secret), the
/// async runtime and the crypto
/// provider (before anything of Tauri's), the allow-listed environment, the app's identity and
/// directories (a data-directory override moves every app directory and keys the
/// single-instance lock on it; one set but empty or not Unicode stops the start,
/// [`exit_code`] 2), the authenticator ([`auth::choice`]: the OS's in a release, the fake in a
/// test build), the single-instance lock ([`single_instance`]: on Linux only when the session
/// bus answers; without it the app starts all the same, and its log says why), the app itself
/// (the lock's plugin first: a second launch only focuses the first window and exits; on
/// macOS, the app menu); the app is then built and the app's local-data root is prepared
/// owner-only when missing ([`env::prepare_data_dir`], WI-811), then the log, the
/// settings, the runtime dir's choice with the ADR 0072 no-cache startup
/// ([`native_runtime_paths`], WI-804/WI-868), the core context, the live-only fence's once-at-start line on a refusal (WI-808, B77),
/// the shell, on Linux the
/// window's theme and the desktop's colour scheme ([`theme::start`]), the tickers, the sweep of
/// the kubeconfig copies a crash left in the runtime dir ([`app::sweep_runtime_dir`], on a
/// thread of its own; on Linux, the old local-data runtime's copies too), the
/// OS session watch (lock-on-sleep) and, on Linux and macOS, the quit
/// signals. On Windows the prompts are parented to the main window as soon as it is built.
///
/// The core context is built once the app is: its runtime dir is chosen then from the
/// bases Tauri resolves only then — the override included — the session's runtime dir on
/// Linux (the app's own child of it, an override instance its own), the app's local data
/// dir without one, the choice logged once ([`native_runtime_paths::choose_runtime`]); the
/// context is construction, not installation, and before anything live the ADR 0072
/// startup runs ([`native_runtime_paths::prepare_no_cache_startup`]): the chosen
/// runtime's own chain is ours (no cache directory is made — the cache is retired, not
/// reused), the current runtime's legacy cache is retired to a retained tombstone, the
/// known fallback's is retired when distinct, and the shared no-cache marker stands.
/// Any stage's refusal or IO failure ends the start with its stage and path named,
/// before any context is installed. So a refused
/// `APPRAFTER_HCLOUD_BASE_URL` (a test build only) stops the start after the single-instance
/// plugin has registered, when the lock is on. On macOS the login shell is asked for the tools'
/// `PATH` once the log is up, on a thread of its own ([`env::tool_search_path`]): nothing on the
/// way to the window waits for it — the context is built with what is known by then — and the
/// first lookup of a tool waits for its answer, bounded ([`app::Shell::tool_context`]).
///
/// The log starts once the app is built, so a second launch, which exits while the plugins
/// start, writes nothing to the running app's log — and the app's local-data root is
/// prepared owner-only the moment the app is built ([`env::prepare_data_dir`], WI-811, the
/// override's directory being the same one prepared above), before this log, the settings,
/// the runtime dir or the window's webview storage could name it. The window itself is
/// built later: Tauri runs `setup`, which builds it, on the event loop's first event inside
/// `App::run`, so a window or webview failure — and the panic Tauri makes of a `setup`
/// error — reach the file.
///
/// With an override the webview's storage moves too, except on macOS 13: WKWebView keeps its
/// own store, given one per override on macOS 14 and later only ([`window::build_main`]).
///
/// Every way out the app is told of runs the quit sequence ([`app`]'s module docs): the
/// event loop's exit request, a quit signal, and the event loop's exit itself, which an exit
/// the OS forces reaches with no request before it. Each drops the OS session watch once the
/// running operations have stopped.
pub fn run() -> Result<(), Box<dyn Error>> {
    // First, before the app starts anything: on NVIDIA under Wayland this restarts the process
    // with WebKitGTK's DMA-BUF renderer off, and nothing started before it would survive that.
    #[cfg(target_os = "linux")]
    let dmabuf_renderer = env::turn_off_dmabuf_renderer_on_nvidia_wayland();
    // D.4a T77: before anything of the app's, so before any secret; after the restart above,
    // which execs and would undo it.
    let hardened = harden::harden_process();
    runtime::init_runtime()?;
    runtime::install_crypto();
    let env = AllowListEnv::from_process(cfg!(feature = "test-build"));
    // Created and canonical (absolute against the working directory, as the CLI reads
    // APPRAFTER_CONFIG_DIR — Tauri would resolve a relative one against the binary's
    // directory), so every spelling of one directory is one instance on one set of files. A
    // broken override stops the start here, before anything could use the owner's files.
    let data_dir = env::data_dir_override(&env)?
        .map(|dir| env::prepare_data_dir(&dir))
        .transpose()?;

    let mut tauri_context = tauri::generate_context!();
    let config = tauri_context.config_mut();
    // The configured identifier, before the data-dir override's suffix is added to it
    // ([`env::instance_identifier`]): the app's child of the session runtime is the
    // package name plus that same suffix ([`native_runtime_paths::app_runtime_child`]).
    let base_identifier = config.identifier.clone();
    config.identifier = env::instance_identifier(&config.identifier, data_dir.as_deref());
    // The app's child of the session runtime (WI-804), named now: the config is consumed
    // with the builder below, and the identifier's borrow must not outlive it.
    let app_runtime_child =
        native_runtime_paths::app_runtime_child(&base_identifier, &config.identifier);
    if let Some(dir) = &data_dir {
        // Config, data and local data are `dir`, and so is the webview's own storage on Linux
        // and Windows (macOS: `window::build_main`); the log goes to `dir/logs`.
        config.app.app_directories_override = Some(AppDirectoriesOverride::Root(dir.clone()));
    }

    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let auth = auth::authenticator(auth::choice(&env), clock.clone());
    // Linux: the plugin panics on a session bus address that does not parse, so the bus is
    // checked first, and the app starts without the lock when it cannot keep it.
    let single_instance = SingleInstance::for_this_launch();

    let cell = app::ShellCell::default();
    let builder = single_instance
        .register(app::builder(tauri::Builder::default(), cell.clone()))
        // The capability lets the page open the app's links and the core's install pages with
        // it, each exactly as written (capabilities/main.json5), nothing else.
        .plugin(app::opener_plugin())
        // The capability lets the page write text to the clipboard, nothing else.
        .plugin(app::clipboard_plugin());
    // WI-980: the app owns the real notification plugin on Linux — the
    // native approval notice's delivery path (`notifier::native_notice`).
    // Rust-side only: no webview capability is configured for it, the
    // plugin's JS commands stay ungranted (capabilities/main.json5).
    #[cfg(target_os = "linux")]
    let builder = builder.plugin(crate::notifier::native_notice::NativeNotices::plugin());
    // WI-988: the same app-owned plugin on Windows — the approval-notice
    // route (`notifier::windows_notice`) registers it before anything can
    // show. Rust-side only: no webview capability, as on Linux.
    #[cfg(target_os = "windows")]
    let builder = builder.plugin(crate::notifier::windows_notice::plugin());
    // WI-990: the same app-owned plugin on macOS — the approval-notice
    // route (`notifier::macos_notice`) registers it before anything can
    // show. Rust-side only: no webview capability, as on Linux.
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(crate::notifier::macos_notice::plugin());
    // In-app updates (D.13): Rust-side only; no updater:* capability is exposed
    // to the webview so checks/installs always pass the app's lock gate.
    let builder = builder.plugin(crate::updater::plugin());
    let builder = builder.setup({
        let data_dir = data_dir.clone();
        #[cfg(windows)]
        let auth = auth.clone();
        move |app| {
            let main = window::build_main(app.handle(), data_dir.as_deref())?;
            // Windows: until the prompts have a parent, a request opens nothing.
            #[cfg(windows)]
            auth.set_window(main.hwnd()?.0 as isize);
            #[cfg(not(windows))]
            drop(main);
            tracing::info!("the main window is open");
            Ok(())
        }
    });
    // Cmd+Q quits through the app, not through `terminate:` (see `menu`).
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(menu::app_menu)
        .on_menu_event(|app, event| menu::on_menu_event(app, &event));
    let app = builder.build(tauri_context)?;
    // WI-811: the platform app-local-data root exists, owner-only, the moment the app
    // is built — before the log, the settings, the runtime dir or the window's own
    // webview storage could name it (a first launch would otherwise inherit it from
    // whichever creator came first, wide). Tauri resolves the path here itself, no
    // HOME fallback; with an override this is the very directory prepared above, and
    // [`env::prepare_data_dir`] touches only what is missing. No notifier store is
    // opened here, and `setup` — which runs only on the event loop's first event —
    // never creates it.
    env::prepare_data_dir(&app.path().app_local_data_dir()?)?;
    // WI-814 (B81): the window-visibility producer's minimized support, decided once
    // from the captured backend env ([`env::minimized_supported`]) and installed as
    // the app's state the publishers ask for — no probe at publish time.
    app.manage(crate::window_visibility::Support::new(
        env::minimized_supported(),
    ));
    app.manage(crate::updater::UpdaterState::new(
        !env.test_build(),
        env.is_appimage(),
    ));

    match app.path().app_log_dir() {
        Ok(dir) => {
            if let Err(e) = runtime::init_logging(&dir) {
                eprintln!("AppRafter Desktop runs without a log file: {e}");
            }
        }
        Err(e) => eprintln!("AppRafter Desktop runs without a log file: {e}"),
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        test_build = env.test_build(),
        data_dir = ?data_dir,
        "AppRafter Desktop is starting"
    );
    #[cfg(target_os = "linux")]
    dmabuf_renderer.log();
    single_instance.log();
    harden::log(&hardened);
    // D.4a T72: the display GTK opened, asked here on the main thread, once (GTK is up now).
    let display = display::current();
    // macOS: the login shell is asked for the tools' PATH from here, on a thread of its own.
    let tools = env::tool_search_path(&env);

    let settings = SettingsStore::load(&app.path().app_config_dir()?, &SystemClock);
    if let Some(notice) = settings.notice() {
        tracing::warn!("{notice}");
    }
    // WI-804 (B83(1)): the runtime dir, chosen once the app is built (Tauri resolves the
    // app's bases only then — the override included): on Linux the session's own runtime
    // dir, the app's child of it, an override instance its own child; macOS and Windows
    // give no session runtime dir, and a Linux session without one falls back — either
    // way the app's local data dir, as before. Named once, here. Nothing ambient is read
    // and there is no HOME fallback.
    let session_runtime = app.path().runtime_dir().ok();
    let local_data = app.path().app_local_data_dir()?;
    let chosen_runtime = native_runtime_paths::choose_runtime(
        session_runtime.as_deref(),
        &local_data,
        &app_runtime_child,
    );
    match chosen_runtime.source {
        native_runtime_paths::RuntimeSource::Session => tracing::info!(
            runtime = %chosen_runtime.dir.display(),
            "the session's runtime dir is the core's for this start"
        ),
        native_runtime_paths::RuntimeSource::LocalData => tracing::info!(
            runtime = %chosen_runtime.dir.display(),
            "no session runtime dir: the app's local data dir is the core's for this start"
        ),
    }
    // ADR 0072: the context is built from the chosen runtime host — construction is not
    // installation — and then the one startup helper ([`native_runtime_paths::
    // prepare_no_cache_startup`]) runs ADR 0072's order before anything live: the chosen
    // runtime's own chain is prepared (no kube-cache directory is made — the cache is
    // retired, not reused), the CURRENT runtime's legacy cache is retired to a retained
    // tombstone, the KNOWN fallback's legacy cache is retired when its path is distinct
    // (a missing fallback stays absent), and the SHARED no-cache marker is prepared from
    // the context's immutable snapshot. Any stage's refusal or error ends the start
    // naming its stage and path — never a readiness log before full success, never a
    // live context installed behind an unprepared start.
    // `desktop_host` takes the runtime dir by value; the chosen runtime (its base and
    // dir are named in the log above and in the startup error below) stays available.
    let host = env::desktop_host(&tools, chosen_runtime.dir.clone());
    let context = env::desktop_context(&env, host)?;
    match native_runtime_paths::prepare_no_cache_startup(&chosen_runtime, &local_data, &context) {
        Ok(prep) => tracing::info!(
            runtime = %chosen_runtime.dir.display(),
            current = ?prep.current,
            fallback = ?prep.fallback,
            marker = %prep.marker_path.display(),
            "the no-cache startup is ready: the runtime chain is ours, the legacy caches \
             are retired, the shared marker stands"
        ),
        Err(stop) => {
            return Err(std::io::Error::other(format!(
                "the ADR 0072 no-cache startup refused: {stop:?}"
            ))
            .into());
        }
    }
    // WI-808 (B77): the live-only fence, asked once on the context the app actually
    // built. A refusal is a development build's degraded start, said once, here — the
    // exact line, no paths, no variables — while every general operation continues and
    // the shell's live-read registry refuses each join with the typed refusal.
    let live_read_permission = env::live_read_permission(&env, context.config_root());
    if live_read_permission.is_err() {
        tracing::warn!("{}", env::native_fence::LIVE_READS_OFF);
    }
    // WI-949: the native UI root. The external strong owner is the named
    // slot on THIS caller stack — outside Tauri's callback and manager
    // storage; the run callback captures the slot only through its weak
    // handle (capturing the slot itself would hand runtime callback
    // storage a strong OnceLock→root path), and every sink holds only
    // weak roots. The root owns the one long-term AppHandle in the
    // bridge and the close admission leaf; the shell binds into it
    // weakly right after its construction (C3's order), before the
    // install.
    let root_slot = native_ui::RootSlot::new();
    let root_slot_handle = root_slot.weaken();
    let root = native_ui::NativeUiRoot::new(
        app.handle().clone(),
        crate::tray::close_core::CloseCore::new(),
    );
    root_slot.publish(Arc::clone(&root))?;
    let root_for_lock = Arc::downgrade(&root);
    let root_for_store = Arc::downgrade(&root);
    let root_for_tray = Arc::downgrade(&root);
    let shell = app::Shell::new_with(
        settings,
        auth,
        clock.clone(),
        context,
        tools,
        env.test_build(),
        app::ShellExtras {
            hardening: hardened.hardening,
            display,
            ssh_agent: env::ssh_agent(&env),
            clipboard: Some(secret_clip::SystemClipboard::maker()),
            // WI-953: the shell shares the root's ONE close leaf — the exact
            // Arc the loss/terminal hooks already drive — never a second core.
            close_leaf: Some(root.close_leaf()),
            // WI-949: the emitters ride the WEAK root (C3 replaces the
            // AppHandle-capturing closures, never alongside them): upgrade
            // for the one payloadless emit, drop.
            on_store_change: Box::new(move |_| {
                if let Some(root) = root_for_store.upgrade() {
                    native_ui::emit_store_changed(&root);
                }
            }),
            // WI-951 correction v2: a settings commit that really killed a live
            // close pipeline publishes the same payloadless tray hint — the
            // callback reenters the cached read, so it fires only after every
            // guard is released, over ITS OWN weak root (never a strong edge).
            on_tray_invalidation: Box::new(move || {
                if let Some(root) = root_for_tray.upgrade() {
                    native_ui::emit_tray_changed(&root);
                }
            }),
            live_read_permission: Some(live_read_permission),
            ..app::ShellExtras::default()
        },
        move |state| {
            if let Some(root) = root_for_lock.upgrade() {
                native_ui::emit_lock_changed(&root, state);
            }
        },
    );
    root.bind_shell(&shell)?;
    app::install(&app, &cell, shell.clone())?;
    // WI-933/949: the owner-loss teardown entry binds BEFORE the notifier's
    // workers start. OwnerGone is distinct from QuitRequested: the hook
    // stops native work, closes the close admission terminally, requests
    // the independent TrayStop and stops recovery — never the app's quit.
    if shell
        .notifier
        .bind_terminal(native_ui::owner_terminal_hook(Arc::downgrade(&root)))
        .is_err()
    {
        return Err(std::io::Error::other("the notifier terminal hook was already bound").into());
    }
    // WI-980: the native approval-notice hook is wired BEFORE the notifier
    // starts, over the app-owned adapter (its action handling registered
    // at bind, before any show) and the CURRENT `osNotify` preference —
    // the fresh projection reader, so every dispatch decides on the
    // preference of now, outside every lock. A refused bind, or a platform
    // with no route wired, is the explicit unavailable capability: said
    // once, never a silent drop and never a claim for an OS this start
    // cannot exercise. WI-983: the click's activation sink rides the same
    // bind — the reveal-first bridge over the weak native root, whose
    // `navigate` emission is gated on the shell's unlocked state.
    #[cfg(target_os = "linux")]
    let notice = match crate::notifier::native_notice::NativeNotices::bind(
        app.handle(),
        crate::notifier::notice_actions::activator(Arc::downgrade(&root)),
    ) {
        Ok(adapter) => {
            tracing::info!("the native approval-notice route is available");
            // WI-987: the shell's withdrawal gate binds the adapter's
            // enqueue-only withdrawal act — once, before the notifier
            // starts — so every later lock transition can withdraw the
            // tracked approval notices off the lock hook's thread. A
            // refused bind is a start error, exactly like a refused
            // notice hook.
            if shell.notice_withdraw.bind(adapter.withdrawal()).is_err() {
                return Err(std::io::Error::other(
                    "the approval-notice withdrawal was already bound",
                )
                .into());
            }
            crate::notifier::runtime::NoticeHook::live(
                adapter.transport(),
                shell.settings.os_notify_reader(),
            )
        }
        Err(reason) => {
            tracing::warn!(reason, "the native approval-notice route is unavailable");
            crate::notifier::runtime::NoticeHook::unavailable(reason)
        }
    };
    // WI-988: the Windows route binds the same way — the app-owned plugin
    // adapter, the same activation sink and the fresh `osNotify` reader —
    // and decides its capability from the OS's own record for the
    // INSTALLED app: never the plugin's constant `Granted`, never a claim
    // for a development binary, and unsupported, denied and indeterminate
    // outcomes all bind the explicit unavailable hook.
    #[cfg(target_os = "windows")]
    let notice = crate::notifier::windows_notice::bind(
        app.handle(),
        crate::notifier::notice_actions::activator(Arc::downgrade(&root)),
        shell.settings.os_notify_reader(),
    );
    // WI-990: the macOS route binds the same way — the app-owned plugin
    // adapter, the same activation sink and the fresh `osNotify` reader —
    // after refusing the development build (the plugin would borrow
    // `com.apple.Terminal`'s permission there) and requiring the running
    // main bundle to identify AppRafter. The OS authorization is never a
    // bind decision: an eligible bundle binds regardless of the initial
    // answer, and every send reads it fresh, without prompting.
    #[cfg(target_os = "macos")]
    let notice = crate::notifier::macos_notice::bind(
        app.handle(),
        crate::notifier::notice_actions::activator(Arc::downgrade(&root)),
        shell.settings.os_notify_reader(),
    );
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let notice = crate::notifier::runtime::NoticeHook::unavailable(
        "no native notice route is wired on this platform",
    );
    if !shell.notifier.set_notice_hook(notice) {
        return Err(std::io::Error::other(
            "the notifier was quit before its notice hook could be wired",
        )
        .into());
    }
    // WI-812: the native notifier starts here — its one named thread, only
    // after the shell is installed and before the event loop runs: the
    // actual vault-bearing context, the shared registry, the owner-only
    // app-local-data root prepared above, the app's own clock, and the
    // payloadless emit sink. A refused or failed start is explicit and never
    // fatal: the app runs without the notifier.
    let root_pulse = Arc::downgrade(&root);
    let root_inbox = Arc::downgrade(&root);
    // WI-926: the tray's leaf wake rides the notifier's sink — a Pulse emits
    // its payloadless notice and then asks the tray's owned refresh (the
    // shared production routing helper; the sink runs outside every runtime
    // guard).
    let tray_wake = shell.tray_wake();
    if let Err(e) = shell
        .notifier
        .start(crate::notifier::runtime::RuntimeStart {
            context: shell.context.clone(),
            registry: Arc::clone(&shell.reads),
            app_data_root: local_data.clone(),
            clock: Arc::clone(&clock),
            sink: app::notifier_sink(
                move || {
                    if let Some(root) = root_pulse.upgrade() {
                        native_ui::emit_pulse_changed(&root);
                    }
                },
                move || {
                    if let Some(root) = root_inbox.upgrade() {
                        native_ui::emit_inbox_changed(&root);
                    }
                },
                tray_wake,
            ),
        })
    {
        tracing::warn!("the native notifier is not running this start: {e}");
    }
    // WI-926: the tray's owned refresh loop starts explicitly here — the only
    // start — after the shell is installed and the notifier has started. A
    // refusal is logged and honest: the app runs without the tray's refresh.
    if let Err(refusal) = shell.tray_start() {
        tracing::warn!("the tray refresh loop did not start: {refusal:?}");
    }
    // WI-949: the recovery actor installs BEFORE any native controller
    // runs — recovery and the root exist before any future close
    // interception. A refused start is logged and honest.
    if let Err(refusal) = native_ui::start_recovery(&root) {
        tracing::warn!("the tray recovery actor did not start: {refusal:?}");
    }
    // WI-949: the one native tray backend install — the explicit
    // production Linux setup's only native entry. One Shell-lifetime
    // reservation, one bounded installer thread, no respawn; a refusal
    // is logged and the app runs without the native tray.
    #[cfg(target_os = "linux")]
    if let Err(refusal) = native_ui::install_native_backend(&root_slot, &shell) {
        tracing::warn!(?refusal, "the tray backend did not install this start");
    }
    // WI-982 (ADR 0073): the same one native install on macOS and
    // Windows — the Tauri tray-icon controller over the same owner
    // lease, reservation and delivery. One Shell-lifetime attempt per
    // platform, no respawn; a refusal is logged and the app runs
    // without the native tray.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Err(refusal) = native_ui::install_native_backend(&root_slot, &shell) {
        tracing::warn!(?refusal, "the tray backend did not install this start");
    }
    // WI-954: the close coordinator binds AFTER the notifier/owner and
    // the recovery actor exist — its bounded binder thread waits for
    // the actual primary owner lease, moves it into the production
    // adapter, binds the shell's ONE shared close leaf at the real
    // seam and one-shot-starts the serialized executor. A refusal is
    // logged and honest: closes then quit through the existing drained
    // flow.
    if let Err(refusal) = native_ui::start_close_flow(&root_slot, &shell) {
        tracing::warn!(?refusal, "the close coordinator did not bind this start");
    }
    // Linux: GTK's own preference for a dark theme before anything sets it, the stored theme
    // on the window before it exists, and the desktop's colour scheme followed from here on.
    #[cfg(target_os = "linux")]
    theme::start(app.handle(), &shell.appearance);
    app::start_tickers(&shell)?;
    // R9: kubeconfig copies a crash left in the runtime dir go, off the start path.
    let sweep = std::thread::Builder::new()
        .name("runtime-sweep".into())
        .spawn({
            let context = shell.context.clone();
            // D.4a T44: before D.4a the runtime dir sat under the roaming app data dir on
            // Windows; what a crash left there is swept too (critic finding 19).
            #[cfg(windows)]
            let roamed = app
                .path()
                .app_data_dir()
                .ok()
                .map(|dir| shell.context.clone().with_runtime_dir(dir.join("run")));
            // WI-804: on Linux the runtime moved to the session dir; what a crash left in
            // the previous local-data runtime goes too — the same by-owner sweep, this
            // instance's own local data only (the override included), and a live copy's
            // pid never goes.
            #[cfg(target_os = "linux")]
            let previous = app
                .path()
                .app_local_data_dir()
                .ok()
                .map(|dir| context.clone().with_runtime_dir(dir.join("run")));
            move || {
                // A statement, not the closure's tail: a `cfg` that removes a tail expression
                // does not compile on the other OSes.
                #[cfg(windows)]
                if let Some(roamed) = &roamed {
                    app::sweep_runtime_dir(roamed);
                }
                #[cfg(target_os = "linux")]
                if let Some(previous) = &previous {
                    app::sweep_runtime_dir(previous);
                }
                app::sweep_runtime_dir(&context);
            }
        });
    if let Err(e) = sweep {
        tracing::warn!("no thread to sweep the runtime dir on ({e}); the next start tries again");
    }
    // The OS's lock and sleep signals, until a quit drops the watch. Started here, before the
    // event loop runs: macOS delivers them through it.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    shell.watch_session(|on_event| Box::new(apprafter_os_auth::watch(on_event)));
    #[cfg(unix)]
    if let Err(e) = app::quit_on_signals(app.handle(), &shell, &signals::QUIT_SIGNALS) {
        tracing::warn!("a signal will end the app without its quit sequence: {e}");
    }

    app.run(move |app, event| match event {
        RunEvent::ExitRequested { api, .. } => app::on_exit_requested(app, &shell, &api),
        RunEvent::Exit => {
            // WI-949: the root's detach, terminal fact and native stops
            // come BEFORE the shell's own resource disposal. The weak
            // slot handle upgrades only while this frame is alive; a
            // cancelled ExitRequested never reaches here — it keeps the
            // existing prevent+quit logic.
            native_ui::on_exit(&root_slot_handle);
            shell.on_exit();
        }
        _ => {}
    });
    Ok(())
}

/// The process's exit code when [`run`] returns `error`: 2 for a data-directory override the
/// app refuses ([`env::DataDirError`]), a usage error like the CLI's; 1 for anything else.
pub fn exit_code(error: &(dyn Error + 'static)) -> i32 {
    if error.is::<env::DataDirError>() {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use crate::env::DataDirError;

    /// The name people see is the configured product name everywhere but Linux, where the
    /// packaging names the product after the binary: the menu and the window title must not
    /// follow tauri.linux.conf.json5 there (they once did, and the menu said "Quit apprafter-desktop").
    #[test]
    fn the_product_name_is_the_config_s_except_in_linux_packaging() {
        let base = include_str!("../tauri.conf.json5");
        let linux = include_str!("../tauri.linux.conf.json5");
        assert!(
            base.contains(&format!("productName: \"{}\",", super::PRODUCT_NAME)),
            "tauri.conf.json5's productName is PRODUCT_NAME"
        );
        assert!(base.contains("mainBinaryName: \"apprafter-desktop\","));
        assert!(
            linux.contains("productName: \"apprafter-desktop\","),
            "on Linux the package is named after the binary"
        );
    }

    /// `run`, as this file spells it.
    fn run_fn() -> syn::ItemFn {
        let file = syn::parse_file(include_str!("lib.rs")).unwrap();
        file.items
            .into_iter()
            .find_map(|item| match item {
                syn::Item::Fn(f) if f.sig.ident == "run" => Some(f),
                _ => None,
            })
            .expect("fn run")
    }

    /// The path of the function a statement calls, through a `?`: `["app", "install"]` for
    /// `app::install(..)?;`.
    fn called(stmt: &syn::Stmt) -> Option<(Vec<String>, &syn::ExprCall)> {
        let syn::Stmt::Expr(expr, _) = stmt else {
            return None;
        };
        let expr = match expr {
            syn::Expr::Try(attempt) => &*attempt.expr,
            expr => expr,
        };
        let syn::Expr::Call(call) = expr else {
            return None;
        };
        let syn::Expr::Path(path) = &*call.func else {
            return None;
        };
        let names = path.path.segments.iter().map(|s| s.ident.to_string());
        Some((names.collect(), call))
    }

    /// The System theme on Linux needs `theme::start`: it gives the window the stored theme
    /// before the window exists, and starts the portal's watch. Without it `theme_apply`
    /// resolves System knowing nothing — light on a dark desktop, the bug it fixed — and no
    /// other test fails. So `run` calls it on Linux, with the shell's own `appearance` (the one
    /// `theme_apply` uses), once `app::install` has put the shell in place, and before
    /// `app.run`, whose event loop builds the window.
    #[test]
    fn run_starts_the_theme_on_linux_before_the_window() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let position = |name: [&str; 2]| {
            stmts
                .iter()
                .position(|stmt| called(stmt).is_some_and(|(path, _)| path == name))
                .unwrap_or_else(|| panic!("run calls {}", name.join("::")))
        };
        let install = position(["app", "install"]);
        let theme = position(["theme", "start"]);
        let window = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::MethodCall(call), _)
                    if call.method == "run")
            })
            .expect("run ends in app.run");
        assert!(
            install < theme && theme < window,
            "app::install at {install}, theme::start at {theme}, app.run at {window}"
        );
        let (_, call) = called(&stmts[theme]).unwrap();
        let cfg: Vec<String> = call
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("cfg"))
            .map(|attr| attr.meta.require_list().unwrap().tokens.to_string())
            .collect();
        assert_eq!(cfg, ["target_os = \"linux\""], "theme::start's cfg");
        let appearance = match call.args.iter().nth(1) {
            Some(syn::Expr::Reference(reference)) => match &*reference.expr {
                syn::Expr::Field(field) => matches!(
                    (&*field.base, &field.member),
                    (syn::Expr::Path(base), syn::Member::Named(member))
                        if base.path.is_ident("shell") && member == "appearance"
                ),
                _ => false,
            },
            _ => false,
        };
        assert!(appearance, "theme::start is given &shell.appearance");
    }

    /// D.4a T77: the process hardens itself before anything of the app's starts (after the
    /// DMA-BUF restart, which execs and would undo it), so before any secret.
    #[test]
    fn run_hardens_the_process_first_and_logs_it_once_logging_is_up() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let harden = stmts
            .iter()
            .position(|stmt| match stmt {
                syn::Stmt::Local(local) => local.init.as_ref().is_some_and(|init| {
                    matches!(&*init.expr, syn::Expr::Call(call)
                        if matches!(&*call.func, syn::Expr::Path(p)
                            if p.path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>()
                                == ["harden", "harden_process"]))
                }),
                _ => false,
            })
            .expect("run calls harden::harden_process");
        let runtime = stmts
            .iter()
            .position(|stmt| {
                called(stmt).is_some_and(|(path, _)| path == ["runtime", "init_runtime"])
            })
            .expect("run calls runtime::init_runtime");
        assert!(
            harden < runtime,
            "harden at {harden}, init_runtime at {runtime}"
        );
        let logging = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::Match(m), _)
                    if matches!(&*m.expr, syn::Expr::MethodCall(call) if call.method == "app_log_dir"))
            })
            .expect("run starts its log on app_log_dir");
        let logged = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["harden", "log"]))
            .expect("run logs the hardening");
        assert!(
            logging < logged,
            "the log starts at {logging}, the hardening is logged at {logged}"
        );
    }

    /// The DMA-BUF restart replaces the process: it is the first statement of `run`, before the
    /// runtime's threads, the log file or the single-instance name exist, so it throws nothing
    /// away and leaves nothing behind.
    #[test]
    fn the_graphics_workaround_is_run_s_first_statement() {
        let run = run_fn();
        let Some(syn::Stmt::Local(first)) = run.block.stmts.first() else {
            panic!("run's first statement is no `let`");
        };
        let init = first.init.as_ref().expect("a `let` with a value");
        let syn::Expr::Call(call) = &*init.expr else {
            panic!("run's first statement calls no function");
        };
        let syn::Expr::Path(path) = &*call.func else {
            panic!("run's first statement calls no path");
        };
        let names: Vec<String> = path
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        assert_eq!(
            names,
            ["env", "turn_off_dmabuf_renderer_on_nvidia_wayland"],
            "run's first statement"
        );
    }

    /// Whether `stmt` names `ident` anywhere inside it, closures included.
    fn mentions(stmt: &syn::Stmt, ident: &str) -> bool {
        struct Finder<'a>(&'a str, bool);
        impl<'ast> syn::visit::Visit<'ast> for Finder<'_> {
            fn visit_ident(&mut self, ident: &'ast proc_macro2::Ident) {
                self.1 |= ident == self.0;
            }
        }
        let mut finder = Finder(ident, false);
        syn::visit::visit_stmt(&mut finder, stmt);
        finder.1
    }

    /// WI-811 / NOTE1351: over run's own statement list — the override is prepared
    /// before the app is built; the platform local-data root is prepared from Tauri's
    /// own resolution (never a HOME fallback) immediately after that build, before the
    /// log, the settings, the runtime dir and the event loop that builds the window;
    /// and the setup closure prepares nothing itself.
    #[test]
    fn run_prepares_the_app_data_roots_before_any_window_storage() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let override_prep = stmts
            .iter()
            .position(|stmt| mentions(stmt, "data_dir_override"))
            .expect("run prepares the data-dir override");
        let built = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Local(local)
                    if local.init.as_ref().is_some_and(|init| matches!(&*init.expr,
                        syn::Expr::Try(t) if matches!(&*t.expr, syn::Expr::MethodCall(call) if call.method == "build"))))
            })
            .expect("run builds the app");
        let default_prep = stmts
            .iter()
            .position(|stmt| {
                mentions(stmt, "prepare_data_dir") && mentions(stmt, "app_local_data_dir")
            })
            .expect("run prepares the platform local-data root");
        let logging = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::Match(m), _)
                    if matches!(&*m.expr, syn::Expr::MethodCall(call) if call.method == "app_log_dir"))
            })
            .expect("run starts its log on app_log_dir");
        let settings = stmts
            .iter()
            .position(|stmt| mentions(stmt, "app_config_dir"))
            .expect("run loads the settings from the app config dir");
        let looped = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::MethodCall(call), _)
                    if call.method == "run")
            })
            .expect("run ends in app.run");
        assert!(
            override_prep < built,
            "the override is prepared at {override_prep}, the app is built at {built}"
        );
        assert!(
            default_prep == built + 1,
            "the local-data root is prepared at {default_prep}, the app is built at \
             {built}"
        );
        assert!(
            default_prep < logging && logging < settings && settings < looped,
            "the root is prepared at {default_prep}, the log starts at {logging}, the \
             settings load at {settings}, the event loop runs at {looped}"
        );
        // The setup closure builds the window and nothing else: no preparation there.
        let builder_stmt = stmts
            .iter()
            .position(|stmt| mentions(stmt, "build_main"))
            .expect("run builds the window in setup");
        assert!(
            !mentions(&stmts[builder_stmt], "prepare_data_dir"),
            "setup prepares nothing: the run body already did"
        );
        assert!(
            !mentions(&stmts[builder_stmt], "app_local_data_dir"),
            "setup names no local-data path"
        );
    }

    /// ADR 0072 (WI-868): the startup helper runs after the context is constructed
    /// (construction is not installation) and before anything live — the live-read
    /// fence, the shell's install, the notifier. Its `Ok` arm only logs verified
    /// success; its `Err` arm returns (the start ends, no context installed); and no
    /// retired cache-dir setter is named anywhere in `run`.
    #[test]
    fn run_fails_startup_when_the_no_cache_startup_cannot_complete() {
        struct Returns(bool);
        impl<'ast> syn::visit::Visit<'ast> for Returns {
            fn visit_expr_return(&mut self, _: &'ast syn::ExprReturn) {
                self.0 = true;
            }
        }
        let run = run_fn();
        let stmts = &run.block.stmts;
        /// The idents a match arm's pattern names.
        struct PatIdents(Vec<String>);
        impl<'ast> syn::visit::Visit<'ast> for PatIdents {
            fn visit_ident(&mut self, ident: &'ast proc_macro2::Ident) {
                self.0.push(ident.to_string());
            }
        }
        let context = stmts
            .iter()
            .position(|stmt| mentions(stmt, "desktop_context"))
            .expect("run builds the desktop context");
        let prepared = stmts
            .iter()
            .position(|stmt| mentions(stmt, "prepare_no_cache_startup"))
            .expect("run runs the no-cache startup helper");
        let live = stmts
            .iter()
            .position(|stmt| mentions(stmt, "live_read_permission"))
            .expect("run asks the live-read fence");
        let install = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["app", "install"]))
            .expect("run installs the shell");
        assert!(
            context < prepared && prepared < live && live < install,
            "context at {context}, the no-cache startup at {prepared}, the live fence at \
             {live}, the install at {install}"
        );
        // The retired setter is never named, in run or anywhere in this file.
        assert!(
            !run.block
                .stmts
                .iter()
                .any(|stmt| mentions(stmt, "with_kube_cache_dir")),
            "run carries no retired kube-cache-dir setter"
        );
        let syn::Stmt::Expr(syn::Expr::Match(arms), _) = &stmts[prepared] else {
            panic!("run's no-cache startup is a match");
        };
        let mut returning = 0;
        let mut ok = 0;
        for arm in &arms.arms {
            let mut returns = Returns(false);
            syn::visit::visit_arm(&mut returns, arm);
            let mut idents = PatIdents(Vec::new());
            syn::visit::visit_pat(&mut idents, &arm.pat);
            if idents.0.iter().any(|ident| ident == "Ok") {
                assert!(!returns.0, "the Ok arm stays to log verified success");
                ok += 1;
            } else {
                assert!(returns.0, "the arm naming {:?} returns", idents.0);
                returning += 1;
            }
        }
        assert_eq!(arms.arms.len(), 2, "Ok and Err");
        assert_eq!(returning, 1, "the Err arm returns");
        assert_eq!(ok, 1, "only the Ok arm stays to log");
    }

    /// R9: the kubeconfig copies a crash left in the runtime dir go at start,
    /// once, on a thread of its own (the window never waits for a slow disk), with the shell's
    /// own context, once the shell is in place and before the event loop runs.
    #[test]
    fn run_sweeps_the_runtime_dir_once_on_a_thread_of_its_own() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let sweeps: Vec<usize> = (0..stmts.len())
            .filter(|&i| mentions(&stmts[i], "sweep_runtime_dir"))
            .collect();
        let [sweep] = sweeps.as_slice() else {
            panic!("run sweeps the runtime dir once: {sweeps:?}");
        };
        let install = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["app", "install"]))
            .expect("run calls app::install");
        let window = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::MethodCall(call), _)
                    if call.method == "run")
            })
            .expect("run ends in app.run");
        assert!(
            install < *sweep && *sweep < window,
            "{install} < {sweep} < {window}"
        );
        for ident in ["Builder", "spawn", "context"] {
            assert!(
                mentions(&stmts[*sweep], ident),
                "the sweep's statement names {ident}"
            );
        }
    }

    /// WI-452: nothing on the way to the window waits for the macOS login shell. `run` starts
    /// asking it once the log is up ([`crate::env::tool_search_path`]), builds the context from
    /// what is known by then ([`crate::env::desktop_host`], which never waits), and never asks
    /// for the answer itself: no `tools.get()`, no `tool_context()`.
    #[test]
    fn run_starts_the_tool_path_probe_and_never_waits_for_it() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let first = |ident: &str| {
            stmts
                .iter()
                .position(|stmt| mentions(stmt, ident))
                .unwrap_or_else(|| panic!("run names {ident}"))
        };
        let (logging, probe, host) = (
            first("init_logging"),
            first("tool_search_path"),
            first("desktop_host"),
        );
        assert!(
            logging < probe && probe < host,
            "init_logging at {logging}, tool_search_path at {probe}, desktop_host at {host}"
        );

        /// Finds a wait for the answer: `tools.get()`, or the shell's `tool_context`.
        struct Waits(Vec<String>);
        impl<'ast> syn::visit::Visit<'ast> for Waits {
            fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
                let on_tools =
                    matches!(&*call.receiver, syn::Expr::Path(p) if p.path.is_ident("tools"));
                if call.method == "tool_context" || (on_tools && call.method == "get") {
                    self.0.push(call.method.to_string());
                }
                syn::visit::visit_expr_method_call(self, call);
            }
        }
        let mut waits = Waits(Vec::new());
        syn::visit::visit_block(&mut waits, &run.block);
        assert!(
            waits.0.is_empty(),
            "run waits for the tool search path: {:?}",
            waits.0
        );
    }

    /// Every path in `run`, and every method call on a plain name (`builder.build`), in source
    /// order, each with its line.
    #[derive(Default)]
    struct Calls(Vec<(usize, String)>);

    impl<'ast> syn::visit::Visit<'ast> for Calls {
        fn visit_path(&mut self, path: &'ast syn::Path) {
            let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
            let line = path
                .segments
                .first()
                .map_or(0, |s| s.ident.span().start().line);
            self.0.push((line, names.join("::")));
            syn::visit::visit_path(self, path);
        }

        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if let syn::Expr::Path(receiver) = &*call.receiver {
                if let Some(receiver) = receiver.path.get_ident() {
                    let line = call.method.span().start().line;
                    self.0.push((line, format!("{receiver}.{}", call.method)));
                }
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }

    /// The single-instance plugin panics while the app is built on a session bus address that
    /// does not parse (WI-456), and tests/single_instance.rs runs the lock's wiring, not `run`.
    /// So `run` is held to that wiring: it never names the plugin's crate, which only
    /// `single_instance` registers, and only behind its check; it makes the decision
    /// (`SingleInstance::for_this_launch`), registers through it (`single_instance.register`)
    /// before the app is built, and logs it (`single_instance.log`) once the log has started.
    #[test]
    fn run_registers_the_single_instance_plugin_only_behind_its_check() {
        let mut calls = Calls::default();
        syn::visit::Visit::visit_item_fn(&mut calls, &run_fn());
        let calls = calls.0;
        let plugin: Vec<_> = calls
            .iter()
            .filter(|(_, path)| path.contains("tauri_plugin_single_instance"))
            .collect();
        assert!(
            plugin.is_empty(),
            "run names the plugin's crate: {plugin:?}"
        );
        let line = |name: &str| {
            let found: Vec<usize> = calls
                .iter()
                .filter(|(_, call)| call == name)
                .map(|(line, _)| *line)
                .collect();
            assert_eq!(found.len(), 1, "run calls {name} once: {found:?}");
            found[0]
        };
        let decided = line("SingleInstance::for_this_launch");
        let registered = line("single_instance.register");
        let built = line("builder.build");
        let logging = line("runtime::init_logging");
        let logged = line("single_instance.log");
        assert!(
            decided < registered && registered < built && built < logging && logging < logged,
            "decided at {decided}, registered at {registered}, built at {built}, the log \
             started at {logging}, logged at {logged}"
        );
    }

    /// WI-812: the notifier's one thread starts only after the shell is
    /// installed and before the event loop runs — never in `setup` — with the
    /// app's own local-data root, clock and the payloadless emit sink named
    /// at the start.
    #[test]
    fn run_starts_the_notifier_after_the_shell_is_installed() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let install = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["app", "install"]))
            .expect("run calls app::install");
        let started = stmts
            .iter()
            .position(|stmt| mentions(stmt, "RuntimeStart"))
            .expect("run starts the notifier runtime");
        let looped = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::MethodCall(call), _)
                    if call.method == "run")
            })
            .expect("run ends in app.run");
        assert!(
            install < started && started < looped,
            "install at {install}, the notifier starts at {started}, app.run at {looped}"
        );
        for ident in [
            "local_data",
            "clock",
            "emit_pulse_changed",
            "emit_inbox_changed",
        ] {
            assert!(
                mentions(&stmts[started], ident),
                "the notifier's start names {ident}"
            );
        }
        // The setup closure builds the window and starts nothing.
        let builder_stmt = stmts
            .iter()
            .position(|stmt| mentions(stmt, "build_main"))
            .expect("run builds the window in setup");
        assert!(
            !mentions(&stmts[builder_stmt], "RuntimeStart"),
            "setup starts no notifier"
        );
    }

    /// WI-926: the tray's owned refresh loop starts only after the shell is
    /// installed and the notifier has started — never in `setup` — and the
    /// notifier's sink carries the tray wake, so a Pulse asks the refresh.
    #[test]
    fn run_starts_the_tray_after_the_notifier_and_its_sink_asks_it() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let install = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["app", "install"]))
            .expect("run calls app::install");
        let started = stmts
            .iter()
            .position(|stmt| mentions(stmt, "RuntimeStart"))
            .expect("run starts the notifier runtime");
        let tray_started = stmts
            .iter()
            .position(|stmt| mentions(stmt, "tray_start"))
            .expect("run starts the tray refresh");
        assert!(
            install < started && started < tray_started,
            "install at {install}, the notifier starts at {started}, the tray starts at \
             {tray_started}"
        );
        assert!(
            mentions(&stmts[started], "tray_wake"),
            "the notifier's sink carries the tray wake"
        );
        assert!(
            mentions(&stmts[started], "notifier_sink"),
            "the sink rides the shared production routing helper"
        );
        let builder_stmt = stmts
            .iter()
            .position(|stmt| mentions(stmt, "build_main"))
            .expect("run builds the window in setup");
        assert!(
            !mentions(&stmts[builder_stmt], "tray_start"),
            "setup starts no tray loop"
        );
    }

    /// WI-949: the native bridge's wiring order in `run` — the root is
    /// created before the shell is constructed and the shell binds into
    /// it before the install; the owner-loss hook binds before the
    /// notifier starts; recovery and the one Linux installer come after
    /// the tray refresh and before the theme; the run callback holds the
    /// slot only through its WEAK handle and arms the root detach before
    /// the shell's own disposal; and the setup closure still starts
    /// nothing native.
    #[test]
    fn run_wires_the_native_bridge_in_order() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let at = |ident: &str| {
            stmts
                .iter()
                .position(|stmt| mentions(stmt, ident))
                .unwrap_or_else(|| panic!("run names {ident}"))
        };
        let created = at("NativeUiRoot");
        let bound = at("bind_shell");
        let install = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["app", "install"]))
            .expect("run calls app::install");
        let hook = at("bind_terminal");
        let started = at("RuntimeStart");
        let tray_started = at("tray_start");
        let recovery = at("start_recovery");
        let installer = at("install_native_backend");
        let theme = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["theme", "start"]))
            .expect("run calls theme::start");
        let looped = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::MethodCall(call), _)
                    if call.method == "run")
            })
            .expect("run ends in app.run");
        assert!(
            created < bound && bound < install && install < hook && hook < started,
            "the root at {created}, the bind at {bound}, the install at {install}, the \
             hook at {hook}, the notifier at {started}"
        );
        assert!(
            started < tray_started
                && tray_started < recovery
                && recovery < installer
                && installer < theme
                && theme < looped,
            "the notifier at {started}, the tray at {tray_started}, recovery at \
             {recovery}, the installer at {installer}, the theme at {theme}, the loop \
             at {looped}"
        );
        // The run callback holds the slot only weakly and arms the detach
        // before the shell's own disposal.
        assert!(
            mentions(&stmts[looped], "root_slot_handle"),
            "the run callback captures the weak slot handle"
        );
        assert!(
            !mentions(&stmts[looped], "root_slot"),
            "the run callback never captures the strong slot itself"
        );
        let exit_arm = mentions(&stmts[looped], "on_exit");
        assert!(exit_arm, "the run callback arms the exit detach");
        // The setup closure builds the window and starts nothing native.
        let builder_stmt = stmts
            .iter()
            .position(|stmt| mentions(stmt, "build_main"))
            .expect("run builds the window in setup");
        for native in [
            "bind_terminal",
            "tray_start",
            "RuntimeStart",
            "start_recovery",
            "install_native_backend",
        ] {
            assert!(
                !mentions(&stmts[builder_stmt], native),
                "setup starts nothing native: {native}"
            );
        }
    }

    /// WI-954: the close flow binds in the run body, AFTER the recovery
    /// actor exists (the adapter captures the handle at construction)
    /// and after the Linux installer, before anything else follows; and
    /// the setup closure still starts nothing of the close flow.
    #[test]
    fn run_binds_the_close_flow_after_recovery_and_the_linux_installer() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let at = |ident: &str| {
            stmts
                .iter()
                .position(|stmt| mentions(stmt, ident))
                .unwrap_or_else(|| panic!("run names {ident}"))
        };
        let recovery = at("start_recovery");
        let installer = at("install_native_backend");
        let close_flow = at("start_close_flow");
        let looped = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::MethodCall(call), _)
                    if call.method == "run")
            })
            .expect("run ends in app.run");
        assert!(
            recovery < close_flow && close_flow < looped,
            "recovery at {recovery}, the close flow at {close_flow}, the loop at {looped}"
        );
        assert!(
            installer < close_flow,
            "the installer at {installer} precedes the close flow at {close_flow}"
        );
        // The setup closure builds the window and starts nothing of the
        // close flow.
        let builder_stmt = stmts
            .iter()
            .position(|stmt| mentions(stmt, "build_main"))
            .expect("run builds the window in setup");
        for close_flow_item in [
            "start_close_flow",
            "NativeCloseDeps",
            "bind_close_coordinator",
        ] {
            assert!(
                !mentions(&stmts[builder_stmt], close_flow_item),
                "setup starts nothing of the close flow: {close_flow_item}"
            );
        }
    }

    /// WI-988/WI-990: the Windows and macOS routes are wired exactly like
    /// Linux's — each its own cfg'd plugin registration on the builder,
    /// each its own cfg'd bind before the notifier starts (after the
    /// install), and the platforms with no route keep the explicit
    /// unavailable word behind a cfg that no longer names Windows or macOS.
    #[test]
    fn run_wires_the_windows_notice_route_like_the_linux_one() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        // The `cfg` tokens of a statement's attributes.
        let cfgs = |stmt: &syn::Stmt| -> Vec<String> {
            let attrs = match stmt {
                syn::Stmt::Local(local) => &local.attrs,
                _ => return Vec::new(),
            };
            attrs
                .iter()
                .filter(|attr| attr.path().is_ident("cfg"))
                .map(|attr| attr.meta.require_list().unwrap().tokens.to_string())
                .collect()
        };
        // The first statement naming every ident in `names`.
        let at = |names: &[&str]| -> usize {
            stmts
                .iter()
                .position(|stmt| names.iter().all(|name| mentions(stmt, name)))
                .unwrap_or_else(|| panic!("run names {:?}", names))
        };
        let linux_plugin = at(&["NativeNotices", "plugin"]);
        let windows_plugin = at(&["windows_notice", "plugin"]);
        let macos_plugin = at(&["macos_notice", "plugin"]);
        let linux_bind = at(&["NativeNotices", "bind"]);
        let windows_bind = at(&["windows_notice", "bind"]);
        let macos_bind = at(&["macos_notice", "bind"]);
        let install = stmts
            .iter()
            .position(|stmt| called(stmt).is_some_and(|(path, _)| path == ["app", "install"]))
            .expect("run installs the shell");
        let started = at(&["set_notice_hook"]);
        // The unavailable word's statements: the Linux bind's own refusal
        // arm, then the platforms-without-a-route fallback — which, since
        // WI-988 and WI-990, must cover neither Windows nor macOS (each of
        // those binds answers its own refusal words directly).
        let unavailable: Vec<usize> = stmts
            .iter()
            .enumerate()
            .filter(|(_, stmt)| mentions(stmt, "unavailable"))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(
            unavailable.len(),
            2,
            "the Linux refusal arm and the fallback, nothing else: {unavailable:?}"
        );
        let fallback = unavailable[1];
        assert_eq!(
            cfgs(&stmts[windows_plugin]),
            ["target_os = \"windows\""],
            "the Windows plugin rides its own cfg"
        );
        assert_eq!(
            cfgs(&stmts[macos_plugin]),
            ["target_os = \"macos\""],
            "the macOS plugin rides its own cfg"
        );
        assert_eq!(
            cfgs(&stmts[windows_bind]),
            ["target_os = \"windows\""],
            "the Windows bind rides its own cfg"
        );
        assert_eq!(
            cfgs(&stmts[macos_bind]),
            ["target_os = \"macos\""],
            "the macOS bind rides its own cfg"
        );
        assert_eq!(
            cfgs(&stmts[fallback])
                .iter()
                .map(|tokens| tokens.replace(' ', ""))
                .collect::<Vec<_>>(),
            ["not(any(target_os=\"linux\",target_os=\"windows\",target_os=\"macos\"))"],
            "the fallback no longer covers Windows or macOS"
        );
        assert!(
            linux_plugin < windows_plugin
                && windows_plugin < macos_plugin
                && macos_plugin < install
                && install < linux_bind
                && linux_bind < windows_bind
                && windows_bind < macos_bind
                && macos_bind < fallback
                && fallback < started,
            "the plugins register before the app is built; the binds decide after the \
             install and before the hook is set: linux plugin at {linux_plugin}, windows \
             plugin at {windows_plugin}, macOS plugin at {macos_plugin}, the install at \
             {install}, linux bind at {linux_bind}, windows bind at {windows_bind}, macOS \
             bind at {macos_bind}, the fallback at {fallback}, set_notice_hook at {started}"
        );
    }

    #[test]
    fn a_refused_data_dir_exits_2_and_anything_else_1() {
        let refused: Box<dyn Error> = Box::new(DataDirError::Empty);
        assert_eq!(super::exit_code(&*refused), 2);
        let other: Box<dyn Error> = "the app could not be built".into();
        assert_eq!(super::exit_code(&*other), 1);
    }

    /// D.4a T72: GDK is asked once, on the main thread, after the app is built (GTK is up)
    /// and before the event loop runs.
    #[test]
    fn run_asks_gdk_for_the_display_between_the_build_and_the_loop() {
        let run = run_fn();
        let stmts = &run.block.stmts;
        let at = |name: [&str; 2]| {
            stmts.iter().position(|stmt| match stmt {
                syn::Stmt::Local(local) => local.init.as_ref().is_some_and(|init| {
                    matches!(&*init.expr, syn::Expr::Call(call)
                        if matches!(&*call.func, syn::Expr::Path(p)
                            if p.path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>() == name))
                }),
                _ => false,
            })
        };
        let display = at(["display", "current"]).expect("run asks display::current");
        let built = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Local(local)
                    if local.init.as_ref().is_some_and(|init| matches!(&*init.expr,
                        syn::Expr::Try(t) if matches!(&*t.expr, syn::Expr::MethodCall(call) if call.method == "build"))))
            })
            .expect("run builds the app");
        let looped = stmts
            .iter()
            .position(|stmt| {
                matches!(stmt, syn::Stmt::Expr(syn::Expr::MethodCall(call), _) if call.method == "run")
            })
            .expect("run ends in app.run");
        assert!(
            built < display && display < looped,
            "{built} < {display} < {looped}"
        );
    }
}
