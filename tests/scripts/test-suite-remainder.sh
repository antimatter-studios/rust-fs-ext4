#!/usr/bin/env bash
# Leaving a suite out of the last tier of `chore test` loses it unless another
# tier runs it. The `rest` selection must skip exactly the suites that the
# oracle, kernel (both parts) and lwext4 tiers select, each once; it must name no target, so
# that cargo runs them all; and test:native must run those three tiers.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fail() { echo "FAIL  $*" >&2; exit 1; }
targets() { bash "$REPO/scripts/test-targets.sh" "$1" || fail "test-targets.sh $1"; }
skipped() { targets "$1" | sed -n 's/^suites::\(.*\)::$/\1/p' | sort; }

suites="$(sed -n 's/^    mod \([a-z0-9_]*\);$/\1/p' "$REPO/tests/main.rs" | sort)"
[ -n "$suites" ] || fail "tests/main.rs registers no suite"
elsewhere=""
for tier in oracle kernel kernel-saves lwext4; do
    ran="$(comm -23 <(printf '%s\n' "$suites") <(skipped "$tier"))"
    [ -n "$ran" ] || fail "the $tier tier selects no suite"
    elsewhere="$elsewhere$ran"$'\n'
    grep -A40 '^  test:native:' "$REPO/chores.yml" | grep -qE "^ +- task: test:${tier%-saves}\$" ||
        fail "test:native does not run test:$tier, whose suites the rest leaves out"
done
elsewhere="$(printf '%s' "$elsewhere" | sort)"
[ -z "$(printf '%s\n' "$elsewhere" | uniq -d)" ] || fail "two tiers run the same suite"
diff <(printf '%s\n' "$elsewhere") <(skipped rest) >&2 ||
    fail "the rest must skip exactly the suites the other tiers run"
rest="$(targets rest)"
[ "${rest%%$'\n'*}" = -- ] || fail "the rest must run every target"
grep -vxE -- '--|--skip|suites::[a-z0-9_]+::' <<<"$rest" >&2 && fail "the rest skips more than suites"
echo "PASS  every suite runs: the rest leaves out $(printf '%s\n' "$elsewhere" | wc -l | tr -d ' ') that other tiers run"
