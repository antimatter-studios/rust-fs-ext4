#!/usr/bin/env bash
# A kept copy of chore is maintained on main (rust-fs-core#658, #687).
#
# install-chore falls back on the last tarball it verified when release
# storage is down, and GitHub serves a cache entry to every branch only when
# the default branch saved it, dropping an entry unused for seven days. This
# repository's pushes to main have been rarer than that, so keep-chore.yml
# calls rust-fs-core's keep-chore workflow on a schedule that saves the copy
# for Linux x86_64 and macOS arm64 more than once a week.
#
# Refuses a missing workflow, a wrong callee, no schedule, a schedule that
# cannot keep a copy within seven days, or no workflow_dispatch.
#
#   bash tests/scripts/test-keep-chore-workflow.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CALLEE="antimatter-studios/rust-fs-core/.github/workflows/keep-chore.yml@latest"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required; run 'chore tools'"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

check() {
    python3 - "$1" "$CALLEE" <<'PY'
import sys
from pathlib import Path

import yaml

root = Path(sys.argv[1])
callee = sys.argv[2]
path = root / "keep-chore.yml"
if not path.exists():
    sys.exit("keep-chore.yml is missing")
doc = yaml.load(path.read_text(), Loader=yaml.BaseLoader)
if not isinstance(doc, dict):
    sys.exit("keep-chore.yml is not a mapping")
problems = []
triggers = doc.get("on")
if not isinstance(triggers, dict):
    problems.append("keep-chore.yml has no on: triggers")
    triggers = {}
if "workflow_dispatch" not in triggers:
    problems.append("keep-chore.yml has no workflow_dispatch")
schedule = triggers.get("schedule")
if not isinstance(schedule, list) or not schedule:
    problems.append("keep-chore.yml has no schedule")
else:
    crons = [entry.get("cron") for entry in schedule if isinstance(entry, dict)]
    if len(crons) != 1 or not crons[0]:
        problems.append("keep-chore.yml schedule has no single cron")
    else:
        cron = str(crons[0]).strip()
        fields = cron.split()
        if len(fields) != 5:
            problems.append(f"keep-chore.yml cron {cron!r} is not five fields")
        else:
            days = fields[4]
            if days == "*":
                count = 7
            elif days.startswith("*/"):
                try:
                    step = int(days[2:])
                except ValueError:
                    step = 0
                count = len(range(step, 7, step)) if step > 0 else 0
            else:
                count = len(days.split(","))
            if count < 2:
                problems.append(
                    f"keep-chore.yml runs {count} time(s) a week; needs at least 2 so a copy is kept within seven days"
                )
jobs = doc.get("jobs")
if not isinstance(jobs, dict) or not jobs:
    problems.append("keep-chore.yml has no jobs")
else:
    if not any(isinstance(job, dict) and job.get("uses") == callee
               for job in jobs.values()):
        problems.append(f"keep-chore.yml does not call {callee}")
    extra = [name for name, job in jobs.items()
             if not isinstance(job, dict) or job.get("uses") != callee]
    if extra:
        problems.append("keep-chore.yml has jobs that are not the core caller: " + ", ".join(extra))
if problems:
    print("\n".join(problems))
sys.exit(1 if problems else 0)
PY
}

work="$(mktemp -d "${TMPDIR:-/tmp}/keep-chore-check.XXXXXX")"
trap 'rm -rf "$work"' EXIT

passes=0
if out="$(check "$REPO/.github/workflows" 2>&1)"; then
    echo "ok keep-chore.yml calls core's workflow twice a week"
    passes=$((passes + 1))
else
    echo "FAIL  keep-chore.yml: $out" >&2
    exit 1
fi

fresh() {
    rm -rf "$work/workflows"
    mkdir -p "$work/workflows"
    if [ -f "$REPO/.github/workflows/keep-chore.yml" ]; then
        cp "$REPO/.github/workflows/keep-chore.yml" "$work/workflows/"
    fi
}

expect_refusal() {
    what="$1"
    if out="$(check "$work/workflows" 2>&1)"; then
        echo "FAIL  the guard passes a copy where $what" >&2
        exit 1
    fi
    echo "ok refused: $what"
    passes=$((passes + 1))
}

fresh
rm -f "$work/workflows/keep-chore.yml"
expect_refusal "keep-chore.yml is missing"

fresh
sed -i 's|rust-fs-core/.github/workflows/keep-chore.yml@latest|rust-fs-core/.github/workflows/keep-chore.yml@v0.1.0|' \
    "$work/workflows/keep-chore.yml"
expect_refusal "keep-chore.yml calls a pinned tag instead of latest"

fresh
python3 - "$work/workflows/keep-chore.yml" <<'PY'
import re, sys
p = sys.argv[1]
t = open(p).read()
t = re.sub(r"(?m)^(\s*- cron:).*$", r"\1 '24 5 * * 1'", t, count=1)
open(p, "w").write(t)
PY
expect_refusal "keep-chore.yml runs only once a week"

fresh
python3 - "$work/workflows/keep-chore.yml" <<'PY'
import re, sys
p = sys.argv[1]
t = open(p).read()
t = re.sub(r"(?m)^  workflow_dispatch:\n", "", t, count=1)
open(p, "w").write(t)
PY
expect_refusal "keep-chore.yml has no workflow_dispatch"

echo "keep-chore workflow: $passes cases passed"
