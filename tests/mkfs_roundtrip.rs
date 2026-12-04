//! Round-trip: format a scratch volume with `mkfs::format_filesystem`,
//! then mount it via the existing read path and verify the root directory
//! is readable + the root inode looks sane.

use fs_ext4::block_io::BlockDevice;
use fs_ext4::dir;
use fs_ext4::extent;
use fs_ext4::fs::Filesystem;
use fs_ext4::inode::S_IFDIR;
use fs_ext4::mkfs;
use fs_ext4::superblock::EXT4_MAGIC;
use std::sync::Arc;

use crate::image_device::ImageDev;

#[test]
fn mkfs_then_mount_yields_a_root_holding_lost_found() {
    let size: u64 = 32 * 1024 * 1024; // 32 MiB
    let block_size: u32 = 4096;
    let dev = ImageDev::new("mkfs-roundtrip", size);

    mkfs::format_filesystem(
        dev.as_ref(),
        Some("DJTEST"),
        Some([
            0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x10, 0x32, 0x54, 0x76, 0x98, 0xBA,
            0xDC, 0xFE,
        ]),
        size,
        block_size,
    )
    .expect("format_filesystem");

    // Mount via the same Vec.
    let dev_dyn: Arc<dyn BlockDevice> = dev.clone();
    let fs = Filesystem::mount(dev_dyn.clone()).expect("mount fresh fs");

    // Volume name survived.
    assert_eq!(fs.sb.volume_name, "DJTEST", "label round-trip");
    assert_eq!(fs.sb.block_size(), block_size, "block size round-trip");
    assert!(fs.csum.enabled, "metadata_csum should be on");
    assert!(fs.sb.is_clean(), "fresh FS must be marked clean");

    // Root inode (ino 2): mode 0o40755, type=dir, links=3.
    let (root, _raw) = fs
        .read_inode_verified(2)
        .expect("root inode parses + verifies");
    assert!(root.is_dir(), "root must be a directory");
    assert_eq!(root.mode & S_IFDIR, S_IFDIR);
    assert_eq!(root.mode & 0o7777, 0o755, "root permission bits");
    assert_eq!(
        root.links_count, 3,
        "root link count = 3 for `.`, `..` and lost+found's `..`"
    );
    assert!(root.has_extents(), "root must use extents");

    // Walk the root directory: expect exactly `.`, `..` and `lost+found`.
    let bs = fs.sb.block_size();
    let phys = extent::map_logical(&root.block, dev_dyn.as_ref(), bs, 0)
        .expect("map_logical")
        .expect("root dir block 0 is mapped");
    let mut block = vec![0u8; bs as usize];
    dev_dyn
        .read_at(phys * bs as u64, &mut block)
        .expect("read root dir block");

    assert!(
        dir::has_csum_tail(&block),
        "root dir block should carry the csum tail"
    );
    assert!(
        fs.csum.verify_dir_entry_tail(2, root.generation, &block),
        "root dir block tail csum must verify"
    );

    let entries = dir::parse_block(&block, /* has_filetype */ true).expect("parse root dir");
    let names: Vec<Vec<u8>> = entries.iter().map(|e| e.name.clone()).collect();
    assert_eq!(
        names,
        [&b"."[..], b"..", b"lost+found"],
        "expected only `.`, `..` and `lost+found`"
    );
    let inodes: Vec<u32> = entries.iter().map(|e| e.inode).collect();
    assert_eq!(
        inodes,
        [2, 2, 11],
        "`.` and `..` are the root; lost+found is 11"
    );
    for e in &entries {
        assert_eq!(e.file_type, dir::DirEntryType::Directory);
    }
}

#[test]
fn mkfs_multi_group_reads_root() {
    let size: u64 = 256 * 1024 * 1024;
    let block_size: u32 = 4096;
    let dev = ImageDev::new("mkfs-roundtrip", size);

    mkfs::format_filesystem(dev.as_ref(), Some("MULTIGRP"), None, size, block_size)
        .expect("format failed");

    let dev_dyn: Arc<dyn BlockDevice> = dev.clone();
    let fs = Filesystem::mount(dev_dyn.clone()).expect("mount failed");

    assert_eq!(
        fs.sb.volume_name, "MULTIGRP",
        "filesystem label is malformed"
    );
    assert_eq!(fs.sb.block_size(), block_size);
    assert!(
        fs.sb.block_group_count() >= 2,
        "expected >= 2 block groups, got {}",
        fs.sb.block_group_count()
    );
    assert!(fs.csum.enabled, "fs.csum.enabled is not enabled");
    assert!(fs.sb.is_clean(), "fs.sb is not clean");

    let bpg = u64::from(fs.sb.blocks_per_group);
    let mut sb_blk = vec![0u8; block_size as usize];
    dev_dyn
        .read_at(bpg * block_size as u64, &mut sb_blk)
        .expect("reading group 1 backup superblock failed");
    assert_eq!(
        u16::from_le_bytes([sb_blk[0x38], sb_blk[0x39]]),
        EXT4_MAGIC,
        "group 1 must hold a backup superblock"
    );
    assert_eq!(
        u16::from_le_bytes([sb_blk[0x5A], sb_blk[0x5B]]),
        1,
        "backup superblock s_block_group_nr must equal its group"
    );

    let (root, _raw) = fs.read_inode_verified(2).expect("root inode");
    assert!(root.is_dir(), "root must be a directory");
    assert_eq!(root.mode & S_IFDIR, S_IFDIR);
    assert_eq!(root.mode & 0o7777, 0o755, "invalid root permissions");
    assert_eq!(root.links_count, 3, "invalid root link count (!= 3)");
    assert!(root.has_extents(), "root must have extents");

    let bs = fs.sb.block_size();
    let Some(phys) =
        extent::map_logical(&root.block, dev_dyn.as_ref(), bs, 0).expect("extent mapping failed")
    else {
        panic!("extent returned unexpected sparse hole.");
    };

    let mut block = vec![0u8; bs as usize];
    dev_dyn
        .read_at(phys * bs as u64, &mut block)
        .expect("reading root directory block failed");
    assert!(
        dir::has_csum_tail(&block),
        "root dir block should carry the csum tail"
    );
    assert!(
        fs.csum.verify_dir_entry_tail(2, root.generation, &block),
        "fs.csum does not verify"
    );
    let entries = dir::parse_block(&block, true).expect("parsing root directory block failed");
    assert_eq!(entries.len(), 3, "expected only `.`, `..` and `lost+found`");
    assert_eq!(entries[0].name, b".", "first entry must be `.`");
    assert_eq!(entries[1].name, b"..", "second entry must be `..`");
    assert_eq!(
        entries[2].name, b"lost+found",
        "third entry must be `lost+found`"
    );
}

/// The directory hash seed is written where the superblock keeps it, and
/// the two fields in front of it are left zero (#225).
///
/// It was written eight bytes early, over `s_journal_dev` and
/// `s_last_orphan`: every fresh volume had an orphan chain headed by
/// inode 3,588,683,688, which the first mount then "recovered", rewriting
/// the superblock of a volume nobody had touched. Checked for every
/// flavour, by the raw bytes and by what a mount does with them.
#[test]
fn the_hash_seed_is_at_0xec_and_nothing_is_written_before_it() {
    for flavor in [
        fs_ext4::features::FsFlavor::Ext2,
        fs_ext4::features::FsFlavor::Ext3,
        fs_ext4::features::FsFlavor::Ext4,
    ] {
        let size: u64 = 64 * 1024 * 1024;
        let dev = ImageDev::new("mkfs-roundtrip", size);
        mkfs::format_filesystem_with_flavor(dev.as_ref(), Some("seed"), None, size, 4096, flavor)
            .expect("format");
        let sb = dev.read(1024, 1024);
        let field = |at: usize| u32::from_le_bytes(sb[at..at + 4].try_into().unwrap());
        assert_eq!(field(0xE4), 0, "{flavor:?}: s_journal_dev");
        assert_eq!(field(0xE8), 0, "{flavor:?}: s_last_orphan");
        let seed = [field(0xEC), field(0xF0), field(0xF4), field(0xF8)];
        assert!(
            seed.iter().all(|&w| w != 0),
            "{flavor:?}: every word of s_hash_seed is set: {seed:08x?}"
        );

        let dyn_dev: Arc<dyn BlockDevice> = dev.clone();
        let fs = Filesystem::mount(dyn_dev).expect("mount");
        assert_eq!(fs.sb.last_orphan, 0, "{flavor:?}: parsed s_last_orphan");
        assert_eq!(fs.sb.hash_seed, seed, "{flavor:?}: parsed s_hash_seed");
        drop(fs);
        assert!(
            dev.read(1024, 1024) == sb,
            "{flavor:?}: mounting a fresh volume rewrote its superblock"
        );
    }
}

/// The ceiling on a block group: 2^16 - 8, which e2fsprogs enforces when it
/// opens a volume and `mke2fs` caps at.
const MAX_BLOCKS_PER_GROUP: u32 = 65528;

/// At 16 KiB blocks and larger, `8 * block_size` is more blocks than a group
/// may hold (#429): the formatter wrote 131072 and up, which e2fsprogs
/// refuses as a corrupt superblock. The group is capped at 65528 blocks,
/// what `mke2fs -b <size>` chooses. 98304 blocks is one group under the old
/// geometry and two, one full and one short, under the capped one.
#[test]
fn large_blocks_cap_the_group_at_the_formats_limit() {
    for block_size in [16384u32, 32768, 65536] {
        let size = 98_304 * u64::from(block_size);
        let dev = ImageDev::new("mkfs-roundtrip-large-blocks", size);
        mkfs::format_filesystem(dev.as_ref(), None, None, size, block_size)
            .unwrap_or_else(|e| panic!("{block_size}: format: {e:?}"));
        let dev_dyn: Arc<dyn BlockDevice> = dev.clone();
        let fs =
            Filesystem::mount(dev_dyn).unwrap_or_else(|e| panic!("{block_size}: mount: {e:?}"));
        assert_eq!(
            fs.sb.blocks_per_group, MAX_BLOCKS_PER_GROUP,
            "{block_size}-byte blocks: blocks per group"
        );
        assert_eq!(fs.groups.len(), 2, "{block_size}-byte blocks: groups");
        let report = fs_ext4::fsck::audit(&fs, u32::MAX, u32::MAX).expect("audit");
        assert!(
            report.is_clean(),
            "{block_size}-byte blocks: {:?}",
            report.anomalies
        );
    }
}
