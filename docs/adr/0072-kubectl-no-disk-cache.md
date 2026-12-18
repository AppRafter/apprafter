# ADR 0072: Disable disk caching for AppRafter-managed kubectl

## Status

`Accepted` (2026-11-06).

Date: 2026-11-06. ADR for the desktop app's native runtime (Phase D context in
[ADR 0067](0067-desktop-app-and-apprafter-core.md)) and the CLI's managed kubectl calls,
alongside the target-store lock model of [ADR 0068](0068-target-store-lock.md). The design was
ratified on 2026-11-06 after an independent architecture review; implementation has not
started, nothing here describes shipped behavior, and the evidence below is a Linux prototype
only. It replaces an earlier private-subtree cache refinement explored the same day that was
never accepted or implemented.

## Context

AppRafter-managed `kubectl` invocations — the desktop app's native child process and the CLI's
managed calls — get their HTTP and discovery responses cached on disk by default. The pinned
kubectl (v1.36.3, with the client-go of the same release) exposes no disable switch in its
inspected flag handling: both of its in-tree cache writers set the file mode with an explicit
post-create `chmod 0660`, so cache files are group-read/write proof against the umask; only
the directories' mode follows the child's umask (measured: every cache file 0660, every
directory 0700 under the app's umask 077); an empty `--cache-dir` selects the default home
cache rather than disabling caching; and only cache-dir relocation is a supported knob.

The disk cache is two distinct stores, and neither is merely performance state. The HTTP cache
transport sits inside the auth wrappers: in a controlled experiment with a synthetic
credential against an owned test API server, a cacheable response naming `Authorization` in
`Vary` persisted the request's credential value into the on-disk HTTP cache — reproduced end
to end. Whether production API servers emit such responses was not measured, and no
real-server leak is claimed. The discovery store is separate: cached discovery documents are
unauthenticated, while the HTTP cache validates its entries only with unkeyed checksums —
nothing anchors either store to AppRafter's lock, and lock transitions do not invalidate them.
The default cache directory (`~/.kube/cache`) serves any kubectl command run without a cache
override, on reads and writes alike.

The threat model is the documented baseline of [ADR 0068](0068-target-store-lock.md): the
store lock protects store secrets at rest against overstepping agents. Account-level
permissions (0700 directories) never isolated applications from each other: any application
running as the same UID can read, modify, replace, delete and chmod anything the account owns,
and same-owner never proves which program wrote a file. A deliberately hostile same-UID
process is outside the lock's guarantee — defending against one requires a separate OS
security boundary, which is a different decision.

## Decision

AppRafter-managed kubectl calls in the desktop and the CLI must not use a persistent on-disk
HTTP or discovery cache.

- **One shared policy, one shared API.** Every managed cluster-contacting kubectl path in the
  desktop and the CLI uses the same preparation, validation and command-decoration API owned
  by the shared CLI core library; per-surface divergence is not part of this decision, and the
  existing configuration-root resolver alone is not that API.
- **The mechanism: an explicit, nonempty cache path held by a retained empty ordinary file.**
  kubectl's cache directory is pointed at an explicit path — never empty, never defaulted —
  occupied by an app-owned regular file of zero bytes instead of a directory. With a regular
  file at the path the pinned kubectl writes no cache to disk: cache construction performs no
  path check, cache reads fail (not-a-directory) and are discarded in favor of the live
  server, cache writes are discarded the same way, and discovery proceeds against the live API
  with the in-process memory cache. This is source-verified against the pinned release — the
  refusal depends only on the path not being a directory, not on file content — and was
  exercised once on Linux against an owned test server, where the run proved equal successful
  output, the file at the cache path unchanged, and no HTTP or discovery paths created under
  it; it did not trace every OS-level write and does not assert that only process memory was
  ever populated.
- **A fixed, persistent marker location.** The marker path does not depend on the desktop
  runtime directory or the desktop's host/session override (which continues to affect only
  kubeconfig tempfiles). On Unix the marker is `<config-root>/run/kubectl-no-cache`. On
  Windows, a nonempty explicit configuration-root override resolves to
  `<that-root>/run/kubectl-no-cache`; when the override is absent or empty, the marker is
  `<LocalAppData>/apprafter/run/<store-tag>/kubectl-no-cache`, where the store tag reuses the
  CLI's existing convention (the first four SHA-256 bytes of the configuration root's OS
  string, lossily encoded, as eight lowercase hex characters). The tag selects a shared,
  non-secret marker; it is not an auth identity. Failing to resolve the Windows default
  location refuses preparation — there is no session, temp or roamed fallback. Explicit-root
  constructors (tests, embeddings) use their given root without ambient lookups, and the
  chosen marker root is snapshotted from the environment at context creation.
- **Strict validation of an existing marker.** At first use the marker is created atomically
  as an empty, owner-only file (zero bytes, so no partial initial content state), missing
  managed parent directories are created privately under the existing trusted-base and
  ownership rules, and the generic owner-only machinery is not weakened. An existing file is
  accepted only if it is empty, an ordinary non-link file, owned by the same account, singly
  linked, and not writable by other accounts under the existing control/DACL predicates.
  Everything else refuses: a directory, a link or reparse point, a special file, foreign
  ownership, multiple links, a nonempty file, or any other unsafe entry. The marker is never
  truncated, never chmod-repaired and never silently replaced. Closing the creation handle is
  fine.
- **Persistent by design — no deletion path.** The marker is never unlinked: no drop at scope
  exit, on quit, at a lock transition, on rename, or at a last-command end. The stable path is
  shared across all calls. A surviving child could otherwise outlive a cleanup and recreate a
  directory cache at the path; keeping the file is what keeps that path closed.
- **Coverage of every managed launch.** The core's kube path resolves the binary as before and
  receives the prepared marker from its context-specific root before spawn; the optional
  cache-dir override and its default-none behavior are retired — an explicit cache path is
  mandatory. All forty-five CLI construction sites — five in the provider layer and forty in
  the platform CLI (thirty-six literal in total, plus nine variable), including backup
  helpers and cleanup,
  logs and port-forward, and the ambient disk check — go through the shared prepared-command
  factory, which preserves each site's chosen executable, arguments, streams and lifetime, and
  changes nothing about kubeconfig or target selection. Preparation failure propagates a typed
  error where the call is fatal; where an optional diagnostic exists it may report and skip,
  but a command must never launch without its blocker. The client-only version probe is exempt
  (it contacts no API server and caches nothing); the in-process Rust Kubernetes client and
  developer/e2e tooling are outside kubectl-launch scope. No production remote kubectl launch
  exists in the source inventory, so this record makes no claim that remote/SSH invocation is
  controlled by the marker.
- **Desktop migration is explicit and bounded.** The desktop separates its existing
  runtime-chain preparation from legacy cache handling, and prepares the shared persistent
  marker before installing its live context. Migration handles exactly the app-owned legacy
  paths of the current runtime and, where distinct, its known persistent local-data fallback —
  no globbing of arbitrary stores or sessions, and the shared home cache is never inspected or
  deleted. The historical contents of that shared cache remain: AppRafter does not
  automatically inspect or delete it, and the new managed-launch policy does not retroactively
  clean it. A missing, unused fallback need not be created. An existing valid empty regular
  file at a legacy cache path is already a tombstone. For an existing cache directory the
  migration completes a no-follow preflight first, then sweeps with rechecks: descendant
  directories must be private to the account (no group/other bits on Unix, owner-only DACL on
  Windows), regular files must be same-account and singly linked and may include kubectl's
  native 0660 inside those private parents but must not be world-writable; links, reparse
  points, special files, foreign or multiply-linked entries and unsafe directories are
  refused before any deletion, and modes are never healed. The 0660 tolerance applies only to
  retiring disposable legacy content — never to reusing cache. After emptying, the directory
  is removed and an owner-only empty regular file is created (or validated) at the same old
  cache path — a retained tombstone, so a late attempt to recreate the old cache directory
  fails. A concurrent repopulation/remove/create collision or any cleanup error fails startup
  explicitly, without retry or fallback; a mid-sweep failure may follow earlier deletes. This
  does not claim that children of earlier versions are all dead or retroactively controlled:
  the legacy tombstone protects its named path while it exists, and all new commands use the
  persistent marker outside the OS-wiped session tree.
- **What stays.** Per-process in-memory discovery caching remains. Nothing here changes the
  lock model, secrets at rest, or any other cache the app owns.

## Consequences

- New managed invocations stop persisting potentially credential-bearing cache material on
  the verified platform and do not create a disk cache. Existing app-owned legacy cache trees
  remain until the migration above lands, so cache-tree handling stays part of startup until
  migration completes.
- Discovery results are no longer shared across processes: each process re-fetches over the
  wire within its own memory cache. Extra discovery requests are possible and the performance
  effect is unmeasured.
- The account-level limits are unchanged and unchanged in strength: removing the disk cache
  removes one persisted copy, not the same-UID exposure described in Context. It is not
  per-application isolation, and no provenance is promised.
- Acceptance sequence: this architecture was ratified on 2026-11-06 after an independent
  architecture review — before any product implementation exists. Product, native, platform
  and migration tests are implementation acceptance gates for the desktop and CLI work, not
  prerequisites that block ratifying this record. Implementation must deliver: shared
  primitive and marker-location tests, core argument/root tests, full launch-site coverage
  with no-fallback proof, migration acceptance/refusal/concurrency tests, a pinned
  real-kubectl ordinary-file fixture, and a fresh native two-process proof. None of those
  exist yet: the evidence in this record is a Linux prototype only; Windows and macOS
  behavior, and kubectl version compatibility, remain actual release gates and are not
  inferred from Linux.

## Alternatives considered

- **Accept kubectl's native group-writable cache files inside an owner-only private
  hierarchy.** The earlier, same-day direction. Rejected: it keeps credential-bearing material
  on disk and rests on account-level predicates that any same-UID process satisfies by
  definition; it was never accepted or implemented.
- **Fresh per-command cache directories with cleanup.** Rejected: cache files are written as
  soon as the first cacheable response completes — during the command, whatever the lock
  state — and reliable cleanup needs writer attribution and quiescence machinery the runtime
  does not have, with a crash window before cleanup.
- **Empty `--cache-dir` or a disable flag.** Rejected by evidence: an empty path selects the
  default shared home cache, and the pinned release's inspected flag handling exposes no
  disable switch.
- **A platform null device as the cache path.** Rejected as the standing mechanism: it is
  platform-specific and a special file rather than an app-owned artifact; the source
  feasibility trace covered it only alongside the ordinary-file candidate.
- **A desktop-runtime-relative marker.** Rejected: the desktop's runtime tree can be wiped
  with the session, which is exactly the property that made the legacy cache dangerous; the
  marker needs a persistent root that outlives sessions and is shared with the CLI.

## Risks

- **Same-UID hostile processes remain fully capable.** Accepted: the lock protects store
  secrets at rest and nothing more; this decision reduces persisted material but does not
  create per-application confidentiality, integrity or provenance guarantees. Stronger
  isolation needs an OS boundary — out of scope here.
- **Real-server variability.** Accepted: the credential-persistence path was reproduced with
  a synthetic credential against an owned test server; whether real API servers emit the
  triggering cacheable responses is unknown. The record claims no measured real-server leak.
- **Performance is unmeasured.** Accepted: losing cross-process discovery reuse may add
  discovery round-trips per process; no latency numbers exist yet.
- **A kubectl upgrade can change everything cited.** The evidence is pinned to v1.36.3
  behavior (hardcoded file modes, no disable switch in its inspected flag handling,
  error-discarding cache reads and writes); a different release may behave differently and
  must be re-examined before relying on this record.

## Re-evaluation

Revisit when the pinned kubectl/client-go release changes cache behavior or gains a supported
disable mechanism, or when measured discovery latency makes the trade-off suspect. Otherwise
no scheduled re-evaluation.

## Owner

Project maintainers (AppRafter core), on the owner's direction of 2026-11-06. Later amendments
go through a follow-up record.

## References

- [ADR 0067](0067-desktop-app-and-apprafter-core.md) — the desktop app and its native runtime.
- [ADR 0068](0068-target-store-lock.md) — the store-lock baseline: what the lock protects, and
  the same-UID boundary this record preserves.
- kubernetes v1.36.3 — the HTTP cache that persists credential-bearing responses (the
  `Vary: Authorization` handling) and the flag handling that makes an empty `--cache-dir`
  select the default home cache:
  [httpcache.go](https://raw.githubusercontent.com/kubernetes/kubernetes/v1.36.3/staging/src/k8s.io/client-go/third_party/forked/httpcache/httpcache.go),
  [config_flags.go](https://raw.githubusercontent.com/kubernetes/kubernetes/v1.36.3/staging/src/k8s.io/cli-runtime/pkg/genericclioptions/config_flags.go).
- kubernetes v1.36.3, client-go discovery disk cache writers — the hardcoded file mode and the
  error-discarding cache behavior:
  [cached_discovery.go](https://raw.githubusercontent.com/kubernetes/kubernetes/v1.36.3/staging/src/k8s.io/client-go/discovery/cached/disk/cached_discovery.go),
  [round_tripper.go](https://raw.githubusercontent.com/kubernetes/kubernetes/v1.36.3/staging/src/k8s.io/client-go/discovery/cached/disk/round_tripper.go).
- [client-go `go.mod` at v1.36.3](https://raw.githubusercontent.com/kubernetes/kubernetes/v1.36.3/staging/src/k8s.io/client-go/go.mod)
  — pins the diskv backend (`github.com/peterbourgon/diskv`
  [v2.0.1, `diskv.go`](https://raw.githubusercontent.com/peterbourgon/diskv/v2.0.1/diskv.go)),
  whose writer is the second chmod-0660 site.
