#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# check-desktop-version-bump.sh — fail if Desktop source changed since the
# `desktop/v<version>` tag matching `desktop/src-tauri/Cargo.toml` was PUBLISHED,
# without bumping it.
#
# Usage: check-desktop-version-bump.sh [remote]   (default: origin)

set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib/published-tag.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/published-tag.sh"

MANIFEST="desktop/src-tauri/Cargo.toml"
REMOTE="${1:-origin}"

# desktop/src-tauri/Cargo.toml `[package] version` is the sole authority for
# the Desktop release stream (`tauri.conf.json5` inherits from it).
version="$(awk '/^\[package\]/{f=1} f && /^version[ \t]*=/{gsub(/[" ]/,"",$3); print $3; exit}' "$MANIFEST")"
if [[ -z "${version:-}" ]]; then
    echo "::error::could not read package version from $MANIFEST" >&2
    exit 2
fi
tag="desktop/v${version}"

# Files that change the packaged Desktop application (Rust workspace, IPC types,
# React UI, Tauri bundling config). Prose, design mockups, and Playwright/e2e
# specs are excluded because they do not alter the shipped application bundle.
paths=(
    desktop
    ":(exclude)desktop/**/*.md"
    ":(exclude)desktop/design-source/**"
    ":(exclude)desktop/e2e/**"
)

resolve_published_tag "$REMOTE" "desktop/v" "$version"
case "$TAG_STATE" in
    undecided) version_guard_undecided "$TAG_WHY" || exit 1; exit 0 ;;
    in-flight)
        echo "OK: ${tag} not yet on ${REMOTE} — version bump is in flight."
        exit 0
        ;;
esac

if git diff --cached --quiet "refs/tags/${tag}" -- "${paths[@]}"; then
    echo "OK: no Desktop source change since ${tag}."
    exit 0
fi

changed="$(git diff --cached --name-only "refs/tags/${tag}" -- "${paths[@]}" | head -20)"
cat >&2 <<EOF
::error::Desktop source changed since ${tag} was PUBLISHED, but ${MANIFEST} still
reads ${version}. release-desktop.yml skips publishing when ${tag} already exists,
so this change ships nowhere and the bundle reports a version it does not match.

Bump [package] version in ${MANIFEST} and sync desktop/Cargo.lock (without running
a bare cargo update — see scripts/check-desktop-core-lock.sh).

Changed since ${tag}:
${changed}
EOF
exit 1
