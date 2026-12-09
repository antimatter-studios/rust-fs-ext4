#!/usr/bin/env bash
#
# vm-setup.sh — the fs-linux-test-harness [setup] script. Runs as root
# INSIDE the VM, re-applied by the harness whenever this file changes.
#
# THE GUEST IS WHERE THE ORACLE TOOLS LIVE. Not the host: e2fsprogs on a
# workstation is whatever that machine has — a keg-only Homebrew formula
# on a Mac, a distribution build on Linux, a different version per
# developer — and on a Mac it is not even the platform these images are
# for. One Debian guest, one version, the same answers for everyone.
#
#   e2fsprogs   mke2fs, mkfs.ext4, e2fsck, fsck.ext4, debugfs, dumpe2fs,
#               tune2fs — the oracle tools (tests/support/src/oracle.rs)
#               and the fixture builder's formatter
#   attr, acl   setfattr/getfattr, setfacl/getfacl: what the kernel
#               oracle reads back (tests/support/src/kernel.rs)
#   fdisk       sfdisk, for the whole-disk fixture's GPT
#   util-linux  losetup and mount: the kernel oracle's loop mounts, which
#               happen here and nowhere else
#   lwext4      A THIRD IMPLEMENTATION OF EXT4, built here from source at
#               a pinned commit. e2fsprogs and this crate read the same
#               specification and inherit the same ambiguities; Linux is
#               the thing the images are for. lwext4 (BSD-2-Clause, pure
#               C, github.com/gkostka/lwext4) shares a lineage with
#               neither, so where it disagrees with us one of the two has
#               the format wrong -- which is what
#               tests/lwext4_cross_validate.rs is for. It is a portable C
#               library, so it needs a machine and not a BSD: this guest
#               already is that machine (#269)
#
# AND WHAT A RUST BUILD NEEDS FROM THE DISTRIBUTION (curl, gcc, libc6-dev,
# pkg-config), for `chore test:vm`: the whole suite compiled and run in
# here, which is how a macOS host runs a Linux test suite at all. NOT THE
# TOOLCHAIN ITSELF: scripts/guest-suite.sh installs that through
# `../rust-fs-core/scripts/guest-rust-toolchain.sh`, rust-fs-core's one copy of the
# install, which every driver runs and which recovers from an install a
# reaper or a deadline interrupted. It cannot run from here: the harness
# ships this one file into the guest, before `test:vm` has staged the core
# sibling on the share (rust-fs-core#190).
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive

REPO=/repo

# THE lwext4 PIN. A commit, not a branch: the family pins every sibling,
# every box and every toolchain, and an oracle that moves on its own is
# an oracle whose verdict cannot be compared with yesterday's. Bump it
# deliberately, and expect to re-measure the tier when you do.
#
# 58bcf89 is master as of 2022-09-22, the newest revision upstream has.
# tests/support/src/lwext4.rs holds the same string and refuses to run
# against a guest built from another one, so the two cannot drift.

# ONE PATCH ON TOP OF THE PIN (#272). At the pin, lwext4's file read takes an
# unmapped block in the body of a file as block 0 of the device rather
# than as zeros, so every sparse file came back with the volume's first
# blocks in its holes (reported upstream as gkostka/lwext4#101; the pin
# is still upstream's newest commit). tests/lwext4/fread-holes.patch
# zero-fills a hole, as the function already does for a hole in an
# unaligned leading block, and nothing else. Its digest is recorded here
# because the harness re-runs this script only when THIS FILE changes:
# a patch edited without updating the digest fails setup, and updating
# the digest is what makes the next boot rebuild. The stamp holds both,
# and tests/support/src/lwext4.rs refuses a guest built from anything
# else.
LWEXT4_PREFIX=/usr/local
# The pin and the patch\'s SHA-256 are one declaration, in the pin file.
LWEXT4_PIN="$(sed -n '1p' "$REPO/scripts/oracle/lwext4.pin")"
LWEXT4_PATCH_SHA256="$(sed -n '2p' "$REPO/scripts/oracle/lwext4.pin")"

apt-get update -qq
# NOTHING HERE BUILDS: lwext4 arrives as the tar below, compiled once in a
# container (scripts/oracle/build.sh). git, cmake and make were build-only.
apt-get install -y -qq e2fsprogs attr acl fdisk util-linux curl gcc libc6-dev \
    pkg-config >/dev/null
modprobe loop

# sed, not head: head exits after one line, mke2fs gets SIGPIPE writing
# its second, and pipefail turns that into a failed setup (seen on CI).
mkfs.ext4 -V 2>&1 | sed -n 1p

# 1.47.0 is the first e2fsprogs that knows `orphan_file`, which the
# oracle tests turn off by name (`-O ^orphan_file`); older releases
# refuse the option outright. Debian 12 ships exactly 1.47.0.
version="$(mke2fs -V 2>&1 | sed -n 's/^mke2fs \([0-9][0-9.]*\).*/\1/p' | head -1)"
if [ -z "$version" ] ||
    [ "$(printf '%s\n%s\n' 1.47.0 "$version" | sort -V | head -1)" != 1.47.0 ]; then
    echo "vm-setup: e2fsprogs ${version:-of unknown version} is older than 1.47.0" >&2
    exit 1
fi

# lwext4, at the pinned commit. Idempotent by the stamp, which holds the
# commit that was built: a changed pin rebuilds, an unchanged one costs a
# `test`. The harness re-runs this whole script whenever it changes
# (it stamps the script's own sha256 in the guest), so bumping the pin
# above is all it takes for the next boot to rebuild.
#
# A shallow fetch OF THE COMMIT, not a clone of the branch it is on: the
# pin may name a revision no branch tip points at, which `git clone
# --branch` cannot express.
lwext4_build="$LWEXT4_PIN $LWEXT4_PATCH_SHA256"
lwext4_stamp="$LWEXT4_PREFIX/lib/lwext4.pin"
if [ "$(cat "$lwext4_stamp" 2>/dev/null || true)" != "$lwext4_build" ]; then
    oracle_tar="${FLTH_ORACLE_TAR:-/repo/.oracle/lwext4-${LWEXT4_PIN:0:7}.tar}"
    [ -f "$oracle_tar" ] || {
        echo "vm-setup: $oracle_tar is not there. Build it once with" >&2
        echo "          scripts/oracle/build.sh, or pass FLTH_ORACLE_TAR." >&2
        exit 1
    }
    rm -rf "$LWEXT4_PREFIX/include/lwext4" \
        "$LWEXT4_PREFIX/lib/liblwext4.a" "$LWEXT4_PREFIX/lib/libblockdev.a"
    tar -xf "$oracle_tar" -C /
    printf '%s\n' "$lwext4_build" > "$lwext4_stamp"
fi
echo "vm-setup: lwext4 $(cat "$lwext4_stamp")"

echo "vm-setup: the oracle tools and lwext4 are installed in the guest"
