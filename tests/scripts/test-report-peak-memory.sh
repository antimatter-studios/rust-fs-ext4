#!/usr/bin/env bash
# scripts/report-peak-memory.sh ends every CI job, the Windows cli jobs
# included. Git Bash on a Windows runner has no /proc, and the report then
# failed the job after every test had passed ("awk: fatal: cannot open file
# `/proc/self/cgroup'", run 49068902772). With no /proc it must still pass,
# say the peak is unknown, and write the line to the step summary.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scratch="$(mktemp -d "${TMPDIR:-/tmp}/report-peak-memory.XXXXXX")"
trap 'rm -rf "$scratch"' EXIT

fails=0
summary="$scratch/summary"
out="$(REPORT_PEAK_PROC="$scratch/no-proc" GITHUB_JOB=cli-windows-x86_64 \
    GITHUB_STEP_SUMMARY="$summary" GITHUB_WORKSPACE="$scratch" \
    bash "$REPO/scripts/report-peak-memory.sh" 2>&1)"
status=$?

if [[ $status -ne 0 ]]; then
    echo "FAIL  with no /proc the report exited $status: $out" >&2
    fails=$((fails + 1))
fi
if [[ "$out" != "cli-windows-x86_64: cgroup peak memory unknown; read 0 bytes; wrote 0 bytes; workspace "*" bytes" ]]; then
    echo "FAIL  with no /proc the report printed: $out" >&2
    fails=$((fails + 1))
fi
if ! grep -q '^cli-windows-x86_64: cgroup peak memory unknown;' "$summary" 2>/dev/null; then
    echo "FAIL  with no /proc the step summary holds no report" >&2
    fails=$((fails + 1))
fi

[[ $fails -eq 0 ]] || exit 1
echo "PASS  report-peak-memory.sh reports an unknown peak where there is no /proc"
