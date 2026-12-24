#!/usr/bin/env bash
# The run-pipeline gate decides rightly for every event it can meet.
#
# One job per workflow, `run-pipeline`, says whether the run does the work
# (rust-fs-core#640): a draft without the label `run-pipeline:true` is held
# back, and everything else runs. Its `decide` step is a shell script inside
# the workflow, so it is run here as the runner runs it, for each event, and
# judged by the answer it writes. tests/ci_profile.rs checks how the job is
# wired; it runs no shell (tests/test_contract.rs), so the answers are here.
#
# The table is then held against two broken decisions, which it must refuse.
#
#   bash tests/scripts/test-run-pipeline-decides.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

python3 - "$REPO/.github/workflows" <<'PY' || exit 1
import os, pathlib, subprocess, sys, tempfile, yaml

# event, draft, labelled run-pipeline:true, the answer
ROWS = [
    ("pull_request", "true", "false", "false"),
    ("pull_request", "true", "true", "true"),
    ("pull_request", "false", "false", "true"),
    ("push", "", "false", "true"),
    ("merge_group", "", "false", "true"),
    ("workflow_dispatch", "", "false", "true"),
]

def decide(script, event, draft, labelled):
    """The last run= the step writes, or why there is none."""
    with tempfile.TemporaryDirectory() as scratch:
        output = pathlib.Path(scratch, "output")
        output.touch()
        env = dict(os.environ, EVENT=event, DRAFT=draft, LABELLED=labelled,
                   GITHUB_OUTPUT=str(output),
                   GITHUB_STEP_SUMMARY=str(pathlib.Path(scratch, "summary")))
        done = subprocess.run(["bash", "-e", "-c", script], env=env, text=True,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if done.returncode != 0:
            return "nothing, exit %d: %s" % (done.returncode, done.stdout.strip())
        answers = [line[4:] for line in output.read_text().splitlines() if line.startswith("run=")]
        return answers[-1] if answers else "nothing"

def wrong(script):
    found = []
    for event, draft, labelled, want in ROWS:
        got = decide(script, event, draft, labelled)
        if got != want:
            found.append("run-pipeline says run=%s for event=%s draft=%s label=%s; it should say %s"
                         % (got, event, draft, labelled, want))
    return found

problems, graded = [], []
for path in sorted(pathlib.Path(sys.argv[1]).glob("*.y*ml")):
    job = ((yaml.safe_load(path.read_text()) or {}).get("jobs") or {}).get("run-pipeline")
    if job is None:
        continue
    steps = [s for s in job.get("steps") or [] if s.get("id") == "decide"]
    if len(steps) != 1 or not steps[0].get("run"):
        problems.append("%s: jobs.run-pipeline has no one `decide` step that runs a script" % path.name)
        continue
    graded.append(path.name)
    script = steps[0]["run"]
    problems += ["%s: %s" % (path.name, p) for p in wrong(script)]
    for what, old, new in (
        ("runs a draft without the label", "run=false", "run=true"),
        ("holds back a labelled draft", ' && [ "$LABELLED" != true ]', ""),
    ):
        broken = script.replace(old, new)
        if broken == script:
            problems.append("%s: cannot break the decision so that it %s; update this guard" % (path.name, what))
        elif not wrong(broken):
            problems.append("%s: the table accepts a decision that %s" % (path.name, what))
if "ci.yml" not in graded:
    problems.append("ci.yml's decision was not graded")
if problems:
    sys.exit("\n".join("FAIL  " + p for p in problems))
PY

echo "run-pipeline: only a draft without the label is held back"
