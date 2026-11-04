// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-804 (B83(1)/B73): where the desktop boots its runtime, and kubectl's cache inside
//! it. A small, pure selection leaf: every base path is injected (Tauri's, once the app
//! is built), nothing reads the environment, and selection probes nothing — only the
//! preparation touches the file system, along the fixed chain the selector named. On
//! Linux the session's runtime dir is the app's own child ([`APP_RUNTIME_CHILD`], the
//! Linux package name), with the data-dir override's suffix so two instances never
//! share — or sweep — one runtime; macOS and Windows have no session runtime dir, and
//! neither has a Linux session without one: the app's local data dir, as before, named
//! once at start. Both selector outputs are prepared ([`prepare_kube_cache`], through
//! [`crate::native_runtime_privacy`]): the session chain base → app child → run →
//! kube-cache, a missing or unusable session base refusing the start; the local-data
//! chain base → run → kube-cache, a first launch's missing base made owner-only from
//! the nearest existing trusted ancestor. A refusal or an OS error comes back typed for
//! the caller to fail the start on — no context is installed that carries a cache that
//! cannot be guaranteed ours, and the explicit path stands whatever the outcome: a
//! cache that cannot serve fails kubectl's own way, never a silent return to
//! `~/.kube/cache`.

use std::io;
use std::path::{Path, PathBuf};

pub use crate::native_runtime_privacy::{ChainPart, ChainRefusal};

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
    /// dir — the top of the chain [`prepare_kube_cache`] judges.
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
/// `base`), so two override instances never share one runtime, or sweep each other's
/// kubeconfigs.
pub fn app_runtime_child(base: &str, instance: &str) -> String {
    let mut child = String::from(APP_RUNTIME_CHILD);
    if let Some(suffix) = instance.strip_prefix(base) {
        child.push_str(suffix);
    }
    child
}

/// kubectl's cache inside the chosen runtime (B73): the explicit path the context
/// carries, so every kubectl call writes there and never under the home directory.
pub fn kube_cache_path(runtime: &ChosenRuntime) -> PathBuf {
    runtime.dir.join("kube-cache")
}

/// What [`prepare_kube_cache`] did before any live read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CachePrep {
    /// The selector's whole chain judged (its missing parts made owner-only), and
    /// `removed` leftover cache files swept — nested cache directories emptied with
    /// them; the cache root stays.
    Ready { removed: usize },
    /// The chain or its cache was refused ([`ChainRefusal`]). A refusal during the sweep
    /// can follow earlier deletions; the caller must fail the start instead of installing
    /// a context that carries this cache.
    Refused(ChainRefusal),
}

/// Prepares the chosen runtime's kube-cache for this start (WI-804), before any live
/// read, validating exactly the chain the selector named — never through a creating
/// helper's trust. The session chain (`base/app child/run`) refuses a missing or
/// unusable base; the local-data chain (`base/run`) makes a first launch's missing base
/// owner-only from the nearest existing trusted ancestor
/// ([`crate::native_runtime_privacy::firstlaunch_base`]); every level is judged
/// ([`crate::native_runtime_privacy::judge`]), the cache's whole tree once over, and
/// only then swept. `Ok` is [`CachePrep::Ready`]; a refusal is an `Ok`
/// [`CachePrep::Refused`]; an OS error is this function's `Err`. A mid-sweep failure can
/// follow earlier deletions inside the cache.
/// The caller fails the start on either bad outcome rather than install a context that
/// carries this cache.
pub fn prepare_kube_cache(runtime: &ChosenRuntime) -> io::Result<CachePrep> {
    let prepared = prepare_chain(runtime);
    match prepared {
        Ok(removed) => Ok(CachePrep::Ready { removed }),
        Err(crate::native_runtime_privacy::PrivacyStop::Refused(refusal)) => {
            Ok(CachePrep::Refused(refusal))
        }
        Err(crate::native_runtime_privacy::PrivacyStop::Io(e)) => Err(e),
    }
}

/// The selector's own chain, top down, then the cache whole over and swept. The run dir
/// must sit exactly where the selector put it — under the app child on the session's
/// runtime, directly under the base on the local data dir; anything else is an
/// `InvalidInput` OS error, not a silent judgement of the wrong tree.
fn prepare_chain(
    runtime: &ChosenRuntime,
) -> Result<usize, crate::native_runtime_privacy::PrivacyStop> {
    use crate::native_runtime_privacy::{judge, preflight_cache, sweep_cache, Boundary};
    let cache = kube_cache_path(runtime);
    match runtime.source {
        RuntimeSource::Session => {
            let app_child = runtime.dir.parent().ok_or_else(not_under_base)?;
            if app_child.parent().as_deref() != Some(runtime.base.as_path()) {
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
    judge(&cache, ChainPart::CacheRoot, Boundary::OwnerOnly)?;
    preflight_cache(&cache)?;
    let mut removed = 0;
    sweep_cache(&cache, &mut removed)?;
    Ok(removed)
}

/// The run dir is not where the selector names it.
fn not_under_base() -> crate::native_runtime_privacy::PrivacyStop {
    crate::native_runtime_privacy::PrivacyStop::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "the runtime dir is not the selector's chain under its base",
    ))
}
