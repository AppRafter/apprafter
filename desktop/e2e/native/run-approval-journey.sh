#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
# Run inside the desktop Nix shell, with the locked frontend dependencies installed.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

out=target/wi989-journey
unset VITE_MOCK_IPC
bun run build --outDir "$PWD/$out/dist"
# Embed these assets even for a debug build. Never launch tauri dev or a
# regular Desktop binary: only test-build provides the fixture authenticator.
TAURI_CONFIG="{\"build\":{\"devUrl\":null,\"frontendDist\":\"../$out/dist\"}}" \
    cargo build --locked --offline --target-dir "$out" -p apprafter-desktop --features test-build
cargo build --locked --offline --target-dir "$out" \
    --manifest-path e2e/native/approval-bus/wi989-bus/Cargo.toml

exec bun e2e/native/approval-journey.mjs \
    --application "$PWD/$out/debug/apprafter-desktop" \
    --bus-helper "$PWD/$out/debug/wi989-bus"
