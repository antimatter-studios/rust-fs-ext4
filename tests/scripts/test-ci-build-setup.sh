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

workflow = yaml.safe_load(Path(".github/workflows/ci.yml").read_text())
jobs = workflow["jobs"]
package_wrapper = workflow["env"]["CI_APT_WRAPPER"]
rust_args = {
    "unit": "--component rustfmt --component clippy",
    "test": "--component rustfmt --component clippy",
    "test-arm64": "--component rustfmt --component clippy",
    "wasm": "--target wasm32-unknown-unknown",
    "cli": "",
}
c_jobs = {*rust_args, "fixtures", "msrv", "provenance"}
faults = []


def core_checkout(steps):
    """The step that puts ../rust-fs-core on disk, whichever way it does."""
    for i, step in enumerate(steps):
        if step.get("run", "").strip() == "chore siblings":
            return i
        if step.get("name") == "clone rust-fs-core sibling":
            return i
    return -1


for name in sorted(c_jobs):
    steps = jobs[name]["steps"]
    runs = [step.get("run", "") for step in steps]
    package_steps = [
        (i, run.replace('"$CI_APT_WRAPPER"', package_wrapper))
        for i, step, run in zip(range(len(steps)), steps, runs) if "if" not in step
    ]
    guards = [
        i for i, run in package_steps
        if re.fullmatch(r"bash \.\./rust-fs-core/scripts/ci-ensure-packages\.sh --via [a-z]+ build-essential", run)
    ]
    # Core's one copy, run in place after the job's core checkout: the path it
    # names is the sibling `chore siblings` (or the job's clone) put there.
    if len(guards) != 1:
        faults.append(f"{name}: run core's package guard once before building")
    elif not 0 <= core_checkout(steps) < guards[0]:
        faults.append(f"{name}: run core's package guard after the core checkout")
    if any("apt-get" in run for run in runs):
        faults.append(f"{name}: install packages itself")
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
unset RUSTUP_FAIL

cat >"$work/rustup" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$CALLS"
if [[ -n "${RUSTUP_FAIL:-}" ]]; then exit 79; fi
STUB
chmod +x "$work/rustup"

fail() { echo "FAIL  $*" >&2; exit 1; }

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

echo "PASS  CI uses the package helper and installs one Rust compiler"
