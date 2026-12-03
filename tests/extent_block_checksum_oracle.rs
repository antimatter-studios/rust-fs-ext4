//! e2fsprogs accepts the extent blocks this crate writes, and this crate reads and
//! changes the ones e2fsprogs writes, at every block size and layout it makes
//! (the place of the checksum is worked out in `tests/extent_block_checksum.rs`).

use fs_ext4::block_io::FileDevice;
use fs_ext4::{Error, Filesystem};
use std::sync::Arc;

const LAYOUTS: &[(&str, &[&str])] = &[
    ("1024", &[]),
    ("2048", &[]),
    ("2048", &["-O", "^has_journal"]),
    ("2048", &["-I", "128"]),
    ("2048", &["-O", "^metadata_csum_seed,^64bit"]),
    ("2048", &["-O", "^metadata_csum"]),
    ("4096", &[]),
    ("8192", &["-O", "^has_journal"]),
    ("32768", &["-O", "^has_journal"]),
];

/// A volume of `bs`-byte blocks whose `/f` e2fsprogs wrote in six pieces.
fn volume(n: usize, bs: &str, options: &[&str]) -> String {
    let path = fs_ext4_test_support::temp_path!("fs_ext4_extsum_{n}_{}.img", std::process::id());
    std::fs::File::create(&path)
        .and_then(|f| f.set_len(64 << 20))
        .unwrap();
    let run = |tool: &str, args: &[&str]| {
        let out = fs_ext4_test_support::oracle(tool).args(args).output();
        assert!(
            out.status.success(),
            "{tool}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let mut args = vec!["-q", "-F", "-t", "ext4", "-b", bs];
    args.extend(options);
    args.push(&path);
    run("mke2fs", &args);
    let source = fs_ext4_test_support::temp_path!("fs_ext4_extsum_{n}_{}.bin", std::process::id());
    let file = std::fs::File::create(&source).unwrap();
    file.set_len(6 << 18).unwrap();
    for i in 0..6u64 {
        use std::os::unix::fs::FileExt;
        file.write_all_at(&[b'a' + i as u8; 65536], i << 18)
            .unwrap();
    }
    drop(file);
    run(
        "debugfs",
        &["-w", "-R", &format!("write {source} f"), &path],
    );
    std::fs::remove_file(&source).unwrap();
    path
}

fn mount(path: &str) -> Result<Filesystem, Error> {
    Filesystem::mount(Arc::new(FileDevice::open_rw(path)?))
}

#[test]
fn extent_blocks_go_both_ways() {
    for (n, (bs, options)) in LAYOUTS.iter().enumerate() {
        let path = volume(n, bs, options);
        let what = format!("{bs}-byte blocks {options:?}");
        fs_ext4_test_support::assert_e2fsck_clean(&path, &what);
        let fs = mount(&path).unwrap();

        // Theirs, read and changed.
        let theirs = fs.lookup_at(2, b"f").unwrap();
        for i in 0..6u8 {
            let mut got = vec![0; 65536];
            fs.read_ino(theirs, u64::from(i) << 18, &mut got).unwrap();
            assert!(got.iter().all(|b| *b == b'a' + i), "{what}");
        }
        fs.apply_truncate_ino(theirs, (5 << 18) + 1).unwrap();
        fs.apply_fallocate_punch_hole(theirs, 1 << 18, 65536)
            .unwrap();

        // Ours: a file in six pieces, and a folder whose blocks are apart.
        fs.apply_create("/ours", 0o644).unwrap();
        let dir = fs.apply_mkdir("/dir", 0o755).unwrap();
        for i in 0..6u64 {
            fs.apply_pwrite("/ours", i << 18, &[1; 70_000]).unwrap();
        }
        let b: u64 = bs.parse().unwrap();
        let (mut size, mut at) = (0, 8 << 18);
        // The larger sizes hold too many names for a short test.
        let names = if b <= 4096 { 20_000u32 } else { 0 };
        for i in 0..names {
            let name = format!("{i:0>250}");
            fs.apply_create_at(dir, name.as_bytes(), 0o644).unwrap();
            let now = fs.read_inode_verified(dir).unwrap().0.size;
            if now != size {
                size = now;
                fs.apply_pwrite("/ours", at, &vec![2; b as usize]).unwrap();
                at += b;
                if size == 7 * b {
                    break;
                }
            }
        }
        fs.finish().unwrap();
        fs_ext4_test_support::assert_e2fsck_clean(&path, &what);
        std::fs::remove_file(&path).unwrap();
    }
}

/// A block of e2fsprogs's with its sum put at the block's end, where releases up to
/// v0.8.0 put it in 2, 8 and 32 KiB blocks: e2fsck refuses it, and what `fsck.ext4 -y`
/// leaves it accepts.
#[test]
fn a_block_in_the_old_place_is_refused_by_e2fsck_and_repaired_by_fsck() {
    use fs_ext4::fsck::{audit, audit_with_repair, Anomaly};
    use std::os::unix::fs::FileExt;
    for (n, bs) in [(100usize, "2048"), (101, "8192")] {
        let path = volume(n, bs, &[]);
        let what = format!("{bs}-byte blocks");
        let (leaf_at, bytes) = {
            let fs = mount(&path).unwrap();
            let ino = fs.lookup_at(2, b"f").unwrap();
            let (inode, _) = fs.read_inode_verified(ino).unwrap();
            let leaf = u64::from(u32::from_le_bytes(inode.block[16..20].try_into().unwrap()));
            let size = fs.sb.block_size() as usize;
            let mut bytes = vec![0; size];
            let file = std::fs::File::open(&path).unwrap();
            file.read_exact_at(&mut bytes, leaf * size as u64).unwrap();
            let slots = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
            bytes[12 + 12 * slots..].fill(0);
            let sum = [
                &ino.to_le_bytes()[..],
                &inode.generation.to_le_bytes(),
                &bytes[..size - 4],
            ]
            .iter()
            .fold(fs.csum.seed, |c, part| {
                fs_ext4::checksum::linux_crc32c(c, part)
            });
            bytes[size - 4..].copy_from_slice(&sum.to_le_bytes());
            (leaf * size as u64, bytes)
        };
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .write_all_at(&bytes, leaf_at)
            .unwrap();

        // e2fsck refuses it; this driver reads it and says so.
        let refused = fs_ext4_test_support::oracle("e2fsck")
            .args(["-fn", &path])
            .judged()
            .findings(&what);
        assert!(
            refused.to_lowercase().contains("checksum"),
            "{what}: e2fsck's findings are not about the checksum: {refused}"
        );
        let fs = mount(&path).unwrap();
        let report = audit(&fs, 1000, 1000).unwrap();
        assert!(
            report
                .anomalies
                .iter()
                .any(|a| matches!(a, Anomaly::ExtentBlockChecksumMisplaced { .. })),
            "{what}: {:?}",
            report.anomalies
        );

        // Repaired: e2fsck is clean, and the file reads.
        let report = audit_with_repair(&fs, 1000, 1000, |_, _, _| {}, |_| {}, true).unwrap();
        assert!(report.repaired_count >= 1, "{what}");
        assert!(
            !report
                .anomalies
                .iter()
                .any(|a| matches!(a, Anomaly::ExtentBlockChecksumMisplaced { .. })),
            "{what}: {:?}",
            report.anomalies
        );
        drop(fs);
        fs_ext4_test_support::assert_e2fsck_clean(&path, &what);
        std::fs::remove_file(&path).unwrap();
    }
}
