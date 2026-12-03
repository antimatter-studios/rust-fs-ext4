#[test]
fn the_guest_suite_runs_unchanged_tests_with_guest_local_scratch() {
    let runner = include_str!("../scripts/guest-suite.sh");
    for args in [
        "--guest-fast",
        "--guest-saves",
        "--locked --profile test-opt \"$@\"",
    ] {
        assert!(
            runner.contains(&format!(
                "bash scripts/guest-scratch.sh scripts/test.sh {args}"
            )),
            "the guest suite must isolate scratch before running {args}"
        );
    }
}

#[test]
fn guest_scratch_is_local_guarded_and_unmounted() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/guest-scratch.sh");
    let runner = std::fs::read_to_string(path).expect("the guest scratch runner must exist");
    for required in [
        "FLTH_GUEST",
        "/var/tmp/",
        "mount --bind",
        "umount",
        "trap",
        "\"$@\"",
    ] {
        assert!(
            runner.contains(required),
            "guest scratch runner is missing {required}"
        );
    }
}
