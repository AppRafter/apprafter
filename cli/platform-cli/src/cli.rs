// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! clap definitions for the `apprafter` CLI.

use clap::builder::BoolishValueParser;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "apprafter",
    // Fixed rather than taken from argv[0], which clap does by default with
    // the file name's extension included: on Windows every usage line and
    // "try --help" hint read `apprafter.exe` while the guides and the
    // generated reference say `apprafter` — which also runs there.
    bin_name = "apprafter",
    version,
    about = "AppRafter CLI: bootstrap and lifecycle of clusters.",
    long_about = None,
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Manage deployment targets — persistent named bundles of
    /// `(provider, region, credentials, defaults)`. One target is
    /// active at a time; operational commands (`apply`,
    /// `cluster-bootstrap`, …) act on it unless overridden.
    #[command(alias = "t")]
    Target {
        #[command(subcommand)]
        action: TargetCommand,
    },
    /// One-line summary of the operator's current shell context:
    /// identity + active target + provider-verified status + key
    /// config fields. Pings the provider API by default; pass
    /// `--no-ping` to skip the network round-trip.
    Whoami {
        /// Skip the Hetzner Cloud API ping that confirms the
        /// active target's token still authenticates. Also settable
        /// via `APPRAFTER_NO_PING`, which takes a boolish value:
        /// `1` `true` `yes` `y` `t` `on` skip the ping, `0` `false`
        /// `no` `n` `f` `off` keep it. Any other value, including
        /// the empty string, is an error rather than a no-op.
        #[arg(
            long = "no-ping",
            env = "APPRAFTER_NO_PING",
            default_value_t = false,
            value_parser = BoolishValueParser::new(),
        )]
        no_ping: bool,
    },
    /// Reserved for AppRafter Cloud (Managed) authentication. Not
    /// available yet — subcommands print a friendly redirect to
    /// `apprafter target add`. Hidden from `--help` until Managed
    /// lands so it doesn't crowd the new-user discovery surface.
    #[command(hide = true)]
    Auth {
        #[command(subcommand)]
        action: AuthCommand,
    },
    /// Self-diagnostic over the active target's config and credentials,
    /// its cluster (the cached kubeconfig, the Kubernetes API, the
    /// node's SSH port) and this computer (restic, kubectl, helm, git,
    /// ssh, cue, DNS). Prints PASS / WARN / FAIL per check, and `–` for
    /// a check it did not run; exits 1 if any FAIL fires so CI gates
    /// can wire `apprafter doctor` in directly.
    Doctor {
        /// Inspect a target other than the active one. Defaults
        /// to the active target.
        #[arg(long)]
        target: Option<String>,
        /// Skip two checks: the token's verification against the
        /// Hetzner Cloud API, and the node's SSH port (which asks that
        /// API for the node's address first). The Kubernetes API check
        /// still runs when a kubeconfig is cached, and connects to the
        /// cluster's API server; the DNS lookup runs too. Also settable
        /// via `APPRAFTER_NO_PING`, which takes a boolish value: `1`
        /// `true` `yes` `y` `t` `on` skip them, `0` `false` `no` `n` `f`
        /// `off` keep them. Any other value, including the empty
        /// string, is an error rather than a no-op.
        #[arg(
            long = "no-ping",
            env = "APPRAFTER_NO_PING",
            default_value_t = false,
            value_parser = BoolishValueParser::new(),
        )]
        no_ping: bool,
    },
    /// Lock this target store's secrets in an encrypted vault, or put them back in files. On a
    /// locked store, a command that needs a Hetzner token or a cached kubeconfig asks for the
    /// lock password in its terminal, and is refused where there is no terminal: an AI agent
    /// that runs `apprafter` as you cannot use them without you. Other target stores on this
    /// computer are not changed.
    Lock {
        #[command(subcommand)]
        action: LockCommand,
    },
    /// Open an unlock window in this terminal: for `--timeout` minutes, restarted by each
    /// command that uses it, commands started from this terminal use the target store's
    /// secrets without asking. Every process started from this terminal can use the window, an
    /// agent included; unlock in a terminal of its own, or end the window with
    /// `apprafter lock now`. Asks for the lock password or the recovery key even when a window is
    /// already open. (Not `apprafter backup unlock`, which clears stale backup-repository locks.)
    Unlock {
        /// Minutes the window stays open, restarted by each command that uses it. Defaults to
        /// the store's own setting: 5, or what `apprafter lock on --timeout` chose.
        #[arg(long, value_name = "MINUTES", value_parser = clap::value_parser!(u32).range(1..=1440))]
        timeout: Option<u32>,
    },
    /// Write provider, tier, region, and cluster name into target state (legacy; superseded by target add + apply).
    Init {
        /// Infrastructure provider identifier.
        #[arg(long)]
        provider: String,
        /// Deployment tier.
        #[arg(long)]
        tier: String,
        /// Provider-specific region.
        #[arg(long)]
        region: String,
    },
    // Caveat-first, for the same reason as the three commands below
    // the comment further down: the generated reference lifts the lead
    // sentence into the overview table and the page description, so a
    // caveat in sentence two is invisible exactly where a reader
    // decides whether the command does what they need.
    /// Preview infrastructure changes — NOT IMPLEMENTED, it prints
    /// `no changes` unconditionally and never contacts the provider.
    /// It resolves the active target (and fails when there is none),
    /// loads that target's state file, and stops there: nothing is
    /// compared against live infrastructure. The comparison lives in
    /// `apprafter apply`, which lists what exists in the provider
    /// account, creates or updates only what differs, and prints
    /// `apply complete: N action(s)` — 0 when nothing differed. To
    /// look without changing anything, use `apprafter target show`
    /// (the target's recorded settings), `apprafter platform status`
    /// (live platform components and versions) or
    /// `apprafter app status <name>` (one workload).
    Plan,
    /// Apply the desired state.
    Apply {
        /// Inspect a target other than the active one for the
        /// resolution chain (`--token` flag / `HCLOUD_TOKEN` env
        /// / target store). Useful when scripting against
        /// multiple targets without `apprafter target use`.
        #[arg(long)]
        target: Option<String>,
        /// Server type (SKU) to provision (e.g. `cx22`, `cx32`). Resolution:
        /// this flag > manifest `spec.nodes[0].type` > recorded state > target
        /// default > `APPRAFTER_SERVER_TYPE`. There is NO implicit default —
        /// if none is set, provisioning a new cluster fails with
        /// `apprafter::provider::server_type_not_selected` (pick one via the
        /// `target add` picker or `apprafter target machine`).
        #[arg(long = "server-type")]
        server_type: Option<String>,
    },
    // The caveat sits in the FIRST sentence of each of these three,
    // not below it: the generated reference uses the lead sentence as
    // the overview-table summary and the page description, so a
    // caveat in sentence two is invisible exactly where a reader
    // decides whether the command does what they need.
    /// Is anything wrong with this cluster? Rolls up the active target,
    /// the platform's version and any unhealthy condition, the
    /// applications reporting problems, the applications held at an
    /// image digest, and the MigrationPlans awaiting approval. Every
    /// cluster-side section degrades to a labelled line rather than
    /// failing, so it still answers when the cluster does not. For one
    /// workload use `apprafter app status <name>`; for the platform's
    /// full detail — history, component versions — `apprafter platform
    /// status`.
    Status,
    /// Obtain an OIDC-backed kubeconfig — NOT IMPLEMENTED, it prints
    /// what it would do and writes nothing. The device flow is not
    /// wired up in this release; to get a working kubeconfig today run
    /// `apprafter kubeconfig`, which fetches the cluster's admin
    /// credentials into the age-encrypted local cache.
    Login,
    /// Upgrade the cluster from one tier to the next — NOT
    /// IMPLEMENTED, it validates `--to` and prints the move it would
    /// make. No infrastructure and no platform config change; the tier
    /// is chosen at `apprafter init` time until this lands.
    #[command(name = "upgrade-tier")]
    UpgradeTier {
        /// Target tier (solo/team/prod/regulated).
        #[arg(long = "to")]
        to: String,
    },
    /// Destroy every `apprafter=true`-labelled resource in the provider
    /// project the token belongs to — servers, floating IPs, firewalls,
    /// networks and SSH keys.
    ///
    /// NOT scoped to one cluster. The label is the only filter; no
    /// cluster name is consulted. If a second AppRafter cluster lives in
    /// the same project, this deletes that one too. `--target` selects
    /// the state file and the token, never what gets deleted — and
    /// `HCLOUD_TOKEN` outranks the stored token, so the environment
    /// decides which project is swept.
    ///
    /// To remove one machine while another stays, put them in separate
    /// provider projects (each target with its own token), or delete the
    /// server by ID in the provider console.
    Destroy {
        /// Confirm without prompting. Read the command description
        /// first: the sweep covers the whole project, not one cluster.
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Override the active target for the credential
        /// resolution chain (see `apprafter apply --target`).
        /// Selects the state file and the token only — it does NOT
        /// narrow what is deleted.
        #[arg(long)]
        target: Option<String>,
    },
    /// Rebuild local state from live Hetzner Cloud resources tagged
    /// with `apprafter=true`. Read-only — never deletes or creates.
    Import {
        /// Overwrite an already-populated `state.hetzner_cloud`.
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Print what would be imported without writing state.
        #[arg(long = "dry-run", default_value_t = false)]
        dry_run: bool,
        /// Override the active target for the credential
        /// resolution chain (see `apprafter apply --target`).
        #[arg(long)]
        target: Option<String>,
    },
    /// Mint a short-lived TokenRequest kubeconfig for `apprafter-admin`
    /// using the cached bootstrap kubeconfig (fetching it over SSH on
    /// first use). Pass `--static` for break-glass access to the cached
    /// static bootstrap kubeconfig. Intended pipe target:
    /// `KUBECONFIG=/dev/stdin kubectl ...`.
    #[command(alias = "kc")]
    Kubeconfig {
        /// Force a re-fetch of the bootstrap kubeconfig over SSH even if
        /// one is already cached in state. With the age key lost, it
        /// caches the fresh copy under a new key, after listing what the
        /// new key cannot read and asking.
        #[arg(long, default_value_t = false)]
        refresh: bool,
        /// Agree to a new age key without asking, when the one the
        /// cache was encrypted under is lost.
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Lifetime for the ephemeral `apprafter-admin` token (e.g. `30m`,
        /// `2h`, `24h`, `7d`, `1h30m`). Defaults to `2h`; valid range is
        /// `10m` to `30d`.
        #[arg(long, conflicts_with = "static_bootstrap")]
        duration: Option<String>,
        /// Break-glass: print the cached static bootstrap kubeconfig
        /// instead of minting an ephemeral token.
        #[arg(long = "static", default_value_t = false)]
        static_bootstrap: bool,
        /// Override the active target for the credential
        /// resolution chain (see `apprafter apply --target`).
        #[arg(long)]
        target: Option<String>,
    },
    /// GitOps loader for the cluster pointed to by the cached
    /// kubeconfig: install Cilium (CNI + kube-proxy replacement),
    /// then Argo CD, then apply the single root `platform`
    /// Application pointing at the platform-stack chart and wait
    /// for it to report Healthy. Everything else — Gateway API
    /// CRDs, cert-manager, the operator + admission webhook,
    /// network policies — is reconciled from that chart by Argo
    /// CD, not installed here. Idempotent; re-running is a no-op.
    #[command(name = "cluster-bootstrap", alias = "cb")]
    ClusterBootstrap,
    /// Print the Argo CD admin password (decrypted), fetching it
    /// from the cluster on first use. The plaintext is cached
    /// age-encrypted in state for subsequent O(1) reads.
    #[command(name = "argocd-password")]
    ArgocdPassword {
        /// Force a re-fetch of the secret even if a cached
        /// password is already in state.
        #[arg(long, default_value_t = false)]
        refresh: bool,
        /// Work on this target instead of the active one: its
        /// cached password, or its cluster through its cached
        /// kubeconfig.
        #[arg(long)]
        target: Option<String>,
    },
    /// Stand a cluster up in one command: runs `apply` → polls for the
    /// k3s kubeconfig to become SSH-reachable → runs
    /// `cluster-bootstrap`. This is the path for a fresh cluster; each
    /// phase keeps its own subcommand, which is what a re-run reaches
    /// for.
    // `up` is the canonical name as of 2.23a; `bootstrap-all` is kept
    // as an alias, not deprecated — it is what every script and guide
    // written before the rename types, and a wrapper this central has
    // no business breaking them.
    #[command(name = "up", alias = "bootstrap-all")]
    BootstrapAll {
        /// Override the active target for the credential resolution
        /// chain (see `apprafter apply --target`).
        #[arg(long)]
        target: Option<String>,
        /// Print the phase plan without touching the provider or
        /// cluster. Useful for previewing what the wrapper would
        /// invoke and which target it resolves against.
        #[arg(long = "dry-run", default_value_t = false)]
        dry_run: bool,
        /// Server type (SKU) to provision (e.g. `cx22`, `cx32`). Forwarded
        /// to the `apply` phase of `up`. Resolution: this flag >
        /// manifest `spec.nodes[0].type` > recorded state > target default >
        /// `APPRAFTER_SERVER_TYPE`. There is NO implicit default — if none is
        /// set, provisioning fails with
        /// `apprafter::provider::server_type_not_selected`.
        #[arg(long = "server-type")]
        server_type: Option<String>,
    },
    /// Inspect and control the cluster's PlatformStack — the
    /// declarative platform-version resource managed by
    /// PlatformController.
    Platform {
        #[command(subcommand)]
        action: PlatformCommand,
    },
    /// Inspect and approve / reject MigrationPlans. Application-scope
    /// rejects denied by the admission webhook — the CLI surfaces
    /// the denial message verbatim.
    Migration {
        #[command(subcommand)]
        action: MigrationCommand,
    },
    /// Open a platform UI (Argo CD today; Backstage, Grafana and
    /// Hubble are not wired up yet). Spawns a local port-forward,
    /// prints credentials, opens the default browser, blocks
    /// until Ctrl+C.
    Open {
        #[command(subcommand)]
        ui: OpenUi,
    },
    /// Manage user Applications — Argo CD Applications scoped to
    /// the `apps` AppProject, labeled `apprafter.io/managed-by:
    /// apprafter`.
    #[command(alias = "a")]
    App {
        #[command(subcommand)]
        action: AppCommand,
    },
    /// Manage the credentials Argo CD uses to clone private user
    /// repos (and the workload pull-secrets for the matching
    /// registry). Writes a sealed `SourceCredential` in
    /// `apprafter-system`; the operator derives the Argo CD
    /// `repo-creds` Secret and the pull-secret from it.
    Repo {
        #[command(subcommand)]
        action: RepoCommand,
    },
    /// Seal secret material with the in-cluster sealed-secrets
    /// controller's public cert. The CLI cannot decrypt what it
    /// seals (no cluster private key), so the output is safe to
    /// print, commit to Git, or apply. Backs the private-repo
    /// credential flow.
    Secret {
        #[command(subcommand)]
        action: SecretCommand,
    },
    /// Manage SharedVolume CRs — persistent volumes shared across
    /// multiple Applications. Volumes are namespaced;
    /// `rm` is refused while any Application references the volume.
    Volume {
        #[command(subcommand)]
        action: VolumeCommand,
    },
    /// Manage SharedDatabase CRs — a PostgreSQL database or a Redis
    /// keyspace several Applications bind, each with its own
    /// credential and its own access level. Databases are namespaced
    /// and outlive every application bound to them; `rm` is refused
    /// while any application is still bound.
    Db {
        #[command(subcommand)]
        action: DbCommand,
    },
    /// Node-level operations on the active target's cluster node.
    /// `prep` retrofits the kubelet node reservations + k3s
    /// OOM-protection AND provisions host swap (NoSwap for pods) over
    /// one k3s restart; `status` reports the node's swap posture.
    Node {
        #[command(subcommand)]
        action: NodeAction,
    },
    /// Where the cluster's CPU, memory and disk have gone.
    ///
    /// Per node: capacity, allocatable, requested, schedulable
    /// (allocatable minus requested), in-use and free (allocatable
    /// minus in-use). Then the same cluster-wide, split into the
    /// platform, the integrated data services (`needs.pg`,
    /// `needs.redis`, `needs.jetstream`) and your applications.
    ///
    /// Requested and in-use answer different questions: a node can be
    /// fully requested and barely used, or barely requested and full.
    /// In-use is measured — from `metrics.k8s.io` for CPU and memory
    /// and from the kubelet for disk — so where a cluster serves
    /// neither, those columns read `—` with the reason printed
    /// underneath rather than a zero.
    ///
    /// Read-only.
    Top,
    /// Native data export (Kind 1) — pull pg dumps, volume tars,
    /// persistent-redis snapshots and JetStream stream snapshots to a
    /// plain local folder + `manifest.json`. An ephemeral
    /// (`persistent: false`) redis claim is a cache by declaration and
    /// is skipped; so is a jetstream stream the claim does not own. No
    /// CRs, no secrets, no encryption. A debugging / one-off-recovery
    /// convenience.
    Export {
        /// Narrow scope to these namespaces (repeatable). Ignored unless
        /// `--select` is also passed.
        #[arg(long)]
        namespace: Vec<String>,
        /// When set, only the namespaces given via `--namespace` are
        /// exported. Without `--select` the scope is the whole cluster.
        #[arg(long, default_value_t = false)]
        select: bool,
        /// Output directory. Defaults to `./apprafter-export`.
        #[arg(long)]
        out: Option<String>,
    },
    /// Encrypted backup (Kind 2, restic local-pull): native extraction +
    /// serialized config/app CRs + decrypted user secrets, all wrapped
    /// into a restic repository. Use `apprafter restore` to replay.
    Backup {
        #[command(subcommand)]
        action: BackupAction,
    },
    /// Restore a backup into a target cluster: replays the CRs, secrets and
    /// native data (pg, volumes, persistent-redis snapshots and JetStream
    /// streams) captured by `apprafter backup`. A persistent redis claim is
    /// reloaded into the running instance with `DFLY LOAD`; an ephemeral one
    /// comes back empty because it holds no durable data. A JetStream stream
    /// is replaced by its snapshot — messages and consumers together — which
    /// DISCARDS whatever the target's stream of that name holds. Modes:
    /// restore-into-running (default; the target must already be bootstrapped),
    /// `--data-only` (reload native data only, no CR/secret replay), and
    /// `--reprovision` (provision a fresh cluster first, then replay). Secrets
    /// are re-sealed against the target cluster's sealed-secrets key.
    Restore {
        /// Path to the restic repository created by `apprafter backup`.
        repo: String,
        /// Target name to restore into (defaults to the active target).
        #[arg(long)]
        target: Option<String>,
        /// Re-provision the target cluster before replaying data.
        #[arg(long, default_value_t = false)]
        reprovision: bool,
        /// Snapshot id to restore (defaults to the latest).
        #[arg(long)]
        snapshot: Option<String>,
        /// Replay only native data (pg + volumes); skip CR + secret
        /// replay. Useful when the cluster is already configured.
        #[arg(long, default_value_t = false)]
        data_only: bool,
        /// Passphrase for the restic repo. Falls back to
        /// `RESTIC_PASSWORD`; prompts interactively on a TTY.
        #[arg(long)]
        passphrase: Option<String>,
        /// Path to a dotenv credential file containing the operator's
        /// S3 credentials (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`,
        /// `RESTIC_PASSWORD`, optional `AWS_DEFAULT_REGION`). REQUIRED
        /// to restore from a remote `s3:`/`b2:`/`gs:`/`azure:` repo
        /// (falls back to the matching env vars); the operator's full
        /// creds are read locally, NEVER from the cluster.
        #[arg(long)]
        credential_file: Option<std::path::PathBuf>,
        /// Server type (SKU) to use when `--reprovision` is set (e.g. `cx22`,
        /// `cx32`). Forwarded to the `apply` phase. Resolution: this flag >
        /// manifest `spec.nodes[0].type` > recorded state > target default >
        /// `APPRAFTER_SERVER_TYPE`. There is NO implicit default — if none is
        /// set, provisioning fails with
        /// `apprafter::provider::server_type_not_selected`.
        #[arg(long = "server-type")]
        server_type: Option<String>,
        /// Restore the source's backup schedule already ENABLED.
        ///
        /// A restore replays the whole `spec.backup` block — bucket,
        /// credential, schedule, timezone, retention — so the restored
        /// cluster can begin backing up to the SOURCE's repository. When
        /// the replayed block is enabled and neither this flag nor
        /// `--discard-backup-schedule` is given, `restore` ASKS on a
        /// terminal and refuses to guess without one.
        ///
        /// Pass this when the restored cluster should be the repository's
        /// writer: disaster recovery, where the source is gone, or a move
        /// to a bigger machine whose old cluster you are about to retire.
        /// While the source is still running and still backing up, this
        /// puts two live clusters on one repository.
        ///
        /// Has no effect with `--data-only`, which replays no CRs.
        #[arg(long, default_value_t = false)]
        keep_backup_schedule: bool,
        /// Restore the source's backup schedule switched OFF.
        ///
        /// The counterpart of `--keep-backup-schedule`, and the answer
        /// for a scripted restore that must not touch the source's
        /// repository. The block is replayed exactly as captured —
        /// bucket, credential, schedule, timezone, retention — with
        /// `enabled` forced to false, so `apprafter backup set enabled
        /// true` turns it on later without re-entering any of it.
        ///
        /// Has no effect with `--data-only`, which replays no CRs.
        #[arg(long, default_value_t = false, conflicts_with = "keep_backup_schedule")]
        discard_backup_schedule: bool,
    },
    /// Print a shell completion script on stdout.
    ///
    /// The script is built from this binary's own command tree, so it
    /// completes the subcommands, flags and fixed-value choices of the
    /// version you are running rather than a newer or older one — and
    /// it goes stale when you upgrade, so re-run this then.
    ///
    /// By default nothing is installed: the script goes to stdout and
    /// where it has to land differs per shell. `--install` writes it
    /// there for `bash`, `zsh` and `fish` — creating the directory —
    /// and reports what a new shell still needs.
    ///
    /// Neither form can add a completion to the shell you are typing
    /// in; only that shell can. Sourcing this command's output is what
    /// does it, and it combines with the flag:
    /// `source <(apprafter completion bash --install)` installs for
    /// later shells and applies to this one.
    Completion {
        /// Shell to emit the script for. Every value listed produces a
        /// working script; `--install` knows a destination for `bash`,
        /// `zsh` and `fish`.
        #[arg(value_enum)]
        shell: clap_complete::Shell,
        /// Also write the script where this shell reads completions
        /// from, creating the directory if it is missing.
        ///
        /// `bash` →
        /// `$XDG_DATA_HOME/bash-completion/completions/apprafter`,
        /// `zsh` → `~/.zfunc/_apprafter` — which a new shell reads
        /// only once that directory is on `fpath`, so the command
        /// prints the two `~/.zshrc` lines — and `fish` →
        /// `$XDG_CONFIG_HOME/fish/completions/apprafter.fish`. Those
        /// three only: `elvish` and `powershell` are refused rather
        /// than written to a guessed path, and still print a script
        /// you can redirect yourself. On Windows, which has no XDG
        /// directories, `--install` is refused for every shell.
        ///
        /// Re-run after upgrading. The script describes the binary
        /// that produced it, and an installed one goes stale silently.
        ///
        /// stdout keeps the script, so `source <(…)` applies it to
        /// the current shell in the same command; on a terminal,
        /// where nothing is reading it, only the report is printed.
        #[arg(long, short = 'i', default_value_t = false)]
        install: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum SecretCommand {
    /// Seal one or more `--from-literal KEY=VALUE` pairs into a
    /// bitnami `SealedSecret`. Fetches the controller's public
    /// cert over the TLS-authenticated kube API (strict scope:
    /// the sealed blob only unseals as `<namespace>/<name>`).
    ///
    /// OPERATOR TOOL, TIER 1 ONLY. SealedSecrets stands in for
    /// OpenBao on a single node that has no KMS to auto-unseal
    /// one (ADR 0007). It carries no fine-grained access control
    /// and no audit trail: anyone able to seal here already holds
    /// every credential in the cluster. Tier 2+ replaces it. Tier
    /// upgrades are not implemented in this release, so nothing
    /// migrates what is sealed yet.
    ///
    /// Re-sealing an existing name REPLACES its keys — it does not
    /// merge; pass all keys in one command. Use `--yes` to skip the
    /// overwrite prompt.
    Seal {
        /// SealedSecret `metadata.name` (and the resulting
        /// Secret's name). DNS-1123.
        name: String,
        /// Repeatable `KEY=VALUE`. The value may be empty or
        /// contain `=` (only the first `=` splits the pair).
        #[arg(long = "from-literal", required = true)]
        from_literal: Vec<String>,
        /// Target namespace. Defaults to `apprafter-system`,
        /// where platform credential material lives.
        #[arg(long, short = 'n', default_value = "apprafter-system")]
        namespace: String,
        /// Resulting Secret `type` (e.g. `Opaque`,
        /// `kubernetes.io/dockerconfigjson`).
        #[arg(long = "type", default_value = "Opaque")]
        secret_type: String,
        /// Print the SealedSecret YAML to stdout instead of
        /// applying it (for `kubectl apply -f -` or committing
        /// to a config repo).
        #[arg(long, default_value_t = false)]
        stdout: bool,
        /// Skip the overwrite confirmation prompt when a secret
        /// of the same name already exists. In non-interactive
        /// shells this flag is required to replace an existing
        /// secret (without it the command errors instead of
        /// silently overwriting).
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
    /// List sealed secrets: where each one lives and which keys it
    /// carries. Never prints a value — the key NAMES come from the
    /// `SealedSecret`'s own `encryptedData` map, so nothing decrypts
    /// and no `Secret` is read for its contents.
    ///
    /// Defaults to EVERY namespace, unlike `seal`: you reach for a
    /// listing precisely when you do not know where something was
    /// sealed. Narrow it with `--namespace`.
    List {
        /// Restrict to one namespace. Omit to search them all.
        #[arg(long, short = 'n')]
        namespace: Option<String>,
    },

    /// Delete a `SealedSecret` and the `Secret` the controller
    /// unsealed from it, by name — so you don't `kubectl delete
    /// sealedsecret,secret` by hand. Idempotent (absent objects
    /// are fine). Prompts unless `--yes`.
    Remove {
        /// SealedSecret / Secret `metadata.name`. DNS-1123.
        name: String,
        /// Target namespace. Defaults to `apprafter-system` (matches
        /// `secret seal`); pass the app's namespace for app secrets.
        #[arg(long, short = 'n', default_value = "apprafter-system")]
        namespace: String,
        /// Skip the confirmation prompt.
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum RepoCommand {
    /// Repository credentials subcommands.
    Creds {
        #[command(subcommand)]
        action: RepoCredsCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum RepoCredsCommand {
    /// Register a git-repo credential. Seals the material and
    /// creates a `SourceCredential` in `apprafter-system`; the
    /// operator derives the Argo CD `repo-creds` Secret and the
    /// workload pull-secret from it. All Applications with a
    /// `repoURL` starting with the registered `--url-prefix`
    /// inherit these creds.
    Add {
        /// Friendly name. Used as the `SourceCredential`'s
        /// `metadata.name` (DNS-1123) and surfaces in
        /// `apprafter repo creds list`.
        name: String,
        /// URL prefix for which these creds apply (e.g.
        /// `https://github.com/myorg`). Required.
        #[arg(long = "url-prefix")]
        url_prefix: String,
        /// Auth type. Default `pat` — a personal access
        /// token (GitHub `github_pat_*` / `ghp_*`, GitLab
        /// `glpat-*`, etc). `basic` — username + password
        /// pair. SSH-key auth is not supported yet.
        #[arg(long = "type", default_value = "pat")]
        auth_type: String,
        /// Username. When `--type pat` — usually the token
        /// holder's git username (GitHub: any non-empty
        /// string works; GitLab requires the username).
        /// Defaults to `git` for PAT auth which works
        /// across most providers.
        #[arg(long, default_value = "git")]
        username: String,
        /// Token / password. Required. Reads from stdin via
        /// `inquire::Password` (masked entry) when
        /// omitted and stdin is a TTY; required as flag in
        /// non-interactive shells.
        #[arg(long, env = "APPRAFTER_REPO_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Skip provider-specific token format regex check
        /// (GitHub: `github_pat_*` / `ghp_*`; GitLab:
        /// `glpat-*`). Useful for self-hosted Gitea / Forgejo
        /// where token formats are arbitrary.
        #[arg(long = "no-validate", default_value_t = false)]
        no_validate: bool,
        /// Skip the interactive wizard even when stdin + stdout
        /// are TTYs. Wizard fires by default and walks through
        /// name / URL prefix / type / username / token (token
        /// prompt is masked).
        #[arg(long = "no-interactive", default_value_t = false)]
        no_interactive: bool,
    },
    /// List registered creds.
    #[command(alias = "ls")]
    List,
    /// Show a creds entry; token is masked.
    Show {
        /// Creds name (as listed via `repo creds list`).
        name: String,
    },
    /// Rotate a creds entry's token in-place. Re-seals the
    /// material under the same name, leaving the
    /// `SourceCredential`'s spec (and therefore its coverage)
    /// untouched, so the change is not a gated one; the operator
    /// re-derives the Argo CD repo-cred and the pull-secret on its
    /// next reconcile.
    Rotate {
        /// Creds name.
        name: String,
        /// New token. Reads from stdin (masked) when
        /// omitted and stdin is a TTY.
        #[arg(long, env = "APPRAFTER_REPO_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Skip token format validation. See `repo creds add
        /// --no-validate`.
        #[arg(long = "no-validate", default_value_t = false)]
        no_validate: bool,
    },
    /// Delete a creds entry. Refuses by default when
    /// Applications depending on the `urlPrefix` are
    /// registered; `--force` overrides.
    #[command(alias = "rm")]
    Remove {
        /// Creds name.
        name: String,
        /// Skip confirmation + the dependency check.
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Skip confirmation prompt only (still runs
        /// dependency check).
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PlatformCommand {
    /// Print PlatformStack/default summary — versions,
    /// conditions, recent history. By default first asks the
    /// operator for an immediate upstream re-check (stamps
    /// `apprafter.io/recheck-requested` and waits up to 30s for
    /// `status.lastUpstreamCheck` to advance) so the reported
    /// `available` version is fresh rather than up to 6h stale.
    Status {
        /// Skip the upstream re-check and render the last-known
        /// status immediately (no wait). For scripting / when the
        /// 6h-cadence snapshot is good enough.
        #[arg(long, default_value_t = false)]
        cached: bool,
    },
    /// Patch PlatformStack.spec.pin. With `--to <version>` —
    /// pin to that version. Without `--to` — clear pin and enable
    /// autoUpgrade (channel-following mode). By default forces a
    /// fresh upstream re-check first (see `platform status`) so the
    /// upgrade decision acts on the latest availableVersion.
    Upgrade {
        /// Platform-stack version to pin, e.g. `0.2.33` — written to
        /// `PlatformStack.spec.pin`, which the operator then holds the
        /// cluster at. Omit to clear the pin and follow the channel
        /// (autoUpgrade).
        #[arg(long = "to", value_name = "version")]
        to: Option<String>,
        /// Skip the upstream re-check and act on the last-known
        /// status immediately (no wait).
        #[arg(long, default_value_t = false)]
        cached: bool,
    },
    /// Freeze a specific component's version through
    /// `PlatformStack.spec.overrides.<component>.pin`. Useful
    /// for out-of-band security backports or when the curated
    /// bundle's pinned version regresses a workload-specific
    /// shape. Without `--version` — uses the component's
    /// current effective version (read from status), reading the
    /// chart's own pin and locking that in.
    Freeze {
        /// Component name (must match a key in the umbrella
        /// chart's `values.components` map; e.g. `cilium`,
        /// `argocd`, `cert-manager`, `apprafter-operator`).
        component: String,
        /// Pin version. Omit to lock the current effective
        /// version (read from PlatformStack status or Argo CD).
        #[arg(long = "version")]
        version: Option<String>,
    },
    /// Clear a component version pin
    /// (`PlatformStack.spec.overrides.<component>.pin`) while preserving
    /// any sibling overrides (`enabled`, `values`) — component falls
    /// back to the umbrella chart's curated pin.
    Unfreeze {
        /// Component name.
        component: String,
    },
    /// Emergency recovery: re-run the loader's cluster-bootstrap
    /// path (Cilium → Argo CD → CRDs → operator) against the
    /// active target. Useful when Argo CD itself is unable to
    /// self-adopt — a stale chart, a corrupted ConfigMap, or
    /// a pod-eviction loop that no `apprafter platform upgrade`
    /// can resolve. Thin wrapper around
    /// `apprafter cluster-bootstrap` with the recovery banner.
    Rescue {
        /// Skip confirmation prompt. Required in non-interactive
        /// shells.
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
    /// Inspect / set the cluster-wide egress posture
    /// (`PlatformStack.spec.network.egress.profile`). Gates which
    /// baseline egress allows the operator derives per Application
    /// (DNS / same-namespace / world / declared needs).
    Egress {
        #[command(subcommand)]
        action: EgressCommand,
    },
    /// Show or set the cluster's soft default environment.
    Env {
        #[command(subcommand)]
        action: EnvCommand,
    },
    /// Inspect or set the cluster-wide VPA autoscale mode
    /// (`PlatformStack.spec.resources.autoscale.mode`). Controls
    /// whether the Vertical Pod Autoscaler applies recommendations to
    /// Application pods automatically.
    Autoscale {
        #[command(subcommand)]
        action: AutoscaleCommand,
    },
}

/// `apprafter platform env …` subcommands.
#[derive(Debug, Subcommand)]
pub enum EnvCommand {
    /// Show the cluster's default environment.
    Show,
    /// Set the cluster's default environment (a soft `app add` preselect).
    Set {
        /// Environment name (e.g. prod, staging).
        env: String,
    },
}

/// `apprafter platform autoscale …` subcommands.
#[derive(Debug, Subcommand)]
pub enum AutoscaleCommand {
    /// Show the cluster's current VPA autoscale mode and available presets.
    Show,
    /// Set the cluster-wide VPA autoscale mode.
    Set {
        /// One of `full` (apply up and down), `up-only` (scale up only),
        /// or `off` (record recommendations but do not apply them).
        mode: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum EgressCommand {
    /// Print the current egress profile and what each profile
    /// allows. Reads the singleton PlatformStack; an absent field
    /// reports the documented default (`internet`).
    Show,
    /// Set the cluster-wide egress profile via server-side apply
    /// (field manager `apprafter-cli`), so the value survives Argo
    /// CD self-heal on a Tier-1 no-infra-repo cluster.
    Set {
        /// One of `internet` (DNS + same-ns + world + needs),
        /// `internal` (DNS + same-ns + needs), or `strict`
        /// (DNS + needs; same-namespace also denied).
        profile: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum MigrationCommand {
    /// List MigrationPlans across all namespaces — namespace,
    /// name, scope, classification, phase, changes. Platform-scope
    /// plans live in `apprafter-system`; app-scope plans live in
    /// the Application's own namespace.
    #[command(alias = "ls")]
    List,
    /// Inspect full details of one MigrationPlan — scope, trigger,
    /// risk flags, every change row, execution steps, and status.
    Show {
        /// MigrationPlan name (as listed via `apprafter
        /// migration list`).
        name: String,
        /// Namespace of the MigrationPlan. Omit to auto-resolve
        /// from `apprafter migration list`; required only when
        /// the same name exists in more than one namespace.
        #[arg(long, short = 'n')]
        namespace: Option<String>,
        /// Emit the raw MigrationPlan JSON instead of a
        /// human-readable summary.
        #[arg(long)]
        json: bool,
    },
    /// Patch status.phase=approved on a MigrationPlan.
    /// MigrationController transitions through executing →
    /// completed. The plan's namespace is resolved automatically
    /// (app-scope plans live in the app's namespace); pass `-n`
    /// only to disambiguate a name that exists in multiple
    /// namespaces.
    Approve {
        /// MigrationPlan name (as listed via `apprafter
        /// migration list`).
        name: String,
        /// Namespace of the MigrationPlan. Omit to auto-resolve
        /// from `apprafter migration list`; required only when
        /// the same name exists in more than one namespace.
        #[arg(long, short = 'n')]
        namespace: Option<String>,
    },
    /// Patch status.phase=rejected. The admission webhook
    /// denies application-scope rejects — the CLI surfaces the
    /// denial message verbatim. Platform-scope rejects succeed
    /// and PlatformMigrationStrategy.reject reverts `spec.pin`.
    Reject {
        /// MigrationPlan name.
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum AppCommand {
    /// Register a user Application. Without `<git-url>`, detects
    /// the git origin remote of the current working directory.
    /// Writes an Argo CD Application CR in namespace `argocd`
    /// joined to AppProject `apps` (or `--project`), labeled
    /// `apprafter.io/managed-by: apprafter` so `app list` can
    /// surface only apprafter-managed Applications.
    Add {
        /// Explicit git URL. Required when cwd is not a git
        /// repo. Accepted forms: `https://…`, `git@host:org/repo.git`
        /// (SSH normalised to HTTPS), `ssh://git@host/repo`. Any
        /// trailing `.git` stripped when normalising.
        git_url: Option<String>,
        /// Application name. Defaults to the repo's basename
        /// (last path segment after stripping `.git`).
        #[arg(long)]
        name: Option<String>,
        /// Git branch / tag / commit SHA passed verbatim to
        /// `spec.source.targetRevision`. Defaults to the cwd's
        /// current branch when detected; `main` for explicit
        /// `<git-url>` without cwd context.
        #[arg(long)]
        branch: Option<String>,
        /// Directory under the repo to render — never a file, which
        /// is refused (Argo CD rejects a `spec.source.path` naming
        /// one, and only after the registration exists). Under it
        /// the cue-cmp plugin claims a `.cue` file whose path has an
        /// `apprafter/` component or whose name starts with
        /// `apprafter`, AND which carries an
        /// `apprafter.io/…v1alpha1` marker; the scaffolded
        /// `apprafter/Application.cue` satisfies both. One
        /// registration is one manifest package: if the path holds
        /// two sibling package directories the render refuses and
        /// names them, so the `/` default fits a repository with a
        /// single package — in a monorepo pass the package's parent
        /// (`--path services/api`).
        #[arg(long, default_value = "/")]
        path: String,
        /// AppProject the Application joins. Default `apps`
        /// matches the AppProject for user apps. Pass
        /// `--project platform` for platform-internal apps,
        /// `platform-providers` for ServiceProvider operators.
        #[arg(long, default_value = "apps")]
        project: String,
        /// Destination namespace — Argo CD's
        /// `spec.destination.namespace`. With
        /// `CreateNamespace=true` in syncOptions, Argo CD creates this namespace
        /// on first sync if it doesn't exist. The AppRafter operator reconciles
        /// `Application` CRs in ANY namespace; `apprafter` is only the flag
        /// default — prefer one dedicated namespace per product, repository, or
        /// manifest bundle.
        #[arg(long = "namespace", default_value = "apprafter")]
        namespace: String,
        /// Git remote name when detecting origin from cwd.
        /// Defaults to `origin`.
        #[arg(long, default_value = "origin")]
        remote: String,
        /// Skip the `git ls-remote` reachability check. Useful
        /// for CI where network isolation blocks external git
        /// hosts, or when the repo is freshly created and does
        /// not yet have an `HEAD` ref.
        #[arg(long = "no-ping", default_value_t = false)]
        no_ping: bool,
        /// Credential coverage gate. `present` (default) only warns,
        /// post-registration, when no `SourceCredential` declares a
        /// covering prefix. `confirmed` pre-flight-blocks a private
        /// (`https`) repo unless a `SourceCredential` whose status
        /// reports `GitValid=True` covers it — fail-fast for clusters
        /// whose operator has egress to validate. Restricted-egress
        /// clusters keep `present` (validity stays `Unverified`).
        #[arg(long = "coverage-gate", value_enum, default_value_t = crate::commands::app::CoverageGate::Present)]
        coverage_gate: crate::commands::app::CoverageGate,
        /// Skip the interactive wizard even when stdin + stdout
        /// are TTYs. The wizard fires by default on TTY shells
        /// and asks for any field not supplied via flag,
        /// pre-filling defaults from the cwd's git remote + the
        /// current branch where available.
        #[arg(long = "no-interactive", default_value_t = false)]
        no_interactive: bool,
        /// Auto-scaffold `<cwd>/apprafter/Application.cue` when
        /// missing, before registering. In a TTY the step-0
        /// wizard fires regardless of this flag; the flag only
        /// matters in `--no-interactive` mode where it gates
        /// silent scaffold (without the flag, the command
        /// refuses with a pointer to `apprafter app scaffold`).
        /// Non-interactive convenience for CI scripts that want
        /// one-shot scaffold + register.
        #[arg(long, default_value_t = false)]
        scaffold: bool,
        /// Environment to deploy. Selects which
        /// `spec.environments.<env>` override unifies onto base for THIS
        /// deployment; the Argo Application is named `<name>-<env>`. Must be
        /// one of the manifest's declared environments. Omit for a base-only
        /// deployment.
        #[arg(long)]
        env: Option<String>,
    },
    /// List Applications scoped to the `apps` AppProject (or
    /// `--project <name>`). Filters to Applications labeled
    /// `apprafter.io/managed-by: apprafter` by default;
    /// `--all-managed` drops that filter (shows ALL Applications
    /// in the project regardless of management label — useful
    /// for debugging stray applications that bypassed `app add`).
    #[command(alias = "ls")]
    List {
        /// AppProject filter. Defaults to `apps`. Use
        /// `--all-projects` to drop the filter.
        #[arg(long, default_value = "apps")]
        project: String,
        /// Drop the `--project` filter; list Applications in
        /// EVERY AppProject (subject to the managed-by label
        /// filter unless `--all-managed` is also set).
        #[arg(
            long = "all-projects",
            default_value_t = false,
            conflicts_with = "project"
        )]
        all_projects: bool,
        /// Drop the `apprafter.io/managed-by: apprafter` label
        /// filter — list every Application in the resolved
        /// project scope, not just apprafter-managed ones.
        #[arg(long = "all-managed", default_value_t = false)]
        all_managed: bool,
    },
    /// Show detail view for one Application: sync state, health,
    /// source repo + revision, destinations, recent sync history
    /// (last 3 revisions). With `--resources`: additionally lists
    /// Argo CD's tracked resources + workload pod states (READY,
    /// STATUS, RESTARTS, AGE) — surfaces image-pull / crash-loop
    /// issues that Argo CD's app-level Healthy aggregation hides
    /// when the operator marks the CR `phase=Ready` before pods
    /// reach Running.
    Status {
        /// LOGICAL application name (as passed to `apprafter app add`,
        /// listed via `apprafter app list`). NEVER a workload name: a
        /// manifest package is a bundle that may hold several
        /// workloads, and this argument always names the application
        /// that deploys them — use `--workload` to address one inside
        /// it (ADR 0062). When an app is deployed to multiple
        /// environments, `status` aggregates all of them grouped by the
        /// `apprafter.io/application=<name>` label and renders a
        /// per-environment section for each. A base-only app (one
        /// Application named exactly `<name>`) still resolves via the
        /// no-label fallback.
        name: String,
        /// Show child workload state — Argo CD's
        /// `status.resources[]` plus pods in the destination
        /// namespace matching
        /// `app.kubernetes.io/name=<inner-app-name>` (the AppRafter
        /// operator's label).
        #[arg(long, short = 'r', default_value_t = false)]
        resources: bool,
        /// Show one workload of this application instead of the summary.
        /// A manifest package may hold several; the positional argument is
        /// always the application (the registration), never a workload —
        /// this is how you address one inside it. ADR 0062.
        #[arg(long, value_name = "NAME")]
        workload: Option<String>,
    },
    /// Stream logs from the app's workload pods. Wraps
    /// `kubectl logs` with a label selector derived from the
    /// Argo CD `Application` (the workload namespace is a
    /// known property of the CR). Default: aggregate across
    /// pods. `--pod <name>` narrows to a single pod;
    /// `--container <c>` picks the container in multi-container
    /// pods; `--follow` enables tail; `--tail <N>` caps the
    /// initial backlog.
    Logs {
        /// Application name.
        name: String,
        /// Select the env-deployment `<name>-<env>`.
        /// Omit for a base/single-env app; if the app is deployed
        /// per-env and `--env` is omitted, the command errors with the
        /// available environments.
        #[arg(long)]
        env: Option<String>,
        /// Stream new log lines as they appear (`kubectl logs
        /// -f`).
        #[arg(short = 'f', long, default_value_t = false)]
        follow: bool,
        /// Show only the last `N` lines per pod / container
        /// (`kubectl logs --tail`). `-1` means no limit
        /// (`kubectl`'s default).
        #[arg(long, default_value_t = -1)]
        tail: i64,
        /// Pick a specific container in multi-container pods.
        /// Without the flag `kubectl` fails on a pod with two
        /// containers (requires an explicit choice); the CLI
        /// surface proxies that error verbatim.
        #[arg(long)]
        container: Option<String>,
        /// Narrow to a single pod instead of all matching the
        /// app's destination namespace.
        #[arg(long)]
        pod: Option<String>,
        /// Stream only this workload of the application instead of all of
        /// them. A manifest package may hold several; the positional argument
        /// is always the application (the registration), never a workload —
        /// this is how you address one inside it. ADR 0062.
        #[arg(long, value_name = "NAME")]
        workload: Option<String>,
    },
    /// Roll back to a previous revision. Reads
    /// `status.history` from the Argo CD `Application`,
    /// patches `spec.source.targetRevision` to the target;
    /// Argo CD's auto-sync picks up the change on the next
    /// reconcile cycle. Without `--to` — rollback to the
    /// previous entry in history (offset -1).
    Rollback {
        /// Application name.
        name: String,
        /// Select the env-deployment `<name>-<env>`.
        /// Omit for a base/single-env app; if the app is deployed
        /// per-env and `--env` is omitted, the command errors with the
        /// available environments.
        #[arg(long)]
        env: Option<String>,
        /// What to roll back to. `sha256:<64 hex>` is an IMAGE
        /// digest and pins the app to it (it stops following its
        /// tag until `apprafter app unpin`); anything else is a
        /// Git revision (commit SHA / tag / branch). Without the
        /// flag: the previously resolved image digest when the app
        /// has one, else the previous `status.history` entry.
        #[arg(long = "to", value_name = "revision|sha256:digest")]
        to: Option<String>,
        /// Skip confirmation prompt. Required in non-interactive
        /// shells.
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Pin this workload of the application. A manifest package may hold
        /// several; the positional argument is always the application (the
        /// registration), never a workload — this is how you address one
        /// inside it. ADR 0062. Required when the application deploys more
        /// than one workload. It selects an IMAGE pin only: any rollback
        /// that resolves to a Git revision moves EVERY workload of the
        /// application, so naming one is refused rather than silently
        /// ignored — that applies both to `--to <revision>` and to a bare
        /// `rollback` whose workload has no image to roll back to.
        #[arg(long, value_name = "NAME")]
        workload: Option<String>,
    },
    /// Resume following the image tag after `app rollback` pinned
    /// the application to a digest. The app may roll forward to
    /// whatever the tag now points at within one reconcile.
    Unpin {
        /// Application name.
        name: String,
        /// Select the env-deployment `<name>-<env>`.
        /// Omit for a base/single-env app; if the app is deployed
        /// per-env and `--env` is omitted, the command errors with the
        /// available environments.
        #[arg(long)]
        env: Option<String>,
        /// Skip confirmation prompt. Required in non-interactive
        /// shells.
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Un-pin this workload of the application. A manifest package may
        /// hold several; the positional argument is always the application
        /// (the registration), never a workload — this is how you address one
        /// inside it. ADR 0062. Required when the application deploys more
        /// than one workload: a pin lives on one workload's CR, and this
        /// command will not choose which.
        #[arg(long, value_name = "NAME")]
        workload: Option<String>,
    },
    /// Replace the application's running pods with a rolling
    /// update, preserving the pod template that is already
    /// applied. Nothing else changes: it deploys no new image
    /// and no new configuration. Use it after rotating a
    /// credential — an environment variable sourced from a
    /// Secret is read once at pod start and never re-read, so
    /// running pods keep serving the previous value until they
    /// are replaced. It is not a remedy for failing probes: a
    /// pod that crashes on the current template will crash
    /// again on it.
    Restart {
        /// Application name.
        name: String,
        /// Select the env-deployment `<name>-<env>`.
        /// Omit for a base/single-env app; if the app is deployed
        /// per-env and `--env` is omitted, the command errors with the
        /// available environments.
        #[arg(long)]
        env: Option<String>,
        /// Skip confirmation prompt. Required in non-interactive
        /// shells.
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Restart only this workload of the application. A manifest
        /// package is a bundle whose workloads are deployed, synced and
        /// removed together, so without this flag every workload in it
        /// restarts; the positional argument is always the application
        /// (the registration), never a workload — this is how you address
        /// one inside it. ADR 0062.
        #[arg(long, value_name = "NAME")]
        workload: Option<String>,
    },
    /// Trigger an immediate zero-downtime credential rotation for one
    /// or all credential-bearing claims owned by the application.
    /// Sets `apprafter.io/rotate-credentials` on matching
    /// `ResourceClaim` objects, bypassing the interval timer and the
    /// automatic concurrency cap.
    RotateCredentials {
        /// Application name.
        name: String,
        /// Rotate only this specific claim (name or `type`/`name`).
        #[arg(long)]
        claim: Option<String>,
        /// Select the env-deployment `<name>-<env>`.
        #[arg(long)]
        env: Option<String>,
        /// Wait until matching claims return to `Idle` phase after
        /// completing the rollout and revoking old credentials.
        #[arg(long, default_value_t = false)]
        wait: bool,
    },
    /// Generate a starter `apprafter/Application.cue` based
    /// on the cwd's runtime markers (bun.lock / Cargo.toml /
    /// pyproject.toml / etc.). Writes to
    /// `<--path>/apprafter/Application.cue` and appends `.apprafter/local/` to the
    /// repo's `.gitignore` when present. Refuses to overwrite
    /// an existing manifest without `--force`.
    Scaffold {
        /// Force-pick a runtime instead of detecting from
        /// cwd. Slugs: bun, node-pnpm, node-yarn, node-npm,
        /// python-poetry, python-uv, python-pipenv,
        /// python-pip, rust, go, docker, blank.
        #[arg(long)]
        runtime: Option<String>,
        /// Application name (DNS-1123 lowercase). Default =
        /// cwd basename.
        #[arg(long)]
        name: Option<String>,
        /// Destination namespace for `metadata.namespace`.
        /// Default `apprafter` matches `app add --namespace`.
        #[arg(long = "namespace")]
        namespace: Option<String>,
        /// Working directory the scaffold writes into.
        /// Default = current cwd.
        #[arg(long, default_value = ".")]
        path: std::path::PathBuf,
        /// Overwrite an existing `apprafter/Application.cue`.
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Declare a workload dependency to scaffold (repeatable). One of `pg`
        /// (needs.pg), `redis` (needs.redis), `disk` (needs.disk). Emits a
        /// `needs:` block in the generated Application.cue.
        #[arg(long = "needs")]
        needs: Vec<String>,
    },
    /// Validate an AppRafter `Application.cue` manifest LOCALLY,
    /// reproducing the cluster's render-time `cue` pipeline.
    /// Lays the CLI's bundled schema + a generated `claim` binding
    /// into a temp workspace and runs `cue vet`, so bare
    /// `claim.<type>.<field>` selectors and braceless
    /// `secret: "name/key"` refs resolve EXACTLY as the cue-cmp
    /// resolves them at sync time — a plain `cue vet` on the repo
    /// can't (the `claim` binding is never committed). Requires
    /// `cue` on PATH. Also applies the four intra-bundle
    /// consistency checks the render layer refuses on. Without
    /// `[manifest]`: the bundle directory `<cwd>/apprafter` when
    /// it exists, else the cwd itself when it holds `*.cue`.
    /// Either way a whole PACKAGE is validated, never one file
    /// of it — the checks compare workloads against each other,
    /// so a manifest read alone can only ever pass them.
    Validate {
        /// Directory holding the manifest package (a single
        /// `*.cue` file is also accepted). Omit to auto-discover.
        manifest: Option<std::path::PathBuf>,
    },
    /// Port-forward the app's primary Service to localhost and
    /// open it in a browser. Wraps `kubectl port-forward` with
    /// AppRafter-aware resolution: Application name → Argo CD
    /// CR → `spec.destination.namespace` → child Service via
    /// the operator's `app.kubernetes.io/name=<app>` label
    /// (Argo CD's `instance` label is on the Argo app, not the
    /// rendered child) → container port (Service.spec.ports[0]
    /// OR `--container-port` override). Picks a free local port
    /// starting at 8080 with auto-increment to 8090 if busy.
    /// Blocks on Ctrl+C — the port-forward dies with the
    /// command.
    Open {
        /// Application name (as listed via `apprafter app list`).
        name: String,
        /// Target a specific environment's deployment (`<name>-<env>`).
        /// Optional — a single-env app resolves without it; needed only to
        /// disambiguate when the app is deployed to several environments.
        #[arg(long)]
        env: Option<String>,
        /// Local port to bind. Defaults to 8080; if busy, the
        /// command probes 8081…8090 before giving up.
        #[arg(long)]
        port: Option<u16>,
        /// Container port to forward to. Defaults to the
        /// Service's first declared `spec.ports[]` entry.
        /// Required when the Service declares no ports or when
        /// the operator wants a secondary port.
        #[arg(long = "container-port")]
        container_port: Option<u16>,
        /// Skip opening the browser; just print the URL and
        /// block on the port-forward. Useful for CI / scripts
        /// that want to forward in the background.
        #[arg(long = "no-browser", default_value_t = false)]
        no_browser: bool,
        /// Forward this workload of the application. A manifest package may
        /// hold several; the positional argument is always the application
        /// (the registration), never a workload — this is how you address one
        /// inside it. ADR 0062. Without it, an application deploying more
        /// than one workload prompts for the choice.
        #[arg(long, value_name = "NAME")]
        workload: Option<String>,
    },
    /// Delete an Application and cascade-remove the Argo CD CR
    /// (which Argo CD then tears down child resources for).
    /// Operates on the WHOLE bundle: a manifest package may hold
    /// several workloads, and removing the application removes
    /// every one of them together with the data their
    /// `ResourceClaim`s hold — the confirmation names them all
    /// (ADR 0062). Removing ONE workload of several is not
    /// something this command can do; delete its block from the
    /// manifest and push, and Argo CD prunes it on the next sync.
    /// Interactive: prompts for confirmation; non-interactive
    /// requires `--yes` to skip the prompt. `--env <env>` removes
    /// ONE per-environment deployment (`<name>-<env>`); without
    /// `--env`, ALL environment deployments grouped under
    /// `apprafter.io/application=<name>` are removed (a single
    /// confirmation covers the batch).
    #[command(alias = "rm")]
    Remove {
        /// LOGICAL application name — the registration, NEVER a
        /// workload name (ADR 0062). Without `--env` this removes every
        /// environment deployment of the app; with `--env` just the one.
        name: String,
        /// Skip confirmation prompt. Required in non-interactive
        /// shells (no TTY) — there's no silent destruction
        /// path.
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Preserve PVCs / `ResourceClaim`s when tearing down.
        /// Implemented as a post-delete cleanup that strips
        /// the destructive child-prune from the cascading
        /// delete. Useful when the operator wants to re-attach
        /// the data after a teardown.
        #[arg(long = "keep-data", default_value_t = false)]
        keep_data: bool,
        /// Environment to remove. Selects ONE per-environment
        /// deployment — the Argo Application named `<name>-<env>`
        /// registered by `app add --env <env>`. Omit to remove ALL
        /// environment deployments of `<name>` (grouped by the
        /// `apprafter.io/application` label); a base-only app
        /// with no env label resolves to the single `<name>` Application.
        #[arg(long)]
        env: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum OpenUi {
    /// Open the Argo CD web UI on `https://localhost:8080`
    /// via `kubectl port-forward`, prefilling the admin
    /// username and printing the password.
    Argocd {
        /// AppProject filter applied to the opened URL —
        /// Argo CD's UI honours `?proj=<name>` (comma-separated
        /// list) to scope the Applications list. Defaults to
        /// `apps,default` so the operator lands on their own
        /// apps plus the platform root Application (in
        /// `default`), while the platform component apps stay
        /// hidden; pass `--project platform` to inspect
        /// chart-managed components, or `--all-projects` to
        /// drop the filter entirely.
        #[arg(long = "project", default_value = "apps,default")]
        project: String,
        /// Drop the `?proj=<name>` filter — UI shows all
        /// AppProjects.
        #[arg(
            long = "all-projects",
            default_value_t = false,
            conflicts_with = "project"
        )]
        all_projects: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TargetCommand {
    /// Add (or update, with `--renew`) a deployment target.
    ///
    /// On a TTY without `--no-interactive` the command launches a
    /// wizard that prompts for whatever flags were not provided.
    /// On a non-TTY (CI, pipe) the command is purely flag-driven
    /// and missing required inputs error out fast.
    Add {
        /// Target name. Must match `[A-Za-z0-9-]+`, max 64 chars.
        /// The first target created on a fresh store is auto-set
        /// as the active target. Optional on a TTY — the wizard
        /// asks for it with a `default` default. Required on a
        /// non-TTY / `--no-interactive` run.
        name: Option<String>,
        /// Provider identifier. Only `hetzner-cloud` is wired
        /// today; AWS / Managed Cloud are planned for later.
        #[arg(long)]
        provider: Option<String>,
        /// Hetzner Cloud API token. Required when `--provider
        /// hetzner-cloud`. Exactly 64 ASCII alphanumeric characters,
        /// with no prefix: the whole token, which is shown only once,
        /// when it is created in the Hetzner Console (open the project,
        /// then Security → API tokens). Passed via `--token` or env
        /// `HCLOUD_TOKEN`. With neither, the wizard asks for it at a
        /// terminal without showing it, which keeps it out of shell
        /// history and the command line. At a terminal, `--renew`
        /// without `--token` or `--ssh-key` asks for the new token and
        /// does not read `HCLOUD_TOKEN`, which likely holds the old
        /// one; with `--no-interactive`, or with no terminal, it takes
        /// `HCLOUD_TOKEN`.
        #[arg(long, env = "HCLOUD_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Path to the SSH public key used for server provisioning.
        /// Stays a path (not the key body) so the user's `~/.ssh/`
        /// remains the source of truth.
        #[arg(long = "ssh-key", env = "APPRAFTER_SSH_PUBLIC_KEY_PATH")]
        ssh_key: Option<std::path::PathBuf>,
        /// Default provider region (e.g. Hetzner `nbg1`).
        #[arg(long)]
        region: Option<String>,
        /// Default tier identifier (`solo` / `team` / `prod` /
        /// `regulated`). Hint for `init` / `bootstrap-all`; can
        /// always be overridden per-command.
        #[arg(long)]
        tier: Option<String>,
        /// Default cluster name; falls back to `platform-1`.
        #[arg(long = "cluster-name")]
        cluster_name: Option<String>,
        /// Overwrite an existing target: the flags you pass replace their stored values, every
        /// field you do not pass keeps its stored value (the Cloudflare origin firewall toggle
        /// always does), and the token is replaced. On a target with a provisioned server,
        /// `--force` refuses a region or server-type change (rebuild from a backup instead). To
        /// start from scratch, run `apprafter target remove <name>`, then `apprafter target add
        /// <name>`. Without `--force`, the command fails when the target name is taken.
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Update only the token and the SSH key of an existing
        /// target: a new `--token` replaces the credentials, and
        /// `--ssh-key` changes the key; whatever equals the stored
        /// value is left as it is. `--ssh-key` without `--token`
        /// changes only the key and keeps the credentials (an
        /// `HCLOUD_TOKEN` is not used then). With neither, the new
        /// token comes from the wizard on a terminal, else from
        /// `HCLOUD_TOKEN`. Errors when the target does not exist or
        /// when nothing would change. Mutually exclusive with
        /// `--force` (use `--force` to change the target's other
        /// fields as well as the token).
        #[arg(long, default_value_t = false, conflicts_with = "force")]
        renew: bool,
        /// Skip the interactive wizard even when stdin + stdout
        /// are TTYs. The wizard fires by default on TTY shells
        /// and asks for any field not supplied via flag.
        #[arg(long = "no-interactive", default_value_t = false)]
        no_interactive: bool,
        /// Skip the Hetzner Cloud API ping that confirms the token
        /// authenticates (`GET /v1/locations`). Useful in CI when
        /// the network sandbox blocks outbound calls, or when
        /// pre-seeding a target store offline. Also settable via
        /// `APPRAFTER_NO_PING`, which takes a boolish value: `1`
        /// `true` `yes` `y` `t` `on` skip the ping, `0` `false` `no`
        /// `n` `f` `off` keep it. Any other value, including the
        /// empty string, is an error rather than a no-op.
        #[arg(
            long = "no-ping",
            env = "APPRAFTER_NO_PING",
            default_value_t = false,
            value_parser = BoolishValueParser::new(),
        )]
        no_ping: bool,
        /// Preferred server type SKU for this target (e.g. `cx22`, `cx32`).
        /// Saved as the "target preference" rung in the resolution chain —
        /// below an explicit `--server-type` flag or manifest value, above
        /// `APPRAFTER_SERVER_TYPE`. Omit to leave the slot empty (the chain
        /// continues down to the env var; there is NO implicit default — a
        /// fresh provision without any rung set fails with
        /// `apprafter::provider::server_type_not_selected`).
        /// When set and `--no-ping` is NOT passed, the SKU is validated
        /// against the live Hetzner API for the target's region.
        #[arg(long = "server-type")]
        server_type: Option<String>,
    },
    /// List every configured target, marking the active one. Empty
    /// store prints an onboarding hint pointing at `target add`.
    #[command(alias = "ls")]
    List,
    /// Switch the active target. Fails when the named target does
    /// not exist; subsequent operational commands (`apply`,
    /// `cluster-bootstrap`, ...) act on the new active target.
    Use {
        /// Name of the target to make active.
        name: String,
    },
    /// Show details of a target (defaults to the active one). The
    /// stored token is summarised as `set` / `not set` without
    /// echoing the value; read `credentials.yaml` directly if you
    /// need the raw bytes.
    #[command(alias = "info")]
    Show {
        /// Target name. Defaults to the active target.
        name: Option<String>,
    },
    /// Rename a target, moving its config + credentials + state
    /// cache to the new name. Updates `active_target` when needed.
    Rename {
        /// Source target name (must exist).
        from: String,
        /// Destination target name (must not exist).
        to: String,
    },
    /// Remove a target. Interactive runs prompt for confirmation
    /// unless `--yes` is passed; non-interactive runs always
    /// require `--yes` (no silent destruction). A target whose
    /// `config.yaml` or `credentials.yaml` cannot be read is removed
    /// too, its files deleted without being read; a warning names
    /// the file first, and the active pointer moves only to a target
    /// that can be read.
    #[command(alias = "rm")]
    Remove {
        /// Target name to remove.
        name: String,
        /// Skip the confirmation prompt.
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
    /// Manage imported TLS certificates for the platform Gateway.
    Cert {
        #[command(subcommand)]
        action: TargetCertCommand,
    },
    /// Manage public-ingress zones (domains) on the platform Gateway.
    Domain {
        #[command(subcommand)]
        action: TargetDomainCommand,
    },
    /// Manage the cluster's cloud firewall (origin-firewall toggle).
    Firewall {
        #[command(subcommand)]
        action: TargetFirewallCommand,
    },
    /// Show the cluster node's public IPv4 + IPv6 (for DNS A/AAAA records).
    Ip,
    /// Set or change the server type (and region) on a target via the
    /// machine picker. This is the ONLY way to change the server type on an
    /// existing target — `target add <existing>` errors, and `--renew`
    /// changes only the token and the SSH key.
    Machine {
        /// Target to modify (defaults to the active target).
        #[arg(long)]
        target: Option<String>,
        /// Set the type non-interactively (skips the picker). When
        /// `--no-ping` is also passed the SKU is saved without API
        /// validation; without `--no-ping` the SKU is validated against
        /// the live Hetzner API for the target's current region.
        #[arg(long = "server-type")]
        server_type: Option<String>,
        /// Skip the provider API. Requires `--server-type` — the picker
        /// cannot work without the API. Without `--server-type` this flag
        /// is an error, never a silent no-op. Also settable via
        /// `APPRAFTER_NO_PING`, which takes a boolish value: `1` `true`
        /// `yes` `y` `t` `on` skip the ping, `0` `false` `no` `n` `f`
        /// `off` keep it. Any other value, including the empty string,
        /// is an error rather than a no-op.
        #[arg(
            long = "no-ping",
            env = "APPRAFTER_NO_PING",
            default_value_t = false,
            value_parser = BoolishValueParser::new(),
        )]
        no_ping: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TargetCertCommand {
    /// Import a TLS cert + key as a kubernetes.io/tls Secret in
    /// apprafter-system. The platform Gateway terminates TLS from
    /// it once a `target domain add --cert <name>` references it.
    Import {
        /// Cert name (DNS-1123 label, e.g. cf-origin-cert-apprafter-dev).
        /// Becomes the Secret name.
        name: String,
        /// Path to the PEM-encoded certificate (chain ok).
        #[arg(long)]
        cert: std::path::PathBuf,
        /// Path to the PEM-encoded private key (RSA only in this slice).
        #[arg(long)]
        key: std::path::PathBuf,
        /// Namespace for the cert Secret (the platform Gateway reads
        /// certs from apprafter-system).
        #[arg(long, short = 'n', default_value = "apprafter-system")]
        namespace: String,
        /// Update an existing cert Secret in place (no downtime — the
        /// Gateway picks up the new cert). Without this, importing over
        /// an existing name is rejected.
        #[arg(long, default_value_t = false)]
        replace: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TargetDomainCommand {
    /// Register an apex zone, pointing it at an imported cert.
    Add {
        /// Apex domain (RFC-1123, no "*." prefix), e.g. apprafter.dev.
        domain: String,
        /// Imported cert name (the Secret from `target cert import`).
        #[arg(long)]
        cert: String,
        /// Audit "added by" (defaults to $USER).
        #[arg(long = "added-by")]
        added_by: Option<String>,
    },
    /// List registered zones + the apps using each.
    #[command(alias = "ls")]
    List,
    /// Unregister a zone. Blocked if apps use it (unless --force).
    Remove {
        /// Apex domain to unregister.
        domain: String,
        /// Remove even if applications still reference the domain.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TargetFirewallCommand {
    /// Restrict the node's 80/443 to Cloudflare's IP ranges (origin firewall).
    CloudflareOrigin {
        /// enable | disable.
        #[arg(value_enum)]
        state: FirewallToggle,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum FirewallToggle {
    Enable,
    Disable,
}

/// `apprafter auth …` subcommands. All currently print the same
/// friendly redirect to `apprafter target add` (AppRafter Cloud
/// is not yet available). Kept as a `Subcommand` enum from day
/// one so the future Managed implementation can fill them in
/// without reshaping the CLI surface.
#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Authenticate to AppRafter Cloud (Managed). Stub until the
    /// Managed offering lands; today prints the self-hosted
    /// redirect.
    Login,
    /// Sign out of AppRafter Cloud (Managed). Stub.
    Logout,
    /// Report current AppRafter Cloud (Managed) authentication
    /// status. Stub.
    Status,
}

#[derive(Debug, Subcommand)]
/// `apprafter lock …` subcommands.
pub enum LockCommand {
    /// Move this target store's secrets into an encrypted vault: its targets' Hetzner tokens,
    /// a new age key of its own, and the cached kubeconfigs and Argo CD passwords re-encrypted
    /// to it. By default the vault opens with your account password on this computer, checked
    /// with the system once, now (Linux, macOS), and with a recovery key shown once, which you
    /// type back. Where this computer cannot check the account password — and on Windows,
    /// until AppRafter supports Windows Hello there — it asks for a new lock password twice
    /// instead, and says why. Run it again to finish an interrupted run; on a locked store,
    /// `--timeout` changes the default unlock window.
    On {
        /// Protect the store with a separate lock password instead of your account password:
        /// asked twice, only AppRafter's prompt ever sees it; then a recovery key is shown once,
        /// which you type back. Use it on a computer where an agent gets your account password,
        /// or for a store you use on more than one computer.
        #[arg(long)]
        lock_password: bool,
        /// Minutes an unlock window stays open by default, restarted by each command that uses
        /// it; 0 makes every command ask. Default 5.
        #[arg(long, value_name = "MINUTES", value_parser = clap::value_parser!(u32).range(0..=1440))]
        timeout: Option<u32>,
    },
    /// Put this target store's secrets back on disk in clear — readable by any program running
    /// as you — and delete the vault. Asks for the lock password or the recovery key, even
    /// inside an unlock window. Also backs out of an interrupted `apprafter lock on`.
    Off,
    /// Replace the keys of this locked target store: a new lock password where it has one,
    /// and — typed to keep it, or newly made — a recovery key. Shows every slot's planned
    /// fate first, and asks for a fresh secret of the store even inside an unlock window.
    /// Also finishes an interrupted key change instead of starting a second one.
    Rekey,
    /// Make a new recovery key for this locked target store, keeping its lock password.
    /// Shows every slot's planned fate first, and asks for a fresh secret of the store even
    /// inside an unlock window. Also finishes an interrupted key change instead of starting
    /// a second one.
    Recovery,
    /// End the unlock window in this terminal now. Asks nothing.
    Now,
    /// Whether this target store is locked, how it opens (its slots), the unlock window left in
    /// this terminal, and what this computer lets other programs running as you do.
    Status,
    /// The ways this locked target store opens — its slots: list them, add a lock password or
    /// your account password, or remove one. Adding or removing asks for one of the store's
    /// secrets, even inside an unlock window; the recovery key always stays.
    Slot {
        #[command(subcommand)]
        action: SlotCommand,
    },
}

#[derive(Debug, Subcommand)]
/// `apprafter lock slot …` subcommands.
pub enum SlotCommand {
    /// Each slot of this target store: its short id, what it is, whether this AppRafter opens
    /// it on this computer, and what it costs. Asks nothing and opens nothing.
    List,
    /// Add a way to open this target store. Asks one of its secrets first, even inside an
    /// unlock window, then the new one; your account password is checked with the system once.
    Add {
        /// What to add.
        #[arg(value_enum)]
        kind: SlotKindArg,
    },
    /// Remove a way to open this target store. It stops opening the vault from now on; a
    /// copy made before still opens with it — `apprafter lock rekey` changes the keys
    /// themselves. Asks one of its secrets first, even inside an unlock window. The recovery
    /// key always stays.
    Remove {
        /// An id from `apprafter lock slot list` (4 or more of its characters), or a kind the
        /// store has exactly one slot of: `password`, `os-password`.
        slot: String,
    },
}

/// What `apprafter lock slot add` adds.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum SlotKindArg {
    /// A separate lock password, when the store has none.
    Password,
    /// Your account password on Linux or macOS, on this computer, checked with the system
    /// once. Whoever knows it can open the store and change how it opens; anyone with a copy
    /// of the vault and this computer's id can try to guess it offline.
    OsPassword,
}

#[derive(Debug, Subcommand)]
/// `apprafter volume …` subcommands.
pub enum VolumeCommand {
    /// Create a SharedVolume CR in the cluster.
    Create {
        /// SharedVolume `metadata.name` (DNS-1123).
        name: String,
        /// Requested storage size (e.g. `5Gi`, `100Mi`).
        #[arg(long)]
        size: String,
        /// Target namespace. Defaults to `apprafter-system`.
        #[arg(long, short = 'n', default_value = "apprafter-system")]
        namespace: String,
    },
    /// List SharedVolumes with refCount and used/free capacity.
    #[command(alias = "ls")]
    List {
        /// Namespace to list. Omit for cluster-wide listing.
        #[arg(long, short = 'n')]
        namespace: Option<String>,
    },
    /// Show detail for one SharedVolume (pvcRef, refCount, capacity).
    Status {
        /// SharedVolume `metadata.name`.
        name: String,
        /// Namespace. Defaults to `apprafter-system`.
        #[arg(long, short = 'n', default_value = "apprafter-system")]
        namespace: String,
    },
    /// Delete a SharedVolume. Refused while still referenced by apps.
    Rm {
        /// SharedVolume `metadata.name`.
        name: String,
        /// Namespace. Defaults to `apprafter-system`.
        #[arg(long, short = 'n', default_value = "apprafter-system")]
        namespace: String,
        /// Skip the confirmation prompt.
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
/// `apprafter db …` subcommands.
pub enum DbCommand {
    /// Create a SharedDatabase CR in the cluster. Use this when the database
    /// must outlive any single repository; when the database belongs to one
    /// repository bundle, you can declare `SharedDatabase` directly in its CUE
    /// manifest instead (see the shared-databases guide).
    Create {
        /// SharedDatabase `metadata.name` (DNS-1123).
        name: String,
        /// `pg` or `redis`.
        #[arg(long, value_parser = ["pg", "redis"])]
        r#type: String,
        /// Size class passed through to the backend (e.g. `small`).
        #[arg(long)]
        size: Option<String>,
        /// PostgreSQL extension to create in the database. Repeatable.
        /// Bounded by the platform's allow list; `pg` only. In a CUE manifest,
        /// pass struct entries: `extensions: [{name: "vector"}]` (with optional
        /// `version` and `schema` fields).
        #[arg(long = "extension")]
        extensions: Vec<String>,
        /// Keep the data across the CR's deletion. `redis` only.
        #[arg(long)]
        persistent: bool,
        /// Target namespace. Applications may only bind a database in
        /// their OWN namespace, so pass the namespace of the applications
        /// that will share it (`default` is almost never the right namespace).
        #[arg(long, short = 'n', default_value = "default")]
        namespace: String,
    },
    /// List SharedDatabases with their type, refCount and backing.
    #[command(alias = "ls")]
    List {
        /// Namespace to list. Omit for cluster-wide listing.
        #[arg(long, short = 'n')]
        namespace: Option<String>,
    },
    /// Show detail for one SharedDatabase, including who is bound to it.
    Status {
        /// SharedDatabase `metadata.name`.
        name: String,
        /// Namespace.
        #[arg(long, short = 'n', default_value = "default")]
        namespace: String,
    },
    /// Delete a SharedDatabase and its data. Refused while any
    /// application is still bound.
    Rm {
        /// SharedDatabase `metadata.name`.
        name: String,
        /// Namespace.
        #[arg(long, short = 'n', default_value = "default")]
        namespace: String,
        /// Skip the confirmation prompt.
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
}

/// `apprafter node …` subcommands.
#[derive(Debug, Subcommand)]
pub enum NodeAction {
    /// Prepare the active target's cluster node: retrofit the kubelet
    /// node reservations + k3s OOM-protection AND provision host swap.
    ///
    /// Writes `/etc/rancher/k3s/config.yaml` reservations +
    /// `k3s.service.d/oom.conf` and — when the node is eligible
    /// (k8s ≥1.34 for the NoSwap GA gate + cgroup v2) — layers a host
    /// swapfile with `swapBehavior: NoSwap` so a control-plane spike
    /// degrades to swap instead of an OOM-kill while pods never swap.
    /// Applied atomically over one k3s restart (the API is briefly
    /// unavailable, ~30s), with a whole-step rollback on a `/readyz`
    /// timeout. Idempotent — a re-run refreshes the drop-in and is
    /// otherwise a near no-op.
    Prep {
        /// Skip the confirmation prompt (k3s restart briefly takes
        /// the API offline). Required in non-interactive shells.
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
    /// Report the active target's node swap posture: `swapBehavior` /
    /// `failSwapOn` / swap capacity / k8s version (kube-API), plus live
    /// `swapon`, `vm.swappiness`, k3s `GOMEMLIMIT`, and the provision
    /// breadcrumb (SSH). Each field is labelled with its source
    /// (`[api]` / `[ssh]`); if SSH is unavailable the SSH-derived fields
    /// read `unknown` but the kube-API fields still render.
    Status,
}

/// `apprafter backup …` subcommands.
///
/// `Enable` is much the largest variant — it carries the whole `spec.backup`
/// surface as flags. Boxing it is what clippy suggests and is the wrong trade
/// here: this enum is constructed exactly once per process, by clap, from
/// argv, so the "wasted" bytes are one stack frame that exists for the
/// lifetime of a single dispatch — and `#[derive(Subcommand)]` cannot see
/// through a `Box`, so the indirection would have to be a hand-written
/// wrapper struct that buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
pub enum BackupAction {
    /// Create a full encrypted backup of the cluster (default scope:
    /// whole cluster). Wraps native data + CRs + secrets into a
    /// restic repository.
    Create {
        /// Narrow scope to these namespaces (repeatable). Ignored
        /// unless `--select` is also passed.
        #[arg(long)]
        namespace: Vec<String>,
        /// When set, only the namespaces given via `--namespace` are
        /// backed up.
        #[arg(long, default_value_t = false)]
        select: bool,
        /// Path to the restic repository. Defaults to
        /// `<config>/backups/<target>`.
        #[arg(long)]
        repo: Option<String>,
        /// Passphrase for the restic repo. Falls back to
        /// `RESTIC_PASSWORD`; prompts interactively on a TTY.
        #[arg(long)]
        passphrase: Option<String>,
        /// Staging strategy: `monolithic` (default — stage every
        /// claim's native data at once, one snapshot) or
        /// `sequential` (stage + snapshot one claim at a time,
        /// bounding peak staging disk on large clusters).
        #[arg(long)]
        staging_mode: Option<String>,
    },
    /// List snapshots stored in a backup repo. Defaults to the
    /// repository the cluster's schedule writes
    /// (`PlatformStack.spec.backup.bucket`) when off-site backup is
    /// enabled, else the local `<config>/backups/<target>`.
    #[command(alias = "ls")]
    List {
        /// Path to the restic repository, or an `s3:` URL. Overrides
        /// both the cluster's schedule and `--local`.
        #[arg(long)]
        repo: Option<String>,
        /// Passphrase for the restic repo. Falls back to
        /// `RESTIC_PASSWORD`; prompts interactively on a TTY. Not used
        /// for the cluster's off-site repository, whose passphrase
        /// comes with its credentials.
        #[arg(long)]
        passphrase: Option<String>,
        /// List the LOCAL repository (`<config>/backups/<target>`) that
        /// `backup create` writes, even when the cluster has a schedule.
        #[arg(long, default_value_t = false, conflicts_with = "repo")]
        local: bool,
        /// Path to a dotenv credential file for an `s3:` repository.
        /// Falls back to the matching env vars, then to the credential
        /// Secret the cluster holds (`spec.backup.credentialRef`).
        #[arg(long)]
        credential_file: Option<std::path::PathBuf>,
        /// Add per-snapshot size and content counts (applications,
        /// secrets, claims), so two runs can be compared down the
        /// columns. Costs three restic calls per snapshot, which is why
        /// it is not the default. Off-site repositories only.
        #[arg(long, default_value_t = false)]
        details: bool,
        /// Include snapshots written by OTHER clusters. A repository can
        /// legitimately be shared, and by default the listing shows only
        /// this cluster's own snapshots (plus any written before
        /// snapshots carried a cluster identity, marked `(legacy)`).
        /// Use this to find the id of another cluster's run to pass to
        /// `apprafter restore --snapshot`.
        #[arg(long, default_value_t = false)]
        all_clusters: bool,
        /// Show every individual restic snapshot instead of grouping
        /// sequential backup runs into one row per run.
        #[arg(long, default_value_t = false)]
        raw: bool,
    },
    /// Show what a snapshot contains: cluster, platform version, size,
    /// namespaces, and a count of the resources it captured broken down
    /// by kind (and, for claims, by backend). Reads the manifest the
    /// backup itself carries, so the answer comes from the snapshot
    /// rather than from the cluster it was taken from.
    Show {
        /// Snapshot id (default: the latest).
        snapshot: Option<String>,
        /// S3 restic repository URL. Defaults to
        /// `PlatformStack.spec.backup.bucket`.
        #[arg(long)]
        repo: Option<String>,
        /// Path to a dotenv credential file. Falls back to the matching
        /// env vars, then to the credential Secret the cluster holds.
        #[arg(long)]
        credential_file: Option<std::path::PathBuf>,
    },
    /// Change ONE field of a configured backup, leaving the rest alone.
    /// `backup enable` rewrites the whole block, so it cannot be used to
    /// adjust a single setting without resetting the others.
    ///
    /// Keys: enabled <true|false>, at <HH:MM>, check <HH:MM|off>,
    /// check-depth <structure|10%|full>, cluster-name <name>, timezone
    /// <IANA>, keep-daily <n>, keep-weekly <n>, keep-monthly <n>,
    /// enforce <check|cluster|operator>, staging-mode
    /// <monolithic|sequential>, staging-size-limit <quantity> (default
    /// 10Gi, minimum 64Mi, e.g. 20Gi), failure-webhook <url>, deadline
    /// <duration>, check-deadline <duration>.
    ///
    /// `deadline` and `check-deadline` are how long one backup or check
    /// Job may run before Kubernetes stops it (default 6h, minimum 10m):
    /// `12h`, `90m`, `43200s`. Keep each shorter than the interval between
    /// two runs of its schedule and longer than its slowest good run. The
    /// check locks the repository exclusively, so also keep the backup's
    /// below the gap from a backup to the next check (3h by default) and
    /// the check's below the gap from the check to the next backup (21h).
    ///
    /// `enabled` is the switch on its own, and it is how a configured
    /// but switched-off schedule comes back: after `backup disable`, or
    /// after a `restore`, which replays the source's whole backup block
    /// disabled. `backup enable` cannot do that job — it composes the
    /// whole block from its flags, so it would reset everything the
    /// restore just carried across.
    Set {
        /// Field to change (e.g. `check-depth`).
        key: String,
        /// New value (e.g. `10%`).
        value: String,
    },
    /// Run the cluster's scheduled backup NOW, without waiting for its
    /// next window. Instantiates the platform's backup CronJob as a
    /// one-off Job, so it uses the cluster's own credentials — useful
    /// before an upgrade, and to prove a freshly enabled schedule works.
    ///
    /// If no node has room for the Job's pod for two minutes, the command
    /// deletes the Job, prints the scheduler's reason and exits non-zero.
    /// That backup cannot start, and the scheduled one asks for the same
    /// room. `apprafter top` shows how much of each node is requested.
    Run {
        /// Return as soon as the Job is created instead of waiting for
        /// it to finish. The Job runs either way.
        #[arg(long, default_value_t = false)]
        no_wait: bool,
        /// How long to wait for the Job before handing back control, in
        /// minutes. A timeout does not cancel the backup. It exits non-zero
        /// when an attempt of the Job has failed by then, with that
        /// attempt's reason.
        #[arg(long, default_value_t = crate::commands::backup::DEFAULT_BACKUP_JOB_TIMEOUT_MINUTES)]
        timeout: u64,
    },
    /// Remove old snapshots from an S3-backed restic repository
    /// according to the configured retention policy. Run OUTSIDE the
    /// cluster with the operator's full S3 credentials.
    ///
    /// A key that may not delete — the cluster's own, when it is scoped
    /// as recommended — deletes nothing: the command stops at the first
    /// refused delete and exits non-zero, naming `--credential-file`.
    ///
    /// A prune forgets by explicit snapshot id and one repository can
    /// hold several clusters' runs, so it must know whose snapshots it
    /// may forget. Normally that is the cluster's own `kube-system`
    /// namespace UID, read from the kubeconfig. When the cluster is gone
    /// and only the repository is left, `--cluster-uid <uid>` names the
    /// identity and `--timezone <zone>` the zone its schedules ran in; with
    /// those, `--repo`, the three `--keep-*` and a credential file, the
    /// command runs with no cluster at all.
    Prune {
        /// S3 restic repository URL (e.g. `s3:s3.amazonaws.com/my-bucket/prefix`).
        /// Defaults to `PlatformStack.spec.backup.bucket`.
        #[arg(long)]
        repo: Option<String>,
        /// Path to a dotenv credential file containing
        /// `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`,
        /// `RESTIC_PASSWORD` (and optionally `AWS_DEFAULT_REGION`).
        /// Falls back to the matching environment variables, then to
        /// the credential Secret the cluster already holds
        /// (`spec.backup.credentialRef`).
        #[arg(long)]
        credential_file: Option<std::path::PathBuf>,
        /// Keep-daily retention override (else spec.backup.retention, else 7).
        #[arg(long)]
        keep_daily: Option<u32>,
        /// Keep-weekly retention override (else spec.backup.retention, else 4).
        #[arg(long)]
        keep_weekly: Option<u32>,
        /// Keep-monthly retention override (else spec.backup.retention, else 6).
        #[arg(long)]
        keep_monthly: Option<u32>,
        /// Prune the snapshots of the cluster with this `kube-system`
        /// namespace UID, instead of reading the identity off a live
        /// cluster. The offline form: the cluster is gone, the
        /// repository remains, and its snapshots should be reclaimable.
        ///
        /// This is a claim about WHOSE history may be deleted — a
        /// repository can hold several clusters' runs, and the wrong UID
        /// reclaims the wrong one. It is checked against the repository
        /// before anything is forgotten: a UID that has never written
        /// here is refused, naming the ones that have.
        ///
        /// With `--repo`, all three `--keep-*` flags and `--timezone`,
        /// this makes the command need no cluster at all. Nothing is
        /// stamped on `PlatformStack` in that case — there is no CR to
        /// stamp.
        #[arg(long = "cluster-uid")]
        cluster_uid: Option<String>,
        /// IANA zone the keep counts' days, weeks and months are counted
        /// in (`Europe/Berlin`, `UTC`). Defaults to the cluster's
        /// `spec.backup.timeZone`, the zone its schedules and its own
        /// prune use; with no cluster to read it from, the command refuses
        /// rather than assume one.
        ///
        /// Name the zone the cluster's schedules ran in, or `UTC` if it
        /// named none. Counted in another zone, this prune keeps different
        /// runs than the cluster's own, and between them the two forget
        /// runs each would keep.
        #[arg(long, value_name = "zone")]
        timezone: Option<String>,
    },
    /// Verify the structural integrity of an S3-backed restic repository
    /// (`restic check`). Run OUTSIDE the cluster with the operator's full
    /// S3 credentials.
    Check {
        /// S3 restic repository URL. Defaults to `PlatformStack.spec.backup.bucket`.
        #[arg(long)]
        repo: Option<String>,
        /// Path to a dotenv credential file (`AWS_ACCESS_KEY_ID`,
        /// `AWS_SECRET_ACCESS_KEY`, `RESTIC_PASSWORD`, optional
        /// `AWS_DEFAULT_REGION`). Falls back to the matching env vars,
        /// then to the credential Secret the cluster already holds
        /// (`spec.backup.credentialRef`) — so on a configured cluster
        /// this flag is not needed at all.
        #[arg(long)]
        credential_file: Option<std::path::PathBuf>,
        /// Deep verify: download and re-hash every pack (`--read-data`).
        #[arg(long, default_value_t = false)]
        read_data: bool,
    },
    /// Remove STALE locks from an S3-backed restic repository
    /// (`restic unlock`; live locks are never touched). Run OUTSIDE the
    /// cluster with the operator's full S3 credentials.
    /// (Not `apprafter unlock`, which opens a target store's unlock window.)
    Unlock {
        /// S3 restic repository URL. Defaults to `PlatformStack.spec.backup.bucket`.
        #[arg(long)]
        repo: Option<String>,
        /// Path to a dotenv credential file (`AWS_ACCESS_KEY_ID`,
        /// `AWS_SECRET_ACCESS_KEY`, `RESTIC_PASSWORD`, optional
        /// `AWS_DEFAULT_REGION`). Falls back to the matching env vars,
        /// then to the credential Secret the cluster already holds
        /// (`spec.backup.credentialRef`) — so on a configured cluster
        /// this flag is not needed at all.
        #[arg(long)]
        credential_file: Option<std::path::PathBuf>,
    },
    /// Enable scheduled off-site S3 backup by patching PlatformStack.spec.backup.
    ///
    /// Credential input — exactly ONE of the following is required:
    ///
    ///   --credential-file <dotenv>  Parse the dotenv file (KEY=VALUE lines), probe
    ///                               the repo, and auto-seal the creds as a SealedSecret
    ///                               in apprafter-system. --credential names the Secret
    ///                               (optional; defaults to "apprafter-backup-s3").
    ///
    ///   --credential <name>         Name an existing Secret already in apprafter-system.
    ///                               The Secret's keys are read from the cluster and used
    ///                               to probe the repo. No sealing step.
    ///
    /// Accepted credential keys: S3_ACCESS_KEY_ID, S3_SECRET_ACCESS_KEY, RESTIC_PASSWORD
    /// (optional: S3_REGION). AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY /
    /// AWS_DEFAULT_REGION are accepted as aliases.
    Enable {
        /// Bucket name (with `--endpoint`), or a full restic repo URL
        /// (`s3:https://host/bucket`, `b2:...`, a local path, ...). With a
        /// bare name, pass `--endpoint` and the CLI builds the
        /// `s3:https://<endpoint>/<bucket>` URL for you.
        #[arg(long)]
        bucket: String,
        /// S3 endpoint host (e.g. `nbg1.your-objectstorage.com`). With a
        /// bare `--bucket` name, the CLI builds the `s3:https://<endpoint>/<bucket>`
        /// repo URL for you. Omit when passing a full restic URL in `--bucket`.
        #[arg(long)]
        endpoint: Option<String>,
        /// Optional path prefix inside the bucket (e.g. `backups/prod`). Only
        /// used together with a bare `--bucket` name and `--endpoint`; omit
        /// when passing a full restic URL in `--bucket`.
        #[arg(long)]
        prefix: Option<String>,
        /// Name of the credential Secret in apprafter-system.
        /// With --credential-file: the name to create (default: apprafter-backup-s3).
        /// Without --credential-file: an existing Secret to read creds from (required).
        #[arg(long, default_value = "")]
        credential: String,
        /// Name this cluster's snapshots are listed under in the
        /// repository (the restic host). Defaults to the target name.
        /// Two clusters can share one bucket, and this is what makes a
        /// listing readable — it is a label, not an identity: snapshots
        /// are attributed by the cluster's own kube-system UID, which a
        /// restored copy cannot inherit.
        #[arg(long, value_name = "name")]
        cluster_name: Option<String>,
        /// Path to a dotenv file with S3 + restic creds (S3_ACCESS_KEY_ID,
        /// S3_SECRET_ACCESS_KEY, RESTIC_PASSWORD; optional S3_REGION).
        /// AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY / AWS_DEFAULT_REGION accepted as aliases.
        /// When given, the creds are probed against the repo and then auto-sealed into the cluster.
        #[arg(long)]
        credential_file: Option<std::path::PathBuf>,
        /// Local time of day the nightly backup runs, `HH:MM` on a
        /// 24-hour clock. Default `03:00`. Interpreted in
        /// `--timezone`, so the time you write is the time it runs.
        #[arg(long, value_name = "time")]
        at: Option<String>,
        /// IANA timezone the schedules run in (`Europe/Berlin`,
        /// `UTC`), written to the CronJob's `spec.timeZone`; the keep
        /// counts' days, weeks and months are this zone's too. Defaults
        /// to this machine's zone; if that cannot be determined the
        /// command refuses rather than assume UTC.
        #[arg(long, value_name = "zone")]
        timezone: Option<String>,
        /// How many daily snapshots `restic forget` keeps. Default 7.
        /// Applied by whatever `--enforce` names: the weekly check Job
        /// (the default), the backup Job, or `apprafter backup prune`.
        #[arg(long, value_name = "count")]
        keep_daily: Option<u32>,
        /// How many weekly snapshots `restic forget` keeps. Default 4.
        /// Applied under the same rule as `--keep-daily`.
        #[arg(long, value_name = "count")]
        keep_weekly: Option<u32>,
        /// How many monthly snapshots `restic forget` keeps. Default
        /// 6. Applied under the same rule as `--keep-daily`.
        #[arg(long, value_name = "count")]
        keep_monthly: Option<u32>,
        /// Who prunes. `check` (default): the weekly check Job, after a
        /// check that passed, as far as the cluster's key may delete — a
        /// scoped key deletes nothing, and `backup status` says so.
        /// `cluster`: the backup Job, after every backup (needs a key that
        /// may delete). `operator`: nothing in the cluster; you run
        /// `apprafter backup prune`.
        #[arg(long, value_name = "check|cluster|operator")]
        enforce: Option<String>,
        /// `monolithic` (default) or `sequential`.
        #[arg(long)]
        staging_mode: Option<String>,
        /// The weekly repository-integrity check: `off` to disable it,
        /// or `HH:MM` for its Sunday run time. Default: three hours
        /// after `--at`, so it never starts in the same minute as a
        /// backup. Besides the repository's structure, the check
        /// re-downloads and verifies a random 10% of the data each week;
        /// `apprafter backup set check-depth` changes that (`structure`
        /// reads no data, `full` reads all of it).
        #[arg(long, value_name = "off|time")]
        check: Option<String>,
        /// URL the runner POSTs a JSON failure report to when a
        /// backup or check Job fails. Egress to this host is opened
        /// automatically in the platform network policy. No default —
        /// unset means failures surface only in `backup status` and
        /// the Job logs.
        #[arg(long, value_name = "url")]
        failure_webhook: Option<String>,
        /// Confirm you have saved the restic passphrase + S3 credentials OUTSIDE the cluster.
        #[arg(long)]
        i_have_saved_credentials: bool,
        /// Skip the first backup `enable` normally takes once the
        /// schedule is deployed. The schedule still runs at its
        /// configured time, and `apprafter backup run` takes one on
        /// demand.
        #[arg(long, default_value_t = false)]
        no_initial_backup: bool,
    },
    /// Disable scheduled backup (sets spec.backup.enabled=false; keeps config).
    Disable,
    /// Show the backup configuration, the last Jobs, the runner's record and
    /// the repository, and, when backups fail or retention is not enforced,
    /// the operator's verdict with what to run next (reads PlatformStack
    /// spec.backup and its conditions, the Jobs, and the
    /// apprafter-backup-status ConfigMap). `apprafter status` only says
    /// whether backups work; the detail is here.
    Status,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `target add --token` says where a token is created in the one shared wording, and never
    /// to copy an existing token out of the console, which shows it only once (WI-454).
    #[test]
    fn target_add_token_help_points_at_the_token_page() {
        use clap::CommandFactory;
        let cmd = Cli::command();
        let add = cmd
            .find_subcommand("target")
            .and_then(|t| t.find_subcommand("add"))
            .expect("`target add` is a subcommand");
        let help = add
            .get_arguments()
            .find(|a| a.get_id() == "token")
            .and_then(|a| a.get_long_help().or_else(|| a.get_help()))
            .map(|h| h.to_string())
            .expect("`--token` has help");
        assert!(
            help.contains(cli_core::target::HETZNER_API_TOKENS_PAGE),
            "{help}"
        );
        assert!(help.contains("only once"), "{help}");
        assert!(!help.contains("copy it whole"), "{help}");
    }

    /// `backup enable --check` says how much of the data the weekly check
    /// reads, and it is the platform chart's own default. The help used to
    /// call the check "metadata-only; it does not re-download the data" for
    /// a check that reads a random tenth of it every week.
    #[test]
    fn backup_enable_check_help_states_the_charts_default_depth() {
        use clap::CommandFactory;
        let cmd = Cli::command();
        let enable = cmd
            .find_subcommand("backup")
            .and_then(|b| b.find_subcommand("enable"))
            .expect("`backup enable` is a subcommand");
        let help = enable
            .get_arguments()
            .find(|a| a.get_id() == "check")
            .and_then(|a| a.get_long_help().or_else(|| a.get_help()))
            .map(|h| h.to_string())
            .expect("`--check` has help");
        let cue = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../platform-stack/cue/platform.cue"),
        )
        .expect("platform.cue");
        let default = cue
            .lines()
            .find_map(|l| l.trim().strip_prefix("checkReadDataSubset: string | *\""))
            .and_then(|rest| rest.split_once('"'))
            .map(|(d, _)| d.to_string())
            .expect("the chart declares checkReadDataSubset's default");
        assert!(
            help.contains(&format!("{default} of")),
            "the help must state the default depth, {default}: {help}"
        );
        assert!(!help.contains("metadata-only"), "{help}");
        assert!(help.contains("check-depth"), "and how to change it: {help}");
    }

    #[test]
    fn parses_target_cert_import() {
        let cli = Cli::parse_from([
            "apprafter",
            "target",
            "cert",
            "import",
            "my-cert",
            "--cert",
            "c.pem",
            "--key",
            "k.pem",
        ]);
        match cli.command {
            Commands::Target {
                action:
                    TargetCommand::Cert {
                        action:
                            TargetCertCommand::Import {
                                name,
                                namespace,
                                replace,
                                ..
                            },
                    },
            } => {
                assert_eq!(name, "my-cert");
                assert_eq!(namespace, "apprafter-system"); // default
                assert!(!replace); // default
            }
            _ => panic!("expected target cert import"),
        }
    }

    #[test]
    fn parses_target_domain_subcommands() {
        let cli = Cli::parse_from([
            "apprafter",
            "target",
            "domain",
            "add",
            "apprafter.dev",
            "--cert",
            "c",
        ]);
        match cli.command {
            Commands::Target {
                action:
                    TargetCommand::Domain {
                        action:
                            TargetDomainCommand::Add {
                                domain,
                                cert,
                                added_by,
                            },
                    },
            } => {
                assert_eq!(domain, "apprafter.dev");
                assert_eq!(cert, "c");
                assert!(added_by.is_none());
            }
            _ => panic!("expected target domain add"),
        }
        let cli = Cli::parse_from(["apprafter", "target", "domain", "remove", "apprafter.dev"]);
        match cli.command {
            Commands::Target {
                action:
                    TargetCommand::Domain {
                        action: TargetDomainCommand::Remove { force, .. },
                    },
            } => assert!(!force),
            _ => panic!("expected target domain remove"),
        }
    }

    #[test]
    fn parses_target_firewall_cloudflare_origin() {
        let cli = Cli::parse_from([
            "apprafter",
            "target",
            "firewall",
            "cloudflare-origin",
            "enable",
        ]);
        match cli.command {
            Commands::Target {
                action:
                    TargetCommand::Firewall {
                        action: TargetFirewallCommand::CloudflareOrigin { state },
                    },
            } => assert!(matches!(state, FirewallToggle::Enable)),
            _ => panic!("expected target firewall cloudflare-origin enable"),
        }
        let cli = Cli::parse_from([
            "apprafter",
            "target",
            "firewall",
            "cloudflare-origin",
            "disable",
        ]);
        match cli.command {
            Commands::Target {
                action:
                    TargetCommand::Firewall {
                        action: TargetFirewallCommand::CloudflareOrigin { state },
                    },
            } => assert!(matches!(state, FirewallToggle::Disable)),
            _ => panic!("expected ... disable"),
        }
    }

    #[test]
    fn parses_target_ip() {
        let cli = Cli::parse_from(["apprafter", "target", "ip"]);
        assert!(matches!(
            cli.command,
            Commands::Target {
                action: TargetCommand::Ip
            }
        ));
    }

    #[test]
    fn parses_node_prep() {
        let cli = Cli::parse_from(["apprafter", "node", "prep"]);
        assert!(
            matches!(
                cli.command,
                Commands::Node {
                    action: NodeAction::Prep { yes: false }
                }
            ),
            "`apprafter node prep` must parse to NodeAction::Prep with yes defaulting to false"
        );
    }

    #[test]
    fn parses_node_prep_with_yes() {
        let cli = Cli::parse_from(["apprafter", "node", "prep", "--yes"]);
        assert!(matches!(
            cli.command,
            Commands::Node {
                action: NodeAction::Prep { yes: true }
            }
        ));
    }

    #[test]
    fn parses_node_status() {
        let cli = Cli::parse_from(["apprafter", "node", "status"]);
        assert!(
            matches!(
                cli.command,
                Commands::Node {
                    action: NodeAction::Status
                }
            ),
            "`apprafter node status` must parse to NodeAction::Status"
        );
    }

    #[test]
    fn rejects_removed_node_reserve_headroom() {
        // BREAKING (2.16g): `reserve-headroom` is HARD-REMOVED in favour of
        // `node prep`. clap must reject the old verb outright.
        let err = Cli::try_parse_from(["apprafter", "node", "reserve-headroom"]);
        assert!(
            err.is_err(),
            "`apprafter node reserve-headroom` must be UNKNOWN after the rename to `node prep`"
        );
    }

    #[test]
    fn skip_swap_flag_is_not_a_cli_arg() {
        // `APPRAFTER_SKIP_NODE_SWAP` stays an UNDOCUMENTED env hook — there is
        // no `--skip-swap` flag on `node prep`.
        let err = Cli::try_parse_from(["apprafter", "node", "prep", "--skip-swap"]);
        assert!(
            err.is_err(),
            "`node prep` must NOT accept a `--skip-swap` flag (env hook only)"
        );
    }

    #[test]
    fn platform_env_set_parses() {
        use clap::Parser;
        let cli = Cli::try_parse_from(["apprafter", "platform", "env", "set", "staging"])
            .expect("should parse");
        match cli.command {
            Commands::Platform {
                action:
                    PlatformCommand::Env {
                        action: EnvCommand::Set { env },
                    },
            } => assert_eq!(env, "staging"),
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn platform_env_show_parses() {
        use clap::Parser;
        let cli =
            Cli::try_parse_from(["apprafter", "platform", "env", "show"]).expect("should parse");
        assert!(matches!(
            cli.command,
            Commands::Platform {
                action: PlatformCommand::Env {
                    action: EnvCommand::Show
                }
            }
        ));
    }

    #[test]
    fn usage_names_the_binary_apprafter_whatever_argv0_is() {
        use clap::CommandFactory;
        for (args, usage) in [
            (
                vec!["/opt/bin/apprafter.exe", "--help"],
                "Usage: apprafter <COMMAND>",
            ),
            (
                vec!["/opt/bin/apprafter.exe", "app", "rm", "--help"],
                "Usage: apprafter app remove",
            ),
        ] {
            let help = Cli::command()
                .try_get_matches_from(&args)
                .unwrap_err()
                .render()
                .to_string();
            assert!(help.contains(usage), "{args:?} rendered:\n{help}");
        }
    }
}
