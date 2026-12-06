// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The ONE bounded, fail-closed secret-redaction primitive (std-only: no deps, no
//! `unsafe`, no I/O/clock/env/network), moved here from
//! `desktop/src-tauri/src/notifier/redact.rs` (WI-1157) so the notifier's message heads
//! and the registration diagnostics that cross IPC are redacted by the SAME code, never
//! two drift-prone copies. The notifier consumes [`redact`] and [`message_head`] through
//! its own thin re-export shim, whose established tests run UNCHANGED against this
//! module — base [`redact`]'s pipeline and outputs are therefore FROZEN: byte-identical
//! to the notifier's established behavior.
//!
//! [`redact`]: PEM blocks (BEGIN/END, case-insensitive) removed whole; URL userinfo
//! stripped for ANY `prefix://` shape (host kept); Bearer credentials, multi-dot `eyJ`
//! JWT/JWE shapes and base64-alphabet runs ≥ 64 bytes redacted independently of key
//! parsing; sensitive keys (`token`, `password`, `passwd`, `secret`, `authorization`,
//! `access_token`, `api_key`, `client_key_data`, `client_secret` — case-insensitive,
//! `-`→`_`, glued/camel suffixes) have their values consumed, and a bare value consumes
//! the REST OF INPUT because a plain YAML scalar can continue on later lines —
//! documented over-redaction, fail-closed. Inputs over [`MAX_INPUT_BYTES`] and outputs
//! over [`MAX_OUTPUT_BYTES`] fail closed to the single stable [`REDACTED`] marker, so
//! `redact` is idempotent on every output. Over-redaction is bounded and documented;
//! there is NO all-secrets guarantee.
//!
//! [`redact_diagnostic`] is the WI-1157 variant for FREE DIAGNOSTIC TEXT crossing IPC
//! (an Argo CD condition message): the same pipeline PLUS the one named gap a userinfo
//! strip alone leaves open — a URL's query and fragment are cut and marked (`?token=…`,
//! `?sig=…`, `#…`), `display_repo_url`'s rule applied to free text. The whole input is
//! redacted as ONE scan, so a multiline credential field keeps its fail-closed state
//! across lines and a benign multiline remedy — no sensitive key anywhere in it — rides
//! through byte-intact, lines and all.

/// The single stable, idempotent marker.
pub const REDACTED: &str = "[redacted]";
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// The sanitized result must stay within the same 64 KiB bound as the input;
/// any expansion past it fails closed to the whole marker, idempotently.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const HEAD_MAX_CHARS: usize = 160;

/// The notifier's established whole-input redaction. Its pipeline and outputs are
/// FROZEN — the notifier's tests run unchanged against this module.
pub fn redact(input: &str) -> String {
    if input.len() > MAX_INPUT_BYTES {
        return REDACTED.to_string();
    }
    scan_pipeline(&redact_url_userinfo(&redact_pem_blocks(input)))
}

/// The WI-1157 diagnostic variant: [`redact`]'s pipeline plus the signed-query/fragment
/// cut, for free diagnostic text (Argo CD condition messages) crossing IPC — a userinfo
/// strip alone would leave ordinary signed-query credentials exposed.
pub fn redact_diagnostic(input: &str) -> String {
    if input.len() > MAX_INPUT_BYTES {
        return REDACTED.to_string();
    }
    scan_pipeline(&redact_url_query(&redact_url_userinfo(&redact_pem_blocks(
        input,
    ))))
}

pub fn message_head(input: &str) -> String {
    let collapsed = redact(input)
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ");
    if collapsed.chars().count() <= HEAD_MAX_CHARS {
        return collapsed;
    }
    collapsed.chars().take(HEAD_MAX_CHARS).collect()
}

fn scan_pipeline(stage: &str) -> String {
    let b = stage.as_bytes();
    let mut out = String::with_capacity(stage.len() + 16);
    let mut rest = false;
    let mut i = 0;
    while i < b.len() {
        if rest || out.len() > MAX_OUTPUT_BYTES {
            return REDACTED.to_string();
        }
        if try_bearer(stage, b, &mut i, &mut out)
            || try_jwt(stage, b, &mut i, &mut out)
            || try_b64(stage, b, &mut i, &mut out)
            || try_kv(stage, b, &mut i, &mut out, &mut rest)
        {
            continue;
        }
        let ch = stage[i..].chars().next().expect("non-empty remainder");
        out.push(ch);
        i += ch.len_utf8();
    }
    if out.len() > MAX_OUTPUT_BYTES {
        return REDACTED.to_string();
    }
    out
}

fn redact_pem_blocks(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("-----begin ") {
        let begin = pos + rel;
        out.push_str(&input[pos..begin]);
        let label_area = begin + "-----begin ".len();
        let Some(close) = lower[label_area..]
            .find("-----")
            .map(|p| label_area + p)
            .filter(|&p| p > label_area)
        else {
            out.push_str(REDACTED);
            return out;
        };
        let needle = format!("\n-----end {}-----", &lower[label_area..close]);
        let end = match lower[close..].find(&needle) {
            Some(p) => close + p + needle.len(),
            None => input.len(),
        };
        out.push_str(REDACTED);
        pos = end;
    }
    out.push_str(&input[pos..]);
    out
}

fn redact_url_userinfo(input: &str) -> String {
    let b = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(rel) = input[pos..].find("://") {
        let sep = pos + rel;
        let mut start = sep;
        while start > pos
            && (b[start - 1].is_ascii_alphanumeric() || matches!(b[start - 1], b'+' | b'.' | b'-'))
        {
            start -= 1;
        }
        let mut end = sep + 3;
        while end < b.len() && !matches!(b[end], b'/' | b'?' | b'#' | b' ' | b'\t' | b'\n' | b'\r')
        {
            end += 1;
        }
        match input[sep + 3..end].rfind('@') {
            Some(at_rel) => {
                out.push_str(&input[pos..sep]);
                out.push_str(&format!("://{REDACTED}@"));
                pos = sep + 3 + at_rel + 1;
            }
            None => {
                out.push_str(&input[pos..end]);
                pos = end;
            }
        }
    }
    out.push_str(&input[pos..]);
    out
}

/// The WI-1157 delta: every `://` URL's query and fragment — where a credential can
/// hide (`?token=…`, `?sig=…`, `#…`) — is cut and marked, `display_repo_url`'s rule
/// applied to free text. The URL token runs to the first whitespace; text after it is
/// untouched. Base [`redact`] deliberately does NOT take this pass: the notifier's
/// outputs are frozen.
fn redact_url_query(input: &str) -> String {
    let b = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(rel) = input[pos..].find("://") {
        let sep = pos + rel;
        let mut end = sep;
        while end < b.len() && !matches!(b[end], b' ' | b'\t' | b'\n' | b'\r') {
            end += 1;
        }
        match input[sep..end].find(['?', '#']) {
            Some(q_rel) => {
                let at = sep + q_rel;
                out.push_str(&input[pos..at]);
                out.push('?');
                out.push_str(REDACTED);
                pos = end;
            }
            None => {
                out.push_str(&input[pos..end]);
                pos = end;
            }
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn try_bearer(stage: &str, b: &[u8], i: &mut usize, out: &mut String) -> bool {
    let at = *i;
    if b.len() - at < 6
        || !stage.is_char_boundary(at + 6)
        || !stage[at..at + 6].eq_ignore_ascii_case("bearer")
    {
        return false;
    }
    if (at != 0 && is_b64_byte(b[at - 1]))
        || !stage[at + 6..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
    {
        return false;
    }
    out.push_str(&stage[at..at + 6]);
    let j = skip_uws(stage, at + 6);
    let mut k = j;
    while let Some(c) = stage[k..].chars().next() {
        if is_bearer_stop(c) {
            break;
        }
        k += c.len_utf8();
    }
    out.push_str(&stage[at + 6..j]);
    if k > j {
        out.push_str(REDACTED);
    }
    *i = k;
    true
}

fn try_jwt(stage: &str, b: &[u8], i: &mut usize, out: &mut String) -> bool {
    let at = *i;
    if b.len() - at < 3 || !stage.is_char_boundary(at + 3) || &stage[at..at + 3] != "eyJ" {
        return false;
    }
    if at != 0 && is_b64_byte(b[at - 1]) {
        return false;
    }
    let mut k = at;
    while k < b.len() && (is_b64_byte(b[k]) || b[k] == b'.') {
        k += 1;
    }
    let token = &stage[at..k];
    // Credential-looking malformed/terminal-dot forms are private too: a
    // stricter parser must not turn a trailing period into a disclosure bypass.
    let shaped = token.matches('.').count() >= 2;
    if !shaped {
        return false;
    }
    out.push_str(REDACTED);
    *i = k;
    true
}

fn try_b64(stage: &str, b: &[u8], i: &mut usize, out: &mut String) -> bool {
    let mut end = *i;
    while end < b.len() && is_b64_byte(b[end]) {
        end += 1;
    }
    if end - *i < 64 {
        return false;
    }
    out.push_str(REDACTED);
    *i = end;
    // The scan only crosses ASCII bytes, so both offsets are UTF-8 boundaries.
    debug_assert!(stage.is_char_boundary(end));
    true
}

fn try_kv(stage: &str, b: &[u8], i: &mut usize, out: &mut String, rest: &mut bool) -> bool {
    let Some((key_start, key_end, consumed)) = parse_key(b, *i) else {
        return false;
    };
    let norm = stage[key_start..key_end]
        .to_ascii_lowercase()
        .replace('-', "_");
    let j = skip_uws(stage, consumed);
    if j >= b.len() || (b[j] != b':' && b[j] != b'=') || !is_sensitive_key(&norm) {
        // Do not skip quoted/non-key spans: the next byte may begin an
        // independently recognizable credential run inside that text.
        return false;
    }
    let k = skip_uws(stage, j + 1);
    if k >= b.len() || b[k] == b'|' || b[k] == b'>' {
        // Ambiguous (empty inline value or YAML block scalar): the value is
        // somewhere ahead in unbounded shape -> fail closed over the rest.
        *rest = true;
        return true;
    }
    if b[k] == b'"' || b[k] == b'\'' {
        out.push_str(&stage[*i..k]);
        *i = k;
        match quoted_end(b, k + 1, b[k]) {
            Some(close) => {
                out.push(b[k] as char);
                out.push_str(REDACTED);
                out.push(b[k] as char);
                *i = close + 1;
            }
            None => {
                out.push_str(REDACTED);
                *rest = true;
            }
        }
        return true;
    }
    // A bare value has no trustworthy terminator in free text: YAML plain
    // scalars can continue on indented, tabbed or Unicode-separated lines.
    // Keep the safe prefix and key, but never resume on an unparsed tail.
    out.push_str(&stage[*i..j + 1]);
    if k > j + 1 {
        out.push(' ');
    }
    out.push_str(REDACTED);
    *i = b.len();
    true
}

fn skip_uws(stage: &str, mut i: usize) -> usize {
    while let Some(c) = stage[i..].chars().next() {
        if !c.is_whitespace() {
            break;
        }
        i += c.len_utf8();
    }
    i
}

fn quoted_end(b: &[u8], mut m: usize, quote: u8) -> Option<usize> {
    while m < b.len() {
        m += match b[m] {
            b'\\' if m + 1 < b.len() => 2,
            q if q == quote && m + 1 < b.len() && b[m + 1] == quote => 2,
            q if q == quote => return Some(m),
            _ => 1,
        };
    }
    None
}

fn parse_key(b: &[u8], i: usize) -> Option<(usize, usize, usize)> {
    let quoted = matches!(b[i], b'"' | b'\'');
    let mut p = i + usize::from(quoted);
    let start = p;
    while p < b.len() && (b[p].is_ascii_alphanumeric() || matches!(b[p], b'_' | b'-')) {
        p += 1;
    }
    if p == start || (quoted && (p >= b.len() || !matches!(b[p], b'"' | b'\''))) {
        return None;
    }
    Some((start, p, p + usize::from(quoted)))
}

const SENSITIVE_KEYS: &[&str] = &[
    "token",
    "password",
    "passwd",
    "secret",
    "authorization",
    "access_token",
    "api_key",
    "client_key_data",
    "client_secret",
];

fn is_sensitive_key(norm: &str) -> bool {
    if SENSITIVE_KEYS.contains(&norm) {
        return true;
    }
    // Glued/camelCase suffixes: `userPassword`, `apiToken`, `dbClientSecret`.
    SENSITIVE_KEYS.iter().any(|k| norm.ends_with(k))
}

fn is_b64_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=' | b'_' | b'-')
}

fn is_bearer_stop(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '}' | '[')
}

#[cfg(test)]
mod tests {
    use super::{message_head, redact, redact_diagnostic, REDACTED};

    #[test]
    fn base_redact_keeps_the_notifiers_frozen_behavior() {
        // The notifier's outputs are frozen: a non-sensitive URL query passes through
        // base `redact` untouched — only `redact_diagnostic` takes the cut.
        assert_eq!(
            redact("see https://git.example/acme/web?ver=1 for the tree"),
            "see https://git.example/acme/web?ver=1 for the tree"
        );
        // …while a SENSITIVE query value is still consumed by the key rule, fail-closed
        // over the rest, exactly as the notifier always answered.
        assert_eq!(
            redact("clone of https://git.example/acme/web?token=sekret failed; re-sync"),
            format!("clone of https://git.example/acme/web?token={REDACTED}"),
        );
    }

    #[test]
    fn url_userinfo_is_stripped_and_the_host_stays() {
        assert_eq!(
            redact_diagnostic("failed to clone https://deploy:sekret@git.example/acme/web — retry"),
            format!("failed to clone https://{REDACTED}@git.example/acme/web — retry"),
        );
        // scp-style has no `://` and rides whole.
        assert_eq!(
            redact_diagnostic("git@host.example:acme/web.git refused"),
            "git@host.example:acme/web.git refused"
        );
    }

    #[test]
    fn a_signed_query_is_cut_where_a_credential_can_hide() {
        // The userinfo strip alone would leave `?token=…` / `?sig=…` standing; the
        // diagnostic pass cuts the whole tail, and the text after the URL survives.
        assert_eq!(
            redact_diagnostic(
                "clone of https://git.example/acme/web?token=sekret&sig=abc failed; re-sync"
            ),
            format!("clone of https://git.example/acme/web?{REDACTED} failed; re-sync"),
        );
        assert_eq!(
            redact_diagnostic("manifest at https://git.example/acme/web#frag refused"),
            format!("manifest at https://git.example/acme/web?{REDACTED} refused"),
        );
    }

    #[test]
    fn authorization_and_sensitive_keys_fail_closed_on_their_line_of_input() {
        assert_eq!(
            redact_diagnostic(
                "probe sent Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1In0.sig"
            ),
            format!("probe sent Authorization: {REDACTED}"),
        );
        assert_eq!(
            redact_diagnostic("stamped apprafter_token: super-secret-value over the quota"),
            format!("stamped apprafter_token: {REDACTED}"),
        );
    }

    #[test]
    fn pem_blocks_go_whole_and_an_unterminated_one_fails_closed() {
        let message = "operator key\n-----BEGIN PRIVATE KEY-----\nabc123def456\n-----END PRIVATE KEY-----\nrequeue later";
        assert_eq!(
            redact_diagnostic(message),
            format!("operator key\n{REDACTED}\nrequeue later"),
        );
        assert_eq!(
            redact_diagnostic("-----BEGIN RSA PRIVATE KEY----- and then nothing"),
            REDACTED.to_string(),
        );
    }

    #[test]
    fn redaction_is_idempotent_on_its_own_output() {
        let once =
            redact_diagnostic("clone https://u:p@host/x?token=t failed; Bearer eyJ.a.b stale");
        let twice = redact_diagnostic(&once);
        assert_eq!(once, twice, "{once}");
    }

    #[test]
    fn a_benign_multiline_remedy_rides_byte_intact_through_the_whole_scan() {
        // The WI-1157 rule the per-line pass could not give: the whole diagnostic is
        // ONE scan, and text with NO credential shape anywhere in it — the sentinel
        // line, the failing-workload table, the interior blank, the remedy — comes out
        // byte-identical, lines and all.
        let benign = "::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment\n\
                      \x20 web   declares: production\n\
                      \x20 cms   declares: staging\n\
                      \n\
                      Remedy: give every workload the same spec.environment, then re-sync.";
        assert_eq!(redact_diagnostic(benign), benign);
    }
}
