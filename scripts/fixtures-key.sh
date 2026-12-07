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
#   and the two siblings' refs in chores.yml, harness included;
# - the `fixtures` task (chores.yml) and the ci.yml job that runs it, so a
#   change to either makes the kept images unusable;
# - GENERATION, which asks for a rebuild when nothing else changed.
#
# OVER-INCLUSION IS DELIBERATE. scripts/ holds test and verdict scripts that
# cannot change an image; a change to one of them costs one rebuild, where a
# missed input would keep a stale image passing for ever. The runner's OS and
# architecture are in ci.yml's cache key, not here.
#
# The key is read from the tree by blob, so it needs git and nothing else and
# does not depend on what is checked out.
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

manifest() {
    local tree="${1:-HEAD}"
    git rev-parse --verify --quiet "$tree^{tree}" >/dev/null || die "$tree is not a tree"
    echo "generation=$GENERATION"
    # The fixture scripts and the recipe data they read.
    git ls-tree -r "$tree" -- scripts test-disks
    # The sibling pins, the harness's included, and the tool pins in
    # scripts/vm-setup.sh above.
    git show "$tree:chores.yml" | awk '$1 == "FS_CORE_REF:" || $1 == "LINUX_HARNESS_REF:"'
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
