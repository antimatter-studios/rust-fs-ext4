#!/usr/bin/env bash
# Install missing packages on Debian-based Linux runners.
set -euo pipefail

# The caller supplies privilege escalation when its environment requires it.
prefix=()
if [[ "${1:-}" == --via ]]; then
    prefix=("$2")
    shift 2
fi

package_installed() {
    local status
    status="$(dpkg-query -W -f='${db:Status-Status}' "$1" 2>/dev/null)" &&
        [[ "$status" == installed ]]
}

missing=()
for package in "$@"; do
    if package_installed "$package"; then
        continue
    fi
    if [[ "$package" == build-essential ]] &&
        package_installed gcc && package_installed g++ && package_installed make &&
        package_installed libc6-dev; then
        continue
    fi
    missing+=("$package")
done

if (( ${#missing[@]} )); then
    # One unreachable mirror is not a failed job. The install decides: it fails
    # when a needed package cannot be had from the sources that answered.
    "${prefix[@]}" apt-get -o Acquire::Retries=3 update ||
        echo "::warning::apt-get update failed; installing from the sources that answered" >&2
    "${prefix[@]}" env DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=3 install -y --no-install-recommends "${missing[@]}"
fi
