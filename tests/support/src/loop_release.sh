# Whether a stopped kernel oracle call's loop device was released.
#
# kernel.rs puts this in the script it runs in the guest, and
# tests/scripts/test-loop-release.sh runs it with a fake device and a
# fake clock. The caller defines `loop_identity DEVICE`, which prints
# what is attached to the device, or nothing, and `loop_holders DEVICE`,
# which prints each guest process's mount-table or open-fd reference to
# the device, one per line.

# wait_for_loop_release DEVICE IDENTITY: succeed if DEVICE stops being
# IDENTITY within 50 polls, 0.1 s apart. Otherwise fail, with the reason
# on stderr.
#
# A device that misses the bound has failed, whatever it does next. It is
# watched for up to 60 s more only so that the reason can tell a release
# that was slow from one that never came (#782), and when it never came,
# what still names the device (#782).
wait_for_loop_release() {
    local loop="$1" identity="$2" start bound waited
    start="$(loop_clock_ms)"
    for _ in $(seq 50); do
        [ "$(loop_identity "$loop")" = "$identity" ] || return 0
        sleep 0.1
    done
    bound=$(($(loop_clock_ms) - start))
    while :; do
        waited=$(($(loop_clock_ms) - start))
        if [ "$(loop_identity "$loop")" != "$identity" ]; then
            waited="released late, after $(loop_seconds "$waited") s"
            break
        fi
        if [ "$waited" -ge $((bound + 60000)) ]; then
            local holders
            holders="$(loop_holders "$loop" 2>/dev/null || true)"
            if [ -n "$holders" ]; then
                holders="held by: ${holders//$'\n'/; }"
            else
                holders="no guest process's mount table or open fd names $loop"
            fi
            waited="still attached after $(loop_seconds "$waited") s, when the watch ended; $holders"
            break
        fi
        sleep 0.1
    done
    echo "oracle left $loop attached after its backing file and namespace were gone:" \
        "not released within the bound (50 polls, $(loop_seconds "$bound") s); $waited" >&2
    return 1
}

# The clock in milliseconds. Measured, not counted in polls: on a loaded
# guest a poll takes longer than its sleep. The separator is the locale's.
loop_clock_ms() {
    echo $((${EPOCHREALTIME//[!0-9]/} / 1000))
}

# Milliseconds as seconds, to a tenth.
loop_seconds() {
    echo "$(($1 / 1000)).$(($1 % 1000 / 100))"
}
