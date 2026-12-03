#!/usr/bin/env bash
# Bootstrap rustup without a default compiler, then install the repository
# pin and the components or targets requested by this job.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
printf 'CARGO_HOME=%s\n' "$CARGO_HOME" >>"$GITHUB_ENV"
if [[ ! -v CARGO_INCREMENTAL ]]; then
    echo CARGO_INCREMENTAL=0 >>"$GITHUB_ENV"
fi
if ! command -v rustup >/dev/null; then
    curl --proto '=https' --tlsv1.2 --retry 5 --retry-connrefused -fsSL https://sh.rustup.rs |
        sh -s -- --default-toolchain none --no-modify-path -y
    printf '%s/bin\n' "$CARGO_HOME" >>"$GITHUB_PATH"
    export PATH="$CARGO_HOME/bin:$PATH"
fi

# The MSRV check installs the version declared in Cargo.toml itself.
if [[ "${1:-}" = --rustup-only ]]; then
    exit 0
fi

pin="$(sed -n 's/^channel *= *"\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)"$/\1/p' rust-toolchain.toml)"
if [[ -z "$pin" ]]; then
    echo "ci-install-rust: rust-toolchain.toml must pin a Rust release" >&2
    exit 1
fi

RUSTUP_PERMIT_COPY_RENAME=1 rustup toolchain install "$pin" --profile minimal --no-self-update "$@"
# The file also names developer components. An explicit override keeps
# rustup from pulling those into jobs that only need cargo and rustc.
printf 'RUSTUP_TOOLCHAIN=%s\n' "$pin" >>"$GITHUB_ENV"
