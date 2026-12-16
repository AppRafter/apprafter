#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
# Run inside the desktop Nix shell, with the locked frontend dependencies installed.
#
# Usage: bash e2e/native/run-approval-journey.sh [locked|protected]
#   (no argument)  the WI-989 UNLOCKED approval journey (approval-journey.mjs)
#   locked         the WI-992 files-WHILE-LOCKED approval journey
#                  (approval-journey-locked.mjs): same owned harness, the same
#                  synthetic files store, locked from the real Shell before the
#                  pending approval appears.
#   protected      the WI-994 PROTECTED-STORE approval journey
#                  (approval-journey-protected.mjs): same owned harness; the
#                  real UI Protect wizard guards the synthetic store, the pause
#                  is watched across a full due interval, and the unlock
#                  catch-up must land under the ordinary cadence.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

mode=unlocked
case "${1:-}" in
  '') ;;
  locked) mode=locked ;;
  protected) mode=protected ;;
  *)
    echo "usage: bash e2e/native/run-approval-journey.sh [locked|protected]" >&2
    exit 2
    ;;
esac

out=target/wi989-journey
unset VITE_MOCK_IPC
bun run build --outDir "$PWD/$out/dist"
# Embed these assets even for a debug build. Never launch tauri dev or a
# regular Desktop binary: only test-build provides the fixture authenticator.
TAURI_CONFIG="{\"build\":{\"devUrl\":null,\"frontendDist\":\"../$out/dist\"}}" \
    cargo build --locked --offline --target-dir "$out" -p apprafter-desktop --features test-build
cargo build --locked --offline --target-dir "$out" \
    --manifest-path e2e/native/approval-bus/wi989-bus/Cargo.toml

journey=e2e/native/approval-journey.mjs
if [ "$mode" = locked ]; then
    journey=e2e/native/approval-journey-locked.mjs
elif [ "$mode" = protected ]; then
    journey=e2e/native/approval-journey-protected.mjs
fi

exec bun "$journey" \
    --application "$PWD/$out/debug/apprafter-desktop" \
    --bus-helper "$PWD/$out/debug/wi989-bus"
