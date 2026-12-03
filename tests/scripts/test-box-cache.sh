#!/usr/bin/env bash
# The main-only writer and all consumers share one exact cache identity.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

python3 - <<'PYTEST'
from pathlib import Path

import yaml


def read(path):
    return yaml.safe_load(path.read_text())


def box_steps(steps):
    return [step for step in steps if step.get("with", {}).get("path") == "~/.vagrant.d/boxes"]


workflows = Path(".github/workflows")
writer_file = workflows / "box-cache.yml"
writer = read(writer_file)
triggers = writer[True]  # PyYAML reads the unquoted YAML key "on" as true.
assert set(triggers) == {"push", "schedule", "workflow_dispatch"}
assert triggers["push"]["branches"] == ["main"]
gate = writer["jobs"]["save-gate"]
save = writer["jobs"]["save"]
main = "github.ref == 'refs/heads/main'"
assert gate["if"] == save["if"] == main
assert gate["timeout-minutes"] == 5
assert gate["runs-on"] == "antimatter-vps-gate"
assert gate["steps"][0]["run"] == "runner-gate pick linux-x64-kvm"
assert save["needs"] == "save-gate"
assert save["runs-on"] == "${{ needs.save-gate.outputs.runner }}"
assert save["env"]["FLTH_VM_GUEST"] == "debian-12"

steps = save["steps"]
lookup, upload = box_steps(steps)
assert lookup["uses"].startswith("actions/cache/restore@")
assert lookup["with"]["lookup-only"] is True
assert upload["uses"].startswith("actions/cache/save@")
assert lookup["with"]["key"] == upload["with"]["key"] == "${{ steps.box.outputs.key }}"
assert "restore-keys" not in lookup["with"]
assert "--box-cache-key" in next(step["run"] for step in steps if step.get("id") == "box")
miss = "steps.lookup.outputs.cache-hit != 'true'"
assert all(step["if"].startswith(miss) for step in steps[steps.index(lookup) + 1:])
assert any(step.get("run", "").endswith(" --add-box") for step in steps)
assert main in upload["if"]
print("ok main alone seeds the exact box key, with host setup and save only on a miss")

consumers = []
for path in workflows.glob("*.yml"):
    if path == writer_file:
        continue
    for job in read(path)["jobs"].values():
        consumers.extend(box_steps(job.get("steps", [])))
assert len(consumers) == 4
for step in consumers:
    assert step["uses"].startswith("actions/cache/restore@"), step
    assert step["with"]["key"] == "${{ steps.vm-host.outputs.box-cache-key }}", step
    assert "restore-keys" not in step["with"], step
print(f"ok all {len(consumers)} VM box cache steps restore the canonical key")
PYTEST
