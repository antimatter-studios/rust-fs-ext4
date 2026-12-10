#!/usr/bin/env bash
# Fail when the lockfile is behind a published release of an internal
# dependency, and name every one it is behind.
#
# A dependency here is a range (`rust-fs-core = "0"`), so the manifest never
# needs editing and the version lives in Cargo.lock. That makes the lockfile
# the one thing that can go stale without anyone noticing: the build keeps
# compiling against a release from weeks ago and every test passes against it.
#
# So this reads it out loud. `cargo update --dry-run` writes nothing and
# reports each package it would move; a release that is merely behind on a
# patch is exactly what it prints. The fix is the command in the message and
# the resulting lockfile in the same pull request.
set -euo pipefail

# The internal crates to watch. The harness is a sibling checkout, not a
# crate, so it is not here.
read -r -a watched <<<"${WATCHED_DEPENDENCIES:-rust-fs-core}"

args=()
for package in "${watched[@]}"; do
    args+=(-p "$package")
done

out="$(cargo update "${args[@]}" --dry-run 2>&1)" || {
    printf '%s\n' "$out" >&2
    echo "::error::cargo could not resolve the dependencies to compare them" >&2
    exit 1
}

stale="$(grep -E '^[[:space:]]+Updating [^ ]+ v[0-9][^ ]* -> v[0-9]' <<<"$out" || true)"
if [ -n "$stale" ]; then
    printf '%s\n' "$stale" | sed 's/^[[:space:]]*//' >&2
    for package in "${watched[@]}"; do
        echo "::error::$package in Cargo.lock is behind a published release; run cargo update -p $package and commit Cargo.lock" >&2
    done
    exit 1
fi

echo "Cargo.lock holds the newest published release of: ${watched[*]}"
