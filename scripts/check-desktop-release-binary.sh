#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# check-desktop-release-binary.sh — fail if a release Desktop build shipped
# with test-build flags or test-authenticator symbols.
#
#     scripts/check-desktop-release-binary.sh <binary-path>
#     scripts/check-desktop-release-binary.sh --self-test

set -euo pipefail

REPO_ROOT="$(git rev-parse --show-toplevel)"
DEFAULT_MANIFEST="${REPO_ROOT}/desktop/src-tauri/Cargo.toml"

die() {
    echo "::error::$*" >&2
    exit 1
}

check_manifest() {
    local manifest="$1"
    if [[ ! -f "$manifest" ]]; then
        echo "::error::manifest not found: $manifest" >&2
        return 2
    fi

    local default_line
    default_line="$(awk '
        /^\[features\]/ { in_features = 1; next }
        /^\[/ { in_features = 0 }
        in_features && /^default[ \t]*=/ { print; exit }
    ' "$manifest")"

    if [[ -n "$default_line" ]] && grep -qE '(test-build|insecure-fast-kdf)' <<<"$default_line"; then
        echo "::error::${manifest} enables test-only features in [features] default: ${default_line}" >&2
        return 1
    fi
}

check_binary() {
    local bin="$1"
    if [[ ! -s "$bin" ]]; then
        echo "::error::release binary missing or empty: $bin" >&2
        return 2
    fi

    # Both markers sit strictly behind cfg(test-build / insecure-fast-kdf).
    # `FakeAuthenticator` is compiled only with test/test-build, and
    # `INSECURE-FAST-KDF` only enters with apprafter-core/insecure-fast-kdf.
    local marker
    for marker in INSECURE-FAST-KDF FakeAuthenticator; do
        if LC_ALL=C grep -a -qF -- "$marker" "$bin"; then
            echo "::error::release binary ${bin} contains test-only marker ${marker}" >&2
            return 1
        fi
    done
}

run_check() {
    local bin="$1"
    local manifest="${CHECK_MANIFEST:-$DEFAULT_MANIFEST}"
    check_manifest "$manifest" || return $?
    check_binary "$bin" || return $?
    echo "OK: release binary check passed for ${bin}"
}

self_test() {
    local work
    work="$(mktemp -d)"
    trap 'rm -rf "$work"' RETURN

    local clean_manifest="$work/clean-Cargo.toml"
    cat >"$clean_manifest" <<'TOML_EOF'
[package]
name = "apprafter-desktop"
version = "0.1.0"

[features]
test-build = ["apprafter-core/insecure-fast-kdf"]
TOML_EOF

    local dirty_manifest="$work/dirty-Cargo.toml"
    cat >"$dirty_manifest" <<'TOML_EOF'
[package]
name = "apprafter-desktop"
version = "0.1.0"

[features]
default = ["test-build"]
test-build = ["apprafter-core/insecure-fast-kdf"]
TOML_EOF

    local clean_bin="$work/clean-bin"
    printf '\177ELFclean desktop release payload\0' >"$clean_bin"

    local kdf_bin="$work/kdf-bin"
    printf '\177ELFINSECURE-FAST-KDF test payload\0' >"$kdf_bin"

    local fake_bin="$work/fake-bin"
    printf '\177ELFFakeAuthenticator test payload\0' >"$fake_bin"

    local empty_bin="$work/empty-bin"
    : >"$empty_bin"

    expect_rc() {
        local want="$1" desc="$2" manifest="$3" bin="$4" rc=0
        CHECK_MANIFEST="$manifest" run_check "$bin" >/dev/null 2>&1 || rc=$?
        if [[ "$rc" -ne "$want" ]]; then
            echo "self-test FAILED: ${desc} (exit ${rc}, want ${want})" >&2
            return 1
        fi
    }

    expect_rc 0 "clean manifest and clean binary pass" "$clean_manifest" "$clean_bin"
    expect_rc 1 "binary containing INSECURE-FAST-KDF fails" "$clean_manifest" "$kdf_bin"
    expect_rc 1 "binary containing FakeAuthenticator fails" "$clean_manifest" "$fake_bin"
    expect_rc 1 "manifest enabling test-build in default fails" "$dirty_manifest" "$clean_bin"
    expect_rc 2 "empty binary fails with usage/missing code 2" "$clean_manifest" "$empty_bin"

    echo "OK: check-desktop-release-binary self-test (5 cases)"
}

case "${1:-}" in
    --self-test)
        self_test
        ;;
    "" | -h | --help)
        echo "usage: $0 [--self-test | <binary-path>]" >&2
        [[ "${1:-}" == "" ]] && exit 2 || exit 0
        ;;
    *)
        run_check "$1"
        ;;
esac
