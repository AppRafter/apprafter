// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Bounded, fail-closed message-head redaction primitive (std-only, UNWIRED):
//! nothing outside this file + its test module references it; no deps, no
//! `unsafe`, no I/O/clock/env/network; conservative INTERNAL default, NOT an
//! owner product ruling. [`REDACTED`] = the single stable idempotent marker.
//! V3 STRUCTURE: ONE whole-input scan — there is NO line splitting and no
//! per-line exceptions. Sensitive key/value consumption crosses the entire
//! string over Unicode whitespace (CR, LF, tab, NBSP, VT, FF, U+3000,
//! U+2028, U+2029, ... are separators, never inline values), quoted values
//! are consumed across newlines as one unit, and a genuinely ambiguous value
//! (empty inline, `|`/`>` block indicator, unterminated quote) fails closed
//! over the REST OF INPUT. Inputs >[`MAX_INPUT_BYTES`] and sanitized outputs
//! that would exceed [`MAX_OUTPUT_BYTES`] fail closed to the whole marker, so
//! `redact` is idempotent on every output. PEM BEGIN/END matching is
//! CASE-INSENSITIVE (privacy over RFC strictness); URL userinfo is stripped
//! for ANY `prefix://` shape, including empty, malformed or digit-leading
//! prefixes (host kept; last `@` before `/` `?` `#` or whitespace). Credential
//! keys match case-insensitively (`-`→`_`) EXACT or as GLUED/camel suffixes —
//! token, password, passwd, secret, authorization, access_token, api_key,
//! client_key_data, client_secret (`userPassword`, `apiToken`,
//! `dbClientSecret` all match); a bare value consumes the entire remainder
//! because plain YAML scalars may continue on later lines. ASCII credential
//! key labels only are recognized; translated/non-ASCII labels are outside
//! this finite grammar. `Bearer` credentials, conservative multi-dot `eyJ`
//! shapes (including malformed/terminal-dot forms) and every base64-alphabet
//! run >=64 bytes are redacted, independently of key parsing. Over-redaction is
//! bounded and documented; there is NO all-secrets guarantee. [`message_head`]
//! redacts the ENTIRE input first, then collapses Unicode whitespace, trims
//! and caps at [`HEAD_MAX_CHARS`] Unicode scalars (never rejoining a leaked
//! tail). Desktop rustup-1.98 compatibility and module wiring are UNVERIFIED.
pub(crate) const REDACTED: &str = "[redacted]";
pub(crate) const MAX_INPUT_BYTES: usize = 64 * 1024;
/// The sanitized result must stay within the same 64 KiB bound as the input;
/// any expansion past it fails closed to the whole marker, idempotently.
pub(crate) const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub(crate) const HEAD_MAX_CHARS: usize = 160;
pub(crate) fn redact(input: &str) -> String {
    if input.len() > MAX_INPUT_BYTES {
        return REDACTED.to_string();
    }
    let stage = redact_url_userinfo(&redact_pem_blocks(input));
    let b = stage.as_bytes();
    let mut out = String::with_capacity(stage.len() + 16);
    let mut rest = false;
    let mut i = 0;
    while i < b.len() {
        if rest || out.len() > MAX_OUTPUT_BYTES {
            return REDACTED.to_string();
        }
        if try_bearer(&stage, b, &mut i, &mut out)
            || try_jwt(&stage, b, &mut i, &mut out)
            || try_b64(&stage, b, &mut i, &mut out)
            || try_kv(&stage, b, &mut i, &mut out, &mut rest)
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
pub(crate) fn message_head(input: &str) -> String {
    let collapsed = redact(input)
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ");
    if collapsed.chars().count() <= HEAD_MAX_CHARS {
        return collapsed;
    }
    collapsed.chars().take(HEAD_MAX_CHARS).collect()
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
#[path = "redact_tests.rs"]
mod tests;
