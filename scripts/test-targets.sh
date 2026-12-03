#!/usr/bin/env bash
#
# test-targets.sh TIER — print the
# `cargo test` target arguments for one tier of the suite.
#
#   unit    the library, the binaries, and every tests/*.rs that reaches
#           neither a fixture nor the VM: no tool, no kernel, no harness
#   images  the tests that read a fixture but need no VM — everything a
#           host without KVM (GitHub's arm64 runners) can still run
#   oracle  every tests/*.rs that runs an e2fsprogs tool (in the VM)
#   kernel  every tests/*.rs that mounts one of our images with the real
#           kernel (in the VM), and whose scripts ask for no save there
#   kernel-saves  the same, for a file with a guest `sync` or real-wait marker:
#           those wait for the host's disk too, the rest of the kernel
#           tier does not (tests/disk_wait)
#   lwext4  every tests/*.rs that asks lwext4 — a third implementation,
#           built in the VM by scripts/vm-setup.sh — what it sees
#   rest    EVERY target, less the suites the oracle, kernel, kernel-saves and
#           lwext4 tiers run. `chore test:native` runs those first, from the same
#           executable, so running them again would prove nothing new. The
#           unit suites stay in: their tier is the debug build.
#   guest-fast   every target except the suites in kernel-saves and lwext4
#   guest-saves  kernel-saves, lwext4 and the disk-wait witness, with real waits
#
# DERIVED FROM THE TESTS THEMSELVES, not from a list someone has to keep:
# a test names a fixture by its test-disks/ path or through
# fs_ext4_test_support::fixture, reaches a tool only through
# `oracle` / `assert_e2fsck_clean`, and the kernel only through
# `guest_kernel_*` — the helpers that fail, never skip, when the VM or
# the tool is missing. tests/test_contract.rs fails if a test reaches
# either any other way, so the classification cannot drift.
#
# THE TIERS ARE DISJOINT, so the tasks together run each file once. A
# file that reaches more than one oracle is placed at the most specific:
# lwext4 first, then the kernel, then the tools. A cross-validation test
# formats its volume with `mke2fs` and its verdict is still lwext4's.
#
# Library tests that need a fixture or the VM live in modules named
# `needs_host`; `unit` excludes them with cargo's name filter, and
# `chore test` runs everything.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
HOST='test-disks|fixture\(|oracle\(|assert_e2fsck_clean\(|guest_kernel_|lwext4_'
TOOL='oracle\(|assert_e2fsck_clean\('
KERNEL='guest_kernel_'
# The shell word, not the Rust module `std::sync`.
SAVES='(^|[^A-Za-z0-9_:])sync([^A-Za-z0-9_:]|$)'
LWEXT4='lwext4_report\(|lwext4_write\(|lwext4_refusal\('

tier="${1:-}"
case "$tier" in
    unit|images|oracle|kernel|kernel-saves|lwext4|rest|guest-fast|guest-saves) ;;
    *) echo "usage: test-targets.sh unit|images|oracle|kernel|kernel-saves|lwext4|rest|guest-fast|guest-saves" >&2; exit 2 ;;
esac

targets=(--test main)
filters=()
if [[ "$tier" == unit ]]; then
    targets=(--lib --bins "${targets[@]}")
    filters+=(--skip needs_host::)
elif [[ "$tier" == rest || "$tier" == guest-fast ]]; then
    # No target named: cargo runs all of them, the documentation tests included.
    targets=()
fi

# Use negative filters because the library and dedicated targets share the
# libtest arguments with main. The suites:: namespace confines the skips
# to the consolidated integration modules.
for f in "$REPO"/tests/*.rs; do
    name="$(basename "$f" .rs)"
    [[ "$name" != main ]] || continue
    selected=unit
    if grep -qE "$LWEXT4" "$f"; then
        selected=lwext4
    elif grep -qE "$KERNEL" "$f"; then
        selected=kernel
        # Keep the real-wait tier when a redundant guest-global save was removed.
        if grep -Fxq '// test-disk-waits: real' "$f" ||
            grep -vE '^[[:space:]]*//' "$f" | grep -E "$SAVES" >/dev/null; then
            selected=kernel-saves
        fi
    elif grep -qE "$TOOL" "$f"; then
        selected=oracle
    elif grep -qE "$HOST" "$f"; then
        selected=images
    fi
    case "$name" in
        fuzz_decoders|fuzz_smoke|wasm)
            [[ "$tier" != rest && "$tier" != guest-fast ]] || continue
            if [[ "$tier" == guest-saves && ( "$selected" == kernel-saves || "$selected" == lwext4 ) ]]; then
                echo "test-targets.sh: $name needs real waits outside the main test target" >&2
                exit 1
            fi
            [[ "$selected" != "$tier" ]] || targets+=(--test "$name")
            ;;
        *)
            if ! grep -Fxq "    mod $name;" "$REPO/tests/main.rs"; then
                echo "test-targets.sh: register $name in tests/main.rs" >&2
                exit 1
            fi
            if [[ "$tier" == guest-fast || "$tier" == guest-saves ]]; then
                case "$selected" in
                    kernel-saves|lwext4)
                        if [[ "$tier" == guest-fast ]]; then
                            filters+=(--skip "suites::$name::")
                        else
                            filters+=("suites::$name::")
                        fi
                        ;;
                esac
            elif [[ "$tier" == rest ]]; then
                case "$selected" in
                    oracle|kernel|kernel-saves|lwext4) filters+=(--skip "suites::$name::") ;;
                esac
            else
                [[ "$selected" == "$tier" ]] || filters+=(--skip "suites::$name::")
            fi
            ;;
    esac
done
if [[ "$tier" == guest-saves ]]; then
    if [[ "${#filters[@]}" == 0 ]]; then
        echo "test-targets.sh: guest-saves selected no suites" >&2
        exit 1
    fi
    # Run the pipe witness in both modes so it checks the real refusal too.
    filters+=(disk_wait::the_wait_for_the_disk_is_skipped_only_where_the_tier_asks)
fi
printf '%s\n' ${targets[@]+"${targets[@]}"} -- "${filters[@]}"
