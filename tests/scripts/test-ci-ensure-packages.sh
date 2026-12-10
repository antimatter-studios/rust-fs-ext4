#!/usr/bin/env bash
# Every workflow installs a package through rust-fs-core's one script, run in
# place from the sibling checkout and only after that checkout put it there.
#
# The script's own behaviour is rust-fs-core's test, beside the script
# (tests/scripts/test-ci-ensure-packages.sh there): this repository carries no
# copy of it any more, and a case here would assert what core already does.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
core="$repo/../rust-fs-core/scripts/ci-ensure-packages.sh"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fail() { echo "FAIL  $*" >&2; exit 1; }

# Keep workflow installs on core's path as script callers do.
reaches_apt_directly() {
    grep -nE 'apt-get .*\b(update|install)\b' "$1"/*.yml || :
}
# The caller's own checkout has no such script, so a call that resolves there
# runs nothing at all.
copies_in_the_caller() {
    grep -nE 'run: .*\bbash scripts/ci-ensure-packages\.sh' "$1"/*.yml || :
}
# The one call site shape: core's script, in place, with the prefix its
# caller supplies.
calls_without_via() {
    grep -hE 'run: .*\bbash \.\./rust-fs-core/scripts/ci-ensure-packages\.sh' "$1"/*.yml |
        grep -vE 'ci-ensure-packages\.sh --via ' || :
}
# THE CALL COMES AFTER THE CHECKOUT. A call before the sibling exists runs
# nothing, and the build it makes possible then fails with the package missing.
call_before_the_checkout() {
    python3 - "$1" <<'PY'
import glob
import os
import sys

import yaml

problems = []
for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.yml"))):
    with open(path) as handle:
        workflow = yaml.safe_load(handle) or {}
    for name, job in (workflow.get("jobs") or {}).items():
        steps = (job or {}).get("steps") or []
        runs = [step.get("run", "") or "" for step in steps]
        checkout = [
            i for i, (step, run) in enumerate(zip(steps, runs))
            if run.strip() == "chore siblings"
            or step.get("name") == "clone rust-fs-core sibling"
        ]
        calls = [
            i for i, run in enumerate(runs)
            if "../rust-fs-core/scripts/ci-ensure-packages.sh" in run
        ]
        for call in calls:
            if not checkout or call < min(checkout):
                problems.append(
                    f"{os.path.basename(path)} {name}: the package guard runs "
                    f"before the core checkout"
                )
print("\n".join(problems))
PY
}

if [[ -n "$(reaches_apt_directly "$repo/.github/workflows")" ]]; then
    fail "workflow package setup must use core's scripts/ci-ensure-packages.sh:" \
        "$(reaches_apt_directly "$repo/.github/workflows")"
fi
if [[ -n "$(copies_in_the_caller "$repo/.github/workflows")" ]]; then
    fail "a workflow runs scripts/ci-ensure-packages.sh from this checkout, which" \
        "has none: $(copies_in_the_caller "$repo/.github/workflows")"
fi
if [[ -n "$(calls_without_via "$repo/.github/workflows")" ]]; then
    fail "a workflow calls core's package script without --via:" \
        "$(calls_without_via "$repo/.github/workflows")"
fi
before="$(call_before_the_checkout "$repo/.github/workflows")"
if [[ -n "$before" ]]; then
    fail "$before"
fi

# The sibling's copy takes `--via`, which is the shape every call site names.
# A sibling that is not checked out here leaves the pin unproven rather than
# failing a developer's run: CI checks it out with `chore siblings` first.
if [[ -f "$core" ]]; then
    grep -q -- '--via' "$core" ||
        fail "the pinned ../rust-fs-core has no scripts/ci-ensure-packages.sh that takes --via"
else
    echo "note  ../rust-fs-core is not checked out; the pinned copy is unproven here"
fi

# A guard that cannot fail is indistinguishable from no guard: the same
# checks, driven against a copy of the workflows this test breaks.
mkdir -p "$work/workflows"
cp "$repo"/.github/workflows/*.yml "$work/workflows/"

sed -i 's/ --via [^ ]*//' "$work/workflows/ci.yml"
if [[ -z "$(calls_without_via "$work/workflows")" ]]; then
    fail "the call-site guard passes a copy that calls the script without --via"
fi
cp "$repo"/.github/workflows/*.yml "$work/workflows/"
sed -i 's/\.\.\/rust-fs-core\/scripts\/ci-ensure-packages\.sh/scripts\/ci-ensure-packages.sh/' \
    "$work/workflows/ci.yml"
if [[ -z "$(copies_in_the_caller "$work/workflows")" ]]; then
    fail "the in-place guard passes a copy that runs the caller's own script"
fi
cp "$repo"/.github/workflows/*.yml "$work/workflows/"
sed -i 's/ci-ensure-packages\.sh/apt-get install/' "$work/workflows/ci.yml"
if [[ -z "$(reaches_apt_directly "$work/workflows")" ]]; then
    fail "the apt-get guard passes a copy that installs by itself"
fi
cp "$repo"/.github/workflows/*.yml "$work/workflows/"
python3 - "$work/workflows/ci.yml" <<'PY'
import sys

import yaml

path = sys.argv[1]
with open(path) as handle:
    workflow = yaml.safe_load(handle)
steps = workflow["jobs"]["unit"]["steps"]
call = next(
    i for i, step in enumerate(steps)
    if "../rust-fs-core/scripts/ci-ensure-packages.sh" in (step.get("run") or "")
)
# Before the checkout that puts the sibling on disk, where the guard must fail.
steps.insert(0, steps.pop(call))
with open(path, "w") as handle:
    yaml.safe_dump(workflow, handle, sort_keys=False)
PY
if [[ -z "$(call_before_the_checkout "$work/workflows")" ]]; then
    fail "the ordering guard passes a copy that calls the script before the core checkout"
fi

echo "ci packages: 6 cases passed"
