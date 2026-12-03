#!/usr/bin/env bash
# The native and guest runners may skip test-process waits (tests/disk_wait).
# The kernel-saves and lwext4 tiers must keep real waits, and shipped code
# must never know the setting.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SKIP=FS_EXT4_TEST_SKIP_DISK_WAIT
fail() { echo "FAIL  $*" >&2; exit 1; }
cd "$REPO" || exit 1

[ ! -e build.rs ] || fail "a build script runs for everyone who builds the crate"
found="$(grep -rlF "$SKIP" src include Cargo.toml scripts .github 2>/dev/null |
    grep -vxF -e scripts/test.sh -e scripts/guest-suite.sh)"
[ -z "$found" ] || fail "outside the tests: $found"
found="$(grep -rlE 'fn f(data)?sync\(' src include Cargo.toml scripts .github 2>/dev/null)"
[ -z "$found" ] || fail "fsync is replaced outside the tests: $found"
owner="$(grep -rlE 'fn f(data)?sync\(' tests --include='*.rs')"
[ "$owner" = tests/disk_wait/mod.rs ] || fail "fsync is replaced in '$owner', not tests/disk_wait/mod.rs alone"
asks="$(grep -F "$SKIP=" chores.yml | sed -E 's/.*test-targets\.sh ([a-z0-9-]+)\).*/\1/' | sort | tr '\n' ' ')"
[ "$asks" = "images kernel oracle rest unit " ] || fail "the tiers that skip the wait are '$asks', not images, kernel, oracle, rest and unit"
# A kernel suite with a save in a guest script must be in the tier that waits.
suites="$(sed -n 's/^    mod \([a-z0-9_]*\);$/\1/p' tests/main.rs)"
kernel="$(scripts/test-targets.sh kernel)" || fail "test-targets.sh kernel"
for s in $suites; do
    grep -q 'guest_kernel_' "tests/$s.rs" && ! grep -qxF "suites::$s::" <<<"$kernel" || continue
    ! grep -vE '^ *//|^ *use ' "tests/$s.rs" | grep -vF 'std::sync' | grep -qw sync ||
        fail "$s saves in the guest and is in the tier that does not wait"
done

# List actual libtest and doctest names with no VM or oracle invocations.
set -e
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

export REAL_CARGO="$(command -v cargo)"
cat > "$work/cargo" <<'EOF'
#!/usr/bin/env bash
set -eu
case "$EXPECTED_WAIT" in
    skipped) [[ "${FS_EXT4_TEST_SKIP_DISK_WAIT:-}" == 1 ]] ;;
    real) [[ -z "${FS_EXT4_TEST_SKIP_DISK_WAIT+x}" ]] ;;
esac
exec "$REAL_CARGO" "$@"
EOF
chmod +x "$work/cargo"
export PATH="$work:$PATH"
# The harness session execs cargo directly under this flag. --list runs no
# test code, including the code that would select local oracle tools.
export FLTH_GUEST=1

list() {
    if ! bash scripts/test.sh "$@" > "$work/list.out" 2> "$work/list.err"; then
        cat "$work/list.err" "$work/list.out" >&2
        return 1
    fi
    awk '/: (test|benchmark)$/' "$work/list.out"
}

unset FS_EXT4_TEST_SKIP_DISK_WAIT
export EXPECTED_WAIT=real
list --locked --profile test-opt -- --list > "$work/all"
for tier in kernel-saves lwext4; do
    selections="$(bash scripts/test-targets.sh "$tier")"
    # shellcheck disable=SC2086  # test-targets.sh prints one argument per line
    list --locked --profile test-opt $selections --list
done | awk '/^suites::/' | LC_ALL=C sort > "$work/native-saves"
test -s "$work/native-saves"
grep -Fqx 'suites::kernel_readback::this_driver_reads_back_what_the_kernel_wrote: test' "$work/native-saves"
grep -Fqx 'suites::lwext4_cross_validate::lwext4_reads_back_what_this_crate_wrote: test' "$work/native-saves"

# An inherited value must not suppress the real waits in the saving tier.
FS_EXT4_TEST_SKIP_DISK_WAIT=inherited list --guest-saves --list > "$work/guest-saves"
EXPECTED_WAIT=skipped list --guest-fast --list > "$work/guest-fast"
pipe_case='disk_wait::the_wait_for_the_disk_is_skipped_only_where_the_tier_asks: test'
check_fast_listing() {
    grep -Fqx 'suites::guest_scratch_contract::guest_scratch_is_local_guarded_and_unmounted: test' "$1" ||
        fail "guest-fast listing is missing its scratch contract test"
    [ "$(grep -Fxc "$pipe_case" "$1")" -eq 1 ] ||
        fail "guest-fast must list the disk-wait witness once"
}
check_fast_listing "$work/guest-fast"
: > "$work/empty-fast"
if (check_fast_listing "$work/empty-fast") > "$work/empty-fast.err" 2>&1; then
    fail "an empty guest-fast listing passed"
fi
grep -Fqx 'FAIL  guest-fast listing is missing its scratch contract test' "$work/empty-fast.err"

{ cat "$work/native-saves"; printf '%s\n' "$pipe_case"; } | LC_ALL=C sort > "$work/expected-saves"
LC_ALL=C sort "$work/guest-saves" > "$work/guest-saves.sorted"
diff -u "$work/expected-saves" "$work/guest-saves.sorted"
# Only the pipe witness runs twice, to check both disk-wait modes.
LC_ALL=C sort "$work/all" > "$work/all.sorted"
{ grep -vxF "$pipe_case" "$work/guest-fast"; cat "$work/guest-saves"; } | LC_ALL=C sort > "$work/guest.sorted"
diff -u "$work/all.sorted" "$work/guest.sorted"
echo "PASS  $(wc -l < "$work/all" | tr -d ' ') guest names, pipe checked in both tiers, empty fast listing refused"
