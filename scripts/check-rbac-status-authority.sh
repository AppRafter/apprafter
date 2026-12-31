#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# check-rbac-status-authority.sh — ensure only the operator ClusterRole grants
# write verbs on `applications/status` or `migrationplans/status` (WI-238).
#
# ## Why
#
# `Application.status.lastAppliedSpec` is the diff baseline for the app-migration
# gate, and `MigrationPlan.status.phase` controls approval execution. The
# admission webhook enforces authenticated `request.userInfo.username` checks as
# defense-in-depth (F-1 / F-1b), and this RBAC audit gate prevents any new Role
# or ClusterRole in the shipped charts or manifests from silently widening
# status-subresource write access.
#
# Usage:
#   scripts/check-rbac-status-authority.sh
#   scripts/check-rbac-status-authority.sh --self-test

set -euo pipefail

cd "$(dirname "$0")/.."

python3 - "$@" <<'PY'
import pathlib
import re
import subprocess
import sys

SELF_TEST = "--self-test" in sys.argv[1:]

WRITE_VERBS = {"create", "update", "patch", "delete", "deletecollection", "*"}
PROTECTED_RESOURCES = {"applications/status", "migrationplans/status", "*"}
APPRAFTER_GROUPS = {"apprafter.io", "*"}
ALLOWED_OPERATOR_ROLES = {'{{ include "apprafter-operator.fullname" . }}', "apprafter-operator"}


def parse_list_field(lines: list[str], start: int, key: str) -> tuple[list[str], int]:
    """Parse a YAML list (block or inline) immediately after `<indent><key>:`."""
    m = re.match(rf'^(\s*){re.escape(key)}:\s*(.*)$', lines[start])
    if not m:
        return [], start
    indent = len(m.group(1))
    rest = m.group(2).strip()
    if rest.startswith("[") and rest.endswith("]"):
        items = [x.strip().strip('"\'') for x in rest[1:-1].split(",") if x.strip()]
        return items, start + 1
    if rest:
        return [rest.strip('"\'')], start + 1
    items: list[str] = []
    i = start + 1
    while i < len(lines):
        raw = lines[i]
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            i += 1
            continue
        cur_indent = len(raw) - len(raw.lstrip(" "))
        if cur_indent < indent or (cur_indent == indent and not stripped.startswith("-")):
            break
        if stripped.startswith("-"):
            val = stripped[1:].strip().strip('"\'')
            items.append(val)
        i += 1
    return items, i


def check_yaml_text(label: str, text: str) -> list[str]:
    errors: list[str] = []
    docs = re.split(r'^---\s*$', text, flags=re.M)
    for doc in docs:
        lines = doc.splitlines()
        kind = None
        name = None
        in_meta = False
        meta_indent = -1
        for line in lines:
            stripped = line.strip()
            if not stripped or stripped.startswith("#") or stripped.startswith("{{"):
                continue
            indent = len(line) - len(line.lstrip(" "))
            if indent == 0 and stripped.startswith("kind:"):
                kind = stripped.split(":", 1)[1].strip().strip('"\'')
            elif indent == 0 and stripped.startswith("metadata:"):
                in_meta = True
                meta_indent = 0
            elif in_meta:
                if indent <= meta_indent:
                    in_meta = False
                elif stripped.startswith("name:"):
                    name = stripped.split(":", 1)[1].strip().strip('"\'')
                    in_meta = False

        if kind not in ("Role", "ClusterRole"):
            continue
        if kind == "ClusterRole" and name in ALLOWED_OPERATOR_ROLES:
            continue

        # Parse rules entries.
        i = 0
        while i < len(lines):
            stripped = lines[i].strip()
            if stripped.startswith("- apiGroups:") or stripped == "apiGroups:":
                groups: list[str] = []
                resources: list[str] = []
                verbs: list[str] = []
                rule_indent = len(lines[i]) - len(lines[i].lstrip(" "))
                normalized = lines[i].replace("- apiGroups:", "  apiGroups:", 1)
                block_lines = [normalized]
                j = i + 1
                while j < len(lines):
                    nxt = lines[j]
                    ns = nxt.strip()
                    if not ns or ns.startswith("#"):
                        j += 1
                        continue
                    ni = len(nxt) - len(nxt.lstrip(" "))
                    if ni <= rule_indent and ns.startswith("-"):
                        break
                    if ni == 0 and not ns.startswith("{{"):
                        break
                    block_lines.append(nxt)
                    j += 1

                k = 0
                while k < len(block_lines):
                    bs = block_lines[k].strip()
                    if bs.startswith("apiGroups:"):
                        groups, k = parse_list_field(block_lines, k, "apiGroups")
                    elif bs.startswith("resources:"):
                        resources, k = parse_list_field(block_lines, k, "resources")
                    elif bs.startswith("verbs:"):
                        verbs, k = parse_list_field(block_lines, k, "verbs")
                    else:
                        k += 1

                bad_groups = set(groups) & APPRAFTER_GROUPS
                bad_resources = set(resources) & PROTECTED_RESOURCES
                bad_verbs = set(verbs) & WRITE_VERBS
                if bad_groups and bad_resources and bad_verbs:
                    errors.append(
                        f"{label}: {kind} `{name}` grants write verbs {sorted(bad_verbs)} on "
                        f"{sorted(bad_resources)} in apiGroups {sorted(bad_groups)}; only the "
                        "operator ClusterRole may write Application/MigrationPlan status"
                    )
                i = j
            else:
                i += 1
    return errors


def list_rbac_files() -> list[pathlib.Path]:
    out = subprocess.check_output(
        ["git", "ls-files", "operator/charts/*.yaml", "manifests/*.yaml"],
        text=True,
    )
    return [
        pathlib.Path(line)
        for line in out.splitlines()
        if "rbac" in line.lower() or "role" in line.lower()
    ]


def run_self_test() -> int:
    bad_role = """
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: rogue-approver
rules:
  - apiGroups: ["apprafter.io"]
    resources: ["migrationplans/status"]
    verbs: ["get", "patch"]
"""
    ok_operator = """
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata:
  name: {{ include "apprafter-operator.fullname" . }}
rules:
  - apiGroups: ["apprafter.io"]
    resources: ["applications/status", "migrationplans/status"]
    verbs: ["get", "patch", "update"]
"""
    ok_reader = """
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: viewer
rules:
  - apiGroups: ["apprafter.io"]
    resources: ["migrationplans/status"]
    verbs: ["get", "list"]
"""
    assert check_yaml_text("bad.yaml", bad_role), "expected bad role to fail"
    assert check_yaml_text("op.yaml", ok_operator) == [], "expected operator ClusterRole to pass"
    assert check_yaml_text("ro.yaml", ok_reader) == [], "expected read-only role to pass"
    print("check-rbac-status-authority.sh --self-test: OK (3/3 cases)")
    return 0


def main() -> int:
    if SELF_TEST:
        return run_self_test()
    files = list_rbac_files()
    all_errors: list[str] = []
    for f in files:
        all_errors.extend(check_yaml_text(str(f), f.read_text(encoding="utf-8")))
    if all_errors:
        print("check-rbac-status-authority.sh: unauthorized status write RBAC detected:\n", file=sys.stderr)
        for err in all_errors:
            print(f"  {err}", file=sys.stderr)
        return 1
    print(f"OK: status-write RBAC restricted to operator ClusterRole across {len(files)} file(s)")
    return 0


sys.exit(main())
PY
