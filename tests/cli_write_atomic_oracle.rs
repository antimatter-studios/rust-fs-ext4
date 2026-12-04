#[cfg(feature = "cli")]
use super::cli_write_atomic::exercise_atomic_crash_cuts;
#[cfg(feature = "cli")]
use fs_ext4_test_support::assert_e2fsck_clean;

#[test]
#[cfg(feature = "cli")]
fn recovered_atomic_write_passes_the_independent_checker() {
    let (mut rolled_back, mut published) = (false, false);
    exercise_atomic_crash_cuts(|image, is_new, had_orphan| {
        if is_new && !published {
            assert_e2fsck_clean(image, "interrupted atomic write with published replacement");
            published = true;
        }
        if !is_new && had_orphan && !rolled_back {
            assert_e2fsck_clean(image, "interrupted atomic write with stage reclaimed");
            rolled_back = true;
        }
    });
    assert!(rolled_back && published);
}
