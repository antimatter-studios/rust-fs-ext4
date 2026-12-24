//! The CI profile's plan and verdict, as a truth table.
//!
//! `scripts/ci-plan.sh` says which profile an event runs: every pull request
//! and every other event uses the full profile, regardless of PR title.
//! `scripts/ci-ok.sh` is the `ci-ok` verdict: it accepts a skipped job
//! only where that plan skipped it, and refuses a missing or invalid
//! plan, a missing job, and any failure or cancellation. A push to main
//! whose commit the merge queue already passed is one of those skips: the
//! changes job answers false (scripts/ci-code.sh), and the fixture and VM
//! jobs skip, which the verdict accepts. Every other event keeps its plan.
//!
//! A test here spawns no shell (tests/test_contract.rs), so the rows are
//! executed by `scripts/test-ci-plan.sh`, which the `changes` job runs on
//! every event before it plans the profile. This file pins the schema
//! both sides share, the job lists in ci-ok.sh, the guard and the
//! workflow, and that the guard grades every row family named below, so
//! that a profile cannot quietly drop a leg.

use std::path::PathBuf;

const ALL: [&str; 14] = [
    "changes",
    "unit",
    "fixtures",
    "test",
    "test-arm64",
    "guest-smoke",
    "wasm",
    "semver",
    "msrv",
    "cli",
    "cli-windows-x86_64",
    "cli-windows-arm64",
    "provenance",
    "are-dependency-updated",
];
const FULL_ONLY: [&str; 8] = [
    "fixtures",
    "test",
    "test-arm64",
    "guest-smoke",
    "wasm",
    "cli",
    "cli-windows-x86_64",
    "cli-windows-arm64",
];
const VM_ONLY: [&str; 4] = ["fixtures", "test", "test-arm64", "guest-smoke"];

fn read(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn guard() -> String {
    read("scripts/test-ci-plan.sh")
}

/// The words of a `name=(...)` bash array or a `name="..."` list.
fn list(text: &str, opener: &str, closer: char) -> Vec<String> {
    let at = text
        .find(opener)
        .unwrap_or_else(|| panic!("no {opener:?} list"));
    let rest = &text[at + opener.len()..];
    let end = rest.find(closer).expect("list is closed");
    rest[..end].split_whitespace().map(str::to_string).collect()
}

fn names(jobs: &[&str]) -> Vec<String> {
    jobs.iter().map(|j| j.to_string()).collect()
}

/// The guard runs in the `changes` job, before the profile is planned,
/// so no event can plan a profile whose truth table did not hold.
fn assert_guard_is_wired() {
    let ci = read(".github/workflows/ci.yml");
    let grade = ci
        .find("run: bash scripts/test-ci-plan.sh")
        .expect("ci.yml runs scripts/test-ci-plan.sh");
    let changes = ci.find("\n  changes:\n").expect("ci.yml has a changes job");
    let plan = ci
        .find("profile=\"$(bash scripts/ci-plan.sh \"$EVENT\" \"$TITLE\")\"")
        .expect("ci.yml plans the profile with scripts/ci-plan.sh");
    assert!(
        changes < grade && grade < plan,
        "the guard must run in changes, before the plan"
    );
    assert!(ci.contains("EVENT: ${{ github.event_name }}"));
    assert!(ci.contains("TITLE: ${{ github.event.pull_request.title }}"));
}

fn assert_guard_grades(rows: &[&str]) {
    assert_guard_is_wired();
    let text = guard();
    for row in rows {
        assert!(
            text.contains(row),
            "scripts/test-ci-plan.sh no longer grades {row:?}"
        );
    }
    assert!(text
        .trim_end()
        .ends_with("echo \"test-ci-plan.sh: all checks passed\""));
}

#[test]
fn every_pull_request_runs_the_full_profile() {
    assert_guard_grades(&[
        "for event in pull_request merge_group push workflow_dispatch workflow_call schedule release \"\" pull_request_target; do",
        "[[ \"$got\" == full ]]",
    ]);
}

#[test]
fn pull_request_titles_never_change_the_profile() {
    assert_guard_grades(&[
        "for title in \"\" \"fix: ordinary\" \"red: a kernel test\" \"RED: uppercase\"; do",
        "ci-plan.sh\" pull_request \"$title\")\" && [[ \"$got\" == full ]]",
    ]);
}

#[test]
fn every_planned_outcome_is_green() {
    let text = guard();
    assert_eq!(list(&text, "\nALL=(", ')'), names(&ALL));
    assert_eq!(list(&text, "\nFULL_ONLY=(", ')'), names(&FULL_ONLY));
    assert_eq!(list(&text, "\nVM_ONLY=(", ')'), names(&VM_ONLY));
    let ok = read("scripts/ci-ok.sh");
    assert_eq!(list(&ok, "\nall=\"", '"'), names(&ALL));
    assert_eq!(list(&ok, "\nfull_only=\"", '"'), names(&FULL_ONLY));
    assert_eq!(list(&ok, "\nvm_only=\"", '"'), names(&VM_ONLY));
    let ci = read(".github/workflows/ci.yml");
    // run-pipeline comes first: ci-ok reads its answer in a step of its own,
    // before the verdict (#789), so it must be needed but is no planned job.
    let needs: Vec<String> = list(
        &ci[ci.find("\n  ci-ok:\n").expect("ci.yml has a ci-ok job")..],
        "\n    needs: [run-pipeline, changes-gate, changes,",
        ']',
    )
    .iter()
    .map(|j| j.trim_end_matches(',').to_string())
    // Each job's runner is picked by a `<job>-gate` job, which ci-ok needs
    // beside the job and which the verdict does not read.
    .filter(|j| !j.ends_with("-gate"))
    .collect();
    assert_eq!(
        needs,
        names(&ALL[1..]),
        "ci-ok needs every job the verdict reads"
    );
    assert_guard_grades(&[
        "expect pass \"profile $profile, code $code: the planned outcome\" \"$profile\" \"$code\" \"$profile\" \"$code\"",
        "{ [[ \"$profile\" == quick ]] && in_list \"$job\" \"${FULL_ONLY[@]}\"; } ||",
        "{ [[ \"$code\" == false ]] && in_list \"$job\" \"${VM_ONLY[@]}\"; }; then",
    ]);
}

#[test]
fn a_full_run_that_skips_a_full_only_job_fails() {
    assert_guard_grades(&[
        "for job in \"${FULL_ONLY[@]}\"; do\n  expect fail \"full run with $job skipped\" full true full true \"$job\" skipped",
        "for job in wasm cli; do\n  expect fail \"documentation-only full run with $job skipped\" full false full false \"$job\" skipped",
    ]);
}

#[test]
fn a_main_push_the_merge_queue_passed_skips_only_the_vm_jobs() {
    assert_guard_grades(&[
        "expect pass \"a main push the merge queue passed\" full false full false",
        "for job in \"${VM_ONLY[@]}\"; do\n  expect pass \"the queue passed this push: $job skipped\" full false full false \"$job\" skipped",
    ]);
}

#[test]
fn a_full_run_never_accepts_a_skipped_quick_job() {
    let text = guard();
    assert_eq!(
        list(&text, "\nQUICK=(", ')'),
        names(&[
            "changes",
            "unit",
            "semver",
            "msrv",
            "provenance",
            "are-dependency-updated"
        ])
    );
    assert_guard_grades(&[
        "for job in \"${QUICK[@]}\"; do\n  expect fail \"full run with $job skipped\" full true full true \"$job\" skipped",
    ]);
}

#[test]
fn a_failed_cancelled_or_missing_job_fails_every_profile() {
    assert_guard_grades(&[
        "for result in failure cancelled \"\" neutral; do",
        "expect fail \"$profile/$code: $job '$result'\" \"$profile\" \"$code\" \"$profile\" \"$code\" \"$job\" \"$result\"",
        "expect fail \"$profile/$code: missing $job\" \"$profile\" \"$code\" \"$profile\" \"$code\" \"$job\" --omit",
    ]);
}

#[test]
fn a_missing_or_invalid_plan_fails() {
    assert_guard_grades(&[
        "expect fail \"unset profile\" \"<unset>\" true full true",
        "expect fail \"empty profile\" \"\" true full true",
        "expect fail \"profile fast\" fast true full true",
        "expect fail \"unset code\" full \"<unset>\" full true",
        "expect fail \"code maybe\" full maybe full true",
    ]);
}
