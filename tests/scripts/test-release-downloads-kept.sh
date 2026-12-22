#!/usr/bin/env bash
# CI's release downloads survive GitHub's release storage being down (#779).
#
# Every release asset is served by one host, which answered HTTP 504 for
# minutes on 2026-11-09, longer than any retry here spans. So a download that
# passed its checksum is kept in actions/cache, and used after the copy passes
# that checksum again.
#
# This runs what each job runs, in a stand-in workspace: the jq step's own
# script from ci.yml, and scripts/wasm-tools.sh. `curl` is a stub that serves
# files from a directory or answers 504. The cache is the job's own cache
# step: the paths it names are carried from one run's workspace to the next,
# and nothing else is.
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

JQ_SHA = "7451fbbf37feffb9bf262bd97c54f0da558c63f0748e64152dd87b0a07b6d6ab"
REPO = Path.cwd()
jobs = yaml.safe_load(Path(".github/workflows/ci.yml").read_text())["jobs"]
lock = Path("Cargo.lock").read_text()
WASM = re.search(r'name = "wasm-bindgen"\nversion = "([^"]+)"', lock)[1]
problems = []


def executable(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


# A tool that only knows its version, and the archive the wasm one ships in.
jq = b"#!/bin/sh\necho jq-1.7.1\n"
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
    "jq-windows-amd64.exe": jq,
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
        self.windows = job.startswith("cli-windows")
        self.checkout = self.root / ("rust-fs-ext4" if self.windows else "")
        shutil.copytree(REPO / "scripts", self.checkout / "scripts")
        shutil.copy(REPO / "Cargo.lock", self.checkout)
        # The stand-in jq has its own checksum, so the pin is swapped for it.
        for script in (self.checkout / "scripts").glob("*.sh"):
            script.write_text(script.read_text().replace(JQ_SHA, sha(jq)))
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
        if self.windows:
            step = jq_step(self.job)
            if step.get("shell", "bash") != "bash":
                return False, f"its jq step runs in {step['shell']}, straight from the host"
            script = step["run"].replace(JQ_SHA, sha(jq))
        else:
            script = "bash scripts/wasm-tools.sh"
        done = subprocess.run(
            ["bash", "-e", "-o", "pipefail", "-c", script],
            cwd=self.checkout, env={**self.env, "HOST": host},
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        said = (done.stdout.strip().splitlines() or ["it said nothing"])[-1]
        return done.returncode == 0 and self.installed(), said

    def installed(self):
        if not self.windows:
            return (self.tools / "bin/wasm-bindgen-test-runner").is_file()
        listed = self.root / "github-path"
        return listed.is_file() and any(
            (Path(line) / "jq.exe").is_file() for line in listed.read_text().split("\n") if line
        )

    def kept(self):
        return [
            file for path in cached_paths(self.job)
            for file in (self.root / path).rglob("*") if file.is_file()
        ]


def jq_step(job):
    return next(s for s in jobs[job]["steps"] if str(s.get("name", "")).startswith("jq,"))


def cached_paths(job):
    """What the job's cache of kept downloads carries, relative to the workspace."""
    steps = jobs[job]["steps"]
    tool = next(
        i for i, s in enumerate(steps)
        if s.get("run") == "chore tools:wasm" or str(s.get("name", "")).startswith("jq,")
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


with tempfile.TemporaryDirectory(prefix="kept.", dir=os.environ.get("TMPDIR")) as top:
    for job in ("wasm", "cli-windows-x86_64", "cli-windows-arm64"):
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

if problems:
    sys.exit("\n".join(f"FAIL  {problem}" for problem in problems))
print("ok a verified release download is kept, and stands in when the host is down")
PYTEST
