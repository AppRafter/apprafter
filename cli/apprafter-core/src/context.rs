// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The inputs of every core operation (ADR 0067 §2).
//!
//! The CLI builds a [`Context`] once from its environment
//! ([`Context::from_cli_env`]). The desktop app builds one from an
//! allow-list of its environment under a [`DesktopPolicy`], plus what only
//! its process knows ([`DesktopHost`]: the tool search path and its runtime
//! dir) ([`Context::from_desktop_env`]); tests that need an explicit store
//! root and API base use [`Context::for_desktop`]. It carries:
//!
//! - the target store root and the Hetzner API base;
//! - the CLI-only overrides ([`CliOverrides`]: `HCLOUD_TOKEN`,
//!   `APPRAFTER_AGE_KEY`, `CUE_BIN`), never read for the desktop;
//! - the one door to the store's secrets, [`Context::secrets`], built per call from the store
//!   root and the age key path;
//! - how a locked store's secrets open in this client ([`VaultAccess`], D.4a §3.3):
//!   [`NoVaultAccess`] from every builder, which refuses, until the client injects its own
//!   ([`Context::with_vault_access`]);
//! - how this computer's Windows Hello keys are deleted when `lock off` removes a vault
//!   ([`HelloKeys`], D.4b B25): [`NoHelloKeys`] from every builder until d4b-w2
//!   ([`Context::with_hello_keys`]);
//! - the home directory (the age key's default, the `~/` of shown paths),
//!   the age key path, the tool search path and where it came from
//!   ([`PathSource`]), a private runtime dir, and on Linux and macOS where a
//!   terminal's holder keeps its endpoint ([`Context::holder_base`]);
//! - a request timeout, the `no_ping` switch, and the one HTTP agent every
//!   network client is built on (connect, read and write bounded by the
//!   request timeout, names resolved by a [`DeadlineResolver`]).

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cli_core::kubectl_cache::{
    marker_location_for_explicit_root, resolve_marker_location, ConfigRootProvenance,
    MarkerLocation, MarkerLocationError,
};
use cli_core::target::TargetStorePaths;
use cli_providers::hetzner_cloud::kubeconfig::SSH_PRIVATE_KEY_ENV;
use cli_providers::hetzner_cloud::HetznerCloudClient;
use cli_providers::hetzner_cloud::SKIP_NODE_SWAP_ENV;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::env::EnvSource;
use crate::error::{CoreError, CoreResult};
use crate::lock::facts::{HelloKeys, NoHelloKeys};
#[cfg(any(test, feature = "test-support"))]
use crate::lock::FaultPoint;
use crate::lock::{HolderBase, HolderBaseSource};
use crate::net::DeadlineResolver;
use crate::secrets::{NoVaultAccess, SecretStore, VaultAccess};
use crate::tools::ToolResolver;
#[cfg(any(test, feature = "test-support"))]
use crate::vault::KdfPolicy;

/// Points every Hetzner call at another base URL (integration tests).
pub const HCLOUD_BASE_URL_ENV: &str = "APPRAFTER_HCLOUD_BASE_URL";

/// How long one network request may take: connect, each read and each write, and a name
/// lookup, each bounded by it.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// The tool search path variable.
pub const PATH_ENV: &str = "PATH";

/// The fence the CLI's callers set (`platform-cli/src/sandbox.rs`): in an `insecure-fast-kdf`
/// build its directories are also where a password slot may be created (D.4a T23).
pub const SANDBOX_ENV: &str = "APPRAFTER_SANDBOX";

/// A string whose `Debug` never shows the value and whose memory is zeroed on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(Zeroizing<String>);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        SecretString(Zeroizing::new(value.into()))
    }

    /// The secret itself — call only where it is used.
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

/// The desktop hands its `Zeroizing` token straight in, without an unzeroed copy.
impl From<Zeroizing<String>> for SecretString {
    fn from(value: Zeroizing<String>) -> Self {
        SecretString(value)
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

/// Inputs that redirect credentials. Read by the CLI's builder only: a
/// desktop process may inherit `HCLOUD_TOKEN` from the terminal it was
/// started from, and every cluster tab would then act on that one provider
/// project (ADR 0067 §2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOverrides {
    /// `HCLOUD_TOKEN`, when set and non-empty. Outranks the stored token.
    pub hetzner_token: Option<SecretString>,
    /// `APPRAFTER_AGE_KEY` when set (even empty): the age key path, verbatim
    /// (`cli_core::secrets::age_key_path_from`).
    pub age_key: Option<PathBuf>,
    /// `CUE_BIN` when set (even empty), as `cue::cue_bin` reads it.
    pub cue_bin: Option<PathBuf>,
    /// `APPRAFTER_SSH_PRIVATE_KEY` when set (even empty), verbatim: the key `node status`
    /// connects with ([`Context::ssh_identity`]), read as
    /// `cli_providers::hetzner_cloud::default_ssh_identity_path` reads it (B15).
    pub ssh_private_key: Option<PathBuf>,
    /// `APPRAFTER_SKIP_NODE_SWAP` set, to anything (even empty): `node status` reports the
    /// skipped verdict for a node without live swap (B15). The desktop never sets it.
    pub skip_node_swap: bool,
    /// `GITHUB_TOKEN` (else `GH_TOKEN`), trimmed and non-empty: optional bearer token for
    /// upstream GitHub API tag lookups in `channel_latest`. Never read for the desktop.
    pub github_token: Option<SecretString>,
}

/// Read an optional GitHub API token (`GITHUB_TOKEN`, falling back to `GH_TOKEN`) through
/// an explicit [`EnvSource`], trimming whitespace and skipping blank values.
pub fn github_token_from_env(env: &dyn EnvSource) -> Option<SecretString> {
    ["GITHUB_TOKEN", "GH_TOKEN"].into_iter().find_map(|key| {
        env.var(key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(SecretString::new)
    })
}

/// Whether `ssh` may use an agent and the person's SSH configuration (B15, B68): the CLI's
/// `Inherit` — its ssh is the person's own, today's argv; the desktop's `Withhold` (owner
/// answer O-d3): no configuration file and no agent, on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshAgentPolicy {
    Inherit,
    Withhold,
}

/// How `ssh` treats a node's host key (B15, B68): the CLI's `AcceptNew` records a first key in
/// the target's known_hosts and refuses a changed one; the desktop's `KnownOnly` accepts only
/// a key already recorded there, writes none and keeps no connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyPolicy {
    AcceptNew,
    KnownOnly,
}

/// Where the tool search path came from (shown by the toolchain panel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PathSource {
    /// The client's own `PATH` (the CLI; the desktop on Linux and Windows).
    Environment,
    /// The account's login shell (the desktop on macOS).
    LoginShell,
    /// A fixed default, because the login shell gave none (the desktop on macOS).
    Fallback,
    /// Set by the caller ([`Context::for_desktop`], [`Context::with_tool_search_path`]).
    Explicit,
}

/// What only the desktop process knows when it builds its context.
#[derive(Debug, Clone)]
pub struct DesktopHost {
    /// `<desktop data dir>/run`.
    pub runtime_dir: PathBuf,
    /// The allow-listed `PATH` (Linux and Windows) or the login-shell probe's (macOS).
    pub tool_search_path: OsString,
    pub tool_search_path_source: PathSource,
}

/// What the desktop allows itself to read from its environment (ADR 0067 §2).
///
/// Through its [`EnvSource`] a release build reads only `APPRAFTER_CONFIG_DIR`;
/// a test build (walks and CI, cargo feature `test-build` in desktop/) also
/// reads `APPRAFTER_HCLOUD_BASE_URL`, to point the Hetzner API at a loopback
/// mock. When `APPRAFTER_CONFIG_DIR` is unset, the default store root comes
/// from the platform config directory (HOME / XDG_CONFIG_HOME on Unix, via
/// `dirs`), exactly as for the CLI — that is what keeps both clients on the
/// same store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopPolicy {
    pub loopback_api_base: bool,
    /// Whether `APPRAFTER_SANDBOX` is read as the fence of the fast key derivation (D.4a T8):
    /// a test build's policy only, and only in an `insecure-fast-kdf` build; otherwise the
    /// name is never looked up.
    pub kdf_sandbox: bool,
}

impl DesktopPolicy {
    pub const RELEASE: DesktopPolicy = DesktopPolicy {
        loopback_api_base: false,
        kdf_sandbox: false,
    };
    pub const TEST_BUILD: DesktopPolicy = DesktopPolicy {
        loopback_api_base: true,
        kdf_sandbox: true,
    };
}

/// What [`is_loopback_http`] accepts, in words, for the refusal message.
const LOOPBACK_HTTP_FORMS: &str =
    "a test build accepts only http://127.0.0.1[:port] or http://[::1][:port], \
     optionally followed by a /path";

/// `http://127.0.0.1` or `http://[::1]`, then nothing or `:` and a port of
/// one to five ASCII digits in 1..=65535, then nothing or a `/` path. No TLS
/// (a mock), no userinfo, no `?` or `#` straight after the authority, and
/// no `localhost`: a name goes through getaddrinfo, which is not bound to
/// answer with a loopback address (a resolver that misses it in /etc/hosts
/// may try the search domains). The walks' mockito server binds 127.0.0.1.
/// The scheme is matched case-sensitively on purpose: the value is ours to
/// write.
fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let Some(tail) = rest
        .strip_prefix("127.0.0.1")
        .or_else(|| rest.strip_prefix("[::1]"))
    else {
        return false;
    };
    let port = tail.find('/').map_or(tail, |path| &tail[..path]);
    port.is_empty() || port.strip_prefix(':').is_some_and(is_port)
}

/// One to five ASCII digits naming a port in 1..=65535.
fn is_port(digits: &str) -> bool {
    (1..=5).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && digits
            .parse::<u32>()
            .is_ok_and(|p| (1..=65535).contains(&p))
}

/// The resolved-or-refused ADR-0072 marker location a builder snapshots: the immutable
/// input every managed kubectl command's preparation judges before spawn.
type MarkerSnapshot = Result<MarkerLocation, MarkerLocationError>;

/// What a builder resolves once from its sanctioned inputs and hands to
/// [`Context::assemble`]: where short-lived files live, and where the shared no-cache
/// marker was snapshotted (or why its resolution refused).
struct Snapshot {
    runtime_dir: PathBuf,
    marker_location: MarkerSnapshot,
}

/// Everything a core operation may read besides its own arguments.
#[derive(Debug, Clone)]
pub struct Context {
    config_root: PathBuf,
    hcloud_base_url: String,
    overrides: CliOverrides,
    home_dir: Option<PathBuf>,
    tool_search_path: OsString,
    tool_search_path_source: PathSource,
    age_key_path: PathBuf,
    runtime_dir: PathBuf,
    request_timeout: Duration,
    /// kubectl's cache, as ADR-0072's shared no-cache marker: the immutable location
    /// resolved once here at builder time from the sanctioned inputs — `Ok`, the retained
    /// marker path (`<config root>/run/kubectl-no-cache`; the Windows platform default
    /// under LocalAppData's store tag); `Err`, the typed reason a managed kubectl
    /// command's preparation refuses with. Runtime, holder and tool overrides never move
    /// or recompute it, and there is no optional unprotected command: a refused location
    /// refuses every managed command.
    marker_location: MarkerSnapshot,
    no_ping: bool,
    /// Whether `ssh` may use an agent (B15, B68): the CLI's builder sets `Inherit`; every
    /// other builder leaves `Withhold`.
    ssh_agent: SshAgentPolicy,
    /// How `ssh` treats a node's host key (B15, B68): the CLI's builder sets `AcceptNew`;
    /// every other builder leaves `KnownOnly`.
    host_keys: HostKeyPolicy,
    /// How a locked store's secrets open here (D.4a T12): the client's, else `NoVaultAccess`.
    vault_access: Arc<dyn VaultAccess>,
    /// How this computer's Windows Hello keys are deleted (D.4b B25): the client's, else
    /// `NoHelloKeys`.
    hello_keys: Arc<dyn HelloKeys>,
    /// Where a terminal's unlock holder keeps its endpoint (D.4a T49): the CLI's, from its
    /// environment; `None` on Windows (a pipe) and for the desktop (no holder).
    holder_base: Option<HolderBase>,
    /// Where an `insecure-fast-kdf` build may create a password slot (D.4a T23, critic S2).
    insecure_kdf_roots: Vec<PathBuf>,
    /// The KDF policy an in-process test runs the lock flows under (`test-support`).
    #[cfg(any(test, feature = "test-support"))]
    kdf_policy: Option<&'static KdfPolicy>,
    /// The step an in-process test interrupts a lock flow at (`test-support`, critic G12).
    #[cfg(any(test, feature = "test-support"))]
    fault: Option<FaultPoint>,
    /// Rebuilt by [`Context::with_request_timeout`].
    http: ureq::Agent,
}

/// The agent every network client of the core is built on: the whole request (redirects and
/// the body included) bounded by `timeout`, as are connect, each read and each write, and
/// names resolved within it. The overall bound is what stops a server or middlebox that drips
/// a byte at a time: `timeout_read` bounds each read alone, and a blocking request cannot be
/// cancelled.
fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .resolver(DeadlineResolver::new(timeout))
        .build()
}

impl Context {
    /// The CLI's context, read from its environment exactly as the CLI read
    /// these values before the core existed:
    /// - `APPRAFTER_CONFIG_DIR` (non-empty, verbatim) or the platform config
    ///   dir + `apprafter`;
    /// - `APPRAFTER_HCLOUD_BASE_URL` when set (even empty), else the real API;
    /// - `HCLOUD_TOKEN` when set and non-empty;
    /// - `APPRAFTER_AGE_KEY` and `CUE_BIN` when set, even empty;
    /// - `PATH` (raw, through [`EnvSource::var_os`]) as the tool search path.
    /// - `APPRAFTER_SANDBOX`, in an `insecure-fast-kdf` build only, as
    ///   [`Context::insecure_kdf_roots`].
    /// - `XDG_RUNTIME_DIR` (Linux, macOS) and `TMPDIR` (macOS), when absolute, for the
    ///   holder's base ([`Context::holder_base`]).
    ///
    /// The home directory comes from `cli_core::paths::home_dir()`; the
    /// runtime dir is `<config_root>/run`.
    pub fn from_cli_env(env: &dyn EnvSource) -> CoreResult<Self> {
        // ADR 0072: the raw override is captured once; its presence is the marker's
        // provenance, collapsed exactly as `config_root_from_override` collapses it — no
        // override or an empty one is the platform default, a non-empty one is verbatim.
        let raw_config_dir = env.var(cli_core::CONFIG_DIR_ENV);
        let config_root = cli_core::target::config_root_from_override(raw_config_dir.clone())?;
        let provenance = match raw_config_dir.as_deref() {
            None | Some("") => ConfigRootProvenance::PlatformDefault,
            Some(_) => ConfigRootProvenance::NonEmptyOverride,
        };
        // The marker's Windows platform default needs the machine-local data dir as its
        // declared base (WI-866); captured once here and reused by the runtime-dir
        // calculation below, whose semantics are unchanged.
        #[cfg(windows)]
        let windows_local_data_dir = if provenance == ConfigRootProvenance::PlatformDefault {
            cli_core::paths::local_data_dir()
        } else {
            None
        };
        #[cfg(not(windows))]
        let windows_local_data_dir: Option<PathBuf> = None;
        // A relative root is anchored once, at snapshot time, against the current
        // directory (the sanctioned boundary; WI-866): a lookup failure propagates —
        // there is no fallback location.
        let working_dir = if config_root.is_absolute() {
            None
        } else {
            Some(
                cli_core::paths::current_dir()
                    .map_err(|e| CoreError::from(cli_core::CliError::Io(e)))?,
            )
        };
        let marker_location = resolve_marker_location(
            &config_root,
            provenance,
            windows_local_data_dir.as_deref(),
            working_dir.as_deref(),
        );
        let hcloud_base_url = env
            .var(HCLOUD_BASE_URL_ENV)
            .unwrap_or_else(|| cli_providers::hetzner_cloud::DEFAULT_BASE_URL.to_string());
        let overrides = CliOverrides {
            hetzner_token: env
                .var(cli_core::HCLOUD_TOKEN_ENV)
                .filter(|t| !t.is_empty())
                .map(SecretString::new),
            age_key: env.var(cli_core::secrets::AGE_KEY_ENV).map(PathBuf::from),
            cue_bin: env.var(cli_core::cue::CUE_BIN_ENV).map(PathBuf::from),
            ssh_private_key: env.var(SSH_PRIVATE_KEY_ENV).map(PathBuf::from),
            skip_node_swap: env.var_os(SKIP_NODE_SWAP_ENV).is_some(),
            github_token: github_token_from_env(env),
        };
        let home_dir = cli_core::paths::home_dir();
        // D.4a T44: on Windows, with no store variable, under Local AppData (never roamed or
        // redirected to a share), one directory per store root; else `<root>/run`. The
        // machine-local data dir was captured once above for the marker's platform default.
        #[cfg(windows)]
        let runtime_dir = match (raw_config_dir.as_deref(), windows_local_data_dir.as_ref()) {
            (None, Some(local)) => {
                use sha2::{Digest, Sha256};
                let digest = Sha256::digest(config_root.as_os_str().to_string_lossy().as_bytes());
                let tag: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
                local.join("apprafter").join("run").join(tag)
            }
            _ => config_root.join("run"),
        };
        #[cfg(not(windows))]
        let runtime_dir = config_root.join("run");
        #[cfg(target_os = "macos")]
        let darwin = cli_core::paths::darwin_user_temp_dir;
        #[cfg(not(target_os = "macos"))]
        let darwin = || None;
        let holder_base = holder_base_for(HolderOs::CURRENT, env, &config_root, darwin);
        let ctx = Self::assemble(
            config_root,
            hcloud_base_url,
            overrides,
            home_dir,
            env.var_os(PATH_ENV).unwrap_or_default(),
            PathSource::Environment,
            Snapshot {
                runtime_dir,
                marker_location,
            },
        );
        // D.4a T23: a feature build creates a password slot only under the CLI's fence; a
        // release build reads nothing here, and its list stays empty.
        #[cfg(feature = "insecure-fast-kdf")]
        let ctx = Context {
            insecure_kdf_roots: env
                .var_os(SANDBOX_ENV)
                .map(|v| std::env::split_paths(&v).collect())
                .unwrap_or_default(),
            ..ctx
        };
        // B15: the CLI's ssh is the person's own — their agent and configuration, a first host
        // key recorded in the target's known_hosts — exactly as before the core (B68).
        let ctx = Context {
            ssh_agent: SshAgentPolicy::Inherit,
            host_keys: HostKeyPolicy::AcceptNew,
            ..ctx
        };
        Ok(ctx.with_holder_base(holder_base))
    }

    /// The desktop's context, read from an allow-list of its environment.
    /// Through `env` it reads only `APPRAFTER_CONFIG_DIR` and, under
    /// [`DesktopPolicy::TEST_BUILD`] only, `APPRAFTER_HCLOUD_BASE_URL`, which
    /// must then be a loopback `http://` URL. The store root is resolved
    /// exactly as the CLI resolves it — `APPRAFTER_CONFIG_DIR`, else the
    /// platform config directory (HOME / XDG_CONFIG_HOME on Unix, via `dirs`) +
    /// `apprafter` — so both clients open the same target store. A release
    /// build never looks at `APPRAFTER_HCLOUD_BASE_URL`, so one exported for
    /// the CLI in the shell it starts from is no error. Every CLI override
    /// (`HCLOUD_TOKEN`, `APPRAFTER_AGE_KEY`, `CUE_BIN`, `APPRAFTER_SSH_*`,
    /// `APPRAFTER_SERVER_TYPE`) is ignored: a desktop started from a terminal
    /// inherits them, and every tab would then act on that one provider
    /// project. The tool search path and the runtime dir come from `host`. Under a policy with
    /// [`DesktopPolicy::kdf_sandbox`], in an `insecure-fast-kdf` build (the desktop's test
    /// build), it also reads `APPRAFTER_SANDBOX`, as [`Context::insecure_kdf_roots`] (D.4a T8).
    pub fn from_desktop_env(
        env: &dyn EnvSource,
        policy: DesktopPolicy,
        host: DesktopHost,
    ) -> CoreResult<Self> {
        // ADR 0072: the raw override is captured once and its provenance collapsed exactly
        // as `config_root_from_override` collapses it; the marker's Windows platform
        // default reuses the machine-local data dir (WI-866), and a relative root anchors
        // against the current directory once — a lookup failure propagates without
        // fallback. The desktop's runtime dir stays the host's, untouched by any of this.
        let raw_config_dir = env.var(cli_core::CONFIG_DIR_ENV);
        let config_root = cli_core::target::config_root_from_override(raw_config_dir.clone())?;
        let provenance = match raw_config_dir.as_deref() {
            None | Some("") => ConfigRootProvenance::PlatformDefault,
            Some(_) => ConfigRootProvenance::NonEmptyOverride,
        };
        #[cfg(windows)]
        let windows_local_data_dir = if provenance == ConfigRootProvenance::PlatformDefault {
            cli_core::paths::local_data_dir()
        } else {
            None
        };
        #[cfg(not(windows))]
        let windows_local_data_dir: Option<PathBuf> = None;
        let working_dir = if config_root.is_absolute() {
            None
        } else {
            Some(
                cli_core::paths::current_dir()
                    .map_err(|e| CoreError::from(cli_core::CliError::Io(e)))?,
            )
        };
        let marker_location = resolve_marker_location(
            &config_root,
            provenance,
            windows_local_data_dir.as_deref(),
            working_dir.as_deref(),
        );
        let inherited_base = if policy.loopback_api_base {
            env.var(HCLOUD_BASE_URL_ENV)
        } else {
            None
        };
        let hcloud_base_url = match inherited_base {
            // The refusal names what is accepted, never the value: it may
            // carry userinfo, and the message reaches the UI.
            Some(url) if !is_loopback_http(&url) => {
                return Err(CoreError::UnsafeOverride {
                    var: HCLOUD_BASE_URL_ENV,
                    reason: LOOPBACK_HTTP_FORMS.to_string(),
                });
            }
            Some(url) => url,
            None => cli_providers::hetzner_cloud::DEFAULT_BASE_URL.to_string(),
        };
        let home_dir = cli_core::paths::home_dir();
        let ctx = Self::assemble(
            config_root,
            hcloud_base_url,
            CliOverrides::default(),
            home_dir,
            host.tool_search_path,
            host.tool_search_path_source,
            Snapshot {
                runtime_dir: host.runtime_dir,
                marker_location,
            },
        );
        // D.4a T8: the desktop's test build creates a password slot only under its fence,
        // which its allow-list answers in a test build alone. The name is asked for only under
        // a policy that wants it, so a release build never looks it up, and its list stays
        // empty; a test build without it has no fence (L5).
        #[cfg(feature = "insecure-fast-kdf")]
        let ctx = if policy.kdf_sandbox {
            Context {
                insecure_kdf_roots: env
                    .var_os(SANDBOX_ENV)
                    .map(|v| std::env::split_paths(&v).collect())
                    .unwrap_or_default(),
                ..ctx
            }
        } else {
            ctx
        };
        Ok(ctx)
    }

    /// A desktop context from an explicit store root and API base, and no
    /// CLI overrides — whatever the process inherited: no home, an empty
    /// tool search path ([`PathSource::Explicit`]), the runtime dir
    /// `<config_root>/run`. For tests and callers that already hold both;
    /// the app itself uses [`Context::from_desktop_env`].
    pub fn for_desktop(config_root: PathBuf, hcloud_base_url: impl Into<String>) -> Self {
        let runtime_dir = config_root.join("run");
        // ADR 0072: the explicit-root marker, computed purely from the given root — no
        // ambient lookup of any kind. A relative unanchored root stays a typed refusal in
        // the field until a cluster command's preparation refuses with it; this
        // constructor remains pure and infallible.
        let marker_location = marker_location_for_explicit_root(&config_root, None);
        Self::assemble(
            config_root,
            hcloud_base_url.into(),
            CliOverrides::default(),
            None,
            OsString::new(),
            PathSource::Explicit,
            Snapshot {
                runtime_dir,
                marker_location,
            },
        )
    }

    fn assemble(
        config_root: PathBuf,
        hcloud_base_url: String,
        overrides: CliOverrides,
        home_dir: Option<PathBuf>,
        tool_search_path: OsString,
        tool_search_path_source: PathSource,
        snapshot: Snapshot,
    ) -> Self {
        let age_key_path =
            cli_core::secrets::age_key_path_from(overrides.age_key.as_deref(), home_dir.as_deref());
        Context {
            config_root,
            hcloud_base_url,
            overrides,
            home_dir,
            tool_search_path,
            tool_search_path_source,
            age_key_path,
            runtime_dir: snapshot.runtime_dir,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            marker_location: snapshot.marker_location,
            no_ping: false,
            // The strict pair unless the CLI's builder says otherwise: a context built any other
            // way never lets ssh use an agent or write a host key.
            ssh_agent: SshAgentPolicy::Withhold,
            host_keys: HostKeyPolicy::KnownOnly,
            vault_access: Arc::new(NoVaultAccess),
            hello_keys: Arc::new(NoHelloKeys),
            holder_base: None,
            insecure_kdf_roots: Vec::new(),
            #[cfg(any(test, feature = "test-support"))]
            kdf_policy: None,
            #[cfg(any(test, feature = "test-support"))]
            fault: None,
            http: http_agent(DEFAULT_REQUEST_TIMEOUT),
        }
    }

    /// Skip every provider round-trip that only verifies (the CLI's `--no-ping`).
    pub fn with_no_ping(mut self, no_ping: bool) -> Self {
        self.no_ping = no_ping;
        self
    }

    /// The bound of one network request; the HTTP agent is rebuilt with it.
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self.http = http_agent(timeout);
        self
    }

    /// The home directory; the age key path follows it unless `APPRAFTER_AGE_KEY` overrides it.
    pub fn with_home_dir(mut self, home: Option<PathBuf>) -> Self {
        self.age_key_path = cli_core::secrets::age_key_path_from(
            self.overrides.age_key.as_deref(),
            home.as_deref(),
        );
        self.home_dir = home;
        self
    }

    pub fn with_tool_search_path(mut self, path: OsString, source: PathSource) -> Self {
        self.tool_search_path = path;
        self.tool_search_path_source = source;
        self
    }

    pub fn with_runtime_dir(mut self, dir: PathBuf) -> Self {
        self.runtime_dir = dir;
        self
    }

    /// How a locked store's secrets open in this client (D.4a §3.3): the CLI's prompt and its
    /// terminal's window (d4a-d, d4a-e), the desktop's held key (d4a-g), a test's fixed key.
    pub fn with_vault_access(mut self, access: Arc<dyn VaultAccess>) -> Self {
        self.vault_access = access;
        self
    }

    pub fn vault_access(&self) -> &Arc<dyn VaultAccess> {
        &self.vault_access
    }

    /// How this computer's Windows Hello keys are deleted when `lock off` removes a vault
    /// (D.4b B25): d4b-w2's client; a test's recorder.
    pub fn with_hello_keys(mut self, keys: Arc<dyn HelloKeys>) -> Self {
        self.hello_keys = keys;
        self
    }

    pub fn hello_keys(&self) -> &Arc<dyn HelloKeys> {
        &self.hello_keys
    }

    /// Where an `insecure-fast-kdf` build may create a password slot (D.4a T23, critic S2): the
    /// CLI's `APPRAFTER_SANDBOX` (feature builds), the desktop test build's (d4a-g), or a test's
    /// [`Context::with_insecure_kdf_root`]. Always empty in a release build.
    pub fn insecure_kdf_roots(&self) -> &[PathBuf] {
        &self.insecure_kdf_roots
    }

    /// Tests: `dir` may hold a store a weak policy creates a password slot for.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_insecure_kdf_root(mut self, dir: PathBuf) -> Self {
        self.insecure_kdf_roots.push(dir);
        self
    }

    /// Tests: the lock flows run under `policy` (`KdfPolicy::INSECURE_FAST` in core tests).
    /// Never named by the CLI or the desktop (L6).
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_kdf_policy(mut self, policy: &'static KdfPolicy) -> Self {
        self.kdf_policy = Some(policy);
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn kdf_policy_override(&self) -> Option<&'static KdfPolicy> {
        self.kdf_policy
    }

    /// Tests: the lock flows fail at `at` as if the process died there — the only way to arm a
    /// [`FaultPoint`] (critic G12; L6).
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_fault(mut self, at: FaultPoint) -> Self {
        self.fault = Some(at);
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn fault(&self) -> Option<FaultPoint> {
        self.fault
    }

    pub fn config_root(&self) -> &Path {
        &self.config_root
    }

    /// The target store under [`Context::config_root`].
    pub fn store(&self) -> TargetStorePaths {
        TargetStorePaths::for_root(self.config_root.clone())
    }

    /// The one door to this store's secrets (ADR 0068 §5; D.4a b), with the store root, the
    /// age key path and this context's vault access (D.4a c2): every token and cached secret is
    /// read through it. Cheap; opens nothing until one of its methods runs.
    pub fn secrets(&self) -> SecretStore {
        SecretStore::new(
            self.store(),
            self.age_key_path.clone(),
            self.vault_access.clone(),
            self.overrides.age_key.is_some(),
        )
    }

    pub fn hcloud_base_url(&self) -> &str {
        &self.hcloud_base_url
    }

    pub fn overrides(&self) -> &CliOverrides {
        &self.overrides
    }

    /// Optional `GITHUB_TOKEN`/`GH_TOKEN` read by the CLI builder; never populated for desktop.
    pub fn github_token(&self) -> Option<&str> {
        self.overrides
            .github_token
            .as_ref()
            .map(SecretString::expose)
    }

    pub fn home_dir(&self) -> Option<&Path> {
        self.home_dir.as_deref()
    }

    pub fn tool_search_path(&self) -> &OsStr {
        &self.tool_search_path
    }

    pub fn tool_search_path_source(&self) -> PathSource {
        self.tool_search_path_source
    }

    /// `CUE_BIN` when the CLI has it set (even empty); never for the desktop.
    pub fn cue_override(&self) -> Option<&Path> {
        self.overrides.cue_bin.as_deref()
    }

    pub fn age_key_path(&self) -> &Path {
        &self.age_key_path
    }

    /// The core's private directory for short-lived files (a materialised kubeconfig).
    pub fn runtime_dir(&self) -> &Path {
        &self.runtime_dir
    }

    /// The ADR-0072 shared no-cache marker's snapshot ([`Context`]): the immutable
    /// location a managed kubectl command prepares and stamps (`--cache-dir <path>`
    /// leading every argv), or the typed reason its preparation refuses with before any
    /// child. Runtime, holder and tool overrides never move or recompute it.
    pub fn marker_location(&self) -> Result<&MarkerLocation, &MarkerLocationError> {
        self.marker_location.as_ref()
    }

    /// Where this CLI's terminal holders keep their endpoints (D.4a T49); `None` on Windows and
    /// for the desktop.
    pub fn holder_base(&self) -> Option<&HolderBase> {
        self.holder_base.as_ref()
    }

    /// `from_cli_env`'s last step; also Task 11's limit tests, which build a CLI-like context
    /// without the real environment (G3).
    pub(crate) fn with_holder_base(mut self, base: Option<HolderBase>) -> Self {
        self.holder_base = base;
        self
    }

    pub fn request_timeout(&self) -> Duration {
        self.request_timeout
    }

    pub fn no_ping(&self) -> bool {
        self.no_ping
    }

    /// The default private key `node status` connects with (B15): the CLI's
    /// `APPRAFTER_SSH_PRIVATE_KEY`, else `<home>/.ssh/id_ed25519` (`/` standing in for a home
    /// that does not resolve), as `cli_providers::hetzner_cloud::default_ssh_identity_path`
    /// gives it. The desktop has no override, so this stays its default too — but its node
    /// inspection connects with the named target's own key when the target configures one:
    /// the private half of `config.ssh_key_path`, resolved by
    /// [`crate::ssh::private_identity_for_configured`] and picked in
    /// [`crate::node::shell`](crate::node::shell::inspection_identity) (WI-974).
    pub fn ssh_identity(&self) -> PathBuf {
        if let Some(key) = &self.overrides.ssh_private_key {
            return key.clone();
        }
        let home = self.home_dir.clone().unwrap_or_else(|| PathBuf::from("/"));
        home.join(".ssh").join("id_ed25519")
    }

    /// Whether this client's `ssh` may use an agent (B15, B68).
    pub fn ssh_agent(&self) -> SshAgentPolicy {
        self.ssh_agent
    }

    /// How this client's `ssh` treats a node's host key (B15, B68).
    pub fn host_keys(&self) -> HostKeyPolicy {
        self.host_keys
    }

    /// Tests: `ssh` under another client's policy. Never in a shipped binary, so no
    /// production code can weaken the desktop's (B68).
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_ssh_policy(mut self, agent: SshAgentPolicy, host_keys: HostKeyPolicy) -> Self {
        self.ssh_agent = agent;
        self.host_keys = host_keys;
        self
    }

    pub fn http_agent(&self) -> &ureq::Agent {
        &self.http
    }

    /// The only way the core builds a Hetzner client: this base URL and this agent.
    pub fn hetzner_client(&self, token: &SecretString) -> HetznerCloudClient {
        HetznerCloudClient::with_agent(
            self.hcloud_base_url.clone(),
            token.expose(),
            self.http.clone(),
        )
    }

    /// The tools on this context's search path, `CUE_BIN` first for cue, `.exe` only on
    /// Windows.
    pub fn tools(&self) -> ToolResolver<'_> {
        ToolResolver::new(
            &self.tool_search_path,
            self.overrides.cue_bin.as_deref(),
            cfg!(windows),
        )
    }
}

/// The OS whose rules [`holder_base_for`] applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HolderOs {
    Linux,
    Macos,
    Windows,
}

impl HolderOs {
    /// The running OS's rules. `cfg!`, not one `#[cfg]` const per OS: every variant is then
    /// built in every build, so the two the running OS never uses are no dead code there (the
    /// resolver's tests use all three on every OS).
    pub(crate) const CURRENT: HolderOs = if cfg!(target_os = "macos") {
        HolderOs::Macos
    } else if cfg!(windows) {
        HolderOs::Windows
    } else {
        HolderOs::Linux
    };
}

/// A terminal holder's base (D.4a T49): Linux `$XDG_RUNTIME_DIR/apprafter` when the variable is
/// an absolute path, else `<config_root>/run`; macOS `$XDG_RUNTIME_DIR/apprafter`, else
/// `$TMPDIR/apprafter`, else `darwin()/apprafter`; Windows none. Never derived from a uid, so a
/// sandbox that sets these variables contains it. A directory that is not valid Unicode is no
/// base (`None`): the holder then reports `no_runtime_dir`.
pub(crate) fn holder_base_for(
    os: HolderOs,
    env: &dyn EnvSource,
    config_root: &Path,
    darwin: impl FnOnce() -> Option<PathBuf>,
) -> Option<HolderBase> {
    let absolute = |name: &str| env.var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let (dir, source) = match os {
        HolderOs::Windows => return None,
        HolderOs::Linux => match absolute("XDG_RUNTIME_DIR") {
            Some(run) => (run.join("apprafter"), HolderBaseSource::XdgRuntimeDir),
            None => (config_root.join("run"), HolderBaseSource::StoreRuntimeDir),
        },
        HolderOs::Macos => {
            if let Some(run) = absolute("XDG_RUNTIME_DIR") {
                (run.join("apprafter"), HolderBaseSource::XdgRuntimeDir)
            } else if let Some(tmp) = absolute("TMPDIR") {
                (tmp.join("apprafter"), HolderBaseSource::Tmpdir)
            } else {
                (
                    darwin()?.join("apprafter"),
                    HolderBaseSource::DarwinUserTemp,
                )
            }
        }
    };
    let dir = dir.into_os_string().into_string().ok()?;
    Some(HolderBase { dir, source })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use std::ffi::OsStr;
    use std::time::Duration;

    use super::*;
    use crate::env::MapEnv;
    use crate::error::UiError;
    use crate::lock::{HolderBase, HolderBaseSource};

    fn host() -> DesktopHost {
        DesktopHost {
            runtime_dir: "/tmp/desk/run".into(),
            tool_search_path: "/opt/bin".into(),
            tool_search_path_source: PathSource::Explicit,
        }
    }

    #[test]
    fn cli_env_reads_every_cli_input() {
        let env = MapEnv::new()
            .with("APPRAFTER_CONFIG_DIR", "/tmp/store")
            .with("APPRAFTER_AGE_KEY", "/k/age.key")
            .with("CUE_BIN", "/opt/cue")
            .with("PATH", "/a:/b");
        let ctx = Context::from_cli_env(&env).unwrap();
        assert_eq!(ctx.age_key_path(), Path::new("/k/age.key"));
        assert_eq!(ctx.cue_override(), Some(Path::new("/opt/cue")));
        assert_eq!(ctx.tool_search_path(), OsStr::new("/a:/b"));
        assert_eq!(ctx.tool_search_path_source(), PathSource::Environment);
        assert_eq!(ctx.runtime_dir(), Path::new("/tmp/store/run"));
        assert_eq!(ctx.request_timeout(), DEFAULT_REQUEST_TIMEOUT);
        assert!(!ctx.no_ping());
    }

    /// B15: the CLI's builder reads the SSH key override and the swap skip (set, even empty,
    /// is set); with neither, the key is the home's and nothing is skipped.
    #[test]
    fn cli_env_reads_the_ssh_key_and_the_node_swap_skip() {
        let set = Context::from_cli_env(
            &MapEnv::new()
                .with("APPRAFTER_CONFIG_DIR", "/tmp/store")
                .with("APPRAFTER_SSH_PRIVATE_KEY", "/k/id_node")
                .with("APPRAFTER_SKIP_NODE_SWAP", ""),
        )
        .unwrap();
        assert_eq!(set.ssh_identity(), PathBuf::from("/k/id_node"));
        assert!(set.overrides().skip_node_swap);
        let unset =
            Context::from_cli_env(&MapEnv::new().with("APPRAFTER_CONFIG_DIR", "/tmp/store"))
                .unwrap()
                .with_home_dir(Some("/home/u".into()));
        assert_eq!(
            unset.ssh_identity(),
            PathBuf::from("/home/u/.ssh/id_ed25519")
        );
        assert!(!unset.overrides().skip_node_swap);
    }

    /// B15: the key's default is `<home>/.ssh/id_ed25519`, `/` standing in for no home, as
    /// `default_ssh_identity_path` gives it; the desktop has no override to read.
    #[test]
    fn the_ssh_identity_defaults_under_the_home() {
        let ctx = Context::for_desktop("/s".into(), "u");
        assert_eq!(ctx.ssh_identity(), PathBuf::from("/.ssh/id_ed25519"));
        let ctx = ctx.with_home_dir(Some("/home/u".into()));
        assert_eq!(ctx.ssh_identity(), PathBuf::from("/home/u/.ssh/id_ed25519"));
    }

    /// B15, B68: the CLI's ssh is the person's own (their agent, a first host key recorded);
    /// every other context — the desktop's, a bare one — withholds the agent and takes only a
    /// host key already recorded.
    #[test]
    fn each_client_gets_its_ssh_policy() {
        let cli = Context::from_cli_env(&MapEnv::new()).unwrap();
        assert_eq!(
            (cli.ssh_agent(), cli.host_keys()),
            (SshAgentPolicy::Inherit, HostKeyPolicy::AcceptNew)
        );
        let desk =
            Context::from_desktop_env(&ambient_cli_overrides(), DesktopPolicy::RELEASE, host())
                .unwrap();
        for ctx in [desk, Context::for_desktop("/s".into(), "u")] {
            assert_eq!(
                (ctx.ssh_agent(), ctx.host_keys()),
                (SshAgentPolicy::Withhold, HostKeyPolicy::KnownOnly)
            );
        }
    }

    #[test]
    fn empty_cli_overrides_are_kept_as_the_cli_reads_them() {
        let ctx = Context::from_cli_env(
            &MapEnv::new()
                .with("APPRAFTER_AGE_KEY", "")
                .with("CUE_BIN", ""),
        )
        .unwrap();
        assert_eq!(ctx.age_key_path(), Path::new(""));
        assert_eq!(ctx.cue_override(), Some(Path::new("")));
    }

    #[test]
    fn the_age_key_defaults_under_the_home_unless_overridden() {
        let ctx = Context::for_desktop("/s".into(), "u").with_home_dir(Some("/home/u".into()));
        assert_eq!(
            ctx.age_key_path(),
            Path::new("/home/u/.config/apprafter/age.key")
        );
        assert_eq!(ctx.home_dir(), Some(Path::new("/home/u")));
        let cli = Context::from_cli_env(&MapEnv::new().with("APPRAFTER_AGE_KEY", "/k"))
            .unwrap()
            .with_home_dir(Some("/home/u".into()));
        assert_eq!(cli.age_key_path(), Path::new("/k"));
    }

    #[test]
    fn the_desktop_takes_tool_path_and_runtime_dir_from_its_host() {
        let ctx = Context::from_desktop_env(
            &MapEnv::new()
                .with("PATH", "/evil")
                .with("CUE_BIN", "/evil/cue"),
            DesktopPolicy::RELEASE,
            host(),
        )
        .unwrap();
        assert_eq!(ctx.tool_search_path(), OsStr::new("/opt/bin"));
        assert_eq!(ctx.runtime_dir(), Path::new("/tmp/desk/run"));
        assert_eq!(ctx.cue_override(), None);
    }

    #[test]
    fn for_desktop_has_no_home_and_an_explicit_empty_path() {
        let ctx = Context::for_desktop("/s".into(), "u");
        assert_eq!(
            (ctx.home_dir(), ctx.tool_search_path_source()),
            (None, PathSource::Explicit)
        );
        assert!(ctx.tool_search_path().is_empty());
        assert_eq!(ctx.runtime_dir(), Path::new("/s/run"));
    }

    /// ADR 0072: the marker's location is snapshotted under the configuration root —
    /// `<root>/run/kubectl-no-cache` — from an owned absolute store root. Provenance
    /// collapses exactly as `config_root_from_override` collapses it: an empty override is
    /// the platform default, whose Windows marker needs the account's Known Folder — a
    /// machine fact these portable assertions never promise; an unusable folder
    /// legitimately refuses there, and the shared layer's pure explicit-root policy tests
    /// cover that branch exhaustively.
    #[test]
    fn the_marker_snapshot_sits_under_the_config_root() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        let ctx = Context::from_cli_env(
            &MapEnv::new().with("APPRAFTER_CONFIG_DIR", store.display().to_string().as_str()),
        )
        .unwrap();
        let location = ctx.marker_location().unwrap();
        assert_eq!(
            location.path(),
            store.join("run").join("kubectl-no-cache"),
            "{location:?}"
        );
        assert_eq!(location.base(), store.as_path());
        assert_eq!(
            location.kind(),
            cli_core::kubectl_cache::MarkerRootKind::ConfigRoot
        );
        // An empty override is the platform default, exactly as the store root treats it.
        // No Known Folder availability promise: on Windows either Ok (folder resolved) or
        // the typed refusal — both honest.
        let empty = Context::from_cli_env(&MapEnv::new().with("APPRAFTER_CONFIG_DIR", "")).unwrap();
        #[cfg(not(windows))]
        {
            let location = empty.marker_location().unwrap();
            assert!(
                location.path().ends_with("kubectl-no-cache"),
                "{location:?}"
            );
            assert_eq!(
                location.kind(),
                cli_core::kubectl_cache::MarkerRootKind::ConfigRoot
            );
        }
        #[cfg(windows)]
        {
            let _ = empty.marker_location();
        }
    }

    /// One shared marker, one policy, both clients: the desktop's builder snapshots the
    /// same location from the same owned store root as the CLI's.
    #[test]
    fn the_desktop_builder_snapshots_the_marker_like_the_cli() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        let env = MapEnv::new().with("APPRAFTER_CONFIG_DIR", store.display().to_string().as_str());
        let cli = Context::from_cli_env(&env).unwrap();
        let desk = Context::from_desktop_env(&env, DesktopPolicy::RELEASE, host()).unwrap();
        assert_eq!(cli.marker_location(), desk.marker_location());
    }

    /// The snapshot is immutable from builder time on: runtime, tool and home overrides —
    /// all owned directories — never move or recompute the marker.
    #[test]
    fn runtime_overrides_never_move_the_marker_location() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let ctx = Context::from_cli_env(&MapEnv::new().with(
            "APPRAFTER_CONFIG_DIR",
            root.path().join("store").display().to_string().as_str(),
        ))
        .unwrap();
        let before = ctx.marker_location().cloned();
        let moved = ctx
            .clone()
            .with_runtime_dir(home.path().join("elsewhere-run"))
            .with_tool_search_path(
                home.path().join("bin").into_os_string(),
                PathSource::Explicit,
            )
            .with_request_timeout(Duration::from_secs(99))
            .with_home_dir(Some(home.path().to_path_buf()));
        assert_eq!(moved.marker_location().cloned(), before);
    }

    /// An explicit relative root is a typed refusal in the field — the constructor stays
    /// infallible, and no ambient current directory is consulted for it.
    #[test]
    fn an_explicit_relative_root_keeps_a_typed_refusal_until_command_use() {
        let ctx = Context::for_desktop(PathBuf::from("relative/store"), "http://127.0.0.1:1");
        match ctx.marker_location() {
            Err(MarkerLocationError::RelativeRootUnanchored { root }) => {
                assert_eq!(root, Path::new("relative/store"))
            }
            other => panic!("expected the typed relative refusal, got {other:?}"),
        }
    }

    #[test]
    fn the_http_agent_gives_up_on_a_silent_server_at_the_request_timeout() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", silent.local_addr().unwrap());
        let ctx =
            Context::for_desktop("/s".into(), url).with_request_timeout(Duration::from_millis(300));
        let client = ctx.hetzner_client(&SecretString::new("t"));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(client.list_locations().is_err());
        });
        assert!(rx
            .recv_timeout(Duration::from_secs(5))
            .expect("bounded by the request timeout"));
        drop(silent);
    }

    /// Review finding 4: `timeout_read` bounds each read, so a server that keeps dripping
    /// bytes would hold a request for as long as it likes. The request as a whole is bounded.
    #[test]
    fn the_http_agent_gives_up_on_a_dripping_server_at_the_request_timeout() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            // One byte of a never-ending header every 500 ms, for 20 s: every read is answered
            // well inside the per-read timeout.
            let head = b"HTTP/1.1 200 OK\r\nX-Drip: ";
            for byte in head.iter().chain(std::iter::repeat(&b'a')).take(40) {
                if conn.write_all(&[*byte]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        let timeout = Duration::from_secs(1);
        let ctx = Context::for_desktop("/s".into(), url).with_request_timeout(timeout);
        let client = ctx.hetzner_client(&SecretString::new("t"));
        let started = std::time::Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(client.list_locations().is_err());
        });
        let failed = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the dripping request outlived its timeout");
        let took = started.elapsed();
        assert!(failed);
        assert!(took < timeout + Duration::from_millis(1500), "{took:?}");
    }

    /// Review finding 6: the agent resolves every host through [`DeadlineResolver`] (ureq's
    /// default, `to_socket_addrs`, has no bound). ureq resolves on the requesting thread, an IP
    /// literal included, so a fresh thread's count is this request's.
    #[test]
    fn the_http_agent_resolves_through_the_deadline_resolver() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let ctx = Context::for_desktop("/s".into(), format!("http://{closed}"))
            .with_request_timeout(Duration::from_millis(500));
        let client = ctx.hetzner_client(&SecretString::new("t"));
        let lookups = std::thread::spawn(move || {
            let _ = client.list_locations();
            crate::net::LOOKUPS_ON_THIS_THREAD.with(std::cell::Cell::get)
        })
        .join()
        .unwrap();
        assert!(lookups >= 1, "the request never asked the DeadlineResolver");
    }

    #[test]
    fn a_secret_handed_over_as_zeroizing_keeps_its_value() {
        let s = SecretString::from(zeroize::Zeroizing::new("tok".to_string()));
        assert_eq!(s.expose(), "tok");
        assert!(!format!("{s:?}").contains("tok"));
    }

    #[test]
    fn cli_env_reads_store_root_api_base_and_token() {
        let env = MapEnv::new()
            .with("APPRAFTER_CONFIG_DIR", "/tmp/store")
            .with("APPRAFTER_HCLOUD_BASE_URL", "http://127.0.0.1:9")
            .with("HCLOUD_TOKEN", "tok");
        let ctx = Context::from_cli_env(&env).unwrap();
        assert_eq!(ctx.config_root(), Path::new("/tmp/store"));
        assert_eq!(ctx.hcloud_base_url(), "http://127.0.0.1:9");
        assert_eq!(
            ctx.overrides().hetzner_token.as_ref().map(|t| t.expose()),
            Some("tok")
        );
    }

    #[test]
    fn cli_env_defaults_without_variables() {
        let ctx = Context::from_cli_env(&MapEnv::new()).unwrap();
        assert!(ctx.config_root().ends_with("apprafter"));
        assert_eq!(
            ctx.hcloud_base_url(),
            cli_providers::hetzner_cloud::DEFAULT_BASE_URL
        );
        assert_eq!(ctx.overrides().hetzner_token, None);
    }

    /// T44: on Windows, with no store variable, the CLI's runtime dir is under Local AppData
    /// (never roamed or redirected to a share), one per store root.
    #[cfg(windows)]
    #[test]
    fn a_windows_cli_without_a_store_variable_runs_under_local_app_data() {
        let ctx = Context::from_cli_env(&MapEnv::new()).unwrap();
        let local = cli_core::paths::local_data_dir().unwrap();
        let run = ctx.runtime_dir();
        assert_eq!(
            run.parent(),
            Some(local.join("apprafter").join("run").as_path())
        );
        let tag = run.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(tag.len(), 8);
        assert!(tag.bytes().all(|b| b.is_ascii_hexdigit()), "{tag}");
    }

    #[test]
    fn an_empty_token_is_no_override() {
        let ctx = Context::from_cli_env(&MapEnv::new().with("HCLOUD_TOKEN", "")).unwrap();
        assert_eq!(ctx.overrides().hetzner_token, None);
    }

    #[test]
    fn an_empty_api_base_is_kept_as_the_cli_did() {
        let ctx =
            Context::from_cli_env(&MapEnv::new().with("APPRAFTER_HCLOUD_BASE_URL", "")).unwrap();
        assert_eq!(ctx.hcloud_base_url(), "");
    }

    #[test]
    fn the_desktop_context_carries_no_overrides() {
        let ctx = Context::for_desktop(PathBuf::from("/tmp/d"), "https://api.example");
        assert_eq!(ctx.overrides(), &CliOverrides::default());
        assert_eq!(ctx.store().root(), Path::new("/tmp/d"));
    }

    fn ambient_cli_overrides() -> MapEnv {
        MapEnv::new()
            .with("APPRAFTER_CONFIG_DIR", "/tmp/store")
            .with("HCLOUD_TOKEN", "inherited-token")
            .with("APPRAFTER_AGE_KEY", "/tmp/age.key")
            .with("APPRAFTER_SSH_PUBLIC_KEY", "ssh-ed25519 AAAA x")
            .with("APPRAFTER_SSH_PUBLIC_KEY_PATH", "/tmp/id.pub")
            .with("APPRAFTER_SSH_PRIVATE_KEY", "/tmp/id")
            .with("APPRAFTER_SERVER_TYPE", "cx99")
            .with("APPRAFTER_SKIP_NODE_SWAP", "1")
            .with("APPRAFTER_HCLOUD_BASE_URL", "http://127.0.0.1:9")
    }

    #[test]
    fn the_desktop_ignores_every_cli_override_it_inherits() {
        let ctx =
            Context::from_desktop_env(&ambient_cli_overrides(), DesktopPolicy::RELEASE, host())
                .unwrap();
        assert_eq!(ctx.config_root(), Path::new("/tmp/store"));
        assert_eq!(ctx.overrides(), &CliOverrides::default());
        assert_eq!(
            ctx.hcloud_base_url(),
            cli_providers::hetzner_cloud::DEFAULT_BASE_URL,
            "a release desktop never redirects the provider API"
        );
        assert_ne!(
            ctx.age_key_path(),
            Path::new("/tmp/age.key"),
            "the inherited APPRAFTER_AGE_KEY is the CLI's"
        );
        assert_ne!(
            ctx.ssh_identity(),
            PathBuf::from("/tmp/id"),
            "the inherited APPRAFTER_SSH_PRIVATE_KEY is the CLI's"
        );
    }

    #[test]
    fn the_desktop_store_root_defaults_like_the_cli() {
        let desk =
            Context::from_desktop_env(&MapEnv::new(), DesktopPolicy::RELEASE, host()).unwrap();
        let cli = Context::from_cli_env(&MapEnv::new()).unwrap();
        assert_eq!(desk.config_root(), cli.config_root());
    }

    /// A developer's shell may export the variable for the CLI; a release
    /// desktop started from that shell must still start, on the real API.
    #[test]
    fn a_release_build_ignores_an_inherited_non_loopback_api_base() {
        let env = MapEnv::new().with("APPRAFTER_HCLOUD_BASE_URL", "https://evil.example");
        let ctx = Context::from_desktop_env(&env, DesktopPolicy::RELEASE, host()).unwrap();
        assert_eq!(
            ctx.hcloud_base_url(),
            cli_providers::hetzner_cloud::DEFAULT_BASE_URL
        );
    }

    /// An [`EnvSource`] that records every key read through it.
    struct Recording {
        env: MapEnv,
        keys: RefCell<Vec<String>>,
    }

    impl EnvSource for Recording {
        fn var(&self, key: &str) -> Option<String> {
            self.keys.borrow_mut().push(key.to_string());
            self.env.var(key)
        }
    }

    #[test]
    fn the_desktop_reads_only_its_allow_list() {
        for (policy, allowed) in [
            (DesktopPolicy::RELEASE, vec!["APPRAFTER_CONFIG_DIR"]),
            (
                DesktopPolicy::TEST_BUILD,
                if cfg!(feature = "insecure-fast-kdf") {
                    vec![
                        "APPRAFTER_CONFIG_DIR",
                        "APPRAFTER_HCLOUD_BASE_URL",
                        "APPRAFTER_SANDBOX",
                    ]
                } else {
                    vec!["APPRAFTER_CONFIG_DIR", "APPRAFTER_HCLOUD_BASE_URL"]
                },
            ),
        ] {
            let env = Recording {
                env: ambient_cli_overrides(),
                keys: RefCell::new(Vec::new()),
            };
            Context::from_desktop_env(&env, policy, host()).unwrap();
            let mut read = env.keys.into_inner();
            read.sort();
            read.dedup();
            assert_eq!(read, allowed, "{policy:?}");
        }
    }

    #[test]
    fn a_test_build_honours_a_loopback_api_base_only() {
        for ok in ["http://127.0.0.1:8080", "http://[::1]:1/v1"] {
            let env = MapEnv::new().with("APPRAFTER_HCLOUD_BASE_URL", ok);
            let ctx = Context::from_desktop_env(&env, DesktopPolicy::TEST_BUILD, host()).unwrap();
            assert_eq!(ctx.hcloud_base_url(), ok);
        }
        for bad in [
            "https://127.0.0.1:8080",
            "http://api.hetzner.cloud",
            "http://127.0.0.1.evil.example",
            "http://localhost:9",
            "http://localhost.evil.example:80",
            "http://user@127.0.0.1",
            "",
        ] {
            let env = MapEnv::new().with("APPRAFTER_HCLOUD_BASE_URL", bad);
            let err =
                Context::from_desktop_env(&env, DesktopPolicy::TEST_BUILD, host()).unwrap_err();
            assert!(
                matches!(err, CoreError::UnsafeOverride { var, .. } if var == HCLOUD_BASE_URL_ENV),
                "{bad:?} must be refused, got {err:?}"
            );
        }
        let unset =
            Context::from_desktop_env(&MapEnv::new(), DesktopPolicy::TEST_BUILD, host()).unwrap();
        assert_eq!(
            unset.hcloud_base_url(),
            cli_providers::hetzner_cloud::DEFAULT_BASE_URL
        );
    }

    #[test]
    fn a_test_build_still_ignores_the_token_override() {
        let ctx =
            Context::from_desktop_env(&ambient_cli_overrides(), DesktopPolicy::TEST_BUILD, host())
                .unwrap();
        assert_eq!(ctx.overrides(), &CliOverrides::default());
    }

    #[test]
    fn a_refused_api_base_never_shows_its_value() {
        let env = MapEnv::new().with(
            "APPRAFTER_HCLOUD_BASE_URL",
            "http://user:secret@127.0.0.1:8080",
        );
        let err = Context::from_desktop_env(&env, DesktopPolicy::TEST_BUILD, host()).unwrap_err();
        let ui = UiError::from(&err);
        for shown in [err.to_string(), serde_json::to_string(&ui).unwrap()] {
            assert!(
                !shown.contains("secret") && !shown.contains("user:"),
                "the refused value leaked: {shown}"
            );
        }
        assert!(
            ui.message.contains("http://127.0.0.1[:port]"),
            "the message says what is accepted: {}",
            ui.message
        );
    }

    /// Only the IP literals: `localhost` resolves through getaddrinfo, and a
    /// resolver that misses it in /etc/hosts may try the search domains.
    #[test]
    fn loopback_http_is_a_loopback_ip_literal_over_plain_http() {
        for ok in [
            "http://127.0.0.1",
            "http://127.0.0.1:8080",
            "http://127.0.0.1:8080/v1",
            "http://[::1]",
            "http://[::1]:1/v1",
        ] {
            assert!(is_loopback_http(ok), "{ok:?} is a loopback http URL");
        }
        for bad in [
            "http://localhost",
            "http://localhost:9",
            "http://localhost/path?q",
            "http://[::1]x",
            "HTTP://127.0.0.1",
        ] {
            assert!(!is_loopback_http(bad), "{bad:?} must be refused");
        }
    }

    /// After the host: nothing, or `:` and a port of one to five digits in
    /// 1..=65535; then nothing, or a path.
    #[test]
    fn loopback_http_takes_only_a_port_and_a_path_after_the_host() {
        for ok in ["http://127.0.0.1:1", "http://127.0.0.1:65535/"] {
            assert!(is_loopback_http(ok), "{ok:?} is a loopback http URL");
        }
        for bad in [
            "http://127.0.0.1:abc",
            "http://127.0.0.1:99999",
            "http://127.0.0.1:65536",
            "http://127.0.0.1:0",
            "http://127.0.0.1:",
            "http://127.0.0.1:+80",
            "http://127.0.0.1:80 .evil",
            "http://[::1]:80]",
            "http://127.0.0.1?x",
            "http://127.0.0.1#x",
            "http://127.0.0.1:80%40evil.com",
        ] {
            assert!(!is_loopback_http(bad), "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_secret_never_shows_in_debug() {
        let s = SecretString::new("hunter2");
        assert!(!format!("{s:?}").contains("hunter2"));
        let ctx = Context::from_cli_env(&MapEnv::new().with("HCLOUD_TOKEN", "hunter2")).unwrap();
        assert!(!format!("{ctx:?}").contains("hunter2"));
    }

    // D.4a T49: where a terminal's holder keeps its endpoint, per OS, from the environment
    // only (never a uid), so APPRAFTER_SANDBOX always contains it. `base` serves the Unix rows
    // only (a Windows `PathBuf::join` writes `\\`).
    #[cfg(unix)]
    fn base(os: HolderOs, env: &MapEnv, darwin: Option<&str>) -> Option<HolderBase> {
        holder_base_for(os, env, Path::new("/s/store"), || darwin.map(PathBuf::from))
    }

    fn at(dir: &str, source: HolderBaseSource) -> Option<HolderBase> {
        Some(HolderBase {
            dir: dir.into(),
            source,
        })
    }

    // The Unix rules on Unix (a Windows `PathBuf::join` writes `\\`); macOS's on Linux too.
    #[cfg(unix)]
    #[test]
    fn linux_takes_an_absolute_runtime_dir_else_the_stores_own() {
        let env = MapEnv::new().with("XDG_RUNTIME_DIR", "/run/x");
        assert_eq!(
            base(HolderOs::Linux, &env, None),
            at("/run/x/apprafter", HolderBaseSource::XdgRuntimeDir)
        );
        for unset in [
            MapEnv::new(),
            MapEnv::new().with("XDG_RUNTIME_DIR", ""),
            MapEnv::new().with("XDG_RUNTIME_DIR", "relative/run"),
        ] {
            assert_eq!(
                base(HolderOs::Linux, &unset, Some("/var/folders/t")),
                at("/s/store/run", HolderBaseSource::StoreRuntimeDir),
                "an unset, empty or relative XDG_RUNTIME_DIR falls back to the store's run/"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn macos_takes_the_runtime_dir_then_tmpdir_then_the_per_user_temp_dir() {
        let both = MapEnv::new()
            .with("XDG_RUNTIME_DIR", "/r")
            .with("TMPDIR", "/t/");
        assert_eq!(
            base(HolderOs::Macos, &both, Some("/d")),
            at("/r/apprafter", HolderBaseSource::XdgRuntimeDir)
        );
        let tmp = MapEnv::new().with("TMPDIR", "/t/");
        assert_eq!(
            base(HolderOs::Macos, &tmp, Some("/d")),
            at("/t/apprafter", HolderBaseSource::Tmpdir)
        );
        let rel = MapEnv::new().with("TMPDIR", "t");
        assert_eq!(
            base(HolderOs::Macos, &rel, Some("/d/")),
            at("/d/apprafter", HolderBaseSource::DarwinUserTemp)
        );
        assert_eq!(
            base(HolderOs::Macos, &MapEnv::new(), None),
            None,
            "nothing names a directory"
        );
    }

    #[test]
    fn windows_has_no_holder_base_and_never_asks_the_per_user_lookup() {
        let env = MapEnv::new()
            .with("XDG_RUNTIME_DIR", "/r")
            .with("TMPDIR", "/t");
        let asked = std::cell::Cell::new(false);
        let got = holder_base_for(HolderOs::Windows, &env, Path::new("/s"), || {
            asked.set(true);
            Some(PathBuf::from("/d"))
        });
        assert_eq!(got, None);
        assert!(!asked.get());
        let linux = holder_base_for(HolderOs::Linux, &MapEnv::new(), Path::new("/s"), || {
            asked.set(true);
            None
        });
        assert!(
            linux.is_some() && !asked.get(),
            "only macOS asks the per-user lookup"
        );
    }

    #[test]
    fn the_clis_context_carries_its_holder_base_and_the_desktops_none() {
        let env = MapEnv::new()
            .with(cli_core::CONFIG_DIR_ENV, "/tmp/store")
            .with("XDG_RUNTIME_DIR", "/tmp/run")
            .with("TMPDIR", "/tmp/t");
        let cli = Context::from_cli_env(&env).unwrap();
        let want = if cfg!(windows) {
            None
        } else {
            at("/tmp/run/apprafter", HolderBaseSource::XdgRuntimeDir)
        };
        assert_eq!(cli.holder_base().cloned(), want);
        assert_eq!(
            Context::for_desktop("/tmp/store".into(), "http://x").holder_base(),
            None
        );
    }

    /// D.4a T8: the desktop's test build (`insecure-fast-kdf`, forwarded by its `test-build`)
    /// takes `APPRAFTER_SANDBOX` as the fence where a weak-KDF password slot may be created, as
    /// the CLI's feature build does; a release policy, or a build without the feature, never
    /// does; and a test build without the variable has no fence at all (L5's desktop half).
    #[test]
    fn a_desktop_context_takes_the_sandbox_only_in_a_fast_kdf_test_build() {
        let env = MapEnv::new()
            .with(cli_core::CONFIG_DIR_ENV, "/tmp/desk-store")
            .with(SANDBOX_ENV, "/tmp/desk-sandbox");
        let ctx = Context::from_desktop_env(&env, DesktopPolicy::TEST_BUILD, host()).unwrap();
        let expected: Vec<PathBuf> = if cfg!(feature = "insecure-fast-kdf") {
            vec![PathBuf::from("/tmp/desk-sandbox")]
        } else {
            Vec::new()
        };
        assert_eq!(ctx.insecure_kdf_roots(), expected.as_slice());
        let release = Context::from_desktop_env(&env, DesktopPolicy::RELEASE, host()).unwrap();
        assert!(release.insecure_kdf_roots().is_empty());
        let unfenced = MapEnv::new().with(cli_core::CONFIG_DIR_ENV, "/tmp/desk-store");
        let ctx = Context::from_desktop_env(&unfenced, DesktopPolicy::TEST_BUILD, host()).unwrap();
        assert!(ctx.insecure_kdf_roots().is_empty());
    }

    #[test]
    fn github_token_prefers_github_token_then_gh_token_and_stays_none_for_desktop() {
        let both = MapEnv::new()
            .with(cli_core::CONFIG_DIR_ENV, "/tmp/store")
            .with("GITHUB_TOKEN", "  ghp_primary  ")
            .with("GH_TOKEN", "ghp_secondary");
        assert_eq!(
            Context::from_cli_env(&both).unwrap().github_token(),
            Some("ghp_primary")
        );

        let fallback = MapEnv::new()
            .with(cli_core::CONFIG_DIR_ENV, "/tmp/store")
            .with("GITHUB_TOKEN", "   ")
            .with("GH_TOKEN", "ghp_fallback");
        assert_eq!(
            Context::from_cli_env(&fallback).unwrap().github_token(),
            Some("ghp_fallback")
        );

        let empty = MapEnv::new()
            .with(cli_core::CONFIG_DIR_ENV, "/tmp/store")
            .with("GITHUB_TOKEN", "");
        assert_eq!(Context::from_cli_env(&empty).unwrap().github_token(), None);

        let desktop = Context::from_desktop_env(&both, DesktopPolicy::RELEASE, host()).unwrap();
        assert_eq!(desktop.github_token(), None);
    }
}
