#!/usr/bin/env bash
# The fixtures cache: one key, one writer on main, and a build only on a miss.
#
# ci.yml's `fixtures` job restores the images under the key
# scripts/fixtures-key.sh prints and builds only on a miss, and
# fixtures-cache.yml makes a cold build on main every week, with no restore,
# so a key that misses an input cannot keep a stale image passing for ever.
# This checks that both halves still agree on the key, and that the build is
# what a miss runs.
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
ci = read(workflows / "ci.yml")
fixtures = ci["jobs"]["fixtures"]
steps = fixtures["steps"]

key = next(step for step in steps if step.get("id") == "key")
restore = next(step for step in steps if step.get("id") == "cache")
save = next(step for step in steps if str(step.get("name")) == "Keep the fixtures")

# One expression, both halves: the OS and the arch in the key, the inputs in
# what scripts/fixtures-key.sh prints.
expression = "fixtures-${{ runner.os }}-${{ runner.arch }}-${{ steps.key.outputs.key }}"
assert key["run"].strip() == 'echo "key=$(scripts/fixtures-key.sh)" >> "$GITHUB_OUTPUT"', key
assert restore["uses"].startswith("actions/cache/restore@"), restore
assert restore["with"]["key"] == save["with"]["key"] == expression
assert restore["with"]["path"] == save["with"]["path"] == "test-disks/*.img"
assert restore["with"]["restore-keys"] == "fixtures-${{ runner.os }}-${{ runner.arch }}-"

# A miss builds; a hit goes straight to the pack the later jobs download.
miss = "steps.cache.outputs.cache-hit != 'true'"
build = next(step for step in steps if step.get("run") == "chore fixtures")
assert build["if"] == miss, build
assert save["if"] == miss, save
for step in steps[steps.index(restore) + 1:]:
    name = str(step.get("name"))
    if name in ("Pack fixtures with their sparse extents",):
        continue
    if step is build or step is save:
        continue
    if "vm-host.outputs" in str(step.get("with", {}).get("key", "")):
        assert step.get("if") == miss, step
    if name in ("chore fixtures", "KVM, QEMU and Vagrant"):
        assert step.get("if") == miss, step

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
    "fixtures-" in str(step.get("with", {}).get("key", "")) and step["uses"].startswith("actions/cache/restore@")
    for step in cold
), cold
saved = next(step for step in cold if step.get("uses","").startswith("actions/cache/save@"))
assert saved["with"]["key"] == expression, saved
print("ok one fixtures key, main seeds it and ci.yml builds only on a miss")
PYTEST

bash -n scripts/fixtures-key.sh
[ -x scripts/fixtures-key.sh ] || { echo "FAIL  scripts/fixtures-key.sh is not executable" >&2; exit 1; }
key="$(scripts/fixtures-key.sh)"
case "$key" in *[!0-9a-f]*) echo "FAIL  the key is not hexadecimal: $key" >&2; exit 1 ;; esac
[ "${#key}" = 64 ] || { echo "FAIL  the key is ${#key} characters, not 64" >&2; exit 1; }
echo "ok scripts/fixtures-key.sh prints one key"
