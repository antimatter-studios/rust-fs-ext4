#!/usr/bin/env bash
# A loop device still attached 5 s after its kernel oracle call was killed
# fails the test, and the failure says whether and when the device was
# released after that (#782). A fake device and a fake clock: no root, no
# VM, no waiting.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/support/src/loop_release.sh
source "$REPO/tests/support/src/loop_release.sh"

fails=0
fail() {
    echo "FAIL  $*" >&2
    fails=$((fails + 1))
}

# The clock is a plain variable once unset, and only `sleep` moves it.
unset EPOCHREALTIME
sleep() {
    now_ms=$((now_ms + $(awk -v s="$1" 'BEGIN { printf "%d", s * 1000 + 0.5 }')))
    [ "$now_ms" -lt 600000 ] || { echo "watched for ten minutes" >&2; exit 99; }
    set_clock
}
set_clock() {
    printf -v EPOCHREALTIME '%d.%03d000' "$((1000 + now_ms / 1000))" "$((now_ms % 1000))"
}
loop_identity() {
    [ "$now_ms" -ge "$released_ms" ] || echo "8:1 42"
}
loop_holders() {
    [ -z "$holder_note" ] || echo "$holder_note"
}

# run MILLISECONDS: a device released that long after the wait began.
run() {
    released_ms="$1"
    holder_note="${2:-}"
    now_ms=0
    set_clock
    said="$(wait_for_loop_release /dev/loop7 "8:1 42" 2>&1)"
    status=$?
}

for at in 0 4900; do
    run "$at"
    [ "$status" = 0 ] && [ -z "$said" ] ||
        fail "released after $at ms, inside the bound: status $status, said: $said"
done

# The bound itself: the last look is at 4.9 s.
for at in 5000 7000 60000; do
    run "$at"
    [ "$status" = 1 ] || fail "released after $at ms, past the bound: status $status, wanted 1"
    want="released late, after $((at / 1000)).0 s"
    [[ "$said" == *"/dev/loop7"*"$want"* ]] ||
        fail "released after $at ms: wanted '$want', said: $said"
done

run 999999999
[ "$status" = 1 ] || fail "never released: status $status, wanted 1"
[[ "$said" == *"/dev/loop7"*"still attached after 65.0 s"* ]] ||
    fail "never released: wanted 'still attached after 65.0 s', said: $said"
[[ "$said" == *"no guest process's mount table or open fd names /dev/loop7"* ]] ||
    fail "never released: wanted the absence of holders reported, said: $said"

run 999999999 "process 42 (sleep) has /dev/loop7 in its mount table"
[ "$status" = 1 ] || fail "held open: status $status, wanted 1"
[[ "$said" == *"held by: process 42 (sleep) has /dev/loop7 in its mount table"* ]] ||
    fail "held open: wanted the holder reported, said: $said"

[ "$fails" = 0 ] || exit 1
echo "PASS  a loop device left attached is reported as released late or not at all"
