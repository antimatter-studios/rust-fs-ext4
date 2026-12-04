# Shared by the guest entry point and the shell test with a stand-in scratch runner.
run_guest_test_tiers() {
    local fast_status=0 saves_status=0
    # guest-fast's scratch is a tmpfs: each test removes its images when it ends
    # (fs_ext4_test_support::temp_dir), so it holds only the running tests' few
    # hundred MiB, where on the disk the tier wrote gigabytes. guest-saves stays
    # on the disk, because its tests wait for real saves.
    FS_EXT4_GUEST_SCRATCH_TMPFS="${FS_EXT4_GUEST_SCRATCH_TMPFS:-768M}" \
        bash scripts/guest-scratch.sh scripts/test.sh --guest-fast || fast_status=$?
    # Ordinary test failures must still leave a verdict from both tiers.
    # A signal, forwarded by guest-scratch.sh, ends the run.
    if [ "$fast_status" -ge 128 ]; then
        return "$fast_status"
    fi
    FS_EXT4_GUEST_SCRATCH_TMPFS="" bash scripts/guest-scratch.sh scripts/test.sh --guest-saves || saves_status=$?
    if [ "$saves_status" -lt 128 ] && [ "$fast_status" -ne 0 ]; then
        return "$fast_status"
    fi
    return "$saves_status"
}
