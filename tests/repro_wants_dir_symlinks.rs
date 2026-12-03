//! Repro: a systemd-style `*.wants/` edit — one new directory filled with
//! symlinks, one of them removed again — must leave a checksummed journal
//! clean and valid.
//!
//! Operation sequence, in order, through the write path: one `mkdir`
//! (`/wants`), one `symlink` to a unit that does not exist (a dangling link),
//! four more `symlink`s to `../<unit>.service`, then `unlink` of the dangling
//! one. Every link target is relative and short, so each is a fast symlink.
//! Before the fix this sequence left the JBD2 superblock checksum stale, and a
//! kernel then refused the mount with `JBD2: journal checksum error`.
//!
//! Structure mirrors `journal_writer_create_mkdir_link_symlink.rs`: copy a
//! fixture, run the ops through `apply_*`, then reopen read-only and assert the
//! journal returned to clean and every link resolves. First fixture is
//! `ext4-csum-seed.img` (metadata_csum_seed on top of metadata_csum and
//! has_journal); `ext4-basic.img` is the control.
//!
//! With `RFE_KEEP_IMAGES=1` the mutated image is left in the selected scratch
//! directory (path is printed) so `e2fsck -fn` can validate it against a
//! real Linux ext4 — the
//! in-process `is_clean()` check cannot catch a bad-checksum-but-marked-clean
//! journal, which is exactly the symptom.

use fs_ext4::block_io::FileDevice;
use fs_ext4::Filesystem;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn copy_to_tmp(name: &str, tag: &str) -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let src = fs_ext4_test_support::fixture(env!("CARGO_MANIFEST_DIR"), name);
    let dst = fs_ext4_test_support::temp_path!(
        "fs_ext4_repro_wants_{}_{tag}_{n}.img",
        std::process::id()
    );
    fs_ext4_test_support::copy_file_sparse(&src, &dst)
        .unwrap_or_else(|e| panic!("copy {src} -> {dst}: {e}"));
    dst
}

fn assert_clean(path: &str, tag: &str) {
    let dev = FileDevice::open(path).expect("ro reopen");
    let fs = Filesystem::mount(Arc::new(dev)).expect("remount");
    // Both fixtures (ext4-csum-seed.img, ext4-basic.img) are built with has_journal.
    let jsb = fs_ext4::jbd2::read_superblock(&fs)
        .expect("jsb")
        .unwrap_or_else(|| panic!("[{tag}] fixture has no journal superblock"));
    assert!(
        jsb.is_clean(),
        "[{tag}] journal NOT clean after the field ops (start={}) — the field bug",
        jsb.start
    );
}

/// The JBD2 superblock checksum on disk must match a fresh recompute after our
/// writes (for checksummed journals). Unlike `is_clean()` — which passed even
/// in the red state — this assertion FAILS when the driver leaves a stale jsb
/// checksum, which is the exact field bug ("Journal superblock is corrupt").
fn assert_jsb_checksum_valid(path: &str, tag: &str) {
    let dev = FileDevice::open(path).expect("ro");
    let fs = Filesystem::mount(Arc::new(dev)).expect("remount");
    // Both fixtures are built with has_journal + metadata_csum, which gives the
    // journal journal_checksum_v3.
    let jsb = fs_ext4::jbd2::read_superblock(&fs)
        .expect("jsb")
        .unwrap_or_else(|| panic!("[{tag}] fixture has no journal superblock"));
    assert!(
        jsb.uses_csum_v2_or_v3(),
        "[{tag}] fixture journal has no v2/v3 checksum (expected journal_checksum_v3)"
    );
    let (jinode, _) = fs
        .read_inode_verified(fs.sb.journal_inode)
        .expect("journal inode");
    let bs = fs.sb.block_size() as u64;
    let phys = fs_ext4::jbd2::journal_block_to_physical(&fs, &jinode, 0)
        .expect("map jsb block")
        .expect("jsb block mapped");
    let mut buf = vec![0u8; bs as usize];
    fs.dev.read_at(phys * bs, &mut buf).expect("read jsb block");

    // s_checksum (0xFC) = crc32c(~0, journal_superblock_t[..1024] with the
    // field zeroed); seeded ~0, independent of the fs metadata_csum seed.
    let stored = u32::from_be_bytes(buf[0xFC..0x100].try_into().unwrap());
    let mut z = buf[..1024].to_vec();
    z[0xFC..0x100].copy_from_slice(&0u32.to_be_bytes());
    let computed = fs_ext4::checksum::linux_crc32c(!0, &z);
    assert_eq!(
        stored, computed,
        "[{tag}] JBD2 superblock checksum stale after writes \
         (stored={stored:#010x} computed={computed:#010x}) — the field bug",
    );
}

/// The four units the sequence enables. The dangling link is `stale.service`,
/// created first and removed last.
const UNITS: &[&str] = &["unit-usbdisk", "unit-app", "unit-wifi", "unit-timesync"];

fn run_field_ops(img: &str, tag: &str) {
    let path = copy_to_tmp(img, tag);

    {
        let dev = FileDevice::open_rw(&path).expect("open_rw");
        let fs = Filesystem::mount(Arc::new(dev)).expect("mount (replays if dirty)");

        fs.apply_mkdir("/wants", 0o755).expect("mkdir /wants");
        // the pre-existing dangling link, then the four real ones, then remove it
        fs.apply_symlink("../stale.service", "/wants/stale.service")
            .expect("symlink stale.service");
        for u in UNITS {
            fs.apply_symlink(&format!("../{u}.service"), &format!("/wants/{u}.service"))
                .unwrap_or_else(|e| panic!("[{tag}] symlink {u}: {e:?}"));
        }
        fs.apply_unlink("/wants/stale.service")
            .expect("unlink stale.service");
        // fs drops here -> unmount/flush
    }

    assert_clean(&path, tag);
    assert_jsb_checksum_valid(&path, tag);

    // every enabled-unit symlink must still resolve after the remount
    let dev = FileDevice::open(&path).expect("ro");
    let fs = Filesystem::mount(Arc::new(dev)).expect("remount");
    let mut reader = |ino: u32| fs.read_inode_verified(ino).map(|(i, _)| i);
    for u in UNITS {
        let p = format!("/wants/{u}.service");
        fs_ext4::path::lookup(fs.dev.as_ref(), &fs.sb, &mut reader, &p)
            .unwrap_or_else(|e| panic!("[{tag}] {p} not reachable after ops: {e:?}"));
    }

    drop(fs);
    // Kept only when asked for: tmp/ is never emptied by anything else, so
    // an image kept on every run grows it on every run (#331).
    if std::env::var_os("RFE_KEEP_IMAGES").is_some() {
        eprintln!("[{tag}] mutated image left for real-ext4 check at: {path}");
    } else {
        let _ = fs::remove_file(&path);
    }
}

#[test]
fn field_ops_on_csum_seed_keep_journal_consistent() {
    run_field_ops("ext4-csum-seed.img", "csum-seed");
}

#[test]
fn field_ops_on_basic_keep_journal_consistent() {
    run_field_ops("ext4-basic.img", "basic");
}
