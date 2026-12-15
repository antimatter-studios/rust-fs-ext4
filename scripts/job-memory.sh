#!/usr/bin/env bash
# job-memory.sh start | report [LIMIT_MIB]  -- what a CI job held in memory (#855).
#
# Every CI job has 4 GiB, guest included: QEMU, its virtiofsd, the build and
# the tests together. The homelab runners are pods whose cgroup is capped at
# exactly that, so the job's own cgroup is the measurement. `start`, right
# after the job's `actions/checkout` (the step that provides this script),
# leaves a sampler behind; `report`, as its last step (with `if: always()`),
# stops it and prints one block:
#
#   memory: limit 4096 MiB; held at most 2104 MiB (anon 1980, shmem 12, kernel 112), sampled every 2 s
#   memory: cgroup peak 4096 MiB including reclaimable page cache; 0 OOM kills, 3 times at the limit
#
# "Held" is what the kernel cannot give back by dropping cache: anonymous
# memory, shmem and the kernel's own. QEMU's guest RAM is anonymous, so it
# is in it. The cgroup's own peak counts page cache too, which reaches the
# limit in any job that reads more than 4 GiB of files, and is shown, not
# judged.
#
# `report` fails when a process was OOM-killed or what the job held passed
# its limit: LIMIT_MIB when given, otherwise the job's own cgroup
# `memory.max`. A runner that sets no cap has no budget to breach, and this
# probes rather than inventing one. Where no cgroup v2 memory files can be
# read it says so and passes: the figure is unknown, not over.
#
# JOB_MEMORY_CGROUP names the cgroup directory (the tests use a fake one);
# JOB_MEMORY_STATE the file the sampler keeps its peak in; JOB_MEMORY_INTERVAL
# the seconds between samples.
set -uo pipefail

state="${JOB_MEMORY_STATE:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}/job-memory.state}"
interval="${JOB_MEMORY_INTERVAL:-2}"

cgroup_dir() {
    if [ -n "${JOB_MEMORY_CGROUP:-}" ]; then
        printf '%s\n' "$JOB_MEMORY_CGROUP"
        return
    fi
    local path
    path="$(awk -F: '$1 == "0" { print $3; exit }' /proc/self/cgroup 2>/dev/null)"
    printf '/sys/fs/cgroup%s\n' "$path"
}

# memory.stat field $2 of cgroup $1, in bytes; 0 when absent.
stat_field() { awk -v want="$2" '$1 == want { print $2; found = 1 } END { if (!found) print 0 }' "$1/memory.stat" 2>/dev/null || echo 0; }

# What the cgroup holds that reclaim cannot drop, in KiB, and its parts.
held() {
    local dir="$1" anon shmem kernel
    anon="$(stat_field "$dir" anon)"
    shmem="$(stat_field "$dir" shmem)"
    kernel="$(stat_field "$dir" kernel)"
    if [ "$kernel" = 0 ]; then
        # Kernels before 6.0 have no `kernel` line: its main parts.
        kernel=$(($(stat_field "$dir" kernel_stack) + $(stat_field "$dir" slab_unreclaimable) + $(stat_field "$dir" percpu) + $(stat_field "$dir" sock)))
    fi
    echo "$(((anon + shmem + kernel) / 1024)) $((anon / 1024)) $((shmem / 1024)) $((kernel / 1024))"
}

mib() { echo $((($1 + 1023) / 1024)); }

case "${1:-}" in
start)
    dir="$(cgroup_dir)"
    if [ ! -r "$dir/memory.stat" ]; then
        echo "memory: no cgroup v2 memory figures at $dir; nothing is sampled"
        exit 0
    fi
    echo "0 0 0 0" >"$state"
    # THE PREVIOUS SAMPLER'S PID IS STILL IN THE FILE. Waiting for the file to
    # exist would therefore return before this sampler wrote its own, and the pid
    # in it is either a dead process or -- when the kernel reused the number --
    # one that is not this sampler: `report` would then stop the wrong pid and
    # leave this sampler running. The family's xfs run 48951861375 measured
    # exactly that, 10 s after the report, as "the sampler 321319 outlived the
    # report". Removing it first makes the wait below wait for this sampler.
    rm -f "$state.pid"
    # setsid: the sampler outlives this step and is stopped by `report` or,
    # failing that, by the runner when the job ends.
    setsid bash -c '
        dir="$1"; state="$2"; interval="$3"; shift 3
        '"$(declare -f stat_field held)"'
        echo $$ >"$state.pid"
        peak=0
        while :; do
            read -r total anon shmem kernel <<<"$(held "$dir")"
            if [ "$total" -gt "$peak" ]; then
                peak=$total
                echo "$total $anon $shmem $kernel" >"$state.new" && mv -f "$state.new" "$state"
            fi
            sleep "$interval"
        done
    ' job-memory "$dir" "$state" "$interval" </dev/null >/dev/null 2>&1 &
    # The first sample is taken before this step ends.
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        [ -s "$state.pid" ] && break
        sleep 0.2
    done
    echo "memory: sampling $dir every ${interval} s"
    ;;
report)
    limit_mib="${2:-}"
    dir="$(cgroup_dir)"
    if [ -s "$state.pid" ]; then
        # The sampler is setsid's, so its pid is also its process group, and
        # it waits on its own `sleep`: a SIGTERM to the shell alone is
        # handled only once that sleep returns, so the guard sometimes found
        # the sampler still alive after the report ("not ok the sampler N
        # outlived the report"). Term the group first, then the process on
        # its own, for a runner where setsid made no new group.
        # THE GROUP THE SAMPLER IS IN, read from the process itself: terming
        # "-pid" is only right when the sampler is its own group leader, and a
        # CI run with that fix in place still reported "not ok the sampler
        # 20121 outlived the report" (xfs run 48368991133). So read the pgid
        # and term that group, keeping the single-process kill as the last
        # fallback for a host with no ps.
        pid="$(cat "$state.pid")"
        pgid="$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ')"
        if [ -n "${pgid:-}" ]; then
            kill -TERM -- "-$pgid" 2>/dev/null || true
        fi
        kill -TERM "$pid" 2>/dev/null || true
    fi
    if [ ! -r "$dir/memory.stat" ]; then
        echo "memory: no cgroup v2 memory figures at $dir; the job's memory is unknown"
        exit 0
    fi
    # One last sample, so a job shorter than the interval is still measured.
    read -r total anon shmem kernel <<<"$(held "$dir")"
    read -r p_total p_anon p_shmem p_kernel <"$state" 2>/dev/null || p_total=0
    if [ "${p_total:-0}" -gt "$total" ]; then
        total=$p_total anon=$p_anon shmem=$p_shmem kernel=$p_kernel
    fi
    max="$(cat "$dir/memory.max" 2>/dev/null || echo max)"
    peak="$(cat "$dir/memory.peak" 2>/dev/null || echo unknown)"
    oom_kills="$(awk '$1 == "oom_kill" { print $2 }' "$dir/memory.events" 2>/dev/null)"
    at_max="$(awk '$1 == "max" { print $2 }' "$dir/memory.events" 2>/dev/null)"
    case "$max" in max | '') shown_max="none" ;; *) shown_max="$(($max / 1048576)) MiB" ;; esac
    if [ -z "$limit_mib" ]; then
        case "$max" in
        max | '') limit_mib="" ;;
        *) limit_mib="$(($max / 1048576))" ;;
        esac
    fi
    case "$peak" in '' | *[!0-9]*) shown_peak="unknown" ;; *) shown_peak="$(($peak / 1048576)) MiB" ;; esac
    held_line="memory: cgroup limit $shown_max; held at most $(mib "$total") MiB (anon $(mib "$anon"), shmem $(mib "$shmem"), kernel $(mib "$kernel")), sampled every ${interval} s"
    peak_line="memory: cgroup peak $shown_peak including reclaimable page cache; ${oom_kills:-0} OOM kills, ${at_max:-0} times at the limit"
    echo "$held_line"
    echo "$peak_line"
    # The run's summary page carries the same two lines, so the peak is read
    # there without opening the job.
    if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
        printf '### Memory the job held\n\n```\n%s\n%s\n```\n' "$held_line" "$peak_line" >>"$GITHUB_STEP_SUMMARY"
    fi
    status=0
    if [ "${oom_kills:-0}" -gt 0 ]; then
        echo "memory: a process in this job was killed for want of memory" >&2
        status=1
    fi
    if [ -n "$limit_mib" ] && [ "$(mib "$total")" -gt "$limit_mib" ]; then
        echo "memory: the job held $(mib "$total") MiB, over its $limit_mib MiB (#855)" >&2
        status=1
    fi
    exit "$status"
    ;;
*)
    echo "usage: job-memory.sh start | report [LIMIT_MIB]" >&2
    exit 64
    ;;
esac
