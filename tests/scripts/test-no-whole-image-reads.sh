#!/usr/bin/env bash
set -euo pipefail

matches=$(grep -R -n -E --include='*.rs' \
    '(^|[^[:alnum:]_])(std::)?fs::read[[:space:]]*\(|\.read_to_end[[:space:]]*\(' tests || true)
if [ -n "$matches" ]; then
    printf 'whole-file reads are forbidden in tests; use bounded helpers:\n%s\n' "$matches" >&2
    exit 1
fi

calls=$(grep -R -n -E --include='*.rs' 'read_small_file[[:space:]]*\(' tests \
    | grep -v -E '^tests/support/src/lib.rs:[0-9]+:pub fn read_small_file\(' || true)
while IFS='|' read -r file expected reason; do
    actual=$(printf '%s\n' "$calls" | grep -c -F "$file:" || true)
    if [ "$actual" -ne "$expected" ]; then
        printf '%s: expected %s bounded small-file reads, found %s (%s)\n' \
            "$file" "$expected" "$actual" "$reason" >&2
        exit 1
    fi
    calls=$(printf '%s\n' "$calls" | grep -v -F "$file:" || true)
done <<'ALLOWLIST'
tests/cli_export_kernel.rs|2|literal destination sentinels of 7 and 20 bytes
tests/cli_export_tree_kernel.rs|1|literal destination sentinel of 7 bytes
tests/cli_fs_images.rs|1|fixture file containing 16 bytes of text
tests/cli_fs_write_oracle.rs|1|debugfs dumps of generated payloads smaller than 1 MiB
tests/cli_transfer_xattrs_kernel.rs|1|literal exported file containing 5 bytes
tests/cli_xattr_kernel.rs|1|single extended attribute bounded by the inode format
tests/fuzz_decoders.rs|1|checked-in decoder corpus seeds smaller than 1 MiB
tests/journal_escape_oracle.rs|1|debugfs dumps of generated journal payloads smaller than 1 MiB
tests/journal_multi_descriptor_oracle.rs|1|debugfs dump of a 512 KiB payload
tests/lwext4_cross_validate.rs|1|checked-in text patch smaller than 1 MiB
tests/punch_unaligned_oracle.rs|1|debugfs dumps of generated payloads smaller than 1 MiB
tests/support/src/oracle.rs|1|bounded oracle diagnostic streams, never disk images
tests/test_image_io.rs|3|small-file boundary and oversized-file refusal tests
ALLOWLIST

if [ -n "$calls" ]; then
    printf 'small-file reads need a reviewed size justification in the allowlist:\n%s\n' "$calls" >&2
    exit 1
fi

# DISK IMAGES BELONG ON DISK. A test volume is a sparse scratch file
# (fs_ext4_test_support::ScratchImage, behind tests/image_device for the
# integration tests and src/test_image.rs for the library's own), never a
# Vec the size of the image: libtest runs many tests at once and multiplies
# every such copy by them.
#
# An in-memory image device is a type that holds bytes in memory -- a
# Vec<u8>, or a map of chunks of them -- and implements a block-device
# trait. Each one in the tree is listed below with the reason it is not a
# disk image; a new one fails until it moves to a scratch image or is
# reviewed into the list, and an entry nothing matches fails too.
devices=$(find src tests fuzz/shared -name '*.rs' -print0 | sort -z | xargs -0 perl -e '
    undef $/;
    for my $file (@ARGV) {
        open(my $fh, "<", $file) or die "$file: $!";
        my $src = <$fh>;
        close $fh;
        my %holds;
        while ($src =~ /\bstruct\s+(\w+)\s*(?:<[^>{(;]*>)?\s*(\{.*?\n\s*\}|\(.*?\);)/sg) {
            my ($name, $body) = ($1, $2);
            $holds{$name} = 1 if $body =~ /Vec<u8>/;
        }
        for my $name (sort keys %holds) {
            print "$file|$name\n"
                if $src =~ /\bimpl\b[^{;]*?\b(?:BlockDevice|BlockRead)\s+for\s+\Q$name\E\b/;
        }
    }')
while IFS='|' read -r file name reason; do
    if ! printf '%s\n' "$devices" | grep -x -F "$file|$name" >/dev/null; then
        printf '%s: %s is listed as a reviewed in-memory device but is not one (%s)\n' \
            "$file" "$name" "$reason" >&2
        exit 1
    fi
    devices=$(printf '%s\n' "$devices" | grep -v -x -F "$file|$name" || true)
done <<'DEVICES'
fuzz/shared/walk.rs|Bytes|the fuzzer's own input, already in memory
src/block_cache.rs|CountingDevice|at most 64 KiB, a few blocks for the cache under test
src/block_io.rs|Strict|four 512-byte sectors, a byte model for alignment
src/cli/ext4/device.rs|Trial|a write overlay for a trial of a change; holds only the trial's writes, in 4 KiB pieces
src/fs.rs|BufferedDev|a read-only wrapper over the device; holds only the open transaction's staged blocks
src/fs_core_bridge.rs|InMemoryFsCore|4 KiB at most, bytes to round-trip through the adapter
tests/journal_mount_recovery.rs|InterruptedDevice|a file device; holds only writes pending write-back
tests/wasm.rs|MemDev|wasm32-unknown-unknown has no file system to put an image on
DEVICES

if [ -n "$devices" ]; then
    printf 'in-memory image devices are forbidden; use a scratch image on disk (tests/image_device, src/test_image.rs):\n%s\n' \
        "$devices" >&2
    exit 1
fi

# A whole image built in memory and written out: a device's buffer dumped
# to a file, or a MiB-sized vec! written as one. Format into a scratch
# image, hand a tool its path, size a file with set_len.
dumps=$(grep -R -n -E --include='*.rs' \
    '(^|[^[:alnum:]_])(std::)?fs::write[[:space:]]*\([^;]*(\.lock\(\)|_snapshot\(\)|vec!\[[^]]*;[^]]*(<<[[:space:]]*[23][0-9]|1024[[:space:]]*\*[[:space:]]*1024))' \
    src tests || true)
if [ -n "$dumps" ]; then
    printf 'whole images built in memory and written out are forbidden; use a scratch image on disk:\n%s\n' \
        "$dumps" >&2
    exit 1
fi

# The salvage conformance set takes its images as sources (SourceDriver,
# run_sources), each damaged case an Overlay over a scratch image. Its
# Driver form hands every image over as a whole Vec.
drivers=$(grep -R -n -E --include='*.rs' \
    'Damaged::new[[:space:]]*\(|impl[[:space:]]+Driver[[:space:]]+for[[:space:]]' src tests fuzz || true)
if [ -n "$drivers" ]; then
    printf 'the conformance Driver holds whole images in memory; use SourceDriver and run_sources:\n%s\n' \
        "$drivers" >&2
    exit 1
fi
