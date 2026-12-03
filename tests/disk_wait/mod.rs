//! Lets a tier of this suite not wait for the disk.
//!
//! A flush of an image file ends in `fdatasync`, and on a busy disk that wait is
//! most of a run. No test on the host can see it: that takes a power cut, and the
//! tests that act one out drop writes themselves. So this program has its own
//! `fsync` and `fdatasync`. Where the tier sets FS_EXT4_TEST_SKIP_DISK_WAIT they
//! only check the descriptor; everywhere else they make the real call.
//!
//! The driver is not touched. It requests every flush, the devices that count
//! flushes count them, and a program a test starts waits as it always does.

use std::ffi::{c_int, c_long};

#[cfg(target_arch = "x86_64")]
const FSYNC: c_long = 74;
#[cfg(target_arch = "x86_64")]
const FDATASYNC: c_long = 75;
#[cfg(target_arch = "aarch64")]
const FSYNC: c_long = 82;
#[cfg(target_arch = "aarch64")]
const FDATASYNC: c_long = 83;
const F_GETFD: c_int = 1;

extern "C" {
    fn syscall(number: c_long, ...) -> c_long;
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
}

fn skips() -> bool {
    static SKIPS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SKIPS.get_or_init(|| std::env::var_os("FS_EXT4_TEST_SKIP_DISK_WAIT").is_some())
}

fn wait(number: c_long, fd: c_int) -> c_int {
    // SAFETY: F_GETFD only reads the descriptor's flags, and the system call takes
    // the descriptor alone. Both refuse one that is not open, and set errno.
    unsafe {
        if skips() {
            fcntl(fd, F_GETFD).min(0)
        } else {
            syscall(number, fd) as c_int
        }
    }
}

#[no_mangle]
pub extern "C" fn fsync(fd: c_int) -> c_int {
    wait(FSYNC, fd)
}

#[no_mangle]
pub extern "C" fn fdatasync(fd: c_int) -> c_int {
    wait(FDATASYNC, fd)
}

/// The kernel refuses to sync a pipe. So a pipe that syncs shows these calls are
/// the ones in use, and one that does not shows the real call was made.
#[test]
fn the_wait_for_the_disk_is_skipped_only_where_the_tier_asks() {
    let (reader, _writer) = std::io::pipe().expect("pipe");
    let file = std::fs::File::from(std::os::fd::OwnedFd::from(reader));
    assert_eq!(file.sync_data().is_ok(), skips(), "fdatasync");
    assert_eq!(file.sync_all().is_ok(), skips(), "fsync");
    assert_eq!(fdatasync(-1), -1, "a descriptor that is not open");
}
