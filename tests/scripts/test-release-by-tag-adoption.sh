#!/usr/bin/env bash
# This repository releases every feat:/fix: merge by tagging its squash commit
# with the next vX.Y.Z and starting release.yml for that tag (rust-fs-core#452,
# #618). There are no release commits: the tag is the version, release.yml
# writes it into the CI checkout only, the release notes are the tagged pull
# request's changelog.d/ fragment, and Cargo.toml holds a placeholder.
#
#   bash tests/scripts/test-release-by-tag-adoption.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required; run 'chore tools'"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

python3 - "$REPO" <<'PY' || fail "the release-by-tag adoption is incomplete"
import pathlib, re, sys, yaml

root = pathlib.Path(sys.argv[1])


def need(condition, message):
    if not condition:
        sys.exit(message)


def load(rel):
    path = root / rel
    need(path.is_file(), f"{rel} is missing")
    return yaml.safe_load(path.read_text()) or {}


def steps(job):
    return job.get("steps") or []


def commands(step):
    return [l.strip() for l in str(step.get("run", "")).splitlines()
            if l.strip() and not l.strip().startswith("#")]


# --- release-on-merge --------------------------------------------------------
merge = load(".github/workflows/release-on-merge.yml")
need("on" in merge or True in merge, "release-on-merge.yml has no triggers")
on = merge.get("on", merge.get(True)) or {}
push = on.get("push") or {}
need("main" in (push.get("branches") or []),
     "release-on-merge must run on a push to main")
jobs = merge.get("jobs") or {}
tag_jobs = [n for n, j in jobs.items()
            if any("release-tag.sh" in c for s in steps(j) for c in commands(s))]
need(len(tag_jobs) == 1,
     f"release-on-merge must have one job that runs release-tag.sh, found {tag_jobs}")
tag_job = jobs[tag_jobs[0]]
perms = tag_job.get("permissions") or {}
need(perms.get("contents") == "write",
     "release-on-merge's tag job needs contents: write to push the tag")
need(perms.get("actions") == "write",
     "release-on-merge's tag job needs actions: write to start release.yml")
checkouts = [s for s in steps(tag_job)
             if str(s.get("uses", "")).startswith("actions/checkout")]
need(checkouts, "release-on-merge's tag job checks nothing out")
need((checkouts[0].get("with") or {}).get("fetch-depth") == 0,
     "release-on-merge must fetch the full history and tags (fetch-depth: 0)")
text = "\n".join(str(s.get("run", "")) for s in steps(tag_job))
need("release-tag.sh" in text and "$GITHUB_SHA" in text,
     "release-on-merge must run release-tag.sh for $GITHUB_SHA")
need("changelog-gather.sh" not in text and "features-gather.sh" not in text,
     "release-on-merge must not gather changelog or feature fragments")

# --- release.yml -------------------------------------------------------------
release = load(".github/workflows/release.yml")
ron = release.get("on", release.get(True)) or {}
need("workflow_dispatch" in ron,
     "release.yml must declare workflow_dispatch so a tag can start it")
need("tags" in (ron.get("push") or {}),
     "release.yml must still run on a version tag push")
jobs = release.get("jobs") or {}

verify = jobs.get("verify-tag") or {}
need(verify, "release.yml must keep a verify-tag job")
verify_text = "\n".join(c for s in steps(verify) for c in commands(s))
need("refs/tags/" in verify_text and "vX.Y.Z" in verify_text,
     "release.yml jobs.verify-tag must refuse a ref that is not a vX.Y.Z tag")
need("does not match Cargo.toml version" not in verify_text,
     "release.yml jobs.verify-tag must stop comparing the tag with Cargo.toml")

publish = jobs.get("publish") or {}
need(publish, "release.yml must keep a publish job")
psteps = steps(publish)
publish_text = "\n".join(c for s in psteps for c in commands(s))
need("release-set-version.sh" in publish_text and "$GITHUB_REF_NAME" in publish_text,
     "release.yml jobs.publish must write the tag version into its checkout with release-set-version.sh")
need("release-notes.sh" in publish_text,
     "release.yml jobs.publish must take the notes from release-notes.sh")
need("changelog-notes@" not in str(publish),
     "release.yml jobs.publish must not read a CHANGELOG section")
need("changelog-gather.sh" not in publish_text and "features-gather.sh" not in publish_text,
     "release.yml jobs.publish must not gather changelog or feature fragments")
need("cargo package" in publish_text and "--allow-dirty" in publish_text,
     "release.yml jobs.publish must package with --allow-dirty after setting the version")
need("cargo publish" in publish_text and re.search(r"cargo publish[^\n]*--allow-dirty", publish_text),
     "release.yml jobs.publish must publish with --allow-dirty after setting the version")
depth = (psteps[0].get("with") or {}).get("fetch-depth", 1)
need(depth == 0 or depth >= 2,
     "release.yml jobs.publish must fetch the tag's parent for release-notes.sh")

# release-set-version runs before anything reads Cargo.toml's version.
publish_commands = [c for s in psteps for c in commands(s)]
set_version_at = next((i for i, c in enumerate(publish_commands)
                       if "release-set-version.sh" in c), None)
first_version_read = next((i for i, c in enumerate(publish_commands)
                           if "crates-io-published.sh" in c or "cargo package" in c
                           or "crate-is-on-crates-io.sh" in c), None)
need(set_version_at is not None and first_version_read is not None and
     set_version_at < first_version_read,
     "release.yml jobs.publish must run release-set-version.sh before the version is read")
need("changelog-publish.sh" not in publish_text and "features-publish.sh" not in publish_text,
     "release.yml jobs.publish must leave generated page publication to the pages workflow")

# --- pages: the generated changelog and features page are published ---------
pages = load(".github/workflows/pages.yml")
page_jobs = pages.get("jobs") or {}
need(page_jobs, "pages.yml must have jobs that build and deploy the published pages")
pages_text = "\n".join(c for job in page_jobs.values()
                       for s in steps(job) for c in commands(s))
need("changelog-publish.sh" in pages_text and "RELEASE_REF" in pages_text,
     "pages.yml must generate the changelog with changelog-publish.sh for the release tag")
need("features-publish.sh" in pages_text and "RELEASE_REF" in pages_text,
     "pages.yml must generate the features page with features-publish.sh for the release tag")
need("changelog-gather.sh" not in pages_text and "features-gather.sh" not in pages_text,
     "pages.yml must publish tag-versioned pages without gathering fragments")
pon = pages.get("on", pages.get(True)) or {}
runs = pon.get("workflow_run") or {}
page_triggers = runs.get("workflows") or []
need("release" in page_triggers and "completed" in (runs.get("types") or []),
     "pages.yml must run when the release workflow completes")
need(not any(str(j.get("uses", "")) == "./.github/workflows/pages.yml"
             for j in jobs.values()),
     "release.yml should not hold pages write grants; pages.yml owns the deploy")
readme = (root / "README.md").read_text()
need("https://antimatter-studios.github.io/rust-fs-ext4/features.html" in readme and
     "https://antimatter-studios.github.io/rust-fs-ext4/changelog.html" in readme,
     "README.md must link the published features page and changelog")

cli = jobs.get("cli") or {}
need((cli.get("with") or {}).get("version-from-tag") is True,
     "release.yml jobs.cli must pass version-from-tag: true to release-cli.yml")

# --- ci.yml semver takes the bump from the title ----------------------------
ci = load(".github/workflows/ci.yml")
semver = (ci.get("jobs") or {}).get("semver") or {}
need(semver, "ci.yml must keep a semver job")
ssteps = steps(semver)
checkout = next((s for s in ssteps
                 if str(s.get("uses", "")).startswith("actions/checkout")), None)
need(checkout is not None, "ci.yml jobs.semver checks nothing out")
need((checkout.get("with") or {}).get("fetch-depth") == 0,
     "ci.yml jobs.semver must fetch the tags (fetch-depth: 0) for release-version.sh")
semver_text = "\n".join(str(s) for s in ssteps)
need("SEMVER_CHECK_PR_TITLE" in semver_text,
     "ci.yml jobs.semver must set SEMVER_CHECK_PR_TITLE for semver-check.sh")
need("git log -1 --format=%s" in semver_text,
     "ci.yml jobs.semver must take the title from the head commit when there is no pull request")

# --- the placeholder and the frozen changelog -------------------------------
manifest = (root / "Cargo.toml").read_text()
need(re.search(r'(?m)^version = "0\.0\.0"$', manifest),
     "Cargo.toml must hold the 0.0.0 placeholder: the tag is the version")
changelog = (root / "CHANGELOG.md").read_text()
need("frozen" in changelog.lower() and "tag" in changelog.lower(),
     "CHANGELOG.md must point to published tag-versioned releases and say it is frozen")

print("PASS  releases are versioned by tags, written in CI, and noted from the tagged fragment")
PY
