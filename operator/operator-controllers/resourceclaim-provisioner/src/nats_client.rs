// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Imperative NATS I/O for the jetstream account model (2.5d Task 5, ADR
//! 0061 §8.1).
//!
//! Mirrors `redis_client.rs`'s two conventions:
//!
//! 1. A [`NatsAdmin`] trait so reconcile logic is unit-testable with a
//!    fake, rather than a live server — the same seam
//!    `oci_resolve::RegistryHttp` and `grace`'s injected clock use.
//! 2. Error messages that NEVER interpolate a credential. Here that
//!    matters MORE than for Redis: the NATS accounts file holds EVERY
//!    tenant's password in one file (not one Secret per tenant), and
//!    `mgr_<ns>` — the identity this module's future callers will often
//!    authenticate as — has `publish: [">"]` with no deny at all
//!    (`nats_accounts::render_account`). A logged password there is not
//!    one tenant's compromise; it is the whole namespace account's.

use async_trait::async_trait;
use thiserror::Error;

/// Errors from the imperative NATS admin path. Generic by construction —
/// `url`/`user` only, never `pass`, the same shape `RedisAdminError`
/// uses (see the module doc for why leak-safety matters more here).
#[derive(Debug, Error)]
pub enum NatsAdminError {
    /// Could not open an authenticated connection (dial, TLS, or the
    /// server's own AUTHORIZATION VIOLATION on a wrong/not-yet-synced
    /// password).
    #[error("nats connect to {url} as {user} failed: {source}")]
    Connect {
        url: String,
        user: String,
        #[source]
        source: async_nats::ConnectError,
    },
    /// The post-connect permission round trip (see [`NatsAdmin::verify_user`])
    /// failed — most often a permissions violation on the reply inbox,
    /// which is exactly the failure this trait exists to surface.
    #[error("nats verify request to {url} as {user} failed: {source}")]
    Verify {
        url: String,
        user: String,
        #[source]
        source: async_nats::RequestError,
    },
    /// A JetStream management call ([`NatsAdmin::list_streams`] /
    /// [`NatsAdmin::delete_stream`]) failed. `message` is the upstream
    /// error already rendered to a string rather than a typed `#[source]`:
    /// the two calls return DIFFERENT async-nats error types and neither
    /// is worth a variant of its own, and rendering at the construction
    /// site keeps this type's own no-credential guarantee structural (see
    /// the module doc) — there is no field a password could reach.
    #[error("nats {op} on {url} as {user} failed: {message}")]
    Jetstream {
        url: String,
        user: String,
        op: &'static str,
        message: String,
    },
}

/// One JetStream stream as the management identity sees it (2.5e GC,
/// 2.5f inventory/quota).
///
/// Name + subjects are what the GC's sweep rule keys on — SUBJECTS, never
/// names (ADR 0061 §8 — dynamic stream names are unconstrained).
///
/// `max_bytes` and `bytes` are 2.5f additions, and they come from the
/// SAME listing call rather than a second pass: ADR 0061 §5 says detection
/// "runs on the provisioner resync that already lists the account's
/// streams," and the quota pre-flight (§6) has to know what an
/// already-existing, UNDECLARED stream has reserved — a figure no
/// declaration carries. `StreamInfo` already ships both on every element
/// of the list response, so carrying them costs nothing and asking for
/// them separately would cost one `STREAM.INFO` per stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamSummary {
    pub name: String,
    pub subjects: Vec<String>,
    /// The stream's own configured ceiling. `-1` (the JetStream
    /// convention) means UNLIMITED, not "minus one byte" — every
    /// consumer of this field must treat a negative value as "reserves
    /// nothing it can promise," never subtract it.
    pub max_bytes: i64,
    /// Bytes currently held. The figure `status.size.bytes` reports.
    pub bytes: u64,
}

/// The subject every claim user's allow list grants UNCONDITIONALLY
/// (`nats_accounts::allow_list` — `"$JS.API.INFO".to_string()`, not
/// gated on `dynamicStreams` or anything else), so a request against it
/// proves both authentication AND the account's JetStream permissions
/// are live, not merely that a TCP handshake succeeded.
const VERIFY_SUBJECT: &str = "$JS.API.INFO";

/// [`NatsClient::verify_user`]'s production request/reply timeout (2.5d
/// Task 6) — deliberately chosen, NOT the `async-nats` library default
/// (`Some(Duration::from_secs(10))`, confirmed by reading
/// `async-nats-0.50.0/src/options.rs`) left in place "by omission."
///
/// A NATS permissions violation on the reply inbox delivers NO error
/// signal — the request simply never gets a reply, so it rides this
/// timeout on every single denied attempt (this crate's own standing
/// finding, first measured in the gated `verify_user_needs_the_custom_inbox_prefix`
/// integration test: a broken client took attempts × 10s to fail before
/// that test wrapped each attempt in a TEST-ONLY 1s bound). That failure
/// mode is not hypothetical in production either: `provision_nats`'s
/// step 5 calls this on the FIRST attempt right after writing a brand new
/// accounts-file entry, and the server has not necessarily finished its
/// SIGHUP reload yet — so the common case immediately after a fresh write
/// is exactly the "no reply" shape this timeout has to bound.
///
/// 2 seconds: long enough that a real request/reply round trip over a
/// cluster-internal Service (normally single-digit milliseconds) has no
/// realistic chance of a false timeout even under load, short enough that
/// `provision_nats`'s step 5 is never stalled anywhere near its own 300s
/// steady-state cadence or even its own 30s not-ready requeue interval —
/// "long enough not to thrash, short enough that a claim is not stuck
/// behind a 10s stall per reconcile," the exact two-sided constraint this
/// value was asked to satisfy.
const VERIFY_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Imperative NATS admin operations the provisioner drives against the
/// shared jetstream account model.
#[async_trait]
pub trait NatsAdmin: Send + Sync {
    /// Connect as `user` and confirm the connection is FULLY usable —
    /// authentication AND permissions — via a request/reply round trip
    /// on a subject every claim user's allow list unconditionally
    /// grants. This is what absorbs the kubelet's projected-Secret
    /// refresh lag (ADR 0061 §8.1 step 4): readiness is never a timer,
    /// it is "can this exact user actually talk to the server right
    /// now" — a plain successful TCP dial is not enough, because the
    /// server may still be serving the PREVIOUS accounts file (SIGHUP
    /// reload lag) even after this call is made with the NEW password.
    ///
    /// **`inbox_prefix` is not ceremony, and this doc says why so a
    /// later reader does not delete it as unused-looking.** A claim
    /// user's `subscribe.allow` is `[<app>.>, <inboxPrefix>.>]`
    /// (`nats_accounts::render_account`) — the DEFAULT `_INBOX.>` tree
    /// is deliberately NOT in it (ADR 0061 §4.5: subscribing to the
    /// shared inbox would let one tenant read every other tenant's
    /// in-flight replies). A client that does not set this to the
    /// claim's OWN `inboxPrefix` takes a permissions violation the
    /// instant it attempts a request/reply — which implicitly
    /// subscribes to a reply inbox under whatever prefix the client is
    /// configured with — and the provisioner concludes "not ready".
    /// That conclusion never resolves on its own: the projected-Secret
    /// lag this check exists to absorb is transient, but a wrong inbox
    /// prefix is a permanent misconfiguration, so the claim sits
    /// "not ready" FOREVER, on every claim, with no signal pointing at
    /// why. `inbox_prefix` is read exactly once downstream
    /// (`custom_inbox_prefix`), and that one call is the entire reason
    /// this function can ever return `Ok`.
    async fn verify_user(
        &self,
        url: &str,
        user: &str,
        pass: &str,
        inbox_prefix: &str,
    ) -> Result<(), NatsAdminError>;

    /// Every stream in `user`'s account, with its subjects (2.5e GC, ADR
    /// 0061 §8). Called as `mgr_<ns>` — the one identity whose
    /// `publish.allow` is `[">"]`, so it can both enumerate and delete.
    ///
    /// No `inbox_prefix` parameter, unlike [`verify_user`]: `mgr_<ns>`
    /// keeps the SHARED `_INBOX.>` subscribe grant precisely so it can
    /// make ordinary request/reply calls with the client default
    /// (`nats_accounts::render_account` — "it sets no custom inbox prefix
    /// of its own, so denying it `_INBOX.>` would stop it making a single
    /// request"). Passing one here would be ceremony, and a WRONG one
    /// would silently break every call.
    ///
    /// [`verify_user`]: NatsAdmin::verify_user
    async fn list_streams(
        &self,
        url: &str,
        user: &str,
        pass: &str,
    ) -> Result<Vec<StreamSummary>, NatsAdminError>;

    /// Delete one stream (and, with it, its consumers) from `user`'s
    /// account. Deleting a stream that is already gone is NOT an error —
    /// the GC is re-entrant after a crash, and a second pass must not
    /// wedge on work the first pass finished.
    async fn delete_stream(
        &self,
        url: &str,
        user: &str,
        pass: &str,
        stream: &str,
    ) -> Result<(), NatsAdminError>;
}

/// What a verify attempt says about the account — not merely whether it
/// worked.
///
/// [`Self::NoAccountJetstream`] exists because the two failures it
/// separates call for OPPOSITE messages: one resolves itself in seconds,
/// the other never resolves at all. Collapsing them (which this function
/// did, as a `bool`, until the memory-budget defect) made a claim whose
/// account had no JetStream sit forever behind "the server may not have
/// reloaded the accounts file yet" — naming as the suspect the one thing
/// that had demonstrably worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserReadiness {
    /// Authenticated, and the account's JetStream API answered.
    Ready,
    /// The verify did not complete, and says nothing more specific than
    /// that. Two ways in, both of them conditions a caller should WAIT
    /// on: the connection was refused (the usual one — the projected
    /// Secret or the server's SIGHUP reload has not caught up with this
    /// user yet, and it clears itself within seconds), or the request
    /// never got a reply (a permissions violation on the reply inbox,
    /// which does not clear itself but is a wiring bug, not a capacity
    /// one). Deliberately NOT [`Self::NoAccountJetstream`]: see that
    /// variant for the measurement that separates them.
    Unverified,
    /// Authenticated — the accounts file HAS this user — but the
    /// account's JetStream API has no responder.
    ///
    /// Measured (podman, nats-server 2.14.3) on the reload path an
    /// over-budget accounts file takes: the server logs
    /// `Error enabling jetstream on configured accounts: insufficient
    /// memory resources available (10028)`, reports
    /// `Reloaded server configuration`, keeps serving — and the affected
    /// accounts' users authenticate normally while `$JS.API.INFO` in
    /// their account has nobody listening. Three states, three distinct
    /// client-side shapes, all three measured against a real server:
    ///
    /// | account state | client sees |
    /// |---|---|
    /// | not in the file yet | `ConnectErrorKind::AuthorizationViolation` |
    /// | in the file, JetStream enabled | a reply on `$JS.API.INFO` |
    /// | in the file, JetStream NOT enabled | `RequestErrorKind::NoResponders` |
    ///
    /// `NoResponders` specifically, never "any request failure": a WRONG
    /// inbox prefix — the other way `verify_user`'s request can fail —
    /// presents as `RequestErrorKind::TimedOut` instead, because the
    /// server does publish that reply and the client is merely not
    /// allowed to subscribe where it landed. Measured the same way, on
    /// the same server, deliberately: the two must not share a
    /// diagnosis.
    NoAccountJetstream,
}

/// What `user` can actually do against the account right now (ADR 0061
/// §8.1 step 4). NEVER propagates an error: a failed verify is often the
/// transient condition (kubelet Secret-projection lag, server reload lag)
/// this check exists to absorb, so it collapses to a [`UserReadiness`]
/// variant — "not ready yet, requeue," with the reason — rather than
/// surfacing `NatsAdminError` as a reconcile failure. Those are
/// different outcomes and only one requeues sensibly: a genuine
/// reconcile error trips backoff/event noise for a condition that
/// resolves itself within seconds on every claim.
pub async fn user_readiness(
    admin: &dyn NatsAdmin,
    url: &str,
    user: &str,
    pass: &str,
    inbox_prefix: &str,
) -> UserReadiness {
    match admin.verify_user(url, user, pass, inbox_prefix).await {
        Ok(()) => UserReadiness::Ready,
        Err(NatsAdminError::Verify { source, .. })
            if source.kind() == async_nats::RequestErrorKind::NoResponders =>
        {
            UserReadiness::NoAccountJetstream
        }
        // Everything else — a refused connection, a timed-out request —
        // is "not ready yet" and says nothing more specific. A TimedOut
        // request in particular must NOT land in the arm above: see
        // [`UserReadiness::NoAccountJetstream`].
        Err(_) => UserReadiness::Unverified,
    }
}

/// Production [`NatsAdmin`] over the `async-nats` crate's client.
/// Connects fresh per call (an infrequent control-plane readiness
/// check, not a hot data path) — mirrors `RedisClient`'s own
/// connect-per-call shape.
#[derive(Default)]
pub struct NatsClient;

#[async_trait]
impl NatsAdmin for NatsClient {
    async fn verify_user(
        &self,
        url: &str,
        user: &str,
        pass: &str,
        inbox_prefix: &str,
    ) -> Result<(), NatsAdminError> {
        // `.user_and_password(...)` (not a `user:pass@host` URL) keeps
        // the password out of any connection string async-nats might
        // echo back in an error — the same reason `redis_client.rs`
        // builds `ConnectionInfo` directly instead of a URL.
        let client = async_nats::ConnectOptions::new()
            .user_and_password(user.to_string(), pass.to_string())
            .custom_inbox_prefix(inbox_prefix)
            .request_timeout(Some(VERIFY_REQUEST_TIMEOUT))
            .connect(url)
            .await
            .map_err(|source| NatsAdminError::Connect {
                url: url.to_string(),
                user: user.to_string(),
                source,
            })?;
        client
            .request(VERIFY_SUBJECT, Vec::new().into())
            .await
            .map(|_| ())
            .map_err(|source| NatsAdminError::Verify {
                url: url.to_string(),
                user: user.to_string(),
                source,
            })
    }

    async fn list_streams(
        &self,
        url: &str,
        user: &str,
        pass: &str,
    ) -> Result<Vec<StreamSummary>, NatsAdminError> {
        use futures::TryStreamExt as _;

        let client = connect_as(url, user, pass).await?;
        let js = async_nats::jetstream::new(client);
        let mut infos = js.streams();
        let mut out = Vec::new();
        while let Some(info) = infos
            .try_next()
            .await
            .map_err(|e| NatsAdminError::Jetstream {
                url: url.to_string(),
                user: user.to_string(),
                op: "STREAM.LIST",
                message: e.to_string(),
            })?
        {
            out.push(StreamSummary {
                name: info.config.name,
                subjects: info.config.subjects,
                max_bytes: info.config.max_bytes,
                bytes: info.state.bytes,
            });
        }
        Ok(out)
    }

    async fn delete_stream(
        &self,
        url: &str,
        user: &str,
        pass: &str,
        stream: &str,
    ) -> Result<(), NatsAdminError> {
        let client = connect_as(url, user, pass).await?;
        let js = async_nats::jetstream::new(client);
        match js.delete_stream(stream).await {
            Ok(_) => Ok(()),
            // Already gone — the GC is re-entrant after a crash, so this
            // is success, not an error. Matched on the SERVER's own error
            // code (`10059 stream not found`), not on a message substring:
            // `DeleteStreamErrorKind` is a type alias for
            // `GetStreamErrorKind` and has no NotFound variant of its own,
            // so the only durable discriminator is the JetStream API code.
            Err(e)
                if matches!(
                    e.kind(),
                    async_nats::jetstream::context::DeleteStreamErrorKind::JetStream(je)
                        if je.error_code()
                            == async_nats::jetstream::ErrorCode::STREAM_NOT_FOUND
                ) =>
            {
                Ok(())
            }
            Err(e) => Err(NatsAdminError::Jetstream {
                url: url.to_string(),
                user: user.to_string(),
                op: "STREAM.DELETE",
                message: e.to_string(),
            }),
        }
    }
}

/// Shared connect for the management calls. Uses `.user_and_password(...)`
/// (never a `user:pass@host` URL) for the same reason
/// [`NatsClient::verify_user`] does, and sets the SAME deliberate request
/// timeout — a permissions violation on a JetStream API call delivers no
/// error signal either, it just never gets a reply.
async fn connect_as(
    url: &str,
    user: &str,
    pass: &str,
) -> Result<async_nats::Client, NatsAdminError> {
    async_nats::ConnectOptions::new()
        .user_and_password(user.to_string(), pass.to_string())
        .request_timeout(Some(VERIFY_REQUEST_TIMEOUT))
        .connect(url)
        .await
        .map_err(|source| NatsAdminError::Connect {
            url: url.to_string(),
            user: user.to_string(),
            source,
        })
}

/// Test double for [`NatsAdmin`]. Mirrors `redis_client::FakeRedis`.
/// `#[cfg(test)]` — compiled only for this crate's own unit tests.
#[cfg(test)]
#[derive(Default)]
pub struct FakeNats {
    pub verify_calls: std::sync::Mutex<Vec<(String, String, String, String)>>,
    /// Whether the NEXT (and every subsequent) `verify_user` call
    /// fails. `false` by default — most tests want a working fake, and
    /// this reads more directly at each call site than an
    /// `Option`-typed "answer" would (there is nothing to answer with;
    /// `verify_user` only ever returns `()` on success).
    pub fails: std::sync::Mutex<bool>,
    /// Whether `verify_user` answers with the "authenticated, but this
    /// account has no JetStream" shape — the over-budget reload state
    /// ([`UserReadiness::NoAccountJetstream`]). Separate from `fails`,
    /// and checked BEFORE it, because the whole point of the variant is
    /// that it is NOT the same failure: a fake that could only answer
    /// "broken" could not tell the two conditions apart either, which is
    /// the bug.
    pub no_account_jetstream: std::sync::Mutex<bool>,
    /// Whether `verify_user` answers with a TIMED-OUT request — the OTHER
    /// post-connect failure (a wrong inbox prefix), which must not be
    /// read as [`UserReadiness::NoAccountJetstream`].
    pub timed_out: std::sync::Mutex<bool>,
    /// What [`NatsAdmin::list_streams`] answers with (2.5e GC).
    pub streams: std::sync::Mutex<Vec<StreamSummary>>,
    /// Every stream name [`NatsAdmin::delete_stream`] was asked to drop,
    /// in call order — the GC's sweep is judged by WHAT it deleted, so
    /// this is the assertion surface, not a log.
    pub deleted_streams: std::sync::Mutex<Vec<String>>,
}

#[cfg(test)]
#[async_trait]
impl NatsAdmin for FakeNats {
    async fn verify_user(
        &self,
        url: &str,
        user: &str,
        pass: &str,
        inbox_prefix: &str,
    ) -> Result<(), NatsAdminError> {
        self.verify_calls.lock().unwrap().push((
            url.to_string(),
            user.to_string(),
            pass.to_string(),
            inbox_prefix.to_string(),
        ));
        if *self.no_account_jetstream.lock().unwrap() {
            return Err(NatsAdminError::Verify {
                url: url.to_string(),
                user: user.to_string(),
                source: async_nats::RequestError::new(async_nats::RequestErrorKind::NoResponders),
            });
        }
        if *self.timed_out.lock().unwrap() {
            return Err(NatsAdminError::Verify {
                url: url.to_string(),
                user: user.to_string(),
                source: async_nats::RequestError::new(async_nats::RequestErrorKind::TimedOut),
            });
        }
        if *self.fails.lock().unwrap() {
            return Err(NatsAdminError::Connect {
                url: url.to_string(),
                user: user.to_string(),
                source: async_nats::ConnectError::new(async_nats::ConnectErrorKind::TimedOut),
            });
        }
        Ok(())
    }

    async fn list_streams(
        &self,
        url: &str,
        user: &str,
        _pass: &str,
    ) -> Result<Vec<StreamSummary>, NatsAdminError> {
        if *self.fails.lock().unwrap() {
            return Err(NatsAdminError::Jetstream {
                url: url.to_string(),
                user: user.to_string(),
                op: "STREAM.LIST",
                message: "fake failure".to_string(),
            });
        }
        Ok(self.streams.lock().unwrap().clone())
    }

    async fn delete_stream(
        &self,
        url: &str,
        user: &str,
        _pass: &str,
        stream: &str,
    ) -> Result<(), NatsAdminError> {
        if *self.fails.lock().unwrap() {
            return Err(NatsAdminError::Jetstream {
                url: url.to_string(),
                user: user.to_string(),
                op: "STREAM.DELETE",
                message: "fake failure".to_string(),
            });
        }
        self.deleted_streams
            .lock()
            .unwrap()
            .push(stream.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_connect_yields_not_ready_not_an_error() {
        // "Not ready" and "error" are different outcomes and only one
        // requeues sensibly (this module's own doc on `user_readiness`)
        // — proved here by the return TYPE being `UserReadiness`, not
        // `Result<UserReadiness, _>`: there is no error path to
        // propagate, which is the property under test, not merely a
        // convenient signature.
        let fake = FakeNats::default();
        *fake.fails.lock().unwrap() = true;
        let ready = user_readiness(&fake, "nats://demo:4222", "u", "pw", "_INBOX_demo_app").await;
        assert_eq!(ready, UserReadiness::Unverified);
    }

    #[tokio::test]
    async fn a_successful_verify_yields_ready() {
        let fake = FakeNats::default();
        let ready = user_readiness(&fake, "nats://demo:4222", "u", "pw", "_INBOX_demo_app").await;
        assert_eq!(ready, UserReadiness::Ready);
    }

    #[tokio::test]
    async fn an_authenticated_user_whose_account_has_no_jetstream_is_its_own_verdict() {
        // The over-budget reload state. Measured against a real server
        // (see `UserReadiness::NoAccountJetstream`): the user
        // authenticates, and `$JS.API.INFO` in its account has no
        // responder. Classifying it as `Unverified` — which the
        // pre-2.5-follow-up `bool` did, for every failure alike — is what
        // made the claim's condition blame the reload.
        let fake = FakeNats::default();
        *fake.no_account_jetstream.lock().unwrap() = true;
        let ready = user_readiness(&fake, "nats://demo:4222", "u", "pw", "_INBOX_demo_app").await;
        assert_eq!(ready, UserReadiness::NoAccountJetstream);
    }

    #[tokio::test]
    async fn a_request_that_merely_timed_out_is_not_the_no_jetstream_verdict() {
        // The does-not-fire half, and the reason the classifier matches
        // on `NoResponders` rather than on "the request failed": a wrong
        // inbox prefix fails the SAME request with `TimedOut` (measured;
        // the server publishes the reply, the client may not subscribe
        // where it lands). A classifier that keyed on the Verify VARIANT
        // alone would report a permanent memory-budget problem for a
        // permissions bug.
        let fake = FakeNats::default();
        *fake.timed_out.lock().unwrap() = true;
        let ready = user_readiness(&fake, "nats://demo:4222", "u", "pw", "_INBOX_demo_app").await;
        assert_eq!(ready, UserReadiness::Unverified);
    }

    #[tokio::test]
    async fn fake_nats_records_each_call() {
        let fake = FakeNats::default();
        fake.verify_user("nats://demo:4222", "u", "pw", "_INBOX_demo_app")
            .await
            .unwrap();
        assert_eq!(
            fake.verify_calls.lock().unwrap().as_slice(),
            &[(
                "nats://demo:4222".to_string(),
                "u".to_string(),
                "pw".to_string(),
                "_INBOX_demo_app".to_string()
            )]
        );
    }

    #[test]
    fn error_messages_never_carry_the_password() {
        let err = NatsAdminError::Connect {
            url: "nats://demo:4222".into(),
            user: "claim_demo_feeder_jetstream".into(),
            source: async_nats::ConnectError::new(
                async_nats::ConnectErrorKind::AuthorizationViolation,
            ),
        };
        let rendered = format!("{err}");
        assert!(rendered.contains("nats://demo:4222"));
        assert!(rendered.contains("claim_demo_feeder_jetstream"));
        // The password never appears anywhere in this variant's fields
        // at all — there is no field to assert absence FROM, which is
        // the guarantee: the type itself cannot leak one.
    }

    /// Verifies ADR 0061 §4.5 for real, against a real server: a claim
    /// user's `subscribe.allow` is `[<app>.>, <inboxPrefix>.>]` — the
    /// DEFAULT `_INBOX.>` tree is NOT in it — so [`NatsClient::verify_user`]
    /// can only succeed if it sets `custom_inbox_prefix` to the claim's
    /// own prefix. Builds the accounts fragment with the REAL
    /// `nats_accounts::render_accounts_file` (not a hand-rolled
    /// parallel config, which could drift from the real format) for one
    /// claim, runs it in a real `nats:2-alpine` server (podman), and
    /// connects as that claim's user.
    ///
    /// **The `include` sits at TOP LEVEL** — see
    /// `nats_accounts::tests::rendered_file_is_valid_nats_config`'s own
    /// doc for the full reasoning (this harness carried the identical
    /// divergence from the real chart's placement, walk-found the same
    /// day: `rendered_file_is_valid_nats_config` failing loudly here would
    /// have been the earlier signal, but both harnesses had it).
    ///
    /// Mutation-tested: removing `.custom_inbox_prefix(inbox_prefix)`
    /// from `NatsClient::verify_user` turns exactly this test red (see
    /// the commit message for the actual result).
    ///
    /// Run: cargo test -p operator-controllers-resourceclaim-provisioner \
    ///        verify_user_needs_the_custom_inbox_prefix -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "needs podman"]
    async fn verify_user_needs_the_custom_inbox_prefix() {
        use crate::nats_accounts::{render_accounts_file, ClaimView};

        let claim = ClaimView {
            namespace: "demo".into(),
            app: "feeder".into(),
            dynamic_streams: false,
            streams: vec![],
            consumes: vec![],
            quota_bytes: 1 << 30,
        };
        let fragment = render_accounts_file(
            std::slice::from_ref(&claim),
            u64::MAX,
            u64::MAX,
            u64::MAX,
            &|_| "verify-pw".to_string(),
        )
        .expect("renders");

        let nats_conf = r#"
port: 4222
jetstream: {
  store_dir: "/tmp/nats-check-store"
}
include "accounts.conf"
"#;

        let dir = std::env::temp_dir().join(format!(
            "nats-verify-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        std::fs::write(dir.join("nats.conf"), nats_conf).expect("write nats.conf");
        std::fs::write(dir.join("accounts.conf"), &fragment).expect("write accounts.conf");

        let container = format!("nats-verify-{}", std::process::id());
        let port = 24222;
        let mount = format!("{}:/etc/nats:ro,Z", dir.display());
        let publish = format!("127.0.0.1:{port}:4222");
        let run = std::process::Command::new("podman")
            .args([
                "run",
                "-d",
                "--rm",
                "--name",
                &container,
                "-p",
                &publish,
                "-v",
                &mount,
                "nats:2-alpine",
                "-c",
                "/etc/nats/nats.conf",
            ])
            .output()
            .expect("run podman — is it installed?");
        assert!(
            run.status.success(),
            "podman run failed: {}",
            String::from_utf8_lossy(&run.stderr)
        );

        let url = format!("127.0.0.1:{port}");
        let user = claim.user();
        let inbox = claim.inbox_prefix();

        // Poll until the server actually accepts connections — no fixed
        // sleep; the server typically comes up in well under a second,
        // but a loaded CI host is not guaranteed to. Each ATTEMPT is
        // itself bounded to 1s: `NatsClient`'s own request timeout is now
        // the deliberate [`VERIFY_REQUEST_TIMEOUT`] (2s, 2.5d Task 6) —
        // when this test was written it was still the unset
        // async-nats library default (10s), and a permissions violation
        // on the reply inbox delivers no error at all — the request
        // simply never gets a reply — so a broken client (this test's
        // whole reason to exist) would otherwise have taken attempts ×
        // 10s to fail instead of attempts × 1s. The per-attempt 1s bound
        // here is TEST-ONLY (wrapping the call, tighter than even the
        // now-2s production default) and stays, so the mutation this
        // test exists to catch still fails for the right reason (no
        // reply ever arrives) at the same speed regardless of which
        // production timeout is configured.
        let mut ready = false;
        for _ in 0..30 {
            let attempt = NatsClient.verify_user(&url, &user, "verify-pw", &inbox);
            if let Ok(Ok(())) =
                tokio::time::timeout(std::time::Duration::from_secs(1), attempt).await
            {
                ready = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }

        let _ = std::process::Command::new("podman")
            .args(["stop", "-t", "1", &container])
            .output();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(ready, "verify_user never succeeded against a real server");
    }

    /// The measurement [`UserReadiness::NoAccountJetstream`] rests on,
    /// pinned against a real server so a NATS upgrade cannot quietly
    /// change it: an accounts file whose accounts jointly promise more
    /// `max_mem` than the server's `max_memory_store`, delivered the way
    /// production delivers one — by SIGHUP, to a running server — leaves
    /// the new account's user AUTHENTICATING NORMALLY with no JetStream
    /// behind it.
    ///
    /// The server does not refuse the file and does not exit. It logs
    /// `Error enabling jetstream on configured accounts: insufficient
    /// memory resources available (10028)`, then `Reloaded server
    /// configuration`, and keeps serving. Nothing on the Kubernetes side
    /// sees a failure; the only client-visible difference is the shape
    /// this test asserts.
    ///
    /// **The fixture deliberately renders with `u64::MAX` budgets**,
    /// which is the one thing production must never do — that is the
    /// point. `render_accounts_file`'s memory clamp exists precisely to
    /// stop this file being written, so the only way to observe what the
    /// server does with it is to bypass the clamp here, on purpose, in a
    /// throwaway container.
    ///
    /// Both directions, on the same server, because the discriminator is
    /// a distinction and not a detection: BEFORE the reload the same user
    /// is `Unverified` (its account is not in the file at all), and
    /// AFTER it the user is `NoAccountJetstream`. A classifier that
    /// collapsed the two would pass one half and fail the other.
    ///
    /// Run: cargo test -p operator-controllers-resourceclaim-provisioner \
    ///        an_over_budget_reload_leaves_the_new_account_authenticating_without_jetstream \
    ///        -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "needs podman"]
    async fn an_over_budget_reload_leaves_the_new_account_authenticating_without_jetstream() {
        use crate::nats_accounts::{render_accounts_file, ClaimView};

        // One claim per namespace, each too small to reach the memory
        // FRACTION, so each account lands on the 64Mi floor: three fit a
        // 192Mi server exactly, and the fourth is the overrun.
        let claim_in = |ns: &str| ClaimView {
            namespace: ns.to_string(),
            app: "app".into(),
            dynamic_streams: false,
            streams: vec![],
            consumes: vec![],
            quota_bytes: 1 << 20,
        };
        let fits: Vec<ClaimView> = ["a", "b", "c"].iter().map(|ns| claim_in(ns)).collect();
        let over: Vec<ClaimView> = ["a", "b", "c", "d"].iter().map(|ns| claim_in(ns)).collect();
        let render = |claims: &[ClaimView]| {
            render_accounts_file(claims, u64::MAX, u64::MAX, u64::MAX, &|_| {
                "budget-pw".to_string()
            })
            .expect("renders")
        };

        // `max_memory_store` mirrors `component_nats.cue`'s
        // `memoryStore.maxSize: "192Mi"` — the number the whole defect is
        // measured against.
        let nats_conf = r#"
port: 4222
jetstream: {
  store_dir: "/tmp/nats-budget-store"
  max_memory_store: 201326592
  max_file_store: 5368709120
}
include "accounts.conf"
"#;

        let dir = std::env::temp_dir().join(format!(
            "nats-budget-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        std::fs::write(dir.join("nats.conf"), nats_conf).expect("write nats.conf");
        std::fs::write(dir.join("accounts.conf"), render(&fits)).expect("write accounts.conf");

        let container = format!("nats-budget-{}", std::process::id());
        let port = 24444;
        let mount = format!("{}:/etc/nats:ro,Z", dir.display());
        let publish = format!("127.0.0.1:{port}:4222");
        let _ = std::process::Command::new("podman")
            .args(["rm", "-f", &container])
            .output();
        let run = std::process::Command::new("podman")
            .args([
                "run",
                "-d",
                "--name",
                &container,
                "-p",
                &publish,
                "-v",
                &mount,
                // The pinned server, not `2-alpine`: this whole test is a
                // claim about ONE server version's reload behaviour, and
                // `component_nats.cue` pins exactly this tag.
                PINNED_NATS_IMAGE,
                "-c",
                "/etc/nats/nats.conf",
            ])
            .output()
            .expect("run podman — is it installed?");
        assert!(
            run.status.success(),
            "podman run failed: {}",
            String::from_utf8_lossy(&run.stderr)
        );

        let url = format!("127.0.0.1:{port}");
        let newcomer = over[3].clone();
        let (nu, ni) = (newcomer.user(), newcomer.inbox_prefix());
        let incumbent = fits[0].clone();
        let (iu, ii) = (incumbent.user(), incumbent.inbox_prefix());

        // Baseline, once the server is up: the three budgeted accounts
        // work, and the not-yet-existing fourth cannot even connect.
        let mut before = UserReadiness::Unverified;
        for _ in 0..50 {
            if user_readiness(&NatsClient, &url, &iu, "budget-pw", &ii).await
                == UserReadiness::Ready
            {
                before = user_readiness(&NatsClient, &url, &nu, "budget-pw", &ni).await;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert_eq!(
            before,
            UserReadiness::Unverified,
            "an account absent from the file must present as a CONNECT failure — if this \
             is anything else, the distinction the classifier draws is not the one the \
             server draws"
        );

        // The reload production performs: rewrite the file, SIGHUP (what
        // the chart's reloader sidecar does when the Secret changes).
        std::fs::write(dir.join("accounts.conf"), render(&over)).expect("rewrite accounts.conf");
        let hup = std::process::Command::new("podman")
            .args(["kill", "--signal", "HUP", &container])
            .output()
            .expect("podman kill --signal HUP");
        assert!(
            hup.status.success(),
            "SIGHUP failed: {}",
            String::from_utf8_lossy(&hup.stderr)
        );

        // Poll until the reload has landed — "landed" meaning the new
        // user can authenticate, which is exactly the half of this that
        // DOES work.
        let mut after = UserReadiness::Unverified;
        for _ in 0..50 {
            after = user_readiness(&NatsClient, &url, &nu, "budget-pw", &ni).await;
            if after != UserReadiness::Unverified {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }

        let logs = std::process::Command::new("podman")
            .args(["logs", &container])
            .output()
            .expect("podman logs");
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&logs.stdout),
            String::from_utf8_lossy(&logs.stderr)
        );
        let _ = std::process::Command::new("podman")
            .args(["rm", "-f", &container])
            .output();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            logs.contains("insufficient memory resources available (10028)"),
            "the server never reported the over-budget accounts — the fixture no longer \
             overruns anything, so what follows would prove nothing:\n{logs}"
        );
        assert!(
            logs.contains("Reloaded server configuration"),
            "the server did not report the reload as SUCCESSFUL; the quietness of this \
             failure is half of what makes it dangerous:\n{logs}"
        );
        assert_eq!(
            after,
            UserReadiness::NoAccountJetstream,
            "an account the server could not enable JetStream on must present as \
             authenticated-without-jetstream, not as a connect failure and not as \
             ready:\n{logs}"
        );
    }

    /// The pinned `nats-server` image exercised by the reload tests below.
    /// Read alongside `platform-stack/cue/component_nats.cue` by
    /// `scripts/upstream-pins.json#image-nats`.
    const PINNED_NATS_IMAGE: &str = "nats:2.14.3-alpine";

    /// Reverse canary for the `nats-0` pod-delete workaround in
    /// `reconcile.rs` (`try_restart_nats_pod_for_memory_reclaim`) and its
    /// `nats-system` `Role`/`RoleBinding` in `rbac.yaml`
    /// (<https://github.com/nats-io/nats-server/issues/5459>, tracked in
    /// `scripts/upstream-pins.json#image-nats`).
    ///
    /// Asserts that removing an account (`ns_demo`, 140Mi `max_mem`) and adding
    /// another (`ns_jsredeploy`, 64Mi `max_mem`) via SIGHUP still triggers
    /// `insufficient memory resources available (10028)` and leaves the new
    /// account in `UserReadiness::NoAccountJetstream`. The day an upstream
    /// release reclaims deleted accounts' `max_mem` on SIGHUP, this test
    /// FAILS loudly so the workaround, Role/RoleBinding, and pin hold are
    /// removed instead of lingering forever.
    ///
    /// Run: cargo test -p operator-controllers-resourceclaim-provisioner \
    ///        removed_account_still_leaks_jetstream_memory_across_sighup_reverse_canary \
    ///        -- --ignored --nocapture
    /// Override image: `APPRAFTER_NATS_CANARY_IMAGE=nats:2.15.4-alpine`
    #[tokio::test]
    #[ignore = "needs podman"]
    async fn removed_account_still_leaks_jetstream_memory_across_sighup_reverse_canary() {
        use crate::nats_accounts::{render_accounts_file, ClaimView};

        let image = std::env::var("APPRAFTER_NATS_CANARY_IMAGE")
            .unwrap_or_else(|_| PINNED_NATS_IMAGE.to_string());

        let old_claim = ClaimView {
            namespace: "demo".into(),
            app: "app".into(),
            dynamic_streams: false,
            streams: vec![],
            consumes: vec![],
            // 1.4Gi file quota => ~140Mi max_mem reservation (10% rule).
            quota_bytes: 1_476_395_000,
        };
        let new_claim = ClaimView {
            namespace: "jsredeploy".into(),
            app: "app".into(),
            dynamic_streams: false,
            streams: vec![],
            consumes: vec![],
            // 192Mi file quota => 64Mi max_mem floor. Fits cleanly inside the
            // 192Mi server store once ns_demo is gone.
            quota_bytes: 201_326_592,
        };
        let render = |claims: &[ClaimView]| {
            render_accounts_file(claims, u64::MAX, u64::MAX, u64::MAX, &|_| {
                "canary-pw".to_string()
            })
            .expect("renders")
        };

        let nats_conf = r#"
port: 4222
jetstream: {
  store_dir: "/tmp/nats-canary-store"
  max_memory_store: 201326592
  max_file_store: 5368709120
}
include "accounts.conf"
"#;

        let dir = std::env::temp_dir().join(format!(
            "nats-sighup-canary-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        std::fs::write(dir.join("nats.conf"), nats_conf).expect("write nats.conf");
        std::fs::write(
            dir.join("accounts.conf"),
            render(std::slice::from_ref(&old_claim)),
        )
        .expect("write initial accounts.conf");

        let container = format!("nats-sighup-canary-{}", std::process::id());
        let port = 24445;
        let mount = format!("{}:/etc/nats:ro,Z", dir.display());
        let publish = format!("127.0.0.1:{port}:4222");
        let _ = std::process::Command::new("podman")
            .args(["rm", "-f", &container])
            .output();
        let run = std::process::Command::new("podman")
            .args([
                "run",
                "-d",
                "--name",
                &container,
                "-p",
                &publish,
                "-v",
                &mount,
                &image,
                "-c",
                "/etc/nats/nats.conf",
            ])
            .output()
            .expect("run podman — is it installed?");
        assert!(
            run.status.success(),
            "podman run failed: {}",
            String::from_utf8_lossy(&run.stderr)
        );

        let url = format!("127.0.0.1:{port}");
        let (ou, oi) = (old_claim.user(), old_claim.inbox_prefix());
        let (nu, ni) = (new_claim.user(), new_claim.inbox_prefix());

        let mut old_ready = false;
        for _ in 0..50 {
            if user_readiness(&NatsClient, &url, &ou, "canary-pw", &oi).await
                == UserReadiness::Ready
            {
                old_ready = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        assert!(old_ready, "initial ns_demo account never became ready");

        std::fs::write(
            dir.join("accounts.conf"),
            render(std::slice::from_ref(&new_claim)),
        )
        .expect("rewrite accounts.conf");
        let hup = std::process::Command::new("podman")
            .args(["kill", "--signal", "HUP", &container])
            .output()
            .expect("podman kill --signal HUP");
        assert!(
            hup.status.success(),
            "SIGHUP failed: {}",
            String::from_utf8_lossy(&hup.stderr)
        );

        let mut after = UserReadiness::Unverified;
        for _ in 0..50 {
            after = user_readiness(&NatsClient, &url, &nu, "canary-pw", &ni).await;
            if after != UserReadiness::Unverified {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }

        let logs = std::process::Command::new("podman")
            .args(["logs", &container])
            .output()
            .expect("podman logs");
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&logs.stdout),
            String::from_utf8_lossy(&logs.stderr)
        );
        let _ = std::process::Command::new("podman")
            .args(["rm", "-f", &container])
            .output();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            logs.contains("insufficient memory resources available (10028)"),
            "UPSTREAM FIXED nats-server SIGHUP removed-account memory reclaim — remove the \
             nats-0 pod-delete workaround in reconcile.rs, the nats-reclaim Role/RoleBinding \
             in rbac.yaml, this canary, and update scripts/upstream-pins.json#image-nats \
             and ADR 0061!\n{logs}"
        );
        assert_eq!(
            after,
            UserReadiness::NoAccountJetstream,
            "UPSTREAM FIXED nats-server SIGHUP removed-account memory reclaim (newcomer is \
             now {after:?}) — remove the nats-0 pod-delete workaround and its nats-system \
             Role/RoleBinding!\n{logs}"
        );
    }
}
