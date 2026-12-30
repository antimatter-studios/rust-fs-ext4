#!/usr/bin/env bash
# CI's release downloads survive GitHub's release storage being down (#779),
# and the Windows CLI jobs use rust-fs-core's shared install-jq action
# (rust-fs-core#660, #687).
#
# Every release asset is served by one host, which answered HTTP 504 for
# minutes on 2026-11-09, longer than any retry here spans. So a download that
# passed its checksum is kept in actions/cache, and used after the copy passes
# that checksum again.
#
# This runs scripts/wasm-tools.sh in a stand-in workspace. `curl` is a stub
# that serves files from a directory or answers 504. The cache is the job's
# own cache step: the paths it names are carried from one run's workspace to
# the next, and nothing else is.
#
# The Windows CLI jobs no longer carry a local jq helper: both call the shared
# install-jq action at @latest, which resolves the newest jq, verifies it
# against the release's checksums, and keeps a verified copy. Its own test in
# rust-fs-core holds that behaviour; this guard holds the consumer side:
#
#   - both Windows CLI jobs use the shared install-jq action at @latest, once;
#   - no job in ci.yml downloads jq by itself, runs a local helper, or keeps a
#     local jq cache;
#   - the repository keeps no scripts/ci-install-jq.sh helper.
#
# The check is proven on samples before it is trusted.
#
#   bash tests/scripts/test-release-downloads-kept.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

python3 - <<'PYTEST'
import hashlib
import io
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

import yaml

REPO = Path.cwd()
jobs = yaml.safe_load(Path(".github/workflows/ci.yml").read_text())["jobs"]
lock = Path("Cargo.lock").read_text()
WASM = re.search(r'name = "wasm-bindgen"\nversion = "([^"]+)"', lock)[1]
problems = []


def executable(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


# The archive the wasm tool ships in.
runner = f"#!/bin/sh\necho wasm-bindgen-test-runner {WASM}\n".encode()
package = f"wasm-bindgen-{WASM}-x86_64-unknown-linux-musl"
packed = io.BytesIO()
with tarfile.open(fileobj=packed, mode="w:gz") as tar:
    member = tarfile.TarInfo(f"{package}/wasm-bindgen-test-runner")
    member.size, member.mode = len(runner), 0o755
    tar.addfile(member, io.BytesIO(runner))
archive = packed.getvalue()


def sha(data):
    return hashlib.sha256(data).hexdigest()


released = {
    f"{package}.tar.gz": archive,
    f"{package}.tar.gz.sha256sum": f"{sha(archive)}  {package}.tar.gz\n".encode(),
}
CURL = """#!/usr/bin/env bash
out= url=
while [ $# -gt 0 ]; do
    case "$1" in
        -o | --output) out="$2"; shift ;;
        https://*) url="$1" ;;
    esac
    shift
done
if [ "$HOST" = down ] || [ ! -f "$SERVED/${url##*/}" ]; then
    echo "curl: (22) The requested URL returned error: 504" >&2
    exit 22
fi
cat "$SERVED/${url##*/}" >"${out:-/dev/stdout}"
"""


class Workspace:
    """One run of a job: a fresh checkout, and what its cache restored."""

    def __init__(self, top, job, restored=None):
        self.root = Path(tempfile.mkdtemp(dir=top))
        self.job = job
        shutil.copytree(REPO / "scripts", self.root / "scripts")
        shutil.copy(REPO / "Cargo.lock", self.root)
        self.tools = self.root / "installed"
        stubs = self.root / "stubs"
        executable(stubs / "curl", CURL)
        executable(stubs / "cargo", "#!/bin/sh\necho cargo 1.0.0\n")
        executable(stubs / "node", "#!/bin/sh\necho v22.0.0\n")
        executable(stubs / "rustup", "#!/bin/sh\necho wasm32-unknown-unknown\n")
        executable(stubs / "uname", '#!/bin/sh\n[ "$1" = -m ] && echo x86_64 || echo Linux\n')
        (self.root / "temp").mkdir()
        self.env = {
            "PATH": f"{stubs}:{self.tools}/bin:/usr/bin:/bin",
            "HOME": str(self.root / "home"),
            "TMPDIR": str(self.root / "temp"),
            "RUNNER_TEMP": str(self.root / "temp"),
            "GITHUB_PATH": str(self.root / "github-path"),
            "GITHUB_WORKSPACE": str(self.root),
            "CARGO_INSTALL_ROOT": str(self.tools),
            "FS_EXT4_WASM_PREBUILT": "1",
            "SERVED": str(self.root / "served"),
        }
        if restored:
            for path in cached_paths(job):
                if (restored.root / path).exists():
                    shutil.copytree(restored.root / path, self.root / path)

    def run(self, host, serve=released):
        served = self.root / "served"
        served.mkdir()
        for name, data in serve.items():
            (served / name).write_bytes(data)
        script = "bash scripts/wasm-tools.sh"
        done = subprocess.run(
            ["bash", "-e", "-o", "pipefail", "-c", script],
            cwd=self.root, env={**self.env, "HOST": host},
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        said = (done.stdout.strip().splitlines() or ["it said nothing"])[-1]
        return done.returncode == 0 and self.installed(), said

    def installed(self):
        return (self.tools / "bin/wasm-bindgen-test-runner").is_file()

    def kept(self):
        return [
            file for path in cached_paths(self.job)
            for file in (self.root / path).rglob("*") if file.is_file()
        ]


def cached_paths(job):
    """What the job's cache of kept downloads carries, relative to the workspace."""
    steps = jobs[job]["steps"]
    tool = next(
        i for i, s in enumerate(steps) if s.get("run") == "chore tools:wasm"
    )
    return [
        path for step in steps[:tool]
        if "cache" in str(step.get("uses", ""))
        for path in step["with"]["path"].split()
        if "kept" in path
    ]


def check(job, ok, what, said):
    if not ok:
        problems.append(f"{job}: {what}: {said}")


def swap(files, change):
    return {name: change(data) if not name.endswith("sum") else data for name, data in files.items()}


ACTION = "antimatter-studios/rust-fs-core/.github/actions/install-jq@"
JQ_JOBS = ("cli-windows-x86_64", "cli-windows-arm64")
DOWNLOAD = re.compile(
    r"(?i)(?:jqlang/jq|"
    r"(?:curl|wget|invoke-webrequest|start-bitstransfer|choco(?:latey)?\s+install)[^\n]*\bjq\b)")


def strings(node):
    if isinstance(node, str):
        yield node
    elif isinstance(node, dict):
        for value in node.values():
            yield from strings(value)
    elif isinstance(node, list):
        for value in node:
            yield from strings(value)


def downloads_jq(step):
    return bool(DOWNLOAD.search("\n".join(strings(step))))


def jq_problems(ci, root):
    bad = []
    ci_jobs = ci.get("jobs") or {}
    for name in JQ_JOBS:
        job = ci_jobs.get(name)
        if not job:
            bad.append(f"{name} is missing")
            continue
        uses = [str(s.get("uses", "")) for s in job.get("steps") or []
                if isinstance(s, dict)]
        if [u for u in uses if u.startswith(ACTION)] != [ACTION + "latest"]:
            bad.append(f"{name} does not use the shared install-jq@latest action once")
    for name, job in ci_jobs.items():
        for i, step in enumerate(job.get("steps") or [], 1):
            if not isinstance(step, dict):
                continue
            if "scripts/ci-install-jq.sh" in "\n".join(strings(step)):
                bad.append(f"{name} step {i} runs a local jq helper")
            if downloads_jq(step):
                bad.append(f"{name} step {i} downloads jq by itself")
            if str(step.get("uses", "")).startswith("actions/cache"):
                with_ = step.get("with") or {}
                if "jq" in str(with_.get("key", "")) or "jq" in str(with_.get("path", "")):
                    bad.append(f"{name} step {i} keeps its own jq cache")
    if (root / "scripts/ci-install-jq.sh").exists():
        bad.append("a local jq helper scripts/ci-install-jq.sh remains")
    return bad


# Controls: the jq check accepts the shared action, and refuses each way a job
# can still install jq itself or keep a local copy.
empty_root = Path("/nonexistent-rust-fs-ext4-root")


def sample(step=lambda name: {"uses": ACTION + "latest"}):
    return {"jobs": {name: {"steps": [step(name), {"run": "jq --version"}]}
                     for name in JQ_JOBS}}


def refused(ci, word):
    got = jq_problems(ci, empty_root)
    if not got or not any(word in p for p in got):
        raise SystemExit(f"FAIL  control: expected {word!r}, got {got}")


if jq_problems(sample(), empty_root):
    raise SystemExit(f"FAIL  control: the shared action was refused: {jq_problems(sample(), empty_root)}")
refused({"jobs": {k: v for k, v in sample()["jobs"].items() if k != JQ_JOBS[0]}},
        "cli-windows-x86_64 is missing")
refused(sample(lambda name: {"run": "true"} if name.endswith("arm64")
               else {"uses": ACTION + "latest"}),
        "cli-windows-arm64 does not use the shared install-jq@latest action once")
refused(sample(lambda name: {"uses": ACTION + "v0.8.0"}),
        "does not use the shared install-jq@latest action once")
duplicated = sample()
duplicated["jobs"][JQ_JOBS[0]]["steps"].append({"uses": ACTION + "latest"})
refused(duplicated, "does not use the shared install-jq@latest action once")
refused({"jobs": {**sample()["jobs"], "other": {"steps": [
    {"run": "curl -fLO https://github.com/jqlang/jq/releases/latest/download/jq-windows-amd64.exe"}]}}},
        "other step 1 downloads jq by itself")
refused({"jobs": {**sample()["jobs"], "other": {"steps": [
    {"run": "Invoke-WebRequest -Uri $url -OutFile jq.exe"}]}}},
        "other step 1 downloads jq by itself")
refused({"jobs": {**sample()["jobs"], "other": {"steps": [
    {"run": "scripts/ci-install-jq.sh tmp/kept-jq"}]}}},
        "other step 1 runs a local jq helper")
refused({"jobs": {**sample()["jobs"], "other": {"steps": [
    {"uses": "actions/cache@v6", "with": {
        "path": "rust-fs-ext4/tmp/kept-downloads/jq", "key": "kept-jq"}}]}}},
        "other step 1 keeps its own jq cache")
with tempfile.TemporaryDirectory() as tmp:
    (Path(tmp) / "scripts").mkdir()
    (Path(tmp) / "scripts/ci-install-jq.sh").write_text("#!/bin/sh\n")
    got = jq_problems(sample(), Path(tmp))
    if not any("a local jq helper" in p for p in got):
        raise SystemExit(f"FAIL  control: a local jq helper was accepted: {got}")


with tempfile.TemporaryDirectory(prefix="kept.", dir=os.environ.get("TMPDIR")) as top:
    for job in ("wasm",):
        check(job, cached_paths(job), "no cache step carries a kept download", "nothing is kept")

        first = Workspace(top, job)
        ok, said = first.run("up")
        check(job, ok, "a healthy download did not install", said)
        check(job, first.kept(), "a verified download was not kept", said)

        ok, said = Workspace(top, job, first).run("down")
        check(job, ok, "the host is down and a copy is kept, yet it failed", said)

        # The same name and size, other bytes: only the checksum can tell.
        damaged = Workspace(top, job, first)
        largest = max(damaged.kept(), key=lambda f: f.stat().st_size, default=None)
        if largest:
            data = bytearray(largest.read_bytes())
            data[-1] ^= 0xFF
            largest.write_bytes(data)
        again = Workspace(top, job, damaged)
        ok, said = damaged.run("down")
        check(job, not ok and not damaged.installed(), "a corrupt kept copy was used", said)
        ok, said = again.run("up")
        check(job, ok, "a corrupt kept copy stopped a healthy download", said)
        ok, said = Workspace(top, job, again).run("down")
        check(job, ok, "a corrupt kept copy was not replaced", said)

        empty = Workspace(top, job)
        ok, said = empty.run("down")
        check(job, not ok and not empty.installed(), "no download and no copy, yet it passed", said)

        wrong = Workspace(top, job)
        ok, said = wrong.run("up", swap(released, lambda data: data + b"\n"))
        check(job, not ok and not wrong.installed(), "a download that fails its checksum was used", said)
        check(job, not wrong.kept(), "a download that fails its checksum was kept", said)

bad = jq_problems({"jobs": jobs}, REPO)
if bad:
    for b in bad:
        problems.append(b)

if problems:
    sys.exit("\n".join(f"FAIL  {problem}" for problem in problems))
print("ok a verified release download is kept, and stands in when the host is down")
PYTEST
