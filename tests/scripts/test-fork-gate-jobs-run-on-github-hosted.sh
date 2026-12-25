#!/usr/bin/env bash
# Fork pull requests run only on GitHub-hosted runners: no fork PR reaches the
# homelab or VPS cluster. Every gate job routes a fork head away from
# antimatter-vps-gate, skips the self-hosted pick on a fork and defaults its
# runner output to the class's GitHub-hosted fallback.
#
#   bash tests/scripts/test-fork-gate-jobs-run-on-github-hosted.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

python3 - "$REPO" <<'PY' || exit 1
import re, sys
from pathlib import Path

import yaml

root = Path(sys.argv[1])
FALLBACK = {
    "linux-x64": "ubuntu-24.04",
    "linux-x64-kvm": "ubuntu-24.04",
    "linux-arm64": "ubuntu-24.04-arm",
    "macos-arm64": "macos-15",
    "windows-x64": "windows-latest",
    "windows-arm64": "windows-11-arm",
}
FORK = "github.event.pull_request.head.repo.fork"
problems = []
checked = 0
for path in sorted((root / ".github" / "workflows").glob("*.y*ml")):
    doc = yaml.safe_load(path.read_text()) or {}
    for name, job in (doc.get("jobs") or {}).items():
        if not (name == "gate" or name.endswith("-gate")):
            continue
        runs_on = str(job.get("runs-on", ""))
        if "antimatter-vps-gate" not in runs_on and FORK not in runs_on:
            continue
        checked += 1
        where = f"{path.name}:{name}"
        if FORK not in runs_on or "ubuntu-24.04" not in runs_on or "antimatter-vps-gate" not in runs_on:
            problems.append(f"{where}: runs-on has no fork branch to a GitHub-hosted runner: {runs_on!r}")
            continue
        steps = job.get("steps") or []
        pick = next((s for s in steps if s.get("id") == "pick"), None)
        if pick is None:
            problems.append(f"{where}: no pick step")
            continue
        run = str(pick.get("run", ""))
        m = re.search(r"runner-gate pick (\S+)", run)
        if not m:
            problems.append(f"{where}: pick step does not call runner-gate pick")
            continue
        cls = m.group(1)
        want = FALLBACK.get(cls)
        if want is None:
            problems.append(f"{where}: unknown class {cls}")
            continue
        cond = str(pick.get("if", ""))
        if FORK not in cond or not cond.lstrip().startswith("${{ !"):
            problems.append(f"{where}: pick step runs for a fork head (if: {cond!r})")
        out = str((job.get("outputs") or {}).get("runner", ""))
        if FORK in out:
            problems.append(f"{where}: runner output must be the class hosted fallback, not a fork expression")
        elif want not in out or "steps.pick.outputs.runner" not in out:
            problems.append(f"{where}: runner output {out!r} does not default to {want}")
if checked == 0:
    problems.append("no gate jobs on antimatter-vps-gate found under .github/workflows")
if problems:
    for p in problems:
        print("FAIL ", p, file=sys.stderr)
    sys.exit(1)
print(f"ok  {checked} gate jobs route fork heads to GitHub-hosted runners")
PY
echo "test-fork-gate-jobs-run-on-github-hosted.sh: all checks passed"
