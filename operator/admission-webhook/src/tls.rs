// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Periodic TLS certificate and private-key reloader for the admission
//! webhook server.
//!
//! `cert-manager` rotates the `admission-webhook-tls` Secret by swapping the
//! kubelet `..data` symlink inside `/tls`. Reading `/tls/tls.crt` and
//! `/tls/tls.key` once at startup via `RustlsConfig::from_pem_file` leaves a
//! long-lived pod serving the expired certificate forever. [`TlsReloader`]
//! checks both files periodically and swaps the live `rustls::ServerConfig` in
//! place whenever their bytes change, while preserving the last valid
//! configuration if an in-flight or corrupt update fails to parse.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use axum_server::tls_rustls::RustlsConfig;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

/// Default polling interval for rotated webhook TLS certificates and keys.
pub const DEFAULT_TLS_RELOAD_INTERVAL: Duration = Duration::from_secs(60);

/// Tracks the mounted TLS PEM files and refreshes a shared [`RustlsConfig`]
/// whenever either file's contents change.
pub struct TlsReloader {
    cert_path: PathBuf,
    key_path: PathBuf,
    config: RustlsConfig,
    last_cert: Vec<u8>,
    last_key: Vec<u8>,
}

impl TlsReloader {
    /// Load the initial certificate chain and private key from disk into a
    /// [`RustlsConfig`].
    pub async fn load(
        cert_path: impl Into<PathBuf>,
        key_path: impl Into<PathBuf>,
    ) -> io::Result<Self> {
        let cert_path = cert_path.into();
        let key_path = key_path.into();
        let (cert, key) = read_pem_pair(&cert_path, &key_path).await?;
        let config = RustlsConfig::from_pem(cert.clone(), key.clone()).await?;
        Ok(Self {
            cert_path,
            key_path,
            config,
            last_cert: cert,
            last_key: key,
        })
    }

    /// Return a clone of the shared [`RustlsConfig`] handle passed to
    /// `axum_server::bind_rustls`.
    pub fn config(&self) -> RustlsConfig {
        self.config.clone()
    }

    /// Re-read the certificate and key files and update the live TLS config if
    /// either file's bytes changed. Returns `Ok(true)` when reloaded, `Ok(false)`
    /// when unchanged, or `Err` while leaving the previous valid config intact.
    pub async fn reload_if_changed(&mut self) -> io::Result<bool> {
        let (cert, key) = read_pem_pair(&self.cert_path, &self.key_path).await?;
        if cert == self.last_cert && key == self.last_key {
            return Ok(false);
        }
        self.config
            .reload_from_pem(cert.clone(), key.clone())
            .await?;
        self.last_cert = cert;
        self.last_key = key;
        Ok(true)
    }

    /// Spawn a background Tokio task that polls [`Self::reload_if_changed`] on
    /// `interval`. Errors are logged and retried on the next tick without
    /// interrupting active webhook serving.
    pub fn spawn_reload_loop(mut self, interval: Duration) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            // Consume the immediate first tick; `load` just read the initial files.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match self.reload_if_changed().await {
                    Ok(true) => info!(
                        cert_path = %self.cert_path.display(),
                        key_path = %self.key_path.display(),
                        "reloaded admission-webhook TLS certificate and key"
                    ),
                    Ok(false) => {}
                    Err(err) => warn!(
                        cert_path = %self.cert_path.display(),
                        key_path = %self.key_path.display(),
                        error = %err,
                        "failed to reload admission-webhook TLS certificate; keeping previous config"
                    ),
                }
            }
        })
    }
}

async fn read_pem_pair(cert_path: &PathBuf, key_path: &PathBuf) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let cert = tokio::fs::read(cert_path).await?;
    let key = tokio::fs::read(key_path).await?;
    Ok((cert, key))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use super::*;

    const TEST_CERT_1: &str = "\
-----BEGIN CERTIFICATE-----
MIIBlTCCATugAwIBAgIUfsIedMGtqdS+zXaONF6lZhXPBZUwCgYIKoZIzj0EAwIw
HzEdMBsGA1UEAwwUdGVzdC13ZWJob29rLTEubG9jYWwwIBcNMjYxMjE4MDEyNjU1
WhgPMjEyNjExMjQwMTI2NTVaMB8xHTAbBgNVBAMMFHRlc3Qtd2ViaG9vay0xLmxv
Y2FsMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEZtH2NkBWvk1UHT1338Pt6Eo7
rhfe/+GfhAHukaW9afDRsao22Uoc0+bXBcH6MHupdvvc8pMq/aeS2r1Jh5NmCKNT
MFEwHQYDVR0OBBYEFKS90FLVLe8P1fQamaZ9CCgi0UCMMB8GA1UdIwQYMBaAFKS9
0FLVLe8P1fQamaZ9CCgi0UCMMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwID
SAAwRQIhAMpFOGOLAcVhyZy6DdatjxRrGz3EOLhukI6iAsVmvEmFAiAA7Wja2xYm
AZGR/GwmxBz/eEPZl1tlOs9sCEYIVIh8Xw==
-----END CERTIFICATE-----
";

    const TEST_KEY_1: &str = "\
-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg5kkC4OXQhg67GN9z
4vNZbov8ghSCeQep/ehdOS2pSEyhRANCAARm0fY2QFa+TVQdPXffw+3oSjuuF97/
4Z+EAe6Rpb1p8NGxqjbZShzT5tcFwfowe6l2+9zykyr9p5LavUmHk2YI
-----END PRIVATE KEY-----
";

    const TEST_CERT_2: &str = "\
-----BEGIN CERTIFICATE-----
MIIBljCCATugAwIBAgIUMNMl93LacxXV5VofP4SQ5S40OKIwCgYIKoZIzj0EAwIw
HzEdMBsGA1UEAwwUdGVzdC13ZWJob29rLTIubG9jYWwwIBcNMjYxMjE4MDEyNjU1
WhgPMjEyNjExMjQwMTI2NTVaMB8xHTAbBgNVBAMMFHRlc3Qtd2ViaG9vay0yLmxv
Y2FsMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEP46R02HRiKvE2ZI6hF1wjSb8
oonZw7F2la6Ml9v6/Rui3mf2HVqS9k21oqtO7mSBN+iJiMa7ZeSq2acfIdddZaNT
MFEwHQYDVR0OBBYEFFzy9R3H5V47lFYVm6EZZX/r3g+bMB8GA1UdIwQYMBaAFFzy
9R3H5V47lFYVm6EZZX/r3g+bMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwID
SQAwRgIhANKUb2VItW6e1uYrokkqNSdeEh3X6lbCppmIulvmY0wkAiEA45AMGpKt
UibefsUCZxfq6JvZnzwFNXUQbL6s39diTXo=
-----END CERTIFICATE-----
";

    const TEST_KEY_2: &str = "\
-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgLLtPkxaSqVmDl4ts
4z/1xEk4Vlo0sEP+F4WVAdlmcEChRANCAAQ/jpHTYdGIq8TZkjqEXXCNJvyiidnD
sXaVroyX2/r9G6LeZ/YdWpL2TbWiq07uZIE36ImIxrtl5KrZpx8h111l
-----END PRIVATE KEY-----
";

    struct ScratchDir {
        path: PathBuf,
    }

    impl ScratchDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "admission-webhook-tls-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create scratch dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[cfg(unix)]
    fn symlink_dir_or_file(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).expect("create symlink");
    }

    #[tokio::test]
    async fn unchanged_files_are_a_noop_and_keep_the_same_server_config() {
        crate::install_rustls_crypto_provider();
        let dir = ScratchDir::new("noop");
        let cert_path = dir.path().join("tls.crt");
        let key_path = dir.path().join("tls.key");
        fs::write(&cert_path, TEST_CERT_1).unwrap();
        fs::write(&key_path, TEST_KEY_1).unwrap();

        let mut reloader = TlsReloader::load(&cert_path, &key_path).await.unwrap();
        let before = reloader.config().get_inner();
        assert!(!reloader.reload_if_changed().await.unwrap());
        let after = reloader.config().get_inner();
        assert!(Arc::ptr_eq(&before, &after));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rotated_files_and_k8s_symlink_swap_update_server_config() {
        crate::install_rustls_crypto_provider();
        let dir = ScratchDir::new("symlink");
        let data_1 = dir.path().join("..data_1");
        let data_2 = dir.path().join("..data_2");
        fs::create_dir_all(&data_1).unwrap();
        fs::create_dir_all(&data_2).unwrap();
        fs::write(data_1.join("tls.crt"), TEST_CERT_1).unwrap();
        fs::write(data_1.join("tls.key"), TEST_KEY_1).unwrap();
        fs::write(data_2.join("tls.crt"), TEST_CERT_2).unwrap();
        fs::write(data_2.join("tls.key"), TEST_KEY_2).unwrap();

        let data_link = dir.path().join("..data");
        symlink_dir_or_file(Path::new("..data_1"), &data_link);
        let cert_path = dir.path().join("tls.crt");
        let key_path = dir.path().join("tls.key");
        symlink_dir_or_file(Path::new("..data/tls.crt"), &cert_path);
        symlink_dir_or_file(Path::new("..data/tls.key"), &key_path);

        let mut reloader = TlsReloader::load(&cert_path, &key_path).await.unwrap();
        let before = reloader.config().get_inner();

        let staging_link = dir.path().join("..data_tmp");
        symlink_dir_or_file(Path::new("..data_2"), &staging_link);
        fs::rename(&staging_link, &data_link).unwrap();

        assert!(reloader.reload_if_changed().await.unwrap());
        let after = reloader.config().get_inner();
        assert!(!Arc::ptr_eq(&before, &after));
    }

    #[tokio::test]
    async fn mismatched_rotation_keeps_previous_config_and_recovers_next_tick() {
        crate::install_rustls_crypto_provider();
        let dir = ScratchDir::new("mismatch");
        let cert_path = dir.path().join("tls.crt");
        let key_path = dir.path().join("tls.key");
        fs::write(&cert_path, TEST_CERT_1).unwrap();
        fs::write(&key_path, TEST_KEY_1).unwrap();

        let mut reloader = TlsReloader::load(&cert_path, &key_path).await.unwrap();
        let before = reloader.config().get_inner();

        // Simulate a partial write where the cert updated before its matching key.
        fs::write(&cert_path, TEST_CERT_2).unwrap();
        assert!(reloader.reload_if_changed().await.is_err());
        assert!(Arc::ptr_eq(&before, &reloader.config().get_inner()));

        // Once the matching key lands, the next reload recovers cleanly.
        fs::write(&key_path, TEST_KEY_2).unwrap();
        assert!(reloader.reload_if_changed().await.unwrap());
        assert!(!Arc::ptr_eq(&before, &reloader.config().get_inner()));
    }

    #[tokio::test]
    async fn background_reload_loop_picks_up_rotated_cert() {
        crate::install_rustls_crypto_provider();
        let dir = ScratchDir::new("loop");
        let cert_path = dir.path().join("tls.crt");
        let key_path = dir.path().join("tls.key");
        fs::write(&cert_path, TEST_CERT_1).unwrap();
        fs::write(&key_path, TEST_KEY_1).unwrap();

        let reloader = TlsReloader::load(&cert_path, &key_path).await.unwrap();
        let config = reloader.config();
        let before = config.get_inner();
        let handle = reloader.spawn_reload_loop(Duration::from_millis(20));

        fs::write(&cert_path, TEST_CERT_2).unwrap();
        fs::write(&key_path, TEST_KEY_2).unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while Arc::ptr_eq(&before, &config.get_inner()) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "background reload loop did not refresh RustlsConfig within 2s"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        handle.abort();
    }
}
