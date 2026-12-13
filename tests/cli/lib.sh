# tests/cli/lib.sh — what every tests/cli/test-*.sh sources.
#
# The house style: `ok`/`fail`, a `fails` counter, `set -uo pipefail` (not
# -e, so later checks still run after one fails), a sandbox under the
# repository's tmp/, and `finish` last, which prints the count
# scripts/test-floor.sh reads and the trailing `<name>: all checks passed`
# line scripts/test-cli.sh requires.
#
# The tools are whatever PATH finds: scripts/test-cli.sh has already made
# sure they are ours before any file runs.
set -uo pipefail

NAME="$(basename "$0" .sh)"
REPO="$(cd "$(dirname "$0")/../.." && pwd -P)"
CRATE="$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$REPO/Cargo.toml" | head -n 1)"

passed=0
fails=0
ok() { passed=$((passed + 1)); }
fail() {
    echo "FAIL  $NAME: $*" >&2
    fails=$((fails + 1))
}

# check DESCRIPTION COMMAND...: ok if COMMAND succeeds, else fail naming it.
check() {
    local what="$1"
    shift
    if "$@"; then ok; else fail "$what"; fi
}

# state_code REASON: the exit status of a namespace verb refused for REASON,
# 4 (`refused`) where the volume's state forbids it -- a directory that is
# not empty, a name already there, a missing target, a part of the path that
# is not a directory -- as the CLI contract has it (EXIT_REFUSED), and 1
# for every other refusal.
state_code() {
    case "$1" in
        "not found" | "already exists" | "not a directory" | "directory not empty") echo 4 ;;
        *) echo 1 ;;
    esac
}

# jq_check DESCRIPTION FILTER FILE: ok if jq -e FILTER holds for FILE.
jq_check() {
    local what="$1" filter="$2" file="$3"
    if jq -e "$filter" "$file" >/dev/null 2>&1; then
        ok
    else
        fail "$what: jq -e '$filter' is false for: $(head -c 2000 "$file")"
    fi
}

mkdir -p "$REPO/tmp"
# THE SANDBOX IS SPELLED THE WAY THE TOOLS SPELL A PATH. The tools are
# native binaries on Windows, and they cannot open the MSYS path mktemp
# prints there (/c/...): Git Bash's `pwd -W` names the same directory as
# C:/..., which cat, cmp and the other MSYS commands accept as well. On
# every other platform `pwd -W` is not a flag, and mktemp's path stands.
SANDBOX="$(cd "$(mktemp -d "$REPO/tmp/cli-$NAME.XXXXXX")" && { pwd -W 2>/dev/null || pwd -P; })"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

finish() {
    if [ "$fails" -gt 0 ]; then
        echo "test result: FAILED. $passed passed; $fails failed"
        exit 1
    fi
    echo "test result: ok. $passed passed; 0 failed"
    echo "$NAME: all checks passed"
    exit 0
}
