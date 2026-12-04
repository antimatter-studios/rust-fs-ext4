#!/usr/bin/env bash
# Report the current runner cgroup's cumulative counters. Buffered writes
# can reach the device in a later step, so use the job total for comparisons.
set -euo pipefail

relative="$(awk -F: '$1 == 0 { print $3 }' /proc/self/cgroup)"
cgroup="/sys/fs/cgroup${relative%/}"
if [[ -z "$relative" || ! -r "$cgroup/io.stat" ]]; then
    echo "Runner cgroup I/O counters unavailable"
    exit 0
fi
echo "Cumulative I/O by device"
cat "$cgroup/io.stat"
if [[ -r "$cgroup/memory.peak" ]]; then
    printf 'Memory peak (bytes) '
    cat "$cgroup/memory.peak"
fi
