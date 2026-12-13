#!/usr/bin/env bash
# Report what the runner job held: the cgroup v2 memory high-water mark
# without rounding away small overruns of the budget (#642), and the disk it
# read and wrote, which is the number a badly behaved pipeline shows in.
#
# cgroup v2 has no peak for I/O: `io.stat` counts every byte since the
# cgroup was made, which for a job's own cgroup is the job. So the I/O is
# the total at the end, and the memory is the peak, which is what each one
# can actually offer.
#
# A runner with no /proc (Git Bash on a Windows runner) has no cgroup to
# read: the peak is reported as unknown, not as a failure, as job-memory.sh
# reports it. REPORT_PEAK_PROC names the process directory (the tests use a
# missing one).
set -euo pipefail

proc="${REPORT_PEAK_PROC:-/proc/self}"
group=$(awk -F: '$1 == "0" && $2 == "" { print $3; exit }' "$proc/cgroup" 2>/dev/null) || group=
read -r root mount < <(awk '/ - cgroup2 / { print $4, $5; exit }' "$proc/mountinfo" 2>/dev/null) || true

peak=unknown
relative=
# mountinfo escapes whitespace and backslashes. Reject escaped paths and
# parent traversal so a namespaced runner cannot report an ancestor's peak.
if [[ -n "$group" && -n "$root" && -n "$mount" &&
      "$group$root$mount" != *\\* && "$group/" != *'/../'* ]]; then
    if [[ "$root" == / ]]; then
        relative=$group
    elif [[ "$group" == "$root" ]]; then
        relative=/
    elif [[ "$group" == "$root/"* ]]; then
        relative=${group#"$root"}
    fi
fi

if [[ -n "$relative" ]] &&
    read -r bytes 2>/dev/null <"$mount${relative%/}/memory.peak" &&
    [[ "$bytes" =~ ^[0-9]+$ ]]; then
    peak="$bytes bytes"
fi

# The job's own I/O, summed over every device its cgroup recorded.
read=0
written=0
if [[ -n "$relative" ]] && io="$(cat "$mount${relative%/}/io.stat" 2>/dev/null)"; then
    for field in $io; do
        case "$field" in
            rbytes=*) read=$((read + ${field#rbytes=})) ;;
            wbytes=*) written=$((written + ${field#wbytes=})) ;;
        esac
    done
fi

# The workspace's own size, which a job that wrote a 3 GiB fixture tree
# shows in and a job that read nothing does not.
held=
if [[ -n "${GITHUB_WORKSPACE:-}" && -d "$GITHUB_WORKSPACE" ]]; then
    held="$(du -sb "$GITHUB_WORKSPACE" 2>/dev/null | cut -f1)"
fi

printf '%s: cgroup peak memory %s; read %d bytes; wrote %d bytes; workspace %s bytes\n' \
    "$GITHUB_JOB" "$peak" "$read" "$written" "${held:-unknown}" |
    tee -a "$GITHUB_STEP_SUMMARY"
