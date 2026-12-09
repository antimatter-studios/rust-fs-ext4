#!/usr/bin/env bash
# Every job reports what it held: its cgroup's memory peak and the disk it
# read and wrote (#642, #700).
#
# The sampler is a step of its own so it outlives every other step, and the
# report is guarded by !cancelled() so the reading survives a failed job --
# which is the run worth measuring.
#
# EVERY JOB THAT CHECKS THE REPOSITORY OUT, not only the ones that run tests.
# A job's cost is not predicted by its name: `fixtures` writes a 3 GiB image
# and runs no test, and a guest job is not the only one that can hold 4 GiB.
# A job that calls another workflow has no steps of its own, a gate job that
# only picks a runner has no checkout, and box-cache.yml's `save` checks out
# only the harness (`repository:`), so none of them has these scripts to run.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
cd "$REPO"

python3 - <<'PY'
import glob, pathlib, sys, yaml
bad=[]
for path in sorted(glob.glob('.github/workflows/*.yml')):
    doc=yaml.safe_load(pathlib.Path(path).read_text())
    if not isinstance(doc, dict): continue
    for name, job in (doc.get('jobs') or {}).items():
        if 'uses' in job:
            continue
        steps=job.get('steps') or []
        # The scripts come from this repository's checkout: a job without one,
        # or whose checkout is another repository, has nothing to run.
        if not any(str(step.get('uses','')).startswith('actions/checkout')
                   and 'repository' not in (step.get('with') or {}) for step in steps):
            continue

        text=' '.join(str(step.get('run','')) + ' ' + str(step.get('name','')) for step in steps)
        if 'job-memory.sh start' not in text:
            bad.append(f'{path} job {name}: no "Sample the memory the job holds" step')
        if 'report-peak-memory.sh' not in text:
            bad.append(f'{path} job {name}: no "Report what the job held" step')
print('\n'.join(bad))
sys.exit(bool(bad))
PY
