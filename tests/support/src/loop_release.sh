# Whether a stopped kernel oracle call's loop device was released.
#
# kernel.rs puts this in the script it runs in the guest, and
# tests/scripts/test-loop-release.sh runs it with a fake device and a
# fake clock. The caller defines `loop_identity DEVICE`, which prints
# what is attached to the device, or nothing.

# wait_for_loop_release DEVICE IDENTITY: succeed if DEVICE stops being
# IDENTITY within 50 polls, 0.1 s apart. Otherwise fail, with the reason
# on stderr.
wait_for_loop_release() {
    local loop="$1" identity="$2"
    for _ in $(seq 50); do
        [ "$(loop_identity "$loop")" = "$identity" ] || return 0
        sleep 0.1
    done
    echo "oracle left $loop attached after its backing file and namespace were gone" >&2
    return 1
}
