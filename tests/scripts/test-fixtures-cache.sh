#!/usr/bin/env bash
# The fixtures cache: one key, one writer on main, and a build only on a miss.
#
# ci.yml's `fixtures` job restores the images under the key
# scripts/fixtures-key.sh prints and rebuilds only when an image is missing
# or older than the recipe, and fixtures-cache.yml makes a cold build on main
# every week, so a key that misses an input cannot keep a stale image passing
# for ever. This checks that both halves still agree on the key, and that no
# step of the job is conditional -- a step whose `if:` is false does not gate,
# and this job's images must come from a step that does.
#
#   bash tests/scripts/test-fixtures-cache.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

python3 - <<'PYTEST'
from pathlib import Path

import yaml


def read(path):
    return yaml.safe_load(path.read_text())


workflows = Path(".github/workflows")
ci = read(workflows / "ci.yml")["jobs"]["fixtures"]
steps = ci["steps"]

key = next(step for step in steps if step.get("id") == "key")
cache = next(step for step in steps if step.get("id") == "cache")
build = next(step for step in steps if step.get("run") == "chore fixtures")

# One expression for both halves: the OS and the arch in the key, the
# inputs in what scripts/fixtures-key.sh prints.
expression = "fixtures-${{ runner.os }}-${{ runner.arch }}-${{ steps.key.outputs.key }}"
assert key["run"].strip() == 'echo "key=$(scripts/fixtures-key.sh)" >> "$GITHUB_OUTPUT"', key
assert cache["uses"].startswith("actions/cache@"), cache
assert cache["with"]["key"] == expression
assert cache["with"]["path"] == "test-disks/*.img"
assert cache["with"]["restore-keys"] == "fixtures-${{ runner.os }}-${{ runner.arch }}-"

# A restored set is stamped newer than the recipe that makes it, so `chore
# fixtures` is up to date without a build. A step may not carry `if:` in
# this job, so the skip is the recipe's own answer rather than a condition.
before = steps[: steps.index(build)]
stamp = next(step for step in before if "touch test-disks/*.img" in str(step.get("run")))
assert "[ " not in str(stamp.get("run")), "the stamp step must read the cache with compgen"
# Three steps may carry `if:` and none can skip a build: the memory report
# and the resource report run after the job and only read, and they are the
# steps whose names say so. Everything else stays unconditional, so a
# restored set is skipped by the recipe's own answer and by nothing else.
reports = {"Memory the job held", "Report what the job held"}
assert all(
    "if" not in step or str(step.get("name", "")) in reports
    for step in steps
), "a fixtures step is conditional"

writer = read(workflows / "fixtures-cache.yml")
triggers = writer[True]  # PyYAML reads the unquoted YAML key "on" as true.
assert set(triggers) == {"push", "schedule", "workflow_dispatch"}, triggers
main = "github.ref == 'refs/heads/main'"
for job in ("save-gate", "save"):
    assert writer["jobs"][job]["if"] == main, job
assert writer["jobs"]["save"]["needs"] == "save-gate"
cold = writer["jobs"]["save"]["steps"]
assert any(step.get("run") == "chore fixtures" for step in cold), cold
assert not any(
    "fixtures-" in str(step.get("with", {}).get("key", ""))
    and step["uses"].startswith("actions/cache/restore@")
    for step in cold
), cold
saved = next(step for step in cold if step.get("uses", "").startswith("actions/cache/save@"))
assert saved["with"]["key"] == expression, saved
print("ok one fixtures key, main seeds it and ci.yml builds only on a miss")
PYTEST

bash -n scripts/fixtures-key.sh
[ -x scripts/fixtures-key.sh ] || { echo "FAIL  scripts/fixtures-key.sh is not executable" >&2; exit 1; }

# A MOVING TAG IS FOLLOWED TO THE COMMIT IT NAMES. chores.yml pins the harness
# at `latest`, which names a new commit every release: a key over the word
# would answer the images the old harness made for ever, and the weekly cold
# build in fixtures-cache.yml would save them again under that same key.
#
# The harness is a local repository here -- the lookup the script makes is the
# real one (`git ls-remote`), and the test needs no network.
tmp="$(mktemp -d "${TMPDIR:-/tmp}/fixtures-key.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
harness="$tmp/harness"
git init -q "$harness"
printf 'one\n' >"$harness/one"
commit_harness() {
    git -C "$harness" add -A
    git -C "$harness" -c user.email=fixtures@test -c user.name=fixtures \
        commit -qm "$1"
}
commit_harness one
git -C "$harness" tag latest
# The checkout: the key script and this chores.yml, the harness URL and its
# ref replaced, committed so the script can read the tree by blob.
checkout() { # <harness url> <ref>
    rm -rf "$tmp/co"
    mkdir -p "$tmp/co/scripts" "$tmp/co/test-disks" "$tmp/co/.github/workflows"
    cp scripts/fixtures-key.sh "$tmp/co/scripts/"
    # The key hashes the `fixtures` blocks of both files that run the build.
    cp .github/workflows/ci.yml "$tmp/co/.github/workflows/"
    sed -e "s#^\( *LINUX_HARNESS_URL:\).*#\1 $1#" \
        -e "s#^\( *LINUX_HARNESS_REF:\).*#\1 $2#" chores.yml >"$tmp/co/chores.yml"
    : >"$tmp/co/test-disks/.gitkeep"
    git -C "$tmp/co" init -q
    git -C "$tmp/co" add -A
    git -C "$tmp/co" -c user.email=fixtures@test -c user.name=fixtures commit -qm co
}
key() { ( cd "$tmp/co" && bash scripts/fixtures-key.sh ); }

checkout "$harness" latest
first="$(key)"
case "$first" in *[!0-9a-f]*) echo "FAIL  the key is not hexadecimal: $first" >&2; exit 1 ;; esac
[ "${#first}" -eq 64 ] || { echo "FAIL  the key is ${#first} characters, not 64" >&2; exit 1; }
[ "$(key)" = "$first" ] || { echo "FAIL  the key moves while its tag stands still" >&2; exit 1; }
# A pinned ref is its own answer: it needs no remote at all.
checkout "$tmp/no-such-harness" v9.9.9
key >/dev/null || { echo "FAIL  a pinned harness ref needed its remote" >&2; exit 1; }
checkout "$harness" latest
printf 'two\n' >"$harness/two"
commit_harness two
git -C "$harness" tag -f latest >/dev/null
[ "$(key)" != "$first" ] ||
    { echo "FAIL  the key did not change when the harness's latest tag moved" >&2; exit 1; }
echo "ok the key follows the harness's latest tag to the commit it names"
# A tag that cannot be read is an error, never a key over the word.
checkout "$tmp/no-such-harness" latest
key >/dev/null 2>&1 && { echo "FAIL  an unreadable harness tag gave a key" >&2; exit 1; }
# An environment that already resolved the tag names the commit it is building,
# and the lookup is skipped.
checkout "$tmp/no-such-harness" latest
[ "$(LINUX_HARNESS_SHA="$(git -C "$harness" rev-parse latest)" key)" != "$first" ] ||
    { echo "FAIL  LINUX_HARNESS_SHA was ignored" >&2; exit 1; }
echo "ok scripts/fixtures-key.sh prints one key"
