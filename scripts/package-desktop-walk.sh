#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# Collect the D.5 installed-identity desktop walk package (WI-1002) after
# `bun run tauri build` has bundled a normal release:
#
#   bash scripts/package-desktop-walk.sh macos
#   bash scripts/package-desktop-walk.sh windows
#
# macos    expects exactly one AppRafter.app under desktop/target/release/bundle/macos/
#          (a plain `--bundles app` release build) and packs it into a single tar.gz:
#          tar, never zip — the archive must keep symlinks, the executable bit and the
#          .app layout, or the bundle stops being an installed identity on macOS.
# windows  expects exactly one NSIS installer under desktop/target/release/bundle/nsis/
#          (a plain `--bundles nsis` release build) and copies it verbatim. The bare
#          target/release/apprafter-desktop.exe is NOT a package and is never taken.
#
# Both write desktop/target/release/bundle/walk/:
#   <artifact>     the package itself
#   manifest.txt   source commit, OS, artifact name, sha256
#   SHA256SUMS     the standard two-space checksum list, so the receiver can verify:
#                    shasum -a 256 -c SHA256SUMS   (macOS)
#                    sha256sum -c SHA256SUMS       (Windows Git Bash)
#
# The macOS bundle identity is read from Info.plist as FIELDS: CFBundleIdentifier
# must be exactly dev.apprafter.desktop and CFBundleExecutable exactly
# apprafter-desktop. On macOS plutil extracts the fields (also from a binary
# plist); offline, the XML tauri emits is parsed by exact key adjacency, so a
# decoy — another key's value anywhere in the plist that merely CONTAINS the
# expected string — is not accepted as the identifier.
#
# FAIL CLOSED: zero candidates, several candidates, a bundle named other than
# AppRafter.app, a wrong or unreadable CFBundleIdentifier/CFBundleExecutable, a
# non-executable main binary, an archive missing the Info.plist or the main
# binary, a main binary archived without its executable bit, a symlink or its
# target lost in the archive, or an empty installer each abort with a non-zero
# status and leave no output behind. WALK_COMMIT overrides the recorded commit
# (CI passes github.sha); without it the script records `git rev-parse HEAD`.
# RUNNER_OS overrides the recorded OS when set (CI); otherwise `uname -s`.
#
# The archive is asserted against listings written to plain files first. Grepping
# a tar stream — or a captured listing piped into grep -q — is a race: the reader
# exits at the first match, the writer dies of SIGPIPE, and pipefail turns a
# perfectly good 900-resource archive into a false refusal (reproduced with
# bsdtar 3.8.9 and GNU tar). A regular file has no producer to lose.
#
# Needs bash, tar, find, readlink and a sha256 (sha256sum, or shasum on macOS).
# No network, no signing, no secrets: this only verifies, packs and hashes what
# the release build already made.

set -euo pipefail

usage() {
    echo "usage: bash scripts/package-desktop-walk.sh macos|windows" >&2
}

out_dir=""
tmp_listing=""
tmp_verbose=""

die() {
    printf 'ERROR: %s\n' "$*" >&2
    if [ -n "$out_dir" ]; then
        rm -rf "$out_dir"
    fi
    exit 1
}

cleanup() {
    if [ -n "$tmp_listing" ]; then
        rm -f "$tmp_listing"
    fi
    if [ -n "$tmp_verbose" ]; then
        rm -f "$tmp_verbose"
    fi
}
trap cleanup EXIT

[ $# -eq 1 ] || { usage; exit 2; }
mode=$1
case $mode in
    macos | windows) ;;
    *) usage; exit 2 ;;
esac

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[ -d "$repo_root/desktop" ] || die "this is not the repository root: $repo_root"
bundle_dir="$repo_root/desktop/target/release/bundle"
[ -d "$bundle_dir" ] || die "no $bundle_dir — run 'bun run tauri build' first"
out_dir="$bundle_dir/walk"
rm -rf "$out_dir"
mkdir -p "$out_dir"
tmp_listing=$(mktemp "${TMPDIR:-/tmp}/apprafter-walk-listing.XXXXXXXXXX")
tmp_verbose=$(mktemp "${TMPDIR:-/tmp}/apprafter-walk-verbose.XXXXXXXXXX")

if [ -n "${WALK_COMMIT:-}" ]; then
    commit=$WALK_COMMIT
else
    commit=$(git -C "$repo_root" rev-parse HEAD) || die "no commit to record: set WALK_COMMIT"
fi
os_name=${RUNNER_OS:-$(uname -s)}

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        die "no sha256sum and no shasum on PATH"
    fi
}

plist_field() {
    # plist_field <plist> <key> — print the value of the <string> that follows
    # <key>KEY</key>, or fail. plutil reads the plist properly where it exists
    # (macOS, binary plists included); the awk fallback parses the XML tauri
    # emits, matching the whole trimmed key element exactly, so a value that
    # merely CONTAINS the expected string elsewhere in the plist is never read
    # as this field's value.
    local plist=$1 key=$2 value
    if command -v plutil >/dev/null 2>&1; then
        value=$(plutil -extract "$key" raw -o - "$plist") || return 1
        printf '%s\n' "$value"
        return 0
    fi
    awk -v key="$key" '
        {
            line = $0
            gsub(/^[ \t\r]+/, "", line)
            gsub(/[ \t\r]+$/, "", line)
            if (line == "<key>" key "</key>") {
                want = 1
                next
            }
            if (want == 1) {
                if (line ~ /^<string>.*<\/string>$/) {
                    sub(/^<string>/, "", line)
                    sub(/<\/string>$/, "", line)
                    print line
                    found = 1
                    exit
                }
                notstring = 1
                exit
            }
        }
        END { if (found != 1) exit 1 }
    ' "$plist"
}

archived_symlink_ok() {
    # archived_symlink_ok <member-path> <target> — the verbose listing holds a
    # line that IS <member-path> archived as a symlink (`l` mode) to exactly
    # <target>: the whole line reads `l… <member> -> <target>`, whitespace
    # before the member (every tar puts the mode first) and nothing after the
    # target. A line that merely ends or contains that text under a different
    # prefix (evil/AppRafter.app/…) lacks the space and does not count.
    local rel=$1 target=$2 line ok=0
    while IFS= read -r line; do
        case $line in
            l*" ${rel} -> ${target}") ok=1 ; break ;;
        esac
    done < <(grep -F -- " ${rel} -> ${target}" "$tmp_verbose")
    [ "$ok" -eq 1 ]
}

record() {
    # record <artifact-file> — copy nothing, hash and register the artifact in place.
    artifact_path=$1
    artifact_name=${artifact_path##*/}
    artifact_sha=$(sha256_file "$artifact_path") || die "cannot hash $artifact_path"
    printf 'commit=%s\nos=%s\nartifact=%s\nsha256=%s\n' \
        "$commit" "$os_name" "$artifact_name" "$artifact_sha" >"$out_dir/manifest.txt"
    printf '%s  %s\n' "$artifact_sha" "$artifact_name" >"$out_dir/SHA256SUMS"
    echo "walk package ready:"
    echo "  artifact: $artifact_path"
    echo "  sha256:   $artifact_sha"
    echo "  commit:   $commit"
    echo "  os:       $os_name"
    echo "  manifest: $out_dir/manifest.txt SHA256SUMS"
}

case $mode in
    macos)
        app_dir=$bundle_dir/macos
        [ -d "$app_dir" ] || die "no $app_dir — run 'bun run tauri build --bundles app' first"
        shopt -s nullglob
        apps=("$app_dir/"*.app)
        shopt -u nullglob
        [ ${#apps[@]} -eq 1 ] ||
            die "expected exactly one .app bundle under $app_dir, found ${#apps[@]}: $(ls -d "$app_dir"/*.app 2>/dev/null || echo none)"
        app=${apps[0]}
        bundle_name=${app##*/}
        [ "$bundle_name" = "AppRafter.app" ] ||
            die "unexpected bundle name $bundle_name — the release build must bundle productName AppRafter"
        bin_rel="$bundle_name/Contents/MacOS/apprafter-desktop"
        [ -f "$app/Contents/Info.plist" ] || die "bundle has no Contents/Info.plist"

        # The installed identity is the plist's own two fields, read as fields.
        bundle_ident=$(plist_field "$app/Contents/Info.plist" CFBundleIdentifier) ||
            die "cannot read CFBundleIdentifier from Info.plist (missing key, or a binary plist without plutil)"
        [ "$bundle_ident" = "dev.apprafter.desktop" ] ||
            die "CFBundleIdentifier is '$bundle_ident', expected dev.apprafter.desktop"
        bundle_exec=$(plist_field "$app/Contents/Info.plist" CFBundleExecutable) ||
            die "cannot read CFBundleExecutable from Info.plist"
        [ "$bundle_exec" = "apprafter-desktop" ] ||
            die "CFBundleExecutable is '$bundle_exec', expected apprafter-desktop"
        [ -x "$app/Contents/MacOS/apprafter-desktop" ] ||
            die "Contents/MacOS/apprafter-desktop missing or not executable"

        archive_name="apprafter-desktop-walk-macos-${commit:0:12}.tar.gz"
        tar -czf "$out_dir/$archive_name" -C "$app_dir" "$bundle_name" ||
            die "tar failed packing $bundle_name"

        # Read the whole listing back into plain files before asserting anything;
        # see the header for the SIGPIPE race this avoids.
        tar -tzf "$out_dir/$archive_name" >"$tmp_listing" ||
            die "archive unreadable: $archive_name"
        tar -tvzf "$out_dir/$archive_name" >"$tmp_verbose" ||
            die "archive unreadable: $archive_name"

        # The layout: the two members the receiver must find, exactly named.
        grep -F -x -q -- "$bundle_name/Contents/Info.plist" "$tmp_listing" ||
            die "Info.plist missing from the archive"
        grep -F -x -q -- "$bin_rel" "$tmp_listing" ||
            die "main binary missing from the archive"
        # Permissions: the binary's archived line carries its executable bit
        # (mode first, path last and space-preceded in GNU tar and bsdtar alike).
        grep -E -q "^-rwx.* $bin_rel\$" "$tmp_verbose" ||
            die "the archived main binary lost its executable bit"
        # Symlinks: every source symlink archived under the same path, still a
        # symlink, pointing at the same target.
        link_rels=()
        link_targets=()
        while IFS= read -r link; do
            link_rels+=("${link#"$app_dir"/}")
            link_targets+=("$(readlink "$link")")
        done < <(find "$app" -type l -print)
        n_syms=${#link_rels[@]}
        k=0
        while [ "$k" -lt "$n_syms" ]; do
            grep -F -x -q -- "${link_rels[$k]}" "$tmp_listing" ||
                die "symlink ${link_rels[$k]} missing from the archive"
            archived_symlink_ok "${link_rels[$k]}" "${link_targets[$k]}" ||
                die "symlink ${link_rels[$k]} did not survive the archive as a symlink to ${link_targets[$k]}"
            k=$((k + 1))
        done
        record "$out_dir/$archive_name"
        ;;
    windows)
        nsis_dir=$bundle_dir/nsis
        [ -d "$nsis_dir" ] || die "no $nsis_dir — run 'bun run tauri build --bundles nsis' first"
        shopt -s nullglob
        installers=("$nsis_dir/"*-setup.exe)
        shopt -u nullglob
        [ ${#installers[@]} -eq 1 ] ||
            die "expected exactly one NSIS installer under $nsis_dir, found ${#installers[@]}: $(ls "$nsis_dir"/*.exe 2>/dev/null || echo none)"
        installer=${installers[0]}
        [ -s "$installer" ] || die "installer ${installer##*/} is empty"
        cp "$installer" "$out_dir/${installer##*/}"
        cmp -s "$installer" "$out_dir/${installer##*/}" ||
            die "the copied installer differs from the NSIS output"
        record "$out_dir/${installer##*/}"
        ;;
esac
