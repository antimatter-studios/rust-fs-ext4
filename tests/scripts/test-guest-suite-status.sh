#!/usr/bin/env bash
# Exercise the guest tier runner without a VM, Cargo or a real scratch mount.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# shellcheck source=scripts/guest-test-tiers.sh
source "$repo/scripts/guest-test-tiers.sh"
cd "$work"
mkdir scripts
cat > scripts/guest-scratch.sh <<'EOF'
#!/usr/bin/env bash
set -eu
[[ "$#" == 2 && "$1" == scripts/test.sh ]]
printf '%s\n' "$2"
case "$2" in
    --guest-fast) exit "$FAST_STATUS" ;;
    --guest-saves) exit "$SAVES_STATUS" ;;
    *) exit 2 ;;
esac
EOF

check_run() {
    local fast="$1" saves="$2" expected_status="$3" expected_calls="$4"
    local calls status=0
    calls="$(FAST_STATUS="$fast" SAVES_STATUS="$saves" run_guest_test_tiers)" || status=$?
    if [[ "$status" != "$expected_status" || "$calls" != "$expected_calls" ]]; then
        printf 'FAIL  fast=%s saves=%s returned %s and ran %s\n' "$fast" "$saves" "$status" "$calls" >&2
        exit 1
    fi
}

both=$'--guest-fast\n--guest-saves'
check_run 0 0 0 "$both"
check_run 101 0 101 "$both"
check_run 0 101 101 "$both"
check_run 101 1 101 "$both"
check_run 143 0 143 '--guest-fast'
check_run 101 143 143 "$both"
echo "PASS  both guest tiers report ordinary failures and signals stop the run"
