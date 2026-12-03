//! An extent block whose checksum is at the block's end, where releases up to v0.8.0
//! put it in 2, 8 and 32 KiB blocks and Linux does not look for it: this driver reads
//! it, and `fsck.ext4` and the salvage walk say Linux refuses it. `fsck.ext4 -y`
//! rewrites it, every leaf and index node, once the rest of the block is checked.
//!
//! Volumes are in memory, 16 MiB at 2 KiB blocks. `tests/extent_block_checksum_oracle.rs`
//! asks e2fsprogs about the repaired result.

use fs_core::FileDevice;
use fs_ext4::block_io::BlockDevice;
use fs_ext4::checksum::{linux_crc32c, ExtentTailPlace};
use fs_ext4::fsck::{audit, audit_with_repair, Anomaly};
use fs_ext4::salvage::{find_superblock, group_descriptors, map_inode, read_inode, DamageKind};
use fs_ext4::{Error, Filesystem};
use std::sync::{Arc, Mutex};

struct Mem(Mutex<Vec<u8>>);

impl BlockDevice for Mem {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_ext4::Result<()> {
        let bytes = self.0.lock().unwrap();
        let at = offset as usize;
        let from = bytes.get(at..at + buf.len()).ok_or(Error::OutOfBounds)?;
        buf.copy_from_slice(from);
        Ok(())
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> fs_ext4::Result<()> {
        let mut bytes = self.0.lock().unwrap();
        let at = offset as usize;
        let to = bytes
            .get_mut(at..at + buf.len())
            .ok_or(Error::OutOfBounds)?;
        to.copy_from_slice(buf);
        Ok(())
    }
    fn size_bytes(&self) -> u64 {
        self.0.lock().unwrap().len() as u64
    }
    fn is_writable(&self) -> bool {
        true
    }
    fn flush(&self) -> fs_ext4::Result<()> {
        Ok(())
    }
}

fn volume(bs: u32) -> Arc<Mem> {
    let bytes = (bs as usize * 8192).clamp(8 << 20, 64 << 20);
    let disk = Arc::new(Mem(Mutex::new(vec![0; bytes])));
    fs_ext4::mkfs::format_filesystem(&*disk, None, Some([7; 16]), bytes as u64, bs).unwrap();
    disk
}

fn mount(disk: &Arc<Mem>) -> Filesystem {
    Filesystem::mount(disk.clone() as Arc<dyn BlockDevice>).unwrap()
}

/// `/f` in six separate pieces, so it has one extent block.
fn six_pieces(fs: &Filesystem) -> u32 {
    let ino = fs.apply_create("/f", 0o644).unwrap();
    let bs = u64::from(fs.sb.block_size());
    for n in 0..6 {
        fs.apply_pwrite("/f", n * 4 * bs, &[b'a' + n as u8; 100])
            .unwrap();
    }
    ino
}

/// Every index and leaf block of `ino`.
fn nodes(fs: &Filesystem, ino: u32) -> Vec<u64> {
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    fs_ext4::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), fs.sb.block_size())
        .unwrap()
        .1
}

/// Put `block`'s sum where releases up to v0.8.0 put it: the block's last four bytes.
fn to_old_place(disk: &Arc<Mem>, fs: &Filesystem, ino: u32, block: u64) {
    let bs = fs.sb.block_size() as usize;
    let generation = fs.read_inode_verified(ino).unwrap().0.generation;
    let mut bytes = vec![0; bs];
    disk.read_at(block * bs as u64, &mut bytes).unwrap();
    let slots = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
    bytes[12 + 12 * slots..].fill(0);
    let sum = [
        &ino.to_le_bytes()[..],
        &generation.to_le_bytes(),
        &bytes[..bs - 4],
    ]
    .iter()
    .fold(fs.csum.seed, |c, part| linux_crc32c(c, part));
    bytes[bs - 4..].copy_from_slice(&sum.to_le_bytes());
    disk.write_at(block * bs as u64, &bytes).unwrap();
}

fn place(disk: &Arc<Mem>, fs: &Filesystem, ino: u32, block: u64) -> ExtentTailPlace {
    let bs = fs.sb.block_size() as usize;
    let generation = fs.read_inode_verified(ino).unwrap().0.generation;
    let mut bytes = vec![0; bs];
    disk.read_at(block * bs as u64, &mut bytes).unwrap();
    fs.csum.extent_tail_place(ino, generation, &bytes)
}

fn misplaced(fs: &Filesystem) -> Vec<(u32, u64)> {
    let report = audit(fs, 1000, 1000).unwrap();
    let mut found: Vec<(u32, u64)> = report
        .anomalies
        .iter()
        .filter_map(|a| match a {
            Anomaly::ExtentBlockChecksumMisplaced { ino, block } => Some((*ino, *block)),
            _ => None,
        })
        .collect();
    found.sort_unstable();
    found
}

fn repair(fs: &Filesystem) -> fs_ext4::fsck::AuditReport {
    audit_with_repair(fs, 1000, 1000, |_, _, _| {}, |_| {}, true).unwrap()
}

#[test]
fn a_block_with_its_sum_at_the_end_is_read_and_reported_and_repaired() {
    for bs in [2048u32, 8192] {
        let disk = volume(bs);
        let fs = mount(&disk);
        let ino = six_pieces(&fs);
        fs.finish().unwrap();
        let fs = mount(&disk);
        let block = nodes(&fs, ino)[0];
        assert_eq!(place(&disk, &fs, ino, block), ExtentTailPlace::Right);
        assert_eq!(misplaced(&fs), [], "{bs}: a block written now is right");
        to_old_place(&disk, &fs, ino, block);
        let fs = mount(&disk);
        assert_eq!(place(&disk, &fs, ino, block), ExtentTailPlace::OldPlace);

        // Read, as before.
        let mut got = [0; 100];
        fs.read_ino(ino, 4 * u64::from(bs), &mut got).unwrap();
        assert_eq!(got, [b'b'; 100], "{bs}");

        // Reported, and not repaired by a check that is not told to.
        assert_eq!(misplaced(&fs), [(ino, block)], "{bs}");
        assert_eq!(place(&disk, &fs, ino, block), ExtentTailPlace::OldPlace);

        // Repaired.
        let report = repair(&fs);
        assert_eq!(report.repaired_count, 1, "{bs}");
        assert_eq!(report.anomalies_count, 0, "{bs}: {:?}", report.anomalies);
        assert_eq!(place(&disk, &fs, ino, block), ExtentTailPlace::Right);
        assert_eq!(misplaced(&mount(&disk)), [], "{bs}");
        let mut got = [0; 100];
        mount(&disk)
            .read_ino(ino, 5 * 4 * u64::from(bs), &mut got)
            .unwrap();
        assert_eq!(got, [b'f'; 100], "{bs}");
    }
}

#[test]
fn a_block_whose_header_is_not_sound_is_reported_and_left_alone() {
    let bs = 2048u32;
    let disk = volume(bs);
    let fs = mount(&disk);
    let ino = six_pieces(&fs);
    fs.finish().unwrap();
    let fs = mount(&disk);
    let block = nodes(&fs, ino)[0];
    // Two entries out of order: the sum is made to match at the end all the same, as a
    // block this driver wrote and then damaged in memory would have it.
    let at = block * u64::from(bs);
    let mut bytes = vec![0; bs as usize];
    disk.read_at(at, &mut bytes).unwrap();
    let (first, second) = (bytes[12..16].to_vec(), bytes[24..28].to_vec());
    bytes[12..16].copy_from_slice(&second);
    bytes[24..28].copy_from_slice(&first);
    disk.write_at(at, &bytes).unwrap();
    to_old_place(&disk, &fs, ino, block);
    let fs = mount(&disk);
    assert_eq!(misplaced(&fs), [(ino, block)]);
    let before = {
        let mut b = vec![0; bs as usize];
        disk.read_at(at, &mut b).unwrap();
        b
    };
    let report = repair(&fs);
    assert_eq!(report.repaired_count, 0);
    let mut after = vec![0; bs as usize];
    disk.read_at(at, &mut after).unwrap();
    assert_eq!(before, after, "a block that is not sound was rewritten");
    assert_eq!(misplaced(&mount(&disk)), [(ino, block)]);
}

#[test]
fn the_salvage_walk_says_linux_refuses_the_block() {
    let bs = 2048u32;
    let disk = volume(bs);
    let fs = mount(&disk);
    let ino = six_pieces(&fs);
    fs.finish().unwrap();
    let fs = mount(&disk);
    let block = nodes(&fs, ino)[0];
    to_old_place(&disk, &fs, ino, block);
    let bytes = disk.0.lock().unwrap().clone();
    let path = fs_ext4_test_support::temp_dir()
        .join(format!("extent-old-place-{}.img", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let source = FileDevice::open(&path).unwrap();
    let sb = find_superblock(&source).unwrap().superblock.unwrap();
    let descriptors = group_descriptors(&source, &sb, 0);
    let record = read_inode(&source, &sb, &descriptors, ino).unwrap();
    let map = map_inode(&source, &sb, &record);
    std::fs::remove_file(&path).unwrap();
    let said: Vec<_> = map
        .faults
        .iter()
        .filter(|(_, f)| f.kind == DamageKind::Checksum)
        .map(|(_, f)| f.detail.as_str())
        .collect();
    assert_eq!(said.len(), 1, "{:?}", map.faults);
    assert!(said[0].contains("Linux refuses this block"), "{}", said[0]);
    assert!(said[0].contains(&format!("block {block}")), "{}", said[0]);
}

/// A tree three levels deep on 2 KiB blocks: the root, index blocks, leaves.
fn three_levels(fs: &Filesystem) -> u32 {
    let bs = u64::from(fs.sb.block_size());
    let a = fs.apply_create("/f", 0o644).unwrap();
    fs.apply_create("/g", 0o644).unwrap();
    // The two files take blocks in turn, so each is in as many pieces as it has blocks.
    for n in 0..760u64 {
        fs.apply_pwrite("/f", n * bs, &[1; 100]).unwrap();
        fs.apply_pwrite("/g", n * bs, &[2; 100]).unwrap();
    }
    a
}

#[test]
fn a_tree_three_levels_deep_is_read_in_the_old_place_and_a_write_corrects_only_its_block() {
    let bs = 2048u32;
    let disk = volume(bs);
    let fs = mount(&disk);
    let ino = three_levels(&fs);
    fs.finish().unwrap();
    let fs = mount(&disk);
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    assert_eq!(
        u16::from_le_bytes([inode.block[6], inode.block[7]]),
        2,
        "the tree is not three levels deep"
    );
    let all = nodes(&fs, ino);
    assert!(all.len() > 5, "{}", all.len());
    for &block in &all {
        to_old_place(&disk, &fs, ino, block);
    }
    let fs = mount(&disk);
    let mut want: Vec<(u32, u64)> = all.iter().map(|&b| (ino, b)).collect();
    want.sort_unstable();
    assert_eq!(misplaced(&fs), want);
    // Read through every node.
    for n in [0u64, 300, 759] {
        let mut got = [0; 100];
        fs.read_ino(ino, n * u64::from(bs), &mut got).unwrap();
        assert_eq!(got, [1; 100], "block {n}");
    }

    // A write rewrites the blocks it changes, and not the rest of the tree.
    fs.apply_pwrite("/f", 800 * u64::from(bs), &[9; 100])
        .unwrap();
    fs.finish().unwrap();
    let fs = mount(&disk);
    let left = misplaced(&fs);
    assert!(
        !left.is_empty() && left.len() < want.len(),
        "{} of {} nodes are still in the old place",
        left.len(),
        want.len()
    );

    // And a repair does the rest, root to leaf.
    let report = repair(&fs);
    assert_eq!(report.repaired_count as usize, left.len());
    assert_eq!(report.anomalies_count, 0, "{:?}", report.anomalies);
    let fs = mount(&disk);
    assert_eq!(misplaced(&fs), []);
    for &block in &nodes(&fs, ino) {
        assert_eq!(place(&disk, &fs, ino, block), ExtentTailPlace::Right);
    }
    let mut got = [0; 100];
    fs.read_ino(ino, 6 * u64::from(bs), &mut got).unwrap();
    assert_eq!(got, [1; 100]);
    fs.read_ino(ino, 800 * u64::from(bs), &mut got).unwrap();
    assert_eq!(got, [9; 100], "the block written");
}

/// A block that claims more slots than it holds has no room for its checksum, and a
/// write of it is an error at the call site, not a block written with none.
#[test]
fn a_block_with_no_room_for_its_checksum_is_an_error_and_not_a_silent_write() {
    let disk = volume(2048);
    let fs = mount(&disk);
    let mut block = vec![0u8; 2048];
    block[..2].copy_from_slice(&0xF30Au16.to_le_bytes());
    block[4..6].copy_from_slice(&169u16.to_le_bytes());
    fs.stamp_extent_tail(12, 0, &mut block).unwrap();
    assert_eq!(
        fs.csum.extent_tail_place(12, 0, &block),
        ExtentTailPlace::Right
    );
    block[4..6].copy_from_slice(&200u16.to_le_bytes());
    let before = block.clone();
    assert!(matches!(
        fs.stamp_extent_tail(12, 0, &mut block),
        Err(Error::Corrupt(_))
    ));
    assert_eq!(block, before, "a block that has no room was changed");
}

/// Entries that overlap are not a block to stamp: the sum at the end holds, and the
/// repair leaves it.
#[test]
fn a_block_whose_extents_overlap_is_reported_and_left_alone() {
    let bs = 2048u32;
    let disk = volume(bs);
    let fs = mount(&disk);
    let ino = six_pieces(&fs);
    fs.finish().unwrap();
    let fs = mount(&disk);
    let block = nodes(&fs, ino)[0];
    let at = block * u64::from(bs);
    let mut bytes = vec![0; bs as usize];
    disk.read_at(at, &mut bytes).unwrap();
    // The first extent is made to run past where the second starts (block 4).
    bytes[16..18].copy_from_slice(&10u16.to_le_bytes());
    disk.write_at(at, &bytes).unwrap();
    to_old_place(&disk, &fs, ino, block);
    let fs = mount(&disk);
    assert_eq!(misplaced(&fs), [(ino, block)]);
    let report = repair(&fs);
    assert_eq!(report.repaired_count, 0);
    assert_eq!(place(&disk, &fs, ino, block), ExtentTailPlace::OldPlace);
}

/// A caller may build the report field by field: a field added to it would break that.
#[test]
fn the_report_can_be_built_outside_the_crate() {
    let built = fs_ext4::fsck::AuditReport {
        anomalies: Vec::new(),
        inodes_visited: 0,
        entries_scanned: 0,
        directories_scanned: 0,
        anomalies_count: 0,
        initial_anomalies_count: 0,
        repaired_count: 0,
    };
    assert!(built.is_clean());
}
