#!/usr/bin/env bash
#
# ci-install-jq.sh — jq for the Windows CLI jobs, whose suite reads every
# report with it. Puts jq.exe in a directory of its own, first on PATH for the
# steps after this one.
#
# jq 1.7.1 publishes no windows-arm64 asset, and Windows on ARM runs an x64
# image under its own emulation, so both jobs install the same file.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
dir="${RUNNER_TEMP:?}/ext4-cli-test-tools"
mkdir -p "$dir"
bash "$REPO/scripts/kept-download.sh" \
    https://github.com/jqlang/jq/releases/download/jq-1.7.1/jq-windows-amd64.exe \
    7451fbbf37feffb9bf262bd97c54f0da558c63f0748e64152dd87b0a07b6d6ab \
    "$REPO/tmp/kept-downloads/jq" "$dir/jq.exe"
chmod +x "$dir/jq.exe"
"$dir/jq.exe" --version
echo "$dir" >>"${GITHUB_PATH:?}"
