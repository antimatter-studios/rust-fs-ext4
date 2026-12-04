#!/usr/bin/env bash
# The output rule, checked: EVERY TEST TIER IS BUDGETED, and the budget can
# actually fail a run.
#
# Quiet-by-default is a convention, and a convention rots in a week. This is
# the number that fails the build instead: a tier added later without going
# through ../rust-fs-core/scripts/tier.sh, or given a budget of zero (which output-budget.sh
# reads as "no budget"), fails here rather than being noticed the next time
# somebody scrolls past three thousand lines.
#
# See the fs-linux-test-harness README, "Output: quiet by default, --verbose
# on request", and the measured budget table in chores.yml.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# tmp/ is gitignored, so a fresh checkout does not have one and every mktemp
# below fails into the filesystem root -- which reads as nine unrelated
# assertion failures rather than "there is no tmp/".
mkdir -p "$REPO/tmp"
fails=0
note() { echo "FAIL  $*" >&2; fails=$(( fails + 1 )); }

# --- 1. Every tier runs its tests through tier.sh, with a real budget. ------
#
# The tiers, by task name, and the log each one is required to write. This
# list is the contract; a tier not named here is not checked, so adding one
# means adding it here too -- which is the one registration this file asks
# for, and it is in the same file as the assertion.
task_block() {
    awk -v t="  $1:" '
        $0 == t { inside = 1; next }
        inside && /^  [a-z][a-z0-9:_-]*:$/ { exit }
        inside { print }
    ' "$REPO/chores.yml"
}

# The public kernel task dispatches to two separately budgeted tiers.
kernel_calls="$(task_block test:kernel | grep '^      - ')"
if [[ "$kernel_calls" != $'      - task: test:kernel-read\n      - task: test:kernel-saves' ]]; then
    note "test:kernel must run both budgeted kernel tiers in order"
fi

for tier in test:unit test:images test:oracle test:kernel-read test:kernel-saves test:lwext4 test:wasm test:vm; do
    block="$(task_block "$tier")"

    if [ -z "$block" ]; then
        note "chores.yml has no task '$tier' (or it moved) -- the budget check cannot see it"
        continue
    fi
    case "$block" in
        *../rust-fs-core/scripts/tier.sh*) ;;
        *) note "$tier does not run through ../rust-fs-core/scripts/tier.sh, so its output is unbounded" ;;
    esac
    # tier.sh LABEL LOG MAX-LINES MAX-BYTES: a zero in either position is
    # "no budget" to output-budget.sh, which is the shape this test exists
    # to refuse.
    if ! grep -Eq 'scripts/tier\.sh +("[^"]+"|[^" ]+) +[^ ]+ +[1-9][0-9]* +[1-9][0-9]* +--' <<<"$block"; then
        note "$tier calls tier.sh without two non-zero budgets (lines and bytes)"
    fi
done

# --- 2. A budget warns up to 10% over and fails above. ---------------------
# The wrapper is rust-fs-core's, run in place from the sibling the way its
# tier.sh runs it.
budget="$REPO/../rust-fs-core/scripts/output-budget.sh"
if [ ! -f "$budget" ]; then
    note "../rust-fs-core/scripts/output-budget.sh is missing -- run 'chore siblings'"
else
    work="$(mktemp -d "$REPO/tmp/output-budget-test.XXXXXX")"
    trap 'rm -rf "$work"' EXIT

    # Exactly 10% over either budget warns. One more line or byte fails.
    for unit in lines bytes; do
        case "$unit" in
            lines) count=-l; emit='for ((i = 0; i < $1; i++)); do printf "line\n"; done' ;;
            bytes) count=-c; emit='printf "%*s" "$1" x' ;;
        esac
        out="$("$budget" --log "$work/$unit.log" "--max-$unit" 10 --label "$unit" \
                  -- bash -c "$emit" emit 11 2>&1)"
        rc=$?
        [ "$rc" = 0 ] || note "a passing run at 110% of its $unit budget exited $rc, expected 0"
        case "$out" in *"WARNING over budget: $unit printed 11 $unit (budget 10, fails above 11)"*) ;; *) note "missing $unit warning: $out" ;; esac
        [ "$(wc "$count" < "$work/$unit.log" | tr -d ' ')" = 11 ] || note "the log did not keep all 11 $unit"

        out="$("$budget" --log "$work/$unit.log" "--max-$unit" 10 --label "$unit" \
                  -- bash -c "$emit" emit 12 2>&1)"
        rc=$?
        [ "$rc" = 65 ] || note "a passing run at 120% of its $unit budget exited $rc, expected 65"
        case "$out" in *"FAILED, more than 10% over budget: $unit passed, but printed 12 $unit (budget 10, fails above 11)"*) ;; *) note "missing $unit failure: $out" ;; esac
    done

    # A failing command keeps its own status even when it exceeds the budget.
    "$budget" --log "$work/loudbad.log" --max-bytes 10 --label loudbad \
        -- bash -c 'printf "%12s" x; exit 7' >/dev/null 2>&1
    rc=$?
    [ "$rc" = 7 ] || note "a failing run over its budget exited $rc, expected 7"

    # Under budget: one verdict line, and the output is NOT on the terminal.
    out="$("$budget" --log "$work/quiet.log" --max-lines 5 --label quiet -- echo hello 2>&1)"
    rc=$?
    [ "$rc" = 0 ] || note "a run inside its budget exited $rc"
    case "$out" in *hello*) note "a passing run put its output on the terminal: $out" ;; esac
    case "$out" in *"quiet: ok"*) ;; *) note "a passing run printed no verdict: $out" ;; esac

    # Failed: the excerpt, and the command's own status.
    out="$("$budget" --log "$work/bad.log" --max-lines 5 --tail 3 --label bad \
              -- sh -c 'echo the reason; exit 7' 2>&1)"
    rc=$?
    [ "$rc" = 7 ] || note "a failing run exited $rc, not the command's own 7"
    case "$out" in *"the reason"*) ;; *) note "a failure printed no excerpt: $out" ;; esac

    # A failure is quiet unless the tail is asked for. Core v0.2.13 stopped
    # reading the log aloud on every failure; this is the shape that replaced
    # it, and it is the one every CI log now carries.
    out="$("$budget" --log "$work/silent.log" --label silent \
              -- sh -c 'echo the reason; exit 7' 2>&1)"
    rc=$?
    [ "$rc" = 7 ] || note "a quiet failure exited $rc, not the command's own 7"
    case "$out" in *"the reason"*) note "a failure read its log aloud without --tail: $out" ;; esac
    case "$out" in *"silent.log"*) ;; *) note "a quiet failure did not name its log: $out" ;; esac

    # Verbose streams, and is still budgeted.
    out="$(OUTPUT_BUDGET_VERBOSE=1 "$budget" --log "$work/v.log" --max-lines 5 --label v -- echo hello 2>&1)"
    case "$out" in *hello*) ;; *) note "--verbose did not stream the output: $out" ;; esac
fi

if [ "$fails" -gt 0 ]; then
    echo "FAIL  $fails output-budget violation(s)" >&2
    exit 1
fi
echo "PASS  every test tier warns up to 10% over budget and fails above"
