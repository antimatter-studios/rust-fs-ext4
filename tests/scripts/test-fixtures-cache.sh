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
assert all("if" not in step for step in steps), "a fixtures step is conditional"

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
key="$(scripts/fixtures-key.sh)"
case "$key" in *[!0-9a-f]*) echo "FAIL  the key is not hexadecimal: $key" >&2; exit 1 ;; esac
[ "${#key}" -eq 64 ] || { echo "FAIL  the key is ${#key} characters, not 64" >&2; exit 1; }
echo "ok scripts/fixtures-key.sh prints one key"
