#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
# Run inside the desktop Nix shell, with the locked frontend dependencies installed.
#
# Usage: bash e2e/native/run-access-journey.sh
#   The WI-999 ACCESS journey (access-journey.mjs): ONE real test-build
#   WebView on owned Xvfb + a private bus follows the Overview through the
#   fixture's platform phases — fresh baseline (0.2.81), platform-only 403
#   with fresh surviving section data, real 401 as refused credentials (never
#   offline), then restored fresh data (the distinct 0.2.82 marker) in the
#   SAME process and tab. Repeats: this one command builds the owned
#   test-build (never tauri dev, never a regular Desktop binary — only the
#   test-build provides the fixture authenticator) and runs the walk; its
#   exit is the walk's verdict.
#
#   The cargo artifacts go to the worktree's shared target dir (warm), the
#   frontend to target/wi999-access/dist, so the build stays bounded and the
#   run repeatable.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

out=target/wi999-access
unset VITE_MOCK_IPC
bun run build --outDir "$PWD/$out/dist"
# Embed these assets even for a debug build. Never launch tauri dev or a
# regular Desktop binary: only test-build provides the fixture authenticator.
TAURI_CONFIG="{\"build\":{\"devUrl\":null,\"frontendDist\":\"../$out/dist\"}}" \
    cargo build --locked --offline -p apprafter-desktop --features test-build

exec bun e2e/native/access-journey.mjs --application "$PWD/target/debug/apprafter-desktop"
