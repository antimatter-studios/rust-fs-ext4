#!/usr/bin/env bash
# Five tiers may skip the wait for the disk (tests/disk_wait). What ships may not:
# nothing outside tests/ and the tier commands may know the setting, and the
# kernel-saves and lwext4 tiers, whose tests sync inside the guest, must not set it.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SKIP=FS_EXT4_TEST_SKIP_DISK_WAIT
fail() { echo "FAIL  $*" >&2; exit 1; }
cd "$REPO" || exit 1

[ ! -e build.rs ] || fail "a build script runs for everyone who builds the crate"
found="$(grep -rlE "$SKIP|fn f(data)?sync\\(" src include Cargo.toml scripts .github 2>/dev/null)"
[ -z "$found" ] || fail "outside the tests: $found"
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
echo "PASS  only five test tiers can skip the wait for the disk, and nothing that ships can"
