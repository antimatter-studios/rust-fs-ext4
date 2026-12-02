//! Thread-safety smoke tests for the C ABI.
//!
//! FSKit extensions receive concurrent operations from multiple queues.
//! These tests exercise the invariants that make that safe:
//!   - `last_error` / `last_errno` are per-thread (thread_local! storage)
//!   - multiple `dir_iter` handles on the same mount don't interfere
//!   - concurrent stat/read on the same mount never panic
//!
//! The underlying `Filesystem` uses `Arc<dyn BlockDevice>` + `Mutex<File>`
//! for I/O, so these tests also implicitly check that the mount handle is
//! `Send + Sync`.

use fs_ext4::capi::*;
use std::ffi::CString;
use std::os::raw::c_void;
use std::sync::Mutex;
use std::thread;

// Libtest limits its own workers, not threads started by a test. Serialize
// these scenarios so there are at most two extra C ABI actors at any time.
static WORKERS: Mutex<()> = Mutex::new(());

fn run_workers(rounds: usize, work: impl Fn(usize) + Sync) {
    let _permit = WORKERS.lock().unwrap_or_else(|error| error.into_inner());
    thread::scope(|scope| {
        let work = &work;
        for worker in 0..2 {
            scope.spawn(move || {
                for round in (worker..rounds).step_by(2) {
                    work(round);
                }
            });
        }
    });
}

const IMAGE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/test-disks/ext4-basic.img");

/// `*mut fs_ext4_fs_t` isn't Send by default. Wrap in a usize for
/// cross-thread hand-off — the underlying filesystem IS thread-safe
/// (Mutex-guarded file + Arc block device), we just need to silence the
/// borrow checker.
#[derive(Copy, Clone)]
struct FsPtr(usize);
unsafe impl Send for FsPtr {}
unsafe impl Sync for FsPtr {}
impl FsPtr {
    fn get(self) -> *mut fs_ext4_fs_t {
        self.0 as *mut fs_ext4_fs_t
    }
}

fn mount() -> FsPtr {
    let p = CString::new(IMAGE).unwrap();
    let fs = unsafe { fs_ext4_mount(p.as_ptr()) };
    assert!(!fs.is_null(), "mount");
    FsPtr(fs as usize)
}

#[test]
fn errno_is_thread_isolated() {
    // Thread A triggers an error, thread B independently sees no error.
    let fs = mount();

    run_workers(2, |worker| match worker {
        0 => {
            let bad = CString::new("/nope-nope-nope").unwrap();
            let mut attr: fs_ext4_attr_t = unsafe { std::mem::zeroed() };
            let rc = unsafe { fs_ext4_stat(fs.get(), bad.as_ptr(), &mut attr) };
            assert_eq!(rc, -1);
            assert_eq!(
                fs_ext4_last_errno(),
                2,
                "A: expected ENOENT after failed stat"
            );
        }
        // B's errno should remain 0 since B did nothing that could fail.
        _ => assert_eq!(fs_ext4_last_errno(), 0, "B should see fresh errno=0"),
    });

    unsafe { fs_ext4_umount(fs.get()) };
}

#[test]
fn concurrent_stat_on_same_mount_never_panics() {
    let fs = mount();
    run_workers(8, |round| {
        let path = if round % 2 == 0 {
            "/test.txt"
        } else {
            "/subdir"
        };
        let c = CString::new(path).unwrap();
        for _ in 0..50 {
            let mut attr: fs_ext4_attr_t = unsafe { std::mem::zeroed() };
            let rc = unsafe { fs_ext4_stat(fs.get(), c.as_ptr(), &mut attr) };
            assert_eq!(rc, 0);
        }
    });

    unsafe { fs_ext4_umount(fs.get()) };
}

#[test]
fn concurrent_read_file_on_same_mount_returns_consistent_bytes() {
    let fs = mount();

    // Read /test.txt from the main thread once to establish the expected bytes.
    let c = CString::new("/test.txt").unwrap();
    let mut baseline = [0u8; 256];
    let n = unsafe {
        fs_ext4_read_file(
            fs.get(),
            c.as_ptr(),
            baseline.as_mut_ptr() as *mut c_void,
            0,
            baseline.len() as u64,
        )
    };
    assert!(n > 0);
    let expected = &baseline[..n as usize];

    run_workers(4, |_| {
        for _ in 0..100 {
            let mut buf = [0u8; 256];
            let n = unsafe {
                fs_ext4_read_file(
                    fs.get(),
                    c.as_ptr(),
                    buf.as_mut_ptr() as *mut c_void,
                    0,
                    buf.len() as u64,
                )
            };
            assert!(n > 0);
            assert_eq!(&buf[..n as usize], expected);
        }
    });

    unsafe { fs_ext4_umount(fs.get()) };
}

#[test]
fn concurrent_dir_iterations_do_not_interfere() {
    let fs = mount();

    run_workers(4, |_| {
        let c = CString::new("/").unwrap();
        for _ in 0..20 {
            let iter = unsafe { fs_ext4_dir_open(fs.get(), c.as_ptr()) };
            assert!(!iter.is_null());
            let mut count = 0;
            loop {
                let e = unsafe { fs_ext4_dir_next(iter) };
                if e.is_null() {
                    break;
                }
                count += 1;
            }
            unsafe { fs_ext4_dir_close(iter) };
            // Root of ext4-basic has at least . + .. + a few entries.
            assert!(count >= 4);
        }
    });

    unsafe { fs_ext4_umount(fs.get()) };
}

#[test]
fn eight_rounds_share_two_worker_threads() {
    let workers = Mutex::new(Vec::new());
    run_workers(8, |round| {
        workers
            .lock()
            .unwrap()
            .push((round, thread::current().id()));
    });
    let mut workers = workers.into_inner().unwrap();
    workers.sort_by_key(|&(round, _)| round);
    assert_eq!(
        workers.iter().map(|&(round, _)| round).collect::<Vec<_>>(),
        (0..8).collect::<Vec<_>>()
    );
    assert_eq!(
        workers
            .iter()
            .map(|&(_, id)| id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        2
    );
}
