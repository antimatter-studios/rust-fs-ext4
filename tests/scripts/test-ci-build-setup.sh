#!/usr/bin/env bash
# Keep compiler setup in one place and exercise it without rustup or apt writes.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo"
python3 - <<'PY'
import re
import sys
from pathlib import Path

import yaml

jobs = yaml.safe_load(Path(".github/workflows/ci.yml").read_text())["jobs"]
rust_args = {
    "unit": "--component rustfmt --component clippy",
    "test": "--component rustfmt --component clippy",
    "test-arm64": "--component rustfmt --component clippy",
    "wasm": "--target wasm32-unknown-unknown",
    "cli": "",
}
c_jobs = {*rust_args, "fixtures", "suite-in-vm", "msrv", "provenance"}
faults = []
for name in sorted(c_jobs):
    steps = jobs[name]["steps"]
    runs = [step.get("run", "") for step in steps]
    if sum(re.fullmatch(r"scripts/ci-ensure-build-packages\.sh sudo$", step.get("run", ""))
           is not None and "if" not in step
           for step in steps) != 1 or any("apt-get" in run for run in runs):
        faults.append(f"{name}: use the package guard once before building")
    if any(str(step.get("uses", "")).startswith("dtolnay/rust-toolchain@")
           for step in steps):
        faults.append(f"{name}: redundant Rust toolchain action")
    expected = []
    if name in rust_args:
        expected = [f"scripts/ci-install-rust.sh {rust_args[name]}".rstrip()]
    if name == "msrv":
        expected = ["scripts/ci-install-rust.sh --rustup-only"]
    if [run for run in runs if run.startswith("scripts/ci-install-rust.sh")] != expected:
        faults.append(f"{name}: expected pinned Rust setup {expected}")
    if name == "msrv" and "chore check:msrv" not in runs:
        faults.append("msrv: run the check that installs the declared compiler")

if faults:
    sys.exit("\n".join(faults))
PY

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export PATH="$work:$PATH" CALLS="$work/calls" GITHUB_ENV="$work/env" GITHUB_PATH="$work/path" CARGO_HOME="$work/cargo"
unset MISSING_PACKAGE UNPACKED_PACKAGE APT_FAIL RUSTUP_FAIL

cat >"$work/dpkg-query" <<'STUB'
#!/usr/bin/env bash
[[ "$#" = 3 && "$1" = -W && "$2" = '-f=${db:Status-Status}' ]] || exit 99
case "$3" in
    "${MISSING_PACKAGE:-}") exit 1 ;;
    "${UNPACKED_PACKAGE:-}") printf unpacked ;;
    gcc|g++|make|libc6-dev) printf installed ;;
    *) exit 1 ;;
esac
STUB
cat >"$work/apt-get" <<'STUB'
#!/usr/bin/env bash
echo "apt-get $*" >>"$CALLS"
if [[ "$1" = "${APT_FAIL:-}" ]]; then exit 78; fi
STUB
cat >"$work/rustup" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$CALLS"
if [[ -n "${RUSTUP_FAIL:-}" ]]; then exit 79; fi
STUB
chmod +x "$work/"{dpkg-query,apt-get,rustup}

fail() { echo "FAIL  $*" >&2; exit 1; }

for runner in github-hosted self-hosted; do
    : >"$CALLS"
    RUNNER_ENVIRONMENT="$runner" scripts/ci-ensure-build-packages.sh
    [[ ! -s "$CALLS" ]] || fail "$runner refreshed apt despite having the compiler packages"
done

update='apt-get update -o APT::Update::Error-Mode=any'
install='apt-get install -y build-essential'
for package in gcc g++ make libc6-dev; do
    : >"$CALLS"
    MISSING_PACKAGE="$package" scripts/ci-ensure-build-packages.sh
    [[ "$(cat "$CALLS")" = "$update"$'\n'"$install" ]] || fail "missing $package did not install build-essential"
done
: >"$CALLS"
UNPACKED_PACKAGE=g++ scripts/ci-ensure-build-packages.sh
[[ "$(cat "$CALLS")" = "$update"$'\n'"$install" ]] || fail "unpacked g++ counted as installed"

for stage in update install; do
    : >"$CALLS"
    result=0
    MISSING_PACKAGE=gcc APT_FAIL="$stage" scripts/ci-ensure-build-packages.sh || result=$?
    [[ "$result" = 78 ]] || fail "apt $stage failure was not propagated"
    if [[ "$stage" = update ]]; then
        [[ "$(cat "$CALLS")" = "$update" ]] || fail "install ran after update failed"
    fi
done

: >"$CALLS"
pin="$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)"
scripts/ci-install-rust.sh --target wasm32-unknown-unknown
[[ "$(cat "$CALLS")" = "toolchain install $pin --profile minimal --no-self-update --target wasm32-unknown-unknown" ]] ||
    fail "Rust setup did not install exactly the pinned minimal compiler and requested target"
grep -Fxq "RUSTUP_TOOLCHAIN=$pin" "$GITHUB_ENV" || fail "later CI steps do not select the installed compiler"

: >"$GITHUB_ENV"
result=0
RUSTUP_FAIL=1 scripts/ci-install-rust.sh || result=$?
[[ "$result" = 79 ]] || fail "rustup failure was not propagated"
if grep -q '^RUSTUP_TOOLCHAIN=' "$GITHUB_ENV"; then fail "failed compiler install set a toolchain override"; fi

: >"$CALLS"
: >"$GITHUB_ENV"
scripts/ci-install-rust.sh --rustup-only
[[ ! -s "$CALLS" ]] || fail "rustup-only setup installed a compiler for MSRV"
if grep -q '^RUSTUP_TOOLCHAIN=' "$GITHUB_ENV"; then fail "rustup-only setup set a toolchain override"; fi

# A clean self-hosted runner needs rustup itself. Stand in for its installer
# and verify that bootstrap leaves the choice of compiler to the job.
mkdir "$work/bootstrap"
cat >"$work/bootstrap/curl" <<'STUB'
#!/usr/bin/env bash
cat <<'INSTALLER'
printf 'rustup-init %s\n' "$*" >>"$CALLS"
INSTALLER
STUB
chmod +x "$work/bootstrap/curl"
: >"$CALLS"
(
    # shellcheck disable=SC2329  # called in the installer subprocess
    command() {
        if [[ "$*" = "-v rustup" ]]; then return 1; fi
        builtin command "$@"
    }
    export -f command
    PATH="$work/bootstrap:$PATH" scripts/ci-install-rust.sh --rustup-only
)
[[ "$(cat "$CALLS")" = 'rustup-init --default-toolchain none --no-modify-path -y' ]] ||
    fail "bootstrapping rustup installed a default compiler"
grep -Fxq "$CARGO_HOME/bin" "$GITHUB_PATH" || fail "bootstrapping rustup did not update PATH"

# The unit job compiles the two largest test programs side by side unless cargo
# is held to one job, and the runner host kills what reclaims the most memory.
python3 - .github/workflows/ci.yml <<'PY' || fail "the unit job does not hold cargo to one compiler at a time"
import sys, yaml
unit = yaml.safe_load(open(sys.argv[1]))["jobs"]["unit"]
tier = [s for s in unit["steps"] if s.get("run", "").strip() == "chore test:unit"]
sys.exit(not tier or any(
    {**unit.get("env", {}), **s.get("env", {})}.get("CARGO_BUILD_JOBS") != "1" for s in tier))
PY

echo "PASS  CI installs one Rust compiler and refreshes apt only for missing build packages"
