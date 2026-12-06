#!/usr/bin/env bash
# ci-code.sh answers false for a push to main only when rust-fs-core proves
# the merge queue already ran that commit, and leaves every other plan alone:
# a pull request, a merge group, a tag, a dispatch, a push to another branch,
# and a documentation-only change keep their answer. Every doubt about the
# queue -- a failed proof, an error, no proof script at all in the pinned
# sibling -- also keeps it, because a skip is only ever claimed on proof.
#
# The proof is a stub here, so a test never reaches the API and never needs a
# token. What the real proof answers is rust-fs-core's
# tests/scripts/test-merge-queue-passed.sh.
#
#   bash tests/scripts/test-ci-code.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO/scripts/ci-code.sh"
CI="$REPO/.github/workflows/ci.yml"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

[ -f "$SCRIPT" ] || { echo "FAIL  scripts/ci-code.sh is missing" >&2; exit 1; }

# tmp/ is gitignored, so a fresh checkout does not have one.
mkdir -p "$REPO/tmp"
work="$(mktemp -d "$REPO/tmp/ci-code-test.XXXXXX")"
trap 'rm -rf "$work"' EXIT

proof="$work/proof"
cat >"$proof" <<'PROOF'
#!/usr/bin/env bash
[ -n "${FAKE_PROOF_CALLED:-}" ] && : >"$FAKE_PROOF_CALLED"
case "${FAKE_PROOF:-}" in
    error) exit 1 ;;
    *) printf '%s\n' "${FAKE_PROOF:-false}" ;;
esac
PROOF
chmod +x "$proof"

# ask WANT DESCRIPTION EVENT REF CODE [PROOF] [ANSWER]: run with the stub
# proof, and with PROOF `missing` for a pinned sibling that has none.
ask() {
    local want="$1" what="$2" event="$3" ref="$4" code="$5"
    local proof_path="$proof" answer="${7-false}" got
    [ "${6-}" = missing ] && proof_path="$work/no-such-proof"
    : >"$work/called"
    got="$(EVENT="$event" REF="$ref" CODE="$code" CI_CODE_QUEUE_PASSED="$proof_path" \
        FAKE_PROOF="$answer" FAKE_PROOF_CALLED="$work/called" \
        MERGE_QUEUE_PASSED_REPO=owner/repo MERGE_QUEUE_PASSED_SHA=abc123 \
        bash "$SCRIPT" 2>/dev/null)"
    if [ "$got" = "$want" ]; then
        ok "$what: $got"
    else
        fail "$what: wanted $want, got '$got'"
    fi
}

ask false "a push to main the queue already passed" push refs/heads/main true "" true
ask true "a push to main the queue did not pass" push refs/heads/main true "" false
ask true "a queue-proof script that errors" push refs/heads/main true "" error
ask true "a pinned rust-fs-core without the proof" push refs/heads/main true missing
ask true "a pull request" pull_request refs/pull/7/merge true "" true
ask true "a merge group" merge_group refs/heads/gh-readonly-queue/main/pr-7-abc true "" true
ask true "a release tag" push refs/tags/v0.5.2 true "" true
ask true "a dispatch on main" workflow_dispatch refs/heads/main true "" true
ask true "a push to another branch" push refs/heads/red/some-fix true "" true
ask false "a documentation-only push to main" push refs/heads/main false "" true

# A documentation-only change asks the proof nothing: the answer is already
# false, and a request on every such push would only spend an API call.
if [ ! -s "$work/called" ]; then
    ok "a documentation-only push does not ask the queue"
else
    fail "a documentation-only push asked the queue"
fi

# An invalid CODE is refused, rather than read as either answer.
got="$(EVENT=push REF=refs/heads/main CODE=maybe CI_CODE_QUEUE_PASSED="$work/no-such-proof" \
    bash "$SCRIPT" 2>&1)"
status=$?
if [ "$status" -ne 0 ] && printf '%s' "$got" | grep -q "invalid or missing CODE"; then
    ok "an invalid CODE is refused"
else
    fail "an invalid CODE exited $status with '$got'"
fi

# The wiring: the `changes` job's classifier asks this script, and its `code`
# output is that step's answer. A step whose answer nothing reads is a skip
# that never happens; an output taken from another step is a skip that always
# happens.
grep -q 'bash scripts/ci-code.sh' "$CI" &&
    ok "the changes job runs scripts/ci-code.sh" ||
    fail "the changes job does not run scripts/ci-code.sh"
# The classifier's own answer has to reach the script: run without CODE, it
# refuses rather than guessing, and the job dies before it classifies anything.
grep -q 'CODE="\$code" bash scripts/ci-code.sh' "$CI" &&
    ok "the classifier passes its answer to scripts/ci-code.sh" ||
    fail "the classifier does not pass CODE to scripts/ci-code.sh"
grep -q 'code: ${{ steps.c.outputs.code }}' "$CI" &&
    ok "the changes job's code output is the classifier's" ||
    fail "the changes job's code output is not the classifier's"

if [ "$fails" -gt 0 ]; then
    echo "test-ci-code: $fails check(s) failed" >&2
    exit 1
fi
echo "PASS  ci-code skips a main push only when the merge queue proved it"
