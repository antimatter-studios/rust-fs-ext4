#!/usr/bin/env bash
# ci-code.sh -- does this run still need the pipeline? Prints `true` or `false`.
#
# CODE is rust-fs-core's scripts/code-changed.sh answer about the change's
# paths: false only when every one is documentation. A push to main whose
# commit the merge queue already passed answers false too: GitHub fast-forwards
# main to the exact merge_group commit it tested, so the push would run the
# same pipeline on the same bytes a second time. That is the only case added
# here: a pull request, a merge group, a tag and a dispatch keep their plan,
# and so does a push to any other branch.
#
# The proof is rust-fs-core's scripts/merge-queue-passed.sh, which prints true
# only for a successful merge_group run on the given commit and false on every
# doubt (no run, a failed one, no token, an API error). A pinned rust-fs-core
# that predates it cannot prove anything, so the pipeline runs.
#
# Inputs:
#   EVENT  github.event_name
#   REF    github.ref
#   CODE   true|false
#   CI_CODE_QUEUE_PASSED    the proof's path, for the test (default:
#                           ../rust-fs-core/scripts/merge-queue-passed.sh
#                           beside this checkout)
#   MERGE_QUEUE_PASSED_REPO, MERGE_QUEUE_PASSED_SHA
#                           the repository and commit the proof asks about.
set -uo pipefail

event="${EVENT:-}"
ref="${REF:-}"
code="${CODE:-}"
case "$code" in
    true | false) ;;
    *) echo "ci-code: invalid or missing CODE='$code'" >&2; exit 2 ;;
esac

if [ "$event" = push ] && [ "$ref" = refs/heads/main ] && [ "$code" = true ]; then
    here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    proof="${CI_CODE_QUEUE_PASSED:-$here/../../rust-fs-core/scripts/merge-queue-passed.sh}"
    if [ -f "$proof" ] && [ "$(bash "$proof")" = true ]; then
        code=false
    fi
fi
printf '%s\n' "$code"
