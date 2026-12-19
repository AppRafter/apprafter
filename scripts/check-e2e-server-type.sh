#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# check-e2e-server-type.sh — every e2e script that provisions a server (`up` or
# `apply`) must pass `--server-type` to every `target add` invocation (WI-300).
# A bare `target add` leaves the fresh target without a server SKU, so `apply`
# fails immediately with `ServerTypeNotSelected` unless annotated with
# `# check-e2e-server-type: allow-missing` right above the call (used only when
# a leg intentionally tests the missing-server-type error path).

set -euo pipefail

REPO_ROOT="$(git rev-parse --show-toplevel)"
cd "$REPO_ROOT"

python3 - <<'PY'
import glob
import re
import sys

errors = []
scanned = 0

for path in sorted(glob.glob("e2e/*.sh")):
    with open(path, encoding="utf-8") as fh:
        lines = fh.readlines()

    text = "".join(lines)
    # Only enforce on scripts that invoke server provisioning (`up` or `apply`),
    # ignoring commented lines.
    uncommented = "\n".join(
        line for line in lines if not re.match(r"^\s*#", line)
    )
    if not re.search(r'(?:^|\s)(?:"\$APPRAFTER"|apprafter)\s+(?:up|apply)\b', uncommented, re.M):
        continue

    scanned += 1
    i = 0
    while i < len(lines):
        raw = lines[i]
        stripped = raw.lstrip()
        if stripped.startswith("#"):
            i += 1
            continue

        # Join backslash-continued command lines into one logical invocation.
        start_line = i + 1
        cmd_lines = [raw.rstrip("\n")]
        while cmd_lines[-1].rstrip().endswith("\\") and i + 1 < len(lines):
            i += 1
            cmd_lines.append(lines[i].rstrip("\n"))

        joined = " ".join(part.rstrip().removesuffix("\\").strip() for part in cmd_lines)
        if re.search(r'(?:^|\s|&&|\|\||;)(?:"\$APPRAFTER"|apprafter)\s+target\s+add\b', joined):
            prev_line = lines[start_line - 2].strip() if start_line >= 2 else ""
            if "--server-type" not in joined and "check-e2e-server-type: allow-missing" not in prev_line:
                errors.append(f"{path}:{start_line}: `target add` in provisioning walk omits `--server-type`: {joined.strip()}")
        i += 1

if errors:
    for err in errors:
        print(f"::error::{err}", file=sys.stderr)
    sys.exit(1)

print(f"every provisioning e2e walk passes --server-type on `target add` ({scanned} script(s) scanned)")
PY
