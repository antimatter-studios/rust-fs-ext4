#!/usr/bin/env bash
#
# kept-download.sh — download a release file, keeping the verified copy for
# when the host is down.
#
#   kept-download.sh URL SHA256|published KEPT_DIR OUT
#
# SHA256 is the file's pinned checksum. `published` reads it from
# URL.sha256sum instead, for a release that ships one beside each file.
#
# GitHub serves every release asset from one host, which answered HTTP 504
# for minutes on 2026-11-09 (#779): longer than curl's retries span. So a file
# that passed its checksum is left in KEPT_DIR, which CI carries between runs
# in actions/cache, served from elsewhere.
#
#   - The download is always tried first. One that fails its checksum fails
#     here, and no kept copy hides it.
#   - When it cannot be fetched, the copy kept under the same file name is
#     used, once it passes the checksum again.
#   - With neither, this fails.
#
# For `published` the checksum is kept beside the copy, so it proves the copy
# is undamaged, not that nobody who can write the cache replaced it. A pinned
# checksum proves both.
set -euo pipefail

[ $# -eq 4 ] || { echo "usage: kept-download.sh URL SHA256|published KEPT_DIR OUT" >&2; exit 2; }
url="$1" want="$2" kept="$3" out="$4"
name="${url##*/}"

sha() { sha256sum <"$1" | cut -d ' ' -f 1; }
fetch() { curl -fsSL --retry 5 --retry-all-errors -o "$1" "$2"; }
published() { # <checksum file>
    local digest
    read -r digest _ <"$1" || [ -n "$digest" ]
    [[ "$digest" =~ ^[0-9a-f]{64}$ ]] ||
        { echo "kept-download: ${1##*/} holds no SHA-256" >&2; return 1; }
    echo "$digest"
}

temp="$(mktemp -d)"
trap 'rm -rf -- "$temp"' EXIT

if fetch "$temp/$name" "$url" &&
    { [ "$want" != published ] || fetch "$temp/$name.sha256sum" "$url.sha256sum"; }; then
    [ "$want" != published ] || want="$(published "$temp/$name.sha256sum")"
    if [ "$(sha "$temp/$name")" != "$want" ]; then
        echo "kept-download: $name does not match its checksum $want" >&2
        exit 1
    fi
    # Only the newest is kept, so the cache does not grow by one per version.
    rm -rf -- "${kept:?}"
    mkdir -p "$kept"
    cp "$temp/$name"* "$kept/"
    cp "$temp/$name" "$out"
    exit 0
fi

if [ ! -f "$kept/$name" ]; then
    echo "kept-download: $name cannot be downloaded, and no copy is kept" >&2
    exit 1
fi
if [ "$want" = published ]; then
    [ -f "$kept/$name.sha256sum" ] ||
        { echo "kept-download: the kept $name has no checksum beside it" >&2; exit 1; }
    want="$(published "$kept/$name.sha256sum")"
fi
# Copied before it is checked, so the bytes checked are the bytes used.
cp "$kept/$name" "$temp/copy"
if [ "$(sha "$temp/copy")" != "$want" ]; then
    echo "kept-download: $name cannot be downloaded, and the kept copy does not match its checksum $want" >&2
    exit 1
fi
cp "$temp/copy" "$out"
echo "::warning::$name cannot be downloaded; using the kept copy, which matches its checksum" >&2
