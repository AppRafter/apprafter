// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Shared utilities for `apprafter` and its sister crates.

pub mod app_workspace;
pub mod credentials;
pub mod cue;
pub mod diagnose;
pub mod dns;
pub mod error;
pub mod fsutil;
pub mod kubectl_cache;
pub mod logging;
pub mod manifest;
pub mod owner_only;
pub mod paths;
pub mod quantity;
pub mod resolve;
pub mod scaffold;
pub mod secrets;
pub mod ssh_key;
pub mod store_privacy;
pub mod style;
pub mod target;
pub mod tier;
pub mod timefmt;
pub mod tools;

pub use credentials::{
    read_ssh_public_key_body, resolve_hetzner_ssh_public_key, HCLOUD_TOKEN_ENV, SSH_PUBLIC_KEY_ENV,
};
pub use dns::is_valid_dns_1123_label;
pub use error::KeyChangeLeft;
pub use error::{
    age_key_missing_help, store_not_private_help, vault_unreadable_help, AccountCheckUnavailable,
    AccountPasswordRefusal, AccountPasswordUnusable, CliError, DamageKind, LockPhase, LockedWhy,
    ProvisionStop, ProvisionedBy, RefusedInput, Result, SecretsModeKind, SkuCheckFor, SlotRefusal,
    StoreFolderProblem, TransportFailure, UnavailableKind, VaultProblem, VaultWriteProblem,
};
pub use fsutil::atomic_replace;
pub use target::list_state_folder_names;
pub use target::{
    config_root_from_override, default_config_root, list_target_names, load_active_target_config,
    load_global_config, load_target, load_target_config, remove_target, rename_target,
    resolve_active_target_name, save_global_config, save_target, save_target_config,
    validate_hetzner_token_format, GlobalConfig, StoreLock, StoreLockEvent, Target, TargetConfig,
    TargetCredentials, TargetStorePaths, CONFIG_DIR_ENV, TARGET_STORE_VERSION,
};
pub use tier::Tier;

/// Process-wide test-only mutex serialising env-touching tests
/// across our `#[cfg(test)]` modules. Cargo runs unit tests in
/// parallel by default, and `std::env::set_var` is process-wide
/// — without a shared lock, two tests that flip `HCLOUD_TOKEN`
/// or `APPRAFTER_CONFIG_DIR` (or any other env var the resolver
/// chain consults) race and surface flaky failures.
///
/// `pub(crate)` so the test modules under `credentials::tests` and
/// `target::tests` can both lock the same instance.
#[cfg(test)]
pub(crate) static TEST_ENV_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());
