#!/usr/bin/env bash
# Guest workflows use the harness's QEMU engine and its published disks.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if git grep -ni vagrant -- . ':!CHANGELOG.md' ':!tests/scripts/test-qemu-engine.sh'; then
    echo "FAIL  the tree still refers to the retired Vagrant engine" >&2
    exit 1
else
    status=$?
    [ "$status" -eq 1 ] || exit "$status"
fi

if [ -e .github/workflows/box-cache.yml ]; then
    echo "FAIL  the guest box-cache workflow is still present" >&2
    exit 1
fi

python3 - <<'PYTEST'
from pathlib import Path

import yaml

for path in sorted(Path(".github/workflows").glob("*.y*ml")):
    workflow = yaml.safe_load(path.read_text())
    for name, job in workflow["jobs"].items():
        if any("ci-setup-linux.sh" in step.get("run", "") for step in job.get("steps", [])):
            engine = job.get("env", {}).get("FLTH_ENGINE", workflow.get("env", {}).get("FLTH_ENGINE"))
            assert engine == "qemu", f"{path}: {name} must set FLTH_ENGINE to qemu"

print("PASS  guest workflows select QEMU and carry no retired box tooling")
PYTEST
