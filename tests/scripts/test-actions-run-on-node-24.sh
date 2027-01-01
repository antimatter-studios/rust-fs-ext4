#!/usr/bin/env bash
# No workflow or composite action runs an action that targets Node.js 20.
#
# GitHub has deprecated Node.js 20. An action whose action.yml says
# `using: node20` works only while the runner forces it onto Node.js 24, and
# every job that runs one ends with a deprecation annotation (#791).
#
# The version an action targets is in its own repository, and this guard reads
# no network, so the answer is the table below: for each action used here, the
# first release whose action.yml says `node24`, or `composite` for one that
# has no Node.js runtime of its own. An action the table does not name FAILS:
# read its action.yml, then add its row.
#
# A pin to a commit is judged by the version comment beside it, and fails
# without one. A tag such as v5 is the newest release of that major.
#
# WHAT THIS CANNOT SEE: the steps inside another repository's composite action
# or reusable workflow. Those are that repository's to keep current.
#
# Parsed as YAML, not scanned by line: a `run: |` block can hold text that
# looks like a `uses:` key.
#
#   bash tests/scripts/test-actions-run-on-node-24.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required; run 'chore tools'"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

# Every violation in the tree's .github, one per line; nothing when clean.
scan() {
    python3 - "$1" <<'PY'
import re, sys
from pathlib import Path

import yaml

COMPOSITE = None
# The first release on Node.js 24, read from each action.yml on 2026-12-23.
NODE24_SINCE = {
    "actions/attest-build-provenance": COMPOSITE,
    "actions/cache": (5, 0, 0),
    "actions/checkout": (5, 0, 0),
    "actions/deploy-pages": (5, 0, 0),
    "actions/download-artifact": (7, 0, 0),
    "actions/jekyll-build-pages": COMPOSITE,  # docker action, no Node.js runtime
    "actions/setup-node": (5, 0, 0),
    "actions/upload-artifact": (6, 0, 0),
    "actions/upload-pages-artifact": COMPOSITE,
    "antimatter-studios/agent-skills": COMPOSITE,
    "antimatter-studios/fs-linux-test-harness": COMPOSITE,
    "antimatter-studios/rust-fs-core": COMPOSITE,
    "dtolnay/rust-toolchain": COMPOSITE,
    "rust-lang/crates-io-auth-action": (1, 0, 4),
    "taiki-e/install-action": COMPOSITE,
}
VERSION = re.compile(r"v(\d+)(?:\.(\d+))?(?:\.(\d+))?$")

def problem(uses, text):
    """Why this reference is refused, or None."""
    if uses.startswith(("./", "docker://")):
        return None                     # scanned as a file; no Node.js at all
    path, _, ref = uses.partition("@")
    action = "/".join(path.split("/")[:2])
    if action not in NODE24_SINCE:
        return "is not in this guard's table: read its action.yml and add it"
    since = NODE24_SINCE[action]
    if since is COMPOSITE:
        return None
    version = ref
    if re.fullmatch(r"[0-9a-f]{40}", ref):
        # The YAML parser drops comments, so the raw text answers this one.
        named = set(re.findall(re.escape(uses) + r"[\"']?[ \t]+#[ \t]*(v[\d.]*\d)", text))
        pins = len(re.findall(r"uses:[ \t]*[\"']?" + re.escape(uses), text))
        commented = len(re.findall(re.escape(uses) + r"[\"']?[ \t]+#[ \t]*v\d", text))
        if len(named) != 1 or commented != pins:
            return "is pinned to a commit with no one version named beside it"
        version = named.pop()
    match = VERSION.match(version)
    if not match:
        return f"names no version, so its Node.js is unknown ({version or 'no ref'})"
    # A part the tag leaves out is the newest there is.
    have = tuple(float("inf") if part is None else int(part) for part in match.groups())
    if have < since:
        first = ".".join(map(str, since))
        return f"targets a deprecated Node.js: v{first} is the first on Node.js 24"
    return None

root = Path(sys.argv[1])
files = sorted(p for p in (root / ".github").rglob("*") if p.suffix in (".yml", ".yaml"))
seen = 0
for path in files:
    text = path.read_text()
    doc = yaml.safe_load(text)
    if not isinstance(doc, dict):
        continue
    where = path.relative_to(root)
    runs = doc.get("runs") or {}
    using = str(runs.get("using", ""))
    if using.startswith("node") and using != "node24":
        print(f"{where}: runs on {using}")
    jobs = list((doc.get("jobs") or {}).values())
    refs = [job["uses"] for job in jobs if "uses" in job]
    for holder in jobs + [runs]:
        refs += [step["uses"] for step in holder.get("steps") or [] if step.get("uses")]
    seen += len(refs)
    for uses in sorted(set(refs)):
        why = problem(uses, text)
        if why:
            print(f"{where}: {uses} (used {refs.count(uses)}x) {why}")
if not seen:
    print("no `uses:` found under .github: nothing was checked")
PY
}

SANDBOX="$(mktemp -d)"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

# --- 1. The scan refuses what it exists to refuse. ------------------------
mkdir -p "$SANDBOX"/{bad,good}/.github/{workflows,actions/local} "$SANDBOX/empty/.github"
cat > "$SANDBOX/bad/.github/workflows/w.yaml" <<'EOF'
jobs:
  build:
    steps:
      - uses: actions/checkout@v4
      - uses: actions/checkout@v4
      - uses: actions/upload-artifact@v5
      - uses: actions/download-artifact@v6.0.0
      - uses: actions/setup-node@main
      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830 # v4.3.0
      - uses: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09
      - uses: never/seen@v9
EOF
cat > "$SANDBOX/bad/.github/actions/local/action.yml" <<'EOF'
runs:
  using: composite
  steps:
    - uses: actions/cache/restore@v4
EOF
mkdir "$SANDBOX/bad/.github/actions/js"
printf 'runs:\n  using: node20\n  main: index.js\n' > "$SANDBOX/bad/.github/actions/js/action.yml"
cat > "$SANDBOX/good/.github/workflows/w.yml" <<'EOF'
jobs:
  call:
    uses: antimatter-studios/rust-fs-core/.github/workflows/branch-reap.yml@main
  build:
    steps:
      - uses: actions/checkout@v5
      - uses: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09 # v5.1.0
      - uses: actions/upload-artifact@v6.0.0
      - uses: actions/cache/save@v10
      - uses: ./.github/actions/local
      - uses: dtolnay/rust-toolchain@stable
      - run: |
          - uses: actions/checkout@v4
EOF

found="$(scan "$SANDBOX/bad")" || fail "the scan itself failed"
expect=(
    "w.yaml: actions/checkout@v4 (used 2x) targets a deprecated Node.js"
    "w.yaml: actions/upload-artifact@v5 (used 1x) targets a deprecated Node.js"
    "w.yaml: actions/download-artifact@v6.0.0 (used 1x) targets a deprecated Node.js"
    "w.yaml: actions/setup-node@main (used 1x) names no version"
    "w.yaml: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830 (used 1x) targets a deprecated Node.js"
    "w.yaml: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09 (used 1x) is pinned to a commit with no one version"
    "w.yaml: never/seen@v9 (used 1x) is not in this guard's table"
    "local/action.yml: actions/cache/restore@v4 (used 1x) targets a deprecated Node.js"
    "js/action.yml: runs on node20"
)
for e in "${expect[@]}"; do
    grep -qF "$e" <<<"$found" || fail "the scan missed '$e':"$'\n'"$found"
done
count="$(grep -c . <<<"$found")"
[[ "$count" -eq ${#expect[@]} ]] ||
    fail "the scan found $count problems, expected ${#expect[@]}:"$'\n'"$found"

found="$(scan "$SANDBOX/good")" || fail "the scan itself failed"
[[ -z "$found" ]] || fail "the scan refused actions on Node.js 24:"$'\n'"$found"

found="$(scan "$SANDBOX/empty")" || fail "the scan itself failed"
[[ "$found" == *"nothing was checked"* ]] || fail "the scan passed a tree with nothing in it"

# --- 2. This repository's workflows and composite actions. ----------------
found="$(scan "$REPO")" || fail "the scan itself failed"
if [[ -n "$found" ]]; then
    echo "FAIL  .github runs an action that is not known to be on Node.js 24:" >&2
    printf '%s\n' "$found" >&2
    exit 1
fi

echo "PASS  every action under .github runs on Node.js 24"
