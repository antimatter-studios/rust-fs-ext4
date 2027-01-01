#!/usr/bin/env bash
# Like core's guard, fail when a CI check has no corresponding prove task.
set -euo pipefail
cd "$(dirname "$0")/../.."
python3 - <<'PY'
from copy import deepcopy
from pathlib import Path
import re
import shlex
import sys

try:
    import yaml
except ImportError:
    sys.exit("prove coverage needs PyYAML (install python3-yaml or pyyaml)")

tasks = yaml.safe_load(Path("chores.yml").read_text())["tasks"]
jobs = yaml.safe_load(Path(".github/workflows/ci.yml").read_text())["jobs"]
runner = "bash ../rust-fs-core/scripts/prove.sh "
chore = re.compile(r"chore ([\w:-]+)")
# These commands only provision the CI runner. The workflow supplies the package wrapper.
package_setup = 'bash ../rust-fs-core/scripts/ci-ensure-packages.sh --via "$CI_APT_WRAPPER"'
setup = {
    "chore siblings",
    f"{package_setup} build-essential",
    f"python3 -c 'import yaml' 2>/dev/null || {package_setup} python3-yaml",
    "scripts/ci-install-rust.sh",
    "scripts/ci-install-rust.sh --component rustfmt --component clippy",
    "scripts/ci-install-rust.sh --target wasm32-unknown-unknown",
    "scripts/ci-install-rust.sh --rustup-only",
    "../fs-linux-test-harness/scripts/ci-setup-linux.sh",
}
ci_only = {
    ("run-pipeline", "decide"),  # Classify the GitHub event's draft state and label.
    ("changes", "plan"),  # The planner itself is tested by check:ci-plan.
    ("changes", "c"),  # Classify the GitHub event's change.
    ("unit", "No fixtures are present"),  # Clean stale runner fixtures and assert isolation.
    ("test", "Make the runner's own e2fsprogs unusable"),  # Poison system binaries on CI only.
    ("ci-ok", "Every job ran and succeeded"),  # Aggregate GitHub job results.
    ("semver", "pin"),  # Read the pinned toolchain for the Rust install step (#676).
    ("semver", "pr-title"),  # Translate the GitHub event's title into the env input semver-check.sh takes (#452).
    ("semver", "The newest tag is the semver baseline version"),  # Write the release tag into the checkout so cargo-semver-checks has a baseline above the 0.0.0 placeholder.
    # A job that installs no chore checks core out itself, for the package
    # guard; a prove run gets it through `chore siblings`.
    ("are-dependency-updated", "clone rust-fs-core sibling"),
    ("provenance", "clone rust-fs-core sibling"),
    # Fixtures travel between CI jobs as one sparse tarball (#733); a local
    # run builds them in place with `chore fixtures`, which prove runs.
    ("fixtures", "Pack fixtures with their sparse extents"),
    # The key only selects the cache entry, which a local run has no use for,
    # and the stamp only marks a restored set as newer than its recipe.
    ("fixtures", "key"),
    ("fixtures", "Stamp the restored images newer than their recipe"),
    ("test", "Unpack sparse fixtures"),
    ("test-arm64", "Unpack sparse fixtures"),
}
# The memory probe (btrfs#855) is not a check: it samples the job's own
# cgroup before and after the checks, so it has nothing prove could compare
# it with, and a developer's host has no job cgroup to sample at all.
memory = {"Sample the memory the job holds", "Memory the job held"}
verdict = "scripts/test-verdict.sh unit oracle kernel lwext4 suite cli"


def platform(job, jobs):
    needs = job.get("needs", [])
    needs = [needs] if isinstance(needs, str) else needs
    # The run-pipeline decision picks no runner, so it says nothing here.
    needs = [need for need in needs if need != "run-pipeline"]
    labels = [str(job.get("runs-on", ""))]
    for gate in needs:
        if gate == "changes-gate" and len(needs) > 1:
            continue
        if gate.endswith("-gate"):
            for step in jobs[gate].get("steps", []):
                picked = re.fullmatch(r"runner-gate pick (\S+)", step.get("run", "").strip())
                if picked:
                    labels.append(picked[1])
    for label in labels:
        if label.startswith(("linux-", "ubuntu-")):
            return "linux"
        if label.startswith(("macos-", "windows-")):
            return label.split("-")[0]
    return None


def task_commands(tasks, name, path=()):
    if name in path or name not in tasks:
        raise ValueError(f"unknown or recursive task {name}")
    # On a Linux runner the public test task selects test:native.
    if name == "test":
        # Keep the platform mapping tied to the dispatcher's native call.
        commands = tasks[name]["cmds"]
        if len(commands) != 1 or commands[0].strip().splitlines()[-1] != '"{{.CHORE_EXE}}" test:native':
            raise ValueError("the Linux test dispatch changed; update the prove guard")
        return task_commands(tasks, "test:native", (*path, name))
    commands = set()
    for cmd in tasks[name]["cmds"]:
        if isinstance(cmd, dict) and "task" in cmd:
            commands.update(task_commands(tasks, cmd["task"], (*path, name)))
        else:
            commands.add((cmd["cmd"] if isinstance(cmd, dict) else cmd).strip())
    return commands


def coverage(jobs, tasks):
    calls = [cmd for cmd in tasks["prove"]["cmds"] if isinstance(cmd, str) and cmd.startswith(runner)]
    if len(calls) != 1:
        return ["prove must call the shared runner once"]
    args = iter(shlex.split(calls[0][len(runner):]))
    excluded, tiers = set(), []
    for arg in args:
        if arg == "--not-covered":
            name = next(args, None)
            if not name or tiers:
                return ["prove must name its exclusions before its tiers"]
            excluded.add(name)
        else:
            tiers.append(arg)

    local = set().union(*(task_commands(tasks, tier) for tier in tiers))
    shell_suite = any("for t in tests/scripts/*.sh" in cmd for cmd in local)
    gaps = []
    for name, job in jobs.items():
        steps = job.get("steps", [])
        if name.endswith("-gate") and len(steps) == 1 and re.fullmatch(
            r"runner-gate pick \S+", steps[0].get("run", "").strip()
        ):
            continue
        where = platform(job, jobs)
        if where is None:
            gaps.append(f"job {name}: cannot tell which platform it runs on")
            continue
        if where != "linux":
            if name not in excluded:
                gaps.append(f"job {name}: list it as --not-covered")
            continue
        checked = 0
        for step in steps:
            run = step.get("run", "").strip()
            if not run or run in setup or step.get("name") in memory or (name, step.get("id", step.get("name"))) in ci_only:
                continue
            checked += 1
            call = chore.fullmatch(run)
            if call:
                missing = task_commands(tasks, call[1]) - local - {verdict}
                if missing:
                    gaps.append(f"job {name}: prove does not cover chore {call[1]}: {sorted(missing)}")
            elif run not in local:
                script = re.fullmatch(r"bash (tests/scripts/test-[\w-]+\.sh)", run)
                if not (shell_suite and script and Path(script[1]).is_file()):
                    gaps.append(f"job {name}: no task of prove runs: {run}")
        if not checked and name not in {"ci-ok", "run-pipeline"}:
            gaps.append(f"job {name}: no Linux check is mapped to prove")
    return gaps


def verify(jobs, expected):
    gaps = coverage(jobs, tasks)
    if expected and any(expected in gap for gap in gaps):
        return
    if expected:
        sys.exit(f"guard did not report {expected!r}; got {gaps}")
    if gaps:
        sys.exit("\n".join(gaps))


verify(jobs, None)
probe = deepcopy(jobs)
probe["extra"] = {"runs-on": "ubuntu-latest", "steps": [{"run": "cargo run --example extra"}]}
verify(probe, "job extra: no task of prove runs: cargo run --example extra")
probe["extra"]["runs-on"] = "macos-latest"
verify(probe, "job extra: list it as --not-covered")
prove = tasks["prove"]["cmds"]
prove[-1] = prove[-1].replace(" test:kernel-saves ", " ")
verify(jobs, "job test: prove does not cover chore test:")
print("prove covers the Linux CI checks")
PY
