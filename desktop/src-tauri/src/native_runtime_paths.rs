// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-804/WI-868: where the desktop boots its runtime, and the ADR 0072 no-cache startup
//! that precedes any live context. A small, pure selection leaf: every base path is
//! injected (Tauri's, once the app is built), nothing reads the environment, and
//! selection probes nothing — only the preparation touches the file system, along the
//! fixed chain the selector named. On Linux the session's runtime dir is the app's own
//! child ([`APP_RUNTIME_CHILD`], the Linux package name), with the data-dir override's
//! suffix so two instances never share one runtime; macOS and Windows have no session
//! runtime dir, and neither has a Linux session without one: the app's local data dir,
//! as before, named once at start.
//!
//! The startup order ([`prepare_no_cache_startup`], the one real helper, called by
//! `lib.rs` and pinned whole by the IPC harness) is ADR 0072's:
//!
//! 1. the chosen runtime's OWN chain is prepared — `base → app child → run` on the
//!    session's runtime (a missing or unusable base refusing the start) or
//!    `base → run` on the local data dir (a first launch's missing base made owner-only
//!    from the nearest existing trusted ancestor) — and NOTHING else: no kube-cache
//!    directory is created or swept, because the cache is retired, not reused;
//! 2. the CURRENT runtime's legacy cache root (`<chosen runtime>/kube-cache`) is retired
//!    through the landed [`crate::native_kube_cache_retirement`] leaf with
//!    [`MissingLegacyPath::EnsureTombstone`]: a directory is emptied and removed for a
//!    retained tombstone, a missing path gets its tombstone, an already-valid tombstone
//!    stands;
//! 3. the KNOWN persistent fallback's cache root (`<local data>/run/kube-cache`) is
//!    retired with [`MissingLegacyPath::LeaveAbsent`] — only when it is a distinct path:
//!    the identical local-data fallback of a local-data start is the current path and is
//!    retired once. A missing fallback chain stays absent (no chain is created just to
//!    inspect it); an existing unsafe parent or entry refuses;
//! 4. the SHARED no-cache marker is prepared from the context's immutable snapshot
//!    (`cli_core::kubectl_cache::prepare_marker`) — its location follows the
//!    configuration-root/Windows-Known-Folder policy, never the session runtime and
//!    never the Tauri local-data dir.
//!
//! Every stage's refusal or OS error is typed with its stage and path
//! ([`StartupStop`], retirement partial-failure counts included) and aborts the start
//! before any live context is installed: no readiness is logged before full success.
//! There is no fallback to kubectl's own `~/.kube/cache`, and the shared home cache is
//! never inspected or touched.

use std::path::{Path, PathBuf};

use cli_core::kubectl_cache::{prepare_marker, MarkerLocationError, MarkerPrepareError};

use crate::native_kube_cache_retirement::{
    retire_legacy_cache, MissingLegacyPath, Retirement, RetirementStop,
};
pub use crate::native_runtime_privacy::{ChainPart, ChainRefusal, PrivacyStop};

/// The app's own child of the session runtime dir: the Linux packages name the binary
/// `apprafter-desktop` (the same reason the product is so named there), and a session
/// runtime dir is per-session state, not configuration — it does not follow the
/// identifier's dots on its own.
pub const APP_RUNTIME_CHILD: &str = "apprafter-desktop";

/// The runtime dir this start uses ([`choose_runtime`]): the base it was chosen under
/// and the dir itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenRuntime {
    /// The base `dir` sits under: the session's runtime dir, or the app's local data
    /// dir — the top of the chain [`prepare_runtime_chain`] judges, and the declared
    /// base the current legacy cache hangs from.
    pub base: PathBuf,
    /// The runtime dir: `<base>/<app child>/run` on the session's runtime, `<base>/run`
    /// on the local data dir.
    pub dir: PathBuf,
    /// How `dir` was chosen — the once-start log names it.
    pub source: RuntimeSource,
}

/// How [`ChosenRuntime::dir`] was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeSource {
    /// The session's runtime dir: per-session, wiped when the session ends.
    Session,
    /// The app's local data dir: no session runtime dir was supplied — macOS, Windows,
    /// or a Linux session without one. The fallback the start log names.
    LocalData,
}

/// The runtime dir this start uses, from Tauri's bases alone. `session_runtime` is
/// `app.path().runtime_dir()` — `Some` only where the OS gives a session runtime dir
/// (Linux) — and `local_data` is `app.path().app_local_data_dir()`. `app_child` is
/// [`app_runtime_child`]'s answer, so a data-dir override instance's runtime is its own.
/// Nothing here reads the environment or probes the file system.
pub fn choose_runtime(
    session_runtime: Option<&Path>,
    local_data: &Path,
    app_child: &str,
) -> ChosenRuntime {
    match session_runtime {
        Some(session) => ChosenRuntime {
            base: session.to_path_buf(),
            dir: session.join(app_child).join("run"),
            source: RuntimeSource::Session,
        },
        None => ChosenRuntime {
            base: local_data.to_path_buf(),
            dir: local_data.join("run"),
            source: RuntimeSource::LocalData,
        },
    }
}

/// The app's child of the session runtime dir: [`APP_RUNTIME_CHILD`], plus whatever the
/// data-dir override added to the instance identifier (`.t<hash>`, the suffix
/// `env::instance_identifier` gave this instance — `instance` against the configured
/// `base`), so two override instances never share one runtime.
pub fn app_runtime_child(base: &str, instance: &str) -> String {
    let mut child = String::from(APP_RUNTIME_CHILD);
    if let Some(suffix) = instance.strip_prefix(base) {
        child.push_str(suffix);
    }
    child
}

/// The legacy cache root inside a runtime (B73's retired shape): the current runtime's
/// on the chosen runtime, and the known persistent fallback's under the app's local
/// data dir — the two exact paths startup retires, never a scan.
pub fn kube_cache_path(runtime: &ChosenRuntime) -> PathBuf {
    runtime.dir.join("kube-cache")
}

/// The known persistent fallback's legacy cache root: `<local data>/run/kube-cache` —
/// where the runtime lived before WI-804 moved it into the session's runtime dir. Its
/// declared base is the local data dir itself.
fn fallback_cache_root(local_data: &Path) -> PathBuf {
    local_data.join("run").join("kube-cache")
}

/// Prepares the chosen runtime's OWN chain, top down — and nothing else. The run dir
/// must sit exactly where the selector put it — under the app child on the session's
/// runtime, directly under the base on the local data dir; anything else is an
/// `InvalidInput` OS error, not a silent judgement of the wrong tree. The session chain
/// (`base/app child/run`) judges its base rigidly — a missing or unusable base refuses —
/// and makes its missing app child and run owner-only; the local-data chain
/// (`base/run`) makes a first launch's missing base owner-only from the nearest existing
/// trusted ancestor ([`crate::native_runtime_privacy::firstlaunch_base`]) and never
/// touches an existing base's mode. No kube-cache directory is created here and no old
/// cache is swept: retirement, not reuse, is the cache's one path (ADR 0072).
pub fn prepare_runtime_chain(runtime: &ChosenRuntime) -> Result<(), PrivacyStop> {
    use crate::native_runtime_privacy::{judge, Boundary};
    match runtime.source {
        RuntimeSource::Session => {
            let app_child = runtime.dir.parent().ok_or_else(not_under_base)?;
            if app_child.parent() != Some(runtime.base.as_path()) {
                return Err(not_under_base());
            }
            judge(&runtime.base, ChainPart::Base, Boundary::RigidBase)?;
            judge(app_child, ChainPart::AppChild, Boundary::Ours)?;
            judge(&runtime.dir, ChainPart::Runtime, Boundary::OwnerOnly)?;
        }
        RuntimeSource::LocalData => {
            let base = runtime.dir.parent().ok_or_else(not_under_base)?;
            if base != runtime.base.as_path() {
                return Err(not_under_base());
            }
            crate::native_runtime_privacy::firstlaunch_base(base)?;
            judge(&runtime.dir, ChainPart::Runtime, Boundary::OwnerOnly)?;
        }
    }
    Ok(())
}

/// Why [`prepare_no_cache_startup`] aborted, typed by stage. Every variant aborts the
/// start before any live context is installed; a retirement stop carries its
/// partial-failure shape (how many files a mid-sweep stop already removed) unchanged
/// from the leaf.
pub enum StartupStop {
    /// The chosen runtime's own chain was refused or could not be made
    /// ([`prepare_runtime_chain`]): the selected base and runtime dir are carried so the
    /// start's error names both, beside the unchanged typed [`PrivacyStop`] cause (the
    /// exact offending entry of a bare OS error may not be known and is not claimed).
    RuntimeChain {
        /// The declared base the selector chose (`chosen.base`).
        base: PathBuf,
        /// The chosen runtime dir (`chosen.dir`).
        runtime: PathBuf,
        /// The privacy leaf's typed refusal or OS error, unchanged.
        cause: PrivacyStop,
    },
    /// The CURRENT runtime's legacy cache could not be retired
    /// (`<chosen runtime>/kube-cache`, `EnsureTombstone`).
    RetireCurrent(RetirementStop),
    /// The KNOWN fallback's legacy cache (a path distinct from the current one) could
    /// not be retired (`<local data>/run/kube-cache`, `LeaveAbsent`).
    RetireFallback(RetirementStop),
    /// The context's immutable marker location is itself refused (a relative root left
    /// unanchored, an unusable Windows default).
    MarkerLocation(MarkerLocationError),
    /// The shared marker could not be prepared at its resolved location.
    MarkerPrepare(MarkerPrepareError),
}

/// The stage summary is written by hand: `io::Error` HAS a `Debug`, but the privacy
/// leaf's `PrivacyStop` (refusal or `io::Error`) does not derive one — so each stage
/// names itself, the selected paths where they exist, and the cause's own words.
impl std::fmt::Debug for StartupStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn cause_words(cause: &PrivacyStop) -> String {
            match cause {
                PrivacyStop::Refused(r) => format!("refused: {r:?}"),
                PrivacyStop::Io(e) => format!("io error: {e}"),
            }
        }
        match self {
            Self::RuntimeChain {
                base,
                runtime,
                cause,
            } => write!(
                f,
                "RuntimeChain(base {:?}, runtime {:?}: {})",
                base.display(),
                runtime.display(),
                cause_words(cause)
            ),
            Self::RetireCurrent(stop) => write!(f, "RetireCurrent({stop:?})"),
            Self::RetireFallback(stop) => write!(f, "RetireFallback({stop:?})"),
            Self::MarkerLocation(e) => write!(f, "MarkerLocation({e})"),
            Self::MarkerPrepare(e) => write!(f, "MarkerPrepare({e})"),
        }
    }
}

/// What the verified-successful startup preparation did, one field per stage — what the
/// once-start log names after every stage has passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupPrep {
    /// The current runtime's legacy cache outcome (`EnsureTombstone`).
    pub current: Retirement,
    /// The known fallback's outcome, only when its path is distinct from the current
    /// one (`LeaveAbsent`); `None` when the two coincide and the retirement ran once.
    pub fallback: Option<Retirement>,
    /// The shared marker's path, as prepared and validated.
    pub marker_path: PathBuf,
}

/// The one real startup helper (ADR 0072's order, called by `lib.rs` and pinned whole
/// by the IPC harness): prepare the chosen runtime's own chain, retire the current
/// runtime's legacy cache with a retained tombstone, retire the KNOWN fallback's legacy
/// cache when its path is distinct (a missing fallback stays absent — no chain is
/// created just to inspect it), and finally prepare the SHARED no-cache marker from
/// `context`'s immutable snapshot. No ambient reads: the runtime bases, the local data
/// dir and the context are injected by the caller. Any stage's refusal is typed with
/// its stage and path and aborts before the caller installs the live context; there is
/// no retry, no fallback, no silent success.
pub fn prepare_no_cache_startup(
    runtime: &ChosenRuntime,
    local_data: &Path,
    context: &apprafter_core::Context,
) -> Result<StartupPrep, StartupStop> {
    // 1. The runtime chain the selector named — nothing beyond it is prepared. A refusal
    //    carries the selected base and runtime beside the leaf's typed cause.
    prepare_runtime_chain(runtime).map_err(|cause| StartupStop::RuntimeChain {
        base: runtime.base.clone(),
        runtime: runtime.dir.clone(),
        cause,
    })?;
    // 2. The current runtime's legacy cache root: retired to a retained tombstone.
    let current = retire_legacy_cache(
        &runtime.base,
        &kube_cache_path(runtime),
        MissingLegacyPath::EnsureTombstone,
    )
    .map_err(StartupStop::RetireCurrent)?;
    // 3. The known persistent fallback — only when it is a DIFFERENT exact path. An
    //    identical fallback (a local-data start) is the current one, retired above; an
    //    unused missing fallback stays absent, its chain never conjured for inspection.
    let fallback_root = fallback_cache_root(local_data);
    let fallback = if fallback_root == kube_cache_path(runtime) {
        None
    } else {
        Some(
            retire_legacy_cache(local_data, &fallback_root, MissingLegacyPath::LeaveAbsent)
                .map_err(StartupStop::RetireFallback)?,
        )
    };
    // 4. The shared no-cache marker, from the context's immutable snapshot — its
    //    location follows the configuration-root/Windows-Known-Folder policy, never the
    //    session runtime and never the Tauri local-data dir.
    let location = context
        .marker_location()
        .map_err(|e| StartupStop::MarkerLocation(e.clone()))?;
    let prepared = prepare_marker(location).map_err(StartupStop::MarkerPrepare)?;
    Ok(StartupPrep {
        current,
        fallback,
        marker_path: prepared.path().to_path_buf(),
    })
}

/// The run dir is not where the selector names it.
fn not_under_base() -> PrivacyStop {
    PrivacyStop::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "the runtime dir is not the selector's chain under its base",
    ))
}
