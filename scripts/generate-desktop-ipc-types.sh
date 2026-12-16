#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# generate-desktop-ipc-types.sh — the clean, deterministic regeneration of
# `desktop/src/ipc/generated/`: delete the directory, run the complete
# installer test first on the empty destination, then the whole export suite.
#
# ## Why the installer must run first
#
# `desktop/ipc/tests/export.rs` is one libtest binary with two kinds of
# committed-tree writers. `export_the_typescript_bindings` is the installer:
# it renders into a tempdir, removes the whole committed directory and copies
# the fresh render over. The four selective writers (`export_d5_reach_fixtures_selective`,
# `export_tray_types_selective`, `export_tray_commands_selective`,
# `export_notice_readiness_selective`) are the opposite: each asserts that
# every non-new rendered file ALREADY EXISTS in the committed tree and panics
# otherwise — "neither a new output nor an existing committed file". The
# per-test `WRITES` mutex only serializes them; it does not order them. So
# deleting the directory and then invoking the whole binary was a race, not a
# clean start (WI-996): whoever won the mutex first decided the outcome —
# installer first, everything passes; a selective writer first, the run fails.
#
# ## What it does
#
# 1. removes `desktop/src/ipc/generated/` — the export must prove it wrote
#    THIS directory; a moved output would otherwise compare the committed
#    files with themselves;
# 2. runs ONLY `export_the_typescript_bindings` (`-- --exact`): the complete
#    installer writes the full baseline onto the empty destination;
# 3. runs the whole unfiltered export binary: the four selective writers now
#    find the baseline and prove it byte-identical to a fresh render, the
#    preview pins the D.5 contract in owned tempdirs, and the installer's
#    second run is the same idempotent delete-and-rewrite.
#
# `scripts/check-desktop-ipc-types.sh` and `just desktop-ipc-types` both come
# through here, so the CI gate and a manual regeneration cannot disagree
# about what a clean start means.
#
# ## Environment
#
# `apprafter-desktop-ipc` is Tauri-free, so this builds no WebKitGTK: run from
# a plain shell (no `nix develop .#desktop`) it compiles only the ipc crate and
# the apprafter-core closure. That closure's cli-providers/build.rs runs the
# pinned cue, so export CUE_BIN when the PATH cue is not v0.17.1.

set -euo pipefail

# --offline uses only the local Cargo cache; the default also works on a fresh CI runner.
case "$#:${1-}" in
    0:|1:--offline) ;;
    *) echo "usage: ${0##*/} [--offline]" >&2; exit 2 ;;
esac

REPO_ROOT="$(git rev-parse --show-toplevel)"
cd "$REPO_ROOT"

# `git rev-parse` resolves from the CWD, so it can land in another repository.
if [ ! -f Justfile ] || [ ! -f cue.mod/module.cue ] || [ ! -f desktop/ipc/Cargo.toml ]; then
    echo "ERROR: $REPO_ROOT is not the apprafter repo root (no desktop/ipc here)." >&2
    exit 1
fi

GEN="desktop/src/ipc/generated"

rm -rf "$GEN"

# The installer alone, onto the empty destination. A filter that matches
# nothing exits 0, so the directory assertion below is what proves it ran.
if ! (cd desktop && cargo test "$@" --locked -p apprafter-desktop-ipc --features ts --test export export_the_typescript_bindings -- --exact); then
    echo "ERROR: the TypeScript install (export_the_typescript_bindings) failed." >&2
    exit 1
fi

if [ ! -d "$GEN" ]; then
    echo "ERROR: the installer ran but did not write $GEN." >&2
    echo "       Moving the output takes three edits: the test's destination," >&2
    echo "       GEN= in this script and in scripts/check-desktop-ipc-types.sh," >&2
    echo "       and the ignore entry in desktop/biome.json." >&2
    exit 1
fi

# The unfiltered suite, against the baseline that now exists: the selective
# writers and the preview in the order libtest picks, safely.
if ! (cd desktop && cargo test "$@" --locked -p apprafter-desktop-ipc --features ts --test export); then
    echo "ERROR: the TypeScript export suite (desktop/ipc/tests/export.rs) failed." >&2
    exit 1
fi
