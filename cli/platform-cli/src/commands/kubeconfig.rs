// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Print the k3s kubeconfig for the current cluster, fetching it
//! over SSH on first use and caching the result in state.

use std::io::IsTerminal;

use apprafter_core::Context;
use cli_core::secrets::CachedSecret;
use cli_core::{CliError, Result};
use cli_providers::hetzner_cloud::{
    default_ssh_identity_path, rewrite_server_url, HetznerCloudClient, KubeconfigFetcher,
    SshKubeconfigFetcher, APPRAFTER_LABEL, APPRAFTER_LABEL_VALUE,
};
use cli_state::{HetznerCloudState, State, StatePaths};
use tracing::info;

use crate::commands::age_cache::{self, LostKey};
use crate::commands::hcloud::hcloud_base_url;
use crate::commands::state_paths::resolve_state_paths;

/// What to do when the age key the cache was encrypted under is lost (WI-457): a refetch then
/// needs a new key, which cannot read anything cached under the lost one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LostKeyPolicy {
    /// `apprafter kubeconfig`: list what a new key leaves unreadable, then ask at a terminal;
    /// `yes` is the answer where there is none.
    Ask { yes: bool },
    /// `up` and `restore --reprovision`: refuse, naming `apprafter kubeconfig --refresh`. They
    /// run unattended, and what a new key costs is for the user to agree to.
    Refuse,
}

/// Default ephemeral token lifetime (`2h`), minimum (`10m`), and maximum (`30d`).
pub(crate) const DEFAULT_TOKEN_DURATION_SECS: i64 = 7_200;
pub(crate) const MIN_TOKEN_DURATION_SECS: i64 = 600;
pub(crate) const MAX_TOKEN_DURATION_SECS: i64 = 2_592_000;
const ADMIN_SA_NAMESPACE: &str = "apprafter-system";
const ADMIN_SA_NAME: &str = "apprafter-admin";

pub fn run(
    refresh: bool,
    yes: bool,
    target_override: Option<&str>,
    duration: Option<&str>,
    static_bootstrap: bool,
) -> Result<()> {
    info!(refresh, yes, target_override, "kubeconfig invoked");
    tracing::debug!(duration, static_bootstrap, "kubeconfig token options");
    let expiration_seconds = if static_bootstrap {
        DEFAULT_TOKEN_DURATION_SECS
    } else {
        match duration {
            Some(raw) => parse_token_duration(raw)?,
            None => DEFAULT_TOKEN_DURATION_SECS,
        }
    };
    // A declined new key is an error (`NewAgeKeyDeclined`), never a quiet exit: stdout is the
    // kubeconfig, and an empty one with status 0 would pass for success (review #5/#12).
    let Fetched { yaml, new_key } =
        fetch_and_cache_outcome(refresh, target_override, LostKeyPolicy::Ask { yes })?;
    if let Some(lost) = new_key {
        eprint!("{}", lost.after());
    }
    if static_bootstrap {
        eprintln!(
            "warning: printing the static cluster-admin bootstrap kubeconfig (--static); \
             omit --static to mint a short-lived token"
        );
        print!("{yaml}");
    } else {
        let ctx = crate::context::legacy_context()?;
        let kc_file = crate::commands::k8s_helpers::materialise(&ctx, &yaml)?;
        let Some(raw_response) = crate::commands::k8s_helpers::kubectl_create_token_request(
            ADMIN_SA_NAMESPACE,
            ADMIN_SA_NAME,
            expiration_seconds,
            kc_file.path(),
        )?
        else {
            return Err(CliError::Other(format!(
                "ServiceAccount {ADMIN_SA_NAMESPACE}/{ADMIN_SA_NAME} was not found in the cluster. \
                 Upgrade the apprafter-operator chart to create it, or re-run with `--static` for \
                 break-glass access to the cached bootstrap kubeconfig."
            )));
        };
        let (token, expires_at) = parse_token_request_response(&raw_response)?;
        let ephemeral_yaml = build_token_kubeconfig(&yaml, &token)?;
        print!("{ephemeral_yaml}");
        eprintln!("Minted ephemeral kubeconfig for {ADMIN_SA_NAME} (expires {expires_at})");
    }
    age_cache::note_outside_lock(&crate::context::legacy_context()?, "the kubeconfig");
    Ok(())
}

/// Parse a Go-style duration string (`s`, `m`, `h`, `d`; compound values like
/// `1h30m` allowed) into seconds bounded to `[10m, 30d]`.
pub(crate) fn parse_token_duration(raw: &str) -> Result<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(CliError::Other(
            "invalid --duration '': expected e.g. 30m, 2h, 24h, 7d (range 10m..30d)".to_string(),
        ));
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut total: i64 = 0;
    let mut saw_part = false;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return Err(CliError::Other(format!(
                "invalid --duration '{raw}': expected integer followed by s, m, h, or d (range 10m..30d)"
            )));
        }
        let n: i64 = s[start..i].parse().map_err(|_| {
            CliError::Other(format!(
                "invalid --duration '{raw}': number out of range (allowed range 10m..30d)"
            ))
        })?;
        if i >= bytes.len() {
            return Err(CliError::Other(format!(
                "invalid --duration '{raw}': missing unit suffix (use s, m, h, or d)"
            )));
        }
        let mult = match bytes[i] {
            b's' => 1i64,
            b'm' => 60i64,
            b'h' => 3_600i64,
            b'd' => 86_400i64,
            other => {
                return Err(CliError::Other(format!(
                    "invalid --duration '{raw}': unknown unit '{}' (use s, m, h, or d)",
                    other as char
                )));
            }
        };
        i += 1;
        let part = n.checked_mul(mult).ok_or_else(|| {
            CliError::Other(format!(
                "invalid --duration '{raw}': duration overflow (allowed range 10m..30d)"
            ))
        })?;
        total = total.checked_add(part).ok_or_else(|| {
            CliError::Other(format!(
                "invalid --duration '{raw}': duration overflow (allowed range 10m..30d)"
            ))
        })?;
        saw_part = true;
    }
    if !saw_part || !(MIN_TOKEN_DURATION_SECS..=MAX_TOKEN_DURATION_SECS).contains(&total) {
        return Err(CliError::Other(format!(
            "invalid --duration '{raw}': must be between 10m (600s) and 30d (2592000s)"
        )));
    }
    Ok(total)
}

fn parse_token_request_response(raw_json: &str) -> Result<(String, String)> {
    let val: serde_json::Value = serde_json::from_str(raw_json)
        .map_err(|e| CliError::Other(format!("parse TokenRequest response: {e}")))?;
    let token = val
        .pointer("/status/token")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CliError::Other("TokenRequest response missing non-empty status.token".to_string())
        })?
        .to_string();
    let expires_at = val
        .pointer("/status/expirationTimestamp")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string();
    Ok((token, expires_at))
}

/// Build a clean token-only v1 kubeconfig YAML from the cached bootstrap
/// kubeconfig and a freshly minted `apprafter-admin` bearer token. Strips all
/// static client certificates, client keys, and basic-auth fields.
pub(crate) fn build_token_kubeconfig(bootstrap_yaml: &str, token: &str) -> Result<String> {
    let doc: serde_json::Value = serde_saphyr::from_str(bootstrap_yaml).map_err(|e| {
        CliError::Other(format!(
            "parse bootstrap kubeconfig YAML: {}",
            e.without_snippet()
        ))
    })?;
    let current_ctx_name = doc
        .get("current-context")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CliError::Other("bootstrap kubeconfig is missing current-context".to_string())
        })?;
    let ctx_entry = doc
        .get("contexts")
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| {
            arr.iter().find(|c| {
                c.get("name").and_then(serde_json::Value::as_str) == Some(current_ctx_name)
            })
        })
        .ok_or_else(|| {
            CliError::Other(format!(
                "bootstrap kubeconfig does not define context '{current_ctx_name}'"
            ))
        })?;
    let cluster_name = ctx_entry
        .pointer("/context/cluster")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CliError::Other(format!(
                "context '{current_ctx_name}' is missing cluster reference"
            ))
        })?;
    let cluster_obj = doc
        .get("clusters")
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|c| c.get("name").and_then(serde_json::Value::as_str) == Some(cluster_name))
        })
        .and_then(|c| c.get("cluster"))
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| {
            CliError::Other(format!(
                "bootstrap kubeconfig does not define cluster '{cluster_name}'"
            ))
        })?;
    let mut clean_cluster = serde_json::Map::new();
    for key in [
        "server",
        "certificate-authority-data",
        "certificate-authority",
        "insecure-skip-tls-verify",
    ] {
        if let Some(val) = cluster_obj.get(key) {
            clean_cluster.insert(key.to_string(), val.clone());
        }
    }
    if !clean_cluster.contains_key("server") {
        return Err(CliError::Other(format!(
            "cluster '{cluster_name}' in bootstrap kubeconfig is missing server"
        )));
    }
    let out = serde_json::json!({
        "apiVersion": "v1",
        "kind": "Config",
        "clusters": [{
            "name": cluster_name,
            "cluster": clean_cluster,
        }],
        "contexts": [{
            "name": current_ctx_name,
            "context": {
                "cluster": cluster_name,
                "user": ADMIN_SA_NAME,
            }
        }],
        "current-context": current_ctx_name,
        "users": [{
            "name": ADMIN_SA_NAME,
            "user": {
                "token": token,
            }
        }]
    });
    serde_saphyr::to_string(&out)
        .map_err(|e| CliError::Other(format!("encode ephemeral kubeconfig YAML: {e}")))
}

/// Resolve / fetch / cache the kubeconfig, returning the YAML
/// without printing. Split out from `run` so `bootstrap-all` (and
/// future orchestrators) can retry the cold-fetch loop in-process
/// without spawning a child or capturing stdout.
///
/// Unattended, so it never replaces a lost age key: that is [`CliError::AgeKeyMissing`], whose
/// help names `apprafter kubeconfig --refresh`, which asks first.
pub fn fetch_and_cache(refresh: bool, target_override: Option<&str>) -> Result<String> {
    fetch_and_cache_outcome(refresh, target_override, LostKeyPolicy::Refuse).map(|f| f.yaml)
}

/// A fetched (or cached) kubeconfig.
#[derive(Debug)]
pub(crate) struct Fetched {
    pub yaml: String,
    /// The lost key, when this fetch created the new key that replaced it: what the user is
    /// told is left to fetch again. `None` when no key was created here, even after agreeing to
    /// one: a key that appeared at the path meanwhile is used instead (review #10).
    pub new_key: Option<LostKey>,
}

fn fetch_and_cache_outcome(
    refresh: bool,
    target_override: Option<&str>,
    policy: LostKeyPolicy,
) -> Result<Fetched> {
    // Per-target state (v0.1.154). `bootstrap-all` calls into this
    // in a tight retry loop, so the migration helper inside
    // `resolve_state_paths` is no-cost after the first iteration —
    // the legacy file has already been moved.
    let resolved = resolve_state_paths(target_override)?;
    let ctx = crate::context::legacy_context()?;
    let site = CacheSite {
        paths: &resolved.paths,
        ctx: &ctx,
        target: &resolved.target_name,
    };
    let mut on_lost_key = |lost: &LostKey| answer_lost_key(policy, lost, &mut ask_at_terminal);
    // Cold path or --refresh: SSH-fetch from the live server. The token:
    // HCLOUD_TOKEN, else the stored token of `--target` or the CLI
    // default, through the core (`crate::token`, D.4a T15).
    let mut fetch = |hetzner: &HetznerCloudState| {
        let token = crate::token::hetzner_token(target_override)?;
        let client = HetznerCloudClient::new(hcloud_base_url(), token);
        let public_ip = resolve_public_ip(&client, hetzner.server_id)?;
        let fetcher = SshKubeconfigFetcher::new(
            default_ssh_identity_path(),
            resolved.paths.known_hosts_file(),
        );
        compute_kubeconfig(&fetcher, &public_ip)
    };
    fetch_and_cache_at(&site, refresh, &mut on_lost_key, &mut fetch)
}

/// `policy`'s answer to a lost key: `Ok` agrees to a new one, an error refuses it. `Refuse`
/// (`up`) is [`CliError::AgeKeyMissing`] without asking or printing; `Ask { yes: true }` agrees
/// without asking; otherwise `ask` decides.
fn answer_lost_key(
    policy: LostKeyPolicy,
    lost: &LostKey,
    ask: &mut dyn FnMut(&LostKey) -> Result<()>,
) -> Result<()> {
    match policy {
        LostKeyPolicy::Refuse => Err(age_cache::missing(
            &lost.target,
            &lost.key_path,
            lost.lost_vaults().map(|ids| ids.join(", ")),
        )),
        LostKeyPolicy::Ask { yes: true } => Ok(()),
        LostKeyPolicy::Ask { yes: false } => ask(lost),
    }
}

/// The question for a new key: list what it leaves unreadable, then ask, at a terminal. The
/// prompt and the list go to stderr, where `inquire` draws: stdout is the kubeconfig. With no
/// terminal it refuses, naming `--yes`.
fn ask_at_terminal(lost: &LostKey) -> Result<()> {
    eprint!("{}", lost.explain());
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return Err(CliError::ConfirmationRequired {
            action: format!("creating a new age key at {}", lost.key_path.display()),
        });
    }
    prompt_answer(
        inquire::Confirm::new("Create a new age key?")
            .with_default(false)
            .prompt(),
        lost,
    )
}

/// The prompt's answer as one outcome: yes agrees; no, Esc and Ctrl-C are the same refusal,
/// [`CliError::NewAgeKeyDeclined`] (review #5/#12); a prompt that failed is its own error.
fn prompt_answer(
    answer: std::result::Result<bool, inquire::InquireError>,
    lost: &LostKey,
) -> Result<()> {
    use inquire::InquireError;
    match answer {
        Ok(true) => Ok(()),
        Ok(false) | Err(InquireError::OperationCanceled | InquireError::OperationInterrupted) => {
            Err(CliError::NewAgeKeyDeclined {
                path: lost.key_path.display().to_string(),
                target: lost.target.clone(),
            })
        }
        Err(e) => Err(CliError::Other(format!("confirmation prompt: {e}"))),
    }
}

/// Where a target's kubeconfig is cached, and the context whose secret store reads and caches
/// it: a first use or an agreed replacement creates the shared age key at
/// `ctx.age_key_path()`.
pub(crate) struct CacheSite<'a> {
    pub paths: &'a StatePaths,
    pub ctx: &'a Context,
    pub target: &'a str,
}

/// The kubeconfig of `site.target`: the cached copy, or (cold, or `refresh`) a fresh one from
/// its node, cached encrypted under the age key.
///
/// The cached copy is read only to be printed, never on the way to a refetch, so a lost or
/// different key cannot stop `--refresh` (GOTCHA-121). Reading it never creates a key
/// (GOTCHA-120). A refetch caches under the key there is; with none, a first use creates one,
/// and a lost one (`SecretStore::held` is not empty) is replaced only when `on_lost_key` agrees
/// (`Ok`) — before anything is fetched, so a refusal or a decline (its error) costs nothing.
/// The key is created only after the node answered, so a failed fetch leaves none behind; a
/// key that appeared meanwhile is used, never replaced. After a lost key, this target's Argo CD
/// password is dropped when the key used cannot open it (it was cached under the lost one), so
/// `argocd-password` fetches it again instead of failing on it. Every read, open and the
/// recipient go through the core's secret store; the key's creation and the write are the
/// store's (`SecretStore::new_cache`, `write_cache`), under the store lock.
pub(crate) fn fetch_and_cache_at(
    site: &CacheSite<'_>,
    refresh: bool,
    on_lost_key: &mut dyn FnMut(&LostKey) -> Result<()>,
    fetch: &mut dyn FnMut(&HetznerCloudState) -> Result<String>,
) -> Result<Fetched> {
    let secrets = site.ctx.secrets();
    let key_path = site.ctx.age_key_path();
    let state = State::load_or_default(site.paths)?;
    let hetzner = state.hetzner_cloud.clone().ok_or_else(|| {
        CliError::Other(
            "state has no hetzner_cloud section; run `apprafter apply` first".to_string(),
        )
    })?;

    let cached = hetzner.kubeconfig_age.is_some() || hetzner.kubeconfig_yaml.is_some();
    if cached && !refresh {
        let yaml = age_cache::cached_kubeconfig(&secrets, &hetzner, site.target)?;
        return Ok(Fetched {
            yaml: yaml.as_str().to_owned(),
            new_key: None,
        });
    }

    let lost = match secrets.cache_key(site.target) {
        Ok(_) => None,
        Err(CliError::AgeKeyMissing { .. }) => {
            let held = secrets.held()?;
            if held.is_empty() {
                None
            } else {
                let lost = LostKey {
                    key_path: key_path.to_path_buf(),
                    target: site.target.to_string(),
                    held,
                };
                on_lost_key(&lost)?;
                Some(lost)
            }
        }
        Err(e) => return Err(e),
    };

    let yaml = fetch(&hetzner)?;

    // The key is settled now, after the node answered (a failed fetch leaves no key behind)
    // and before the store lock (a prompt never runs under it): a first use or the agreed
    // replacement creates it, in files only; a key that appeared meanwhile is used, never
    // replaced (review #10). The write takes the lock; after a replaced key the Argo CD
    // password the new key cannot open is dropped, so `argocd-password` fetches it again.
    let new = secrets.new_cache(site.target, CachedSecret::Kubeconfig, true)?;
    let held = crate::commands::target::store_lock(&site.ctx.store())?;
    let written = secrets.write_cache(&held, site.paths, new, &yaml, lost.is_some())?;
    Ok(Fetched {
        yaml,
        new_key: lost.filter(|_| written.created_key),
    })
}

/// The node's kubeconfig with its loopback `server:` URL pointed at `public_ip`. Decoupled
/// from the real SSH so tests can drive it with a fake fetcher.
pub(crate) fn compute_kubeconfig<F: KubeconfigFetcher>(
    fetcher: &F,
    public_ip: &str,
) -> Result<String> {
    let raw = fetcher.fetch(public_ip)?;
    Ok(rewrite_server_url(&raw, public_ip))
}

fn resolve_public_ip(client: &HetznerCloudClient, server_id: u64) -> Result<String> {
    let resp = client.list_servers()?;
    let server = resp
        .servers
        .into_iter()
        .find(|s| {
            s.id == server_id
                && s.labels.get(APPRAFTER_LABEL).map(String::as_str) == Some(APPRAFTER_LABEL_VALUE)
        })
        .ok_or_else(|| {
            CliError::Other(format!(
                "server id {server_id} not found among apprafter-tagged servers"
            ))
        })?;
    let ip = server
        .public_net
        .and_then(|p| p.ipv4)
        .map(|v| v.ip)
        .ok_or_else(|| {
            CliError::Other(format!(
                "server id {server_id} has no public IPv4 yet — wait for cloud-init"
            ))
        })?;
    Ok(ip)
}

#[cfg(test)]
#[allow(deprecated)]
mod tests {
    use super::*;
    use age::x25519::Identity;
    use cli_core::secrets::{
        decrypt_with_identity, encrypt_for_recipient, load_identity, load_or_create_identity,
    };
    use cli_core::target::TargetStorePaths;
    use std::path::Path;

    struct FakeFetcher {
        body: String,
        called: std::cell::Cell<u32>,
    }

    impl FakeFetcher {
        fn new(body: &str) -> Self {
            Self {
                body: body.into(),
                called: std::cell::Cell::new(0),
            }
        }
    }

    impl KubeconfigFetcher for FakeFetcher {
        fn fetch(&self, _host: &str) -> Result<String> {
            self.called.set(self.called.get() + 1);
            Ok(self.body.clone())
        }
    }

    #[test]
    fn the_fetch_rewrites_the_server_url() {
        let f = FakeFetcher::new(
            "apiVersion: v1\nclusters:\n- cluster:\n    server: https://127.0.0.1:6443\n",
        );
        let out = compute_kubeconfig(&f, "203.0.113.10").unwrap();
        assert_eq!(f.called.get(), 1);
        assert!(out.contains("server: https://203.0.113.10:6443"), "{out}");
        assert!(!out.contains("127.0.0.1"));
    }

    // ---- fetch_and_cache_at (WI-457) -----------------------------------------------------

    const FETCHED: &str = "apiVersion: v1\nfrom: node\n";

    /// A store under a tempdir: targets `prod` (whose kubeconfig is fetched) and any others the
    /// test seeds, and a context whose age key is `<dir>/home/.config/apprafter/age.key`
    /// (absent until a test makes it).
    struct World {
        _dir: tempfile::TempDir,
        ctx: Context,
        store: TargetStorePaths,
        key: std::path::PathBuf,
    }

    impl World {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:1")
                .with_home_dir(Some(dir.path().join("home")));
            let store = ctx.store();
            let key = ctx.age_key_path().to_path_buf();
            Self {
                _dir: dir,
                ctx,
                store,
                key,
            }
        }

        fn paths(&self, target: &str) -> StatePaths {
            StatePaths::for_active_target(&self.store, target)
        }

        /// Target `name` with these `hetzner_cloud` fields beside a server id and name.
        fn seed(&self, name: &str, fields: serde_json::Value) {
            let dir = self.store.root().join("targets").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("config.yaml"), "provider: hetzner-cloud\n").unwrap();
            let mut h = serde_json::json!({"server_id": 7, "server_name": name});
            h.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            let paths = self.paths(name);
            std::fs::create_dir_all(paths.state_dir()).unwrap();
            std::fs::write(
                paths.state_file(),
                serde_json::json!({ "hetzner_cloud": h }).to_string(),
            )
            .unwrap();
        }

        fn state(&self, target: &str) -> HetznerCloudState {
            State::load_or_default(&self.paths(target))
                .unwrap()
                .hetzner_cloud
                .unwrap()
        }

        fn raw_state(&self, target: &str) -> String {
            std::fs::read_to_string(self.paths(target).state_file()).unwrap()
        }

        fn key(&self) -> Identity {
            load_or_create_identity(&self.key).unwrap()
        }

        /// `fetch_and_cache_at` for `prod`, answering a lost key with `answer`; returns the
        /// outcome, the lost keys asked about and how often the node was read.
        fn run(
            &self,
            refresh: bool,
            answer: Result<()>,
            node: Result<String>,
        ) -> (Result<Fetched>, Vec<LostKey>, u32) {
            let mut node = Some(node);
            self.run_fetching(refresh, answer, &mut || node.take().expect("fetched once"))
        }

        /// [`World::run`] with the node's answer from `node`, which may act while it answers.
        fn run_fetching(
            &self,
            refresh: bool,
            answer: Result<()>,
            node: &mut dyn FnMut() -> Result<String>,
        ) -> (Result<Fetched>, Vec<LostKey>, u32) {
            let paths = self.paths("prod");
            let site = CacheSite {
                paths: &paths,
                ctx: &self.ctx,
                target: "prod",
            };
            let mut asked = Vec::new();
            let mut answer = Some(answer);
            let mut on_lost_key = |lost: &LostKey| {
                asked.push(lost.clone());
                answer.take().expect("asked once")
            };
            let mut fetched = 0;
            let mut fetch = |_: &HetznerCloudState| {
                fetched += 1;
                node()
            };
            let out = fetch_and_cache_at(&site, refresh, &mut on_lost_key, &mut fetch);
            (out, asked, fetched)
        }
    }

    /// Write `id` as the key file at `path`, as a user putting a key back would.
    fn put_key(path: &Path, id: &Identity) {
        use age::secrecy::ExposeSecret;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{}\n", id.to_string().expose_secret())).unwrap();
    }

    fn armored_for(id: &Identity, text: &str) -> String {
        encrypt_for_recipient(text, &id.to_public()).unwrap()
    }

    fn yaml(out: Result<Fetched>) -> (String, Option<LostKey>) {
        let Fetched { yaml, new_key } = out.unwrap();
        (yaml, new_key)
    }

    /// The decline the question answers with (no, Esc, Ctrl-C).
    fn declined() -> CliError {
        CliError::NewAgeKeyDeclined {
            path: "/k/age.key".into(),
            target: "prod".into(),
        }
    }

    #[test]
    fn the_cache_is_printed_without_reading_the_node() {
        let w = World::new();
        let id = w.key();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&id, "from: cache\n")}),
        );
        let (out, asked, fetched) = w.run(false, Ok(()), Ok(FETCHED.into()));
        assert_eq!(yaml(out).0, "from: cache\n");
        assert_eq!((asked.len(), fetched), (0, 0));
    }

    #[test]
    fn refresh_reads_the_node_even_with_a_cache_and_caches_it_under_the_key() {
        let w = World::new();
        let id = w.key();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&id, "from: cache\n"),
                               "kubeconfig_yaml": "stale: plaintext\n"}),
        );
        let (out, asked, fetched) = w.run(true, Ok(()), Ok(FETCHED.into()));
        assert_eq!(yaml(out), (FETCHED.to_string(), None));
        assert_eq!((asked.len(), fetched), (0, 1));
        let h = w.state("prod");
        assert_eq!(
            decrypt_with_identity(h.kubeconfig_age.as_deref().unwrap(), &id).unwrap(),
            FETCHED
        );
        assert!(h.kubeconfig_yaml.is_none(), "the plaintext slot is cleared");
    }

    /// GOTCHA-120: without `--refresh` a lost key is a read that fails naming the recovery —
    /// never a new key.
    #[test]
    fn a_lost_key_without_refresh_names_the_recovery_and_creates_nothing() {
        let w = World::new();
        let old = Identity::generate();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&old, "from: cache\n")}),
        );
        let before = w.raw_state("prod");
        let (out, asked, fetched) = w.run(false, Ok(()), Ok(FETCHED.into()));
        let err = out.unwrap_err();
        assert!(
            matches!(&err, CliError::AgeKeyMissing { target, .. } if target == "prod"),
            "{err:?}"
        );
        assert_eq!((asked.len(), fetched), (0, 0));
        assert!(!w.key.exists(), "a read never creates a key");
        assert_eq!(w.raw_state("prod"), before);
    }

    /// GOTCHA-121: `--refresh` with the key lost never decrypts the cache. It asks, listing
    /// what a new key leaves unreadable, reads the node, and caches under a new key; this
    /// target's Argo CD password, cached under the lost key, is dropped.
    #[test]
    fn refresh_with_a_lost_key_asks_then_caches_under_a_new_key() {
        let w = World::new();
        let old = Identity::generate();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&old, "from: cache\n"),
                               "argocd_admin_password_age": armored_for(&old, "pw")}),
        );
        w.seed(
            "staging",
            serde_json::json!({"kubeconfig_age": armored_for(&old, "s\n")}),
        );
        let staging_before = w.raw_state("staging");
        let (out, asked, fetched) = w.run(true, Ok(()), Ok(FETCHED.into()));
        let (got, new_key) = yaml(out);
        assert_eq!(got, FETCHED);
        assert_eq!(fetched, 1);
        assert_eq!(asked.len(), 1);
        let lost = &asked[0];
        assert_eq!(
            (lost.target.as_str(), lost.key_path.as_path()),
            ("prod", w.key.as_path())
        );
        let held: Vec<(&str, &age_cache::Holding)> = lost
            .held
            .iter()
            .map(|h| (h.target.as_str(), &h.what))
            .collect();
        use age_cache::Holding::Secret;
        assert_eq!(
            held,
            [
                ("prod", &Secret(CachedSecret::Kubeconfig)),
                ("prod", &Secret(CachedSecret::ArgocdPassword)),
                ("staging", &Secret(CachedSecret::Kubeconfig)),
            ]
        );
        assert_eq!(
            new_key.as_ref(),
            Some(lost),
            "the summary is of the same key"
        );

        let new = load_identity(&w.key).unwrap().expect("a new key");
        let h = w.state("prod");
        assert_eq!(
            decrypt_with_identity(h.kubeconfig_age.as_deref().unwrap(), &new).unwrap(),
            FETCHED
        );
        assert!(
            h.argocd_admin_password_age.is_none(),
            "the password cached under the lost key is dropped"
        );
        assert_eq!(
            w.raw_state("staging"),
            staging_before,
            "other targets untouched"
        );
    }

    /// A decline is the error it answers with (review #5/#12), before the node is read.
    #[test]
    fn a_declined_new_key_reads_and_writes_nothing() {
        let w = World::new();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&Identity::generate(), "c\n")}),
        );
        let before = w.raw_state("prod");
        let (out, asked, fetched) = w.run(true, Err(declined()), Ok(FETCHED.into()));
        assert!(
            matches!(out.unwrap_err(), CliError::NewAgeKeyDeclined { .. }),
            "the decline is the error"
        );
        assert_eq!((asked.len(), fetched), (1, 0));
        assert!(!w.key.exists());
        assert_eq!(w.raw_state("prod"), before);
    }

    /// A refusal from `on_lost_key` — what `up`'s policy answers ([`answer_lost_key`]) — is the
    /// error, before the node is read.
    #[test]
    fn a_refused_new_key_reads_and_writes_nothing() {
        let w = World::new();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&Identity::generate(), "c\n")}),
        );
        let before = w.raw_state("prod");
        let refusal = age_cache::missing("prod", &w.key, None);
        let (out, asked, fetched) = w.run(true, Err(refusal), Ok(FETCHED.into()));
        assert!(
            matches!(out.unwrap_err(), CliError::AgeKeyMissing { .. }),
            "the refusal is the error"
        );
        assert_eq!((asked.len(), fetched), (1, 0));
        assert!(!w.key.exists());
        assert_eq!(w.raw_state("prod"), before);
    }

    #[test]
    fn a_failed_fetch_after_agreeing_leaves_no_key() {
        let w = World::new();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&Identity::generate(), "c\n")}),
        );
        let before = w.raw_state("prod");
        let (out, asked, fetched) = w.run(
            true,
            Ok(()),
            Err(CliError::Other("ssh: connection refused".into())),
        );
        assert!(out.unwrap_err().to_string().contains("connection refused"));
        assert_eq!((asked.len(), fetched), (1, 1));
        assert!(
            !w.key.exists(),
            "the key is created only once the node answered"
        );
        assert_eq!(w.raw_state("prod"), before);
    }

    /// A key that does not open the cache (one an older CLI created on a read) is still a key:
    /// `--refresh` caches under it without asking, and leaves the password alone.
    #[test]
    fn refresh_with_a_key_that_does_not_open_the_cache_replaces_it_without_asking() {
        let w = World::new();
        let id = w.key();
        let other = Identity::generate();
        let password = armored_for(&other, "pw");
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&other, "c\n"),
                               "argocd_admin_password_age": password}),
        );
        let (out, asked, fetched) = w.run(true, Ok(()), Ok(FETCHED.into()));
        assert_eq!(yaml(out), (FETCHED.to_string(), None));
        assert_eq!((asked.len(), fetched), (0, 1));
        let h = w.state("prod");
        assert_eq!(
            decrypt_with_identity(h.kubeconfig_age.as_deref().unwrap(), &id).unwrap(),
            FETCHED
        );
        assert_eq!(
            h.argocd_admin_password_age.as_deref(),
            Some(password.as_str())
        );
        assert_eq!(
            load_identity(&w.key)
                .unwrap()
                .unwrap()
                .to_public()
                .to_string(),
            id.to_public().to_string(),
            "the key is kept"
        );
    }

    /// Nothing cached anywhere: the first fetch creates the key, as it always has.
    #[test]
    fn a_first_use_creates_the_key_without_asking() {
        let w = World::new();
        w.seed("prod", serde_json::json!({}));
        w.seed("staging", serde_json::json!({"kubeconfig_yaml": "plain\n"}));
        let (out, asked, fetched) = w.run(false, Err(declined()), Ok(FETCHED.into()));
        assert_eq!(yaml(out), (FETCHED.to_string(), None));
        assert_eq!((asked.len(), fetched), (0, 1));
        let id = load_identity(&w.key).unwrap().expect("created");
        assert_eq!(
            decrypt_with_identity(w.state("prod").kubeconfig_age.as_deref().unwrap(), &id).unwrap(),
            FETCHED
        );
    }

    /// A target with no cache of its own still needs the lost key's consent: a new key would
    /// leave another target's cache unreadable.
    #[test]
    fn a_cold_fetch_beside_another_targets_cache_asks() {
        let w = World::new();
        w.seed("prod", serde_json::json!({}));
        w.seed(
            "staging",
            serde_json::json!({"argocd_admin_password_age": armored_for(&Identity::generate(), "pw")}),
        );
        let (out, asked, fetched) = w.run(false, Err(declined()), Ok(FETCHED.into()));
        assert!(matches!(
            out.unwrap_err(),
            CliError::NewAgeKeyDeclined { .. }
        ));
        assert_eq!((asked.len(), fetched), (1, 0));
        assert_eq!(asked[0].held.len(), 1);
        assert_eq!(asked[0].held[0].target, "staging");
        assert!(!w.key.exists());
    }

    /// Review #10: a key that appears at the path while the node is read — the lost one put
    /// back, as `explain` suggests — is the key the fetch caches under, and is never replaced.
    /// The decision to drop this target's password is taken with that key: it opens the
    /// password, so the password stays, and nothing claims a new key was created.
    #[test]
    fn a_key_that_appears_during_the_fetch_is_used_and_what_it_opens_stays() {
        let w = World::new();
        let old = Identity::generate();
        let password = armored_for(&old, "pw");
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&old, "c\n"),
                               "argocd_admin_password_age": password}),
        );
        let (out, asked, fetched) = w.run_fetching(true, Ok(()), &mut || {
            put_key(&w.key, &old);
            Ok(FETCHED.into())
        });
        let (got, new_key) = yaml(out);
        assert_eq!(got, FETCHED);
        assert_eq!((asked.len(), fetched), (1, 1));
        assert!(new_key.is_none(), "no key was created here: {new_key:?}");
        let h = w.state("prod");
        assert_eq!(
            decrypt_with_identity(h.kubeconfig_age.as_deref().unwrap(), &old).unwrap(),
            FETCHED,
            "cached under the key that appeared"
        );
        assert_eq!(
            h.argocd_admin_password_age.as_deref(),
            Some(password.as_str()),
            "the key that appeared opens the password, so it is kept"
        );
    }

    /// Review #10: a different key appearing in that window (another recovery's new key) is
    /// used too, and drops the password only because it cannot open it.
    #[test]
    fn another_key_that_appears_during_the_fetch_drops_what_it_cannot_open() {
        let w = World::new();
        let old = Identity::generate();
        let other = Identity::generate();
        w.seed(
            "prod",
            serde_json::json!({"kubeconfig_age": armored_for(&old, "c\n"),
                               "argocd_admin_password_age": armored_for(&old, "pw")}),
        );
        let (out, _, _) = w.run_fetching(true, Ok(()), &mut || {
            put_key(&w.key, &other);
            Ok(FETCHED.into())
        });
        let (_, new_key) = yaml(out);
        assert!(new_key.is_none(), "no key was created here: {new_key:?}");
        let h = w.state("prod");
        assert_eq!(
            decrypt_with_identity(h.kubeconfig_age.as_deref().unwrap(), &other).unwrap(),
            FETCHED
        );
        assert!(h.argocd_admin_password_age.is_none());
    }

    fn lost_prod() -> LostKey {
        LostKey {
            key_path: "/k/age.key".into(),
            target: "prod".into(),
            held: Vec::new(),
        }
    }

    /// Review #0: `up` and `restore --reprovision` (`Refuse`) never agree to a new key: their
    /// answer is the missing-key error, reached without asking or printing. `--yes` agrees
    /// without asking; only `kubeconfig` without it asks.
    #[test]
    fn the_policy_answers_a_lost_key() {
        let lost = lost_prod();
        let mut never = |_: &LostKey| -> Result<()> { panic!("asked") };
        let err = answer_lost_key(LostKeyPolicy::Refuse, &lost, &mut never).unwrap_err();
        assert!(
            matches!(&err, CliError::AgeKeyMissing { path, target, .. }
                if path == "/k/age.key" && target == "prod"),
            "{err:?}"
        );
        answer_lost_key(LostKeyPolicy::Ask { yes: true }, &lost, &mut never).unwrap();
        let mut asked = 0;
        let err = answer_lost_key(LostKeyPolicy::Ask { yes: false }, &lost, &mut |_| {
            asked += 1;
            Err(declined())
        })
        .unwrap_err();
        assert!(matches!(err, CliError::NewAgeKeyDeclined { .. }), "{err:?}");
        assert_eq!(asked, 1);
    }

    /// d4a-h F13's residue: `up`'s refusal of a lost key whose caches record the target store
    /// vault they were sealed to names that vault, so its help never says "restore the age key
    /// file".
    #[test]
    fn the_refusal_of_a_lost_key_names_a_lost_vault_its_caches_record() {
        let lost = LostKey {
            held: vec![age_cache::Held {
                target: "prod".into(),
                what: age_cache::Holding::Secret(CachedSecret::Kubeconfig),
                sealed_to: Some(cli_state::SealedTo::StoreVault {
                    store_id: "0123456789abcdef".into(),
                    vault_id: None,
                }),
            }],
            ..lost_prod()
        };
        let mut never = |_: &LostKey| -> Result<()> { panic!("asked") };
        let err = answer_lost_key(LostKeyPolicy::Refuse, &lost, &mut never).unwrap_err();
        assert!(
            matches!(&err, CliError::AgeKeyMissing { lost_vault: Some(id), .. }
                if id == "0123456789abcdef"),
            "{err:?}"
        );
    }

    /// Review #5/#12: no, Esc and Ctrl-C at the question are one refusal, the typed decline;
    /// only yes agrees, and a prompt that could not run is its own error.
    #[test]
    fn no_esc_and_ctrl_c_at_the_question_are_one_decline() {
        use inquire::InquireError;
        let lost = lost_prod();
        for answer in [
            Ok(false),
            Err(InquireError::OperationCanceled),
            Err(InquireError::OperationInterrupted),
        ] {
            let err = prompt_answer(answer, &lost).unwrap_err();
            assert!(
                matches!(&err, CliError::NewAgeKeyDeclined { path, target }
                    if path == "/k/age.key" && target == "prod"),
                "{err:?}"
            );
        }
        prompt_answer(Ok(true), &lost).unwrap();
        let err = prompt_answer(Err(InquireError::NotTTY), &lost).unwrap_err();
        assert!(matches!(err, CliError::Other(_)), "{err:?}");
    }

    #[test]
    fn parse_token_duration_accepts_bounds_and_compound_units() {
        assert_eq!(parse_token_duration("10m").unwrap(), 600);
        assert_eq!(parse_token_duration("600s").unwrap(), 600);
        assert_eq!(parse_token_duration("2h").unwrap(), 7_200);
        assert_eq!(parse_token_duration("1h30m").unwrap(), 5_400);
        assert_eq!(parse_token_duration("24h").unwrap(), 86_400);
        assert_eq!(parse_token_duration("7d").unwrap(), 604_800);
        assert_eq!(parse_token_duration("30d").unwrap(), 2_592_000);
        assert!(parse_token_duration("").is_err());
        assert!(parse_token_duration("599s").is_err());
        assert!(parse_token_duration("5m").is_err());
        assert!(parse_token_duration("31d").is_err());
        assert!(parse_token_duration("2w").is_err());
        assert!(parse_token_duration("120").is_err());
        assert!(parse_token_duration("abc").is_err());
    }

    #[test]
    fn build_token_kubeconfig_strips_static_credentials_and_preserves_cluster() {
        let bootstrap = r#"
apiVersion: v1
kind: Config
clusters:
- name: default
  cluster:
    server: https://203.0.113.10:6443
    certificate-authority-data: Q0FEQVRB
contexts:
- name: prod
  context:
    cluster: default
    user: default-admin
current-context: prod
users:
- name: default-admin
  user:
    client-certificate-data: Q0VSVA==
    client-key-data: S0VZ
    password: secret
"#;
        let out = build_token_kubeconfig(bootstrap, "eyJhbGciOiJSUzI1NiJ9.test").unwrap();
        assert!(out.contains("server: https://203.0.113.10:6443"), "{out}");
        assert!(
            out.contains("certificate-authority-data: Q0FEQVRB"),
            "{out}"
        );
        assert!(out.contains("token: eyJhbGciOiJSUzI1NiJ9.test"), "{out}");
        assert!(out.contains("apprafter-admin"), "{out}");
        assert!(!out.contains("client-certificate-data"), "{out}");
        assert!(!out.contains("client-key-data"), "{out}");
        assert!(!out.contains("Q0VSVA=="), "{out}");
        assert!(!out.contains("S0VZ"), "{out}");
        assert!(!out.contains("password"), "{out}");
    }
}
