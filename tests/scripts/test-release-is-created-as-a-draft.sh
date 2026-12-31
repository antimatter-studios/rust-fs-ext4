#!/usr/bin/env bash
# A release is created as a draft with its crate, and published by release-cli
# only once every tool is attached (rust-fs-core#674, #675).
#
# release-cli's attach job is the last writer: it expects a caller that attaches
# its .crate to create the release with `gh release create --draft` and pass
# `crate: true`, so the release stays a draft until core has verified every
# asset and only then becomes public/latest. A caller that publishes its own
# release re-opens the window this change closes.
#
# The publish job's own step is run against a stand-in `gh`, not only scanned:
# it must create a draft when no release exists, reuse the release on a re-run,
# and upload the packaged crate.
#
#   bash tests/scripts/test-release-is-created-as-a-draft.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORKFLOW="$REPO/.github/workflows/release.yml"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required; run 'chore tools'"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

SANDBOX="$(mktemp -d)"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM
mkdir -p "$SANDBOX/bin" "$SANDBOX/target/package"
: > "$SANDBOX/target/package/rust-fs-ext4-1.2.3.crate"

cat > "$SANDBOX/bin/gh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$GH_LOG"
case "$1 $2" in
    "release view") exit "${GH_VIEW_STATUS:-0}" ;;
    "release edit"|"release create"|"release upload") exit 0 ;;
    *) echo "stand-in gh: unknown command: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$SANDBOX/bin/gh"

python3 - "$WORKFLOW" "$SANDBOX" <<'PY' || fail "release.yml does not create its release as a draft with its crate"
import os, sys, yaml

workflow, out = sys.argv[1:]
doc = yaml.safe_load(open(workflow)) or {}
jobs = doc.get("jobs") or {}

def need(condition, message):
    if not condition:
        sys.exit(message)

cli = jobs.get("cli") or {}
with_inputs = cli.get("with") or {}
need(with_inputs.get("crate") is True,
     "release jobs.cli must pass `crate: true`: release-cli must refuse to publish without the .crate")

publish = jobs.get("publish") or {}
perms = publish.get("permissions") or {}
need(perms.get("contents") == "write",
     "release jobs.publish must hold `contents: write` to create the draft and upload the .crate")

steps = publish.get("steps") or []
attest = [i for i, s in enumerate(steps)
          if str(s.get("uses", "")).startswith("actions/attest-build-provenance@")]
creates = [i for i, s in enumerate(steps)
           if "gh release create" in str(s.get("run", ""))]
need(len(creates) == 1, f"release jobs.publish must have one step that creates the release, found {len(creates)}")
need(attest and min(attest) < creates[0],
     "release jobs.publish must attest the crate before attaching it to the release")
run = steps[creates[0]]["run"]
need("--draft" in run,
     "release jobs.publish must create the GitHub release with `--draft`")
need("gh release upload" in run and "target/package/*.crate" in run,
     "release jobs.publish must upload `target/package/*.crate` to the release")

open(os.path.join(out, "step.sh"), "w").write(run)
PY

run_step() {
    local status expected="$1" log="$2"
    : > "$log"
    (
        cd "$SANDBOX" &&
        PATH="$SANDBOX/bin:$PATH" \
        GH_LOG="$log" \
        GH_VIEW_STATUS="$expected" \
        GH_TOKEN=stand-in \
        GH_REPO=antimatter-studios/rust-fs-ext4 \
        GITHUB_REF_NAME=v1.2.3 \
        GITHUB_REPOSITORY=antimatter-studios/rust-fs-ext4 \
        RUNNER_TEMP="$SANDBOX" \
        bash --noprofile --norc -eo pipefail "$SANDBOX/step.sh"
    ) > "$SANDBOX/step.log" 2>&1
    status=$?
    [ "$status" -eq 0 ] || fail "the publish release step failed (status $status):"$'\n'"$(cat "$SANDBOX/step.log")"
}

run_step 1 "$SANDBOX/fresh.log"
grep -qE '^release create v1\.2\.3 .*--draft( |$)' "$SANDBOX/fresh.log" ||
    fail "a fresh release was not created with --draft:"$'\n'"$(cat "$SANDBOX/fresh.log")"
grep -qE '^release upload v1\.2\.3 target/package/rust-fs-ext4-1\.2\.3\.crate --clobber$' "$SANDBOX/fresh.log" ||
    fail "the packaged .crate was not uploaded to the release:"$'\n'"$(cat "$SANDBOX/fresh.log")"

run_step 0 "$SANDBOX/existing.log"
! grep -q '^release create ' "$SANDBOX/existing.log" ||
    fail "an existing release was created a second time:"$'\n'"$(cat "$SANDBOX/existing.log")"
grep -q '^release edit v1\.2\.3 ' "$SANDBOX/existing.log" ||
    fail "an existing release was not updated in place:"$'\n'"$(cat "$SANDBOX/existing.log")"
grep -qE '^release upload v1\.2\.3 target/package/rust-fs-ext4-1\.2\.3\.crate --clobber$' "$SANDBOX/existing.log" ||
    fail "the packaged .crate was not uploaded on a re-run:"$'\n'"$(cat "$SANDBOX/existing.log")"

echo "PASS  the release is created as a draft, the crate uploaded, and release-cli publishes it last"
