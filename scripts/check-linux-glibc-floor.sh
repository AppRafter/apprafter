#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# check-linux-glibc-floor.sh — fail when an ELF binary requires a GLIBC
# version above the supported floor (or GLIBC_PRIVATE).
#
#     readelf -V apprafter | scripts/check-linux-glibc-floor.sh [--max 2.28]
#     scripts/check-linux-glibc-floor.sh --self-test
#
# WHY. Rust std's weak references on glibc 2.39 runners (ubuntu-24.04)
# emit non-weak `GLIBC_2.39` version-need entries (`pidfd_spawnp`,
# `pidfd_getpid`), which prevent the binary from starting on Ubuntu 22.04
# (2.35), Debian 12 (2.36), or RHEL 9 (2.34). `release-cli.yml` builds
# `x86_64-unknown-linux-gnu` via `cargo-zigbuild` targeting `glibc 2.28`
# and runs this check over the stripped binary before packaging.
#
# Input is `readelf -V` output on stdin. Missing `Version needs` sections
# or zero `GLIBC_*` tokens fail with exit 2 so a format change or empty
# input never passes silently.
set -euo pipefail

MAX_FLOOR="2.28"

usage() {
    echo "usage: $0 [--max X.Y[.Z]] < readelf-V-output | $0 --self-test" >&2
}

run_check() {
    local max_floor="$1"
    python3 -c '
import re
import sys

max_str = sys.argv[1]
text = sys.stdin.read()

def parse_ver(v: str):
    parts = v.split(".")
    if not (2 <= len(parts) <= 3) or not all(p.isdigit() for p in parts):
        return None
    nums = [int(p) for p in parts]
    while len(nums) < 3:
        nums.append(0)
    return tuple(nums)

max_tuple = parse_ver(max_str)
if max_tuple is None:
    print(f"::error::invalid --max GLIBC version \x27{max_str}\x27", file=sys.stderr)
    sys.exit(2)

in_version_needs = False
current_file = "<unknown>"
reqs = []

file_re = re.compile(r"Version:\s+\d+\s+File:\s+(\S+)")
name_re = re.compile(r"Name:\s+(GLIBC_[A-Za-z0-9_.]+)")

for raw_line in text.splitlines():
    line = raw_line.strip()
    if line.startswith("Version needs section"):
        in_version_needs = True
        continue
    if in_version_needs and line.startswith("Version ") and not line.startswith("Version:"):
        in_version_needs = False
        continue
    if not in_version_needs:
        continue

    mf = file_re.search(line)
    if mf:
        current_file = mf.group(1)
        continue
    mn = name_re.search(line)
    if mn:
        reqs.append((current_file, mn.group(1)))

if not reqs:
    print(
        "::error::no GLIBC_* version requirements found in Version needs section; expected `readelf -V` output",
        file=sys.stderr,
    )
    sys.exit(2)

offending = []
highest_str = None
highest_tuple = (-1, -1, -1)

for lib, sym in reqs:
    suffix = sym[len("GLIBC_"):]
    parsed = parse_ver(suffix)
    if parsed is None:
        offending.append((lib, sym, "non-numeric / private GLIBC requirement"))
        continue
    if parsed > max_tuple:
        offending.append((lib, sym, f"exceeds floor GLIBC_{max_str}"))
    if parsed > highest_tuple:
        highest_tuple = parsed
        highest_str = sym

if offending:
    print(f"::error::binary exceeds supported GLIBC_{max_str} floor:", file=sys.stderr)
    for lib, sym, why in offending:
        print(f"  {lib}: {sym} ({why})", file=sys.stderr)
    sys.exit(1)

print(f"OK: {len(reqs)} GLIBC version requirements, highest {highest_str} <= GLIBC_{max_str}")
' "$max_floor"
}

expect() {
    local want="$1" what="$2" max_floor="$3" input="$4" rc=0
    run_check "$max_floor" <<<"$input" >/dev/null 2>&1 || rc=$?
    if [ "$rc" -ne "$want" ]; then
        echo "self-test FAILED: $what (exit $rc, want $want)" >&2
        return 1
    fi
}

self_test() {
    local header clean bad_229 bad_239 bad_priv numeric_29 patch_228_1 empty_needs
    header=$'Version needs section \x27.gnu.version_r\x27 contains 2 entries:\n Addr: 0x0000000000002630  Offset: 0x00002630  Link: 5 (.dynstr)\n'
    clean="${header}"$'  0x0000: Version: 1  File: libm.so.6  Cnt: 1\n  0x0010:   Name: GLIBC_2.2.5  Flags: none  Version: 2\n  0x0020: Version: 1  File: libc.so.6  Cnt: 4\n  0x0030:   Name: GLIBC_2.3.4  Flags: none  Version: 3\n  0x0040:   Name: GLIBC_2.9  Flags: none  Version: 4\n  0x0050:   Name: GLIBC_2.17  Flags: none  Version: 5\n  0x0060:   Name: GLIBC_2.28  Flags: none  Version: 6\n'
    bad_229="${clean}"$'  0x0070: Version: 1  File: libm.so.6  Cnt: 1\n  0x0080:   Name: GLIBC_2.29  Flags: none  Version: 7\n'
    bad_239="${clean}"$'  0x0070:   Name: GLIBC_2.39  Flags: none  Version: 7\n'
    bad_priv="${clean}"$'  0x0070:   Name: GLIBC_PRIVATE  Flags: none  Version: 7\n'
    numeric_29="${header}"$'  0x0000: Version: 1  File: libc.so.6  Cnt: 1\n  0x0010:   Name: GLIBC_2.9  Flags: none  Version: 2\n'
    patch_228_1="${clean}"$'  0x0070:   Name: GLIBC_2.28.1  Flags: none  Version: 7\n'
    empty_needs="${header}"$'  0x0000: Version: 1  File: libgcc_s.so.1  Cnt: 1\n  0x0010:   Name: GCC_3.0  Flags: none  Version: 2\n'

    expect 0 "clean requirements <= 2.28 pass" "2.28" "$clean"
    expect 1 "GLIBC_2.29 fails against 2.28" "2.28" "$bad_229"
    expect 1 "GLIBC_2.39 fails against 2.28" "2.28" "$bad_239"
    expect 1 "GLIBC_PRIVATE fails" "2.28" "$bad_priv"
    expect 0 "GLIBC_2.9 passes against 2.28 (numeric compare)" "2.28" "$numeric_29"
    expect 1 "GLIBC_2.28.1 fails against 2.28" "2.28" "$patch_228_1"
    expect 2 "empty or non-GLIBC Version needs fails with exit 2" "2.28" "$empty_needs"
    expect 2 "completely empty input fails with exit 2" "2.28" ""
    echo "OK: self-test (8 cases)"
}

while [ $# -gt 0 ]; do
    case "$1" in
        --self-test)
            self_test
            exit 0
            ;;
        --max)
            [ $# -ge 2 ] || { usage; exit 2; }
            MAX_FLOOR="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            usage
            exit 2
            ;;
    esac
done

run_check "$MAX_FLOOR"
