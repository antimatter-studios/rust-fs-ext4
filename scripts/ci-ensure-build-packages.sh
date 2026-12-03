#!/usr/bin/env bash
# Any arguments are the command prefix for apt.
# Hosted Ubuntu has the compiler packages even without the metapackage.
set -euo pipefail

for package in gcc g++ make libc6-dev; do
    if ! status="$(dpkg-query -W -f='${db:Status-Status}' "$package" 2>/dev/null)" ||
        [[ "$status" != installed ]]; then
        "$@" apt-get update -o APT::Update::Error-Mode=any
        "$@" apt-get install -y build-essential
        exit 0
    fi
done
