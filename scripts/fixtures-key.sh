#!/usr/bin/env bash
# fixtures-key.sh [TREE]   print the key of TREE's fixtures build (default HEAD)
# fixtures-key.sh --files  print what that key is a hash of, one a line
#
# THE KEY NAMES WHAT A FIXTURES BUILD IS MADE FROM, so ci.yml's fixtures job
# can restore the images actions/cache kept for the same inputs and build only
# on a miss (the `fixtures` job). Two trees with one key make the same images,
# so the images are the same for every architecture and every later job that
# reads them.
#
# What the key hashes:
# - the fixture scripts and the recipe data they read (scripts/, test-disks/),
#   which is what `chore fixtures` runs;
# - the tool pins: the kernel and mkfs versions in scripts/vm-setup.sh (above),
#   and the two siblings' refs in chores.yml, the harness's as the commit its
#   tag names (below);
# - the `fixtures` task (chores.yml) and the ci.yml job that runs it, so a
#   change to either makes the kept images unusable;
# - GENERATION, which asks for a rebuild when nothing else changed.
#
# THE HARNESS IS PINNED AT `latest`, A MOVING TAG, so its entry is the commit
# the tag names now, never the word: the images are made by that commit's
# tooling, and a release that moves the tag must make a new key or the images
# the old harness made would answer for ever. A fixed ref is its own answer and
# needs no remote. Every other pin is fixed, so they are hashed as written.
#
# OVER-INCLUSION IS DELIBERATE. scripts/ holds test and verdict scripts that
# cannot change an image; a change to one of them costs one rebuild, where a
# missed input would keep a stale image passing for ever. The runner's OS and
# architecture are in ci.yml's cache key, not here.
#
# The key is read from the tree by blob, so it needs git and does not depend on
# what is checked out. It asks the harness's remote for one thing only: the
# commit its moving tag names.
set -euo pipefail

# Raise this to ask for a new build when no input changed.
GENERATION=1

die() {
    echo "fixtures-key: $*" >&2
    exit 1
}

# The lines of a two-space-indented block of a YAML file: its `  NAME:` line and
# what is indented under it, up to the next line indented two spaces.
#
# awk reads to the end rather than `exit` at the block's end: an early exit can
# close the pipe while `git show` is still writing, git dies of SIGPIPE, and under
# `set -o pipefail` the caller fails silently.
block() {
    git show "$2:$1" | awk -v start="  $3:" '
        done { next }
        $0 == start { inside = 1; print; next }
        inside && (/^  [^ ]/ || /^[^ ]/) { inside = 0; done = 1; next }
        inside { print }'
}

# A value from a tree's chores.yml, read to the end of the file for the same
# SIGPIPE reason `block` is.
field() {
    git show "$1:chores.yml" | awk -v key="$2" '$1 == key && !found { print $2; found = 1 }'
}

# THE HARNESS AS THE COMMIT ITS PIN NAMES. `latest` is resolved against
# LINUX_HARNESS_URL, the way `chore siblings` resolves it, and a tag that
# cannot be read is an error rather than a key over the word. LINUX_HARNESS_SHA
# short-circuits the lookup for an environment that already resolved it.
harness() {
    local tree="${1:-HEAD}" ref url sha
    ref="$(field "$tree" LINUX_HARNESS_REF:)"
    [ -n "$ref" ] || die "no LINUX_HARNESS_REF in chores.yml"
    case "$ref" in
        latest) ;;
        *) printf '%s\n' "$ref"; return 0 ;;
    esac
    if [ -n "${LINUX_HARNESS_SHA:-}" ]; then
        sha="$LINUX_HARNESS_SHA"
    else
        url="$(field "$tree" LINUX_HARNESS_URL:)"
        [ -n "$url" ] || die "no LINUX_HARNESS_URL in chores.yml"
        sha="$(git ls-remote "$url" refs/tags/latest 2>/dev/null | cut -f1)" || sha=""
    fi
    [[ "$sha" =~ ^[0-9a-f]{40}$ ]] ||
        die "cannot resolve the harness's latest tag; set LINUX_HARNESS_SHA to the commit it names"
    printf '%s\n' "$sha"
}

manifest() {
    local tree="${1:-HEAD}" harness_sha
    git rev-parse --verify --quiet "$tree^{tree}" >/dev/null || die "$tree is not a tree"
    # A FAILED RESOLUTION MUST FAIL THE KEY, not hash an empty answer: `die`
    # in a command substitution only ends that subshell, so the harness is
    # resolved here and `set -e` carries its failure out of this function.
    harness_sha="$(harness "$tree")"
    echo "generation=$GENERATION"
    # The fixture scripts and the recipe data they read.
    git ls-tree -r "$tree" -- scripts test-disks
    # Core's pin, and the harness at the commit its tag names. The tool pins in
    # scripts/vm-setup.sh are above.
    git show "$tree:chores.yml" | awk '$1 == "FS_CORE_REF:"'
    printf 'harness %s\n' "$harness_sha"
    git ls-tree "$tree" -- fs-linux-test-harness.toml
    # What runs the build.
    block chores.yml "$tree" fixtures
    block .github/workflows/ci.yml "$tree" fixtures
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi | cut -d' ' -f1
}

cd "$(dirname "${BASH_SOURCE[0]}")/.."
case "${1:-}" in
    --files) manifest "${2:-HEAD}" ;;
    *) manifest "${1:-HEAD}" | sha256 ;;
esac
