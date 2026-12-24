#!/usr/bin/env bash
# Check the graph as it runs for a ready PR or a merge group: there the
# run-pipeline gate always says true, so its condition is removed before the
# shared checker reads the graph. tests/ci_profile.rs checks the gate itself in
# the actual workflow. Preserve every other condition for the shared checker.
set -euo pipefail

workflow=$(mktemp)
trap 'rm -f "$workflow"' EXIT
run="needs.run-pipeline.outputs.run == 'true'"
awk -v run="$run" '
    $0 == "    if: " run { next }
    $0 == "    if: (" run ") && always()" { $0 = "    if: always()" }
    { print }
' .github/workflows/ci.yml > "$workflow"
CI_GATE_WORKFLOW="$workflow" bash ../rust-fs-core/scripts/ci-gate.sh
