// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Comprehensive tests for the standalone redaction primitive in `super`.
//!
//! Coverage (finite, documented):
//! - stable marker, benign preservation (anti "always marker" guard), empty input;
//! - fail-closed oversize input (whole marker, secret TAIL never leaks) and the
//!   exact 64 KiB byte boundary;
//! - PEM blocks: complete, multiple, unterminated, label mismatch;
//! - URL userinfo: scheme/host split, case-insensitive scheme, encoded `@`,
//!   `?`/`#` terminators, URL without userinfo untouched;
//! - credential key:value / key=value shapes: bare, spaced, uppercase, quoted
//!   JSON/YAML values, escaped quotes, suffix keys, multiline/block-scalar
//!   values (a bare value consumes the rest of the input because a plain
//!   YAML scalar can continue on later lines — documented over-redaction);
//! - Bearer credentials, bare JWT/JWE shapes (short segments included), and
//!   base64/base64url runs at the 63/64 char boundary;
//! - Unicode: multibyte text, U+FFFD, exact 160/161 scalar head boundaries;
//! - idempotence (`redact` twice == once), including on the marker itself;
//! - WI-694/B94 synthetic seeds: token-shaped and kubeconfig-shaped strings in
//!   condition-message / problem-message / kubectl-stderr slots, asserting the
//!   seeded secrets never survive `redact` or `message_head`.
//!
//! Every string here is a synthetic, owned, business-style sample; none is a
//! real credential. This proves the PRIMITIVE only — not a future Inbox item,
//! OS-notification guard, or permission to persist kubectl stderr.

use super::{message_head, redact, HEAD_MAX_CHARS, MAX_INPUT_BYTES, REDACTED};

// --- synthetic seeds (WI-694/B94): token-shaped and kubeconfig-shaped -------

const SEED_JWT: &str =
    "eyJhbGciOiJIUzI1NiJ9.eyJzZWVkX3Rva2VuIjoiNjk1In0.c2VlZF9zaWduYXR1cmVfbm90X3JlYWxfdmFsdWU";
const SEED_KUBECONFIG: &str = "apiVersion: v1\nkind: Config\nusers:\n- name: seed-node\n  user:\n    token: eyJhbGciOiJIUzI1NiJ9.eyJzZWVkX3Rva2VuIjoiNjk1In0.c2VlZF9zaWduYXR1cmVfbm90X3JlYWxfdmFsdWU\n    client-secret: cs_seed99887766554433221100\n    client-key-data: LS0tLS1CRUdJTiBQUklWQVRFIEtFWS0tLS0tU0VFRF9TRUVE\n";
const SEED_JWT_FRAG: &str = "c2VlZF9zaWduYXR1cmV";

fn seed_slots(seed: &str) -> [String; 3] {
    [
        format!("condition message: {seed}"),
        format!("problem message: {seed}"),
        format!("kubectl stderr: {seed}"),
    ]
}

// --- marker, benign preservation, empty input --------------------------------

#[test]
fn marker_is_the_stable_literal() {
    assert_eq!(REDACTED, "[redacted]");
    assert_eq!(redact(REDACTED), REDACTED);
    assert_eq!(message_head(REDACTED), REDACTED);
}

#[test]
fn benign_text_survives_redact_unchanged() {
    for s in [
        "Service ping failed after 3 retries on node alpha-1",
        "GET /api/v1/status returned 503 from https://example.com/status",
        "disk usage 87% on /var",
        "kind: Config",
        "see https://example.com:8443/x",
        "mailto:someone@example.com",
    ] {
        assert_eq!(redact(s), s, "benign text was altered: {s}");
    }
}

#[test]
fn empty_string_round_trips() {
    assert_eq!(redact(""), "");
    assert_eq!(message_head(""), "");
}

// --- fail-closed oversize input ----------------------------------------------

#[test]
fn oversize_input_fails_closed_to_whole_marker() {
    let mut s = "status ok ".repeat(6600);
    s.push_str("password=zzsecrettail1234567890");
    assert!(s.len() > MAX_INPUT_BYTES);
    assert_eq!(redact(&s), REDACTED);
    assert!(!redact(&s).contains("zzsecrettail"), "secret tail leaked");
    assert_eq!(message_head(&s), REDACTED);
}

#[test]
fn exact_64kib_boundary_is_processed_not_failed() {
    let s = format!("{}x", "word ".repeat((MAX_INPUT_BYTES - 1) / 5));
    assert_eq!(s.len(), MAX_INPUT_BYTES);
    assert_eq!(redact(&s), s);
    let h = message_head(&s);
    assert_eq!(h.chars().count(), HEAD_MAX_CHARS);
    assert!(h.starts_with("word word"));
}

// --- PEM blocks ----------------------------------------------------------------

#[test]
fn pem_block_is_redacted_whole_and_benign_context_kept() {
    let s = "prefix keep\n-----BEGIN CERTIFICATE-----\nMIICseedline\nmoredata\n-----END CERTIFICATE-----\nsuffix keep";
    assert_eq!(redact(s), "prefix keep\n[redacted]\nsuffix keep");
    assert!(!redact(s).contains("MIICseedline"));
}

#[test]
fn pem_private_key_label_is_redacted() {
    let s =
        "before\n-----BEGIN PRIVATE KEY-----\nseedkeymaterial\n-----END PRIVATE KEY-----\nafter";
    let r = redact(s);
    assert_eq!(r, "before\n[redacted]\nafter");
    assert!(!r.contains("seedkeymaterial"));
}

#[test]
fn pem_multiple_blocks_all_redacted() {
    let s = "a\n-----BEGIN X1-----\nseedone\n-----END X1-----\nmid keep\n-----BEGIN X2-----\nseedtwo\n-----END X2-----\nz";
    assert_eq!(redact(s), "a\n[redacted]\nmid keep\n[redacted]\nz");
}

#[test]
fn pem_unterminated_redacts_remainder_never_tail() {
    let s = "hello\n-----BEGIN CERTIFICATE-----\nsecretMIICtail\n";
    let r = redact(s);
    assert_eq!(r, "hello\n[redacted]");
    assert!(!r.contains("secretMIICtail"));
    assert!(!r.contains("CERTIFICATE"));
}

#[test]
fn pem_label_mismatch_redacts_remainder() {
    let s = "prefix\n-----BEGIN CERTIFICATE-----\nAAA\n-----END TRUSTED-KEY-----\nbenign";
    let r = redact(s);
    assert_eq!(r, "prefix\n[redacted]");
    assert!(!r.contains("TRUSTED-KEY"));
    assert!(!r.contains("benign"));
}

// --- URL userinfo ----------------------------------------------------------------

#[test]
fn url_userinfo_stripped_host_and_path_kept() {
    assert_eq!(
        redact("see https://user:pass123@example.com/path?q=3 now"),
        "see https://[redacted]@example.com/path?q=3 now"
    );
    assert_eq!(
        redact("ssh://git@github.com/org/repo"),
        "ssh://[redacted]@github.com/org/repo"
    );
}

#[test]
fn url_userinfo_case_insensitive_scheme_and_terminators() {
    assert_eq!(
        redact("HTTPS://bob:hunter2@example.com#frag"),
        "HTTPS://[redacted]@example.com#frag"
    );
    assert_eq!(
        redact("Ftp://a:b@host.example/x\tnext"),
        "Ftp://[redacted]@host.example/x\tnext"
    );
}

#[test]
fn url_userinfo_last_at_wins_encoded_seed() {
    assert_eq!(
        redact("https://a%40b:c@d.example.com/p"),
        "https://[redacted]@d.example.com/p"
    );
}

// --- key:value / key=value credential shapes -------------------------------------

#[test]
fn kv_bare_shapes_case_insensitive() {
    assert_eq!(redact("token: supersecret1 rest"), "token: [redacted]");
    assert_eq!(redact("password=hunter2000"), "password=[redacted]");
    assert_eq!(redact("passwd : v3rbatim"), "passwd : [redacted]");
    assert_eq!(redact("TOKEN: abc"), "TOKEN: [redacted]");
    assert_eq!(redact("token: a1 password: b2"), "token: [redacted]");
}

#[test]
fn kv_quoted_json_and_yaml_values() {
    assert_eq!(
        redact("\"api_key\": \"AK123value\""),
        "\"api_key\": \"[redacted]\""
    );
    assert_eq!(
        redact("'access_token': 'zzz'"),
        "'access_token': '[redacted]'"
    );
    assert_eq!(
        redact("\"token\": \"v1\", \"ok\": 2"),
        "\"token\": \"[redacted]\", \"ok\": 2"
    );
    assert_eq!(redact("{token: abc, other: 1}"), "{token: [redacted]");
}

#[test]
fn kv_escaped_quote_inside_value_is_consumed() {
    assert_eq!(
        redact("token: \"ab\\\"cd\" tail keep"),
        "token: \"[redacted]\" tail keep"
    );
}

#[test]
fn kv_value_not_retained_after_closing_quote_or_space() {
    let r = redact("token: \"abc def\" tail keep");
    assert_eq!(r, "token: \"[redacted]\" tail keep");
    assert!(r.contains("tail keep"));
}

#[test]
fn kv_unterminated_quote_fails_closed() {
    // V3: an unterminated quote is ambiguous -> conservative REST-OF-INPUT.
    let r = redact("token: \"abc def no close");
    assert_eq!(r, REDACTED);
    assert!(!r.contains("abc def"));
}

#[test]
fn kv_multiline_value_never_retained() {
    // An unquoted scalar has no reliable free-text terminator. Even the
    // apparent next field is conservatively consumed, not parsed as safe.
    let s = "password:\n  hunter2multiline\nstatus: ok";
    let r = redact(s);
    assert_eq!(r, "password: [redacted]");
    assert!(!r.contains("hunter2multiline"));
    assert!(!r.contains("status: ok"));
}

#[test]
fn kv_yaml_block_scalar_redacts_indented_lines() {
    // V3: `|`/`>` block scalars are ambiguous -> conservative REST-OF-INPUT.
    let s = "client-key-data: |\n  LS0tLS1CRUdJTiBQUklWQVRFIEtFWS0tLS0tU0VFRF9TRUVE\nother: keep";
    let r = redact(s);
    assert_eq!(r, REDACTED);
    assert!(!r.contains("LS0t"));
    assert!(!r.contains("other: keep"));
}

#[test]
fn kv_suffix_keys_and_kubeconfig_forms() {
    assert_eq!(redact("refresh_token: abc123"), "refresh_token: [redacted]");
    assert_eq!(
        redact("client-secret: cs_998877665544"),
        "client-secret: [redacted]"
    );
    assert_eq!(
        redact("client_key_data: zzTopSecretValue"),
        "client_key_data: [redacted]"
    );
    assert_eq!(redact("monkey: business"), "monkey: business");
    assert_eq!(redact("keyboard: ModelM"), "keyboard: ModelM");
}

#[test]
fn kv_bare_value_redacts_to_line_end() {
    // Documented over-redaction: a bare value takes the rest of its line.
    assert_eq!(redact("(token=abc123),"), "(token=[redacted]");
    assert_eq!(redact("check token: v1; done"), "check token: [redacted]");
}

#[test]
fn authorization_value_is_fully_redacted() {
    let r = redact("authorization: Bearer abc.def.ghi");
    assert_eq!(r, "authorization: [redacted]");
    assert!(!r.contains("abc.def.ghi"));
}

// --- Bearer, JWT/JWE, base64 runs --------------------------------------------------

#[test]
fn bearer_token_redacted_case_insensitive() {
    assert_eq!(
        redact("auth BEARER abc_def-123 later"),
        "auth BEARER [redacted] later"
    );
    assert_eq!(redact("bearer tok123, rest"), "bearer [redacted], rest");
}

#[test]
fn jwt_shape_redacted_with_benign_context() {
    assert_eq!(
        redact("hdr eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c tail"),
        "hdr [redacted] tail"
    );
}

#[test]
fn jwt_short_segments_do_not_bypass() {
    assert_eq!(redact("x eyJaa.BBb.c tail"), "x [redacted] tail");
}

#[test]
fn jwe_five_segment_shape_redacted() {
    let s = "eyJhbGciOiJBMTI4S1cifQ.eyJkYXRhIg.cekIpqScSwI.VEhJU19JU19USEVfS0VZ.UmFoUHVuc19Ob3RfUmVhbA tail";
    assert_eq!(redact(s), "[redacted] tail");
}

#[test]
fn jwt_lookalike_without_shape_is_kept() {
    assert_eq!(redact("word eyJabc alone"), "word eyJabc alone");
    assert_eq!(redact("two eyJaa.BBb segs"), "two eyJaa.BBb segs");
}

#[test]
fn b64_run_boundary_64_vs_63() {
    let long: String = "A".repeat(64);
    assert_eq!(redact(&long), REDACTED);
    let short: String = "A".repeat(63);
    assert_eq!(redact(&short), short);
    let url_safe: String = "ab-_0".repeat(13); // 65 chars, base64url alphabet
    assert_eq!(redact(&url_safe), REDACTED);
}

#[test]
fn b64_run_inside_punctuation_is_redacted() {
    let run: String = "a".repeat(64);
    let s = format!("({run})");
    assert_eq!(redact(&s), "([redacted])");
}

// --- Unicode ------------------------------------------------------------------------

#[test]
fn multibyte_and_u_fffd_benign_text_survives() {
    let s = "节点 disk \u{FFFD} ok";
    assert_eq!(redact(s), s);
    assert_eq!(message_head(s), s);
    assert_eq!(
        redact("密码 password: s3cr3t! 摘要"),
        "密码 password: [redacted]"
    );
}

#[test]
fn head_keeps_exactly_160_scalars() {
    // Multibyte text so the sample is not itself a base64 run.
    let exact: String = "あ".repeat(160);
    assert_eq!(message_head(&exact), exact);
    let over: String = "あ".repeat(161);
    let h = message_head(&over);
    assert_eq!(h.chars().count(), HEAD_MAX_CHARS);
    assert_eq!(h, exact);
}

#[test]
fn head_never_splits_multibyte_chars() {
    let s: String = "あ".repeat(300);
    let h = message_head(&s);
    assert_eq!(h, "あ".repeat(HEAD_MAX_CHARS));
    let mixed: String = "é".repeat(159) + "🦀é";
    let h2 = message_head(&mixed);
    assert_eq!(h2.chars().count(), HEAD_MAX_CHARS);
    assert!(h2.ends_with('🦀'));
}

#[test]
fn head_collapses_unicode_whitespace_and_trims() {
    let s = "  a\u{00A0} \t\n b\u{3000}c  ";
    assert_eq!(message_head(s), "a b c");
}

#[test]
fn head_redacts_entire_input_before_cutting() {
    let s = format!("password=zzzsecretpw {}end", "word ".repeat(40));
    let h = message_head(&s);
    assert!(h.starts_with("password=[redacted]"), "head was {h}");
    assert!(!h.contains("zzzsecretpw"));
}

// --- idempotence ----------------------------------------------------------------------

#[test]
fn redact_is_idempotent_on_compound_input() {
    let run: String = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789".repeat(2);
    let x = format!(
        "login failed\n-----BEGIN CERTIFICATE-----\nAAABBBCCC\n-----END CERTIFICATE-----\ntoken: abc123 url https://u:p@node.example/x jwt eyJaa.BBb.cc run {run}\nBEARER Kk2_m-9 token\nkind: Config"
    );
    let r1 = redact(&x);
    let r2 = redact(&r1);
    assert_eq!(r1, r2, "redact is not idempotent");
    assert!(r1.contains("login failed"));
    // This suffix follows a bare token value and is deliberately over-redacted.
    assert!(!r1.contains("kind: Config"));
    assert!(!r1.contains("AAABBBCCC"));
    assert!(!r1.contains("abc123"));
    assert!(!r1.contains("u:p@"));
    assert!(!r1.contains("eyJaa"));
    assert!(!r1.contains(&run));
    assert!(!r1.contains("Kk2_m-9"));
}

#[test]
fn redact_is_idempotent_on_already_redacted_kv() {
    assert_eq!(redact("token: [redacted]"), "token: [redacted]");
    assert_eq!(
        redact("\"token\": \"[redacted]\""),
        "\"token\": \"[redacted]\""
    );
}

// --- B94 seeds across the three source slots ---------------------------------------------

#[test]
fn b94_seed_token_slots_never_leak_into_redact_or_head() {
    for slot in seed_slots(SEED_JWT) {
        let r = redact(&slot);
        let h = message_head(&slot);
        assert!(!r.contains(SEED_JWT), "jwt seed survived redact: {r}");
        assert!(!r.contains(SEED_JWT_FRAG), "jwt fragment survived: {r}");
        assert!(!h.contains(SEED_JWT), "jwt seed survived head: {h}");
        assert!(
            r.starts_with("condition message: [redacted]")
                || r.starts_with("problem message: [redacted]")
                || r.starts_with("kubectl stderr: [redacted]"),
            "benign slot label lost: {r}"
        );
    }
}

#[test]
fn b94_seed_kubeconfig_slots_never_leak_into_redact_or_head() {
    for slot in seed_slots(SEED_KUBECONFIG) {
        let r = redact(&slot);
        let h = message_head(&slot);
        assert!(
            !r.contains(SEED_KUBECONFIG),
            "kubeconfig seed survived: {r}"
        );
        assert!(
            !r.contains("cs_seed99887766554433221100"),
            "client-secret leaked"
        );
        assert!(!r.contains("LS0tLS1CRUdJTiBQUklWQVRF"), "key-data leaked");
        assert!(!h.contains(SEED_JWT_FRAG), "jwt fragment survived head");
        assert!(r.contains("kind: Config"), "benign context lost: {r}");
        assert!(r.contains("seed-node"), "benign name lost: {r}");
        assert!(h.contains("apiVersion: v1"), "benign head lost: {h}");
    }
}

// --- V2 regressions (parent probes 1+2, NOTE-665 reviewer leaks) -------------
// Each case asserts redact AND message_head; secrets are synthetic tails.

#[test]
fn v2_parent_probe1_crossline_quoted_fails_closed() {
    // V3: an unterminated quote is ambiguous -> conservative REST-OF-INPUT
    // (whole marker; the tail can never resume normal processing).
    let s = "password: \"first\ncrosslinetail77\nstatus: ok";
    let r = redact(s);
    assert_eq!(r, REDACTED);
    assert!(!r.contains("crosslinetail77"));
    let h = message_head(s);
    assert!(!h.contains("crosslinetail77"), "head rejoined tail: {h}");
    assert_eq!(redact(&r), r, "not idempotent");
}

#[test]
fn v2_parent_probe2_json_column_zero_fails_closed() {
    // V3: whole-input quote consumption — the value closes across the newline
    // and is consumed as one unit; no tail line can survive.
    let s = "{\"password\":\n\"SYNTH_TAIL_42\"}";
    let r = redact(s);
    assert_eq!(r, "{\"password\":\n\"[redacted]\"}");
    assert!(!r.contains("SYNTH_TAIL_42"));
    let h = message_head(s);
    assert!(!h.contains("SYNTH_TAIL_42"), "head leaked: {h}");
    assert_eq!(redact(&r), r, "not idempotent");
}

#[test]
fn v2_column_zero_yaml_value_fails_closed() {
    let s = "client-key-data:\ncolumnzerotail55\nkind: Config";
    let r = redact(s);
    assert_eq!(r, "client-key-data: [redacted]");
    assert!(!r.contains("columnzerotail55"));
    assert!(!r.contains("kind: Config"));
    assert!(!message_head(s).contains("columnzerotail55"));
}

#[test]
fn v2_folded_block_indicator_fails_closed() {
    let s = "client-secret: >-\n  foldedtail66\nafter: 1";
    let r = redact(s);
    assert_eq!(r, REDACTED);
    assert!(!r.contains("foldedtail66"));
    assert!(!message_head(s).contains("foldedtail66"));
}

#[test]
fn v2_crlf_quoted_value_fails_closed() {
    let s = "password: \"open\r\ncrlftail88\r\nkind: Config";
    let r = redact(s);
    assert_eq!(r, REDACTED);
    assert!(!r.contains("crlftail88"));
    assert!(!message_head(s).contains("crlftail88"));
}

#[test]
fn v2_crlf_lowercase_pem_block() {
    let s = "-----begin x-----\r\npemtail99\r\n-----end x-----\r\nok: 1";
    let r = redact(s);
    assert_eq!(r, "[redacted]\r\nok: 1");
    assert!(!r.contains("pemtail99"));
    assert!(!message_head(s).contains("pemtail99"));
}

#[test]
fn v2_lowercase_and_mixedcase_pem_labels() {
    let s = "pre\n-----begin PRIVATE KEY-----\nlowtail31\n-----end private key-----\npost";
    let r = redact(s);
    assert_eq!(r, "pre\n[redacted]\npost");
    assert!(!r.contains("lowtail31"));
    assert!(!message_head(s).contains("lowtail31"));
}

#[test]
fn v2_camel_glued_suffix_keys() {
    let s = "userPassword: cameltail64\napiToken=gluedtail85\nkind: Config";
    let r = redact(s);
    assert_eq!(r, "userPassword: [redacted]");
    assert!(!r.contains("cameltail64"));
    assert!(!r.contains("gluedtail85"));
    assert!(!message_head(s).contains("cameltail64"));
}

#[test]
fn v2_glued_client_secret_tail() {
    let r = redact("dbClientSecret = s3crettail9\nkeep: me");
    assert_eq!(r, "dbClientSecret = [redacted]");
    assert!(!r.contains("s3crettail9"));
    assert!(!message_head("dbClientSecret = s3crettail9\nkeep: me").contains("s3crettail9"));
}

#[test]
fn v2_digit_scheme_userinfo_stripped() {
    let u = "12345://user:passtail7@example.com/x ok";
    let ru = redact(u);
    assert_eq!(ru, "12345://[redacted]@example.com/x ok");
    assert!(!ru.contains("passtail7"));
    assert!(!message_head(u).contains("passtail7"));
}

// --- V3 regressions (parent probes 3-5, NOTE-670 structural leaks) ----------

#[test]
fn v3_parent_probe3_crlf_empty_value_consumed() {
    let s = "password:\r\nSYNTHETIC_SECRET_TAIL";
    let r = redact(s);
    assert_eq!(r, "password: [redacted]");
    assert!(
        !r.contains("SYNTHETIC_SECRET_TAIL"),
        "CRLF empty value leaked"
    );
    let h = message_head(s);
    assert!(!h.contains("SYNTHETIC_SECRET_TAIL"), "head leaked: {h}");
    assert_eq!(redact(&r), r, "not idempotent");
}

#[test]
fn v3_parent_probe4_nbsp_empty_value_consumed() {
    let s = "password:\u{00A0}\nSYNTHETIC_SECRET_TAIL2";
    let r = redact(s);
    assert_eq!(r, "password: [redacted]");
    assert!(
        !r.contains("SYNTHETIC_SECRET_TAIL2"),
        "NBSP empty value leaked"
    );
    let h = message_head(s);
    assert!(!h.contains("SYNTHETIC_SECRET_TAIL2"), "head leaked: {h}");
    assert_eq!(redact(&r), r, "not idempotent");
}

#[test]
fn v3_unicode_ws_empty_values_consumed() {
    // VT / FF / U+3000 / CRLF / NBSP: Unicode whitespace after the separator
    // is never an inline value; the real value is consumed across it.
    for (ws, tail) in [
        ("\u{000B}", "vtail1"),
        ("\u{000C}", "fftail2"),
        ("\u{3000}", "idetotal3"),
        ("\r\n", "crlftail4"),
        ("\u{00A0}", "nbsptail5"),
    ] {
        let s = format!("passwd:{ws}{tail}");
        let r = redact(&s);
        assert_eq!(r, "passwd: [redacted]", "ws {ws:?} leaked {tail}: {r}");
        assert!(!r.contains(tail));
        assert!(!message_head(&s).contains(tail));
        assert_eq!(redact(&r), r, "not idempotent for ws {ws:?}");
    }
}

#[test]
fn v3_quoted_pairs_5000_idempotent_and_bounded() {
    let s = "\"token\":\"a\",".repeat(5000);
    assert!(s.len() <= MAX_INPUT_BYTES);
    let r1 = redact(&s);
    assert_eq!(r1, REDACTED, "output must be bounded to <= MAX_INPUT_BYTES");
    assert_eq!(redact(&r1), r1, "not idempotent after overflow");
    assert_eq!(message_head(&s), REDACTED);
}

#[test]
fn v3_url_scheme_5000_idempotent_and_bounded() {
    let s = "a://u@x".repeat(5000);
    assert!(s.len() <= MAX_INPUT_BYTES);
    let r1 = redact(&s);
    // 5000 userinfo strips expand past the output bound -> whole marker,
    // idempotently (the second redact of the marker is the marker).
    assert_eq!(r1, REDACTED);
    assert_eq!(redact(&r1), r1, "not idempotent after overflow");
    assert!(!message_head(&s).contains("u@x"));
}

#[test]
fn v3_empty_prefix_userinfo_stripped() {
    let u = "://u:p@h.example/x";
    let r = redact(u);
    assert_eq!(r, "://[redacted]@h.example/x");
    assert!(!r.contains("u:p"));
    assert!(!message_head(u).contains("u:p"));
    assert_eq!(redact(&r), r, "not idempotent");
}

#[test]
fn v3_output_cap_keeps_benign_under_bound() {
    let s = "word\n".repeat(10000);
    assert!(s.len() <= MAX_INPUT_BYTES);
    assert_eq!(redact(&s), s, "benign corpus under the bound was altered");
    assert_eq!(redact(&redact(&s)), s);
}

#[test]
fn v3_unicode_line_seps_uniform_boundaries() {
    let s = "password: s3culine1\u{2028}status: ok\u{2029}password:\ncoltail2";
    let r = redact(s);
    assert!(!r.contains("s3culine1"));
    assert!(!r.contains("coltail2"));
    // A Unicode line separator is not permission to resume after a bare secret.
    assert!(!r.contains("status: ok"), "ambiguous tail survived: {r}");
    assert!(!message_head(s).contains("s3culine1"));
    assert!(!message_head(s).contains("coltail2"));
    assert_eq!(redact(&r), r, "not idempotent");
}

#[test]
fn v3_mixed_corpus_multiline_quotes_and_pem() {
    let s = "\u{3000}password:\u{0B}vtail1\r\n-----begin x-----\nfpeventail8\n-----end x-----\u{2028}bearer bt9\n{\"token\":\n\"quotedvtail7\"}";
    let r = redact(s);
    assert!(!r.contains("vtail1"));
    assert!(!r.contains("fpeventail8"));
    assert!(!r.contains("bt9"));
    assert!(!r.contains("quotedvtail7"));
    let h = message_head(s);
    assert!(!h.contains("vtail1") && !h.contains("bt9") && !h.contains("quotedvtail7"));
    assert_eq!(redact(&r), r, "not idempotent");
}

// V4 supervisor regressions: these fail against the frozen V3 implementation.
#[test]
fn v4_base64_scanning_does_not_depend_on_key_prefixes() {
    for prefix in ["++", "//", "=", "_", "-"] {
        let secret = format!("{prefix}{}", "A".repeat(64 - prefix.len()));
        assert_eq!(secret.len(), 64);
        assert_eq!(redact(&secret), REDACTED, "prefix {prefix:?}");
        assert!(!message_head(&secret).contains(&secret));
    }
}

#[test]
fn v4_jwt_punctuation_and_malformed_segments_fail_closed() {
    for secret in ["eyJaa.BBb.c.", "eyJaa.BBb.c..", "eyJaa..BBb.cc"] {
        let input = format!("failure: {secret} tail keep");
        let result = redact(&input);
        assert!(
            !result.contains("eyJaa"),
            "credential shape leaked: {result}"
        );
        assert!(!message_head(&input).contains("eyJaa"));
        assert!(result.contains("failure:"));
        assert!(result.contains("tail keep"));
        assert_eq!(redact(&result), result);
    }
}

#[test]
fn v4_bare_credentials_consume_ambiguous_multiline_remainder() {
    for separator in ["\n  ", "\n\t", "\r\n  ", "\u{2028}", "\u{2029}"] {
        let input = format!(
            "safe prefix\npassword: firstpart{separator}SYNTHETIC_CONTINUATION\nstatus: ok"
        );
        let result = redact(&input);
        assert_eq!(result, "safe prefix\npassword: [redacted]");
        assert!(!message_head(&input).contains("SYNTHETIC_CONTINUATION"));
        assert!(!result.contains("firstpart"));
        assert!(!result.contains("status: ok"));
        assert_eq!(redact(&result), result);
    }
}

#[test]
fn v4_result_bounds_and_idempotence_hold_for_mixed_corpus() {
    for input in [
        "ordinary text with https://example.com/path".to_string(),
        "password: first\n  continuation".to_string(),
        "prefix eyJaa..BBb.cc. suffix".to_string(),
        format!("prefix /{} suffix", "A".repeat(63)),
        "\"token\":\"a\",".repeat(5000),
        "a://u@x".repeat(5000),
    ] {
        let result = redact(&input);
        assert!(result.len() <= super::MAX_OUTPUT_BYTES);
        assert_eq!(redact(&result), result);
        assert!(message_head(&input).chars().count() <= HEAD_MAX_CHARS);
    }
}

#[test]
fn v4_quoted_base64_is_not_skipped_as_a_non_sensitive_key() {
    let secret = "A".repeat(64);
    for input in [format!("\"{secret}\""), format!("\"opaque\": \"{secret}\"")] {
        assert!(!redact(&input).contains(&secret));
        assert!(!message_head(&input).contains(&secret));
    }
}
