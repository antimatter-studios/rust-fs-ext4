use crate::cli_support::*;

#[test]
fn write_atomic_refuses_several_names_and_at_without_writing() {
    let img = atomic_image("atomic-refusals");
    assert!(fs_write(&img, "/f", b"old").status.success());
    ok(tool("fs.ext4").args([&img, "ln", "/f", "/alias"]));
    let before = fs_ext4_test_support::snapshot_file(&img).unwrap();
    for (args, reason) in [
        (&["--atomic", "/f"][..], "/f has 2 names"),
        (
            &["--atomic", "--at", "0", "/f"][..],
            "--atomic does not apply to --at",
        ),
    ] {
        let out = tool("fs.ext4")
            .args([&img, "write"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
        assert!(stderr(&out).contains(reason), "{}", stderr(&out));
        assert_eq!(
            fs_ext4_test_support::first_different_offset(&img, &before).unwrap(),
            None
        );
    }
}

fn atomic_image(tag: &str) -> String {
    let source = fs_ext4_test_support::fixture(env!("CARGO_MANIFEST_DIR"), "ext4-csum-seed.img");
    let img = image_path(tag);
    fs_ext4_test_support::copy_file_sparse(source, &img).unwrap();
    img
}

#[test]
fn write_atomic_publishes_a_new_inode_and_preserves_metadata() {
    use fs_ext4::{block_io::FileDevice, Filesystem};
    use std::{io::Write, process::Stdio, sync::Arc};

    let img = atomic_image("atomic-publish");
    let stat = || stdout(&ok(tool("fs.ext4").args([&img, "stat", "/f"])));
    let write = |path, data: &[u8]| {
        let mut child = tool("fs.ext4")
            .args([&img, "write", "--atomic", path])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(data).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        stdout(&out)
    };

    assert_eq!(json_field(&write("/f", b"old"), "created"), "true");
    let first = stat();
    assert!(fs_write(&img, "/f", b"in place").status.success());
    assert_eq!(json_field(&stat(), "inode"), json_field(&first, "inode"));
    let attr = vec![b'x'; 1024];
    {
        let dev = FileDevice::open_rw(&img).unwrap();
        let fs = Filesystem::mount(Arc::new(dev)).unwrap();
        let ino = fs.lookup_path_bytes(b"/f").unwrap();
        fs.apply_chown_ino(ino, 123_456, 789_012).unwrap();
        fs.apply_chmod_ino(ino, 0o6750).unwrap();
        fs.apply_utimens_ino(ino, 10, 20, 30, 40).unwrap();
        fs.apply_setxattr("/f", "user.small", b"opaque").unwrap();
        fs.apply_setxattr("/f", "user.large", &attr).unwrap();
        let flags = fs.stat_ino(ino).unwrap().flags | fs_ext4::inode::InodeFlags::NODUMP.bits();
        fs.apply_set_flags("/f", flags).unwrap();
        let (inode, mut raw) = fs.read_inode_verified(ino).unwrap();
        // Pin the original ctime and birth time too, so both generations
        // can be distinguished even when the CLI runs in the same second.
        raw[0x0c..0x10].copy_from_slice(&50u32.to_le_bytes());
        raw[0x84..0x88].fill(0);
        raw[0x90..0x94].copy_from_slice(&60u32.to_le_bytes());
        raw[0x94..0x98].fill(0);
        // i_projid follows the timestamps and the upper version word.
        raw[0x9c..0xa0].copy_from_slice(&1234u32.to_le_bytes());
        let (lo, hi) = fs
            .csum
            .compute_inode_checksum(ino, inode.generation, &raw)
            .unwrap();
        raw[0x7c..0x7e].copy_from_slice(&lo.to_le_bytes());
        raw[0x82..0x84].copy_from_slice(&hi.to_le_bytes());
        fs.write_inode_raw(ino, &raw).unwrap();
        fs.finish().unwrap();
    }
    let before = stat();
    let data = pattern(12345, 99);
    assert_eq!(json_field(&write("/f", &data), "created"), "false");
    assert_eq!(ok(tool("fs.ext4").args([&img, "read", "/f"])).stdout, data);
    let after = stat();
    assert_ne!(json_field(&after, "inode"), json_field(&before, "inode"));
    for field in ["mode", "uid", "gid"] {
        assert_eq!(
            json_field(&after, field),
            json_field(&before, field),
            "{field}"
        );
    }
    for field in ["atime", "mtime", "ctime", "btime"] {
        let old: u64 = json_field(&before, field).parse().unwrap();
        let new: u64 = json_field(&after, field).parse().unwrap();
        assert!(new > old, "{field}: {new} must be newer than {old}");
        assert_eq!(json_field(&after, &format!("{field}_nsec")), "0");
    }
    assert_eq!(json_field(&after, "mtime"), json_field(&after, "ctime"));
    let fs = Filesystem::mount(Arc::new(FileDevice::open(&img).unwrap())).unwrap();
    let ino = fs.lookup_path_bytes(b"/f").unwrap();
    let (inode, raw) = fs.read_inode_verified(ino).unwrap();
    assert_ne!(inode.flags & fs_ext4::inode::InodeFlags::NODUMP.bits(), 0);
    assert_eq!(&raw[0x9c..0xa0], &1234u32.to_le_bytes());

    assert_eq!(
        ok(tool("fs.ext4").args([&img, "xattr", "/f", "user.small"])).stdout,
        b"opaque"
    );
    assert_eq!(
        ok(tool("fs.ext4").args([&img, "xattr", "/f", "user.large"])).stdout,
        attr
    );
}

#[test]
fn import_replace_refuses_several_names_without_writing() {
    let img = atomic_image("import-multi-link");
    assert!(fs_write(&img, "/f", b"old").status.success());
    ok(tool("fs.ext4").args([&img, "ln", "/f", "/alias"]));
    let before = fs_ext4_test_support::snapshot_file(&img).unwrap();
    let source = image_path("import-multi-link-source");
    std::fs::write(&source, b"replacement").unwrap();
    let out = tool("fs.ext4")
        .args([&img, "import", "--replace", &source, "/f"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(stderr(&out).contains("/f has 2 names"), "{}", stderr(&out));
    assert_eq!(
        fs_ext4_test_support::first_different_offset(&img, before).unwrap(),
        None
    );
}

#[cfg(feature = "cli")]
pub(super) fn exercise_atomic_crash_cuts(mut recovered: impl FnMut(&str, bool, bool)) {
    use fs_ext4::{
        block_io::{BlockDevice, FileDevice},
        Filesystem, InodeRef, Result,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    };

    // The existing import kill test cuts between operations. Here the
    // device stops accepting writes inside a transaction, too.
    struct CutDevice {
        device: Arc<FileDevice>,
        budget: usize,
        written: AtomicUsize,
    }

    impl BlockDevice for CutDevice {
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
            self.device.read_at(offset, buf)
        }

        fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
            if self.written.load(Relaxed) == self.budget {
                return Err(std::io::Error::other("simulated power loss").into());
            }
            self.device.write_at(offset, buf)?;
            self.written.fetch_add(1, Relaxed);
            Ok(())
        }

        fn size_bytes(&self) -> u64 {
            self.device.size_bytes()
        }

        fn is_writable(&self) -> bool {
            true
        }

        fn flush(&self) -> Result<()> {
            // Accepted writes are immediately visible in this power-cut model.
            Ok(())
        }
    }

    let original = atomic_image("atomic-cut-original");
    let old = pattern(8193, 10);
    let new = pattern(12345, 99);
    assert!(fs_write(&original, "/f", &old).status.success());
    let open = |path| Arc::new(FileDevice::open_rw(path).unwrap());
    {
        let fs = Filesystem::mount(open(&original)).unwrap();
        fs.apply_chown("/f", 123_456, 789_012).unwrap();
        fs.apply_chmod("/f", 0o6750).unwrap();
        fs.apply_setxattr("/f", "user.large", &[0xaa; 1024])
            .unwrap();
        fs.finish().unwrap();
    }
    let snapshot = fs_ext4_test_support::snapshot_file(&original).unwrap();
    let img = image_path("atomic-cut");
    let write = |device, budget| {
        let crash = Arc::new(CutDevice {
            device,
            budget,
            written: AtomicUsize::new(0),
        });
        let result = (|| {
            let mut fs = Filesystem::mount(crash.clone())?;
            fs.apply_atomic_write(InodeRef::from(2), b"f", &new)?;
            fs.finish()
        })();
        (result, crash.written.load(Relaxed))
    };
    fs_ext4_test_support::copy_file_sparse(&snapshot, &img).unwrap();
    let (result, total) = write(open(&img), usize::MAX);
    result.unwrap();
    assert!(total > 1, "the command must write more than one block");

    let baseline_names = |fs: &Filesystem| {
        let mut names: Vec<_> = fs
            .read_dir_ino(2)
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        names.sort();
        names
    };
    let names = baseline_names(&Filesystem::mount(open(&original)).unwrap());
    let mut rolled_back = 0;
    let mut published = 0;
    for cut in 0..=total {
        fs_ext4_test_support::copy_file_sparse(&snapshot, &img).unwrap();
        let (result, written) = write(open(&img), cut);
        assert_eq!(written, cut);
        assert_eq!(result.is_ok(), cut == total, "cut {cut}: {result:?}");

        // Read-only replay exposes what was committed, including whether
        // orphan recovery will have a staged inode to collect.
        let view = Filesystem::mount(Arc::new(FileDevice::open(&img).unwrap())).unwrap();
        let had_orphan = view.sb.last_orphan != 0;
        drop(view);

        let fs = Filesystem::mount(open(&img)).unwrap_or_else(|e| panic!("cut {cut}: {e}"));
        let ino = fs
            .lookup_path_bytes(b"/f")
            .unwrap_or_else(|e| panic!("cut {cut}: {e}"));
        let inode = fs.stat_ino(ino).unwrap();
        assert_eq!(
            (inode.mode & 0o7777, inode.uid, inode.gid),
            (0o6750, 123_456, 789_012),
            "cut {cut}: mode or owner changed"
        );
        let size = inode.size;
        assert!(
            size == old.len() as u64 || size == new.len() as u64,
            "cut {cut}: size {size}"
        );
        let mut bytes = vec![0; size as usize];
        assert_eq!(fs.read_ino(ino, 0, &mut bytes).unwrap(), bytes.len());
        let is_new = bytes == new;
        assert!(bytes == old || is_new, "cut {cut}: mixed contents");
        assert!(cut != total || is_new);
        assert_eq!(baseline_names(&fs), names, "cut {cut}: stray name");
        assert_eq!(fs.sb.last_orphan, 0, "cut {cut}: unrecovered stage");
        let audit = fs_ext4::fsck::audit(&fs, u32::MAX, u32::MAX).unwrap();
        assert!(
            audit.anomalies.is_empty(),
            "cut {cut}: {:?}",
            audit.anomalies
        );
        fs.finish().unwrap();
        recovered(&img, is_new, had_orphan);
        published += usize::from(is_new);
        rolled_back += usize::from(!is_new);
    }
    assert!(published > 0 && rolled_back > 0);
    eprintln!(
        "{} write cuts: {rolled_back} old, {published} new",
        total + 1
    );
}

#[test]
#[cfg(feature = "cli")]
fn write_atomic_recovers_after_every_device_write() {
    exercise_atomic_crash_cuts(|_, _, _| {});
}

#[test]
fn write_atomic_refuses_publication_that_outgrows_the_journal_without_writing() {
    use fs_ext4::{
        block_io::{BlockDevice, FileDevice},
        features::{FsFlavor, Incompat},
        jbd2, mkfs,
        superblock::SUPERBLOCK_OFFSET,
        Filesystem,
    };
    use std::sync::Arc;

    const SIZE: u64 = 32 << 20;
    const BS: u32 = 4096;
    let img = sized_image("atomic-tiny-journal", SIZE);
    let dev = Arc::new(FileDevice::open_rw(&img).unwrap());
    mkfs::format_filesystem_with_flavor(dev.as_ref(), None, None, SIZE, BS, FsFlavor::Ext3)
        .unwrap();
    // Enable extents on a journaled volume without metadata checksums.
    let mut feature = [0; 4];
    let at = SUPERBLOCK_OFFSET + 0x60;
    dev.read_at(at, &mut feature).unwrap();
    let incompat = u32::from_le_bytes(feature) | Incompat::EXTENTS.bits();
    dev.write_at(at, &incompat.to_le_bytes()).unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let ino = fs.apply_create("/f", 0o644).unwrap();
    let filler = fs.apply_create("/filler", 0o644).unwrap();
    // Interleaving allocations creates physical gaps. The sparse logical
    // runs also force an external extent node that publication must free.
    for block in (0..10).step_by(2) {
        fs.apply_pwrite_ino(ino, block * u64::from(BS), b"old")
            .unwrap();
        fs.apply_pwrite_ino(filler, block * u64::from(BS), b"filler")
            .unwrap();
    }
    let old_inode = fs.stat_ino(ino).unwrap();
    assert!(
        old_inode.block[6] > 0,
        "fixture should have an external extent tree"
    );
    let physical = |block| fs.map_inode_logical(&old_inode, block).unwrap().unwrap();
    assert!(
        physical(2) > physical(0) + 1,
        "fixture should have physical gaps"
    );
    let (journal, _) = fs.read_inode_verified(fs.sb.journal_inode).unwrap();
    let jsb_block = jbd2::journal_block_to_physical(&fs, &journal, 0)
        .unwrap()
        .unwrap();
    fs.finish().unwrap();

    // Eight journal blocks leave five payload blocks. Creating the empty
    // stage fits, while swapping its dirent and reclaiming /f needs more.
    dev.write_at(jsb_block * u64::from(BS) + 0x10, &8u32.to_be_bytes())
        .unwrap();
    dev.flush().unwrap();
    drop(dev);
    let before = fs_ext4_test_support::snapshot_file(&img).unwrap();
    let out = tool("fs.ext4")
        .args([&img, "write", "--atomic", "/f"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("journal is too small"),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        fs_ext4_test_support::first_different_offset(&img, before).unwrap(),
        None
    );
}

#[test]
fn write_atomic_refuses_immutable_and_append_only_files_without_writing() {
    use fs_ext4::{block_io::FileDevice, inode::InodeFlags, Filesystem};
    use std::sync::Arc;

    let img = atomic_image("atomic-protected");
    let cases = [
        ("/frozen", InodeFlags::IMMUTABLE),
        ("/append", InodeFlags::APPEND),
    ];
    {
        let fs = Filesystem::mount(Arc::new(FileDevice::open_rw(&img).unwrap())).unwrap();
        for (path, flag) in cases {
            let ino = fs.apply_create(path, 0o644).unwrap();
            fs.apply_pwrite_ino(ino, 0, b"old").unwrap();
            let flags = fs.stat_ino(ino).unwrap().flags;
            fs.apply_set_flags(path, flags | flag.bits()).unwrap();
        }
        fs.finish().unwrap();
    }
    let before = fs_ext4_test_support::snapshot_file(&img).unwrap();
    for (path, _) in cases {
        let out = tool("fs.ext4")
            .args([&img, "write", "--atomic", path])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
        assert!(
            stderr(&out).contains("immutable or append-only"),
            "{}",
            stderr(&out)
        );
        assert_eq!(
            fs_ext4_test_support::first_different_offset(&img, &before).unwrap(),
            None
        );
    }
}

#[test]
fn write_atomic_replaces_an_entry_in_an_indexed_directory() {
    use fs_ext4::{block_io::FileDevice, inode::InodeFlags, Filesystem};
    use std::sync::Arc;

    let src = fs_ext4_test_support::fixture(env!("CARGO_MANIFEST_DIR"), "ext4-htree.img");
    let img = image_path("atomic-htree");
    fs_ext4_test_support::copy_file_sparse(src, &img).unwrap();
    let path = "/bigdir/file_128.txt";
    let stat = || {
        let fs = Filesystem::mount(Arc::new(FileDevice::open(&img).unwrap())).unwrap();
        let dir = fs.lookup_path_bytes(b"/bigdir").unwrap();
        assert_ne!(
            fs.stat_ino(dir).unwrap().flags & InodeFlags::INDEX.bits(),
            0
        );
        let ino = fs.lookup_path_bytes(path.as_bytes()).unwrap();
        (
            ino,
            fs.stat_ino(ino).unwrap().size,
            fs.read_dir_ino(dir).unwrap().len(),
        )
    };
    let (before_ino, before_size, before_entries) = stat();
    assert!(before_size > 0);
    ok(tool("fs.ext4")
        .args([&img, "write", "--atomic", path])
        .stdin(std::process::Stdio::null()));
    let (ino, size, entries) = stat();
    assert_ne!(ino, before_ino);
    assert_eq!(size, 0);
    assert_eq!(entries, before_entries);
}
