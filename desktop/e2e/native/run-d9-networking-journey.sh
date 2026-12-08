#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

out=target/wi1201-journey
unset VITE_MOCK_IPC
bun run build --outDir "$PWD/$out/dist"
TAURI_CONFIG="{\"build\":{\"devUrl\":null,\"frontendDist\":\"../$out/dist\"}}" \
    cargo build --locked --offline --target-dir "$out" -p apprafter-desktop --features test-build

exec bun e2e/native/d9-networking-journey.mjs \
    --application "$PWD/$out/debug/apprafter-desktop"
