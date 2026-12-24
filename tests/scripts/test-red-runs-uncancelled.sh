#!/usr/bin/env bash
# A pull request's red run is never cancelled by the push that adds its fix.
#
# A pull request opens holding only its failing test, with a title that starts
# "red:", and the CI run of that commit is the red evidence. The fix is pushed
# to the same branch after the title loses "red:". ci.yml cancels a pull
# request's run when a newer push arrives, so without an exception the fix push
# would cancel the red run, often before it has failed, and the evidence would
# be gone. This holds the exception: while the title starts "red:" the run gets
# a concurrency group of its own commit and is never cancelled, and every other
# pull request run still cancels the one it supersedes.
#
# Keyed by the commit, not only by the pull request: GitHub keeps one pending
# run per group even with cancelling off, so a second push to a red: pull
# request sharing the first one's group would replace a red run still waiting
# for a runner. A label event starts a second run of the same commit, so two
# runs of one red: commit must not share a group either.
#
# A DRAFT'S RUN THAT DOES NO WORK HARMS NOTHING (#789). The run-pipeline gate
# holds back a draft without the label `run-pipeline:true`. GitHub may create
# that run after the one started by marking the pull request ready, so it must
# share no group with a run that does the work: in one group it would cancel
# it, or replace it while it waits. And the required check, ci-ok, must FAIL
# there and say why: GitHub reads a skipped required check as passing. ci-ok's
# condition is evaluated and its verdict step is run, for a draft and for a
# ready pull request.
#
# The concurrency expressions are evaluated here as GitHub evaluates them
# (startsWith ignores case; && and || return an operand; null reads as '';
# format fills {0}, {1} ...),
# for each event the workflow runs on, so a reworded expression is judged by
# what it does, not by how it reads.
#
#   bash tests/scripts/test-red-runs-uncancelled.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

python3 - "$REPO/.github/workflows/ci.yml" <<'PY' || exit 1
import json, os, re, subprocess, sys, yaml

workflow = yaml.safe_load(open(sys.argv[1])) or {}
conc = workflow.get("concurrency")
if not isinstance(conc, dict) or "group" not in conc or "cancel-in-progress" not in conc:
    sys.exit("FAIL  ci.yml has no concurrency group and cancel-in-progress")

def lookup(ctx, path):
    for key in path.split("."):
        if key == "*":
            ctx = ctx or []
        elif isinstance(ctx, list):
            ctx = [item.get(key) for item in ctx]
        else:
            ctx = ctx.get(key) if isinstance(ctx, dict) else None
    return ctx

def contains(where, what):
    if isinstance(where, list):
        return text(what).lower() in [text(item).lower() for item in where]
    return text(what).lower() in text(where).lower()

def starts_with(s, prefix):
    return str("" if s is None else s).lower().startswith(str(prefix).lower())

def fill(template, *args):
    return re.sub(r"\{(\d+)\}", lambda m: text(args[int(m.group(1))]), template)

def evaluate(expr, ctx):
    py = re.sub(r"\bstartsWith\(", "_sw(", expr)
    py = re.sub(r"\bformat\(", "_fmt(", py)
    py = py.replace("&&", " and ").replace("||", " or ")
    py = re.sub(r"!(?!=)", " not ", py)
    py = re.sub(r"\bgithub((?:\.[A-Za-z_*]+)+)", lambda m: "_g(%r)" % m.group(1)[1:], py)
    py = re.sub(r"\bneeds((?:\.[A-Za-z0-9_-]+)+)", lambda m: "_n(%r)" % m.group(1)[1:], py)
    return eval(py.strip(), {"__builtins__": {}, "_sw": starts_with, "_fmt": fill, "_g": lambda p: lookup(ctx, p),
                             "_n": lambda p: lookup(ctx.get("needs"), p), "needs": ctx.get("needs"),
                             "contains": contains, "always": lambda: True,
                             "toJSON": lambda v: json.dumps(v)})

def text(value):
    if value is None:
        return ""
    if isinstance(value, bool):
        return "true" if value else "false"
    return str(value)

def render(template, ctx):
    template = str(template)
    if template in ("true", "false"):
        return template
    return re.sub(r"\$\{\{(.*?)\}\}", lambda m: text(evaluate(m.group(1), ctx)), template)

run_ids = iter(range(1000, 10**6))

def event(event_name, title=None, head="a" * 40, draft=False, labels=()):
    ctx = {"workflow": "CI", "event_name": event_name, "sha": head[::-1],
           "run_id": next(run_ids), "ref": "refs/heads/main", "ref_name": "main", "head_ref": "", "event": {}}
    if title is not None:
        ctx.update(ref="refs/pull/7/merge", ref_name="7/merge", head_ref="fix/run-end-bound")
        ctx["event"] = {"pull_request": {"number": 7, "title": title, "head": {"sha": head},
                                         "draft": draft, "labels": [{"name": n} for n in labels]}}
    return ctx

def run(*args, **kwargs):
    ctx = event(*args, **kwargs)
    return render(conc["group"], ctx), render(conc["cancel-in-progress"], ctx) == "true"

red_group, red_cancels = run("pull_request", "red: the run-end bound is checked")
red_again, _ = run("pull_request", "red: the run-end bound is checked", head="b" * 40)
fix_group, fix_cancels = run("pull_request", "the run-end bound is checked", head="c" * 40)
fix_again, _ = run("pull_request", "the run-end bound is checked", head="d" * 40)
problems = []
if red_cancels:
    problems.append("a red: pull request's run cancels the run before it")
if red_group == red_again:
    problems.append("two pushes to a red: pull request share group %r, so the second replaces the red run while it waits" % red_group)
if not fix_cancels or fix_group != fix_again:
    problems.append("an ordinary pull request run no longer cancels the run it supersedes")
if red_group == fix_group:
    problems.append("the red run and the fix push share group %r, so the fix push cancels the red run" % fix_group)
for name in ("push", "merge_group"):
    if run(name)[1]:
        problems.append("a %s run is cancelled by a newer one" % name)

TITLE = "the run-end bound is checked"
RED = "red: " + TITLE
LABEL = ("claimed", "run-pipeline:true")
if run("pull_request", RED)[0] == run("pull_request", RED)[0]:
    problems.append("two runs of one red: commit share a group, so a label event's run replaces the red run while it waits")

# Which run GitHub creates first does not matter: neither may share the
# other's group. A draft with only an unrelated label is held back too.
working = {
    "a ready pull request's run": run("pull_request", TITLE),
    "a labelled draft's run": run("pull_request", TITLE, draft=True, labels=LABEL),
    "a red: pull request's run": run("pull_request", RED, draft=True, labels=LABEL),
}
for labels in ((), ("claimed",)):
    for title in (TITLE, RED):
        idle_group = run("pull_request", title, draft=True, labels=labels)[0]
        for name, (group, _) in working.items():
            if idle_group == group:
                problems.append("a draft's do-nothing run shares group %r with %s on the same head, so it can cancel or replace it" % (group, name))
if working["a ready pull request's run"][0] != working["a labelled draft's run"][0]:
    problems.append("marking a labelled draft ready leaves two full runs of one commit")

# THE VERDICT. The jobs before ci-ok did not run for a held-back draft, so
# every one it needs is skipped, but for the decision itself.
jobs = workflow.get("jobs") or {}
ci_ok = jobs.get("ci-ok") or {}
needed = ci_ok.get("needs") or []

def verdict(ctx, runs):
    """(ci-ok reports, its exit status, what it printed) for one event."""
    ctx["needs"] = {n: {"result": "success" if runs or n == "run-pipeline" else "skipped",
                        "outputs": {}} for n in needed}
    if "run-pipeline" in ctx["needs"]:
        ctx["needs"]["run-pipeline"]["outputs"]["run"] = "true" if runs else "false"
    if runs and "changes" in ctx["needs"]:
        ctx["needs"]["changes"]["outputs"] = {"profile": "full", "code": "true"}
    condition = str(ci_ok.get("if", "success()"))
    if "success()" in condition or not evaluate(re.sub(r"^\$\{\{(.*)\}\}$", r"\1", condition), ctx):
        return False, None, ""
    steps = [s for s in ci_ok.get("steps") or [] if s.get("name") == "Every job ran and succeeded"]
    if len(steps) != 1:
        sys.exit("FAIL  ci-ok has no one step named 'Every job ran and succeeded'")
    env = dict(os.environ, **{k: render(v, ctx) for k, v in (steps[0].get("env") or {}).items()})
    done = subprocess.run(["bash", "-e", "-c", steps[0]["run"]], env=env, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          cwd=os.path.join(os.path.dirname(sys.argv[1]), "../.."))
    return True, done.returncode, done.stdout

for labels in ((), ("claimed",)):
    reported, status, said = verdict(event("pull_request", TITLE, draft=True, labels=labels), runs=False)
    if not reported:
        problems.append("ci-ok is skipped for a draft with labels %s, and GitHub reads a skipped required check as passing" % (list(labels),))
    elif status == 0:
        problems.append("ci-ok passes for a draft with labels %s, whose pipeline did not run" % (list(labels),))
    elif "run-pipeline:true" not in said or "did not run" not in said:
        problems.append("ci-ok fails for a held-back draft without saying why: %r" % said)
for name, ctx in (("a ready pull request", event("pull_request", TITLE)),
                  ("a labelled draft", event("pull_request", TITLE, draft=True, labels=LABEL)),
                  ("the merge queue", event("merge_group"))):
    reported, status, said = verdict(ctx, runs=True)
    if not reported or status != 0:
        problems.append("ci-ok does not pass for %s whose every job succeeded: %r" % (name, said))
if problems:
    sys.exit("\n".join("FAIL  " + p for p in problems))
PY

echo "red runs: a red: pull request's run is never cancelled; other pull request runs still are; a held-back draft's run shares no group and fails ci-ok"
