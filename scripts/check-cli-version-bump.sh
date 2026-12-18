#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# check-cli-version-bump.sh — fail if CLI source changed since the monorepo tag
# matching `cli/Cargo.toml`'s version was PUBLISHED, without bumping it.
#
# ## Why
#
# The sibling `check-operator-version-bump.sh` has guarded the operator since
# the 0.2.40/0.2.41 double-yank. The CLI had no equivalent, and the gap is the
# same shape with a different consequence: `release-cli.yml` builds from a
# `v<version>` tag, so a CLI change riding an ALREADY-TAGGED version is not
# published by anything — `apprafter --version` then reports a release whose
# code it does not contain, and the fix simply never reaches a user.
#
# That happened: the D26 sequential-restore fix (a75f0dc) landed after v0.2.52
# was tagged and pushed, `cli/Cargo.toml` still read 0.2.52, and nothing
# complained. The chart has a drift guard that FORCES a bump; the operator has
# this check; the CLI had neither, so it was the one that slipped.
#
# ## What it checks
#
# If `v<version>` exists on the remote AND any CLI source changed since it, the
# version must move. Docs and the generated CLI reference are excluded: they are
# regenerated FROM the clap tree and cannot change the shipped binary.
#
# Usage: check-cli-version-bump.sh [remote]   (default: origin)

set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib/published-tag.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/published-tag.sh"

MANIFEST="cli/Cargo.toml"
REMOTE="${1:-origin}"

# The workspace version — the `[workspace.package] version` line, which every
# crate inherits and which `release-cli.yml` builds under.
version="$(awk '/^\[workspace\.package\]/{f=1} f && /^version/{gsub(/[" ]/,"",$3); print $3; exit}' "$MANIFEST")"
if [[ -z "${version:-}" ]]; then
    echo "::error::could not read workspace.package version from $MANIFEST" >&2
    exit 2
fi
tag="v${version}"

# Source that changes the SHIPPED binary, which is the only thing this guard is
# about. `release-cli.yml` builds `-p apprafter` and nothing else, so two things
# inside `cli/` are excluded because a change to either ships nowhere:
#
#   * `cli/**/*.md` — prose, and the generated reference lives under docs/;
#   * `cli/docsgen/**` — the documentation generator and drift gate. It is a
#     build-and-CI tool run by `just lint`; no release workflow packages it.
#     Without this exclusion a docs-only change that touches the gate demands a
#     CLI version bump that would ship an identical binary under a new number.
#   * `cli/apprafter-backup/Dockerfile` — container build recipe for the
#     in-cluster backup runner (`release-backup-runner.yml` / `apprafter-backup/v*`),
#     never compiled or packaged into `apprafter` by `release-cli.yml`.
paths=(cli ":(exclude)cli/**/*.md" ":(exclude)cli/docsgen/**" ":(exclude)cli/apprafter-backup/Dockerfile")

# Published, in flight, or undecided — see scripts/lib/published-tag.sh for
# why "the remote could not be asked" is no longer read as "in flight".
resolve_published_tag "$REMOTE" "v" "$version"
case "$TAG_STATE" in
    undecided) version_guard_undecided "$TAG_WHY" || exit 1; exit 0 ;;
    in-flight)
        echo "OK: ${tag} not yet on ${REMOTE} — version bump is in flight."
        exit 0
        ;;
esac

if # Compare the tag against the INDEX, not HEAD. As a pre-commit hook this runs
# BEFORE the commit exists, so a `tag..HEAD` diff cannot see the very change
# being committed — the guard passes, and only fires on the NEXT commit, by
# which point the incomplete one has already landed. (Found 2026-09-22: an
# `argocd-cue-cmp/Dockerfile` edit committed with no `version.cue` bump, waved
# through by this hook and caught afterwards by `just lint`.) `--cached`
# compares the tag to the index, which in CI equals HEAD and at pre-commit time
# is exactly the tree about to become the commit.
git diff --cached --quiet "refs/tags/${tag}" -- "${paths[@]}"; then
    echo "OK: no CLI source change since ${tag}."
    exit 0
fi

changed="$(git diff --cached --name-only "refs/tags/${tag}" -- "${paths[@]}" | head -20)"
cat >&2 <<EOF
::error::CLI source changed since ${tag} was PUBLISHED, but cli/Cargo.toml still
reads ${version}. release-cli.yml builds from the tag, so this change ships
nowhere and \`apprafter --version\` reports a release it does not contain.

Bump [workspace.package] version in ${MANIFEST}, regenerate cli/Cargo.lock IN THE
SAME COMMIT (release-cli.yml runs --locked and fails if the lock lags), and tag
the release commit.

Changed since ${tag}:
${changed}
EOF
exit 1
