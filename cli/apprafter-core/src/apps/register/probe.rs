// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The anonymous smart-HTTP publicness probe (WI-1083): `platform-cli`'s
//! post-registration publicness check (`is_git_repo_anonymously_public` /
//! `git_probe_verdict`), moved here as the ONE copy of the endpoint policy, the bound
//! and the verdict both surfaces read — never a second interpretation. The desktop's
//! present-mode coverage notice ([`super::execute`]) probes through it after a `Created`
//! write; the CLI's own warn keeps its surface but reads the same URL policy and the
//! same verdict, so a public repo suppresses the credential guidance on BOTH and the
//! rule cannot drift.
//!
//! The wire contract is the CLI's, made safe at the policy boundary: ONE GET of the git
//! smart-HTTP advertisement (`<repo_url>/info/refs?service=git-upload-pack`) with NO
//! credentials — no Authorization header, no agent, no retry — the exact view a
//! credential-less Argo CD repo-server has. [`anonymous_advert_url`] is the boundary:
//! only a NORMAL CANONICAL HTTPS form (reg-name or IPv4 host, an optional digits-only
//! port, a bracketed IPv6 literal with an optional port) is turned into a request URL;
//! a credential-bearing or ambiguous form — userinfo (`user[:pass]@`), a query or
//! fragment, a lookalike or backslash authority, controls or whitespace, any non-`https`
//! scheme, an empty host or a malformed port — is SKIPPED ENTIRELY. The caller shows
//! the notice; nothing is sent, nothing is rewritten into another repo, and no header
//! or token-bearing URL ever leaves the process. Redirects are NEVER followed
//! (`redirects(0)`, both surfaces): a 3xx is an answer and stays one, so a login page
//! behind a redirect can never turn into a 200 verdict and no second request is made.
//! The request is bounded on every step (the core's own network rule, overview §3.4:
//! the whole request, connect, each read and write, and name resolution inside
//! [`ADVERT_TIMEOUT`], the CLI's 5 s). Every HTTP status is an answer (`401`/`403` say
//! the repo is private); a transport failure is `None` and is never a verdict —
//! [`anonymous_advert_is_public`] admits ONLY `200`, so unavailability is never read as
//! privacy, it just fails to suppress the notice. The repo URL is the request's
//! destination and nothing else: no status, URL or transport detail is returned,
//! logged or worded beyond `None`.

use std::time::Duration;

use crate::net::DeadlineResolver;

/// The bound the CLI's own probe carries: 5 s over the whole request (the CLI's
/// `is_git_repo_anonymously_public` builds exactly this). A repo host that never
/// answers cannot hold the post-create notice open — the probe gives up and the notice
/// stays.
pub const ADVERT_TIMEOUT: Duration = Duration::from_secs(5);

/// The exact smart-HTTP advertisement endpoint to fetch for `repo_url` —
/// `<repo_url>/info/refs?service=git-upload-pack` — or `None` when the form is
/// credential-bearing or ambiguous and the probe must be SKIPPED entirely (WI-1083
/// review): appending the advert suffix to a URL that already carries userinfo, a
/// query or a fragment could forward a login, and appending to a lookalike authority
/// could ask another host. Skipped forms: userinfo or `@` anywhere (a credential or a
/// lookalike authority), `?` or `#` anywhere (a query or fragment the suffix would
/// trail), a backslash (an ambiguous separator), ASCII controls or whitespace, any
/// scheme but exactly `https`, an empty host or authority, and a missing, non-digit or
/// out-of-range port. Admitted forms: `https://` + a reg-name/IPv4 host (letters,
/// digits, `.`, `-`, `_`) or a bracketed IPv6 literal (hex, `:`, `.`), an optional
/// digits-only port, then the path verbatim. The suffix is APPENDED — the function
/// never rewrites, redirects or guesses another repo.
pub fn anonymous_advert_url(repo_url: &str) -> Option<String> {
    // Exactly the https scheme — the only shape the coverage policy gates on, and the
    // only one this probe may ask. Other spellings (`http`, `HTTPS`, scheme-less) skip.
    let rest = repo_url.strip_prefix("https://")?;
    // Nothing anywhere in the URL may carry a control character or whitespace — a
    // space or newline in a request line is an injection, not a repo.
    if repo_url
        .bytes()
        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\t')
    {
        return None;
    }
    // One `@` is a userinfo — or a lookalike authority (`trusted@elsewhere`): either
    // way the request would carry credentials or name another host. `?`/`#` mean the
    // input already has a query or fragment for the suffix to trail. `\` is an
    // ambiguous separator (browsers and parsers disagree). All skip.
    if repo_url
        .bytes()
        .any(|b| matches!(b, b'@' | b'?' | b'#' | b'\\'))
    {
        return None;
    }
    // The authority ends at the first path slash (or runs to the end).
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.is_empty() {
        return None;
    }
    if let Some(end) = authority.find(']') {
        // Bracketed IPv6 literal: `[hex:.]` with nothing, or a digits-only port, after.
        if !authority.starts_with('[') {
            return None;
        }
        let host = &authority[1..end];
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        let after = &authority[end + 1..];
        match after.strip_prefix(':') {
            None if after.is_empty() => {}
            Some(port) if advert_port(port) => {}
            _ => return None,
        }
    } else {
        // Reg-name or IPv4: at most one `:`, splitting a non-empty digits-only port.
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            return None;
        }
        if let Some(port) = port {
            if !advert_port(port) {
                return None;
            }
        }
    }
    Some(format!("{repo_url}/info/refs?service=git-upload-pack"))
}

/// A port the probe may dial: 1–5 ASCII digits that name a real port. Anything else
/// (`:`, `+80`, `99999`, empty) is not a canonical form and skips the probe.
fn advert_port(port: &str) -> bool {
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok()
}

/// Map a git smart-HTTP probe status to a publicness verdict — the CLI's own rule
/// (`git_probe_verdict`), the ONE copy both surfaces read: `Some(200)` is an anonymously
/// public repo, so a credential-less client — Argo CD's repo-server included — can
/// clone it and the credential guidance would be noise. Every other status (401/403 =
/// auth required, a 3xx = moved or behind a login wall, anything else unexplained) and
/// a transport failure (`None`) is NOT proof of publicness: the notice stays. Never the
/// opposite error — an unavailable repo must not be called private, and a private one
/// must not be called public.
pub fn anonymous_advert_is_public(status: Option<u16>) -> bool {
    matches!(status, Some(200))
}

/// The real transport (WI-1083): the anonymous GET of the given ADVERT REQUEST URL —
/// exactly what [`anonymous_advert_url`] returns for the repo; the caller applies the
/// policy and skips the call for skipped forms, so this function's only production
/// caller is the notice gate in [`super::execute`]. Bounded by [`ADVERT_TIMEOUT`] on
/// every step; redirects are NEVER followed (`redirects(0)`): a 3xx comes back as its
/// own status and no second request is made, so no redirect chain can carry the
/// request elsewhere or turn a login page into a 200. `Some(status)` is whatever HTTP
/// answered — any status is an answer, `401`/`403` included; `None` is the transport's
/// own failure — refused, reset, timed out — and is never a verdict. Best-effort by
/// contract: the caller treats every answer as advisory and never turns a successful
/// write into a failure over it.
pub fn anonymous_advert_status(advert_url: &str) -> Option<u16> {
    advert_status_bounded(advert_url, ADVERT_TIMEOUT)
}

/// [`anonymous_advert_status`] with an explicit bound — the tests' handle for proving
/// the bound is enforced (a server that never answers answers `None` at the deadline)
/// without spending the production timeout in a suite. Crate-internal: production has
/// exactly one bound.
pub(crate) fn advert_status_bounded(advert_url: &str, timeout: Duration) -> Option<u16> {
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .resolver(DeadlineResolver::new(timeout))
        .redirects(0)
        .build();
    match agent.get(advert_url).call() {
        Ok(resp) => Some(resp.status()),
        Err(ureq::Error::Status(code, _)) => Some(code),
        Err(ureq::Error::Transport(_)) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Instant;

    use super::{
        advert_status_bounded, anonymous_advert_is_public, anonymous_advert_url, ADVERT_TIMEOUT,
    };

    /// The endpoint is the exact smart-HTTP advert path, appended verbatim — the URL a
    /// git client fetches first.
    #[test]
    fn the_advert_url_is_the_exact_smart_http_advert() {
        assert_eq!(
            anonymous_advert_url("https://github.com/foo/bar").expect("canonical"),
            "https://github.com/foo/bar/info/refs?service=git-upload-pack"
        );
        assert_eq!(
            anonymous_advert_url("https://gitlab.com/org/repo").expect("canonical"),
            "https://gitlab.com/org/repo/info/refs?service=git-upload-pack"
        );
    }

    /// Normal canonical HTTPS passes the boundary — plain hosts, an explicit port, and
    /// bracketed IPv6 literals with and without a port — each appended verbatim.
    #[test]
    fn canonical_https_forms_pass_including_ports_and_ipv6() {
        for url in [
            "https://github.com/foo/bar",
            "https://git.example.com:8443/team/repo",
            "https://[2001:db8::1]/org/repo",
            "https://[::1]:8080/repo",
            "https://a-b_c.d-e",
        ] {
            assert_eq!(
                anonymous_advert_url(url).expect(url),
                format!("{url}/info/refs?service=git-upload-pack"),
                "{url}"
            );
        }
    }

    /// Credential-bearing and ambiguous forms SKIP the probe entirely: no request URL
    /// is built, so no header, no token-bearing URL and no guessed other repo can ever
    /// leave the process. Each of these would either forward a login, trail the advert
    /// suffix after a query, name another host, or simply is not a canonical https
    /// remote.
    #[test]
    fn credential_bearing_and_ambiguous_forms_skip_entirely() {
        for url in [
            // Userinfo — a credential the request must never carry.
            "https://user:token@github.com/foo/bar",
            "https://git@github.com/foo/bar",
            // A lookalike authority: everything before the `@` is a login, the request
            // would go to evil.example.
            "https://github.com@evil.example/repo",
            // Query or fragment: the advert suffix would trail it.
            "https://github.com/foo/bar?ref=main",
            "https://github.com/foo/bar#readme",
            // Ambiguous separators and injections.
            "https://github.com\\@evil/repo",
            "https://github.com/foo bar",
            "https://github.com/foo\n/bar",
            // Not exactly https.
            "http://github.com/foo/bar",
            "HTTPS://github.com/foo/bar",
            "git@github.com:foo/bar",
            "ssh://git@github.com/foo/bar",
            // Broken authority or port.
            "https:///foo/bar",
            "https://:8443/repo",
            "https://host:/repo",
            "https://host:abc/repo",
            "https://host:99999/repo",
            "https://host:80/repo/x@y",
            // A percent-encoded host is not a host name this policy can vouch for.
            "https://gh%2Fhost/repo",
        ] {
            assert_eq!(anonymous_advert_url(url), None, "{url}");
        }
    }

    /// The verdict is the CLI's own: ONLY 200 is public. 401/403 are private; a 3xx is
    /// an answer (and never followed); every other status and a transport failure
    /// (`None`) keep the notice — unavailability is never read as privacy.
    #[test]
    fn only_200_is_public() {
        for (status, public) in [
            (Some(200), true),
            (Some(201), false),
            (Some(301), false),
            (Some(302), false),
            (Some(400), false),
            (Some(401), false),
            (Some(403), false),
            (Some(404), false),
            (Some(500), false),
            (None, false),
        ] {
            assert_eq!(anonymous_advert_is_public(status), public, "{status:?}");
        }
    }

    /// What the client sent on one loopback exchange — the request line and every
    /// header line, lowercased for the header assertions.
    fn request_head(head: &str) -> Vec<String> {
        head.lines().map(str::to_ascii_lowercase).collect()
    }

    /// One owned loopback exchange: bind 127.0.0.1:0, answer ONE request with a
    /// canned advert-shaped body under `status_line`, and return the port plus a
    /// handle carrying the request head the client sent. Owned loopback inside the
    /// sandbox — the only real traffic a test may make.
    fn serve_advert(status_line: &'static str) -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback bind");
        let port = listener.local_addr().expect("local addr").port();
        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut head = String::new();
            let mut buf = [0u8; 1024];
            while !head.contains("\r\n\r\n") {
                let n = match sock.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                head.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let body = "001e# service=git-upload-pack\n0000";
            let reply = format!(
                "{status_line}\r\n\
                 Content-Type: application/x-git-upload-pack-advertisement\r\n\
                 Content-Length: {}\r\n\
                 \r\n\
                 {body}",
                body.len(),
            );
            let _ = sock.write_all(reply.as_bytes());
            let _ = sock.flush();
            head
        });
        (port, handle)
    }

    /// The real transport over the loopback fixture: the plain request is the EXACT
    /// advert endpoint, carries NO Authorization header — and no token-bearing URL
    /// could have been the input that built it (the policy tests above skip those) —
    /// and the 200 the fixture answers is the publicness verdict. The loopback fixture
    /// is plain HTTP (no TLS cert); the transport layer takes the final request URL as
    /// given — the policy→transport composition (exact suffix appended) is pinned by
    /// the pure tests above and by the execute gate's own tests.
    static LOOPBACK_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_transport_asks_the_exact_advert_without_credentials_and_reads_the_200() {
        let _guard = LOOPBACK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (port, handle) = serve_advert("HTTP/1.1 200 OK");
        let url = format!("http://127.0.0.1:{port}/repo.git/info/refs?service=git-upload-pack");
        let status = advert_status_bounded(&url, ADVERT_TIMEOUT);
        let head = handle.join().expect("server thread");
        assert_eq!(status, Some(200), "{head}");
        assert!(anonymous_advert_is_public(status));
        let lines = request_head(&head);
        let request_line = lines.first().map(String::as_str).expect("request line");
        assert_eq!(
            request_line, "get /repo.git/info/refs?service=git-upload-pack http/1.1",
            "{head}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("authorization:")),
            "the probe sent credentials: {head}"
        );
    }

    /// A 401 is an ANSWER, not a failure — and it is never public.
    #[test]
    fn a_401_advert_is_an_answer_and_never_public() {
        let _guard = LOOPBACK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (port, handle) = serve_advert("HTTP/1.1 401 Unauthorized");
        let url = format!("http://127.0.0.1:{port}/private.git/info/refs?service=git-upload-pack");
        let status = advert_status_bounded(&url, ADVERT_TIMEOUT);
        handle.join().expect("server thread");
        assert_eq!(status, Some(401));
        assert!(!anonymous_advert_is_public(status));
    }

    /// Redirects are NEVER followed: a 302 pointing at a second listener is answered
    /// as `Some(302)` — never turned into a 200 — and the second listener records NO
    /// connection at all, so a login page behind a redirect can neither become the
    /// verdict nor receive the request.
    #[test]
    fn a_redirect_is_an_answer_never_followed_and_reaches_nowhere() {
        let _guard = LOOPBACK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let elsewhere = TcpListener::bind("127.0.0.1:0").expect("loopback bind");
        let elsewhere_port = elsewhere.local_addr().expect("local addr").port();
        let origin = TcpListener::bind("127.0.0.1:0").expect("loopback bind");
        let origin_port = origin.local_addr().expect("local addr").port();
        let server = thread::spawn(move || {
            let (mut sock, _) = origin.accept().expect("accept");
            let mut head = String::new();
            let mut buf = [0u8; 1024];
            while !head.contains("\r\n\r\n") {
                let n = match sock.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                head.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let reply = format!(
                "HTTP/1.1 302 Found\r\n\
                 Location: http://127.0.0.1:{elsewhere_port}/login\r\n\
                 Content-Length: 0\r\n\
                 \r\n"
            );
            let _ = sock.write_all(reply.as_bytes());
            let _ = sock.flush();
        });
        let url =
            format!("http://127.0.0.1:{origin_port}/repo.git/info/refs?service=git-upload-pack");
        let status = advert_status_bounded(&url, ADVERT_TIMEOUT);
        server.join().expect("server thread");
        // The 3xx is the answer — and it is NOT public.
        assert_eq!(status, Some(302), "a redirect was turned into a verdict");
        assert!(!anonymous_advert_is_public(status));
        // Nothing connected to the redirect target: give the (impossible) follow-up
        // connection time to arrive, then prove the listener never accepted one.
        thread::sleep(std::time::Duration::from_millis(150));
        elsewhere
            .set_nonblocking(true)
            .expect("nonblocking listener");
        assert!(
            elsewhere.accept().is_err(),
            "the probe FOLLOWED the redirect and connected to the target"
        );
    }

    /// A port nothing listens on is the transport's own failure: `None`, never a
    /// verdict, never a panic.
    #[test]
    fn a_dead_port_is_a_transport_failure_never_a_verdict() {
        let _guard = LOOPBACK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback bind");
        let port = listener.local_addr().expect("local addr").port();
        drop(listener);
        let url = format!("http://127.0.0.1:{port}/repo.git/info/refs?service=git-upload-pack");
        let status = advert_status_bounded(&url, ADVERT_TIMEOUT);
        assert_eq!(status, None);
        assert!(!anonymous_advert_is_public(status));
    }

    /// The bound is enforced: a server that accepts and never answers is given up on at
    /// the deadline (`None`), not waited on forever — the probe cannot hold a
    /// post-create notice open.
    #[test]
    fn a_silent_server_is_given_up_on_at_the_bound() {
        let _guard = LOOPBACK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback bind");
        let port = listener.local_addr().expect("local addr").port();
        let hole = thread::spawn(move || {
            let (_sock, _) = listener.accept().expect("accept");
            // Hold the socket open past the client's bound, then drop it.
            thread::sleep(std::time::Duration::from_secs(2));
        });
        let started = Instant::now();
        let url = format!("http://127.0.0.1:{port}/repo.git/info/refs?service=git-upload-pack");
        let status = advert_status_bounded(&url, std::time::Duration::from_millis(300));
        let elapsed = started.elapsed();
        assert_eq!(status, None, "a silent server became a verdict");
        assert!(
            elapsed < std::time::Duration::from_secs(4),
            "the probe waited {elapsed:?} past its 300 ms bound"
        );
        hole.join().expect("server thread");
    }
}
