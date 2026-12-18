---
title: "Environment variables"
description: "Every environment variable the apprafter CLI reads, what it changes, its default, and where it is read."
audience: reference
status: stable
---

# Environment variables

Everything the `apprafter` binary reads from the process environment.
This page is **hand-written**, unlike the
[CLI reference](cli/index.md), which is generated from the clap tree —
only four of the variables below are declared as flag fallbacks
(`#[arg(env = …)]`) and therefore also appear there. The other **39**
are invisible to the generator: they are read with `std::env::var`
inside command code, or by a dependency (miette, `owo-colors`,
`tracing-subscriber`) — or, in one case (`RUST_BACKTRACE`), listed
precisely because nothing reads it.

Every row names the file and function that reads it, so a claim here
can be checked against the source without a search. Paths are relative
to `cli/`.

Precedence, wherever a variable competes with a flag or with stored
state, is stated per row — the CLI has no single global rule.

AppRafter Desktop reads a much shorter list, and ignores everything
else on this page: see [AppRafter Desktop](#apprafter-desktop).

## Target store and credentials

Since v0.1.154 both the target store and the state cache are anchored
to the config root, not to the current directory:

```text
<config-root>/targets/<target>/config.yaml
<config-root>/targets/<target>/credentials.yaml
<config-root>/state/<target>/.apprafter/state.json
<config-root>/state/<target>/.apprafter/known_hosts
```

A bare `.apprafter/state.json` beside your project is the pre-v0.1.154
layout; the CLI migrates it into the per-target slot on first run and
does not write there again.

| Variable | What it does | Default | Read at |
| --- | --- | --- | --- |
| `APPRAFTER_CONFIG_DIR` | Root of everything the CLI persists — **both** the target store (`<root>/targets/<name>/`) and per-target state (`<root>/state/<name>/.apprafter/`), so it relocates the encrypted kubeconfig cache, the Argo CD password and the SSH `known_hosts` file along with the targets. Used **verbatim**: no `apprafter/` component is appended, so it can point straight at a scratch directory. Honoured ahead of `dirs::config_dir()`, which matters on macOS where that returns `~/Library/Application Support/`. An empty value is ignored. It does **not** move the age key — that stays under `$HOME` (see `APPRAFTER_AGE_KEY`), so pointing this at a fresh directory relocates the ciphertext but keeps the key that opens it. [AppRafter Desktop](#apprafter-desktop) reads it too, so both clients open the same target store. On Windows, with it unset, a kubeconfig a command hands to `kubectl` is decrypted under `%LOCALAPPDATA%\apprafter\run\<8-hex digest of the store root>`; with it set, under `<root>\run`. On Linux and macOS it is always `<root>/run`. | `dirs::config_dir()/apprafter` (`$XDG_CONFIG_HOME/apprafter`, i.e. `~/.config/apprafter`, on Linux) | `cli-core/src/target.rs`, `default_config_root()`; `platform-cli/src/commands/state_paths.rs`, `resolve_state_paths()`; `apprafter-core/src/context.rs`, `Context::from_cli_env()`; `cli-core/src/paths.rs`, `local_data_dir()` (Windows) |
| `XDG_CONFIG_HOME` | What feeds `dirs::config_dir()` on Linux, and therefore the default above — it moves the target store *and* all per-target state. Only consulted when `APPRAFTER_CONFIG_DIR` is unset, which overrides it outright. Separately, [`completion fish --install`](cli/completion.md) writes `fish/completions/apprafter.fish` under it, on every Unix including macOS; there an empty or relative value is ignored. | unset — `dirs` falls back to `~/.config`, and so does `completion --install` | `cli-core/src/target.rs`, `default_config_root()` (via the `dirs` crate); `platform-cli/src/commands/completions.rs`, `xdg_root()` |
| `XDG_DATA_HOME` | Where [`completion bash --install`](cli/completion.md) writes: `bash-completion/completions/apprafter` under it, the directory bash-completion reads, on every Unix including macOS. An empty or relative value is ignored. On Windows `completion --install` is refused, so neither XDG variable is read there. | unset — `~/.local/share` | `platform-cli/src/commands/completions.rs`, `xdg_root()` |
| `APPRAFTER_SSH_PUBLIC_KEY` | SSH public-key **body** inline (the literal `ssh-ed25519 AAAA… you@host` string), for CI that has no key file on disk. Highest rung of the SSH-key chain: it wins over the active target's stored `ssh_key_path`. An empty value is ignored. It must be one OpenSSH public key line: anything else, a private key above all, is refused before anything is sent to the provider (`apprafter::target::ssh_key_not_public`). | unset — the target's stored key path is used, and provisioning is allowed to proceed with no key at all | `cli-core/src/credentials.rs`, `resolve_hetzner_ssh_public_key()` |
| `APPRAFTER_SSH_PRIVATE_KEY` | Path to the **private** key for the CLI's SSH round-trips to the node. Three call sites: [`kubeconfig`](cli/kubeconfig.md)'s cold fetch of the k3s kubeconfig (which [`up`](cli/up.md) also drives, through the same `fetch_and_cache`), [`node prep`](cli/node.md#apprafter-node-prep) and [`node status`](cli/node.md#apprafter-node-status). This key stays outside a locked target store's vault, and it logs in to the node as root: anything that can use it — or an ssh-agent that holds it — has root on the node, and so the cluster, lock or no lock. `apprafter lock status`, and `apprafter doctor` on a locked store, warn when it has no passphrase or an ssh-agent holds it, or when an ssh-agent does not answer whether it does. | `$HOME/.ssh/id_ed25519` (`%USERPROFILE%\.ssh\id_ed25519` on Windows) | `cli-providers/src/hetzner_cloud/kubeconfig.rs`, `default_ssh_identity_path()`; for `node status`, `apprafter-core/src/context.rs`, `Context::from_cli_env()` and `Context::ssh_identity()` |
| `APPRAFTER_AGE_KEY` | Path to the age identity that encrypts the cached kubeconfig and Argo CD password inside the state file. AppRafter writes the key alone, one `AGE-SECRET-KEY-1…` line, and reads a file `age-keygen -o` wrote as well: lines that start with `#` and blank lines are skipped, and exactly one other line must be the key ([`apprafter::secrets::age_key_identity_count`](../operator-guide/troubleshooting.md#age-key-identity-count) otherwise). The file is created owner-only (mode 0600; on Windows, a DACL that admits only your account) when the first secret is cached, while no target caches anything yet (only the targets of the current config root, `APPRAFTER_CONFIG_DIR`, are checked); a command that only reads a cache never creates it. A lost key leaves every cache unreadable: [`apprafter::secrets::age_key_missing`](../operator-guide/troubleshooting.md#age-key-missing) says how to fetch them again under a new one. This default is **not** derived from `APPRAFTER_CONFIG_DIR` and does not go through `dirs::config_dir()` — it is built from the home directory (see `HOME`), so moving the config root leaves the key behind. On a target store that `apprafter lock on` has locked, the caches are encrypted to the store's own key, kept in its vault, and a command that would read this variable refuses while it is set ([`apprafter::secrets::override_refused`](../operator-guide/troubleshooting.md#override-refused)); the exception is `apprafter lock off`, which writes the caches back under the shared key at this path — created if absent — and names the path in its plan. A store with no cached secret has nothing to write back: `lock on` and `lock off` then neither read nor create a key at this path. | `$HOME/.config/apprafter/age.key` (`C:\Users\<name>\.config\apprafter\age.key` on Windows) | `apprafter-core/src/context.rs`, `Context::from_cli_env()` (through `cli-core/src/secrets.rs`, `age_key_path_from()`) |
| `HOME` | Not an AppRafter variable, but load-bearing: the `APPRAFTER_AGE_KEY` and `APPRAFTER_SSH_PRIVATE_KEY` defaults are built from the home directory `dirs::home_dir()` resolves, which is `$HOME` when it is set and non-empty. Unset or empty, `dirs` falls back to the account's home directory from the user database, so in a container with no `HOME` the defaults follow the account (`/root/.config/apprafter/age.key` for root). Only when that resolves to nothing as well do both fall back to the literal `/` — `/.config/apprafter/age.key` and `/.ssh/id_ed25519` — rather than an error. Set `HOME`, or set both variables explicitly. A `HOME` that is not valid UTF-8 is used as it is. On Windows `HOME` is not read at all, Git Bash's included: the home directory is the user's profile folder (`C:\Users\<name>`, what `%USERPROFILE%` names), so the defaults are `C:\Users\<name>\.config\apprafter\age.key` and `%USERPROFILE%\.ssh\id_ed25519`. | unset — `dirs` falls back to the account's home directory, then `/` | `cli-core/src/paths.rs`, `home_dir()`; `cli-providers/src/hetzner_cloud/kubeconfig.rs`, `default_ssh_identity_path()` |
| `XDG_RUNTIME_DIR` | Where `apprafter unlock` puts the socket of a terminal's unlock window: `$XDG_RUNTIME_DIR/apprafter/`, in a directory only you can open (mode 0700). Used on Linux and macOS when set to an absolute path. Unset on Linux, the target store's own `<root>/run/` is used; unset on macOS, `TMPDIR` is (below). `apprafter lock status` names the place when it is a fallback. A path too long for a Unix socket leaves the terminal with no window: every command then asks for the lock password itself. | unset — see the fallbacks | `apprafter-core/src/context.rs`, `holder_base_for()` |
| `WSL_INTEROP` | WSL sets this variable. Its presence, or a WSL or container marker on disk, adds a warning to account-password enrollment and slot reports: re-creating the environment may change its machine id. If it changes, use the recovery key or an enrolled lock password. The warning does not change which methods the CLI tries. | unset outside WSL | `platform-cli/src/os_slots.rs`, `OsSlots::from_env()`; `os-slots/src/machine.rs`, `detect_environment()` |
| `TMPDIR` | On macOS, where the unlock window's socket goes when `XDG_RUNTIME_DIR` is unset: `$TMPDIR/apprafter/`; unset too, the per-user temporary directory the system reports. On Linux and macOS it is also the system's temporary directory, where a command writes the short-lived files it hands to `kubectl`: the manifests it applies, and the copy of the kubeconfig that the cleanup after Ctrl-C uses. Each is your account's alone from its first byte (mode 0600; on Windows, where `TMP` names the directory, a DACL that admits only your account), as are the directories a backup stages its export in and a restore unpacks into (0700), whatever the directory itself lets other accounts do. | the system's per-user temporary directory on macOS; `/tmp` on Linux | `apprafter-core/src/context.rs`, `holder_base_for()`; `cli-core/src/paths.rs`, `darwin_user_temp_dir()`; `cli-core/src/owner_only.rs`, `temp_file()`, `temp_dir()` |
| `SSH_AUTH_SOCK` | Read by `apprafter lock status`, and by `apprafter doctor` on a locked store, to ask the ssh-agent there whether it holds the key `APPRAFTER_SSH_PRIVATE_KEY` names. The agent has two seconds to answer; past that the answer is "unknown". Unset on Windows, the OpenSSH agent service's pipe is asked. | unset — no agent is asked (Windows: the OpenSSH agent's pipe) | `platform-cli/src/limits_client.rs`, `ssh_agent_path()` |
| `TMUX` `STY` `ZELLIJ` `WEZTERM_PANE` `KITTY_LISTEN_ON` `WINDOWID` `XDG_SESSION_TYPE` `WAYLAND_DISPLAY` `DISPLAY` | Read by `apprafter lock status`, and by `apprafter doctor` on a locked store, to say what other programs running as you can do in this terminal: a set, non-empty multiplexer variable means programs can type into it; the display variables tell an X11 session from Wayland and Xwayland, and a `WINDOWID` an X server could have issued hints that the terminal is an X client. They change no behaviour. | unset | `platform-cli/src/limits_client.rs`, `cli_limit_client()`; `apprafter-core/src/lock/limits.rs`, `display_kind()` |
| `XDG_CACHE_HOME` | Feeds `dirs::cache_dir()`, which holds only the once-per-6h "newer CLI available" check cache (`<cache>/apprafter/version-check.json`). No AppRafter override exists. | unset — `dirs` falls back to `~/.cache`; if it resolves to nothing at all, the cache lands in the current directory | `platform-cli/src/commands/version_check.rs`, `cache_path()` |

## Provisioning

| Variable | What it does | Default | Read at |
| --- | --- | --- | --- |
| `APPRAFTER_SERVER_TYPE` | Server-type SKU (e.g. `cx22`) for non-interactive provisioning. **Lowest** rung of the chain: `--server-type` flag → the manifest's `spec.nodes[0].type` → saved state → target preference → this variable. There is no built-in default below it — a provision with no rung set fails with `apprafter::provider::server_type_not_selected`. An empty value counts as unset. | unset | `platform-cli/src/commands/apply.rs`, `env_server_type()` |
| `APPRAFTER_MANIFEST` | Path to an `Infrastructure.cue` manifest whose values overlay `apply`'s built-in defaults (region, node kind, network ranges). Resolved **relative to the current directory**, not to the state file. | unset — `apply` uses its built-in defaults | `platform-cli/src/commands/apply.rs`, `run()` |
| `APPRAFTER_HCLOUD_BASE_URL` | Hetzner Cloud API base URL. Exists so integration tests can point the CLI at a local `mockito` server; it is not a production knob. | the upstream Hetzner Cloud API | `platform-cli/src/commands/hcloud.rs`, `hcloud_base_url()`; `apprafter-core/src/context.rs`, `Context::from_cli_env()` |

## Backup and restore credentials

These are read only by the backup and restore verbs. They are **not**
clap `env` declarations — the generated pages mention them inside the
help text of `--passphrase` and `--credential-file`, which is why they
do not appear there as `Env:` rows. The full workflow is in
[Back up a cluster](../operator-guide/backup-restore.md).

| Variable | What it does | Default | Read at |
| --- | --- | --- | --- |
| `RESTIC_PASSWORD` | The restic repository passphrase. Two independent uses: (1) fallback for `--passphrase` on [`backup create`](cli/backup.md#apprafter-backup-create), [`backup list`](cli/backup.md#apprafter-backup-list) and [`restore`](cli/restore.md) against a local repo — flag first, then this variable, then an interactive prompt on a TTY; (2) a **required** key of the operator credential set below. | unset — prompted for on a TTY, an error otherwise | `platform-cli/src/commands/backup.rs`, `run_backup()` / `run_backup_list()`; `platform-cli/src/commands/restore.rs`, `run_restore()` |
| `S3_ACCESS_KEY_ID` `S3_SECRET_ACCESS_KEY` `S3_REGION` | Operator-side S3 credentials for a remote (`s3:`/`b2:`/`gs:`/`azure:`) restic repo, used by [`backup check`](cli/backup.md#apprafter-backup-check), [`backup prune`](cli/backup.md#apprafter-backup-prune), [`backup unlock`](cli/backup.md#apprafter-backup-unlock) and [`restore`](cli/restore.md). Consulted only when `--credential-file` is absent; the file, when given, wins outright. `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY` and `RESTIC_PASSWORD` are required, `S3_REGION` optional. These creds are read locally and never from the cluster. | unset | `platform-cli/src/commands/backup.rs`, `resolve_operator_s3_creds()` |
| `AWS_ACCESS_KEY_ID` `AWS_SECRET_ACCESS_KEY` `AWS_DEFAULT_REGION` | Accepted **aliases** for the three `S3_*` names above, normalised to the canonical `S3_*` form on read. If both a canonical name and its alias are set, the canonical one wins. | unset | `platform-cli/src/commands/backup.rs`, `normalize_s3_creds()` |

[`backup enable`](cli/backup.md#apprafter-backup-enable) is the
exception: it takes credentials from `--credential-file` or from an
existing in-cluster Secret named by `--credential`, and does **not**
fall back to the environment.

## Tooling, output and diagnostics

| Variable | What it does | Default | Read at |
| --- | --- | --- | --- |
| `CUE_BIN` | Path to the `cue` binary the CLI shells out to. Used by [`app validate`](cli/app.md#apprafter-app-validate) and by the manifest parse inside [`app add`](cli/app.md#apprafter-app-add), and by the `Infrastructure.cue` parse that `APPRAFTER_MANIFEST` triggers. For a custom or non-`PATH` install. | `cue`, resolved through `PATH` | `cli-core/src/cue.rs`, `cue_bin()`; `platform-cli/src/commands/app_validate.rs`, `cue_bin()`; `apprafter-core/src/context.rs`, `Context::from_cli_env()` |
| `RUST_LOG` | `tracing-subscriber` filter directive. Logs go to **stderr**, so raising the level does not corrupt a piped `apprafter kubeconfig` or `argocd-password`. `RUST_LOG=apprafter=debug` is the useful setting; it is what surfaces why the version-check banner stayed quiet, for example. | `warn,apprafter=info,cli_core=info,cli_state=info,cli_providers=info` | `cli-core/src/logging.rs`, `init()` |
| `NO_COLOR` | Any value **except `0`** (see [no-color.org](https://no-color.org/)) drops the ANSI escapes from every styled string — `doctor` check rows, `up` phase markers, and the styled output of `target`, `target domain` and `target firewall` — plus miette's rendered errors. `NO_COLOR=0` is treated as unset. Colour is dropped automatically when the stream is not a terminal, so a plain pipe needs no opt-out. | unset — colour when the stream is a terminal | `cli-core/src/style.rs` (via `owo-colors`' `supports-colors` feature → the `supports-color` crate), and miette |
| `FORCE_COLOR` `CLICOLOR_FORCE` | Force colour **on** even when the stream is a pipe — what you want feeding a colour-aware pager or CI log viewer. `FORCE_COLOR` takes `true` or empty for basic colour, `false` to disable, or `1`/`2`/`3` for a colour depth; `CLICOLOR_FORCE` is consulted only if `FORCE_COLOR` is unset and treats any value except `0` as force-on. Both are checked **before** `NO_COLOR` and therefore beat it. | unset — colour follows terminal detection | the `supports-color` crate, behind `cli-core/src/style.rs` |
| `CLICOLOR` | Any value except `0` counts as evidence the terminal supports colour. It contributes to detection only — unlike `CLICOLOR_FORCE` it does not override a pipe. | unset | the `supports-color` crate, behind `cli-core/src/style.rs` |
| `RUST_BACKTRACE` | **No effect on `apprafter`'s rendered diagnostics.** The miette handler in `run()` sets terminal links, unicode, context lines and the cause chain, and never enables a backtrace; `miette::set_panic_hook()` is not called and `CliError` captures no backtrace. `apprafter target show <missing>` renders byte-identically with the variable unset, `=1` and `=full`. It still reaches the standard library's panic hook, so it would add a trace if the CLI ever panicked — but a panic is a bug, not an operator-facing surface. Listed here only because the source comment claims otherwise. | not applicable | nothing reads it; the intent is described but unimplemented at `platform-cli/src/lib.rs`, `run()` |
| `USER` | Stamped as the `addedBy` attribution on [`target domain add`](cli/target.md#apprafter-target-domain-add) when `--added-by` is omitted. Falls back to the literal `unknown`. | unset — recorded as `unknown` | `platform-cli/src/commands/target_domain.rs`, `resolve_added_by()` |

## Declared through clap

These four are flag fallbacks. They are also documented on the
generated pages, in the flag table of the flag that owns them, as
`Env: <NAME>` — that is the authoritative place, because it is
projected from the parser.

| Variable | Owning flag | Notes |
| --- | --- | --- |
| `HCLOUD_TOKEN` | [`target add --token`](cli/target.md#apprafter-target-add) | Also read directly, one rung below an explicit `--token`, by the credential chain every Hetzner-touching command uses (`apply`, `destroy`, `import`, `kubeconfig`, `node prep`, `target machine`, `target firewall`) — so it **wins over the token saved in the target store**. Declared `hide_env_values`, so clap never prints the value in help. On a target store that `apprafter lock on` has locked it is refused, before anything is asked ([`apprafter::secrets::override_refused`](../operator-guide/troubleshooting.md#override-refused)): a locked store uses only the tokens in its vault. `target add --token` still takes it as the token to store, except `target add --renew` at a terminal without `--no-interactive`, which asks for the new token instead. |
| `APPRAFTER_SSH_PUBLIC_KEY_PATH` | [`target add --ssh-key`](cli/target.md#apprafter-target-add) | A **path**; the CLI reads the file's body. Contrast `APPRAFTER_SSH_PUBLIC_KEY` above, which carries the body itself. Also prefills the interactive wizard, which labels the source so you can see where the value came from. |
| `APPRAFTER_NO_PING` | `--no-ping` on [`whoami`](cli/whoami.md), [`doctor`](cli/doctor.md), [`target add`](cli/target.md#apprafter-target-add) and [`target machine`](cli/target.md#apprafter-target-machine) | Skips the Hetzner API validation ping; on `doctor` it also skips the check that connects to the node's SSH port. Parsed by clap's `BoolishValueParser`, so the value must be one of `y` `yes` `t` `true` `on` `1` (enable) or `n` `no` `f` `false` `off` `0` (disable), case-insensitive. Any other value — including the empty string — is a parse **error**, not a silent no-op. |
| `APPRAFTER_REPO_TOKEN` | `--token` on [`repo creds add`](cli/repo.md#apprafter-repo-creds-add) and [`repo creds rotate`](cli/repo.md#apprafter-repo-creds-rotate) | Git-provider PAT for a private repo. Declared `hide_env_values`. Without it and without the flag, an interactive shell prompts with masked entry; a non-interactive one errors. |

## AppRafter Desktop

AppRafter Desktop (`desktop/`, not yet released) reads its environment
through an allow-list: the names below (on Linux, with the three display
variables and the restart mark the last row names), and nothing else
however it is set. A desktop started from a terminal therefore does not
pick up that terminal's `HCLOUD_TOKEN`, `APPRAFTER_AGE_KEY` or any other
variable on this page, so every cluster tab works with the targets it
was given. Paths in this table are relative to the repository root.

| Variable | What it does | Default | Read at |
| --- | --- | --- | --- |
| `APPRAFTER_CONFIG_DIR` | The target store root, exactly as for the CLI (see [Target store and credentials](#target-store-and-credentials)), so the app and the CLI open the same targets. | as for the CLI | `desktop/src-tauri/src/env.rs`, `AllowListEnv::from_process()` |
| `APPRAFTER_DESKTOP_DATA_DIR` | Moves the app's own files — its settings, its logs (under `logs/`) and, on Linux and Windows, the webview's storage — to this directory, for test runs and scripted launches. It also gives the app a separate single-instance lock, so such a run never brings an already running app to the front. On macOS 14 and later the window gets a webview store of its own for the directory; on macOS 13 the webview keeps the default store. Set but empty, or not valid Unicode, the app refuses to start rather than fall back on its default directory. | the operating system's application-data directory for the app | `desktop/src-tauri/src/env.rs`, `data_dir_override()` |
| `PATH` | Linux and Windows: the search path for the tools the app runs (`kubectl`, `helm`, `restic`, `git`, `ssh`, `cue`), and the `PATH` they get. macOS does not read it: the app asks the account's login shell, started interactive so it reads the same startup files as a Terminal window (`.zshrc` included), for its `PATH` (five-second limit) and falls back to `/usr/bin:/bin:/usr/sbin:/sbin`. It asks in the background as the app starts, so the window never waits for it; the first lookup of a tool waits for the answer, at most six seconds from the start. | the inherited `PATH` | `desktop/src-tauri/src/env.rs`, `tool_search_path()` |
| `SSH_AUTH_SOCK` | The ssh-agent the app asks, with a two-second limit, whether it holds the SSH key that reaches your nodes, so that the Security page and Doctor can say whether that key is usable. The app only lists the agent's keys; it never asks the agent to sign anything. On Windows, when the variable is unset, the app asks the OpenSSH agent service instead. | unset: on Windows the OpenSSH agent service; elsewhere no agent is asked | `desktop/src-tauri/src/env.rs`, `ssh_agent()` |
| `APPRAFTER_HCLOUD_BASE_URL` | Test builds only (the `test-build` cargo feature): the Hetzner Cloud API base URL, accepted only as a loopback `http://` URL. A release build ignores it. | the upstream Hetzner Cloud API | `desktop/src-tauri/src/env.rs`, `desktop_context()` |
| `APPRAFTER_DESKTOP_TEST_PASSWORD` | Test builds only: the password a test build's stand-in for the system's authentication accepts in the lock screen's password field. A release build ignores it. | unset — no password field in a test build | `desktop/src-tauri/src/auth.rs`, `choice()` |
| `APPRAFTER_SANDBOX` | Directories separated as in `PATH`. Debug and `test-build` desktop binaries allow live cluster reads, node inspection and notification checks only when the target store resolves inside one of these directories. Builds with `test-build` also restrict their fast test-only key derivation to stores inside these directories. An ordinary release build ignores this variable. | unset: live reads and notification checks are off in debug and `test-build` binaries; a `test-build` also refuses to protect secrets with a lock password | `desktop/src-tauri/src/env.rs` (`live_read_permission`, `desktop_context`), `desktop/src-tauri/src/native_fence.rs` |
| `WEBKIT_DISABLE_DMABUF_RENDERER` | Linux only. WebKitGTK's own switch for its DMA-BUF renderer: any value but `0` turns the renderer off, and `0` keeps it on. When the NVIDIA kernel driver is loaded and GTK opens a Wayland display, where that renderer closes the window with a Wayland protocol error (`Error 71`), the app restarts itself once at start, before anything else, with it set to `1` and with `APPRAFTER_DESKTOP_DMABUF_RESTARTED` set to its process ID to mark the restart, and logs that it did. The app reads the mark too, and it counts only in the process whose ID it names: the restarted app itself. A value you set yourself, `0` included, is left as it is. Programs the app starts after the restart, such as a browser that opening a link starts, inherit `WEBKIT_DISABLE_DMABUF_RENDERER=1`, so a WebKitGTK program among them runs with the renderer off too, and an AppRafter started from one of them takes the inherited `1` as a value you set. Started through the dynamic loader (`/lib64/ld-linux-x86-64.so.2 apprafter-desktop`), the app cannot restart itself, and its log warns you to set the variable yourself. To tell whether GTK opens a Wayland display, the app reads `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE` and `GDK_BACKEND`, for this alone. | unset: WebKitGTK decides. On Linux with the NVIDIA driver under Wayland, `1` | `desktop/src-tauri/src/env.rs`, `GraphicsFacts::from_process()`, `restart_with_dmabuf_renderer_off()` |

## Not read: `KUBECONFIG`

`apprafter` does **not** read `KUBECONFIG`. Every cluster-touching
command decrypts the kubeconfig cached in the active target's
`state.json` (see the layout above), writes it to a temporary file,
and sets `KUBECONFIG` on the `kubectl` /
`helm` subprocesses it spawns. Exporting `KUBECONFIG` in your shell
therefore changes nothing about which cluster `apprafter` talks to —
switch clusters with `apprafter target use <name>`, and pipe the
kubeconfig out with `apprafter kubeconfig` when you want `kubectl`
itself pointed somewhere.

## Not product surface

These exist in the source and are deliberately **not** supported
knobs. They drive the end-to-end harness, may change or disappear in
any release, and none is covered by a compatibility promise. They are
listed here so that finding one in the source does not read as an
undocumented feature.

| Variable | Why it exists |
| --- | --- |
| `APPRAFTER_SKIP_NODE_SWAP` | Forces swap ineligible (any value, including empty) so the end-to-end harness can provision a deliberately cushionless node and exercise the `node prep` retrofit path. Intentionally absent from `--help`. |
| `APPRAFTER_NODE_SWAP_FORCE_INVALID_DROPIN` | Makes `node prep` write a deliberately malformed systemd drop-in, so the harness can assert the failure path. |
| `APPRAFTER_CILIUM_IPV4_ONLY` | Disables Cilium IPv6 during bootstrap. For the k3d e2e, whose ULA IPv6 does not route; production Tier 1 is dual-stack per [ADR 0017](../adr/0017-ipv6-dual-stack.md). |
| `APPRAFTER_BOOTSTRAP_SKIP_CILIUM` | Leaves the cluster's existing CNI alone during bootstrap. k3d-e2e only. |
| `APPRAFTER_HCLOUD_E2E`, `APPRAFTER_K8S_SMOKE`, `APPRAFTER_E2E_*` | Gates for `#[ignore]`d integration tests and for `e2e/*.sh`. Read by the test harness, never by the shipped binary. |
| `APPRAFTER_SANDBOX` | A list of existing absolute directories, separated as in `PATH`. When set, the CLI refuses paths outside those roots instead of relocating them: the store, `store.yaml`, vault, home (Linux/macOS), SSH identity, runtime and unlock socket directories. It also checks the shared age-key path for all `lock` commands and for stores in files or with unknown state. Invalid roots produce `apprafter::sandbox::bad_root`; a path outside them produces `apprafter::sandbox::escape`. The CLI also avoids checking a real account password or reading its change time or machine id, except for designated test accounts. When that check is unavailable, `apprafter lock on` offers a separate lock password and the CLI reports account-password slots as unchecked. See `platform-cli/src/sandbox.rs` (`enforce`) and `os-slots/src/fence.rs` (`admit`). |
| `APPRAFTER_TEST_OS_SLOTS` | Path to a script supplying test account and machine facts. Only binaries built with the `test-os-slots` development feature read it; shipped binaries ignore it. See `platform-cli/src/os_slots.rs` (`OsSlots::from_env`). |
| `APPRAFTER_LIBPAM` | **Build-time only.** A Linux build may record a path to the PAM library to try before the usual `libpam.so.0`. Setting it when running the CLI has no effect. Without a usable library, `apprafter lock on` offers a separate lock password. See `os-slots/src/pam.rs`. |

The `APPRAFTER_BACKUP_*` variables are also not CLI surface: they
configure the separate in-cluster `apprafter-backup` runner through its
CronJob's container environment, which the platform-stack chart writes.

## See also

- [CLI reference](cli/index.md) — every command, flag and default.
- [The target store on disk](../how-it-works/the-target-store.md) — the on-disk
  layout and the full credential-resolution chain these variables
  slot into.
- [Back up a cluster](../operator-guide/backup-restore.md) — where the
  restic and S3 credentials are used end to end.
- [Troubleshooting](../operator-guide/troubleshooting.md) — the
  diagnostic-code catalogue.
