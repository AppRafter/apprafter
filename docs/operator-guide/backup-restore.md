---
description: "Backing a cluster up: a copy on your own machine, a scheduled copy off-site in S3, what each captures, and the retention and integrity work that keeps a repository trustworthy."
---

# Back up a cluster

Two questions, and the whole page is ordered by them: *how do I get a copy on
my own machine*, and *how do I get one off-site, automatically*. Everything
after those two sections is detail you come back for.

Replaying a backup is [Restore from a backup](restore.md). Moving a healthy
cluster onto different hardware is [Moving to a bigger
machine](moving-to-a-bigger-machine.md) — it uses a backup, but it is a planned
operation with its own sequence.

AppRafter's engine is [restic](https://restic.net/), pulled from the operator's
machine. [Velero](https://velero.io/) was evaluated and rejected: it requires
an object-storage bucket as its backup location, which forces a purchase into
the default path, and AppRafter's default is a zero-bucket local pull. The
design rationale, and the order a restore replays this in, are
[How a restore replays a backup](../how-it-works/how-a-restore-works.md).

## Back up to your own machine

```sh
apprafter backup create
apprafter backup list
```

That is the whole of it. The repository lands at `<config>/backups/<target>`
under the AppRafter config root; `--repo <path>` puts it elsewhere.
`backup list` (alias `ls`) prints each snapshot's short id, timestamp, cluster
and tag — the tag is `<cluster-uid>-<created-at>`, so it identifies the source
cluster and the moment, never a single namespace.

The dumps run in short-lived helper pods in the cluster. Ctrl-C (or SIGTERM)
stops the command and deletes the helper pods it created — only those — within
fifteen seconds, then exits with status 130 (143 for SIGTERM). A second Ctrl-C
exits at once instead; a helper pod left that way is replaced by the next
backup that needs it. `apprafter export` and `apprafter restore` behave the
same way.

Start `backup create` when no scheduled backup is running —
`apprafter backup status` shows one that is. Two runs that need the same
helper pod at the same time do not both finish, and while an upgrade is under
way, with the CLI and the cluster's backup runner on different versions, both
fail.

## What is in a backup

```sh
apprafter backup show                 # the latest snapshot
apprafter backup show <snapshot-id>
```

`show` answers the question a snapshot id and a timestamp cannot: what the
run actually captured. It prints the source cluster, the platform-stack
version it ran, the snapshot's size, the namespaces in scope, and a count of
the captured resources by kind — with `ResourceClaim` broken down by backend,
because "3 claims" does not tell you which databases are in there.

The numbers come from the `manifest.json` the backup itself carries, so they
describe the snapshot rather than the cluster it was taken from. That is the
distinction that matters when you are deciding whether a backup from three
weeks ago still covers what you have now.

```sh
apprafter backup list --details
```

adds size and per-snapshot counts to the listing, so two runs can be compared
down the columns and the row where a count moves is the run where something
entered or left the cluster. It costs three restic calls per snapshot, which
is why it is not the default. A snapshot whose manifest cannot be read still
gets a row, with dashes rather than zeroes — "unknown" and "none" are
different answers.

**`backup list` follows the cluster.** Once off-site backup is enabled, a bare
`backup list` shows what the *schedule* stored, because those are the cluster's
backups; `--local` shows this machine's repository instead, and `--repo` names
one directly. The heading above the table always says which repository you are
looking at. With no cluster reachable — the disaster-recovery case — it falls
back to the local repository rather than failing.

**It also shows only *this* cluster's snapshots.** A repository can hold more
than one cluster's, and the listing says so at the bottom when it withheld any:

```sh
apprafter backup list --all-clusters
```

shows every snapshot with the cluster each belongs to, and names the cluster
identities the repository holds under the table. That is how you find the id of
another cluster's run when you genuinely want it — `restore --snapshot <id>`
takes it from there — and how you read off the UID that `backup prune
--cluster-uid` needs when a cluster is gone. Rows marked `(legacy)` were written
before snapshots carried a cluster identity and are being treated as this
cluster's by assumption; with no cluster reachable, nothing can be narrowed and
everything is listed. [Which snapshots are
yours](../how-it-works/backup-retention-and-checks.md#which-snapshots-are-yours)
is the mechanism.

`apprafter backup show` with no snapshot named follows the same rule: it shows
**this** cluster's latest run, not the repository's. It is read-only, but it is
what you read before deciding what to restore, so it has to be looking at the
snapshot a restore would replay.

For both, the latest run is the latest **complete** one. A sequential backup
writes the snapshot that carries `manifest.json` last, so a run stopped between
its claims (a Ctrl-C, a killed process, a Job's deadline) holds claim snapshots
and no manifest; a run still being written looks the same. `backup show` and a
`restore` without `--snapshot` pass over such a run, name it above their output,
and use the newest run that finished.

```text
apprafter backup create [--repo <path>] [--passphrase <value>] \
                        [--namespace <ns> ...] [--select] \
                        [--staging-mode monolithic|sequential]
```

`--namespace` / `--select` narrow the scope the same way `export` does.
`--staging-mode` controls disk space versus cross-claim time skew: the default
`monolithic` stages every claim's dump at once and writes one snapshot, while
`sequential` stages, uploads and deletes one claim at a time so only the largest
claim has to fit on disk. See [Staging modes: monolithic vs
sequential](#staging-modes) for disk requirements, consistency guarantees, and
what happens when a run runs out of staging room.

### The passphrase is mandatory

The repository contains **decrypted** secrets, so it must be encrypted.
`backup create` resolves the passphrase from `--passphrase`, then
`RESTIC_PASSWORD`, then a masked prompt on an interactive terminal. An empty or
absent passphrase is rejected — the command will not silently produce a
repository encrypted with an empty key.

**The passphrase is yours to keep.** AppRafter does not store it. Lose it and
the backup is unrecoverable. The same goes for the S3 credentials below.

### The passphrase also protects the repository's own credentials

The secret sweep captures every sealed secret in the cluster, `apprafter-system`
included, and stages each one decoded — so the backup's own S3 keys and
`RESTIC_PASSWORD` sit in the snapshot's file tree like any other secret. That
tree is inside a restic repository, so nothing is lying in the open and
[re-enabling a restored schedule](restore.md) is the feature it pays for. What
it does mean is that the passphrase is the whole boundary. Three consequences
worth acting on:

- **Hand the passphrase only to people you would trust with write and delete on
  that bucket.** Anyone who can open a snapshot to restore from it can also read
  the S3 credentials inside it, and keep them.
- **Scope the S3 credential to the one bucket.** Then what is inside a snapshot
  reaches no further than the repository it came from. [Backup
  maintenance](backup-maintenance.md) narrows it further still: the credential
  the *cluster* holds need not carry delete rights at all — nothing in the
  cluster can then erase a snapshot, and pruning runs from your machine.
- **Rotating the S3 credential does not remove it from the snapshots already
  taken.** They still hold the old keys, readable with the same passphrase — so
  a rotation stops the old keys working, and re-keying the repository with stock
  restic (`restic key add`, then `restic key remove` the old one) is what makes
  the existing snapshots unreadable to whoever held the old passphrase. Doing
  only one of the two leaves the other half open.

## Back up off-site, on a schedule

One command seals the credentials into the cluster and turns the scheduled
backup on. There is no separate `apprafter secret seal` step:

```sh
apprafter backup enable \
    --bucket <bucket-name> \
    --endpoint <s3-host> \
    --prefix <path/inside/bucket> \
    --credential-file ./s3.env \
    --i-have-saved-credentials
```

`--bucket` takes a **bare name** and the CLI builds the
`s3:https://<endpoint>/<bucket>/<prefix>` repository URL from it. Pass a full
restic URL in `--bucket` instead — and omit `--endpoint`/`--prefix` — when the
backend is not S3 (`b2:`, a local path, …).

The full surface, all optional beyond the four above:

```text
apprafter backup enable --bucket <name> --endpoint <host> [--prefix <path>] \
                        --credential-file <dotenv> [--credential <secret-name>] \
                        [--cluster-name <name>] \
                        [--at 03:00] [--timezone Europe/Berlin] \
                        [--staging-mode monolithic|sequential] \
                        [--enforce check|cluster|operator] \
                        [--keep-daily N] [--keep-weekly N] [--keep-monthly N] \
                        [--check off|06:00] [--failure-webhook <url>] \
                        --i-have-saved-credentials
```

Exactly one credential input is required: `--credential-file <dotenv>` for a
fresh setup (parsed, probed, then auto-sealed as a `SealedSecret` in
`apprafter-system`, named by `--credential`, default `apprafter-backup-s3`), or
`--credential <name>` when the Secret already exists.

`--cluster-name` is the name this cluster's snapshots are listed under, and it
defaults to the target name, so most setups never pass it. It matters when two
clusters share one repository: the listing is read by that name. Change it later
with `apprafter backup set cluster-name <name>` — it is a label, and snapshots
are attributed by the cluster's own identity rather than by it.

### The credential file

Create a plain `KEY=VALUE` dotenv file. The canonical key names are
S3-vendor-neutral; the `AWS_*` forms are accepted as aliases:

```dotenv
# Canonical form (preferred)
S3_ACCESS_KEY_ID=your-access-key
S3_SECRET_ACCESS_KEY=your-secret-key
RESTIC_PASSWORD=your-restic-passphrase
S3_REGION=eu-central-1       # optional — many S3-compatible stores don't need it

# AWS_* aliases are also accepted — they are restic's own env names, and
# work against any S3-compatible store:
# AWS_ACCESS_KEY_ID     → same as S3_ACCESS_KEY_ID
# AWS_SECRET_ACCESS_KEY → same as S3_SECRET_ACCESS_KEY
# AWS_DEFAULT_REGION    → same as S3_REGION
```

Values are taken exactly as written, so surrounding quotes or a trailing space
become part of the secret — a store that rejects a key you know is good is
usually reporting one of those.

Required keys: `S3_ACCESS_KEY_ID` (or alias), `S3_SECRET_ACCESS_KEY` (or
alias), `RESTIC_PASSWORD`. `S3_REGION` is optional. When both the canonical and
alias form of a key appear, the canonical form wins. The CLI normalises aliases
to canonical names before sealing — the in-cluster Secret always holds the `S3_*`
keys regardless of what the dotenv file used.

The credential Secret is a **platform** secret and must live in
`apprafter-system` — `--credential-file` seals it there for you. If you seal by
hand, leave `apprafter secret seal` at its default namespace, and read
[Secrets](secrets.md) on what re-sealing replaces.

### The preflight, in order

`enable` does not blindly patch the CR. It runs a fail-closed preflight, and
stops at the first failure:

1. **Credential source resolved** — from `--credential-file` (parsed, normalised
   to canonical `S3_*` keys) or from the live cluster Secret named by
   `--credential`. Missing or empty required keys produce an error that names
   the specific missing key(s) and explains both input paths.
2. **restic version** — the operator's system `restic` must be **≥ 0.14** (repo
   format v2). Not on `PATH` is an error; a confidently-lower version is an
   error.
3. **Repo reachability** — `restic cat config` against `--bucket` (an existing
   repo) or, if that fails on an empty bucket, `restic init`. This validates the
   endpoint, credentials, and passphrase **now**, and it means a typo in
   `--bucket` can't silently create a second empty repo. The runner **never**
   auto-inits at run time — an unreadable repo is an honest failure that points
   back at `backup enable`.
4. **Auto-seal** (only when `--credential-file` is given) — the CLI seals the
   canonical `S3_*` credential map into `apprafter-system` as a `SealedSecret`.
5. **DR confirmation** — `--i-have-saved-credentials` (or an interactive
   confirm; non-interactive without the flag is an error). This makes the
   operator-owns-the-keys rule *material*: you physically cannot enable without
   asserting that the passphrase and S3 credentials are saved outside the
   cluster.

Only after all of these pass does `enable` **merge-patch**
`PlatformStack.spec.backup`.

### When the preflight rejects the repository

Step 3 is the one that fails in the field. The error names the obstacle and
what to do about it; two of the shapes are worth knowing in advance, because
the second one causes the first.

**"repository already contains keys."** The location holds restic key files
but no repository config. `restic init` writes the master key before it writes
the config, so an init that dies in between leaves exactly this — and restic
refuses to init over existing keys, so the location is now wedged and every
later `enable` fails the same way. Two ways out: delete the `keys/` prefix
under the repository path and re-run, or point `--prefix` at a fresh path
inside the same bucket and leave the old objects where they are.

One caveat. If the location also holds `data/` and `snapshots/`, this is not
an interrupted init but a repository that lost its config. Those snapshots
cannot be read without it, and deleting the keys will not bring them back.

**"Access Denied" on a write.** The store accepted the credentials and refused
the write, which is a permission problem rather than a wrong key or a wrong
passphrase. restic needs read, write **and** delete across the whole
repository prefix: it creates `config`, `keys/`, `data/`, `index/` and
`snapshots/`, and removes objects again when a backup is pruned. Check what
the access key is granted and whether a bucket policy narrows it.

The error also says whether that run left a key file behind, and it is not
guessing: restic names the object it was saving, and `config` is written after
the master key. A failure on `config` means the key is already stored and has
to be cleared before retrying; a failure on the key itself means the location
is untouched.

When the refusal names `config` specifically, the store may be taking writes
under a path while refusing them at the root of the bucket. `--prefix <path>`
puts the whole repository one level down and gets past it. That is a fine
permanent arrangement rather than a workaround — a prefix per cluster is a
common way to share one bucket.

A prefix per cluster is no longer *required* for correctness, though: two
clusters writing to one restic repository are told apart by their own
identities, so neither can restore or prune the other's snapshots ([which
snapshots are
yours](../how-it-works/backup-retention-and-checks.md#which-snapshots-are-yours)).
Separate prefixes still give you separate repositories, which means separate
deduplication, separate locks and a separate `restic check` — reasons to keep
doing it, none of them about safety.

> **GitOps advisory.** If `PlatformStack.spec.backup` is git-managed via Argo CD,
> the next sync will overwrite an imperative patch — set the backup block in
> your **infra repo** for a durable change. The CLI prints this reminder after
> a successful `enable`.

### Defaults, and the time of day

Defaults when a flag is omitted: `--at` `03:00` (nightly), `--check` three
hours later on Sunday, `--staging-mode` `monolithic`
([staging modes](#staging-modes)), `--enforce` `check` (the
weekly check prunes, as far as the cluster's key may delete — [who
prunes](backup-maintenance.md#who-prunes-and-what-the-clusters-key-may-delete)),
retention `--keep-daily 7 --keep-weekly 4 --keep-monthly 6`.

**`--timezone` defaults to the machine you run the command on.** A time of day
without a zone is not a time: `03:00` means three in the morning where you are,
and the CLI records which zone that was so the schedule keeps meaning it. If it
cannot determine your zone it says so and asks — it will not quietly pick UTC.
Pass `--timezone UTC` if that is what you want.

`apprafter backup status` prints the schedule back as a time in the same zone,
so what you read is what you set.

One night a year, in a zone that observes summer time, an `--at` inside the
skipped hour means that night's backup does not run and the next one does —
choosing a time outside 01:00–03:00 avoids it in most European and North
American zones.

### Staging modes: monolithic vs sequential {#staging-modes}

`spec.backup.stagingMode` (and `--staging-mode` on `apprafter backup create` and
`apprafter backup enable`) chooses whether a run stages all claims together or
one claim at a time:

| Property | `monolithic` (default) | `sequential` |
| --- | --- | --- |
| **Peak staging space** | Sum of **all** claims' dumps + restic cache and temp packs | **Largest single** claim's dump + restic cache and temp packs |
| **Snapshots per run** | 1 snapshot holding dumps, CRs, secrets and `manifest.json` | 1 snapshot per claim + 1 final commit snapshot (`crs/`, `secrets/`, `manifest.json`) sharing one run tag |
| **Single-claim consistency** | Identical (`pg_dump -Fc` snapshot per DB; same volume, Dragonfly and JetStream extractors) | Identical |
| **Cross-claim time skew** | Smaller (claims are dumped back-to-back before uploading) | Wider (claim B starts only after claim A finishes uploading to S3) |
| **Run-level atomicity** | All-or-nothing (nothing uploaded until every dump finishes) | Commit-point atomic (`manifest.json` snapshot is written last) |
| **Restore and retention** | Auto-detected; single-snapshot run | Auto-detected; kept or dropped as a whole run tag |

**Staging disk space.** Scheduled runs stage inside an `emptyDir` mounted at
`/staging` on the node's disk, capped at `spec.backup.stagingSizeLimit` (`10Gi`
by default). Local `apprafter backup create` runs use a local staging directory
on your workstation.

- In `monolithic` mode, `/staging` must hold the **sum of every claim's dump
  plus restic's cache and temporary pack files** at the same time.
- In `sequential` mode, the runner extracts one claim into `claim-<n>`, uploads
  it to the repository under the run's shared tag, and deletes `claim-<n>`
  before starting the next claim. After the last claim, it writes CRs, secrets,
  imported certificates and `manifest.json` into `commit` and uploads that final
  snapshot. Peak staging disk is only the **largest single claim's dump plus
  restic's cache and temporary pack files** (the final `commit` directory is
  tiny compared to database or volume dumps).
- The weekly check/prune Job mounts a `/staging` volume with the same
  `spec.backup.stagingSizeLimit`, but it stages no claim dumps — it holds only
  restic's cache (repository index and trees) and the pack files a prune
  rewrites. Switching to `sequential` does **not** reduce staging usage for the
  check/prune Job; only raising `spec.backup.stagingSizeLimit` does.

**Data consistency and run atomicity.**

- **Within a single claim:** consistency is identical in both modes. Each
  PostgreSQL database gets one consistent `pg_dump -Fc` transaction snapshot,
  and volume, persistent Dragonfly and JetStream claims use the same extractors.
- **Run-level atomicity:** neither mode produces a partial backup that
  `apprafter restore` can mistake for complete. `monolithic` uploads nothing
  until every dump finishes. `sequential` writes `manifest.json` in the final
  commit snapshot last: a run interrupted before that point has no commit
  snapshot, so `apprafter backup show` and `apprafter restore` skip it and keep
  using the newest complete run. Retention removes those orphan claim snapshots
  once the unfinished-run grace window
  (`max(spec.backup.activeDeadlineSeconds, 6h) + 1h`) passes
  ([What retention counts](../how-it-works/backup-retention-and-checks.md#what-retention-counts)).
- **Across multiple claims:** neither mode takes a single cluster-wide instant
  snapshot — even `monolithic` dumps claims one after another. `sequential`
  widens the gap between claim A and claim B by the time restic takes to upload
  claim A to S3. Prefer `monolithic` (raising `spec.backup.stagingSizeLimit` if
  needed) when separate claims hold tightly coupled cross-references without
  application-level reconciliation; use `sequential` when claims are independent
  or tolerate minutes of skew between separate stores.
- **Retention caution:** because a `sequential` run is a multi-snapshot set tied
  by one run tag, never run raw `restic forget --keep-*` directly against the
  repository — it can drop claim snapshots while leaving the commit snapshot
  behind. Always let platform retention or `apprafter backup prune` manage
  rotation ([Backup retention, integrity and credentials](backup-maintenance.md)).

**Switching modes.** Change an existing schedule with
`apprafter backup set staging-mode sequential` (or pass `monolithic` to switch
back). `apprafter restore` auto-detects both formats in the same repository, so
switching modes does not invalidate existing backups. See [The staging volume
outgrew its limit](#staging-over-limit) if a run hits `stagingSizeLimit`.

### The first backup runs immediately

`enable` does not leave you waiting until 03:00 to find out whether any of this
works. Once the platform chart has deployed the schedule, the CLI runs it once
and reports the outcome, so the command that configures backup is also the
command that proves it: the cluster's own credentials, the runner's RBAC, and
egress from the cluster to your bucket are all exercised for real.

Waiting for the chart takes a few minutes — Argo CD reconciles on its own
cycle. If it has not landed in that window, `enable` says so and stops: backup
is enabled either way, and `apprafter backup run` takes the first one whenever
you like. `--no-initial-backup` skips this entirely.

If the first backup runs but does not complete, because it fails or because no
node takes its pod ([the backup runner's pod cannot be
scheduled](#runner-unschedulable)), `enable` says `Backup IS enabled` and
exits non-zero. The configuration is applied, so there is no need to run
`enable` again. The exit is non-zero because no backup has been proven, and a
runner no node takes means the scheduled backup cannot run either. Fix what the
message names, then run `apprafter backup run`.

## Back up right now

```sh
apprafter backup run
```

Runs the cluster's scheduled backup immediately, without waiting for its
window — before an upgrade, before a risky migration, or to see a snapshot
appear after enabling. It instantiates the platform's backup CronJob as a
one-off Job, so it is the *same* backup the schedule takes, with the same
image and the same in-cluster credentials; nothing S3-related is needed on
your machine.

The command waits and reports the result. `--no-wait` returns as soon as the
Job is created, and `--timeout <minutes>` bounds the wait — neither cancels
anything, because the Job belongs to the cluster once it exists. Ctrl-C is
equally safe.

The one exception is a Job whose pod no node takes. If no node has room for it
for two minutes, or a condition of the node such as memory pressure keeps it off
for ten, the command deletes the Job, prints the scheduler's reason and exits
non-zero: [the backup runner's pod cannot be scheduled](#runner-unschedulable).

An attempt that fails is retried by the Job, and the command prints each failed
attempt with its reason, in the runner's own words when it recorded them. When
the timeout ends the wait after an attempt has failed, the command exits
non-zero with the last attempt's reason: a Job whose attempts fail has taken no
backup yet, however long it goes on retrying.

One run at a time. While a backup Job or a check Job has not finished, whether
it is `Running`, `Pending` or retrying, `backup run` starts nothing, `--no-wait`
included. It prints what that Job is doing and exits non-zero with
`apprafter::backup::job_active`. Two runs at once do not both finish: two
backups need the same helper pods, and a backup and a check each fail on the
other's repository lock. Wait until `apprafter backup status` shows the Job
finished, then run it again. A Job that cannot start may hold on until its
deadline, or until it is deleted if it has none, so for one of those the
command also prints how to delete it.

A suspended schedule (`backup disable`) does not block a manual run: taking one
last backup after turning the schedule off is a normal thing to want.

## Check on it, and turn it off

```sh
apprafter backup disable
```

`disable` sets `spec.backup.enabled=false` and **keeps** every other configured
field, so a later `enable` re-uses the same bucket, credential, and retention.

```sh
apprafter backup status
```

`status` reads these and reconciles them into one view:

- the resolved `PlatformStack.spec.backup` (bucket, schedule, enforce mode,
  retention, …);
- the last backup and check **Job** outcomes;
- the non-chart-owned **`apprafter-backup-status` ConfigMap** in
  `apprafter-system` — the runner create-or-updates it on every run with
  `lastSuccess`, `lastFailure`, `lastError` (short), and `lastRunFormat`, and
  the weekly check adds its own result, the prune after it and the
  repository's size and growth (the `Repository` block). This
  is why it is a ConfigMap and not just Job history: the `failedJobsHistoryLimit`
  can rotate the last *successful* Job out of view, but "when did the last
  successful backup run" — the core backup question — stays reliably
  answerable;
- the `apprafter.io/last-prune` annotation stamped on `PlatformStack` by the
  operator-side `backup prune`, and the operator's two verdicts from the same
  `PlatformStack`: whether backups run — given in full, with what to run next,
  when they do not ([what each answer
  means](../how-it-works/backup-retention-and-checks.md#when-a-backup-cannot-run))
  — and whether retention is enforced ([what each answer
  means](../how-it-works/backup-retention-and-checks.md#whether-retention-is-enforced)).

## What a backup captures

### The data behind your `needs`

This is what an operator is usually asking, so it comes first. One entry per
declared dependency:

| `needs` type | What lands in the repository | Not captured |
| --- | --- | --- |
| `pg` | the **database itself** — a `pg_dump` in custom format, one file per claim, taken through a helper pod against the claim's own credentials | a claim with no connection Secret yet, i.e. one that has never finished provisioning |
| `disk`, and a `SharedVolume` reference | the **volume contents**, as a tar of the bound `PersistentVolumeClaim` | a claim whose volume is not bound yet |
| `redis` with `persistent: true` | the **whole Dragonfly instance** the claim shares — a `SAVE`, then a tar of its snapshot directory. Backup dedupes by instance, so every persistent claim on it travels together | — |
| `redis` with `persistent: false` | nothing | a cache by declaration, with no durable volume to snapshot. A restore re-provisions it empty |
| `jetstream` | every **stream the claim owns**, dumped over the NATS wire — its messages *and* its consumers with their pending state, one artifact per stream | streams the claim does not own (an inventory's `unattributed` entries belong to nobody the platform can name), and a claim that never finished provisioning |

**The remaining `needs` types are captured as configuration only.**
`clickhouse`, `s3` and `notifications` have no capture path — none of them
ships, so a claim of those types provisions nothing and there is no data to
miss.

If a type ever ships without one, it is said out loud rather than left to this
table: `apprafter backup create` names the claims it captured as configuration
only, `apprafter backup show` repeats it under the contents of the snapshot you
are about to restore, and the manifest carries the same statement per claim, so
a snapshot describes itself.

```text
  ⚠ clickhouse: 2 claim(s) captured as configuration only — no clickhouse data
    is in this backup, so a restore brings them back empty: shop/events, shop/audit
```

You will still see that line for `jetstream` on **snapshots taken before
`apprafter` 0.2.75**, and it is correct: that format could not hold stream data,
and `backup show` reads the snapshot's own format version rather than assuming
the current one. Restore such a snapshot and its streams come back empty.

### The objects that describe your cluster

The backup distinguishes **user** material from **platform** material — the
discrimination that keeps a restore from clobbering the target's own bootstrap:

- **Config CRs** are captured by kind: the `PlatformStack/default` singleton
  and every `SourceCredential` (cluster-wide). There is no in-cluster
  `Infrastructure` CR — the infrastructure topology is the local manifest, and
  its essentials ride `manifest.platformVersion`.
- **AppRafter `Application` CRs** are captured for the in-scope namespaces.
- **Argo CD `Application` CRs** are captured **only** when they carry the
  `apprafter.io/managed-by=apprafter` label (the apps you registered with
  `apprafter app add`). The platform umbrella and per-component Argo
  Applications lack the label and are never captured — otherwise the restore
  would double-own the target's own bootstrap Applications.
- **`SharedVolume` CRs** are captured for the in-scope namespaces.
- **App user secrets** are captured by a SealedSecret-backed sweep across
  **every** namespace, not only the ones in scope: a Secret is carried when a
  SealedSecret of the same name exists (a secret you sealed). Derived secrets
  the operator re-creates on restore — connection Secrets, docker
  pull-secrets — are not carried.

  The sweep follows the SealedSecrets rather than the applications on
  purpose. Credentials are routinely sealed *before* the deployment that will
  use them, into a namespace that holds no `Application` yet; scoping the
  sweep to application namespaces dropped exactly those, and a substrate
  migration through backup/restore would have asked the operator to seal them
  again by hand. `apprafter backup show` prints a `secrets from:` line
  whenever the secret namespaces are wider than the application ones, and
  `restore` creates those namespaces before replaying into them.

  One consequence worth stating: the backup credential itself
  (`apprafter-backup-s3`) is a sealed secret, so it travels in the
  repository too — which is what lets a restore hand the new cluster the
  configuration of the repository it came from, schedule included. It also
  means the repository's own S3 keys are inside it; the passphrase is what
  keeps them there, and [what that costs](#the-passphrase-also-protects-the-repositorys-own-credentials)
  is worth reading before you share it.
- **`SourceCredential` material** lives in `apprafter-system`, **outside** the
  app-namespace set, so the app-ns sweep misses it. The backup instead
  follows each `SourceCredential`'s `spec.git.backend.sealedSecretRef` and
  `spec.registry.backend.sealedSecretRef` and reads the underlying unsealed
  material directly. This is a distinct, cluster-wide capture path.
- **Imported TLS certificates** — the Secrets `apprafter target cert import`
  put in `apprafter-system`, carrying the `apprafter.io/cert-mode: imported`
  label. They are captured whole, labels and annotations included, by a third
  path of their own: an imported certificate has no SealedSecret behind it, so
  the sweep above cannot see it, and no controller can re-issue it — the
  material only exists because an operator supplied it.

  This is the other half of a connected domain. The zones themselves live in
  `PlatformStack.spec.values.gateway.allowedDomains`, so they come back with
  the config CRs; the platform Gateway is rendered from those zones with
  `tls.certificateRefs` naming the certificate Secret. A backup that carried
  the zones but not the certificate restored a Gateway pointing at a Secret
  that was not there — the domains would resolve and the site would not serve.
  `apprafter backup create` names the certificates it captured in its summary,
  `apprafter backup show` lists them as `ImportedCert`, and `apprafter target
  domain list` marks a reference with no Secret behind it as `MISSING`.

  Certificates issued by cert-manager are **not** captured: they are re-issued
  on the restored cluster, and replaying an old one would be worse than
  letting it renew.
- **The Cloudflare origin-firewall toggle** rides the `PlatformStack` like the
  zones do, in `spec.firewall.cloudflareOrigin`. The firewall itself is a cloud
  object the CLI reconciles from your machine, so the cluster is not what
  enforces it — but the cluster is what a backup can read, which is why the
  intent is recorded there. `apprafter target firewall cloudflare-origin
  enable` writes both: your target's config, which `apprafter apply` builds the
  node's firewall from, and the CR, which every backup captures. That includes
  the scheduled in-cluster runner, which has no target store to read and so
  could never have recorded it otherwise.

  `apprafter restore --reprovision` reads the field back off the restored CR
  and turns the firewall on for the target it provisioned. A snapshot of a
  cluster that never recorded an answer — anything taken before this field
  existed — is treated as *unknown*, not as "the source had it off": the
  restore says nothing rather than guessing. See
  [Move to a bigger machine](moving-to-a-bigger-machine.md).

How a restore reloads each of these is on
[Restore from a backup](restore.md).

## Inspect the data without making a backup

`export` is a read-only convenience: it pulls the live native data to a flat,
self-contained folder. It writes **no** custom resources, **no** secrets, and
applies **no** encryption — use it to inspect a database locally or to migrate
out of the platform, not as a disaster-recovery artifact.

```text
apprafter export [--out <dir>] [--namespace <ns> ...] [--select]
```

- Default output directory: `./apprafter-export`.
- Default scope is the **whole cluster** — every namespace that hosts an
  AppRafter `Application`. The scope derives from
  `kubectl get applications.apprafter.io -A`, **not** from `kubectl get ns`,
  so platform and system namespaces are never swept in.
- `--namespace <ns>` is repeatable but is only honoured when `--select` is
  also passed; without `--select`, the scope stays whole-cluster.

The layout:

```text
apprafter-export/
  pg/<ns>/<claim>.dump          # pg_dump -Fc (custom format)
  volumes/<ns>/<claim>/data.tar # tar of the volume contents
  redis/<ns>/<claim>/dump.tar   # tar of a persistent Dragonfly snapshot
  manifest.json                 # cluster id, platformVersion, namespaces, resources
```

The `redis/` directory holds one `dump.tar` per **persistent** redis claim —
a whole-instance Dragonfly snapshot. Ephemeral (`persistent: false`) claims
carry no durable data and are skipped, so they never appear here.

The pg dumps are standard PostgreSQL custom-format archives: open them with
any matching `pg_restore`, e.g. `pg_restore -l pg/demo/shop-pg.dump` to list
the table of contents, or restore into a local database with
`pg_restore --no-owner -d <local-db> pg/demo/shop-pg.dump`. Volume tars are
plain tarballs: `tar -tf volumes/demo/shop-disk/data.tar`.

## Troubleshooting

### The backup runner's pod cannot be scheduled {#runner-unschedulable}

`apprafter backup run` stops after about two minutes and exits non-zero:

```text
  … its pod cannot be scheduled (1m 37s so far, giving up at 2m 0s): 0/1 nodes are available: 1 Insufficient memory. …
  ✗ The backup never started: no node has room for its pod.
    The scheduler says: 0/1 nodes are available: 1 Insufficient memory. …
    The runner asks for 128Mi of memory and 100m of CPU. The scheduled backup asks for the same, so it cannot start either.
    …
Error: apprafter::backup::runner_unschedulable

  × backup Job apprafter-backup-manual-20260923-172005 never started: no node
  │ had room for its pod for 2m 3s
```

`apprafter backup status` shows the Job the same way, instead of `Running`:

```text
  Last backup Job: apprafter-backup-29836406 — Pending, cannot be scheduled: 0/1 nodes are available: 1 Insufficient memory. … (2026-09-23 18:26:00 Europe/Lisbon)
    No node has room for the backup runner's pod, which asks for 128Mi of memory and 100m of CPU.
    `apprafter top` shows how much of each node is requested, and by what.
    Until this Job runs or its deadline stops it, the schedule starts no other backup.
```

The backup runner's pod requests 128Mi of memory and 100m of CPU, and so does
the weekly check's (256Mi of memory with a platform chart older than 0.2.80;
the report quotes whatever the Job asks for). Kubernetes places a pod only on
a node whose allocatable capacity, less what the pods already there request,
covers that request. On a node that is nearly fully requested, no node
qualifies and the pod stays `Pending`. A 4 GB machine becomes such a node
once it runs, beside the shared PostgreSQL of `needs.pg` and a persistent
`needs.redis`, more than about four small applications or a further backend
instance ([what a 4 GB node
holds](../how-it-works/node-reservations-and-swap.md#what-a-4-gb-node-holds)).
The scheduled backup is the same Job with the same requests, so it cannot
start either.

The runner's pods also have a priority below every other pod's (the
`apprafter-backup-runner` priority class), so a full node always gives room to
something else first. Any other pod waiting for room is placed before a waiting
runner, and a pod that needs room a running backup holds preempts it. The
runner then records `run was stopped by Kubernetes (SIGTERM) … its pod was
deleted or evicted` as its `lastError`, and the Job's next pod waits for room
like any other. On a node this full, an application rolling out can therefore
stop a backup; the backup runs again once the rollout is done and the room is
back. `apprafter status` reports the stopped attempt at once on its `Backups:`
line (`FAILING for <how long> — the backup runner had to give its room to
another pod`), and
`apprafter backup status` names it `RunnerPreempted`, until a run succeeds.

Check how much room is left:

```sh
apprafter top            # SCHEDULABLE: what a new pod could still request
apprafter backup status  # Last backup Job / Last check Job: Pending, cannot be scheduled
```

While the runner waits, `apprafter top` also reports `1 pod(s) are not
scheduled to a node`. If the node's `SCHEDULABLE` memory is below 128Mi, the
runner cannot be placed.

Not every reason is a lack of room. A reason that names a taint of the node's
own condition, such as `node.kubernetes.io/memory-pressure`, `disk-pressure` or
`not-ready`, or a node that is cordoned, keeps the pod off until that condition
ends. The kubelet keeps a pressure taint for five minutes after the pressure has
gone, and a runner evicted under memory pressure is retried straight into it.
`backup run` waits ten minutes for such a condition before it gives up, and it
names the taint rather than the runner's requests. Any other reason, such as a
taint the runner does not tolerate, is not answered by freeing memory either:
the scheduler's text says what keeps the pod off.

??? note "Checking without the CLI"

    A runner pod in `Pending` with a `FailedScheduling` event is the case
    described here:

    ```sh
    kubectl -n apprafter-system get pods -l apprafter.io/backup-runner=true
    kubectl -n apprafter-system get events --field-selector reason=FailedScheduling
    ```

    A runner that another pod preempted has a `Preempted` event naming that
    pod:

    ```sh
    kubectl -n apprafter-system get events --field-selector reason=Preempted
    ```

To fix it, free enough requested memory for the runner's 128Mi, or move to a
larger machine ([Moving to a bigger machine](moving-to-a-bigger-machine.md)). Once
there is room, a scheduled Job that was waiting starts on its own within
moments, and `apprafter backup status` shows it `Running` and then its result.
Otherwise run `apprafter backup run` to confirm a backup completes. It starts
nothing while a backup or check Job has not finished, `Running` or `Pending`
alike, and names that Job instead: two runs at once do not both finish.

If another backup or check Job is running when `backup run` gives up, the
report names that Job instead of saying the scheduled backup cannot start: it
holds room of the same size, and may be the scheduled backup itself. Run
`backup run` again once it has finished.

A pod that only waits for another pod to finish stopping is placed within
seconds of that pod being gone. `backup run` does not count the time while any
pod in the cluster is stopping, since a PostgreSQL instance being deleted can
take minutes to shut down and the room it gives back may be what the runner
needs. It gives up once there has been no room for two minutes with nothing
stopping. It deletes its Job when it gives up. Left in place, the Job would
start on its own whenever a node took it, at a time nobody chose and possibly
while the scheduled backup runs.

If an earlier attempt of the same Job ran and failed first, the report says
which attempt could not be scheduled and why the one before it failed, for
example `Evicted`. That attempt did start, and `backup status` shows the
runner's `lastError` if it recorded one.

A scheduled Job that cannot start holds the schedule: the CronJob starts no
other backup while one of its Jobs is active. The Job's deadline, six hours by
default ([A run that stopped at its
deadline](backup-maintenance.md#a-run-that-stopped-at-its-deadline)), fails it
as `Failed: DeadlineExceeded`, and the next night's Job meets the same full
node. Because the runner never started, it records nothing itself: `lastError`
is not written and the failure webhook does not fire. What shows the problem
is the `Last backup Job:` line and a `lastSuccess` that stops moving. A
platform chart older than 0.2.80 sets no deadline on the backup Job, so there
a Job stuck this way waits, and holds the schedule, until the node has room or
the Job is deleted. For such a Job `apprafter backup status` says it has no
deadline and prints the command that deletes it; once it is gone, the next
scheduled backup starts. Delete it before upgrading such a cluster to 0.2.80
or later: a pod keeps the priority it was created with, so a runner from the
older chart competes with the platform's pods as an equal, and can take the
room a platform pod restarting during the upgrade has just given back.

### The staging volume outgrew its limit {#staging-over-limit}

`apprafter backup run` fails at the first attempt, and `apprafter backup
status` shows why in the runner's `lastError`:

```text
Jobs:
  Last backup Job: apprafter-backup-manual-20260924-002517 — Failed: PodFailurePolicy: Container runner for pod apprafter-system/apprafter-backup-manual-20260924-002517-x775g failed with exit code 3 matching FailJob rule at index 0 (2026-09-24 01:25:18 Europe/Lisbon)
  …
Runner status:
  lastSuccess:    2026-09-24 01:24:53 Europe/Lisbon
  lastFailure:    2026-09-24 01:25:27 Europe/Lisbon
  lastError:      the staging volume held 23Mi, more than its limit of 8.0Mi (spec.backup.stagingSizeLimit), so the run was stopped before Kubernetes evicts its pod. …
```

A backup first writes what it captures, each database's dump, each volume's
archive and each Dragonfly snapshot, to `/staging` in the runner's pod, and
restic keeps its temporary files and its cache for the run on the same volume.
The volume is limited to `spec.backup.stagingSizeLimit` of the PlatformStack,
`10Gi` by default, and lives on the node's disk.

When the volume outgrows its limit, this is what happens:

1. **Detected within two seconds.** The runner measures `/staging` every two
   seconds using the same allocated-block accounting as the kubelet (counting
   hard links once and ignoring symlinks and other filesystems).
2. **Stopped cleanly and immediately.** Once usage exceeds the limit, the runner
   deletes active helper pods (closing `pg_dump` server sessions within seconds
   via `client_connection_check_interval`), signals any running `restic` process
   so it removes its repository lock, records `lastError` in
   `apprafter-backup-status`, posts the failure webhook if configured, and exits
   with code **3**.
3. **No wasted retries.** Both Jobs carry a `podFailurePolicy` rule matching
   exit code 3 (`FailJob`), so the Job fails on the first attempt rather than
   dumping the same data into the same limit again.
4. **Prior backups stay intact and restorable.** In `monolithic` mode, nothing
   was uploaded to restic before the overrun. In `sequential` mode, claim
   snapshots already uploaded before the oversized claim hit the limit have no
   final commit snapshot (`manifest.json`), so `apprafter backup show` and
   `apprafter restore` ignore the incomplete run and keep using the previous
   complete run. The next prune removes those orphan claim snapshots once the
   unfinished-run grace window passes
   ([What retention counts](../how-it-works/backup-retention-and-checks.md#what-retention-counts)).
5. **Status stays red until fixed.** `lastSuccess` stops advancing, and
   `apprafter status` and `apprafter backup status` keep reporting the failure
   until a subsequent run completes.

If staging spikes past `spec.backup.stagingSizeLimit` faster than the
two-second poll, the kubelet's own `emptyDir` `sizeLimit` eviction acts as a
backstop: it evicts the pod without giving the runner time to record its
detailed `lastError`, though the operator's `BackupHealthy` condition still
surfaces the eviction.

The weekly check Job mounts a volume of the same size for restic's cache and the
pack files a prune rewrites, and is stopped the same way. Its message is
recorded against the step it stopped, and `apprafter backup status` shows it
under `last check` or `last prune`. The same `spec.backup.stagingSizeLimit`
raises both; `staging-mode` does not reduce staging usage for the check Job.

Choose the fix that matches what hit the limit (see [Staging modes: monolithic
vs sequential](#staging-modes) for the disk and consistency trade-offs):

- **Switch to `sequential`** if you are running `monolithic`, the sum of your
  claims exceeded the limit, and wider cross-claim time skew is acceptable:

  ```sh
  apprafter backup set staging-mode sequential
  ```

- **Raise `spec.backup.stagingSizeLimit`** (checking free node disk first with
  `apprafter top`) if you are already on `sequential` (the largest single claim
  plus restic's cache exceeded the limit), if you need `monolithic`'s tighter
  cross-claim window, or if the weekly check/prune Job hit the limit. No
  `apprafter` command sets it yet, so patch the PlatformStack:

??? note "Raising the limit"

    ```sh
    kubectl -n apprafter-system patch platformstack default --type merge \
        -p '{"spec":{"backup":{"stagingSizeLimit":"20Gi"}}}'
    ```

    `apprafter backup enable` and `apprafter backup set` leave the value in
    place.

Then run `apprafter backup run` to confirm a backup completes.

With a platform chart older than 0.2.80 the runner staged outside this volume,
in the container's own filesystem, so the limit bounded nothing. After an
upgrade, a cluster whose backups stage more than the limit fails this way where
it used to succeed.

## See also

- [Restore from a backup](restore.md) — replaying what this page creates.
- [Backup retention, integrity and credentials](backup-maintenance.md) — how
  long snapshots live, the integrity check, and narrowing the in-cluster
  credentials.
- [Moving to a bigger machine](moving-to-a-bigger-machine.md) — the planned
  rebuild that a backup makes possible.
- [Secrets](secrets.md) — sealing, and what re-sealing replaces.
