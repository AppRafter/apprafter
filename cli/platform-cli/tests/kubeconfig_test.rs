// SPDX-License-Identifier: FSL-1.1-Apache-2.0
#![allow(deprecated)]
//! Integration tests for `apprafter kubeconfig`.
//!
//! The cold-fetch path exercises `ssh` against the live server and
//! is covered in-process by the FakeFetcher unit tests in
//! commands/kubeconfig.rs. These integration tests cover everything
//! else: clap surface, missing-state error, and the cache path
//! (which never touches SSH).
//!
//! v0.1.154 layout: state lives at
//! `<APPRAFTER_CONFIG_DIR>/state/<active-target>/.apprafter/state.json`.
//! Helpers below seed an active target "default" so `init` writes
//! into the per-target slot under an isolated config dir.

mod common;

use common::spawn::Spawn;

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::str::contains;

fn cli(sp: &Spawn) -> Command {
    sp.cmd(&[])
}

fn state_path(cfg_dir: &Path, target: &str) -> PathBuf {
    cfg_dir
        .join("state")
        .join(target)
        .join(".apprafter")
        .join("state.json")
}

struct Workspace {
    cwd: tempfile::TempDir,
    cfg_dir: tempfile::TempDir,
    spawn: Spawn,
}

fn workspace_with_state() -> Workspace {
    let cwd = tempfile::tempdir().unwrap();
    let cfg_dir = tempfile::tempdir().unwrap();
    let spawn = Spawn::new().with_store(cfg_dir.path());

    cli(&spawn)
        .args([
            "target",
            "add",
            "default",
            "--provider",
            "hetzner-cloud",
            "--token",
            &"a".repeat(64),
            "--region",
            "nbg1",
            "--tier",
            "solo",
            "--no-ping",
            "--no-interactive",
        ])
        .assert()
        .success();

    cli(&spawn)
        .current_dir(cwd.path())
        .args([
            "init",
            "--provider",
            "hetzner-cloud",
            "--tier",
            "solo",
            "--region",
            "nbg1",
        ])
        .assert()
        .success();

    Workspace {
        cwd,
        cfg_dir,
        spawn,
    }
}

#[test]
fn kubeconfig_without_hetzner_cloud_state_errors_with_hint() {
    let ws = workspace_with_state();
    cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .arg("kubeconfig")
        .assert()
        .failure()
        .stderr(contains("hetzner_cloud"))
        .stderr(contains("apply"));
}

#[test]
fn kubeconfig_prints_cached_yaml_without_touching_ssh() {
    let ws = workspace_with_state();

    let path = state_path(ws.cfg_dir.path(), "default");
    let raw = std::fs::read_to_string(&path).unwrap();
    let mut state: serde_json::Value = serde_json::from_str(&raw).unwrap();
    state["hetzner_cloud"] = serde_json::json!({
        "server_id": 1,
        "server_name": "platform-1",
        "ssh_key_ids": [],
        "network_id": null,
        "firewall_id": null,
        "floating_ip_ids": [],
        "kubeconfig_yaml": "apiVersion: v1\nkind: Config\nfrom: cache\n"
    });
    std::fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();

    cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .args(["kubeconfig", "--static"])
        .assert()
        .success()
        .stdout(contains("from: cache"));
}

#[test]
fn kubeconfig_decrypts_age_blob_using_identity_at_apprafter_age_key() {
    use age::secrecy::ExposeSecret;
    use std::io::Write;

    let ws = workspace_with_state();

    let identity = age::x25519::Identity::generate();
    let key_path = ws.spawn.path("age.key");
    {
        let mut f = std::fs::File::create(&key_path).unwrap();
        f.write_all(identity.to_string().expose_secret().as_bytes())
            .unwrap();
        f.write_all(b"\n").unwrap();
    }

    let recipient = identity.to_public();
    let plaintext = "apiVersion: v1\nkind: Config\nfrom: age\n";
    let mut armored_buf: Vec<u8> = Vec::new();
    {
        // age 0.11: an iterator of &dyn Recipient, validated eagerly.
        let recipient_ref: &dyn age::Recipient = &recipient;
        let encryptor = age::Encryptor::with_recipients(std::iter::once(recipient_ref)).unwrap();
        let armored = age::armor::ArmoredWriter::wrap_output(
            &mut armored_buf,
            age::armor::Format::AsciiArmor,
        )
        .unwrap();
        let mut writer = encryptor.wrap_output(armored).unwrap();
        writer.write_all(plaintext.as_bytes()).unwrap();
        let armor = writer.finish().unwrap();
        armor.finish().unwrap();
    }
    let armored = String::from_utf8(armored_buf).unwrap();

    let path = state_path(ws.cfg_dir.path(), "default");
    let raw = std::fs::read_to_string(&path).unwrap();
    let mut state: serde_json::Value = serde_json::from_str(&raw).unwrap();
    state["hetzner_cloud"] = serde_json::json!({
        "server_id": 1,
        "server_name": "platform-1",
        "ssh_key_ids": [],
        "network_id": null,
        "firewall_id": null,
        "floating_ip_ids": [],
        "kubeconfig_yaml": null,
        "kubeconfig_age": armored,
    });
    std::fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();

    cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .env("APPRAFTER_AGE_KEY", &key_path)
        .args(["kubeconfig", "--static"])
        .assert()
        .success()
        .stdout(contains("from: age"));
}

/// `plaintext`, sealed to `identity` as the target's cached kubeconfig.
fn cache_sealed_to(ws: &Workspace, identity: &age::x25519::Identity, plaintext: &str) {
    let armored = cli_core::secrets::encrypt_for_recipient(plaintext, &identity.to_public())
        .expect("seal the kubeconfig");
    let path = state_path(ws.cfg_dir.path(), "default");
    let raw = std::fs::read_to_string(&path).unwrap();
    let mut state: serde_json::Value = serde_json::from_str(&raw).unwrap();
    state["hetzner_cloud"] = serde_json::json!({
        "server_id": 1,
        "server_name": "platform-1",
        "ssh_key_ids": [],
        "network_id": null,
        "firewall_id": null,
        "floating_ip_ids": [],
        "kubeconfig_yaml": null,
        "kubeconfig_age": armored,
    });
    std::fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
}

/// WI-478: the key file `age-keygen -o` writes — `# created:` and `# public key:` lines, then
/// the key — is read as it is (d4a-h F2: it was the catch-all "invalid Bech32 encoding").
#[test]
fn kubeconfig_reads_a_key_file_in_age_keygens_format() {
    use age::secrecy::ExposeSecret;
    let ws = workspace_with_state();
    let identity = age::x25519::Identity::generate();
    cache_sealed_to(
        &ws,
        &identity,
        "apiVersion: v1\nkind: Config\nfrom: keygen\n",
    );
    let key_path = ws.spawn.path("age.key");
    let text = format!(
        "# created: 2026-10-14T18:00:00+01:00\n# public key: {}\n{}\n",
        identity.to_public(),
        identity.to_string().expose_secret()
    );
    std::fs::write(&key_path, &text).unwrap();
    cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .env("APPRAFTER_AGE_KEY", &key_path)
        .args(["kubeconfig", "--static"])
        .assert()
        .success()
        .stdout(contains("from: keygen"));
    assert_eq!(std::fs::read_to_string(&key_path).unwrap(), text);
}

/// WI-478: a key file with no key, or with two, is `age_key_identity_count` naming the file —
/// never the catch-all — and is left as it is.
#[test]
fn kubeconfig_refuses_a_key_file_with_no_key_or_two_by_name() {
    use age::secrecy::ExposeSecret;
    let ws = workspace_with_state();
    let identity = age::x25519::Identity::generate();
    cache_sealed_to(&ws, &identity, "apiVersion: v1\nkind: Config\n");
    let key = identity.to_string();
    let other = age::x25519::Identity::generate().to_string();
    for (name, text, says) in [
        (
            "none.key",
            format!("# public key: {}\n", identity.to_public()),
            "holds no key",
        ),
        (
            "two.key",
            format!("{}\n{}\n", key.expose_secret(), other.expose_secret()),
            "has 2 lines that are neither blank nor a comment",
        ),
    ] {
        let key_path = ws.spawn.path(name);
        std::fs::write(&key_path, &text).unwrap();
        let out = cli(&ws.spawn)
            .current_dir(ws.cwd.path())
            .env("APPRAFTER_AGE_KEY", &key_path)
            .arg("kubeconfig")
            .output()
            .unwrap();
        let stderr: String = String::from_utf8_lossy(&out.stderr)
            .replace('│', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(out.status.code(), Some(1), "{name}: {stderr}");
        assert!(out.stdout.is_empty(), "{name}");
        assert!(
            stderr.contains("apprafter::secrets::age_key_identity_count")
                && !stderr.contains("apprafter::cli::other")
                && stderr.contains(says),
            "{name}: {stderr}"
        );
        let unwrapped: String = stderr.split_whitespace().collect();
        let shown: String = key_path.display().to_string().split_whitespace().collect();
        assert!(unwrapped.contains(&shown), "{name}: {stderr}");
        assert_eq!(std::fs::read_to_string(&key_path).unwrap(), text, "{name}");
    }
}

/// Write a fake `kubectl` binary into `dir` that records argv and stdin JSON,
/// and replies with `response_body` (or exits 1 with `stderr_body`).
#[cfg(unix)]
fn install_fake_kubectl(
    dir: &Path,
    log_path: &Path,
    stdin_path: &Path,
    exit_code: i32,
    response_body: &str,
    stderr_body: &str,
) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        "#!/usr/bin/env bash\n\
         echo \"$*\" >> {log}\n\
         cat > {stdin}\n\
         if [ {code} -ne 0 ]; then\n\
           echo {err} >&2\n\
           exit {code}\n\
         fi\n\
         cat <<'JSON'\n\
         {resp}\n\
         JSON\n",
        log = log_path.display(),
        stdin = stdin_path.display(),
        code = exit_code,
        err = serde_json::json!(stderr_body),
        resp = response_body,
    );
    let path = dir.join("kubectl");
    std::fs::write(&path, script).unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
}

#[cfg(unix)]
const BOOTSTRAP_KC: &str = r#"apiVersion: v1
kind: Config
clusters:
- name: default
  cluster:
    server: https://203.0.113.10:6443
    certificate-authority-data: Q0FEQVRB
contexts:
- name: default
  context:
    cluster: default
    user: default-admin
current-context: default
users:
- name: default-admin
  user:
    client-certificate-data: Q0VSVA==
    client-key-data: S0VZ
"#;

#[cfg(unix)]
fn seed_bootstrap_kubeconfig(ws: &Workspace) -> PathBuf {
    let identity = age::x25519::Identity::generate();
    cache_sealed_to(ws, &identity, BOOTSTRAP_KC);
    let key_path = ws.spawn.path("age.key");
    use age::secrecy::ExposeSecret;
    std::fs::write(
        &key_path,
        format!("{}\n", identity.to_string().expose_secret()),
    )
    .unwrap();
    key_path
}

#[cfg(unix)]
#[test]
fn kubeconfig_default_mints_ephemeral_token_and_strips_static_creds() {
    let ws = workspace_with_state();
    let key_path = seed_bootstrap_kubeconfig(&ws);
    let bin = tempfile::tempdir().unwrap();
    let log = ws.spawn.path("kubectl.log");
    let stdin_log = ws.spawn.path("kubectl.stdin");
    install_fake_kubectl(
        bin.path(),
        &log,
        &stdin_log,
        0,
        r#"{"apiVersion":"authentication.k8s.io/v1","kind":"TokenRequest","status":{"token":"ephemeral-tok-123","expirationTimestamp":"2026-12-31T05:00:00Z"}}"#,
        "",
    );
    let path_env = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .env("APPRAFTER_AGE_KEY", &key_path)
        .env("PATH", path_env)
        .arg("kubeconfig")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr={stderr}");
    assert!(stdout.contains("token: ephemeral-tok-123"), "{stdout}");
    assert!(
        stdout.contains("server: https://203.0.113.10:6443"),
        "{stdout}"
    );
    assert!(
        stdout.contains("certificate-authority-data: Q0FEQVRB"),
        "{stdout}"
    );
    assert!(!stdout.contains("client-certificate-data"), "{stdout}");
    assert!(!stdout.contains("client-key-data"), "{stdout}");
    assert!(
        stderr.contains(
            "Minted ephemeral kubeconfig for apprafter-admin (expires 2026-12-31T05:00:00Z)"
        ),
        "{stderr}"
    );
    let argv = std::fs::read_to_string(&log).unwrap();
    assert!(argv.contains("--cache-dir"), "{argv}");
    assert!(
        argv.contains("create --raw /api/v1/namespaces/apprafter-system/serviceaccounts/apprafter-admin/token -f -"),
        "{argv}"
    );
    let req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&stdin_log).unwrap()).unwrap();
    assert_eq!(
        req.pointer("/spec/expirationSeconds")
            .and_then(|v| v.as_i64()),
        Some(7_200)
    );
}

#[cfg(unix)]
#[test]
fn kubeconfig_duration_passes_seconds_and_rejects_out_of_range() {
    let ws = workspace_with_state();
    let key_path = seed_bootstrap_kubeconfig(&ws);
    let bin = tempfile::tempdir().unwrap();
    let log = ws.spawn.path("kubectl.log");
    let stdin_log = ws.spawn.path("kubectl.stdin");
    install_fake_kubectl(
        bin.path(),
        &log,
        &stdin_log,
        0,
        r#"{"apiVersion":"authentication.k8s.io/v1","kind":"TokenRequest","status":{"token":"tok-30m","expirationTimestamp":"2026-12-31T03:30:00Z"}}"#,
        "",
    );
    let path_env = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );

    for bad in ["5m", "31d"] {
        cli(&ws.spawn)
            .current_dir(ws.cwd.path())
            .env("APPRAFTER_AGE_KEY", &key_path)
            .env("PATH", &path_env)
            .args(["kubeconfig", "--duration", bad])
            .assert()
            .failure()
            .stderr(contains("10m"));
    }
    assert!(
        !log.exists(),
        "invalid --duration must fail before invoking kubectl"
    );

    cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .env("APPRAFTER_AGE_KEY", &key_path)
        .env("PATH", &path_env)
        .args(["kubeconfig", "--duration", "30m"])
        .assert()
        .success()
        .stdout(contains("token: tok-30m"));
    let req: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&stdin_log).unwrap()).unwrap();
    assert_eq!(
        req.pointer("/spec/expirationSeconds")
            .and_then(|v| v.as_i64()),
        Some(1_800)
    );
}

#[test]
fn kubeconfig_static_and_duration_conflict() {
    let ws = workspace_with_state();
    cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .args(["kubeconfig", "--static", "--duration", "1h"])
        .assert()
        .failure()
        .stderr(contains("cannot be used with"));
}

#[cfg(unix)]
#[test]
fn kubeconfig_missing_admin_sa_suggests_static_and_upgrade() {
    let ws = workspace_with_state();
    let key_path = seed_bootstrap_kubeconfig(&ws);
    let bin = tempfile::tempdir().unwrap();
    let log = ws.spawn.path("kubectl.log");
    let stdin_log = ws.spawn.path("kubectl.stdin");
    install_fake_kubectl(
        bin.path(),
        &log,
        &stdin_log,
        1,
        "",
        "Error from server (NotFound): serviceaccounts \"apprafter-admin\" not found",
    );
    let path_env = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    cli(&ws.spawn)
        .current_dir(ws.cwd.path())
        .env("APPRAFTER_AGE_KEY", &key_path)
        .env("PATH", path_env)
        .arg("kubeconfig")
        .assert()
        .failure()
        .stderr(contains("--static"))
        .stderr(contains("apprafter-operator"));
}
