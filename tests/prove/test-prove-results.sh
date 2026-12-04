#!/usr/bin/env bash
# Drive the real chore entry point and core runner, with stub tier workloads.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
real_chore="$(command -v chore)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/bin" "$scratch/ext4"
ln -s "$root/../rust-fs-core" "$scratch/rust-fs-core"
cp "$root/chores.yml" "$scratch/ext4"

cat > "$scratch/bin/chore" <<'STUB'
#!/usr/bin/env bash
case "$1:$PROVE_CASE" in
    test:oracle:failure) echo "oracle workload failed" >&2; exit 7 ;;
    # The workload exits zero, but prints 15% above the line budget.
    test:oracle:budget)
        exec bash ../rust-fs-core/scripts/tier.sh test:oracle oracle 20 1000 -- printf '%s\n' {1..23}
        ;;
esac
STUB
chmod +x "$scratch/bin/chore"
export PATH="$scratch/bin:$PATH"
unset CLI_ARGS AM_FS_CORE_VERBOSE OUTPUT_BUDGET_VERBOSE FS_CORE_TIER_PRECOUNT
cd "$scratch/ext4"
export FS_CORE_CALLER="$PWD"

run_prove() {
    local expected="$1" output
    if output="$("$real_chore" prove 2>&1)"; then
        printf '%s\n' "$output"
        echo "prove should have failed for $PROVE_CASE"
        exit 1
    fi
    if ! grep -Fxq "$expected" <<<"$output" ||
        ! grep -Fxq "PASS check:msrv — output: tmp/logs/prove-check-msrv.log" <<<"$output"; then
        printf '%s\n' "$output"
        echo "prove did not name the failing tier and continue through the last tier"
        exit 1
    fi
}

export PROVE_CASE=failure
run_prove "FAIL test:oracle (exit 7) — output: tmp/logs/prove-test-oracle.log"
grep -Fxq "oracle workload failed" tmp/logs/prove-test-oracle.log

PROVE_CASE=budget
run_prove "FAIL test:oracle (exit 65) — log: tmp/logs/oracle.log, output: tmp/logs/prove-test-oracle.log"
grep -Fq "FAILED, more than 10% over budget" tmp/logs/prove-test-oracle.log
echo "prove names failed and over-budget tiers and runs the rest"
