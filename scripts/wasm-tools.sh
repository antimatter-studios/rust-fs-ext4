#!/usr/bin/env bash
#
# wasm-tools.sh — what `chore test:wasm` needs (`chore tools:wasm`).
#
#   wasm-tools.sh           install what is missing, then verify
#   wasm-tools.sh --check   verify only; exit 1 naming what is missing
#
# Three things, none of which the other tiers need, which is why this is
# not part of scripts/tools.sh:
#
#   the target        wasm32-unknown-unknown's std, for the toolchain
#                     rust-toolchain.toml pins
#   the test runner   wasm-bindgen-test-runner, from wasm-bindgen-cli. It
#                     must be EXACTLY the wasm-bindgen version Cargo.lock
#                     resolved: the two halves of the bindings are generated
#                     separately and a mismatch is refused at run time. So
#                     the version is read from the lockfile, never written
#                     down twice.
#   node              the runner executes the tests in Node
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
TARGET=wasm32-unknown-unknown

MODE=install
[ "${1:-}" = "--check" ] && MODE=check

want="$(awk '
    $0 == "name = \"wasm-bindgen\"" { found = 1; next }
    found && /^version = / { gsub(/"/, "", $3); print $3; exit }
' "$REPO/Cargo.lock")"
if [ -z "$want" ]; then
    echo "wasm-tools: Cargo.lock resolves no wasm-bindgen; nothing to match the runner to." >&2
    exit 1
fi

have_target() { (cd "$REPO" && rustup target list --installed) | grep -qx "$TARGET"; }
have_runner() {
    command -v wasm-bindgen-test-runner >/dev/null 2>&1 &&
        [ "$(wasm-bindgen-test-runner --version 2>/dev/null | awk '{ print $2 }')" = "$want" ]
}

install_prebuilt_runner() (
    # The Linux CI lane uses the upstream static runner. Match the same
    # Cargo.lock version as a source install and verify the release checksum.
    case "$(uname -s):$(uname -m)" in
        Linux:x86_64) platform=x86_64-unknown-linux-musl ;;
        Linux:aarch64) platform=aarch64-unknown-linux-musl ;;
        *) echo "wasm-tools: no prebuilt runner for this host" >&2; exit 1 ;;
    esac
    package="wasm-bindgen-$want-$platform"
    archive="$package.tar.gz"
    url="https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$want/$archive"
    temp=$(mktemp -d)
    trap 'rm -rf -- "$temp"' EXIT
    cd "$temp"
    curl -fsSL --retry 5 --retry-all-errors -o "$archive" "$url"
    curl -fsSL --retry 5 --retry-all-errors -o checksum "$url.sha256sum"
    read -r digest _ < checksum
    printf '%s  %s\n' "$digest" "$archive" | sha256sum --check --strict
    tar -xzf "$archive" "$package/wasm-bindgen-test-runner"
    install -D -m 0755 "$package/wasm-bindgen-test-runner" \
        "${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin/wasm-bindgen-test-runner"
)

if [ "$MODE" = install ]; then
    # The first cargo call in the tree installs the toolchain rust-toolchain.toml
    # pins, so the target below is added to that toolchain and not another.
    (cd "$REPO" && cargo --version >/dev/null)
    have_target || (cd "$REPO" && rustup target add "$TARGET")
    if ! have_runner; then
        if [ "${FS_EXT4_WASM_PREBUILT:-0}" = 1 ]; then
            install_prebuilt_runner
        else
            cargo install --quiet wasm-bindgen-cli --version "$want" --locked
        fi
    fi
fi

missing=0
if ! have_target; then
    echo "wasm-tools: the $TARGET target is not installed -- run 'chore tools:wasm'." >&2
    missing=1
fi
if ! have_runner; then
    echo "wasm-tools: wasm-bindgen-test-runner $want (Cargo.lock's wasm-bindgen) is not on PATH" >&2
    echo "            -- run 'chore tools:wasm'." >&2
    missing=1
fi
if ! command -v node >/dev/null 2>&1; then
    echo "wasm-tools: node is not on PATH; the wasm tests run in Node. Install Node.js." >&2
    missing=1
fi
[ "$missing" = 0 ] || exit 1
echo "wasm-tools: $TARGET, wasm-bindgen-test-runner $want, node $(node --version)"
